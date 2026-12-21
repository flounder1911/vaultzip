//! 7z: independent compression blocks are decoded in parallel.

use super::*;
use sevenz_rust2::{Archive, BlockDecoder, EncoderMethod, Password};
use std::fs;
use std::sync::Mutex;

fn password(p: Option<&str>) -> Password {
    match p {
        Some(s) if !s.is_empty() => Password::from(s),
        _ => Password::empty(),
    }
}

/// Largest dictionary/model one decoder may allocate (7-Zip's own maximum is 1.5 GiB).
const MEMORY_LIMIT_KB: usize = 2 * 1024 * 1024;
/// Most memory all parallel block decoders together should take.
const MEMORY_BUDGET: u64 = 6 << 30;



fn friendly(e: sevenz_rust2::Error) -> String {
    use sevenz_rust2::Error as E;
    match &e {
        E::PasswordRequired => return "PASSWORD_NEEDED".into(),
        E::MaybeBadPassword(_) => return "WRONG_PASSWORD".into(),
        E::MaxMemLimited { actaul_kb, .. } => {
            return format!(
                "This archive needs {} MB of memory per block to unpack, more than VaultZip allows. It may be damaged or made to crash archivers.",
                actaul_kb / 1024
            );
        }
        E::ChecksumVerificationFailed => return "Damaged: the data doesn't match its checksum".into(),
        _ => {}
    }
    let s = e.to_string();
    let l = s.to_lowercase();
    if l.contains("password") && (l.contains("wrong") || l.contains("incorrect") || l.contains("invalid")) {
        "WRONG_PASSWORD".into()
    } else if l.contains("password") {
        "PASSWORD_NEEDED".into()
    } else {
        s
    }
}

fn open(path: &Path, pw: Option<&str>) -> Result<Archive, String> {
    let file = File::open(path).map_err(|e| format!("Can't open the archive: {e}"))?;
    let mut src = io::BufReader::new(file);
    Archive::read_with_memory_limit(&mut src, &password(pw), MEMORY_LIMIT_KB).map_err(friendly)
}

/// Read the archive structure for inspection (same limits as listing).
pub(crate) fn open_for_inspect(path: &Path, pw: Option<&str>) -> Result<Archive, String> {
    open(path, pw)
}

/// Memory one block's decoder needs: its biggest LZMA/LZMA2 dictionary.
fn block_memory(b: &sevenz_rust2::Block) -> u64 {
    let mut need = 16u64 << 20;
    for c in &b.coders {
        let id = c.encoder_method_id();
        let p = c.properties();
        let dict = if id == EncoderMethod::ID_LZMA2 && !p.is_empty() {
            let bits = p[0].min(40) as u32;
            if bits >= 40 { u32::MAX as u64 } else { (2 | (bits as u64 & 1)) << (bits / 2 + 11) }
        } else if id == EncoderMethod::ID_LZMA && p.len() >= 5 {
            u32::from_le_bytes([p[1], p[2], p[3], p[4]]) as u64
        } else {
            0
        };
        need = need.max(dict + (8 << 20));
    }
    need
}

fn method_name(id: &[u8]) -> &'static str {
    match id {
        x if x == EncoderMethod::ID_LZMA2 => "LZMA2",
        x if x == EncoderMethod::ID_LZMA => "LZMA",
        x if x == EncoderMethod::ID_PPMD => "PPMd",
        x if x == EncoderMethod::ID_BZIP2 => "BZip2",
        x if x == EncoderMethod::ID_ZSTD => "Zstd",
        x if x == EncoderMethod::ID_BROTLI => "Brotli",
        x if x == EncoderMethod::ID_LZ4 => "LZ4",
        x if x == EncoderMethod::ID_COPY => "Copy",
        x if x == EncoderMethod::ID_DELTA => "Delta",
        x if x == EncoderMethod::ID_AES256_SHA256 => "AES-256",
        x if x == EncoderMethod::ID_BCJ_X86 || x == EncoderMethod::ID_BCJ2 => "BCJ",
        [0x04, 0x01, 0x08] => "Deflate",
        [0x04, 0x01, 0x09] => "Deflate64",
        _ => "Filter",
    }
}

