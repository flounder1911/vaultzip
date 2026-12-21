//! Archive engine: listing, extracting, testing and creating archives.

pub mod create;
pub mod inspect;
pub mod rar;
pub mod sevenz;
pub mod tarf;
pub mod vzip;
pub mod zipf;
#[cfg(test)] mod tests;
#[cfg(test)] mod tests_api;

use serde::Serialize;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One item inside an archive. Short field names keep the JSON small for
/// archives with hundreds of thousands of entries.
#[derive(Serialize, Clone, Debug, Default)]
pub struct EntryInfo {
    /// path inside the archive, '/' separated, no trailing slash
    pub p: String,
    /// is a folder
    pub d: bool,
    /// size in bytes
    pub s: u64,
    /// packed size in bytes (0 = unknown, e.g. solid archives)
    pub c: u64,
    /// compression method
    pub m: String,
    /// CRC32
    pub r: Option<u32>,
    /// modified, unix seconds UTC
    pub t: Option<i64>,
    /// encrypted
    pub e: bool,
    /// raw attributes (Windows attributes, or unix mode << 16)
    pub a: u32,
    /// host system that wrote the entry
    pub h: String,
    /// byte offset of the entry header inside the archive
    pub o: Option<u64>,
    /// path tries to escape the output folder (absolute or ..)
    pub u: bool,
    /// is a symbolic link
    pub l: bool,
}

#[derive(Serialize, Debug, Default)]
pub struct ArchiveInfo {
    pub path: String,
    pub name: String,
    pub format: String,
    pub file_size: u64,
    pub entries: Vec<EntryInfo>,
    pub comment: String,
    pub solid: bool,
    pub encrypted_headers: bool,
    pub multi_volume: bool,
    pub recovery_record: bool,
    pub can_modify: bool,
    pub notes: Vec<String>,
    pub list_ms: u64,
}

#[derive(Serialize, Debug, Default)]
pub struct JobReport {
    pub files: u64,
    pub bytes: u64,
    pub bytes_out: u64,
    pub ms: u64,
    pub output: String,
    pub skipped: u64,
    pub errors: Vec<JobError>,
}

#[derive(Serialize, Debug, Clone)]
pub struct JobError {
    pub path: String,
    pub error: String,
}

/// Shared state of the running job: progress counters read by the UI ticker,
/// the cancel flag, and job-wide settings every writer needs.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub files_done: AtomicU64,
    pub files_total: AtomicU64,
    pub cancel: AtomicBool,
    /// The archive's Mark-of-the-Web (its Zone.Identifier stream) when it came
    /// from the internet. Copied onto extracted files that can run code, so
    /// Windows still warns before opening them.
    pub zone: std::sync::OnceLock<Vec<u8>>,
    tele: std::sync::OnceLock<TeleSink>,
}

/// Where telemetry records go.
pub type TeleSink = std::sync::Arc<dyn Fn(vaultzip_io_pipeline::Telemetry) + Send + Sync>;

