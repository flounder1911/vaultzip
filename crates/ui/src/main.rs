#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use vaultzip_engine as engine;
use vaultzip_io_pipeline::{Telemetry, now_ms};
use vaultzip_os_integration as os;

mod launch;

use engine::create::{CreateOpts, Level};
use engine::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

// ---------------------------------------------------------------- telemetry relay

/// Last 2000 JSONL lines, for `telemetry_recent`.
static TELE_RING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
/// Lines not yet sent to the page as a `telemetry` event.
static TELE_PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());
const RING_MAX: usize = 2000;
const PENDING_MAX: usize = 20_000;
const BATCH_MAX: usize = 500;

fn tele_push(t: Telemetry) {
    let line = t.to_jsonl();
    if line.is_empty() {
        return;
    }
    {
        let mut ring = TELE_RING.lock().unwrap();
        if ring.len() >= RING_MAX {
            ring.pop_front();
        }
        ring.push_back(line.clone());
    }
    let mut pending = TELE_PENDING.lock().unwrap();
    if pending.len() >= PENDING_MAX {
        // The page fell far behind: keep the newest half.
        pending.drain(..PENDING_MAX / 2);
    }
    pending.push(line);
}

fn tele_sink() -> engine::TeleSink {
    Arc::new(tele_push)
}

/// Every 90 ms, send up to 500 pending lines to the page.
fn start_tele_relay(app: AppHandle) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(90));
            let batch: Vec<String> = {
                let mut p = TELE_PENDING.lock().unwrap();
                let n = p.len().min(BATCH_MAX);
                p.drain(..n).collect()
            };
            if !batch.is_empty() {
                let _ = app.emit("telemetry", batch);
            }
        }
    });
}

#[tauri::command]
fn telemetry_recent() -> Vec<String> {
    TELE_RING.lock().unwrap().iter().cloned().collect()
}

// ---------------------------------------------------------------- jobs

static JOB: Mutex<Option<Arc<Progress>>> = Mutex::new(None);

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ProgressMsg {
    done: u64,
    total: u64,
    files_done: u64,
    files_total: u64,
    elapsed_ms: u64,
    running: bool,
}

/// A running job. `own_tele`: this layer reports job start/end and throughput itself
/// (legacy formats); .vzip jobs report their own through the pipeline.
struct Job {
    prog: Arc<Progress>,
    name: &'static str,
    own_tele: bool,
    start: Instant,
}

fn start_job(app: &AppHandle, name: &'static str, own_tele: bool, detail: String) -> Job {
    let p = Arc::new(Progress::default());
    p.set_telemetry(tele_sink());
    *JOB.lock().unwrap() = Some(p.clone());
    if own_tele {
        tele_push(Telemetry::JobStart {
            job: name.into(),
            ts_ms: now_ms(),
            threads: rayon::current_num_threads(),
            chunk_size: 0,
            detail,
        });
    }
    let app = app.clone();
    let watch = p.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        let (mut last_bytes, mut last_t, mut tick) = (0u64, Instant::now(), 0u32);
        loop {
            std::thread::sleep(Duration::from_millis(90));
            let running = JOB.lock().unwrap().as_ref().is_some_and(|j| Arc::ptr_eq(j, &watch));
            let done = watch.done.load(Relaxed);
            let _ = app.emit(
                "job-progress",
                ProgressMsg {
                    done,
                    total: watch.total.load(Relaxed),
                    files_done: watch.files_done.load(Relaxed),
                    files_total: watch.files_total.load(Relaxed),
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    running,
                },
            );
            tick += 1;
            if own_tele && (tick % 3 == 0 || !running) {
                let secs = last_t.elapsed().as_secs_f64().max(0.001);
                tele_push(Telemetry::Throughput {
                    job: name.into(),
                    ts_ms: now_ms(),
                    bytes: done,
                    mb_per_s: (done.saturating_sub(last_bytes)) as f64 / secs / 1_048_576.0,
                    busy_threads: if running { rayon::current_num_threads() } else { 0 },
                    queue: 0,
                });
                last_bytes = done;
                last_t = Instant::now();
            }
            if !running {
                break;
            }
        }
    });
    Job { prog: p, name, own_tele, start: Instant::now() }
}

