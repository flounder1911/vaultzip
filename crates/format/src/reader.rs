//! Opening, extracting, streaming and testing.
use crate::index::*;
use crate::layout::*;
use crate::util::*;
use crate::{Entry, ExtractReport, FormatError, TestReport};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;
use vaultzip_codec::{Codec, Dictionary};
use vaultzip_crypto::{self as crypto, AeadKind, Key};
use vaultzip_io_pipeline::{cores, map_ordered, now_ms, Observer, PipelineConfig, PipelineError, Telemetry};

pub struct Archive {
    pub(crate) file: File,
    pub(crate) path: PathBuf,
    pub(crate) header: Header,
    pub(crate) aead: Option<AeadKind>,
    pub(crate) data_key: Option<Key>,
    pub(crate) entries: Vec<Entry>,
    /// (first frame, frame count) per entry.
    pub(crate) spans: Vec<(u64, u32)>,
    pub(crate) hashes: Vec<[u8; 32]>,
    pub(crate) frames: Vec<FrameRec>,
    pub(crate) dict: Option<Dictionary>,
}

pub(crate) fn read_header(file: &File, size: u64) -> Result<Header, FormatError> {
    let mut magic = [0u8; 8];
    if size < 8 || read_exact_at(file, &mut magic, 0).is_err() || magic != MAGIC {
        return Err(FormatError::NotVzip);
    }
    if size < (HEADER_SIZE + TRAILER_SIZE) as u64 {
        return corrupt("the file is too short to be a complete archive");
    }
    let mut hb = [0u8; HEADER_SIZE];
    read_exact_at(file, &mut hb, 0)?;
    let h = Header::decode(&hb);
    if h.major != VERSION_MAJOR {
        return Err(FormatError::UnsupportedVersion(h.major));
    }
    Ok(h)
}

pub(crate) fn read_trailer(file: &File, size: u64) -> Result<Trailer, FormatError> {
    let mut tb = [0u8; TRAILER_SIZE];
    read_exact_at(file, &mut tb, size - TRAILER_SIZE as u64)?;
    match Trailer::decode(&tb) {
        None => corrupt("the end of the archive is missing or damaged (was the file cut short?)"),
        Some((_, false)) => corrupt("the archive's trailer checksum doesn't match"),
        Some((t, true)) => Ok(t),
    }
}

fn codec_err(e: vaultzip_codec::CodecError) -> FormatError {
    FormatError::Corrupt(e.to_string())
}

