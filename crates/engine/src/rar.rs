//! RAR (read-only: RAR archives can only be created by RARLAB's own tools).

use super::*;
use std::collections::HashMap;
use std::fs;

fn method_name(m: u32) -> String {
    let level = if m >= 0x30 { m - 0x30 } else { m };
    match level {
        0 => "Store",
        1 => "Fastest",
        2 => "Fast",
        3 => "Normal",
        4 => "Good",
        5 => "Best",
        _ => "RAR",
    }
    .to_string()
}

fn friendly(e: unrar::error::UnrarError) -> String {
    let s = format!("{e:?}");
    let l = s.to_lowercase();
    if l.contains("badpassword") {
        "WRONG_PASSWORD".into()
    } else if l.contains("missingpassword") {
        "PASSWORD_NEEDED".into()
    } else if l.contains("badarchive") || l.contains("badchecksum") || l.contains("baddata") {
        "Damaged: the data doesn't match its checksum".into()
    } else if l.contains("evolume") || (l.contains("eopen") && !l.contains("@open")) {
        "Can't open the next part of this multi-part archive. Keep all parts in the same folder.".into()
    } else if l.contains("eopen") {
        "Can't open the archive. It may be in use by another app.".into()
    } else {
        format!("{e}")
    }
}

fn archive<'a>(path: &'a PathBuf, pw: Option<&'a String>) -> unrar::Archive<'a> {
    match pw {
        Some(p) if !p.is_empty() => unrar::Archive::with_password(path, p),
        _ => unrar::Archive::new(path),
    }
}

pub fn list(path: &Path, pw: Option<&str>, info: &mut ArchiveInfo) -> Result<(), String> {
    let path = path.to_path_buf();
    let pw = pw.map(str::to_string);
    let a = archive(&path, pw.as_ref());
    info.multi_volume = a.is_multipart();
    let open = a.open_for_listing().map_err(friendly)?;
    info.solid = open.is_solid();
    info.encrypted_headers = open.has_encrypted_headers();
    info.recovery_record = open.has_recovery_record();
    for h in open {
        let h = h.map_err(friendly)?;
        let name = h.filename.to_string_lossy().replace('\\', "/");
        info.entries.push(EntryInfo {
            u: is_unsafe(&name),
            p: name.trim_end_matches('/').to_string(),
            d: h.is_directory(),
            s: h.unpacked_size,
            c: 0,
            m: if h.is_directory() { String::new() } else { method_name(h.method) },
            r: (!h.is_directory()).then_some(h.file_crc),
            t: dos_packed_to_unix(h.file_time),
            e: h.is_encrypted(),
            a: h.file_attr,
            h: "Windows".into(),
            o: None,
            l: is_link(&h),
        });
    }
    Ok(())
}

/// A link of any kind: a RAR 5 redirection (symbolic link, junction, hard link, or a file copy
/// that points at another name), a Windows reparse point, or a unix symlink mode. unrar would
/// resolve a hard link or file copy against the working folder, not the destination, so these
/// are never handed to it.
fn is_link(h: &unrar::FileHeader) -> bool {
    h.redir_type != 0 || is_link_attr(h.file_attr)
}

const REDIR_HARDLINK: u32 = 4;
const REDIR_FILECOPY: u32 = 5;

/// Copy an extracted file to `out`, through a part file so a failure leaves `out` untouched.
fn copy_file(src: &Path, out: &Path) -> Result<(), String> {
    if let Some(parent) = out.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let part = part_path(out);
    let r = fs::copy(src, &part)
        .map_err(|e| format!("copy: {e}"))
        .and_then(|_| fs::rename(&part, out).map_err(|e| format!("replace: {e}")));
    if r.is_err() {
        let _ = fs::remove_file(&part);
    }
    r
}

fn is_link_attr(attr: u32) -> bool {
    attr & 0x400 != 0 || attr & 0xF000 == 0xA000
}