fn end_job<T>(job: &Job, result: &Result<T, String>, bytes_in: u64, bytes_out: u64) {
    {
        let mut j = JOB.lock().unwrap();
        if j.as_ref().is_some_and(|x| Arc::ptr_eq(x, &job.prog)) {
            *j = None;
        }
    }
    if job.own_tele {
        if let Err(e) = result {
            tele_push(Telemetry::Note { job: job.name.into(), ts_ms: now_ms(), level: "error".into(), msg: e.clone() });
        }
        tele_push(Telemetry::JobEnd {
            job: job.name.into(),
            ts_ms: now_ms(),
            bytes_in,
            bytes_out,
            millis: job.start.elapsed().as_millis() as u64,
            ok: result.is_ok(),
        });
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_job() {
    if let Some(p) = JOB.lock().unwrap().as_ref() {
        p.cancel.store(true, Relaxed);
    }
}

fn is_vzip_path(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(vaultzip_format::EXTENSION))
        || (p.is_file() && vaultzip_format::is_vzip(p))
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

// ---------------------------------------------------------------- open

#[tauri::command]
async fn open_archive(path: String, password: Option<String>) -> Result<ArchiveInfo, String> {
    blocking(move || engine::list_any(Path::new(&path), password.as_deref().filter(|s| !s.is_empty()))).await
}

#[tauri::command]
async fn inspect_archive(path: String, password: Option<String>) -> Result<vaultzip_format::InspectReport, String> {
    blocking(move || engine::inspect_archive(Path::new(&path), password.as_deref().filter(|s| !s.is_empty()))).await
}

// ---------------------------------------------------------------- extract / test

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtractReq {
    path: String,
    dest: Option<String>,
    #[serde(default)]
    here: bool,
    selection: Option<Vec<String>>,
    #[serde(default)]
    base: String,
    password: Option<String>,
    #[serde(default = "yes")]
    overwrite: bool,
    #[serde(default)]
    open_after: bool,
}

fn yes() -> bool {
    true
}

fn run_extract(req: ExtractReq, prog: &Progress) -> Result<JobReport, String> {
    let p = PathBuf::from(&req.path);
    let pw = req.password.clone().filter(|s| !s.is_empty());
    let dest = match &req.dest {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => {
            let info = engine::list_any(&p, pw.as_deref())?;
            smart_dest(&p, &info.entries, req.here)
        }
    };
    let dest = long_path(&dest).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dest).map_err(|e| format!("Can't create {}: {e}", display_path(&dest)))?;
    let opts = ExtractOpts {
        dest: dest.clone(),
        selection: req.selection.map(|v| v.into_iter().collect::<HashSet<_>>()),
        base: req.base,
        password: pw,
        overwrite: req.overwrite,
    };
    if let Some(zone) = read_zone(&p) {
        let _ = prog.zone.set(zone);
    }
    let start = Instant::now();
    let mut report = engine::extract_any(&p, &opts, prog)?;
    report.ms = start.elapsed().as_millis() as u64;
    report.output = display_path(&dest);
    if prog.cancelled() {
        return Err(CANCELLED.into());
    }
    if req.open_after {
        shell_open(&report.output);
    }
    Ok(report)
}

#[tauri::command]
async fn extract(app: AppHandle, req: ExtractReq) -> Result<JobReport, String> {
    let p = PathBuf::from(&req.path);
    let job = start_job(&app, "extract", !is_vzip_path(&p), file_name(&p));
    let p2 = job.prog.clone();
    let r = blocking(move || run_extract(req, &p2)).await;
    let (bi, bo) = r.as_ref().map(|x| (x.bytes, x.bytes_out)).unwrap_or_default();
    end_job(&job, &r, bi, bo);
    r
}

#[tauri::command]
async fn test_archive(app: AppHandle, path: String, password: Option<String>) -> Result<JobReport, String> {
    let p = PathBuf::from(&path);
    let job = start_job(&app, "test", !is_vzip_path(&p), file_name(&p));
    let p2 = job.prog.clone();
    let r = blocking(move || {
        let pw = password.as_deref().filter(|s| !s.is_empty());
        let start = Instant::now();
        let mut rep = engine::test_any(&p, pw, &p2)?;
        rep.ms = start.elapsed().as_millis() as u64;
        if p2.cancelled() {
            return Err(CANCELLED.to_string());
        }
        Ok(rep)
    })
    .await;
    let (bi, bo) = r.as_ref().map(|x| (x.bytes, x.bytes_out)).unwrap_or_default();
    end_job(&job, &r, bi, bo);
    r
}

/// Extract one entry to a temp folder and open it with its default app.
#[tauri::command]
async fn open_entry(app: AppHandle, path: String, entry: String, password: Option<String>) -> Result<String, String> {
    let job = start_job(&app, "open-entry", !is_vzip_path(Path::new(&path)), entry.clone());
    let p2 = job.prog.clone();
    let r = blocking(move || {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut h);
        let dest = std::env::temp_dir().join("VaultZip").join(format!("{:016x}", h.finish()));
        let base = entry.rsplit_once('/').map(|(b, _)| b.to_string()).unwrap_or_default();
        let name = entry.rsplit('/').next().unwrap_or(&entry).to_string();
        let req = ExtractReq {
            path,
            dest: Some(dest.display().to_string()),
            here: false,
            selection: Some(vec![entry]),
            base,
            password,
            overwrite: true,
            open_after: false,
        };
        let rep = run_extract(req, &p2)?;
        if let Some(e) = rep.errors.first() {
            return Err(e.error.clone());
        }
        let file = dest.join(engine::safe_rel(&name).unwrap_or_default());
        if !file.is_file() {
            return Err("VaultZip couldn't unpack this file to open it.".into());
        }
        if !shell_open(&file.display().to_string()) {
            return Err("Windows has no app set up to open this kind of file.".into());
        }
        Ok(file.display().to_string())
    })
    .await;
    end_job(&job, &r, 0, 0);
    r
}

