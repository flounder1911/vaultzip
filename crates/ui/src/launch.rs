//! Command line, right-click verbs and multi-select batching.
//!
//! Explorer's classic menu starts one process per selected item. The first process for a verb
//! becomes the collector: it owns the named pipe `\\.\pipe\VaultZip-<verb>-<session>` and gathers
//! the paths that later processes send, until no new path has arrived for 150 ms (at most 1.5 s).
//! Later processes send their paths and exit, so one selection is one window and one job.
//! After the window is up, the collector keeps listening and forwards late arrivals as `launch`
//! events.

use serde::Serialize;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Launch {
    pub mode: String,
    pub paths: Vec<String>,
}

/// Modes that run in the small borderless window.
pub const COMPACT_MODES: &[&str] = &["extract-to-folder", "extract-here", "test", "compress-vzip", "uninstall"];

const VERBS: &[&str] = &[
    "extract-here",
    "extract-to-folder",
    "extract-dialog",
    "compress-vzip",
    "compress-dialog",
    "inspect",
    "test",
    "open",
];

/// The launch this process will show (after batching). Read by the `launch_args` command.
pub static CURRENT: Mutex<Option<Launch>> = Mutex::new(None);
/// Paths that arrived over the pipe after batching ended but before the page asked for its launch.
static LATE: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Set once the window exists: sends a `launch` event to the page.
pub static FORWARD: OnceLock<Box<dyn Fn(Launch) + Send + Sync>> = OnceLock::new();
/// The page has read its launch (`launch_args`), so late arrivals go out as events from now on.
static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called by `launch_args`: fold in late arrivals, then switch to events.
pub fn ready() -> Launch {
    let mut late = LATE.lock().unwrap();
    let mut cur = CURRENT.lock().unwrap();
    let l = cur.get_or_insert_with(Launch::default);
    if l.mode.is_empty() {
        l.mode = "none".into();
    }
    for p in late.drain(..) {
        if !l.paths.iter().any(|q| q.eq_ignore_ascii_case(&p)) {
            l.paths.push(p);
        }
    }
    READY.store(true, std::sync::atomic::Ordering::SeqCst);
    l.clone()
}

/// Parse everything after the exe name.
pub fn parse(args: &[String]) -> Launch {
    let mut mode = String::from("none");
    let mut paths = Vec::new();
    let mut it = args.iter().peekable();
    if it.peek().map(|a| a.as_str()) == Some("context") {
        it.next();
        if let Some(v) = it.next() {
            let v = canonical_verb(v);
            if VERBS.contains(&v.as_str()) {
                mode = v;
            }
        }
    }
    while let Some(a) = it.next() {
        match a.as_str() {
            "--list" => {
                if let Some(f) = it.next() {
                    paths.extend(read_list_file(Path::new(f)));
                }
            }
            "--extract" => mode = "extract-to-folder".into(),
            "--extract-here" => mode = "extract-here".into(),
            "--test" => mode = "test".into(),
            "--add" => mode = "compress-dialog".into(),
            "--uninstall" => mode = "uninstall".into(),
            _ if a.starts_with("--") => {}
            _ => paths.push(a.clone()),
        }
    }
    if mode == "none" && !paths.is_empty() {
        mode = "open".into();
    }
    Launch { mode, paths }
}

fn canonical_verb(v: &str) -> String {
    match v {
        "extract" => "extract-to-folder".into(),
        "add" => "compress-dialog".into(),
        other => other.to_ascii_lowercase(),
    }
}

/// Read a `--list` file (UTF-8, one path per line). Files we wrote under %TEMP%\VaultZip are deleted.
fn read_list_file(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let ours = std::env::temp_dir().join("VaultZip");
    if path.starts_with(&ours) {
        let _ = std::fs::remove_file(path);
    }
    text.lines().map(|l| l.trim().trim_matches('"').to_string()).filter(|l| !l.is_empty()).collect()
}

