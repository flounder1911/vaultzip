//! Packing: walk, compress + seal in parallel, write frames in order, then index and trailer.
use crate::index::*;
use crate::layout::*;
use crate::util::*;
use crate::{FormatError, WriteOptions, WriteReport};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;
use vaultzip_codec::{Codec, Dictionary, FrameInfo};
use vaultzip_crypto::{self as crypto, AeadKind, Key};
use vaultzip_io_pipeline::{cores, map_ordered, now_ms, Observer, PipelineConfig, PipelineError, Telemetry};

const SMALL_FILE: u64 = 64 * 1024;
const DICT_MAX: usize = 112 * 1024;

struct Crypt {
    aead: AeadKind,
    data_key: Key,
    index_key: Key,
    data_nonce: [u8; 24],
    index_nonce: [u8; 24],
    kdf: crypto::KdfParams,
    key_check: [u8; 16],
}

struct WalkItem {
    path: PathBuf,
    rel: String,
    is_dir: bool,
    size: u64,
    mtime: i64,
    attrs: u32,
}

fn walk(sources: &[PathBuf], skipped: &mut Vec<(String, String)>, obs: &dyn Observer) -> Result<Vec<WalkItem>, FormatError> {
    let mut out = Vec::new();
    for src in sources {
        if obs.cancelled() {
            return Err(FormatError::Cancelled);
        }
        let md = match fs::symlink_metadata(fs_path(src)) {
            Ok(m) => m,
            Err(e) => {
                skipped.push((src.display().to_string(), e.to_string()));
                continue;
            }
        };
        let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
            skipped.push((src.display().to_string(), "it has no storable name (is it a drive root?)".into()));
            continue;
        };
        walk_one(src, name.to_string(), md, 0, &mut out, skipped, obs)?;
    }
    Ok(out)
}

fn walk_one(
    path: &Path,
    rel: String,
    md: fs::Metadata,
    depth: usize,
    out: &mut Vec<WalkItem>,
    skipped: &mut Vec<(String, String)>,
    obs: &dyn Observer,
) -> Result<(), FormatError> {
    if obs.cancelled() {
        return Err(FormatError::Cancelled);
    }
    if is_reparse(&md) {
        skipped.push((path.display().to_string(), "links are not followed".into()));
        return Ok(());
    }
    if !safe_entry_path(&rel) {
        skipped.push((path.display().to_string(), "its name can't be stored in an archive".into()));
        return Ok(());
    }
    let mtime = md.modified().ok().map(unix_secs).unwrap_or(NO_MTIME);
    let attrs = file_attrs(&md);
    if md.is_dir() {
        out.push(WalkItem { path: path.to_path_buf(), rel: rel.clone(), is_dir: true, size: 0, mtime, attrs });
        if depth > 400 {
            skipped.push((path.display().to_string(), "folders are nested too deeply".into()));
            return Ok(());
        }
        let rd = match fs::read_dir(fs_path(path)) {
            Ok(r) => r,
            Err(e) => {
                skipped.push((path.display().to_string(), e.to_string()));
                return Ok(());
            }
        };
        let mut kids: Vec<(String, PathBuf)> = Vec::new();
        for ent in rd {
            match ent {
                Ok(ent) => match ent.file_name().into_string() {
                    Ok(n) => kids.push((n, ent.path())),
                    Err(_) => skipped.push((ent.path().display().to_string(), "its name isn't valid text".into())),
                },
                Err(e) => skipped.push((path.display().to_string(), e.to_string())),
            }
        }
        kids.sort_by(|a, b| a.0.cmp(&b.0));
        for (n, p) in kids {
            match fs::symlink_metadata(fs_path(&p)) {
                Ok(m) => walk_one(&p, format!("{rel}/{n}"), m, depth + 1, out, skipped, obs)?,
                Err(e) => skipped.push((p.display().to_string(), e.to_string())),
            }
        }
    } else if md.is_file() {
        out.push(WalkItem { path: path.to_path_buf(), rel, is_dir: false, size: md.len(), mtime, attrs });
    } else {
        skipped.push((path.display().to_string(), "it isn't a regular file".into()));
    }
    Ok(())
}

struct Shared {
    entries: Vec<EntryRec>,
    skipped: Vec<(String, String)>,
    fatal: Option<FormatError>,
}

