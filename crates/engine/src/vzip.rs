//! .vzip through `vaultzip-format`: listing, extract, test and create.

use super::*;
use std::collections::HashMap;
use vaultzip_format as vf;

fn err(e: vf::FormatError) -> String {
    e.code()
}

fn pw(p: Option<&str>) -> Option<&str> {
    p.filter(|s| !s.is_empty())
}

pub fn list(path: &Path, password: Option<&str>, info: &mut ArchiveInfo) -> Result<(), String> {
    let ar = vf::Archive::open(path, pw(password)).map_err(err)?;
    let encrypted = ar.encrypted();
    info.encrypted_headers = ar.names_encrypted();
    info.can_modify = false;

    // The codec lives in each frame, not in the index: take it from the frame layout.
    // Best effort; "VZIP" is shown when the layout can't be read.
    let mut codecs: HashMap<String, String> = HashMap::new();
    if let Ok(rep) = vf::inspect(path, pw(password)) {
        for c in &rep.chunks {
            if let Some(name) = &c.entry {
                codecs.entry(name.clone()).or_insert_with(|| c.codec.clone());
            }
        }
    }

    info.entries.reserve(ar.entries().len());
    for e in ar.entries() {
        let path = e.path.replace('\\', "/");
        let path = path.trim_matches('/').to_string();
        info.entries.push(EntryInfo {
            u: is_unsafe(&e.path),
            d: e.is_dir,
            s: e.size,
            c: e.packed,
            m: if e.is_dir { String::new() } else { codecs.get(&e.path).cloned().unwrap_or_else(|| "VZIP".into()) },
            r: None,
            t: e.mtime,
            e: encrypted && !e.is_dir,
            a: e.attrs,
            h: "Windows".into(),
            o: None,
            l: false,
            p: path,
        });
    }
    Ok(())
}

pub fn extract(path: &Path, opts: &ExtractOpts, prog: &Progress) -> Result<JobReport, String> {
    let ar = vf::Archive::open(path, pw(opts.password.as_deref())).map_err(err)?;
    let skipped = AtomicU64::new(0);

    // Folders first (including empty ones); files are written by the format crate.
    let mut total = 0u64;
    let mut count = 0u64;
    for e in ar.entries() {
        let name = e.path.trim_end_matches('/');
        if !opts.wants(name) || is_unsafe(&e.path) {
            continue;
        }
        if e.is_dir {
            if let Some(out) = opts.out_path(name) {
                let _ = std::fs::create_dir_all(out);
            }
        } else {
            total += e.size;
            count += 1;
        }
    }
    prog.set_totals(total, count);

    let target = |_i: usize, e: &vf::Entry| -> Option<PathBuf> {
        if e.is_dir {
            return None;
        }
        let name = e.path.trim_end_matches('/');
        if !opts.wants(name) {
            return None;
        }
        if is_unsafe(&e.path) {
            skipped.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let Some(out) = opts.out_path(name) else {
            skipped.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        if !opts.overwrite && out.exists() {
            skipped.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        Some(out)
    };
    let rep = ar.extract_to(&target, opts.overwrite, prog).map_err(err)?;
    Ok(JobReport {
        files: rep.files,
        bytes: rep.bytes,
        bytes_out: rep.bytes,
        skipped: rep.skipped + skipped.into_inner(),
        errors: rep.errors.into_iter().map(|(path, error)| JobError { path, error }).collect(),
        ..Default::default()
    })
}

pub fn test(path: &Path, password: Option<&str>, prog: &Progress) -> Result<JobReport, String> {
    let ar = vf::Archive::open(path, pw(password)).map_err(err)?;
    let files = ar.entries().iter().filter(|e| !e.is_dir);
    prog.set_totals(files.clone().map(|e| e.size).sum(), files.count() as u64);
    let rep = ar.test(prog).map_err(err)?;
    Ok(JobReport {
        files: rep.files,
        bytes: rep.bytes,
        errors: rep.errors.into_iter().map(|(path, error)| JobError { path, error }).collect(),
        ..Default::default()
    })
}

pub fn create(sources: &[PathBuf], opts: &create::CreateOpts, prog: &Progress) -> Result<JobReport, String> {
    use create::Level;
    let codec = match opts.codec.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("zstd") => vf::Codec::Zstd,
        Some("lz4") => vf::Codec::Lz4,
        Some("store") => vf::Codec::Store,
        Some(other) => return Err(format!("Unknown compression {other}. Choose zstd, lz4 or store.")),
    };
    let level = match (codec, opts.level) {
        (vf::Codec::Zstd, Level::Fast) => 1,
        (vf::Codec::Zstd, Level::Normal) => 3,
        (vf::Codec::Zstd, Level::Max) => 19,
        _ => 0,
    };
    let mut w = vf::WriteOptions {
        codec,
        level,
        password: pw(opts.password.as_deref()).map(str::to_string),
        encrypt_names: opts.encrypt_names,
        smart_store: opts.smart_store,
        ..Default::default()
    };
    match opts.aead.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") => {}
        Some("aes-256-gcm") => w.aead = vf::AeadKind::Aes256Gcm,
        Some("xchacha20-poly1305") => w.aead = vf::AeadKind::XChaCha20Poly1305,
        Some(other) => return Err(format!("Unknown encryption {other}. Choose aes-256-gcm or xchacha20-poly1305.")),
    }
    w.kdf = match opts.kdf.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("standard") => Some(vf::KdfParams::recommended()),
        Some("strong") => Some(vf::KdfParams::strong()),
        Some(other) => return Err(format!("Unknown key strength {other}. Choose standard or strong.")),
    };
    match vf::create(&opts.output, sources, &w, prog) {
        Ok(rep) => Ok(JobReport {
            files: rep.files,
            bytes: rep.bytes_in,
            bytes_out: rep.bytes_out,
            ms: rep.millis,
            output: opts.output.display().to_string(),
            skipped: 0,
            errors: rep.skipped.into_iter().map(|(path, error)| JobError { path, error }).collect(),
        }),
        Err(e) => Err(if prog.cancelled() { CANCELLED.into() } else { err(e) }),
    }
}