/// Keep only absolute paths that exist (pipe input is not trusted).
fn clean(paths: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|p| {
            let pb = Path::new(p);
            pb.is_absolute() && !p.contains('"') && pb.exists() && seen.insert(p.to_lowercase())
        })
        .collect()
}

pub enum Batch {
    /// Another process collects this selection; exit quietly.
    Forwarded,
    /// We collect: here is the whole selection.
    Collected(Vec<String>),
}

fn deliver_late(paths: Vec<String>) {
    let paths = clean(paths);
    if paths.is_empty() {
        return;
    }
    let mut late = LATE.lock().unwrap();
    match FORWARD.get() {
        Some(fwd) if READY.load(std::sync::atomic::Ordering::SeqCst) => {
            drop(late);
            let mode = CURRENT.lock().unwrap().as_ref().map(|l| l.mode.clone()).unwrap_or_default();
            fwd(Launch { mode, paths });
        }
        _ => late.extend(paths),
    }
}

/// Files the system asks us to open after start (macOS sends these as events, not arguments).
#[allow(dead_code)]
pub fn open_later(paths: Vec<String>) {
    {
        let mut cur = CURRENT.lock().unwrap();
        let l = cur.get_or_insert_with(Launch::default);
        if l.mode.is_empty() || l.mode == "none" {
            l.mode = "open".into();
        }
    }
    deliver_late(paths);
}

#[cfg(windows)]
pub use pipes::{batch, cli_out};
#[cfg(not(windows))]
pub use plain::{batch, cli_out};

/// Outside Windows file managers hand the whole selection to one process, and a console app
/// just writes to stdout.
#[cfg(not(windows))]
mod plain {
    use super::*;

    pub fn batch(_verb: &str, mine: Vec<String>) -> Batch {
        Batch::Collected(clean(mine))
    }

    pub fn cli_out() -> Box<dyn std::io::Write> {
        Box::new(std::io::stdout())
    }
}