struct Job {
    gidx: u64,
    entry: u32,
    chunk: u32,
    data: Vec<u8>,
    store_only: bool,
    use_dict: bool,
}

struct CurFile {
    file: File,
    entry: u32,
    hasher: crypto::Hasher,
    chunk: u32,
    size: u64,
    pending: Vec<u8>,
    store_only: bool,
    use_dict: bool,
    first_frame: u64,
    hint: usize,
}

struct Source<'a> {
    items: std::vec::IntoIter<WalkItem>,
    shared: &'a Mutex<Shared>,
    obs: &'a dyn Observer,
    chunk_size: usize,
    smart: bool,
    have_dict: bool,
    cur: Option<CurFile>,
    next_gidx: u64,
}

impl Source<'_> {
    fn fail(&mut self, e: FormatError) {
        let mut s = self.shared.lock().unwrap();
        if s.fatal.is_none() {
            s.fatal = Some(e);
        }
    }

    fn read_chunk(cur: &mut CurFile, chunk_size: usize) -> std::io::Result<Vec<u8>> {
        let mut v = Vec::with_capacity(cur.hint.min(chunk_size));
        (&mut cur.file).take(chunk_size as u64).read_to_end(&mut v)?;
        cur.hasher.update(&v);
        cur.size += v.len() as u64;
        cur.hint = chunk_size;
        Ok(v)
    }

    fn finish_file(&mut self, frames: u32) {
        if let Some(cur) = self.cur.take() {
            let mut s = self.shared.lock().unwrap();
            let e = &mut s.entries[cur.entry as usize];
            e.size = cur.size;
            e.hash = cur.hasher.finalize();
            e.first_frame = cur.first_frame;
            e.frame_count = frames;
            drop(s);
            self.obs.file_done();
        }
    }
}

impl Iterator for Source<'_> {
    type Item = Job;
    fn next(&mut self) -> Option<Job> {
        loop {
            if self.obs.cancelled() {
                self.fail(FormatError::Cancelled);
                return None;
            }
            if self.shared.lock().unwrap().fatal.is_some() {
                return None;
            }
            if let Some(cur) = self.cur.as_mut() {
                let data = std::mem::take(&mut cur.pending);
                if data.is_empty() {
                    // Empty file (frame 0 had nothing).
                    self.finish_file(0);
                    continue;
                }
                let next = match Self::read_chunk(cur, self.chunk_size) {
                    Ok(v) => v,
                    Err(e) => {
                        let name = self.shared.lock().unwrap().entries[cur.entry as usize].path.clone();
                        self.fail(FormatError::Other(format!("Couldn't read \"{name}\": {e}")));
                        return None;
                    }
                };
                let job = Job {
                    gidx: self.next_gidx,
                    entry: cur.entry,
                    chunk: cur.chunk,
                    data,
                    store_only: cur.store_only,
                    use_dict: cur.use_dict && self.have_dict,
                };
                cur.chunk += 1;
                let last = next.is_empty();
                cur.pending = next;
                self.next_gidx += 1;
                if last {
                    let frames = cur.chunk;
                    self.finish_file(frames);
                }
                return Some(job);
            }
            let item = self.items.next()?;
            if item.is_dir {
                self.shared.lock().unwrap().entries.push(EntryRec {
                    path: item.rel,
                    is_dir: true,
                    size: 0,
                    mtime: item.mtime,
                    attrs: item.attrs,
                    first_frame: 0,
                    frame_count: 0,
                    hash: [0; 32],
                });
                continue;
            }
            match File::open(fs_path(&item.path)) {
                Err(e) => {
                    self.shared.lock().unwrap().skipped.push((item.path.display().to_string(), e.to_string()));
                }
                Ok(file) => {
                    let media = is_media_name(item.rel.rsplit('/').next().unwrap_or(""));
                    let entry = {
                        let mut s = self.shared.lock().unwrap();
                        s.entries.push(EntryRec {
                            path: item.rel,
                            is_dir: false,
                            size: 0,
                            mtime: item.mtime,
                            attrs: item.attrs,
                            first_frame: self.next_gidx,
                            frame_count: 0,
                            hash: [0; 32],
                        });
                        (s.entries.len() - 1) as u32
                    };
                    let mut cur = CurFile {
                        file,
                        entry,
                        hasher: crypto::Hasher::new(),
                        chunk: 0,
                        size: 0,
                        pending: Vec::new(),
                        store_only: self.smart && media,
                        use_dict: item.size < SMALL_FILE && !media,
                        first_frame: self.next_gidx,
                        hint: (item.size as usize).saturating_add(1),
                    };
                    match Self::read_chunk(&mut cur, self.chunk_size) {
                        Ok(v) => cur.pending = v,
                        Err(e) => {
                            // Nothing was emitted for this file yet: drop its entry and skip it.
                            let mut s = self.shared.lock().unwrap();
                            let ent = s.entries.pop();
                            s.skipped.push((item.path.display().to_string(), e.to_string()));
                            drop(ent);
                            continue;
                        }
                    }
                    self.cur = Some(cur);
                }
            }
        }
    }
}