impl Archive {
    /// `PasswordNeeded` if encrypted and no password; `WrongPassword` if the key check fails.
    pub fn open(path: &Path, password: Option<&str>) -> Result<Archive, FormatError> {
        let file = File::open(fs_path(path))?;
        let size = file.metadata()?.len();
        let hdr = read_header(&file, size)?;
        hdr.validate(size)?;
        let mut aead = None;
        let mut data_key = None;
        let mut index_key = None;
        if hdr.encrypted() {
            let Some(pw) = password else { return Err(FormatError::PasswordNeeded) };
            let kind = AeadKind::from_u8(hdr.aead).ok_or_else(|| FormatError::Corrupt("unknown cipher".into()))?;
            let kdf = crypto::KdfParams { m_cost_kib: hdr.m_cost, t_cost: hdr.t_cost, p_cost: hdr.p_cost, salt: hdr.salt };
            if kdf.validate().is_err() {
                return corrupt("the archive's key settings are out of range");
            }
            let master = crypto::derive_key(pw, &kdf).map_err(|e| FormatError::Other(e.to_string()))?;
            if crypto::key_check(&master) != hdr.key_check {
                return Err(FormatError::WrongPassword);
            }
            data_key = Some(crypto::subkey(&master, "vaultzip 2026 data key"));
            index_key = Some(crypto::subkey(&master, "vaultzip 2026 index key"));
            aead = Some(kind);
        }
        let data_start = HEADER_SIZE as u64 + hdr.dict_stored_len as u64;
        let tr = read_trailer(&file, size)?;
        tr.validate(size, data_start, hdr.has_listing())?;

        // Index.
        let mut stored = vec![0u8; tr.index_len as usize];
        read_exact_at(&file, &mut stored, tr.index_offset)?;
        if crypto::blake3(&stored) != tr.index_digest {
            return corrupt("the index doesn't match its checksum");
        }
        let zi = match (&aead, &index_key) {
            (Some(k), Some(key)) => {
                let nonce = crypto::chunk_nonce(&hdr.index_nonce[..k.nonce_len()], 0);
                let mut aad = b"VZIDX".to_vec();
                aad.extend_from_slice(&hdr.digest);
                crypto::open(*k, key, &nonce, &aad, &stored)
                    .map_err(|_| FormatError::Corrupt("the index failed its authentication check, so it was changed or damaged".into()))?
            }
            _ => stored,
        };
        let raw = vaultzip_codec::decompress(Codec::Zstd, &zi, tr.index_raw_len as usize).map_err(codec_err)?;
        drop(zi);
        let (erecs, frecs) = parse_index(&raw, tr.entry_count, tr.frame_count)?;
        drop(raw);
        validate_index(&erecs, &frecs, hdr.chunk_size, data_start, tr.index_offset, hdr.dict_id)?;

        // Dictionary.
        let dict = if hdr.dict_stored_len > 0 {
            let mut d = vec![0u8; hdr.dict_stored_len as usize];
            read_exact_at(&file, &mut d, HEADER_SIZE as u64)?;
            let bytes = match (&aead, &data_key) {
                (Some(k), Some(key)) => {
                    let nonce = crypto::chunk_nonce(&hdr.data_nonce[..k.nonce_len()], DICT_NONCE_COUNTER);
                    let mut aad = b"VZDICT".to_vec();
                    aad.extend_from_slice(&hdr.digest);
                    crypto::open(*k, key, &nonce, &aad, &d)
                        .map_err(|_| FormatError::Corrupt("the compression dictionary failed its authentication check".into()))?
                }
                _ => d,
            };
            if bytes.len() != hdr.dict_raw_len as usize {
                return corrupt("the compression dictionary has the wrong size");
            }
            if let Some(id) = vaultzip_codec::dictionary_id(&bytes) {
                if id != hdr.dict_id {
                    return corrupt("the compression dictionary doesn't match its id");
                }
            }
            Some(Dictionary { id: hdr.dict_id, bytes })
        } else {
            None
        };

        let mut entries = Vec::with_capacity(erecs.len());
        let mut spans = Vec::with_capacity(erecs.len());
        let mut hashes = Vec::with_capacity(erecs.len());
        for e in erecs {
            let first = e.first_frame;
            let packed: u64 = if e.is_dir {
                0
            } else {
                frecs[first as usize..first as usize + e.frame_count as usize].iter().map(|f| f.packed as u64).sum()
            };
            spans.push((first, e.frame_count));
            hashes.push(e.hash);
            entries.push(Entry {
                path: e.path,
                is_dir: e.is_dir,
                size: e.size,
                packed,
                mtime: if e.mtime == NO_MTIME { None } else { Some(e.mtime) },
                attrs: e.attrs,
                chunks: e.frame_count,
                blake3: if e.is_dir { None } else { Some(crypto::hex(&e.hash)) },
            });
        }
        Ok(Archive { file, path: path.to_path_buf(), header: hdr, aead, data_key, entries, spans, hashes, frames: frecs, dict })
    }

    pub fn entries(&self) -> &[Entry] { &self.entries }
    pub fn encrypted(&self) -> bool { self.header.encrypted() }
    pub fn names_encrypted(&self) -> bool { self.header.names_hidden() }