pub fn list(path: &Path, pw: Option<&str>, info: &mut ArchiveInfo) -> Result<(), String> {
    let ar = open(path, pw)?;
    info.solid = ar.is_solid;
    let block_methods: Vec<(String, bool)> = ar
        .blocks
        .iter()
        .map(|b| {
            let names: Vec<&str> = b.coders.iter().map(|c| method_name(c.encoder_method_id())).collect();
            let enc = names.contains(&"AES-256");
            (names.join(" + "), enc)
        })
        .collect();
    for (i, e) in ar.files.iter().enumerate() {
        if e.is_anti_item {
            continue;
        }
        let block = ar.stream_map.file_block_index.get(i).copied().flatten();
        let (m, enc) = block
            .and_then(|b| block_methods.get(b).cloned())
            .unwrap_or_else(|| (if e.is_directory { String::new() } else { "Empty".into() }, false));
        info.entries.push(EntryInfo {
            p: e.name.replace('\\', "/").trim_end_matches('/').to_string(),
            d: e.is_directory,
            s: e.size,
            c: e.compressed_size,
            m,
            r: e.has_crc.then_some(e.crc as u32),
            t: if e.has_last_modified_date { filetime_to_unix(u64::from(e.last_modified_date)) } else { None },
            e: enc,
            a: if e.has_windows_attributes { e.windows_attributes } else { 0 },
            h: "Windows".into(),
            o: None,
            u: is_unsafe(&e.name),
            l: false,
        });
    }
    Ok(())
}

/// Shared work for extract and test: decode the needed blocks in parallel and
/// hand every wanted entry's stream to `sink`.
fn run(
    job: &str,
    path: &Path,
    pw: Option<&str>,
    prog: &Progress,
    wants: &(dyn Fn(&str) -> bool + Sync),
    sink: &(dyn Fn(&sevenz_rust2::ArchiveEntry, &mut dyn Read, &mut [u8]) -> Result<(), String> + Sync),
) -> Result<(u64, Vec<JobError>), String> {
    let ar = open(path, pw)?;
    let password = password(pw);

    let mut blocks: Vec<usize> = Vec::new();
    let mut total = 0u64;
    let mut count = 0u64;
    for (i, e) in ar.files.iter().enumerate() {
        if e.is_directory || e.is_anti_item || !wants(&e.name) {
            continue;
        }
        total += e.size;
        count += 1;
        if let Some(b) = ar.stream_map.file_block_index.get(i).copied().flatten() {
            blocks.push(b);
        }
    }
    blocks.sort_unstable();
    blocks.dedup();
    // Biggest blocks first, so they run side by side instead of queueing on one thread.
    blocks.sort_by_key(|&b| std::cmp::Reverse(ar.blocks.get(b).map(|x| x.get_unpack_size()).unwrap_or(0)));
    prog.set_totals(total, count);

    let cores = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(4);
    let per_block = (cores / blocks.len().max(1) as u32).max(1);
    let errors = Mutex::new(Vec::new());
    let done_files = AtomicU64::new(0);
    // Each block decoder holds its own dictionary: run only as many at once as
    // fit in the memory budget.
    let biggest = blocks.iter().filter_map(|&b| ar.blocks.get(b)).map(block_memory).max().unwrap_or(0);
    let parallel = (MEMORY_BUDGET / biggest.max(1)).clamp(1, cores as u64) as usize;
    let pool = rayon::ThreadPoolBuilder::new().num_threads(parallel).build().map_err(|e| e.to_string())?;

    let fatal_list = Mutex::new(Vec::new());
    pool.install(|| par_lpt(&blocks, || (), |_, &bi| {
        let run = || -> Option<String> {
            if prog.cancelled() {
                return None;
            }
            let mut file = match File::open(path) {
                Ok(f) => f,
                Err(e) => return Some(e.to_string()),
            };
            let mut buf = vec![0u8; BUF];
            let dec = BlockDecoder::new(per_block, bi, &ar, &password, &mut file);
            let r = dec.for_each_entries(&mut |entry, reader| {
                if prog.cancelled() {
                    return Ok(false);
                }
                if entry.is_directory || !wants(&entry.name) {
                    return Ok(true);
                }
                let t0 = prog.tele_start();
                match sink(entry, reader, &mut buf) {
                    Ok(()) => prog.tele_file(job, t0, &entry.name, entry.size, entry.compressed_size),
                    Err(e) => errors.lock().unwrap().push(JobError { path: entry.name.clone(), error: e }),
                }
                prog.file_done();
                done_files.fetch_add(1, Ordering::Relaxed);
                Ok(true)
            });
            r.err().map(friendly)
        };
        if let Some(e) = run() {
            fatal_list.lock().unwrap().push(e);
        }
    }));
    let fatal: Vec<String> = fatal_list.into_inner().unwrap();

    // Files without data (empty files) live in no block.
    for (i, e) in ar.files.iter().enumerate() {
        if !e.is_directory && !e.has_stream && !e.is_anti_item && wants(&e.name) && !prog.cancelled() {
            let _ = i;
            let t0 = prog.tele_start();
            match sink(e, &mut io::empty(), &mut []) {
                Ok(()) => prog.tele_file(job, t0, &e.name, 0, 0),
                Err(err) => errors.lock().unwrap().push(JobError { path: e.name.clone(), error: err }),
            }
            prog.file_done();
            done_files.fetch_add(1, Ordering::Relaxed);
        }
    }

    if let Some(f) = fatal.into_iter().next() {
        if f == "PASSWORD_NEEDED" || f == "WRONG_PASSWORD" || prog.cancelled() {
            return Err(if prog.cancelled() { CANCELLED.into() } else { f });
        }
        errors.lock().unwrap().push(JobError { path: "(archive)".into(), error: f });
    }
    let errors = errors.into_inner().unwrap();
    if let Some(e) = errors.iter().find(|e| e.error == "WRONG_PASSWORD" || e.error == "PASSWORD_NEEDED") {
        return Err(e.error.clone());
    }
    Ok((done_files.into_inner(), errors))
}