impl Progress {
    pub fn add(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }
    pub fn file_done(&self) {
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn set_totals(&self, bytes: u64, files: u64) {
        self.total.store(bytes, Ordering::Relaxed);
        self.files_total.store(files, Ordering::Relaxed);
    }

    /// Send telemetry records to `f`. Only the first call has an effect.
    pub fn set_telemetry(&self, f: TeleSink) {
        let _ = self.tele.set(f);
    }

    /// Emit one telemetry record (does nothing when no sink is set).
    pub fn tele(&self, t: vaultzip_io_pipeline::Telemetry) {
        if let Some(f) = self.tele.get() {
            f(t);
        }
    }

    /// Start time for a per-file record; None (and no clock read) without a sink.
    pub(crate) fn tele_start(&self) -> Option<std::time::Instant> {
        self.tele.get().map(|_| std::time::Instant::now())
    }

    /// One `File` record for a finished file; no-op when `started` is None.
    pub(crate) fn tele_file(&self, job: &str, started: Option<std::time::Instant>, path: &str, raw: u64, packed: u64) {
        let Some(t0) = started else { return };
        self.tele(vaultzip_io_pipeline::Telemetry::File {
            job: job.to_string(),
            ts_ms: vaultzip_io_pipeline::now_ms(),
            path: path.to_string(),
            raw,
            packed,
            micros: t0.elapsed().as_micros() as u64,
            thread: rayon::current_thread_index().unwrap_or(0),
        });
    }
}

impl vaultzip_io_pipeline::Observer for Progress {
    fn bytes(&self, n: u64) {
        self.add(n);
    }
    fn file_done(&self) {
        Progress::file_done(self);
    }
    fn file_written(&self, path: &Path) {
        if let Some(zone) = self.zone.get()
            && can_run_code(&path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        {
            mark_from_internet(path, zone);
        }
    }
    fn cancelled(&self) -> bool {
        Progress::cancelled(self)
    }
    fn telemetry(&self, t: vaultzip_io_pipeline::Telemetry) {
        self.tele(t);
    }
}

pub const CANCELLED: &str = "Cancelled";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Codec {
    None,
    Gz,
    Xz,
    Bz2,
    Zst,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Zip,
    SevenZ,
    Rar,
    Tar(Codec),
    Single(Codec),
    Vzip,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Zip => "ZIP",
            Format::SevenZ => "7z",
            Format::Rar => "RAR",
            Format::Tar(Codec::None) => "TAR",
            Format::Tar(Codec::Gz) => "TAR.GZ",
            Format::Tar(Codec::Xz) => "TAR.XZ",
            Format::Tar(Codec::Bz2) => "TAR.BZ2",
            Format::Tar(Codec::Zst) => "TAR.ZST",
            Format::Single(Codec::Gz) => "GZIP",
            Format::Single(Codec::Xz) => "XZ",
            Format::Single(Codec::Bz2) => "BZIP2",
            Format::Single(Codec::Zst) => "ZSTD",
            Format::Single(Codec::None) => "FILE",
            Format::Vzip => "VZIP",
        }
    }
}

/// What to extract and where.
pub struct ExtractOpts {
    pub dest: PathBuf,
    /// Archive paths chosen by the user (files or folders). None = everything.
    pub selection: Option<HashSet<String>>,
    /// Folder inside the archive to strip from output paths (when extracting
    /// a selection from inside a subfolder).
    pub base: String,
    pub password: Option<String>,
    pub overwrite: bool,
}

impl ExtractOpts {
    /// True when this archive path is in the selection (directly or via a
    /// selected parent folder).
    pub fn wants(&self, path: &str) -> bool {
        let Some(sel) = &self.selection else { return true };
        if sel.contains(path) {
            return true;
        }
        let mut p = path;
        while let Some(i) = p.rfind('/') {
            p = &p[..i];
            if sel.contains(p) {
                return true;
            }
        }
        false
    }

    /// Output path for an archive path; None if the path is unsafe.
    pub fn out_path(&self, archive_path: &str) -> Option<PathBuf> {
        let rel = safe_rel(archive_path)?;
        let rel = if self.base.is_empty() {
            rel
        } else {
            let base = safe_rel(&self.base).unwrap_or_default();
            rel.strip_prefix(&base).map(Path::to_path_buf).unwrap_or(rel)
        };
        if rel.as_os_str().is_empty() {
            return None;
        }
        Some(self.dest.join(rel))
    }
}

/// Clean an archive path into a relative path that cannot leave the output
/// folder. Returns None for paths that try to (absolute, drive letters, ..).
pub fn safe_rel(path: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return None,
            p if p.contains(':') && out.as_os_str().is_empty() && p.len() == 2 => return None,
            p => out.push(clean_component(p)),
        }
    }
    if path.starts_with('/') || path.starts_with('\\') {
        // absolute paths are flagged, but still extracted under the output folder
    }
    Some(out)
}