/// Open a file or folder with its default app (ShellExecute, no command line
/// parsing, so names with commas or spaces are safe).
#[cfg(windows)]
fn shell_open(path: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
    let wide = |s: &str| -> Vec<u16> { std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect() };
    let (op, file) = (wide("open"), wide(path));
    // SAFETY: NUL-terminated UTF-16 strings that outlive the call.
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
    r > 32
}

/// Open a file or folder with its default app (`open` on macOS, `xdg-open` elsewhere).
#[cfg(not(windows))]
fn shell_open(path: &str) -> bool {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    std::process::Command::new(opener).arg(path).spawn().is_ok()
}

/// Remove files VaultZip unpacked to open, once they're a day old.
fn clean_temp() {
    let root = std::env::temp_dir().join("VaultZip");
    let Ok(rd) = std::fs::read_dir(&root) else { return };
    let day = Duration::from_secs(24 * 3600);
    for ent in rd.flatten() {
        let old = ent
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > day);
        if old {
            let path = ent.path();
            let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        }
    }
}

// ---------------------------------------------------------------- create / modify

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateReq {
    sources: Vec<String>,
    output: String,
    format: String,
    level: String,
    password: Option<String>,
    #[serde(default = "yes")]
    smart_store: bool,
    codec: Option<String>,
    aead: Option<String>,
    kdf: Option<String>,
    #[serde(default = "yes")]
    encrypt_names: bool,
}

