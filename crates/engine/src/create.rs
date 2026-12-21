//! Creating archives: zip (compressed on all cores), 7z (LZMA2, multi-threaded),
//! tar.zst (multi-threaded zstd) and tar.gz.

use super::*;
use std::fs;
use std::io::{BufWriter, Write};
use zip::write::{SimpleFileOptions, ZipFileBuilder};
use zip::{CompressionMethod, ZipWriter};

pub struct Item {
    pub abs: PathBuf,
    /// name inside the archive, '/' separated
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Fast,
    Normal,
    Max,
}

impl Level {
    pub fn parse(s: &str) -> Level {
        match s {
            "fast" => Level::Fast,
            "max" => Level::Max,
            _ => Level::Normal,
        }
    }
}

pub struct CreateOpts {
    pub output: PathBuf,
    pub format: String,
    pub level: Level,
    pub password: Option<String>,
    /// Store already-compressed media instead of recompressing it (zip, vzip).
    pub smart_store: bool,
    /// vzip only: "zstd" | "lz4" | "store". None = zstd.
    pub codec: Option<String>,
    /// vzip only: "aes-256-gcm" | "xchacha20-poly1305". None = the format's default.
    pub aead: Option<String>,
    /// vzip only: "standard" | "strong". None = standard.
    pub kdf: Option<String>,
    /// vzip only: hide names when a password is set.
    pub encrypt_names: bool,
}

impl Default for CreateOpts {
    fn default() -> Self {
        CreateOpts {
            output: PathBuf::new(),
            format: "zip".into(),
            level: Level::Normal,
            password: None,
            smart_store: true,
            codec: None,
            aead: None,
            kdf: None,
            encrypt_names: true,
        }
    }
}

/// Gather files and folders under the sources. `prefix` puts them inside a
/// folder of the archive.
pub fn walk(sources: &[PathBuf], prefix: &str) -> Result<Vec<Item>, String> {
    let mut items = Vec::new();
    let prefix = prefix.trim_matches('/');
    for src in sources {
        let meta = fs::symlink_metadata(src).map_err(|e| format!("Can't read {}: {e}", src.display()))?;
        let base = src.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "root".into());
        let top = if prefix.is_empty() { base } else { format!("{prefix}/{base}") };
        if meta.is_dir() {
            let mut stack = vec![(src.clone(), top)];
            while let Some((dir, name)) = stack.pop() {
                items.push(Item {
                    abs: dir.clone(),
                    name: name.clone(),
                    is_dir: true,
                    size: 0,
                    mtime: fs::metadata(&dir).ok().and_then(|m| m.modified().ok()).and_then(system_to_unix),
                });
                let rd = fs::read_dir(&dir).map_err(|e| format!("Can't read {}: {e}", dir.display()))?;
                for ent in rd.flatten() {
                    let Ok(ft) = ent.file_type() else { continue };
                    let child = format!("{name}/{}", ent.file_name().to_string_lossy());
                    if ft.is_symlink() {
                        continue; // never follow links: avoids loops and surprises
                    }
                    if ft.is_dir() {
                        stack.push((ent.path(), child));
                    } else if let Ok(m) = ent.metadata() {
                        items.push(Item {
                            abs: ent.path(),
                            name: child,
                            is_dir: false,
                            size: m.len(),
                            mtime: m.modified().ok().and_then(system_to_unix),
                        });
                    }
                }
            }
        } else {
            items.push(Item {
                abs: src.clone(),
                name: top,
                is_dir: false,
                size: meta.len(),
                mtime: meta.modified().ok().and_then(system_to_unix),
            });
        }
    }
    Ok(items)
}

/// File types that are already compressed: recompressing them wastes time.
pub fn is_precompressed(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "heic" | "jxl" | "mp4" | "mkv" | "mov" | "webm" | "avi"
            | "m4v" | "mp3" | "aac" | "m4a" | "ogg" | "opus" | "flac" | "zip" | "7z" | "rar" | "gz" | "xz" | "bz2"
            | "zst" | "tgz" | "cab" | "jar" | "apk" | "docx" | "xlsx" | "pptx" | "epub" | "woff" | "woff2" | "pak"
            | "nupkg" | "whl" | "msix" | "appx"
    )
}

struct Counting<'a, R> {
    inner: R,
    prog: &'a Progress,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.prog.cancelled() {
            return Err(io::Error::other(CANCELLED));
        }
        let n = self.inner.read(buf)?;
        self.prog.add(n as u64);
        Ok(n)
    }
}