/// True when an archive path would escape the output folder.
pub fn is_unsafe(path: &str) -> bool {
    path.starts_with('/')
        || path.starts_with('\\')
        || path.split(['/', '\\']).any(|p| p == "..")
        || (path.len() > 1 && path.as_bytes()[1] == b':')
}

/// Replace characters Windows does not allow in names.
fn clean_component(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if (c as u32) < 32 => '_',
            c => c,
        })
        .collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
        if out.is_empty() {
            out.push('_');
        }
    }
    let upper = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        out.insert(0, '_');
    }
    out
}

/// Absolute path with the \\?\ prefix so names past 260 characters work.
pub fn long_path(p: &Path) -> io::Result<PathBuf> {
    let abs = std::path::absolute(p)?;
    // The \\?\ prefix is Windows-only; elsewhere an absolute path is already the whole answer.
    if !cfg!(windows) {
        return Ok(abs);
    }
    let s = abs.as_os_str().to_string_lossy();
    if s.starts_with(r"\\?\") {
        Ok(abs)
    } else if let Some(unc) = s.strip_prefix(r"\\") {
        Ok(PathBuf::from(format!(r"\\?\UNC\{unc}")))
    } else {
        Ok(PathBuf::from(format!(r"\\?\{s}")))
    }
}

pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        s.trim_start_matches(r"\\?\").to_string()
    }
}

/// Detect the archive format from its first bytes (falling back to the name).
pub fn detect(path: &Path) -> Result<Format, String> {
    let mut head = [0u8; 8];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .map_err(|e| format!("Can't open {}: {e}", path.display()))?;
    let h = &head[..n];
    let name = path.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();

    // 0x89 "VZIP": only then ask the format crate to confirm the whole header.
    if name.ends_with(".vzip") || (h.starts_with(&[0x89, b'V', b'Z', b'I', b'P']) && vaultzip_format::is_vzip(path)) {
        return Ok(Format::Vzip);
    }
    if h.starts_with(b"PK\x03\x04") || h.starts_with(b"PK\x05\x06") || h.starts_with(b"PK\x07\x08") {
        return Ok(Format::Zip);
    }
    if h.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return Ok(Format::SevenZ);
    }
    if h.starts_with(b"Rar!\x1a\x07") {
        return Ok(Format::Rar);
    }
    let codec = if h.starts_with(&[0x1F, 0x8B]) {
        Some(Codec::Gz)
    } else if h.starts_with(&[0xFD, b'7', b'z', b'X', b'Z', 0x00]) {
        Some(Codec::Xz)
    } else if h.starts_with(b"BZh") {
        Some(Codec::Bz2)
    } else if h.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        Some(Codec::Zst)
    } else {
        None
    };
    if let Some(c) = codec {
        // A compressed stream is a tarball when its first block has the ustar magic.
        let is_tar = tarf::peek_is_tar(path, c).unwrap_or(false)
            || name.contains(".tar.")
            || name.ends_with(".tgz")
            || name.ends_with(".txz")
            || name.ends_with(".tbz2")
            || name.ends_with(".tzst");
        return Ok(if is_tar { Format::Tar(c) } else { Format::Single(c) });
    }
    if tarf::peek_is_tar(path, Codec::None).unwrap_or(false) || name.ends_with(".tar") {
        return Ok(Format::Tar(Codec::None));
    }
    // Self-extracting or prefixed zips: let the zip reader try.
    if name.ends_with(".zip") || name.ends_with(".exe") || name.ends_with(".jar") || name.ends_with(".apk") {
        return Ok(Format::Zip);
    }
    Err("This file isn't an archive VaultZip can read (vzip, zip, 7z, rar, tar, gz, xz, bz2, zst).".into())
}

/// Output folder for "extract": a folder named after the archive, next to
/// it, or the archive's own folder when the archive already has one top folder.
pub fn smart_dest(archive: &Path, entries: &[EntryInfo], here: bool) -> PathBuf {
    let parent = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    if here || single_top_folder(entries) {
        return parent;
    }
    parent.join(archive_stem(archive))
}