pub fn extract(path: &Path, opts: &ExtractOpts, prog: &Progress) -> Result<JobReport, String> {
    let mut listing = ArchiveInfo::default();
    list(path, opts.password.as_deref(), &mut listing)?;
    let wanted: Vec<&EntryInfo> = listing.entries.iter().filter(|e| !e.d && opts.wants(&e.p)).collect();
    prog.set_totals(wanted.iter().map(|e| e.s).sum(), wanted.len() as u64);

    let path = path.to_path_buf();
    let pw = opts.password.clone();
    let mut open = archive(&path, pw.as_ref()).open_for_processing().map_err(friendly)?;
    let mut report = JobReport::default();
    // Files this job wrote, by archive name: the only sources a hard link or file copy may use.
    let mut written: HashMap<String, PathBuf> = HashMap::new();
    loop {
        if prog.cancelled() {
            break;
        }
        let Some(header) = open.read_header().map_err(friendly)? else { break };
        let h = header.entry();
        let name = h.filename.to_string_lossy().replace('\\', "/");
        let name = name.trim_end_matches('/').to_string();
        let size = h.unpacked_size;
        let is_file = h.is_file();
        let is_link = is_link(h);
        let target = if opts.wants(&name) { opts.out_path(&name) } else { None };
        // A hard link or file copy (WinRAR's "identical files as references") names another
        // entry; it becomes a plain copy of that file if this job already wrote it.
        let copy_of = match h.redir_type {
            REDIR_HARDLINK | REDIR_FILECOPY if is_file => h
                .redir_name
                .as_ref()
                .map(|n| n.to_string_lossy().replace('\\', "/").trim_matches('/').to_string())
                .and_then(|n| written.get(&n).cloned()),
            _ => None,
        };
        open = match (is_file, target) {
            (_, Some(out)) if is_link => {
                // Symbolic links and junctions can point anywhere, so VaultZip never creates them.
                // unrar would resolve a hard link or file copy against the working folder rather
                // than the destination, so it never gets those either.
                match copy_of.filter(|_| opts.overwrite || !out.exists()) {
                    Some(src) => match copy_file(&src, &out) {
                        Ok(()) => {
                            if let Some(zone) = prog.zone.get() {
                                mark_from_internet(&out, zone);
                            }
                            written.insert(name.clone(), out);
                            report.files += 1;
                        }
                        Err(e) => report.errors.push(JobError { path: name, error: e }),
                    },
                    None => report.skipped += 1,
                }
                prog.add(size);
                prog.file_done();
                header.skip().map_err(friendly)?
            }
            (false, Some(dir)) => {
                let _ = fs::create_dir_all(&dir);
                header.skip().map_err(friendly)?
            }
            (true, Some(out)) if opts.overwrite || !out.exists() => {
                if let Some(parent) = out.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                // Unpack next to the target and swap it in only when complete, so a
                // failure never damages a file the user already had.
                let part = part_path(&out);
                let t0 = prog.tele_start();
                match header.extract_to(&part) {
                    Ok(next) => {
                        let link = fs::symlink_metadata(&part).map(|m| m.file_type().is_symlink()).unwrap_or(false);
                        if link {
                            let _ = fs::remove_file(&part);
                            report.skipped += 1;
                        } else if let Err(e) = fs::rename(&part, &out) {
                            let _ = fs::remove_file(&part);
                            report.errors.push(JobError { path: name, error: format!("replace: {e}") });
                        } else {
                            if let Some(zone) = prog.zone.get() {
                                mark_from_internet(&out, zone);
                            }
                            written.insert(name.clone(), out.clone());
                            report.files += 1;
                            prog.tele_file("extract", t0, &name, size, 0);
                        }
                        prog.add(size);
                        prog.file_done();
                        next
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&part);
                        report.errors.push(JobError { path: name, error: friendly(e) });
                        break; // the archive handle is gone after an error
                    }
                }
            }
            (true, Some(_)) => {
                report.skipped += 1;
                header.skip().map_err(friendly)?
            }
            _ => header.skip().map_err(friendly)?,
        };
    }
    report.bytes = prog.done.load(Ordering::Relaxed);
    if let Some(e) = report.errors.first()
        && (e.error == "PASSWORD_NEEDED" || e.error == "WRONG_PASSWORD")
    {
        return Err(e.error.clone());
    }
    if prog.cancelled() {
        return Err(CANCELLED.into());
    }
    Ok(report)
}

pub fn test(path: &Path, pw: Option<&str>, prog: &Progress) -> Result<JobReport, String> {
    let mut listing = ArchiveInfo::default();
    list(path, pw, &mut listing)?;
    let files: Vec<&EntryInfo> = listing.entries.iter().filter(|e| !e.d).collect();
    prog.set_totals(files.iter().map(|e| e.s).sum(), files.len() as u64);
    let path = path.to_path_buf();
    let pw = pw.map(str::to_string);
    let mut open = archive(&path, pw.as_ref()).open_for_processing().map_err(friendly)?;
    let mut report = JobReport::default();
    loop {
        if prog.cancelled() {
            break;
        }
        let Some(header) = open.read_header().map_err(friendly)? else { break };
        let h = header.entry();
        let name = h.filename.to_string_lossy().replace('\\', "/");
        let size = h.unpacked_size;
        if !h.is_file() {
            open = header.skip().map_err(friendly)?;
            continue;
        }
        let t0 = prog.tele_start();
        match header.test() {
            Ok(next) => {
                report.files += 1;
                prog.tele_file("test", t0, &name, size, 0);
                prog.add(size);
                prog.file_done();
                open = next;
            }
            Err(e) => {
                report.errors.push(JobError { path: name, error: friendly(e) });
                break;
            }
        }
    }
    report.bytes = prog.done.load(Ordering::Relaxed);
    Ok(report)
}