    /// Read, authenticate, decompress and hash-check frame `g` (belonging to `entry`, chunk `chunk`).
    pub(crate) fn decode_frame(&self, g: u64, entry: usize, chunk: u32) -> Result<Vec<u8>, FormatError> {
        let rec = &self.frames[g as usize];
        let total = FRAME_HEADER_SIZE + rec.packed as usize;
        let mut buf = vec![0u8; total];
        read_exact_at(&self.file, &mut buf, rec.offset)
            .map_err(|_| FormatError::Corrupt("the archive is shorter than its index says".into()))?;
        let Some((fh, ok)) = FrameHeader::decode(&buf) else {
            return corrupt("a data block header is damaged");
        };
        if !ok {
            return corrupt("a data block header doesn't match its checksum");
        }
        if fh.entry as usize != entry
            || fh.chunk != chunk
            || fh.raw_len != rec.raw
            || fh.packed_len != rec.packed
            || fh.codec != rec.codec
            || fh.dict_id != rec.dict_id
            || fh.level != rec.level
        {
            return corrupt("a data block header disagrees with the index");
        }
        let codec = Codec::from_u8(rec.codec).ok_or_else(|| FormatError::Corrupt("unknown compression method".into()))?;
        let sealed = fh.flags & FRAME_SEALED != 0;
        if sealed != self.header.encrypted() {
            return corrupt("a data block's encryption doesn't match the archive");
        }
        let packed_plain: Vec<u8>;
        let payload: &[u8] = if let (Some(k), Some(key)) = (&self.aead, &self.data_key) {
            let nonce = crypto::chunk_nonce(&self.header.data_nonce[..k.nonce_len()], g);
            let mut aad = Vec::with_capacity(96);
            aad.extend_from_slice(&buf[..FRAME_HEADER_SIZE]);
            aad.extend_from_slice(&self.header.digest);
            packed_plain = crypto::open(*k, key, &nonce, &aad, &buf[FRAME_HEADER_SIZE..])
                .map_err(|_| FormatError::Corrupt("a data block failed its authentication check, so it was changed or damaged".into()))?;
            &packed_plain
        } else {
            if fh.flags & FRAME_HASH != 0 && fh.hash != rec.hash {
                return corrupt("a data block's checksum disagrees with the index");
            }
            &buf[FRAME_HEADER_SIZE..]
        };
        let raw = match (codec, rec.dict_id) {
            (Codec::Zstd, id) if id != 0 => match &self.dict {
                Some(d) => vaultzip_codec::decompress_with_dict(d, payload, rec.raw as usize),
                None => return corrupt("a data block needs a dictionary the archive doesn't have"),
            },
            _ => vaultzip_codec::decompress(codec, payload, rec.raw as usize),
        }
        .map_err(codec_err)?;
        if crypto::blake3(&raw) != rec.hash {
            return corrupt("a data block doesn't match its checksum");
        }
        Ok(raw)
    }

    fn pipe_cfg(&self, job: &str) -> PipelineConfig {
        let threads = cores();
        let chunk = self.header.chunk_size as usize;
        let by_mem = ((384usize << 20) / chunk.max(1)).max(threads);
        PipelineConfig { threads, chunk_size: chunk, queue_depth: (threads * 2).min(by_mem).max(2), job: job.to_string() }
    }

    fn job_name(&self, verb: &str) -> String {
        format!("{verb}:{}", self.path.file_name().and_then(|n| n.to_str()).unwrap_or("archive"))
    }

    /// Extract everything under `dest` (entry paths are re-checked for traversal).
    pub fn extract(&self, dest: &Path, overwrite: bool, obs: &dyn Observer) -> Result<ExtractReport, FormatError> {
        let target = |_: usize, e: &Entry| -> Option<PathBuf> {
            if !safe_entry_path(&e.path) {
                return None;
            }
            let mut p = dest.to_path_buf();
            for c in e.path.split('/') {
                p.push(c);
            }
            Some(p)
        };
        self.extract_to(&target, overwrite, obs)
    }

    pub fn extract_to(
        &self,
        target: &(dyn Fn(usize, &Entry) -> Option<PathBuf> + Sync),
        overwrite: bool,
        obs: &dyn Observer,
    ) -> Result<ExtractReport, FormatError> {
        let started = Instant::now();
        let job = self.job_name("unpack");
        let mut report = ExtractReport::default();
        obs.telemetry(Telemetry::JobStart {
            job: job.clone(),
            ts_ms: now_ms(),
            threads: cores(),
            chunk_size: self.header.chunk_size as usize,
            detail: format!("{} entries", self.entries.len()),
        });
        let r = self.extract_inner(target, overwrite, obs, &job, &mut report);
        report.millis = started.elapsed().as_millis() as u64;
        obs.telemetry(Telemetry::JobEnd {
            job,
            ts_ms: now_ms(),
            bytes_in: 0,
            bytes_out: report.bytes,
            millis: report.millis,
            ok: r.is_ok(),
        });
        r.map(|_| report)
    }

