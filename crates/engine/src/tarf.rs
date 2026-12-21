//! TAR and single-stream compressed files (gz, xz, bz2, zst).
//! xz is decoded on all cores; the others are sequential by design of the format.

use super::*;
use std::fs;
use std::io::{BufReader, Seek, SeekFrom};

pub fn reader(path: &Path, codec: Codec) -> io::Result<Box<dyn Read + Send>> {
    let file = File::open(path)?;
    let buffered = BufReader::with_capacity(1 << 20, file);
    Ok(match codec {
        Codec::None => Box::new(buffered),
        Codec::Gz => Box::new(flate2::read::MultiGzDecoder::new(buffered)),
        Codec::Bz2 => Box::new(bzip2::read::MultiBzDecoder::new(buffered)),
        Codec::Zst => Box::new(zstd::stream::read::Decoder::new(File::open(path)?)?),
        Codec::Xz => {
            let cores = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(4);
            match lzma_rust2::XzReaderMt::new(File::open(path)?, true, cores) {
                Ok(r) => Box::new(r),
                Err(_) => Box::new(lzma_rust2::XzReader::new(buffered, true)),
            }
        }
    })
}

/// True when the (decompressed) stream starts with a tar header.
pub fn peek_is_tar(path: &Path, codec: Codec) -> io::Result<bool> {
    let mut r = reader(path, codec)?;
    let mut block = [0u8; 512];
    let mut n = 0;
    while n < 512 {
        let k = r.read(&mut block[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n == 512 && &block[257..262] == b"ustar")
}

fn codec_label(c: Codec) -> &'static str {
    match c {
        Codec::None => "Stored",
        Codec::Gz => "Deflate",
        Codec::Xz => "LZMA2",
        Codec::Bz2 => "BZip2",
        Codec::Zst => "Zstd",
    }
}

pub fn list(path: &Path, codec: Codec, info: &mut ArchiveInfo) -> Result<(), String> {
    info.solid = codec != Codec::None;
    let mut ar = tar::Archive::new(reader(path, codec).map_err(|e| e.to_string())?);
    for entry in ar.entries().map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| format!("Damaged tar: {e}"))?;
        let h = entry.header();
        let kind = h.entry_type();
        if !(kind.is_file() || kind.is_dir() || kind.is_symlink() || kind.is_hard_link() || kind == tar::EntryType::Continuous) {
            continue;
        }
        let name = entry.path().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        info.entries.push(EntryInfo {
            u: is_unsafe(&name),
            p: name.trim_end_matches('/').to_string(),
            d: kind.is_dir(),
            s: if kind.is_dir() { 0 } else { entry.size() },
            c: 0,
            m: if kind.is_dir() { String::new() } else { codec_label(codec).into() },
            r: None,
            t: h.mtime().ok().map(|t| t as i64),
            e: false,
            a: h.mode().map(|m| m << 16).unwrap_or(0),
            h: "Unix".into(),
            o: Some(entry.raw_header_position()),
            l: kind.is_symlink() || kind.is_hard_link(),
        });
    }
    Ok(())
}

pub fn extract(path: &Path, codec: Codec, opts: &ExtractOpts, prog: &Progress) -> Result<JobReport, String> {
    // Totals come from a quick listing pass for plain tar; compressed tars
    // report against the compressed size via bytes read.
    let mut report = JobReport::default();
    let mut ar = tar::Archive::new(reader(path, codec).map_err(|e| e.to_string())?);
    let mut buf = vec![0u8; BUF];
    prog.set_totals(estimate_total(path, codec), 0);
    for entry in ar.entries().map_err(|e| e.to_string())? {
        if prog.cancelled() {
            break;
        }
        let mut entry = entry.map_err(|e| format!("Damaged tar: {e}"))?;
        let kind = entry.header().entry_type();
        let name = entry.path().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let name = name.trim_end_matches('/').to_string();
        if !opts.wants(&name) {
            continue;
        }
        let Some(out) = opts.out_path(&name) else {
            report.skipped += 1;
            continue;
        };
        if kind.is_dir() {
            let _ = fs::create_dir_all(&out);
            continue;
        }
        if !(kind.is_file() || kind == tar::EntryType::Continuous) {
            report.skipped += 1; // links and devices are never created
            continue;
        }
        if !opts.overwrite && out.exists() {
            report.skipped += 1;
            continue;
        }
        let size = entry.size();
        let t = entry.header().mtime().ok().map(|t| t as i64);
        let t0 = prog.tele_start();
        match write_stream(&mut entry, &out, size, t, &mut buf, prog) {
            Ok(n) => {
                prog.tele_file("extract", t0, &name, n, 0);
                report.files += 1;
                prog.file_done();
            }
            Err(e) if e == CANCELLED => break,
            Err(e) => report.errors.push(JobError { path: name, error: e }),
        }
    }
    report.bytes = prog.done.load(Ordering::Relaxed);
    Ok(report)
}

