//! Small helpers: positional reads, long paths, name safety, media extensions.
use std::fs::{File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn read_exact_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut b = buf;
        let mut off = off;
        while !b.is_empty() {
            let n = f.seek_read(b, off)?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            let tmp = b;
            b = &mut tmp[n..];
            off += n as u64;
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        f.read_exact_at(buf, off)
    }
}

/// Read up to `buf.len()` bytes at `off`; returns how many were read (short only at EOF).
pub fn read_at_most(f: &File, buf: &mut [u8], off: u64) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        #[cfg(windows)]
        let n = {
            use std::os::windows::fs::FileExt;
            f.seek_read(&mut buf[done..], off + done as u64)?
        };
        #[cfg(unix)]
        let n = {
            use std::os::unix::fs::FileExt;
            f.read_at(&mut buf[done..], off + done as u64)?
        };
        if n == 0 {
            break;
        }
        done += n;
    }
    Ok(done)
}

/// Make long Windows paths usable (`\\?\` prefix). Other paths pass through.
pub fn fs_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if s.starts_with(r"\\?\") || s.len() < 240 {
            return p.to_path_buf();
        }
        let abs = match std::path::absolute(p) {
            Ok(a) => a,
            Err(_) => return p.to_path_buf(),
        };
        let a = abs.to_string_lossy().replace('/', "\\");
        if a.starts_with(r"\\?\") {
            PathBuf::from(a)
        } else if let Some(rest) = a.strip_prefix(r"\\") {
            PathBuf::from(format!(r"\\?\UNC\{rest}"))
        } else {
            PathBuf::from(format!(r"\\?\{a}"))
        }
    }
    #[cfg(not(windows))]
    {
        p.to_path_buf()
    }
}

pub fn unix_secs(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

pub fn from_unix_secs(s: i64) -> Option<SystemTime> {
    if s >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_secs(s as u64))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(s.unsigned_abs()))
    }
}

pub fn file_attrs(m: &Metadata) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes()
    }
    #[cfg(not(windows))]
    {
        if m.is_dir() { 0x10 } else if m.permissions().readonly() { 0x1 } else { 0x20 }
    }
}

pub fn is_reparse(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

const MEDIA: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "avif", "heic", "heif", "jxl", "mp3", "aac", "m4a", "ogg", "oga", "opus", "flac", "wma",
    "mp4", "m4v", "mkv", "webm", "avi", "mov", "wmv", "flv", "mpg", "mpeg", "zip", "7z", "rar", "gz", "tgz", "bz2", "xz", "zst",
    "lz4", "lzma", "br", "cab", "jar", "apk", "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub", "vzip", "msix", "nupkg",
];

pub fn is_media_name(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((_, ext)) => {
            let e = ext.to_ascii_lowercase();
            MEDIA.contains(&e.as_str())
        }
        None => false,
    }
}

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3",
    "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// True when `p` (an index path) is a safe relative path: forward slashes, no empty or dot components,
/// no drive letters or streams, no control characters or characters Windows cannot create.
pub fn safe_entry_path(p: &str) -> bool {
    if p.is_empty() || p.len() > crate::layout::MAX_PATH_BYTES {
        return false;
    }
    for comp in p.split('/') {
        if comp.is_empty() || comp == "." || comp == ".." || comp.len() > 255 {
            return false;
        }
        if comp.ends_with(' ') || comp.ends_with('.') {
            return false;
        }
        if comp.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')) {
            return false;
        }
        let stem = comp.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        if RESERVED.contains(&stem.as_str()) {
            return false;
        }
    }
    true
}

pub fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(".vzip-part");
    PathBuf::from(s)
}