#[tauri::command]
async fn create_archive(app: AppHandle, req: CreateReq) -> Result<JobReport, String> {
    let job = start_job(&app, "create", req.format != "vzip", file_name(Path::new(&req.output)));
    let p2 = job.prog.clone();
    let r = blocking(move || {
        let start = Instant::now();
        let sources: Vec<PathBuf> = req.sources.iter().map(PathBuf::from).collect();
        let opts = CreateOpts {
            output: PathBuf::from(&req.output),
            format: req.format,
            level: Level::parse(&req.level),
            password: req.password.filter(|s| !s.is_empty()),
            smart_store: req.smart_store,
            codec: req.codec,
            aead: req.aead,
            kdf: req.kdf,
            encrypt_names: req.encrypt_names,
        };
        let mut rep = engine::create::create(&sources, &opts, &p2)?;
        rep.ms = start.elapsed().as_millis() as u64;
        Ok(rep)
    })
    .await;
    let (bi, bo) = r.as_ref().map(|x| (x.bytes, x.bytes_out)).unwrap_or_default();
    end_job(&job, &r, bi, bo);
    r
}

#[tauri::command]
async fn zip_delete(app: AppHandle, path: String, paths: Vec<String>) -> Result<JobReport, String> {
    let job = start_job(&app, "zip-delete", true, file_name(Path::new(&path)));
    let r = blocking(move || {
        let start = Instant::now();
        let mut rep = zipf::delete(&PathBuf::from(&path), &paths.into_iter().collect())?;
        rep.ms = start.elapsed().as_millis() as u64;
        Ok(rep)
    })
    .await;
    end_job(&job, &r, 0, 0);
    r
}

#[tauri::command]
async fn zip_add(
    app: AppHandle,
    path: String,
    sources: Vec<String>,
    folder: String,
    level: String,
    password: Option<String>,
) -> Result<JobReport, String> {
    let job = start_job(&app, "zip-add", true, file_name(Path::new(&path)));
    let p2 = job.prog.clone();
    let r = blocking(move || {
        let start = Instant::now();
        let sources: Vec<PathBuf> = sources.iter().map(PathBuf::from).collect();
        let items = engine::create::walk(&sources, &folder)?;
        let names: HashSet<String> = items.iter().map(|i| i.name.clone()).collect();
        p2.set_totals(items.iter().map(|i| i.size).sum(), items.iter().filter(|i| !i.is_dir).count() as u64);
        let opts = CreateOpts {
            output: PathBuf::from(&path),
            format: "zip".into(),
            level: Level::parse(&level),
            password: password.filter(|s| !s.is_empty()),
            smart_store: true,
            ..Default::default()
        };
        zipf::rewrite(&PathBuf::from(&path), |n| !names.contains(n), |w| {
            engine::create::add_to_zip(w, &items, &opts, &p2)
        })?;
        Ok(JobReport {
            files: items.iter().filter(|i| !i.is_dir).count() as u64,
            ms: start.elapsed().as_millis() as u64,
            ..Default::default()
        })
    })
    .await;
    end_job(&job, &r, 0, 0);
    r
}

// ---------------------------------------------------------------- analysis helpers

#[tauri::command]
async fn hash_archive(path: String) -> Result<String, String> {
    blocking(move || {
        use sha2::{Digest, Sha256};
        let f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        if f.metadata().map(|m| m.len()).unwrap_or(0) == 0 {
            return Ok(Sha256::digest([]).iter().map(|b| format!("{b:02x}")).collect());
        }
        // SAFETY: read-only map of a file we only read.
        let map = unsafe { memmap2::Mmap::map(&f) }.map_err(|e| e.to_string())?;
        let digest = Sha256::digest(&map[..]);
        Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
    })
    .await
}

#[tauri::command]
fn free_space(path: String) -> Option<u64> {
    let mut p = PathBuf::from(path);
    while !p.exists() {
        if !p.pop() {
            return None;
        }
    }
    disk_free(&p)
}

#[cfg(windows)]
fn disk_free(p: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut avail = 0u64;
    // SAFETY: valid NUL-terminated path and out pointers.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(avail)
}