/// Windows: named-pipe batching and console attachment.
#[cfg(windows)]
mod pipes {
use super::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

/// Batch a right-click selection across processes. Only for `context` verbs.
pub fn batch(verb: &str, mine: Vec<String>) -> Batch {
    let name = pipe_name(verb);
    for _ in 0..20 {
        match Server::create_first(&name) {
            Some(server) => return Batch::Collected(collect(server, &name, verb, mine)),
            None => {
                if send(&name, &mine) {
                    return Batch::Forwarded;
                }
                // The collector just closed; try to become the collector ourselves.
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    }
    Batch::Collected(clean(mine))
}

fn collect(first: Server, name: &str, verb: &str, mine: Vec<String>) -> Vec<String> {
    let (tx, rx) = mpsc::channel::<Vec<String>>();
    let name = name.to_string();
    let verb = verb.to_string();
    std::thread::spawn(move || listen(first, &name, &verb, tx));

    let mut all = mine;
    let start = Instant::now();
    let mut last = Instant::now();
    loop {
        let quiet = Duration::from_millis(150).saturating_sub(last.elapsed());
        let cap = Duration::from_millis(1500).saturating_sub(start.elapsed());
        let wait = quiet.min(cap);
        if wait.is_zero() {
            break;
        }
        match rx.recv_timeout(wait) {
            Ok(more) => {
                all.extend(more);
                last = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    // Later arrivals go through FORWARD (or LATE until the window exists).
    std::thread::spawn(move || {
        for more in rx {
            deliver_late(more);
        }
    });
    clean(all)
}

fn listen(mut server: Server, name: &str, _verb: &str, tx: mpsc::Sender<Vec<String>>) {
    loop {
        if !server.connect() {
            return;
        }
        // Open the next instance before reading, so a client never finds no pipe.
        let next = Server::create_next(name);
        let paths = server.read_all();
        drop(server);
        if !paths.is_empty() && tx.send(paths).is_err() {
            return;
        }
        match next {
            Some(n) => server = n,
            None => return,
        }
    }
}

// ---------------------------------------------------------------- Win32 named pipes

type Handle = isize;
const INVALID: Handle = -1;
const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008; // byte type, byte read mode, blocking
const PIPE_UNLIMITED_INSTANCES: u32 = 255;
const GENERIC_WRITE: u32 = 0x4000_0000;
const OPEN_EXISTING: u32 = 3;
const ERROR_PIPE_CONNECTED: u32 = 535;
const ERROR_PIPE_BUSY: u32 = 231;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, max: u32, out: u32, inb: u32, timeout: u32, sa: *const core::ffi::c_void) -> Handle;
    fn ConnectNamedPipe(pipe: Handle, ov: *mut core::ffi::c_void) -> i32;
    fn DisconnectNamedPipe(pipe: Handle) -> i32;
    fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
    fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *const core::ffi::c_void, disp: u32, flags: u32, tmpl: Handle) -> Handle;
    fn ReadFile(h: Handle, buf: *mut u8, len: u32, read: *mut u32, ov: *mut core::ffi::c_void) -> i32;
    fn WriteFile(h: Handle, buf: *const u8, len: u32, written: *mut u32, ov: *mut core::ffi::c_void) -> i32;
    fn FlushFileBuffers(h: Handle) -> i32;
    fn CloseHandle(h: Handle) -> i32;
    fn GetLastError() -> u32;
    fn GetCurrentProcessId() -> u32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn pipe_name(verb: &str) -> String {
    let mut session = 0u32;
    // SAFETY: plain out-pointer to a local.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) };
    format!(r"\\.\pipe\VaultZip-{verb}-{session}")
}

struct Server(Handle);

impl Server {
    fn open(name: &str, first: bool) -> Option<Server> {
        let w = wide(name);
        let flags = PIPE_ACCESS_INBOUND | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        // SAFETY: NUL-terminated name; null security attributes = default DACL (owner can write).
        let h = unsafe { CreateNamedPipeW(w.as_ptr(), flags, PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 0, 64 * 1024, 0, std::ptr::null()) };
        (h != INVALID).then_some(Server(h))
    }
    /// Fails (None) when another process already owns the name.
    fn create_first(name: &str) -> Option<Server> {
        Self::open(name, true)
    }
    fn create_next(name: &str) -> Option<Server> {
        Self::open(name, false)
    }
    fn connect(&mut self) -> bool {
        // SAFETY: valid pipe handle, synchronous call.
        let ok = unsafe { ConnectNamedPipe(self.0, std::ptr::null_mut()) } != 0;
        // SAFETY: reads the calling thread's last-error value.
        ok || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED
    }
    fn read_all(&mut self) -> Vec<String> {
        let mut data = Vec::new();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let mut n = 0u32;
            // SAFETY: buf is valid for buf.len() bytes; n is a local out-pointer.
            let ok = unsafe { ReadFile(self.0, buf.as_mut_ptr(), buf.len() as u32, &mut n, std::ptr::null_mut()) } != 0;
            if n > 0 {
                data.extend_from_slice(&buf[..n as usize]);
            }
            if !ok || n == 0 || data.len() > 8 * 1024 * 1024 {
                break;
            }
        }
        String::from_utf8_lossy(&data).lines().map(str::to_string).filter(|l| !l.is_empty()).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // SAFETY: handle owned by this value, closed once.
        unsafe {
            DisconnectNamedPipe(self.0);
            CloseHandle(self.0);
        }
    }
}

/// Send our paths to the collector. False when there is no collector to talk to.
fn send(name: &str, paths: &[String]) -> bool {
    let w = wide(name);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        // SAFETY: NUL-terminated name, no security attributes, no template.
        let h = unsafe { CreateFileW(w.as_ptr(), GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, 0, 0) };
        if h != INVALID {
            let body = paths.join("\n") + "\n";
            let mut written = 0u32;
            // SAFETY: body outlives the call; written is a local out-pointer.
            let ok = unsafe { WriteFile(h, body.as_ptr(), body.len() as u32, &mut written, std::ptr::null_mut()) } != 0;
            // SAFETY: handle from CreateFileW above, closed once.
            unsafe {
                FlushFileBuffers(h);
                CloseHandle(h);
            }
            return ok && written as usize == body.len();
        }
        // SAFETY: reads the calling thread's last-error value.
        let err = unsafe { GetLastError() };
        if err != ERROR_PIPE_BUSY || Instant::now() > deadline {
            return false;
        }
        // SAFETY: NUL-terminated name.
        unsafe { WaitNamedPipeW(w.as_ptr(), 200) };
    }
}

// ---------------------------------------------------------------- console output for `inspect --json`

const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const FILE_TYPE_UNKNOWN: u32 = 0;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AttachConsole(pid: u32) -> i32;
    fn GetStdHandle(which: u32) -> Handle;
    fn GetFileType(h: Handle) -> u32;
}

/// Where CLI output goes. A GUI-subsystem exe has no console: when stdout is redirected (a file or
/// a pipe) it is used as is; otherwise borrow the parent's console and write to it directly.
pub fn cli_out() -> Box<dyn std::io::Write> {
    // SAFETY: plain handle queries, no pointers.
    let usable = unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        h != 0 && h != INVALID && GetFileType(h) != FILE_TYPE_UNKNOWN
    };
    if usable {
        return Box::new(std::io::stdout());
    }
    // SAFETY: no pointers; failure just means there is no parent console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    match std::fs::OpenOptions::new().write(true).open("CONOUT$") {
        Ok(f) => Box::new(f),
        Err(_) => Box::new(std::io::sink()),
    }
}
} // mod pipes