    fn extract_inner(
        &self,
        target: &(dyn Fn(usize, &Entry) -> Option<PathBuf> + Sync),
        overwrite: bool,
        obs: &dyn Observer,
        job: &str,
        report: &mut ExtractReport,
    ) -> Result<(), FormatError> {
        let mut list: Vec<usize> = Vec::new();
        let mut dests: Vec<PathBuf> = Vec::new();
        let mut dir_fix: Vec<(PathBuf, Option<i64>)> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if obs.cancelled() {
                return Err(FormatError::Cancelled);
            }
            let Some(d) = target(i, e) else { continue };
            let d = fs_path(&d);
            if e.is_dir {
                match fs::create_dir_all(&d) {
                    Ok(_) => {
                        report.dirs += 1;
                        dir_fix.push((d, e.mtime));
                    }
                    Err(err) => report.errors.push((e.path.clone(), err.to_string())),
                }
                continue;
            }
            if !overwrite && fs::symlink_metadata(&d).is_ok() {
                report.skipped += 1;
                continue;
            }
            list.push(i);
            dests.push(d);
        }

        let slot: Mutex<Option<FormatError>> = Mutex::new(None);
        let fail = |e: FormatError| -> String {
            let mut s = slot.lock().unwrap();
            let m = e.to_string();
            if s.is_none() {
                *s = Some(e);
            }
            m
        };

        struct Out {
            pos: usize,
            k: u32,
            kind: Kind,
            micros: u64,
            raw: u64,
            packed: u64,
            codec: u8,
            level: i8,
        }
        enum Kind {
            Wrote,
            Skipped,
            FsError(String),
            Chunk(Vec<u8>),
        }

        let work = |_i: u64, j: Job| -> Result<Out, String> {
            if obs.cancelled() {
                return Err(fail(FormatError::Cancelled));
            }
            let t = Instant::now();
            let e = &self.entries[j.entry];
            let (first, count) = self.spans[j.entry];
            let (packed, codec, level) = if count > 0 {
                let r = &self.frames[(first + j.k as u64) as usize];
                (r.packed as u64, r.codec, r.level)
            } else {
                (0, 0, 0)
            };
            let data = if count == 0 {
                Vec::new()
            } else {
                self.decode_frame(first + j.k as u64, j.entry, j.k).map_err(|e| fail(e))?
            };
            let raw = data.len() as u64;
            let kind = if j.count <= 1 {
                if crypto::blake3(&data) != self.hashes[j.entry] {
                    return Err(fail(FormatError::Corrupt(format!("\"{}\" doesn't match its checksum", e.path))));
                }
                match write_whole(&dests[j.pos], e, &data, overwrite) {
                    Ok(true) => {
                        obs.file_written(&dests[j.pos]);
                        obs.file_done();
                        Kind::Wrote
                    }
                    Ok(false) => Kind::Skipped,
                    Err(err) => Kind::FsError(err.to_string()),
                }
            } else {
                Kind::Chunk(data)
            };
            Ok(Out { pos: j.pos, k: j.k, kind, micros: t.elapsed().as_micros() as u64, raw, packed, codec, level })
        };