#[cfg(unix)]
fn disk_free(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c` is a NUL-terminated path and `st` a properly sized out struct.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0;
    #[allow(clippy::unnecessary_cast)]
    ok.then(|| st.f_bavail as u64 * st.f_frsize as u64)
}

#[tauri::command]
fn default_dest(path: String, here: bool, entries_single_top: bool) -> String {
    let p = PathBuf::from(&path);
    let parent = p.parent().map(|x| x.to_path_buf()).unwrap_or_default();
    if here || entries_single_top {
        parent.display().to_string()
    } else {
        parent.join(archive_stem(&p)).display().to_string()
    }
}

// ---------------------------------------------------------------- dialogs & shell

#[tauri::command]
async fn pick_archive(window: WebviewWindow) -> Result<Option<String>, String> {
    blocking(move || {
        Ok(rfd::FileDialog::new()
            .set_parent(&window)
            .set_title("Open an archive")
            .add_filter(
                "Archives",
                &["vzip", "zip", "7z", "rar", "tar", "gz", "tgz", "xz", "txz", "bz2", "tbz2", "zst", "tzst", "jar", "apk"],
            )
            .add_filter("All files", &["*"])
            .pick_file()
            .map(|p| p.display().to_string()))
    })
    .await
}

#[tauri::command]
async fn pick_files(window: WebviewWindow, folders: bool) -> Result<Vec<String>, String> {
    blocking(move || {
        let d = rfd::FileDialog::new().set_parent(&window);
        let picked = if folders {
            d.set_title("Choose folders to add").pick_folders()
        } else {
            d.set_title("Choose files to add").pick_files()
        };
        Ok(picked.unwrap_or_default().into_iter().map(|p| p.display().to_string()).collect())
    })
    .await
}

#[tauri::command]
async fn pick_folder(window: WebviewWindow, start: Option<String>) -> Result<Option<String>, String> {
    blocking(move || {
        let mut d = rfd::FileDialog::new().set_parent(&window).set_title("Choose where to extract");
        if let Some(s) = start {
            d = d.set_directory(s);
        }
        Ok(d.pick_folder().map(|p| p.display().to_string()))
    })
    .await
}

#[tauri::command]
async fn pick_save(window: WebviewWindow, name: String, dir: Option<String>) -> Result<Option<String>, String> {
    blocking(move || {
        let mut d = rfd::FileDialog::new().set_parent(&window).set_title("Save archive as").set_file_name(&name);
        if let Some(s) = dir {
            d = d.set_directory(s);
        }
        Ok(d.save_file().map(|p| p.display().to_string()))
    })
    .await
}

#[tauri::command]
fn reveal(path: String) {
    let p = PathBuf::from(&path);
    if path.contains('"') || !p.is_absolute() {
        return; // not a real path
    }
    if p.is_dir() {
        shell_open(&path);
        return;
    }
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{path}\"")).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(&path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(dir) = p.parent() {
        shell_open(&dir.display().to_string());
    }
}

/// `[isDir, size]`; rejects when the path doesn't exist (the page uses that to spot moved files
/// and taken names).
#[tauri::command]
fn path_info(path: String) -> Result<(bool, u64), String> {
    let m = std::fs::metadata(&path).map_err(|_| "Not found".to_string())?;
    Ok((m.is_dir(), if m.is_dir() { 0 } else { m.len() }))
}

// ---------------------------------------------------------------- integration & default apps
// Registry, COM and package calls run on a worker thread: they can be slow (package
// registration, the UAC prompt) and must not block the window.

fn default_settings() -> os::Settings {
    os::Settings {
        exts: os::DEFAULT_EXTS.iter().map(|s| s.to_string()).collect(),
        classic_menu: true,
        win11_menu: false,
    }
}

#[tauri::command]
async fn integration_status() -> Result<os::IntegrationStatus, String> {
    blocking(|| Ok(os::status())).await
}

#[tauri::command]
async fn integration_apply(settings: os::Settings) -> Result<os::IntegrationStatus, String> {
    blocking(move || os::apply(&settings)).await
}

#[tauri::command]
async fn install_app(settings: Option<os::Settings>) -> Result<os::IntegrationStatus, String> {
    blocking(move || os::install(&settings.unwrap_or_else(default_settings))).await
}

#[tauri::command]
async fn uninstall_app() -> Result<String, String> {
    blocking(os::uninstall).await
}

#[tauri::command]
async fn trust_certificate() -> Result<(), String> {
    blocking(os::trust_certificate).await
}

#[tauri::command]
async fn open_default_apps() -> Result<(), String> {
    blocking(os::open_default_apps).await
}

// ---------------------------------------------------------------- launch

#[tauri::command]
fn launch_args() -> launch::Launch {
    launch::ready()
}

/// `vaultzip.exe inspect [--json] [--password <pw>] <archive>`: print the report and exit.
fn run_inspect_cli(args: &[String]) -> i32 {
    use std::io::Write;
    let mut out = launch::cli_out();
    let (mut json, mut password, mut path) = (false, None::<String>, None::<String>);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--password" => password = it.next().cloned(),
            _ if a.starts_with("--") => {}
            _ => path = Some(a.clone()),
        }
    }
    let Some(path) = path else {
        let _ = writeln!(out, "Usage: vaultzip.exe inspect --json [--password <password>] <archive>");
        return 2;
    };
    match engine::inspect_archive(Path::new(&path), password.as_deref().filter(|s| !s.is_empty())) {
        Ok(rep) if json => {
            let text = serde_json::to_string_pretty(&rep).unwrap_or_default();
            let _ = writeln!(out, "{text}");
            0
        }
        Ok(rep) => {
            let t = &rep.totals;
            let _ = writeln!(out, "{}  {}", rep.format, rep.path);
            let _ = writeln!(out, "  size      {} bytes", rep.file_size);
            let _ = writeln!(out, "  magic     {} ({})", rep.magic_hex, rep.magic_ascii);
            let _ = writeln!(out, "  entries   {} files, {} folders", t.files, t.dirs);
            let _ = writeln!(out, "  data      {} bytes packed from {} ({:.1}%)", t.packed, t.raw, t.ratio * 100.0);
            let _ = writeln!(out, "  chunks    {}{}", rep.chunks.len(), if rep.chunks_truncated { " (truncated)" } else { "" });
            if let Some(e) = &rep.encryption {
                let _ = writeln!(out, "  key       {} / {}", e.kdf, e.aead);
            }
            for w in &rep.warnings {
                let _ = writeln!(out, "  warning   {w}");
            }
            let _ = writeln!(out, "Add --json for the full report.");
            0
        }
        Err(e) => {
            let msg = match e.as_str() {
                "PASSWORD_NEEDED" => "This archive needs its password: add --password <password>.".to_string(),
                "WRONG_PASSWORD" => "That password doesn't open this archive.".to_string(),
                _ => e,
            };
            if json {
                let _ = writeln!(out, "{}", serde_json::json!({ "error": msg }));
            } else {
                let _ = writeln!(out, "{msg}");
            }
            1
        }
    }
}

/// `vaultzip.exe install [--win11] [--no-classic]`: install from this folder without opening the
/// window (for scripts and setup). `--win11` trusts the menu package's certificate first, which
/// shows one Windows prompt.
fn run_install_cli(args: &[String]) -> i32 {
    use std::io::Write;
    let mut out = launch::cli_out();
    let win11 = args.iter().any(|a| a == "--win11");
    let current = os::status();
    // --keep (setup's upgrade path): leave an existing install's menus and file types as they are.
    let mut settings = if args.iter().any(|a| a == "--keep") && current.installed {
        os::Settings {
            exts: current.extensions.iter().filter(|e| e.registered).map(|e| e.ext.clone()).collect(),
            classic_menu: current.classic_menu,
            win11_menu: current.win11_menu,
        }
    } else {
        os::Settings {
            exts: os::ARCHIVE_EXTS.iter().map(|s| s.to_string()).collect(),
            classic_menu: !args.iter().any(|a| a == "--no-classic"),
            win11_menu: false,
        }
    };
    if args.iter().any(|a| a == "--no-win11") {
        settings.win11_menu = false;
    }
    if win11 && !settings.win11_menu {
        if os::cert_trusted() {
            settings.win11_menu = true;
        } else {
            let _ = writeln!(out, "Windows will ask to trust VaultZip's certificate (needed once for the Windows 11 menu).");
            match os::trust_certificate() {
                Ok(()) => settings.win11_menu = true,
                Err(e) => {
                    let _ = writeln!(out, "{e}");
                }
            }
        }
    }
    match os::install(&settings) {
        Ok(st) => {
            let _ = writeln!(out, "Installed in {}", st.install_dir);
            let _ = writeln!(out, "{}", serde_json::to_string_pretty(&st).unwrap_or_default());
            0
        }
        Err(e) => {
            let _ = writeln!(out, "Install didn't finish: {e}");
            let _ = writeln!(out, "{}", serde_json::to_string_pretty(&os::status()).unwrap_or_default());
            1
        }
    }
}

/// WinRAR-style command line, for scripts and benchmarks:
///   x <archive> [-o <dir>] [-p <password>] [--skip]      extract (overwrites unless --skip)
///   t <archive> [-p <password>]                          test every file
///   a <output> <sources...> [--format vzip|zip|7z|tar.zst|tar.gz] [--level fast|normal|max] [-p <password>]
fn run_job_cli(verb: &str, args: &[String]) -> i32 {
    use std::io::Write;
    let mut out = launch::cli_out();
    let (mut dest, mut password, mut format, mut level, mut skip) = (None::<String>, None::<String>, None::<String>, "normal".to_string(), false);
    let mut pos: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--out" => dest = it.next().cloned(),
            "-p" | "--password" => password = it.next().cloned(),
            "--format" => format = it.next().cloned(),
            "--level" => level = it.next().cloned().unwrap_or(level),
            "--skip" => skip = true,
            _ => pos.push(a.clone()),
        }
    }
    let Some(first) = pos.first().cloned() else {
        let _ = writeln!(out, "Usage: vaultzip.exe x|t <archive> [-o <dir>] [-p <password>]  or  vaultzip.exe a <output> <sources...>");
        return 2;
    };
    let prog = Progress::default();
    let start = Instant::now();
    let pw = password.filter(|s| !s.is_empty());
    let res: Result<JobReport, String> = match verb {
        "x" => {
            let p = PathBuf::from(&first);
            let dest = match dest {
                Some(d) => Ok(PathBuf::from(d)),
                None => engine::list_any(&p, pw.as_deref()).map(|info| smart_dest(&p, &info.entries, false)),
            };
            dest.and_then(|dest| {
                if let Some(zone) = read_zone(&p) {
                    let _ = prog.zone.set(zone);
                }
                let opts = ExtractOpts { dest, selection: None, base: String::new(), password: pw, overwrite: !skip };
                engine::extract_any(&p, &opts, &prog)
            })
        }
        "t" => engine::test_any(Path::new(&first), pw.as_deref(), &prog),
        _ => {
            let output = PathBuf::from(&first);
            let format = format.unwrap_or_else(|| {
                let n = first.to_ascii_lowercase();
                if n.ends_with(".tar.zst") { "tar.zst".into() }
                else if n.ends_with(".tar.gz") || n.ends_with(".tgz") { "tar.gz".into() }
                else if n.ends_with(".7z") { "7z".into() }
                else if n.ends_with(".zip") { "zip".into() }
                else { "vzip".into() }
            });
            let sources: Vec<PathBuf> = pos[1..].iter().map(PathBuf::from).collect();
            let opts = CreateOpts { output, format, level: Level::parse(&level), password: pw, ..Default::default() };
            engine::create::create(&sources, &opts, &prog)
        }
    };
    let secs = start.elapsed().as_secs_f64().max(0.000_001);
    match res {
        Ok(r) => {
            let bytes = if verb == "a" { r.bytes } else { prog.done.load(Relaxed).max(r.bytes) };
            let word = match verb { "x" => "Extracted", "t" => "Tested", _ => "Packed" };
            let _ = writeln!(
                out,
                "{word} {} files, {:.1} MB in {:.3} s ({:.0} MB/s){}",
                r.files,
                bytes as f64 / 1e6,
                secs,
                bytes as f64 / 1e6 / secs,
                if r.errors.is_empty() { String::new() } else { format!(", {} errors", r.errors.len()) }
            );
            for e in r.errors.iter().take(10) {
                let _ = writeln!(out, "  {}: {}", e.path, e.error);
            }
            if r.errors.is_empty() { 0 } else { 1 }
        }
        Err(e) => {
            let _ = writeln!(out, "{e}");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("inspect") => std::process::exit(run_inspect_cli(&args[1..])),
        Some("install") => std::process::exit(run_install_cli(&args[1..])),
        Some("status") => {
            use std::io::Write;
            let _ = writeln!(launch::cli_out(), "{}", serde_json::to_string_pretty(&os::status()).unwrap_or_default());
            std::process::exit(0)
        }
        Some(v @ ("x" | "t" | "a")) => std::process::exit(run_job_cli(v, &args[1..])),
        _ => {}
    }

    let mut l = launch::parse(&args);
    if args.first().map(String::as_str) == Some("context") && l.mode != "none" {
        match launch::batch(&l.mode, std::mem::take(&mut l.paths)) {
            launch::Batch::Forwarded => return,
            launch::Batch::Collected(paths) => l.paths = paths,
        }
        if l.paths.is_empty() {
            return; // every path was gone or invalid
        }
    }
    let compact = launch::COMPACT_MODES.contains(&l.mode.as_str());
    *launch::CURRENT.lock().unwrap() = Some(l);

    std::thread::spawn(|| {
        clean_temp();
        os::cleanup_old_files();
    });

    tauri::Builder::default()
        .setup(move |app| {
            if let Some(w) = app.get_webview_window("main")
                && compact
            {
                let _ = w.set_size(tauri::LogicalSize::new(520.0, 260.0));
                let _ = w.set_min_size(Some(tauri::LogicalSize::new(520.0, 260.0)));
                let _ = w.set_resizable(false);
                let _ = w.center();
            }
            let handle = app.handle().clone();
            let _ = launch::FORWARD.set(Box::new(move |l: launch::Launch| {
                let _ = handle.emit("launch", l);
                if let Some(w) = handle.get_webview_window("main") {
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }));
            start_tele_relay(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::DragDrop(dd) = event {
                match dd {
                    tauri::DragDropEvent::Enter { .. } => {
                        let _ = window.emit("drag-enter", ());
                    }
                    tauri::DragDropEvent::Leave => {
                        let _ = window.emit("drag-leave", ());
                    }
                    tauri::DragDropEvent::Drop { paths, .. } => {
                        let list: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                        let _ = window.emit("files-dropped", list);
                    }
                    _ => {}
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            open_archive,
            inspect_archive,
            extract,
            test_archive,
            open_entry,
            create_archive,
            zip_delete,
            zip_add,
            hash_archive,
            free_space,
            default_dest,
            pick_archive,
            pick_files,
            pick_folder,
            pick_save,
            reveal,
            path_info,
            cancel_job,
            telemetry_recent,
            integration_status,
            integration_apply,
            install_app,
            uninstall_app,
            trust_certificate,
            open_default_apps,
            launch_args,
        ])
        .build(tauri::generate_context!())
        .expect("error while running VaultZip")
        .run(|_app, _event| {
            // macOS hands files to open (double-click, "Open with") as events, not arguments.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = _event {
                let paths = urls.iter().filter_map(|u| u.to_file_path().ok()).map(|p| p.display().to_string()).collect();
                launch::open_later(paths);
            }
        });
}