struct Done {
    bytes: Vec<u8>,
    rec: FrameRec,
    micros: u64,
}

fn seal_err(e: crypto::CryptoError) -> String {
    e.to_string()
}

fn queue_depth(threads: usize, chunk: usize) -> usize {
    let by_mem = ((384usize << 20) / chunk.max(1)).max(threads);
    (threads * 2).min(by_mem).max(2)
}

pub fn create(output: &Path, sources: &[PathBuf], opts: &WriteOptions, obs: &dyn Observer) -> Result<WriteReport, FormatError> {
    if sources.is_empty() {
        return Err(FormatError::Other("There is nothing to add to the archive.".into()));
    }
    if opts.chunk_size < 1024 || opts.chunk_size as u64 > MAX_CHUNK_SIZE as u64 {
        return Err(FormatError::Other("The block size must be between 1 KiB and 64 MiB.".into()));
    }
    if matches!(opts.password.as_deref(), Some("")) {
        return Err(FormatError::Other("The password is empty. Type a password or turn encryption off.".into()));
    }
    let started = Instant::now();
    let part = part_path(output);
    let job = format!("pack:{}", output.file_name().and_then(|n| n.to_str()).unwrap_or("archive"));
    obs.telemetry(Telemetry::JobStart {
        job: job.clone(),
        ts_ms: now_ms(),
        threads: if opts.threads == 0 { cores() } else { opts.threads },
        chunk_size: opts.chunk_size,
        detail: format!("{} level {}{}", opts.codec.name(), opts.level, if opts.password.is_some() { ", encrypted" } else { "" }),
    });
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(fs_path(parent));
        }
    }
    let result = write_archive(&part, sources, opts, obs, &job);
    let result = result.and_then(|rep| {
        fs::rename(fs_path(&part), fs_path(output)).map_err(|e| FormatError::Other(format!("Couldn't finish writing the archive: {e}")))?;
        Ok(rep)
    });
    match result {
        Ok(mut rep) => {
            rep.millis = started.elapsed().as_millis() as u64;
            obs.telemetry(Telemetry::JobEnd { job, ts_ms: now_ms(), bytes_in: rep.bytes_in, bytes_out: rep.bytes_out, millis: rep.millis, ok: true });
            Ok(rep)
        }
        Err(e) => {
            let _ = fs::remove_file(fs_path(&part));
            obs.telemetry(Telemetry::JobEnd { job, ts_ms: now_ms(), bytes_in: 0, bytes_out: 0, millis: started.elapsed().as_millis() as u64, ok: false });
            Err(e)
        }
    }
}

fn io_err(e: std::io::Error) -> FormatError {
    FormatError::Io(e)
}