fn estimate_total(path: &Path, codec: Codec) -> u64 {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    match codec {
        Codec::None => size,
        Codec::Gz => gzip_isize(path).filter(|&s| s >= size).unwrap_or(size * 4),
        _ => size * 4,
    }
}

/// gzip stores the uncompressed size (mod 4 GiB) in its last 4 bytes.
fn gzip_isize(path: &Path) -> Option<u64> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len < 18 || len > u32::MAX as u64 {
        return None;
    }
    f.seek(SeekFrom::End(-4)).ok()?;
    let mut b = [0u8; 4];
    f.read_exact(&mut b).ok()?;
    Some(u32::from_le_bytes(b) as u64)
}

pub fn test(path: &Path, codec: Codec, prog: &Progress) -> Result<JobReport, String> {
    let mut report = JobReport::default();
    prog.set_totals(estimate_total(path, codec), 0);
    let mut ar = tar::Archive::new(reader(path, codec).map_err(|e| e.to_string())?);
    let mut buf = vec![0u8; BUF];
    let entries = match ar.entries() {
        Ok(e) => e,
        Err(e) => return Err(e.to_string()),
    };
    for entry in entries {
        if prog.cancelled() {
            break;
        }
        let mut entry = match entry {
            Ok(e) => e,
            Err(e) => {
                report.errors.push(JobError { path: "(archive)".into(), error: format!("Damaged tar: {e}") });
                break;
            }
        };
        let name = entry.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let t0 = prog.tele_start();
        let mut raw = 0u64;
        let mut ok = true;
        loop {
            match entry.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    raw += n as u64;
                    prog.add(n as u64)
                }
                Err(e) => {
                    report.errors.push(JobError { path: name.clone(), error: e.to_string() });
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            prog.tele_file("test", t0, &name, raw, 0);
        }
        report.files += 1;
        prog.file_done();
    }
    report.bytes = prog.done.load(Ordering::Relaxed);
    Ok(report)
}

// ---------- single compressed file (.gz / .xz / .bz2 / .zst without tar) ----------

pub fn single_list(path: &Path, codec: Codec, info: &mut ArchiveInfo) -> Result<(), String> {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let unpacked = match codec {
        Codec::Gz => gzip_isize(path).unwrap_or(0),
        _ => 0,
    };
    let t = fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(system_to_unix);
    info.entries.push(EntryInfo {
        p: archive_stem(path),
        s: unpacked,
        c: size,
        m: codec_label(codec).into(),
        t,
        h: "Stream".into(),
        ..Default::default()
    });
    Ok(())
}

pub fn single_extract(path: &Path, codec: Codec, opts: &ExtractOpts, prog: &Progress) -> Result<JobReport, String> {
    let name = archive_stem(path);
    let mut out = opts.dest.join(&name);
    if same_path(&out, path) {
        // e.g. "backup.dat" compressed with gzip: never write over the archive itself.
        out = opts.dest.join(format!("{name}.out"));
    }
    if !opts.overwrite && out.exists() {
        return Ok(JobReport { skipped: 1, ..Default::default() });
    }
    prog.set_totals(estimate_total(path, codec), 1);
    let mut r = reader(path, codec).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; BUF];
    let t = fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(system_to_unix);
    let t0 = prog.tele_start();
    let n = write_stream(&mut r, &out, 0, t, &mut buf, prog)?;
    prog.file_done();
    prog.tele_file("extract", t0, &display_path(&out), n, fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    Ok(JobReport { files: 1, bytes: n, output: display_path(&out), ..Default::default() })
}

pub fn single_test(path: &Path, codec: Codec, prog: &Progress) -> Result<JobReport, String> {
    prog.set_totals(estimate_total(path, codec), 1);
    let mut r = reader(path, codec).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; BUF];
    let mut report = JobReport { files: 1, ..Default::default() };
    let t0 = prog.tele_start();
    let mut raw = 0u64;
    loop {
        match r.read(&mut buf) {
            Ok(0) => {
                prog.tele_file("test", t0, &archive_stem(path), raw, fs::metadata(path).map(|m| m.len()).unwrap_or(0));
                break;
            }
            Ok(n) => {
                raw += n as u64;
                prog.add(n as u64)
            }
            Err(e) => {
                report.errors.push(JobError { path: archive_stem(path), error: e.to_string() });
                break;
            }
        }
    }
    report.bytes = prog.done.load(Ordering::Relaxed);
    Ok(report)
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        std::path::absolute(p)
            .map(|p| display_path(&p).to_lowercase().replace('/', "\\"))
            .unwrap_or_default()
    };
    norm(a) == norm(b)
}
