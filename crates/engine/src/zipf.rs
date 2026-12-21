//! ZIP: memory-mapped, one thread per file.

use super::*;
use memmap2::Mmap;
use std::collections::HashSet;
use std::fs;
use std::io::Cursor;
use std::sync::Mutex;
use zip::ZipArchive;

fn map(path: &Path) -> Result<Mmap, String> {
    let file = File::open(path).map_err(|e| format!("Can't open the archive: {e}"))?;
    // SAFETY: read-only map; a concurrent writer can at worst cause CRC errors.
    unsafe { Mmap::map(&file) }.map_err(|e| format!("Can't read the archive: {e}"))
}

fn open(data: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, String> {
    ZipArchive::new(Cursor::new(data)).map_err(|e| format!("Not a readable zip: {e}"))
}

fn friendly(e: zip::result::ZipError) -> String {
    if matches!(e, zip::result::ZipError::InvalidPassword) {
        return "WRONG_PASSWORD".into();
    }
    let s = e.to_string();
    let l = s.to_lowercase();
    if l.contains("invalid password") || l.contains("wrong password") || l.contains("password is incorrect") {
        "WRONG_PASSWORD".into()
    } else if l.contains("password") {
        "PASSWORD_NEEDED".into()
    } else if l.contains("checksum") || l.contains("crc") {
        "Damaged: the data doesn't match its checksum".into()
    } else {
        s
    }
}

pub fn list(path: &Path, info: &mut ArchiveInfo) -> Result<(), String> {
    let data = map(path)?;
    let mut ar = open(&data)?;
    info.comment = String::from_utf8_lossy(ar.comment()).into_owned();
    info.can_modify = true;
    info.entries.reserve(ar.len());
    for i in 0..ar.len() {
        let f = ar.by_index_raw(i).map_err(|e| format!("Entry {i}: {e}"))?;
        let raw = f
            .name()
            .map(|c| c.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(f.name_raw()).into_owned());
        let unsafe_path = f.enclosed_name().is_none() || is_unsafe(&raw);
        let t = f
            .last_modified()
            .and_then(|d| dos_to_unix(d.year(), d.month(), d.day(), d.hour(), d.minute(), d.second()));
        info.entries.push(EntryInfo {
            p: raw.replace('\\', "/").trim_end_matches('/').to_string(),
            d: f.is_dir(),
            s: f.size(),
            c: f.compressed_size(),
            m: format!("{:?}", f.compression()),
            r: Some(f.crc32()),
            t,
            e: f.encrypted(),
            a: f.external_attributes(),
            h: format!("{:?}", f.system()),
            o: Some(f.header_start()),
            u: unsafe_path,
            l: f.is_symlink(),
        });
    }
    Ok(())
}

struct Job {
    index: usize,
    path: String,
    out: PathBuf,
    size: u64,
    packed: u64,
    mtime: Option<i64>,
    big: BigEntry,
}

/// What it takes to decode an entry on all cores.
#[derive(Clone, Copy, Default)]
struct BigEntry {
    header_start: u64,
    crc: u32,
    /// Plain (unencrypted) deflate.
    deflate: bool,
    /// Chosen for the all-cores decoder.
    parallel: bool,
}

impl BigEntry {
    fn of<R: io::Read>(f: &zip::read::ZipFile<'_, R>) -> BigEntry {
        BigEntry {
            header_start: f.header_start(),
            crc: f.crc32(),
            deflate: f.compression() == zip::CompressionMethod::Deflated && !f.encrypted(),
            parallel: false,
        }
    }
}

/// One deflate stream decodes on one core (about 300 MB/s), so a big entry can
/// hold up the whole job while other threads sit idle. Entries that are the
/// long pole (64 MiB or more packed, and more than a fair share of the archive)
/// are decoded on all cores instead.
const PARALLEL_MIN: u64 = if cfg!(test) { 1 << 20 } else { 64 << 20 };

fn choose_parallel<'a>(entries: impl Iterator<Item = (u64, &'a mut BigEntry)>) {
    let entries: Vec<(u64, &mut BigEntry)> = entries.collect();
    let total: u64 = entries.iter().map(|(packed, _)| packed).sum();
    let fair_share = total / rayon::current_num_threads().max(1) as u64;
    for (packed, big) in entries {
        big.parallel = big.deflate && packed >= PARALLEL_MIN.max(fair_share);
    }
}