fn write_archive(part: &Path, sources: &[PathBuf], opts: &WriteOptions, obs: &dyn Observer, job: &str) -> Result<WriteReport, FormatError> {
    let threads = if opts.threads == 0 { cores() } else { opts.threads };
    let chunk = opts.chunk_size;
    let mut skipped = Vec::new();
    let items = walk(sources, &mut skipped, obs)?;

    // Key setup.
    let crypt: Option<Crypt> = match opts.password.as_deref() {
        None => None,
        Some(pw) => {
            let kdf = opts.kdf.clone().unwrap_or_else(crypto::KdfParams::recommended);
            let t = Instant::now();
            let master = crypto::derive_key(pw, &kdf).map_err(|e| FormatError::Other(e.to_string()))?;
            obs.telemetry(Telemetry::Kdf {
                job: job.to_string(),
                ts_ms: now_ms(),
                algorithm: "argon2id".into(),
                m_cost_kib: kdf.m_cost_kib,
                t_cost: kdf.t_cost,
                p_cost: kdf.p_cost,
                millis: t.elapsed().as_millis() as u64,
            });
            let mut dn = [0u8; 24];
            let mut inn = [0u8; 24];
            let n = opts.aead.nonce_len();
            dn[..n].copy_from_slice(&crypto::random_nonce(opts.aead));
            inn[..n].copy_from_slice(&crypto::random_nonce(opts.aead));
            Some(Crypt {
                aead: opts.aead,
                data_key: crypto::subkey(&master, "vaultzip 2026 data key"),
                index_key: crypto::subkey(&master, "vaultzip 2026 index key"),
                data_nonce: dn,
                index_nonce: inn,
                key_check: crypto::key_check(&master),
                kdf,
            })
        }
    };

    if obs.cancelled() {
        return Err(FormatError::Cancelled);
    }

    // Dictionary for many small files.
    let level = opts.codec.clamp_level(opts.level);
    let mut dict: Option<Dictionary> = None;
    if opts.dictionary && opts.codec == Codec::Zstd {
        let small: Vec<&WalkItem> = items
            .iter()
            .filter(|i| !i.is_dir && i.size > 0 && i.size < SMALL_FILE && !is_media_name(i.rel.rsplit('/').next().unwrap_or("")))
            .collect();
        if small.len() >= 32 {
            let step = (small.len() / 2000).max(1);
            let mut samples: Vec<Vec<u8>> = Vec::new();
            let mut total = 0usize;
            for it in small.iter().step_by(step) {
                if total > 32 << 20 {
                    break;
                }
                if let Ok(mut f) = File::open(fs_path(&it.path)) {
                    let mut v = Vec::new();
                    if (&mut f).take(SMALL_FILE).read_to_end(&mut v).is_ok() && !v.is_empty() {
                        total += v.len();
                        samples.push(v);
                    }
                }
            }
            if samples.len() >= 32 {
                let refs: Vec<&[u8]> = samples.iter().map(|v| v.as_slice()).collect();
                if let Ok(Some(d)) = vaultzip_codec::train_dictionary(&refs, DICT_MAX) {
                    if d.id != 0 && !d.bytes.is_empty() {
                        dict = Some(d);
                    }
                }
            }
        }
    }

    // Header.
    let mut flags = 0u32;
    let names_hidden = crypt.is_some() && opts.encrypt_names;
    let listing = crypt.is_some() && !opts.encrypt_names;
    if crypt.is_some() {
        flags |= FLAG_ENCRYPTED;
    }
    if names_hidden {
        flags |= FLAG_NAMES_HIDDEN;
    }
    if listing {
        flags |= FLAG_LISTING;
    }
    let tag = crypt.as_ref().map(|c| c.aead.tag_len() as u32).unwrap_or(0);
    let (dict_stored_len, dict_raw_len, dict_id) = match &dict {
        Some(d) => {
            flags |= FLAG_DICT;
            (d.bytes.len() as u32 + tag, d.bytes.len() as u32, d.id)
        }
        None => (0, 0, 0),
    };
    let mut hdr = Header {
        major: VERSION_MAJOR,
        minor: VERSION_MINOR,
        flags,
        header_len: HEADER_SIZE as u32,
        codec: opts.codec as u8,
        level: level.clamp(-128, 127) as i8,
        aead: crypt.as_ref().map(|c| c.aead as u8).unwrap_or(0),
        kdf: crypt.as_ref().map(|_| 1).unwrap_or(0),
        chunk_size: chunk as u32,
        created: unix_secs(std::time::SystemTime::now()),
        writer: WRITER.to_string(),
        m_cost: 0,
        t_cost: 0,
        p_cost: 0,
        salt: [0; 16],
        key_check: [0; 16],
        data_nonce: [0; 24],
        index_nonce: [0; 24],
        dict_id,
        dict_stored_len,
        dict_raw_len,
        digest: [0; 32],
        digest_ok: true,
    };
    if let Some(c) = &crypt {
        hdr.m_cost = c.kdf.m_cost_kib;
        hdr.t_cost = c.kdf.t_cost;
        hdr.p_cost = c.kdf.p_cost;
        hdr.salt = c.kdf.salt;
        hdr.key_check = c.key_check;
        hdr.data_nonce = c.data_nonce;
        hdr.index_nonce = c.index_nonce;
    }
    let hbytes = hdr.encode();
    let header_digest: [u8; 32] = hbytes[224..256].try_into().unwrap();

    let file = File::create(fs_path(part)).map_err(io_err)?;
    let mut out = BufWriter::with_capacity(1 << 20, file);
    out.write_all(&hbytes).map_err(io_err)?;
    let mut pos = HEADER_SIZE as u64;
    if let Some(d) = &dict {
        let stored = match &crypt {
            Some(c) => {
                let nonce = crypto::chunk_nonce(&c.data_nonce[..c.aead.nonce_len()], DICT_NONCE_COUNTER);
                let mut aad = b"VZDICT".to_vec();
                aad.extend_from_slice(&header_digest);
                crypto::seal(c.aead, &c.data_key, &nonce, &aad, &d.bytes).map_err(|e| FormatError::Other(e.to_string()))?
            }
            None => d.bytes.clone(),
        };
        out.write_all(&stored).map_err(io_err)?;
        pos += stored.len() as u64;
    }

    let shared = Mutex::new(Shared { entries: Vec::new(), skipped, fatal: None });
    let source = Source {
        items: items.into_iter(),
        shared: &shared,
        obs,
        chunk_size: chunk,
        smart: opts.smart_store,
        have_dict: dict.is_some(),
        cur: None,
        next_gidx: 0,
    };
    let cfg = PipelineConfig { threads, chunk_size: chunk, queue_depth: queue_depth(threads, chunk), job: job.to_string() };
    let codec = opts.codec;
    let smart = opts.smart_store;
    let crypt_ref = crypt.as_ref();
    let dict_ref = dict.as_ref();

    let work = |_idx: u64, j: Job| -> Result<Done, String> {
        if obs.cancelled() {
            return Err("Cancelled".into());
        }
        let t = Instant::now();
        let raw_len = j.data.len();
        let hash = crypto::blake3(&j.data);
        let (payload, info): (Vec<u8>, FrameInfo) = if codec == Codec::Store || j.store_only {
            (j.data, FrameInfo { codec: Codec::Store, level: 0, raw_len: raw_len as u64, packed_len: raw_len as u64, dict_id: None })
        } else if let (true, Some(d)) = (j.use_dict, dict_ref) {
            vaultzip_codec::compress_with_dict(level, d, &j.data).map_err(|e| e.to_string())?
        } else if smart {
            vaultzip_codec::compress_auto(codec, level, &j.data).map_err(|e| e.to_string())?
        } else {
            vaultzip_codec::compress(codec, level, &j.data).map_err(|e| e.to_string())?
        };
        let dict_used = if info.codec == Codec::Zstd { info.dict_id.unwrap_or(0) } else { 0 };
        let sealed_len = payload.len() as u64 + tag as u64;
        if sealed_len > u32::MAX as u64 {
            return Err("a block is too large".into());
        }
        let fh = FrameHeader {
            entry: j.entry,
            chunk: j.chunk,
            codec: info.codec as u8,
            level: info.level.clamp(-128, 127) as i8,
            flags: if crypt_ref.is_some() { FRAME_SEALED } else { FRAME_HASH },
            raw_len: raw_len as u32,
            packed_len: sealed_len as u32,
            dict_id: dict_used,
            hash: if crypt_ref.is_some() { [0; 32] } else { hash },
        };
        let hb = fh.encode();
        let mut bytes = Vec::with_capacity(FRAME_HEADER_SIZE + sealed_len as usize);
        bytes.extend_from_slice(&hb);
        match crypt_ref {
            Some(c) => {
                let nonce = crypto::chunk_nonce(&c.data_nonce[..c.aead.nonce_len()], j.gidx);
                let mut aad = Vec::with_capacity(96);
                aad.extend_from_slice(&hb);
                aad.extend_from_slice(&header_digest);
                let sealed = crypto::seal(c.aead, &c.data_key, &nonce, &aad, &payload).map_err(seal_err)?;
                bytes.extend_from_slice(&sealed);
            }
            None => bytes.extend_from_slice(&payload),
        }
        Ok(Done {
            bytes,
            rec: FrameRec {
                offset: 0,
                packed: sealed_len as u32,
                raw: raw_len as u32,
                codec: info.codec as u8,
                level: fh.level,
                dict_id: dict_used,
                hash,
            },
            micros: t.elapsed().as_micros() as u64,
        })
    };

    let mut frames: Vec<FrameRec> = Vec::new();
    let mut sink_err: Option<std::io::Error> = None;
    let mut chunks = 0u64;
    let res = map_ordered(source, &cfg, obs, work, |mut d: Done, timing| {
        if obs.cancelled() {
            return Err("Cancelled".into());
        }
        d.rec.offset = pos;
        if let Err(e) = out.write_all(&d.bytes) {
            let m = e.to_string();
            sink_err = Some(e);
            return Err(m);
        }
        pos += d.bytes.len() as u64;
        obs.bytes(d.rec.raw as u64);
        obs.telemetry(Telemetry::Chunk {
            job: job.to_string(),
            ts_ms: now_ms(),
            stream: 0,
            index: frames.len() as u64,
            thread: timing.thread,
            raw: d.rec.raw as u64,
            packed: d.rec.packed as u64,
            micros: d.micros,
            codec: Codec::from_u8(d.rec.codec).map(|c| c.name()).unwrap_or("?").to_string(),
            level: d.rec.level as i32,
            queue: timing.queue,
        });
        chunks += 1;
        frames.push(d.rec);
        Ok(())
    });
    let fatal = shared.lock().unwrap().fatal.take();
    if let Some(f) = fatal {
        return Err(f);
    }
    if let Some(e) = sink_err {
        return Err(FormatError::Io(e));
    }
    match res {
        Ok(_) => {}
        Err(PipelineError::Cancelled) => return Err(FormatError::Cancelled),
        Err(PipelineError::Io(e)) => return Err(FormatError::Io(e)),
        Err(PipelineError::Work { msg, .. }) | Err(PipelineError::Sink(msg)) => {
            return Err(if msg == "Cancelled" { FormatError::Cancelled } else { FormatError::Other(msg) });
        }
    }
    if obs.cancelled() {
        return Err(FormatError::Cancelled);
    }

    let sh = shared.into_inner().unwrap();
    let entries = sh.entries;
    if entries.len() as u64 > MAX_ENTRIES || frames.len() as u64 > MAX_FRAMES {
        return Err(FormatError::Other("That's more files than one archive can hold.".into()));
    }
    let mut files = 0u64;
    let mut dirs = 0u64;
    let mut bytes_in = 0u64;
    for e in &entries {
        if e.is_dir {
            dirs += 1;
        } else {
            files += 1;
            bytes_in += e.size;
        }
    }

    // Index.
    let index_raw = serialize_index(&entries, &frames);
    let (zi, _) = vaultzip_codec::compress(Codec::Zstd, 3, &index_raw).map_err(|e| FormatError::Other(e.to_string()))?;
    let index_stored = match &crypt {
        Some(c) => {
            let nonce = crypto::chunk_nonce(&c.index_nonce[..c.aead.nonce_len()], 0);
            let mut aad = b"VZIDX".to_vec();
            aad.extend_from_slice(&header_digest);
            crypto::seal(c.aead, &c.index_key, &nonce, &aad, &zi).map_err(|e| FormatError::Other(e.to_string()))?
        }
        None => zi,
    };
    let mut tr = Trailer {
        index_offset: pos,
        index_len: index_stored.len() as u64,
        index_raw_len: index_raw.len() as u64,
        entry_count: entries.len() as u64,
        frame_count: frames.len() as u64,
        total_raw: bytes_in,
        index_digest: crypto::blake3(&index_stored),
        ..Default::default()
    };
    out.write_all(&index_stored).map_err(io_err)?;
    pos += index_stored.len() as u64;
    if listing {
        let lraw = serialize_listing(&entries);
        let (lz, _) = vaultzip_codec::compress(Codec::Zstd, 3, &lraw).map_err(|e| FormatError::Other(e.to_string()))?;
        tr.listing_offset = pos;
        tr.listing_len = lz.len() as u64;
        tr.listing_raw_len = lraw.len() as u64;
        tr.listing_digest = crypto::blake3(&lz);
        out.write_all(&lz).map_err(io_err)?;
        pos += lz.len() as u64;
    }
    out.write_all(&tr.encode()).map_err(io_err)?;
    pos += TRAILER_SIZE as u64;
    out.flush().map_err(io_err)?;
    let file = out.into_inner().map_err(|e| FormatError::Io(e.into_error()))?;
    file.sync_all().map_err(io_err)?;
    drop(file);

    Ok(WriteReport { files, dirs, bytes_in, bytes_out: pos, chunks, millis: 0, skipped: sh.skipped })
}