#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_context_verbs_and_legacy_flags() {
        assert_eq!(parse(&s(&["context", "extract-here", "C:\\a.zip"])).mode, "extract-here");
        assert_eq!(parse(&s(&["context", "extract", "C:\\a.zip"])).mode, "extract-to-folder");
        assert_eq!(parse(&s(&["context", "add", "C:\\a"])).mode, "compress-dialog");
        assert_eq!(parse(&s(&["--extract", "C:\\a.zip"])).mode, "extract-to-folder");
        assert_eq!(parse(&s(&["--add", "C:\\a"])).mode, "compress-dialog");
        assert_eq!(parse(&s(&["C:\\a.zip"])).mode, "open");
        assert_eq!(parse(&s(&[])).mode, "none");
        assert_eq!(parse(&s(&["context", "bogus", "C:\\a.zip"])).mode, "open");
        assert_eq!(parse(&s(&["context", "inspect", "C:\\a.vzip"])).paths, s(&["C:\\a.vzip"]));
    }

    #[test]
    fn list_file_is_read_and_ours_deleted() {
        let dir = std::env::temp_dir().join("VaultZip");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("sel-test-list.txt");
        std::fs::write(&f, "C:\\one.zip\r\n\"C:\\two words.zip\"\n\n").unwrap();
        let l = parse(&s(&["context", "test", "--list", f.to_str().unwrap()]));
        assert_eq!(l.paths, s(&["C:\\one.zip", "C:\\two words.zip"]));
        assert!(!f.exists());
    }

    #[cfg(windows)]
    #[test]
    fn batching_collects_paths_from_other_processes() {
        let tmp = std::env::temp_dir().join(format!("vz-batch-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let files: Vec<String> = (0..4)
            .map(|i| {
                let p = tmp.join(format!("f{i}.zip"));
                std::fs::write(&p, b"x").unwrap();
                p.display().to_string()
            })
            .collect();
        let verb = format!("unit-test-{}", std::process::id());
        let others: Vec<_> = files[1..]
            .iter()
            .cloned()
            .map(|f| {
                let verb = verb.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    matches!(batch(&verb, vec![f]), Batch::Forwarded)
                })
            })
            .collect();
        let got = match batch(&verb, vec![files[0].clone()]) {
            Batch::Collected(p) => p,
            Batch::Forwarded => panic!("first caller must collect"),
        };
        for o in others {
            assert!(o.join().unwrap(), "later callers forward");
        }
        let mut got = got;
        got.sort();
        let mut want = files.clone();
        want.sort();
        assert_eq!(got, want);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