pub fn archive_stem(archive: &Path) -> String {
    let name = archive.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_lowercase();
    for ext in [
        ".vzip", ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tgz", ".txz", ".tbz2", ".tzst", ".tar", ".zip", ".7z",
        ".rar", ".gz", ".xz", ".bz2", ".zst", ".jar", ".apk", ".exe",
    ] {
        if lower.ends_with(ext) && lower.len() > ext.len() {
            return name[..name.len() - ext.len()].to_string();
        }
    }
    name
}

fn single_top_folder(entries: &[EntryInfo]) -> bool {
    let mut top: Option<&str> = None;
    let mut any = false;
    for e in entries {
        let p = e.p.trim_start_matches('/');
        let (first, rest) = match p.split_once('/') {
            Some((a, b)) => (a, b),
            None => (p, ""),
        };
        if !e.d && rest.is_empty() {
            return false; // a loose file at the top level
        }
        match top {
            None => top = Some(first),
            Some(t) if t == first => {}
            _ => return false,
        }
        any = true;
    }
    any
}

/// DOS date/time (local time) to unix seconds.
pub fn dos_to_unix(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Option<i64> {
    if year < 1980 || month == 0 || day == 0 {
        return None;
    }
    let days = days_from_civil(year as i64, month as i64, day as i64);
    let local = days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64;
    // The offset depends on the date (daylight saving): guess with today's,
    // then use the offset in force at that moment.
    let guess = local - offset_at(local - local_offset_secs());
    Some(local - offset_at(guess))
}

/// Packed 32-bit DOS time (date << 16 | time).
pub fn dos_packed_to_unix(v: u32) -> Option<i64> {
    let date = (v >> 16) as u16;
    let time = (v & 0xFFFF) as u16;
    dos_to_unix(
        1980 + (date >> 9),
        ((date >> 5) & 0xF) as u8,
        (date & 0x1F) as u8,
        (time >> 11) as u8,
        ((time >> 5) & 0x3F) as u8,
        ((time & 0x1F) * 2) as u8,
    )
}

/// Windows FILETIME (100 ns since 1601) to unix seconds.
pub fn filetime_to_unix(ft: u64) -> Option<i64> {
    if ft == 0 {
        return None;
    }
    Some((ft / 10_000_000) as i64 - 11_644_473_600)
}

pub fn unix_to_system(t: i64) -> Option<SystemTime> {
    (t >= 0).then(|| UNIX_EPOCH + Duration::from_secs(t as u64))
}

pub fn system_to_unix(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

fn local_offset_secs() -> i64 {
    use std::sync::OnceLock;
    static OFF: OnceLock<i64> = OnceLock::new();
    *OFF.get_or_init(|| {
        time::UtcOffset::current_local_offset()
            .map(|o| o.whole_seconds() as i64)
            .unwrap_or(0)
    })
}

/// Local UTC offset (seconds) in force at unix time `t`, cached per hour.
fn offset_at(t: i64) -> i64 {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CACHE: RefCell<HashMap<i64, i64>> = RefCell::new(HashMap::new());
    }
    let hour = t.div_euclid(3600);
    CACHE.with(|c| {
        if let Some(&o) = c.borrow().get(&hour) {
            return o;
        }
        let o = time::OffsetDateTime::from_unix_timestamp(hour * 3600)
            .ok()
            .and_then(|dt| time::UtcOffset::local_offset_at(dt).ok())
            .map(|o| o.whole_seconds() as i64)
            .unwrap_or_else(local_offset_secs);
        let mut map = c.borrow_mut();
        if map.len() > 50_000 {
            map.clear();
        }
        map.insert(hour, o);
        o
    })
}

/// Unix seconds to local DOS date/time parts.
pub fn unix_to_local_parts(t: i64) -> (u16, u8, u8, u8, u8, u8) {
    let local = t + offset_at(t);
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    (y as u16, m as u8, d as u8, (secs / 3600) as u8, ((secs % 3600) / 60) as u8, (secs % 60) as u8)
}

// Howard Hinnant's civil date algorithms.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Never reserve more than this up front: sizes in archive headers come from
/// whoever made the archive, and a lie would fill the disk.
const PREALLOC_MAX: u64 = 1 << 30;

/// Copy a reader into a file with big writes, reporting progress and
/// honouring cancel. See `write_with` for how existing files are handled.
pub fn write_stream(
    reader: &mut dyn Read,
    out_path: &Path,
    size_hint: u64,
    mtime: Option<i64>,
    buf: &mut [u8],
    prog: &Progress,
) -> Result<u64, String> {
    write_with(out_path, size_hint, mtime, prog, &mut |out| copy_into(reader, out, buf, prog))
}

/// Create `out_path` and let `produce` fill it (it returns the bytes written).
///
/// A file that already exists is only replaced once the new one is complete
/// (written next to it, then renamed over it), so a failed or cancelled job
/// never damages the user's copy. Whatever this call created is removed again
/// on any error.
pub fn write_with(
    out_path: &Path,
    size_hint: u64,
    mtime: Option<i64>,
    prog: &Progress,
    produce: &mut dyn FnMut(&mut File) -> Result<u64, String>,
) -> Result<u64, String> {
    // Fast path: a brand-new file in a folder the caller already made (one
    // system call, no extra rename). The folder is only made here when missing:
    // checking it for every file cost about a tenth of the extraction time.
    let create = || File::options().write(true).create_new(true).open(out_path);
    let first = match create() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("create folder: {e}"))?;
            }
            create()
        }
        r => r,
    };
    let (mut out, part) = match first {
        Ok(f) => (f, None),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let part = part_path(out_path);
            let f = File::create(&part).map_err(|e| format!("create: {e}"))?;
            (f, Some(part))
        }
        Err(e) => return Err(format!("create: {e}")),
    };
    let written_to = part.as_deref().unwrap_or(out_path).to_path_buf();
    // Reserving big files up front keeps them in few fragments.
    let reserve = size_hint.min(PREALLOC_MAX);
    let reserved = reserve > BUF as u64 && out.set_len(reserve).is_ok();
    let result = produce(&mut out).and_then(|written| {
        if reserved && written < reserve {
            out.set_len(written).map_err(|e| format!("write: {e}"))?;
        }
        if let Some(st) = mtime.and_then(unix_to_system) {
            let _ = out.set_modified(st);
        }
        Ok(written)
    });
    drop(out);
    match result {
        Ok(written) => {
            if let Some(part) = &part {
                // Replaces the old file (or a link that sat there) without following it.
                if let Err(e) = std::fs::rename(part, out_path) {
                    let _ = std::fs::remove_file(part);
                    return Err(format!("replace: {e}"));
                }
            }
            if let Some(zone) = prog.zone.get() {
                mark_from_internet(out_path, zone);
            }
            Ok(written)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&written_to);
            Err(e)
        }
    }
}