pub fn create(sources: &[PathBuf], opts: &CreateOpts, prog: &Progress) -> Result<JobReport, String> {
    let items = walk(sources, "")?;
    let files = items.iter().filter(|i| !i.is_dir).count() as u64;
    prog.set_totals(items.iter().map(|i| i.size).sum(), files);
    if let Some(parent) = opts.output.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if opts.format == "vzip" {
        return super::vzip::create(sources, opts, prog);
    }
    let tmp = part_path(&opts.output);
    let result = match opts.format.as_str() {
        "zip" => create_zip(&tmp, &items, opts, prog),
        "7z" => create_7z(&tmp, &items, opts, prog),
        "tar.zst" | "tar.gz" => create_tar(&tmp, &items, opts, prog),
        other => Err(format!("Unknown format {other}")),
    };
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(if prog.cancelled() { CANCELLED.into() } else { e });
    }
    if let Err(e) = fs::rename(&tmp, &opts.output) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Can't save {}: {e}", opts.output.display()));
    }
    Ok(JobReport {
        files,
        bytes: prog.done.load(Ordering::Relaxed),
        bytes_out: fs::metadata(&opts.output).map(|m| m.len()).unwrap_or(0),
        output: opts.output.display().to_string(),
        ..Default::default()
    })
}

fn create_zip(out: &Path, items: &[Item], opts: &CreateOpts, prog: &Progress) -> Result<(), String> {
    let file = File::create(out).map_err(|e| format!("Can't create the archive: {e}"))?;
    let mut w = ZipWriter::new(BufWriter::with_capacity(1 << 20, file));
    add_to_zip(&mut w, items, opts, prog)?;
    let mut buffered = w.finish().map_err(|e| e.to_string())?;
    buffered.flush().map_err(|e| e.to_string())?;
    let file = buffered.into_inner().map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())
}

fn zip_time(t: Option<i64>) -> zip::DateTime {
    let (y, mo, d, h, mi, s) = unix_to_local_parts(t.unwrap_or(0));
    zip::DateTime::from_date_and_time(y.clamp(1980, 2107), mo, d, h, mi, s).unwrap_or_default()
}

fn zip_options(item: &Item, opts: &CreateOpts) -> SimpleFileOptions {
    let store = opts.smart_store && is_precompressed(&item.name);
    let (method, level) = if store {
        (CompressionMethod::Stored, None)
    } else {
        let l = match opts.level {
            Level::Fast => 1,
            Level::Normal => 6,
            Level::Max => 9,
        };
        (CompressionMethod::Deflated, Some(l))
    };
    SimpleFileOptions::default()
        .compression_method(method)
        .compression_level(level)
        .last_modified_time(zip_time(item.mtime))
        .large_file(item.size >= 0xFFFF_0000)
}

/// Append items to a zip. Without a password, files are compressed in
/// parallel (in memory-bounded batches) and appended in order.
pub fn add_to_zip<W: Write + io::Seek + Send>(
    w: &mut ZipWriter<W>,
    items: &[Item],
    opts: &CreateOpts,
    prog: &Progress,
) -> Result<(), String> {
    for d in items.iter().filter(|i| i.is_dir) {
        let o = zip_options(d, opts);
        w.add_directory(format!("{}/", d.name), o).map_err(|e| e.to_string())?;
    }
    let files: Vec<&Item> = items.iter().filter(|i| !i.is_dir).collect();

    let mut buf = vec![0u8; BUF];
    if let Some(pw) = opts.password.as_deref().filter(|p| !p.is_empty()) {
        // AES-256: encryption happens inside the writer, so one file at a time.
        for it in files {
            stream_file(w, it, zip_options(it, opts).with_aes_encryption(zip::AesMode::Aes256, pw), &mut buf, prog)?;
        }
        return Ok(());
    }

    // Big files would have to sit in memory to be compressed in parallel the
    // in-memory way, so they take the spill route below.
    const LARGE: u64 = if cfg!(test) { 1 << 20 } else { 256 << 20 };
    let (big, files): (Vec<&Item>, Vec<&Item>) = files.into_iter().partition(|i| i.size > LARGE);
    if !big.is_empty() {
        add_big_files(w, &big, opts, prog)?;
    }

    // Batches of up to ~512 MB of input keep memory bounded.
    const BATCH: u64 = 512 << 20;
    let mut start = 0;
    while start < files.len() {
        let mut end = start;
        let mut sum = 0u64;
        while end < files.len() && (end == start || sum + files[end].size <= BATCH) {
            sum += files[end].size;
            end += 1;
        }
        let prepared: Vec<Result<zip::write::PreparedZipFile, String>> = par_lpt_map(
                &files[start..end],
                |it| it.size,
                || vec![0u8; BUF],
                |buf, it| {
                    if prog.cancelled() {
                        return Err(CANCELLED.to_string());
                    }
                    let t0 = prog.tele_start();
                    let mut b = ZipFileBuilder::new(it.name.as_str(), zip_options(it, opts)).map_err(|e| e.to_string())?;
                    let mut f = File::open(&it.abs).map_err(|e| format!("{}: {e}", it.abs.display()))?;
                    loop {
                        let n = f.read(buf).map_err(|e| e.to_string())?;
                        if n == 0 {
                            break;
                        }
                        b.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                        prog.add(n as u64);
                    }
                    prog.file_done();
                    prog.tele_file("create", t0, &it.name, it.size, 0);
                    b.finish().map_err(|e| e.to_string())
                },
            );
        for p in prepared {
            w.add_prepared_file(p?).map_err(|e| e.to_string())?;
        }
        start = end;
    }
    Ok(())
}