/// The raw compressed bytes of an entry, found through its local header.
fn entry_bytes(data: &[u8], header_start: u64, packed: u64) -> Option<&[u8]> {
    let h = usize::try_from(header_start).ok()?;
    let head = data.get(h..h.checked_add(30)?)?;
    if head[..4] != [0x50, 0x4b, 0x03, 0x04] {
        return None;
    }
    let name = u16::from_le_bytes([head[26], head[27]]) as usize;
    let extra = u16::from_le_bytes([head[28], head[29]]) as usize;
    let start = h + 30 + name + extra;
    data.get(start..start.checked_add(usize::try_from(packed).ok()?)?)
}

/// Decode a big deflate entry on all cores, handing the output to `out` in
/// order. `None` means "do it the ordinary way": the entry couldn't be located,
/// or the output didn't match its size and CRC. The ordinary decoder then has
/// the final word on whether the data is really damaged, so this path can only
/// ever make a job faster, never change its result.
fn decode_parallel(
    data: &[u8],
    big: &BigEntry,
    size: u64,
    packed: u64,
    prog: &Progress,
    out: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> Option<Result<u64, String>> {
    let bytes = entry_bytes(data, big.header_start, packed)?;
    let opts = vaultzip_pinflate::Options { expected_output: Some(size), ..Default::default() };
    let mut sent = 0u64;
    let r = vaultzip_pinflate::inflate(bytes, &opts, &prog.cancel, &mut |b: &[u8]| {
        out(b)?;
        sent += b.len() as u64;
        prog.add(b.len() as u64);
        Ok(())
    });
    match r {
        Ok(s) if s.output_len == size && s.crc32 == big.crc => Some(Ok(s.output_len)),
        Err(vaultzip_pinflate::Error::Cancelled) => Some(Err(CANCELLED.into())),
        Err(vaultzip_pinflate::Error::Sink(e)) => Some(Err(format!("write: {e}"))),
        Ok(_) | Err(vaultzip_pinflate::Error::Data(_)) => {
            prog.done.fetch_sub(sent, Ordering::Relaxed); // the ordinary pass counts again
            None
        }
    }
}

/// Extract one entry with the all-cores decoder; `None` = fall back.
fn extract_parallel(data: &[u8], j: &Job, prog: &Progress) -> Option<Result<u64, String>> {
    let mut fallback = false;
    let r = write_with(&j.out, j.size, j.mtime, prog, &mut |file| {
        match decode_parallel(data, &j.big, j.size, j.packed, prog, &mut |b| io::Write::write_all(file, b)) {
            Some(r) => r,
            None => {
                fallback = true;
                Err("fallback".into())
            }
        }
    });
    (!fallback).then_some(r)
}

pub fn extract(path: &Path, opts: &ExtractOpts, prog: &Progress) -> Result<JobReport, String> {
    let data = map(path)?;
    let mut ar = open(&data)?;
    let mut report = JobReport::default();
    let mut dirs: HashSet<PathBuf> = HashSet::new();
    let mut jobs: Vec<Job> = Vec::new();

    for i in 0..ar.len() {
        let f = ar.by_index_raw(i).map_err(|e| format!("Entry {i}: {e}"))?;
        let name = f.name().map(|c| c.into_owned()).unwrap_or_default();
        let name = name.replace('\\', "/");
        let trimmed = name.trim_end_matches('/');
        if !opts.wants(trimmed) {
            continue;
        }
        let out = (f.enclosed_name().is_some()).then(|| opts.out_path(trimmed)).flatten();
        if f.is_dir() {
            // The selected folder itself maps to the destination: nothing to skip.
            if let Some(out) = out {
                dirs.insert(out);
            }
            continue;
        }
        let Some(out) = out else {
            report.skipped += 1;
            continue;
        };
        if f.encrypted() && opts.password.as_deref().is_none_or(str::is_empty) {
            return Err("PASSWORD_NEEDED".into());
        }
        if f.is_symlink() {
            report.skipped += 1; // links can point outside the folder; never followed
            continue;
        }
        if let Some(parent) = out.parent() {
            dirs.insert(parent.to_path_buf());
        }
        let mtime = f
            .last_modified()
            .and_then(|d| dos_to_unix(d.year(), d.month(), d.day(), d.hour(), d.minute(), d.second()));
        let big = BigEntry::of(&f);
        jobs.push(Job { index: i, path: trimmed.to_string(), out, size: f.size(), packed: f.compressed_size(), mtime, big });
    }
    choose_parallel(jobs.iter_mut().map(|j| (j.packed, &mut j.big)));

    for d in &dirs {
        fs::create_dir_all(d).map_err(|e| format!("Can't create {}: {e}", display_path(d)))?;
    }
    if !opts.overwrite {
        let before = jobs.len();
        jobs.retain(|j| !j.out.exists());
        report.skipped += (before - jobs.len()) as u64;
    }

    // Largest first, so the last thread to finish isn't stuck on a big file.
    jobs.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    prog.set_totals(jobs.iter().map(|j| j.size).sum(), jobs.len() as u64);
    let pw = opts.password.as_deref().filter(|p| !p.is_empty()).map(str::as_bytes);
    let errors = Mutex::new(Vec::new());
    let ok = AtomicU64::new(0);

    par_lpt(
        &jobs,
        || (ar.clone(), vec![0u8; BUF]),
        |(ar, buf), j| {
            if prog.cancelled() {
                return;
            }
            let t0 = prog.tele_start();
            let fast = if j.big.parallel { extract_parallel(&data, j, prog) } else { None };
            let res = fast.unwrap_or_else(|| {
                match pw {
                    Some(p) => ar.by_index_decrypt(j.index, p),
                    None => ar.by_index(j.index),
                }
                .map_err(friendly)
                .and_then(|mut zf| write_stream(&mut zf, &j.out, j.size, j.mtime, buf, prog))
            });
            prog.file_done();
            match res {
                Ok(n) => {
                    prog.tele_file("extract", t0, &j.path, n, j.packed);
                    ok.fetch_add(1, Ordering::Relaxed);
                }
                Err(e) if e == CANCELLED => {}
                Err(e) => errors.lock().unwrap().push(JobError { path: j.path.clone(), error: e }),
            }
        },
    );

    report.errors = errors.into_inner().unwrap();
    if let Some(e) = report.errors.iter().find(|e| e.error == "WRONG_PASSWORD" || e.error == "PASSWORD_NEEDED") {
        return Err(e.error.clone());
    }
    report.files = ok.into_inner();
    report.bytes = prog.done.load(Ordering::Relaxed);
    Ok(report)
}

pub fn test(path: &Path, password: Option<&str>, prog: &Progress) -> Result<JobReport, String> {
    let data = map(path)?;
    let mut ar = open(&data)?;
    let mut jobs = Vec::new();
    for i in 0..ar.len() {
        let f = ar.by_index_raw(i).map_err(|e| format!("Entry {i}: {e}"))?;
        if !f.is_dir() {
            if f.encrypted() && password.is_none_or(str::is_empty) {
                return Err("PASSWORD_NEEDED".into());
            }
            jobs.push((i, f.size(), f.name().map(|c| c.into_owned()).unwrap_or_default(), f.compressed_size(), BigEntry::of(&f)));
        }
    }
    choose_parallel(jobs.iter_mut().map(|j| (j.3, &mut j.4)));
    jobs.sort_unstable_by(|a, b| b.1.cmp(&a.1));
    prog.set_totals(jobs.iter().map(|j| j.1).sum(), jobs.len() as u64);
    let pw = password.filter(|p| !p.is_empty()).map(str::as_bytes);
    let errors = Mutex::new(Vec::new());
    par_lpt(
        &jobs,
        || (ar.clone(), vec![0u8; BUF]),
        |(ar, buf), (i, size, name, packed, big)| {
            if prog.cancelled() {
                return;
            }
            let t0 = prog.tele_start();
            let fast = if big.parallel {
                decode_parallel(&data, big, *size, *packed, prog, &mut |_| Ok(())).map(|r| r.map(|_| ()))
            } else {
                None
            };
            let res = fast.unwrap_or_else(|| {
                match pw {
                    Some(p) => ar.by_index_decrypt(*i, p),
                    None => ar.by_index(*i),
                }
                .map_err(friendly)
                .and_then(|mut zf| loop {
                    match zf.read(buf) {
                        Ok(0) => break Ok(()),
                        Ok(n) => prog.add(n as u64),
                        Err(e) => break Err(friendly_io(e)),
                    }
                })
            });
            prog.file_done();
            match res {
                Ok(()) => prog.tele_file("test", t0, name, *size, *packed),
                Err(e) => errors.lock().unwrap().push(JobError { path: name.clone(), error: e }),
            }
        },
    );
    let errors: Vec<JobError> = errors.into_inner().unwrap();
    if let Some(e) = errors.iter().find(|e| e.error == "WRONG_PASSWORD" || e.error == "PASSWORD_NEEDED") {
        return Err(e.error.clone());
    }
    if prog.cancelled() {
        return Err(CANCELLED.into());
    }
    Ok(JobReport {
        files: jobs.len() as u64,
        bytes: prog.done.load(Ordering::Relaxed),
        errors,
        ..Default::default()
    })
}

fn friendly_io(e: io::Error) -> String {
    let s = e.to_string();
    if s.to_lowercase().contains("checksum") || s.to_lowercase().contains("crc") {
        "Damaged: the data doesn't match its checksum".into()
    } else {
        s
    }
}

/// Rewrite the zip without the given paths (folders remove everything inside).
/// Entries are copied raw: nothing is recompressed, so this is fast.
pub fn delete(path: &Path, remove: &HashSet<String>) -> Result<JobReport, String> {
    let sel = ExtractOpts {
        dest: PathBuf::new(),
        selection: Some(remove.clone()),
        base: String::new(),
        password: None,
        overwrite: true,
    };
    let mut removed = 0;
    rewrite(path, |name| {
        let gone = sel.wants(name);
        if gone {
            removed += 1;
        }
        !gone
    }, |_w| Ok(()))?;
    Ok(JobReport { files: removed, ..Default::default() })
}

/// Copy the kept entries of `path` into a new zip, let `add` append more,
/// then swap the new zip into place.
pub fn rewrite(
    path: &Path,
    mut keep: impl FnMut(&str) -> bool,
    add: impl FnOnce(&mut zip::ZipWriter<io::BufWriter<File>>) -> Result<(), String>,
) -> Result<(), String> {
    let data = map(path)?;
    let mut ar = open(&data)?;
    let tmp = part_path(path);
    let out = File::create(&tmp).map_err(|e| format!("Can't write next to the archive: {e}"))?;
    // Buffered: copying thousands of entries otherwise costs a system call per header field.
    let mut w = zip::ZipWriter::new(io::BufWriter::with_capacity(1 << 20, out));
    let result = (|| {
        for i in 0..ar.len() {
            let f = ar.by_index_raw(i).map_err(|e| e.to_string())?;
            let name = f.name().map(|c| c.into_owned()).unwrap_or_default().replace('\\', "/");
            if keep(name.trim_end_matches('/')) {
                w.raw_copy_file(f).map_err(|e| e.to_string())?;
            }
        }
        add(&mut w)?;
        let comment = ar.comment().to_vec();
        if !comment.is_empty() {
            let _ = w.set_raw_comment(comment.into_boxed_slice());
        }
        io::Write::flush(&mut w.finish().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok::<(), String>(())
    })();
    drop(data);
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Can't replace the archive (is it open in another app?): {e}")
    })
}