fn copy_into(reader: &mut dyn Read, out: &mut File, buf: &mut [u8], prog: &Progress) -> Result<u64, String> {
    let mut written = 0u64;
    loop {
        if prog.cancelled() {
            return Err(CANCELLED.into());
        }
        let mut n = 0;
        while n < buf.len() {
            match reader.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(read_error(e)),
            }
        }
        if n == 0 {
            break;
        }
        io::Write::write_all(out, &buf[..n]).map_err(|e| format!("write: {e}"))?;
        written += n as u64;
        prog.add(n as u64);
        if n < buf.len() {
            break;
        }
    }
    Ok(written)
}

fn read_error(e: io::Error) -> String {
    let s = e.to_string();
    let l = s.to_lowercase();
    if l.contains("checksum") || l.contains("crc") {
        "Damaged: the data doesn't match its checksum".into()
    } else if l.contains("password") {
        "WRONG_PASSWORD".into()
    } else {
        format!("read: {s}")
    }
}

/// `name.ext` -> `name.ext.vaultzip-part` in the same folder.
pub fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".vaultzip-part");
    PathBuf::from(s)
}

// ---------- Mark-of-the-Web ----------

/// The archive's Zone.Identifier stream when it marks the file as coming from
/// the internet or an untrusted zone (ZoneId 3 or 4).
pub fn read_zone(archive: &Path) -> Option<Vec<u8>> {
    if !cfg!(windows) {
        return None; // Zone.Identifier streams are an NTFS feature
    }
    let mut ads = archive.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let data = std::fs::read(PathBuf::from(ads)).ok()?;
    let text = String::from_utf8_lossy(&data);
    let zone = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("ZoneId="))
        .and_then(|v| v.trim().parse::<u32>().ok())?;
    (zone >= 3).then_some(data)
}