/// Big files, all cores at once: each is compressed on its own thread into a
/// temporary one-file zip, copied into the archive as soon as it's done (raw,
/// no second compression) and deleted. Memory stays flat and the temporary
/// space is only what's in flight. Before, these went one at a time.
fn add_big_files<W: Write + io::Seek + Send>(
    w: &mut ZipWriter<W>,
    big: &[&Item],
    opts: &CreateOpts,
    prog: &Progress,
) -> Result<(), String> {
    static SPILL: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir()
        .join("VaultZip")
        .join(format!("spill-{}-{}", std::process::id(), SPILL.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir_all(&dir).map_err(|e| format!("Can't make a temporary folder: {e}"))?;
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());

    let mut order: Vec<&Item> = big.to_vec();
    order.sort_by_key(|i| std::cmp::Reverse(i.size));
    let writer = std::sync::Mutex::new(w);
    let failed: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let next_name = AtomicUsize::new(0);
    par_lpt(
        &order,
        || vec![0u8; BUF],
        |buf, it| {
            if prog.cancelled() || failed.lock().unwrap().is_some() {
                return;
            }
            let spill = dir.join(format!("{}.zip", next_name.fetch_add(1, Ordering::Relaxed)));
            let r = (|| -> Result<(), String> {
                let f = File::create(&spill).map_err(|e| format!("Can't write a temporary file: {e}"))?;
                let mut zw = ZipWriter::new(BufWriter::with_capacity(1 << 20, f));
                stream_file(&mut zw, it, zip_options(it, opts), buf, prog)?;
                zw.finish().map_err(|e| e.to_string())?.flush().map_err(|e| e.to_string())?;
                let f = File::open(&spill).map_err(|e| e.to_string())?;
                let mut ar = zip::ZipArchive::new(io::BufReader::with_capacity(1 << 20, f)).map_err(|e| e.to_string())?;
                let entry = ar.by_index_raw(0).map_err(|e| e.to_string())?;
                writer.lock().unwrap().raw_copy_file(entry).map_err(|e| e.to_string())
            })();
            let _ = fs::remove_file(&spill);
            if let Err(e) = r {
                failed.lock().unwrap().get_or_insert(e);
            }
        },
    );
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    if prog.cancelled() {
        return Err(CANCELLED.into());
    }
    Ok(())
}

/// Streams one file straight into the archive (no copy held in memory).
fn stream_file<W: Write + io::Seek>(
    w: &mut ZipWriter<W>,
    it: &Item,
    o: zip::write::FileOptions<'_, '_, ()>,
    buf: &mut [u8],
    prog: &Progress,
) -> Result<(), String> {
    if prog.cancelled() {
        return Err(CANCELLED.into());
    }
    let t0 = prog.tele_start();
    w.start_file(it.name.as_str(), o).map_err(|e| e.to_string())?;
    let mut f = File::open(&it.abs).map_err(|e| format!("{}: {e}", it.abs.display()))?;
    loop {
        if prog.cancelled() {
            return Err(CANCELLED.into());
        }
        let n = f.read(buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        prog.add(n as u64);
    }
    prog.file_done();
    prog.tele_file("create", t0, &it.name, it.size, 0);
    Ok(())
}

fn create_7z(out: &Path, items: &[Item], opts: &CreateOpts, prog: &Progress) -> Result<(), String> {
    use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, Password};
    let file = File::create(out).map_err(|e| format!("Can't create the archive: {e}"))?;
    let mut w = ArchiveWriter::new(file).map_err(|e| e.to_string())?;
    let cores = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(4);
    let level = match opts.level {
        Level::Fast => 1,
        Level::Normal => 5,
        Level::Max => 9,
    };
    let lzma = Lzma2Options::from_level_mt(level, cores, 16 << 20);
    let mut methods = Vec::new();
    if let Some(pw) = opts.password.as_deref().filter(|p| !p.is_empty()) {
        methods.push(AesEncoderOptions::new(Password::from(pw)).into());
    }
    methods.push(lzma.into());
    w.set_content_methods(methods);
    for it in items {
        if prog.cancelled() {
            return Err(CANCELLED.into());
        }
        let t0 = prog.tele_start();
        let entry = ArchiveEntry::from_path(&it.abs, it.name.clone());
        if it.is_dir {
            w.push_archive_entry::<File>(entry, None).map_err(|e| e.to_string())?;
        } else {
            let f = File::open(&it.abs).map_err(|e| format!("{}: {e}", it.abs.display()))?;
            w.push_archive_entry(entry, Some(Counting { inner: f, prog })).map_err(|e| e.to_string())?;
            prog.file_done();
            prog.tele_file("create", t0, &it.name, it.size, 0);
        }
    }
    w.finish().map_err(|e| if prog.cancelled() { CANCELLED.to_string() } else { e.to_string() })?;
    Ok(())
}

/// Hands out exactly `left` bytes and fails if the file is shorter, so a
/// file that changes while it is packed can't break the tar layout.
struct Exact<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let want = buf.len().min(self.left.min(usize::MAX as u64) as usize);
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::other("the file got smaller while it was being packed"));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