        struct Big {
            pos: usize,
            part: PartFile,
            hasher: crypto::Hasher,
        }
        let mut big: Option<Big> = None;
        let mut bad_pos: Option<usize> = None;
        let mut chunk_no = 0u64;
        let walker = Walker { list: &list, spans: &self.spans, pos: 0, k: 0 };
        let cfg = self.pipe_cfg(job);
        let res = map_ordered(walker, &cfg, obs, work, |o: Out, timing| {
            if obs.cancelled() {
                return Err(fail(FormatError::Cancelled));
            }
            let entry = list[o.pos];
            let e = &self.entries[entry];
            obs.telemetry(Telemetry::Chunk {
                job: job.to_string(),
                ts_ms: now_ms(),
                stream: entry as u64,
                index: chunk_no,
                thread: timing.thread,
                raw: o.raw,
                packed: o.packed,
                micros: o.micros,
                codec: Codec::from_u8(o.codec).map(|c| c.name()).unwrap_or("store").to_string(),
                level: o.level as i32,
                queue: timing.queue,
            });
            chunk_no += 1;
            match o.kind {
                Kind::Wrote => {
                    report.files += 1;
                    report.bytes += e.size;
                    obs.bytes(o.raw);
                }
                Kind::Skipped => report.skipped += 1,
                Kind::FsError(m) => report.errors.push((e.path.clone(), m)),
                Kind::Chunk(data) => {
                    if bad_pos == Some(o.pos) {
                        return Ok(());
                    }
                    let count = self.spans[entry].1;
                    if o.k == 0 {
                        match PartFile::create(&dests[o.pos], e.attrs) {
                            Ok(part) => big = Some(Big { pos: o.pos, part, hasher: crypto::Hasher::new() }),
                            Err(err) => {
                                report.errors.push((e.path.clone(), err.to_string()));
                                bad_pos = Some(o.pos);
                                return Ok(());
                            }
                        }
                    }
                    let Some(b) = big.as_mut().filter(|b| b.pos == o.pos) else {
                        return Err(fail(FormatError::Other("internal error: data blocks arrived out of order".into())));
                    };
                    if let Err(err) = b.part.write(&data) {
                        report.errors.push((e.path.clone(), err.to_string()));
                        bad_pos = Some(o.pos);
                        big = None;
                        return Ok(());
                    }
                    b.hasher.update(&data);
                    obs.bytes(o.raw);
                    if o.k + 1 == count {
                        let b = big.take().unwrap();
                        if b.hasher.finalize() != self.hashes[entry] {
                            return Err(fail(FormatError::Corrupt(format!("\"{}\" doesn't match its checksum", e.path))));
                        }
                        match b.part.finish(&dests[o.pos], e.mtime, overwrite) {
                            Ok(true) => {
                                report.files += 1;
                                report.bytes += e.size;
                                obs.file_written(&dests[o.pos]);
                                obs.file_done();
                            }
                            Ok(false) => report.skipped += 1,
                            Err(err) => report.errors.push((e.path.clone(), err.to_string())),
                        }
                    }
                }
            }
            Ok(())
        });
        drop(big);
        finish_pipeline(&slot, res)?;