/// File types Windows treats as able to run code or carry macros.
pub fn can_run_code(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "exe" | "dll" | "msi" | "msix" | "msixbundle" | "appx" | "appxbundle" | "appinstaller" | "bat" | "cmd"
            | "com" | "scr" | "pif" | "cpl" | "ps1" | "psm1" | "psd1" | "ps1xml" | "vbs" | "vbe" | "js" | "jse"
            | "wsf" | "wsh" | "wsc" | "hta" | "lnk" | "url" | "website" | "scf" | "reg" | "inf" | "jar" | "msc"
            | "chm" | "hlp" | "application" | "gadget" | "sys" | "drv" | "ocx" | "iso" | "img" | "vhd" | "vhdx"
            | "html" | "htm" | "xhtml" | "mht" | "mhtml" | "svg" | "pdf" | "doc" | "docm" | "docx" | "dot" | "dotm"
            | "xls" | "xlsm" | "xlsx" | "xlsb" | "xlam" | "xll" | "ppt" | "pptm" | "pptx" | "ppam" | "ppsm" | "rtf"
            | "one" | "zip" | "vzip" | "7z" | "rar" | "cab" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst"
    )
}

/// Copy the archive's Mark-of-the-Web onto an extracted file that can run code.
pub fn mark_from_internet(file: &Path, zone: &[u8]) {
    if !cfg!(windows) {
        return; // Zone.Identifier streams are an NTFS feature
    }
    let name = file.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    if !can_run_code(&name) {
        return;
    }
    let mut ads = file.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let _ = std::fs::write(PathBuf::from(ads), zone);
}

pub fn set_mtime(path: &Path, t: Option<i64>) {
    if let Some(st) = t.and_then(unix_to_system)
        && let Ok(f) = File::options().write(true).open(path)
    {
        let _ = f.set_modified(st);
    }
}

pub const BUF: usize = 1 << 20;

// ---------- dispatch: one entry point per job, whatever the format ----------

fn pw_of(p: Option<&str>) -> Option<&str> {
    p.filter(|s| !s.is_empty())
}

/// Open an archive and list what's inside.
pub fn list_any(path: &Path, password: Option<&str>) -> Result<ArchiveInfo, String> {
    let fmt = detect(path)?;
    let password = pw_of(password);
    let start = std::time::Instant::now();
    let mut info = ArchiveInfo {
        path: path.display().to_string(),
        name: path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        format: fmt.label().into(),
        file_size: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        ..Default::default()
    };
    match fmt {
        Format::Zip => zipf::list(path, &mut info)?,
        Format::SevenZ => sevenz::list(path, password, &mut info)?,
        Format::Rar => rar::list(path, password, &mut info)?,
        Format::Tar(c) => tarf::list(path, c, &mut info)?,
        Format::Single(c) => tarf::single_list(path, c, &mut info)?,
        Format::Vzip => vzip::list(path, password, &mut info)?,
    }
    if matches!(fmt, Format::Tar(_)) {
        info.notes.push("Tar archives compress everything as one stream, so per-file packed sizes don't exist.".into());
    }
    if info.solid && fmt == Format::SevenZ {
        info.notes.push("Solid 7z: files share compression blocks, so per-file packed sizes aren't stored.".into());
    }
    info.list_ms = start.elapsed().as_millis() as u64;
    Ok(info)
}