enum Compressor {
    Zst(zstd::stream::write::Encoder<'static, File>),
    Gz(flate2::write::GzEncoder<File>),
}

impl Write for Compressor {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Compressor::Zst(e) => e.write(buf),
            Compressor::Gz(e) => e.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Compressor::Zst(e) => e.flush(),
            Compressor::Gz(e) => e.flush(),
        }
    }
}

impl Compressor {
    /// Writes the end of the stream; errors here (disk full) must not be lost.
    fn finish(self) -> io::Result<File> {
        match self {
            Compressor::Zst(e) => e.finish(),
            Compressor::Gz(e) => e.finish(),
        }
    }
}

fn create_tar(out: &Path, items: &[Item], opts: &CreateOpts, prog: &Progress) -> Result<(), String> {
    let file = File::create(out).map_err(|e| format!("Can't create the archive: {e}"))?;
    let sink = if opts.format == "tar.zst" {
        let level = match opts.level {
            Level::Fast => 1,
            Level::Normal => 6,
            Level::Max => 19,
        };
        Compressor::Zst(zstd::stream::write::Encoder::new(file, level).map_err(|e| e.to_string())?)
    } else {
        let level = match opts.level {
            Level::Fast => 1,
            Level::Normal => 6,
            Level::Max => 9,
        };
        Compressor::Gz(flate2::write::GzEncoder::new(file, flate2::Compression::new(level)))
    };
    let mut b = tar::Builder::new(BufWriter::with_capacity(1 << 20, sink));
    for it in items {
        if prog.cancelled() {
            return Err(CANCELLED.into());
        }
        if it.is_dir {
            b.append_dir(&it.name, &it.abs).map_err(|e| e.to_string())?;
        } else {
            let t0 = prog.tele_start();
            let f = File::open(&it.abs).map_err(|e| format!("{}: {e}", it.abs.display()))?;
            let mut h = tar::Header::new_gnu();
            h.set_metadata(&f.metadata().map_err(|e| e.to_string())?);
            h.set_size(it.size);
            let data = Exact { inner: Counting { inner: f, prog }, left: it.size };
            b.append_data(&mut h, &it.name, data).map_err(|e| format!("{}: {e}", it.abs.display()))?;
            prog.file_done();
            prog.tele_file("create", t0, &it.name, it.size, 0);
        }
    }
    let inner = b.into_inner().map_err(|e| e.to_string())?;
    let sink = inner.into_inner().map_err(|e| e.to_string())?;
    let file = sink.finish().map_err(|e| format!("Can't finish the archive: {e}"))?;
    file.sync_all().map_err(|e| e.to_string())
}