        for (d, m) in dir_fix {
            set_dir_mtime(&d, m);
        }
        Ok(())
    }

    /// Stream one entry's bytes (verified) into `out`. Returns the byte count.
    pub fn read_entry(&self, index: usize, out: &mut dyn Write, obs: &dyn Observer) -> Result<u64, FormatError> {
        let Some(e) = self.entries.get(index) else {
            return Err(FormatError::Other("That entry isn't in the archive.".into()));
        };
        if e.is_dir {
            return Ok(0);
        }
        let slot: Mutex<Option<FormatError>> = Mutex::new(None);
        let fail = |e: FormatError| -> String {
            let mut s = slot.lock().unwrap();
            let m = e.to_string();
            if s.is_none() {
                *s = Some(e);
            }
            m
        };
        let list = [index];
        let walker = Walker { list: &list, spans: &self.spans, pos: 0, k: 0 };
        let cfg = self.pipe_cfg(&self.job_name("read"));
        let first = self.spans[index].0;
        let mut hasher = crypto::Hasher::new();
        let mut total = 0u64;
        let res = map_ordered(
            walker,
            &cfg,
            obs,
            |_i, j: Job| -> Result<Vec<u8>, String> {
                if obs.cancelled() {
                    return Err(fail(FormatError::Cancelled));
                }
                if j.count == 0 {
                    return Ok(Vec::new());
                }
                self.decode_frame(first + j.k as u64, index, j.k).map_err(&fail)
            },
            |data: Vec<u8>, _t| {
                hasher.update(&data);
                if let Err(err) = out.write_all(&data) {
                    return Err(fail(FormatError::Io(err)));
                }
                total += data.len() as u64;
                obs.bytes(data.len() as u64);
                Ok(())
            },
        );
        finish_pipeline(&slot, res)?;
        if hasher.finalize() != self.hashes[index] {
            return Err(FormatError::Corrupt(format!("\"{}\" doesn't match its checksum", e.path)));
        }
        obs.file_done();
        Ok(total)
    }

    /// Decode and verify every frame (AEAD tags, BLAKE3) without writing anything.
    pub fn test(&self, obs: &dyn Observer) -> Result<TestReport, FormatError> {
        let started = Instant::now();
        let mut rep = TestReport::default();
        let slot: Mutex<Option<FormatError>> = Mutex::new(None);
        let fail = |e: FormatError| -> String {
            let mut s = slot.lock().unwrap();
            let m = e.to_string();
            if s.is_none() {
                *s = Some(e);
            }
            m
        };
        let list: Vec<usize> = (0..self.entries.len()).filter(|&i| !self.entries[i].is_dir).collect();
        let walker = Walker { list: &list, spans: &self.spans, pos: 0, k: 0 };
        let job = self.job_name("test");
        let cfg = self.pipe_cfg(&job);
        obs.telemetry(Telemetry::JobStart {
            job: job.clone(),
            ts_ms: now_ms(),
            threads: cfg.threads,
            chunk_size: cfg.chunk_size,
            detail: format!("{} files", list.len()),
        });
        let mut hasher = crypto::Hasher::new();
        let mut bad = false;
        let mut idx = 0u64;
        let res = map_ordered(
            walker,
            &cfg,
            obs,
            |_i, j: Job| -> Result<(usize, u32, u32, Result<Vec<u8>, String>, u64), String> {
                if obs.cancelled() {
                    return Err(fail(FormatError::Cancelled));
                }
                let entry = list[j.pos];
                if j.count == 0 {
                    return Ok((j.pos, j.k, j.count, Ok(Vec::new()), 0));
                }
                let first = self.spans[entry].0;
                let t = Instant::now();
                let r = self.decode_frame(first + j.k as u64, entry, j.k).map_err(|e| e.to_string());
                Ok((j.pos, j.k, j.count, r, t.elapsed().as_micros() as u64))
            },
            |(pos, k, count, r, micros), timing| {
                let entry = list[pos];
                let e = &self.entries[entry];
                if k == 0 {
                    hasher = crypto::Hasher::new();
                    bad = false;
                }
                match r {
                    Ok(data) => {
                        hasher.update(&data);
                        rep.bytes += data.len() as u64;
                        obs.bytes(data.len() as u64);
                        if count > 0 {
                            let rec = &self.frames[(self.spans[entry].0 + k as u64) as usize];
                            obs.telemetry(Telemetry::Chunk {
                                job: job.clone(),
                                ts_ms: now_ms(),
                                stream: entry as u64,
                                index: idx,
                                thread: timing.thread,
                                raw: rec.raw as u64,
                                packed: rec.packed as u64,
                                micros,
                                codec: Codec::from_u8(rec.codec).map(|c| c.name()).unwrap_or("store").to_string(),
                                level: rec.level as i32,
                                queue: timing.queue,
                            });
                            idx += 1;
                        }
                    }
                    Err(m) => {
                        if !bad {
                            rep.errors.push((e.path.clone(), m));
                        }
                        bad = true;
                    }
                }
                if k + 1 >= count.max(1) {
                    if !bad {
                        if hasher.finalize() == self.hashes[entry] {
                            rep.files += 1;
                        } else {
                            rep.errors.push((e.path.clone(), "doesn't match its checksum".into()));
                        }
                    }
                    obs.file_done();
                }
                Ok(())
            },
        );
        let r = finish_pipeline(&slot, res);
        rep.millis = started.elapsed().as_millis() as u64;
        obs.telemetry(Telemetry::JobEnd { job, ts_ms: now_ms(), bytes_in: 0, bytes_out: rep.bytes, millis: rep.millis, ok: r.is_ok() });
        r.map(|_| rep)
    }
}

fn finish_pipeline<T>(slot: &Mutex<Option<FormatError>>, res: Result<T, PipelineError>) -> Result<(), FormatError> {
    if let Some(e) = slot.lock().unwrap().take() {
        return Err(e);
    }
    match res {
        Ok(_) => Ok(()),
        Err(PipelineError::Cancelled) => Err(FormatError::Cancelled),
        Err(PipelineError::Io(e)) => Err(FormatError::Io(e)),
        Err(PipelineError::Work { msg, .. }) | Err(PipelineError::Sink(msg)) => {
            Err(if msg == "Cancelled" { FormatError::Cancelled } else { FormatError::Other(msg) })
        }
    }
}