pub fn extract(path: &Path, opts: &ExtractOpts, prog: &Progress) -> Result<JobReport, String> {
    // Folders first (including empty ones).
    let ar = open(path, opts.password.as_deref())?;
    for e in ar.files.iter().filter(|e| e.is_directory && opts.wants(&norm(&e.name))) {
        if let Some(out) = opts.out_path(&norm(&e.name)) {
            let _ = fs::create_dir_all(out);
        }
    }
    drop(ar);
    let skipped = AtomicU64::new(0);
    let wants = |n: &str| opts.wants(&norm(n));
    let sink = |e: &sevenz_rust2::ArchiveEntry, r: &mut dyn Read, buf: &mut [u8]| -> Result<(), String> {
        let Some(out) = opts.out_path(&norm(&e.name)) else {
            skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        };
        if !opts.overwrite && out.exists() {
            skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        let t = if e.has_last_modified_date { filetime_to_unix(u64::from(e.last_modified_date)) } else { None };
        // Empty files arrive with an empty buffer; write_stream just creates them.
        write_stream(r, &out, e.size, t, buf, prog).map(|_| ())
    };
    let (files, errors) = run("extract", path, opts.password.as_deref(), prog, &wants, &sink)?;
    let skipped = skipped.into_inner();
    Ok(JobReport {
        files: files.saturating_sub(errors.len() as u64 + skipped),
        bytes: prog.done.load(Ordering::Relaxed),
        skipped,
        errors,
        ..Default::default()
    })
}

pub fn test(path: &Path, pw: Option<&str>, prog: &Progress) -> Result<JobReport, String> {
    let wants = |_: &str| true;
    let sink = |_e: &sevenz_rust2::ArchiveEntry, r: &mut dyn Read, buf: &mut [u8]| -> Result<(), String> {
        if buf.is_empty() {
            return Ok(());
        }
        loop {
            match r.read(buf) {
                Ok(0) => return Ok(()),
                Ok(n) => prog.add(n as u64),
                Err(e) => return Err(e.to_string()),
            }
        }
    };
    let (files, errors) = run("test", path, pw, prog, &wants, &sink)?;
    Ok(JobReport { files, bytes: prog.done.load(Ordering::Relaxed), errors, ..Default::default() })
}

/// 7z names may use either slash; the UI and selections use '/'.
fn norm(name: &str) -> String {
    name.replace('\\', "/").trim_end_matches('/').to_string()
}