/// Extract (all or a selection) according to `opts`. Creates `opts.dest` if needed.
pub fn extract_any(path: &Path, opts: &ExtractOpts, prog: &Progress) -> Result<JobReport, String> {
    let fmt = detect(path)?;
    let opts_pw;
    let opts = if opts.password.as_deref().is_some_and(str::is_empty) {
        opts_pw = ExtractOpts {
            dest: opts.dest.clone(),
            selection: opts.selection.clone(),
            base: opts.base.clone(),
            password: None,
            overwrite: opts.overwrite,
        };
        &opts_pw
    } else {
        opts
    };
    std::fs::create_dir_all(&opts.dest).map_err(|e| format!("Can't create {}: {e}", display_path(&opts.dest)))?;
    let start = std::time::Instant::now();
    let mut report = match fmt {
        Format::Zip => zipf::extract(path, opts, prog)?,
        Format::SevenZ => sevenz::extract(path, opts, prog)?,
        Format::Rar => rar::extract(path, opts, prog)?,
        Format::Tar(c) => tarf::extract(path, c, opts, prog)?,
        Format::Single(c) => tarf::single_extract(path, c, opts, prog)?,
        Format::Vzip => vzip::extract(path, opts, prog)?,
    };
    report.ms = start.elapsed().as_millis() as u64;
    if report.output.is_empty() {
        report.output = display_path(&opts.dest);
    }
    if prog.cancelled() {
        return Err(CANCELLED.into());
    }
    Ok(report)
}

/// Read every file and check it against the archive's checksums, writing nothing.
pub fn test_any(path: &Path, password: Option<&str>, prog: &Progress) -> Result<JobReport, String> {
    let fmt = detect(path)?;
    let pw = pw_of(password);
    let start = std::time::Instant::now();
    let mut rep = match fmt {
        Format::Zip => zipf::test(path, pw, prog)?,
        Format::SevenZ => sevenz::test(path, pw, prog)?,
        Format::Rar => rar::test(path, pw, prog)?,
        Format::Tar(c) => tarf::test(path, c, prog)?,
        Format::Single(c) => tarf::single_test(path, c, prog)?,
        Format::Vzip => vzip::test(path, pw, prog)?,
    };
    rep.ms = start.elapsed().as_millis() as u64;
    if prog.cancelled() {
        return Err(CANCELLED.into());
    }
    Ok(rep)
}

pub use inspect::inspect_archive;

// ---------- scheduling ----------

/// Runs `f` on every job across the thread pool, in the order given (callers
/// sort biggest first). Each worker takes the next job from a shared counter,
/// so the big files are spread over all threads instead of queueing on one,
/// and the job finishes close to the time of its single biggest file.
pub fn par_lpt<T: Sync, S>(jobs: &[T], init: impl Fn() -> S + Sync, f: impl Fn(&mut S, &T) + Sync) {
    let next = AtomicUsize::new(0);
    let workers = rayon::current_num_threads().min(jobs.len());
    if workers == 0 {
        return;
    }
    rayon::scope(|s| {
        for _ in 0..workers {
            s.spawn(|_| {
                let mut state = init();
                while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    f(&mut state, job);
                }
            });
        }
    });
}

/// `par_lpt` that keeps the results in the jobs' original order: jobs start
/// biggest first (by `size`), results come back indexed like `jobs`.
pub fn par_lpt_map<T: Sync, S, R: Send>(
    jobs: &[T],
    size: impl Fn(&T) -> u64,
    init: impl Fn() -> S + Sync,
    f: impl Fn(&mut S, &T) -> R + Sync,
) -> Vec<R> {
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(size(&jobs[i])));
    let slots: Vec<std::sync::Mutex<Option<R>>> = jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    par_lpt(&order, init, |state, &i| {
        let r = f(state, &jobs[i]);
        *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
    });
    slots
        .into_iter()
        .map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).expect("every job ran"))
        .collect()
}