struct Job {
    pos: usize,
    entry: usize,
    k: u32,
    count: u32,
}

struct Walker<'a> {
    list: &'a [usize],
    spans: &'a [(u64, u32)],
    pos: usize,
    k: u32,
}

impl Iterator for Walker<'_> {
    type Item = Job;
    fn next(&mut self) -> Option<Job> {
        let entry = *self.list.get(self.pos)?;
        let count = self.spans[entry].1;
        let j = Job { pos: self.pos, entry, k: self.k, count };
        self.k += 1;
        if self.k >= count.max(1) {
            self.pos += 1;
            self.k = 0;
        }
        Some(j)
    }
}

/// A file being written as `<name>.vzip-part`; removed unless `finish` succeeds.
struct PartFile {
    path: PathBuf,
    file: Option<File>,
    done: bool,
}

fn clear_readonly(p: &Path) {
    if let Ok(m) = fs::metadata(p) {
        let mut perm = m.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = fs::set_permissions(p, perm);
        }
    }
}

impl PartFile {
    fn create(dest: &Path, attrs: u32) -> std::io::Result<PartFile> {
        let path = part_path(dest);
        if let Some(p) = dest.parent() {
            fs::create_dir_all(p)?;
        }
        let mut oo = OpenOptions::new();
        oo.write(true).create(true).truncate(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            oo.attributes(attrs & 0x3);
        }
        #[cfg(not(windows))]
        let _ = attrs;
        let file = oo.open(&path)?;
        Ok(PartFile { path, file: Some(file), done: false })
    }

    fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.file.as_mut().unwrap().write_all(data)
    }

    /// Ok(true) = renamed into place, Ok(false) = target exists and we weren't allowed to replace it.
    fn finish(mut self, dest: &Path, mtime: Option<i64>, overwrite: bool) -> std::io::Result<bool> {
        let f = self.file.take().unwrap();
        if let Some(t) = mtime.and_then(from_unix_secs) {
            let _ = f.set_modified(t);
        }
        drop(f);
        if fs::symlink_metadata(dest).is_ok() {
            if !overwrite {
                return Ok(false);
            }
            clear_readonly(dest);
        }
        fs::rename(&self.path, dest)?;
        self.done = true;
        Ok(true)
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if !self.done {
            drop(self.file.take());
            clear_readonly(&self.path);
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn write_whole(dest: &Path, e: &Entry, data: &[u8], overwrite: bool) -> std::io::Result<bool> {
    // Fast path: nothing is there yet, so write the file under its own name (one
    // create; no temporary name, existence check or rename, which together cost
    // about twice the create itself). The data was verified before this call; a
    // failed write removes the file again (PartFile's Drop).
    match create_new_file(dest, e.attrs) {
        Ok(file) => {
            let mut p = PartFile { path: dest.to_path_buf(), file: Some(file), done: false };
            p.write(data)?;
            let f = p.file.take().unwrap();
            if let Some(t) = e.mtime.and_then(from_unix_secs) {
                let _ = f.set_modified(t);
            }
            drop(f);
            p.done = true;
            return Ok(true);
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            if !overwrite {
                return Ok(false);
            }
        }
        Err(err) => return Err(err),
    }
    // Something is there: build the new file next to it and swap it in, so a
    // failure never damages the existing copy.
    let mut p = PartFile::create(dest, e.attrs)?;
    p.write(data)?;
    p.finish(dest, e.mtime, overwrite)
}

/// `create_new` at `dest`, making its folder only when it's missing.
fn create_new_file(dest: &Path, attrs: u32) -> std::io::Result<File> {
    let open = || {
        let mut oo = OpenOptions::new();
        oo.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            oo.attributes(attrs & 0x3);
        }
        #[cfg(not(windows))]
        let _ = attrs;
        oo.open(dest)
    };
    match open() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p)?;
            }
            open()
        }
        r => r,
    }
}

fn set_dir_mtime(d: &Path, m: Option<i64>) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        if let Some(t) = m.and_then(from_unix_secs) {
            if let Ok(f) = OpenOptions::new().write(true).custom_flags(0x0200_0000).open(d) {
                let _ = f.set_modified(t);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (d, m);
    }
}
