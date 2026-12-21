//! VaultZip benchmark harness (Windows).
//!
//! `run`   times VaultZip, WinRAR and Windows tar on the same inputs and appends one CSV row per run.
//! `idle`  measures the memory of each program's window while it sits idle.
//! `chart` turns the CSV into the SVG charts and Markdown tables in `docs/bench`.
//!
//! See `docs/BENCHMARKS.md` for the method.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TOOLS: [&str; 3] = ["VaultZip", "WinRAR", "Windows tar"];
const HEADER: &str = "op,dataset,tool,rep,wall_s,cpu_s,peak_ws_mb,peak_private_mb,read_mb,write_mb,out_mb,exit";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]),
        Some("idle") => idle(&args[1..]),
        Some("chart") => chart(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    if let Err(e) = res {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

const USAGE: &str = "\
usage:
  vaultzip-bench run   --vaultzip <exe> --winrar <WinRAR.exe> --work <dir> --out <results.csv>
                       [--tar <tar.exe>] [--reps 5] [--ops extract,test,create] [--tools VaultZip,WinRAR]
                       --dataset <name> dir|file|tar <path> [--dataset ...]
  vaultzip-bench idle  --vaultzip <exe> --winrar <WinRAR.exe> --work <dir> --out <results.csv> [--secs 10] [--reps 3]
  vaultzip-bench chart --results <results.csv> --datasets <datasets.tsv> --outdir <dir>";

// ---------------------------------------------------------------- options

struct Opts {
    vaultzip: PathBuf,
    winrar: PathBuf,
    tar: PathBuf,
    work: PathBuf,
    out: PathBuf,
    reps: usize,
    secs: u64,
    ops: Vec<String>,
    tools: Vec<String>,
    datasets: Vec<(String, String, PathBuf)>,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        vaultzip: PathBuf::new(),
        winrar: PathBuf::new(),
        tar: PathBuf::from(r"C:\Windows\System32\tar.exe"),
        work: PathBuf::new(),
        out: PathBuf::new(),
        reps: 5,
        secs: 10,
        ops: vec!["extract".into(), "test".into(), "create".into()],
        tools: TOOLS.iter().map(|t| t.to_string()).collect(),
        datasets: Vec::new(),
    };
    let mut it = args.iter();
    let need = |v: Option<&String>, k: &str| v.cloned().ok_or(format!("{k} needs a value"));
    while let Some(a) = it.next() {
        match a.as_str() {
            "--vaultzip" => o.vaultzip = need(it.next(), a)?.into(),
            "--winrar" => o.winrar = need(it.next(), a)?.into(),
            "--tar" => o.tar = need(it.next(), a)?.into(),
            "--work" => o.work = need(it.next(), a)?.into(),
            "--out" => o.out = need(it.next(), a)?.into(),
            "--reps" => o.reps = need(it.next(), a)?.parse().map_err(|_| "--reps takes a number")?,
            "--secs" => o.secs = need(it.next(), a)?.parse().map_err(|_| "--secs takes a number")?,
            "--tools" => o.tools = need(it.next(), a)?.split(',').map(str::to_string).collect(),
            "--ops" => o.ops = need(it.next(), a)?.split(',').map(str::to_string).collect(),
            "--dataset" => {
                let name = need(it.next(), a)?;
                let kind = need(it.next(), a)?;
                let path = need(it.next(), a)?;
                if !matches!(kind.as_str(), "dir" | "file" | "tar") {
                    return Err(format!("dataset kind must be dir, file or tar, not {kind}"));
                }
                o.datasets.push((name, kind, path.into()));
            }
            _ => return Err(format!("unknown option {a}\n{USAGE}")),
        }
    }
    if o.vaultzip.as_os_str().is_empty() || o.winrar.as_os_str().is_empty() || o.work.as_os_str().is_empty() || o.out.as_os_str().is_empty() {
        return Err(USAGE.to_string());
    }
    fs::create_dir_all(&o.work).map_err(|e| format!("can't make {}: {e}", o.work.display()))?;
    Ok(o)
}

// ---------------------------------------------------------------- measuring

#[derive(Default, Clone, Copy)]
struct Usage {
    wall: f64,
    cpu: f64,
    peak_ws: u64,
    peak_private: u64,
    read: u64,
    write: u64,
    exit: i32,
}

/// Run a command with no console I/O and measure the process after it exits.
fn measure(mut cmd: Command) -> Result<Usage, String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let t0 = Instant::now();
    let mut child = cmd.spawn().map_err(|e| format!("can't start {:?}: {e}", cmd.get_program()))?;
    let status = child.wait().map_err(|e| e.to_string())?;
    let wall = t0.elapsed().as_secs_f64();
    let mut u = win::usage(&child);
    u.wall = wall;
    u.exit = status.code().unwrap_or(-1);
    Ok(u)
}

#[cfg(windows)]
mod win {
    use super::Usage;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{
        GetProcessIoCounters, GetProcessTimes, IO_COUNTERS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ, TerminateProcess,
    };

    fn secs(f: FILETIME) -> f64 {
        (((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64) as f64 * 1e-7
    }

    fn mem(h: HANDLE) -> PROCESS_MEMORY_COUNTERS_EX {
        let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        // SAFETY: `m` is a correctly sized PROCESS_MEMORY_COUNTERS_EX and `cb` says so.
        let _ = unsafe { GetProcessMemoryInfo(h, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, m.cb) };
        m
    }

    /// CPU time, peak memory and I/O of an exited child (its handle stays valid until dropped).
    pub fn usage(child: &std::process::Child) -> Usage {
        let h = HANDLE(child.as_raw_handle());
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: `h` is the child's live process handle; the out pointers are valid locals.
        let _ = unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) };
        let m = mem(h);
        let mut io = IO_COUNTERS::default();
        // SAFETY: as above.
        let _ = unsafe { GetProcessIoCounters(h, &mut io) };
        Usage {
            cpu: secs(k) + secs(u),
            peak_ws: m.PeakWorkingSetSize as u64,
            peak_private: m.PeakPagefileUsage as u64,
            read: io.ReadTransferCount,
            write: io.WriteTransferCount,
            ..Default::default()
        }
    }

    /// `root` and every process started from it, children after parents.
    pub fn tree(root: u32) -> Vec<u32> {
        let mut pairs = Vec::new();
        // SAFETY: a process snapshot; entries are read into a correctly sized struct.
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![root] };
            let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    pairs.push((e.th32ProcessID, e.th32ParentProcessID));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        let mut out = vec![root];
        let mut i = 0;
        while i < out.len() {
            let p = out[i];
            out.extend(pairs.iter().filter(|(c, par)| *par == p && *c != p).map(|(c, _)| *c));
            i += 1;
        }
        out
    }

    /// (working set, private bytes) summed over the processes.
    pub fn memory_of(pids: &[u32]) -> (u64, u64) {
        let (mut ws, mut private) = (0, 0);
        for &pid in pids {
            // SAFETY: open, query and close a process handle.
            unsafe {
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid) {
                    let m = mem(h);
                    ws += m.WorkingSetSize as u64;
                    private += m.PrivateUsage as u64;
                    let _ = CloseHandle(h);
                }
            }
        }
        (ws, private)
    }

    /// End the processes, last-started first.
    pub fn kill(pids: &[u32]) {
        for &pid in pids.iter().rev() {
            // SAFETY: open, terminate and close a process handle.
            unsafe {
                if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(h, 0);
                    let _ = CloseHandle(h);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod win {
    pub fn usage(_: &std::process::Child) -> super::Usage {
        super::Usage::default()
    }
    pub fn tree(root: u32) -> Vec<u32> {
        vec![root]
    }
    pub fn memory_of(_: &[u32]) -> (u64, u64) {
        (0, 0)
    }
    pub fn kill(_: &[u32]) {}
}

// ---------------------------------------------------------------- run

/// (files, bytes) under a folder, or of one file.
fn count(p: &Path) -> (u64, u64) {
    let Ok(md) = fs::symlink_metadata(p) else { return (0, 0) };
    if md.is_file() {
        return (1, md.len());
    }
    let mut t = (0, 0);
    if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            let (f, b) = count(&e.path());
            t.0 += f;
            t.1 += b;
        }
    }
    t
}

fn arg(p: &Path) -> String {
    p.display().to_string()
}

fn clear(p: &Path) {
    if p.is_dir() {
        let _ = fs::remove_dir_all(p);
    } else if p.exists() {
        let _ = fs::remove_file(p);
    }
}

struct Input {
    name: String,
    src: PathBuf,
    is_dir: bool,
    zip: PathBuf,
    expect: (u64, u64),
}

fn prepare(o: &Opts) -> Result<Vec<Input>, String> {
    let mut inputs = Vec::new();
    for (name, kind, path) in &o.datasets {
        let mut src = path.clone();
        if kind == "tar" {
            // One big file: a tar of the folder.
            let tarf = o.work.join(format!("{name}.tar"));
            if !tarf.exists() {
                let parent = path.parent().ok_or("tar dataset needs a folder with a parent")?;
                let leaf = path.file_name().ok_or("tar dataset needs a folder name")?;
                let mut c = Command::new(&o.tar);
                c.arg("-cf").arg(&tarf).arg("-C").arg(parent).arg(leaf);
                let u = measure(c)?;
                if u.exit != 0 {
                    return Err(format!("tar failed for {name}"));
                }
            }
            src = tarf;
        }
        let is_dir = src.is_dir();
        let expect = count(&src);
        let zip = o.work.join(format!("{name}.zip"));
        if !zip.exists() {
            // The archives every tool reads are made by WinRAR (standard Deflate zip, normal level).
            let mut c = Command::new(&o.winrar);
            c.args(["a", "-afzip", "-ibck", "-idq", "-ep1"]);
            if is_dir {
                c.arg("-r").arg(&zip).arg(format!("{}\\*", arg(&src)));
            } else {
                c.arg(&zip).arg(&src);
            }
            let u = measure(c)?;
            if u.exit != 0 {
                return Err(format!("WinRAR couldn't make {}", zip.display()));
            }
        }
        let zb = fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
        println!("{name}: {} files, {:.0} MB, zip {:.0} MB", expect.0, expect.1 as f64 / 1e6, zb as f64 / 1e6);
        inputs.push(Input { name: name.clone(), src, is_dir, zip, expect });
    }
    Ok(inputs)
}

fn command(o: &Opts, op: &str, tool: &str, inp: &Input, out: &Path) -> Option<Command> {
    let mut c;
    match (op, tool) {
        ("extract", "VaultZip") => {
            c = Command::new(&o.vaultzip);
            c.arg("x").arg(&inp.zip).arg("-o").arg(out);
        }
        ("extract", "WinRAR") => {
            c = Command::new(&o.winrar);
            c.args(["x", "-ibck", "-idq", "-y"]).arg(&inp.zip).arg(format!("{}\\", arg(out)));
        }
        ("extract", "Windows tar") => {
            let _ = fs::create_dir_all(out);
            c = Command::new(&o.tar);
            c.arg("-xf").arg(&inp.zip).arg("-C").arg(out);
        }
        ("test", "VaultZip") => {
            c = Command::new(&o.vaultzip);
            c.arg("t").arg(&inp.zip);
        }
        ("test", "WinRAR") => {
            c = Command::new(&o.winrar);
            c.args(["t", "-ibck", "-idq"]).arg(&inp.zip);
        }
        ("create", "VaultZip") => {
            c = Command::new(&o.vaultzip);
            c.arg("a").arg(out).arg(&inp.src);
        }
        ("create", "WinRAR") => {
            c = Command::new(&o.winrar);
            c.args(["a", "-afzip", "-ibck", "-idq", "-ep1"]);
            if inp.is_dir {
                c.arg("-r").arg(out).arg(format!("{}\\*", arg(&inp.src)));
            } else {
                c.arg(out).arg(&inp.src);
            }
        }
        ("create", "Windows tar") => {
            c = Command::new(&o.tar);
            c.arg("-a").arg("-cf").arg(out);
            if inp.is_dir {
                c.arg("-C").arg(&inp.src).arg(".");
            } else {
                c.arg("-C").arg(inp.src.parent()?).arg(inp.src.file_name()?);
            }
        }
        _ => return None,
    }
    c.current_dir(&o.work);
    Some(c)
}

fn append(path: &Path, line: &str) -> Result<(), String> {
    let new = !path.exists();
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e| format!("can't write {}: {e}", path.display()))?;
    if new {
        writeln!(f, "{HEADER}").map_err(|e| e.to_string())?;
    }
    writeln!(f, "{line}").map_err(|e| e.to_string())
}

fn row(op: &str, ds: &str, tool: &str, rep: usize, u: &Usage, out_bytes: u64) -> String {
    let mb = |b: u64| b as f64 / 1_048_576.0;
    format!(
        "{op},{ds},{tool},{rep},{:.3},{:.3},{:.1},{:.1},{:.1},{:.1},{:.1},{}",
        u.wall,
        u.cpu,
        mb(u.peak_ws),
        mb(u.peak_private),
        mb(u.read),
        mb(u.write),
        mb(out_bytes),
        u.exit
    )
}

fn run(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    let inputs = prepare(&o)?;
    let out_dir = o.work.join("out");
    let check_dir = o.work.join("check");
    for op in &o.ops {
        let tools: &[&str] = if op == "test" { &TOOLS[..2] } else { &TOOLS };
        for inp in &inputs {
            // rep 0 is a warm-up and is left out of the results.
            for rep in 0..=o.reps {
                for &tool in tools.iter().filter(|t| o.tools.iter().any(|x| x == *t)) {
                    let target = if op == "create" { o.work.join(format!("created-{}.zip", inp.name)) } else { out_dir.clone() };
                    clear(&target);
                    let Some(cmd) = command(&o, op, tool, inp, &target) else { continue };
                    let u = measure(cmd)?;
                    let mut out_bytes = 0;
                    let mut ok = u.exit == 0;
                    if op == "extract" && ok {
                        let got = count(&target);
                        ok = got == inp.expect;
                        if !ok {
                            eprintln!("{tool} {op} {}: got {got:?}, expected {:?}", inp.name, inp.expect);
                        }
                    }
                    if op == "create" && ok {
                        out_bytes = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
                        if rep == o.reps {
                            // Check the archive with a different program: it must unpack to the same number of
                            // files and bytes. WinRAR checks VaultZip's zips; VaultZip checks the others.
                            // (Windows tar is not used: it skips names outside the ANSI code page.)
                            clear(&check_dir);
                            let mut c;
                            if tool == "VaultZip" {
                                c = Command::new(&o.winrar);
                                c.args(["x", "-ibck", "-idq", "-y"]).arg(&target).arg(format!("{}\\", arg(&check_dir)));
                            } else {
                                c = Command::new(&o.vaultzip);
                                c.arg("x").arg(&target).arg("-o").arg(&check_dir);
                            }
                            let cu = measure(c)?;
                            // VaultZip puts a folder source into a top folder of the same name; count the files either way.
                            let got = count(&check_dir);
                            ok = cu.exit == 0 && got == inp.expect;
                            if !ok {
                                eprintln!("{tool} made an archive of {} that unpacks to {got:?}, expected {:?}", inp.name, inp.expect);
                            }
                            clear(&check_dir);
                        }
                    }
                    let u = Usage { exit: if ok { u.exit } else { 99 }, ..u };
                    println!("{op:7} {:10} {tool:12} rep {rep}: {:7.2} s  cpu {:7.2} s  peak {:6.0} MB{}", inp.name, u.wall, u.cpu, u.peak_ws as f64 / 1_048_576.0, if ok { "" } else { "  FAILED" });
                    if rep > 0 {
                        append(&o.out, &row(op, &inp.name, tool, rep, &u, out_bytes))?;
                    }
                }
            }
        }
    }
    clear(&out_dir);
    for inp in &inputs {
        clear(&o.work.join(format!("created-{}.zip", inp.name)));
    }
    Ok(())
}

// ---------------------------------------------------------------- idle

fn idle(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    for rep in 1..=o.reps.min(5) {
        for (tool, exe) in [("VaultZip", &o.vaultzip), ("WinRAR", &o.winrar)] {
            let child = Command::new(exe).current_dir(&o.work).spawn().map_err(|e| format!("can't start {tool}: {e}"))?;
            std::thread::sleep(Duration::from_secs(o.secs));
            let pids = win::tree(child.id());
            let (ws, private) = win::memory_of(&pids);
            win::kill(&pids);
            let u = Usage { peak_ws: ws, peak_private: private, ..Default::default() };
            println!("idle {tool:9} rep {rep}: {} processes, working set {:.0} MB, private {:.0} MB", pids.len(), ws as f64 / 1_048_576.0, private as f64 / 1_048_576.0);
            append(&o.out, &row("idle", "window", tool, rep, &u, 0))?;
            std::thread::sleep(Duration::from_secs(3));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- chart

struct Rec {
    op: String,
    ds: String,
    tool: String,
    wall: f64,
    cpu: f64,
    ws: f64,
    private: f64,
    out: f64,
    ok: bool,
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n == 0 {
        f64::NAN
    } else if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

struct Theme {
    name: &'static str,
    surface: &'static str,
    border: &'static str,
    ink: &'static str,
    ink2: &'static str,
    axis: &'static str,
    colors: [&'static str; 3],
}

const LIGHT: Theme = Theme { name: "", surface: "#ffffff", border: "#e7e7e7", ink: "#191919", ink2: "#666666", axis: "#c2c2c2", colors: ["#008a17", "#257de0", "#f47230"] };
const DARK: Theme = Theme { name: "-dark", surface: "#191919", border: "#303030", ink: "#efefef", ink2: "#9c9c9c", axis: "#474747", colors: ["#0aac23", "#338ced", "#e76624"] };

struct Facet {
    title: String,
    note: String,
    remark: String,
    bars: Vec<(usize, f64, String)>, // tool index, value, label
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn svg(title: &str, subtitle: &str, facets: &[Facet], t: &Theme) -> String {
    const W: f64 = 760.0;
    const PAD: f64 = 24.0;
    const X0: f64 = 132.0;
    const ROW: f64 = 26.0;
    const BAR: f64 = 18.0;
    let max_w = W - PAD - 104.0 - X0;
    let font = "system-ui, -apple-system, 'Segoe UI', sans-serif";
    let mut body = String::new();
    let mut y = PAD + 66.0;
    for f in facets {
        let top = f.bars.iter().map(|b| b.1).fold(0.0, f64::max).max(1e-9);
        body += &format!(r#"<text x="{PAD}" y="{:.1}" font-size="14" font-weight="600" fill="{}">{}</text>"#, y + 14.0, t.ink, esc(&f.title));
        if !f.remark.is_empty() {
            body += &format!(r#"<text x="{:.1}" y="{:.1}" font-size="13" font-weight="600" text-anchor="end" fill="{}">{}</text>"#, W - PAD, y + 14.0, t.ink, esc(&f.remark));
        }
        body += &format!(r#"<text x="{PAD}" y="{:.1}" font-size="12" fill="{}">{}</text>"#, y + 32.0, t.ink2, esc(&f.note));
        let by = y + 44.0;
        for (i, (tool, v, label)) in f.bars.iter().enumerate() {
            let ry = by + i as f64 * ROW;
            let w = (v / top * max_w).max(2.0);
            let r = 4.0_f64.min(w / 2.0);
            body += &format!(r#"<text x="{:.1}" y="{:.1}" font-size="13" text-anchor="end" fill="{}">{}</text>"#, X0 - 10.0, ry + 13.5, t.ink2, TOOLS[*tool]);
            body += &format!(
                r#"<path d="M{X0} {ry:.1}h{:.1}a{r} {r} 0 0 1 {r} {r}v{:.1}a{r} {r} 0 0 1 -{r} {r}h-{:.1}z" fill="{}"/>"#,
                w - r,
                BAR - 2.0 * r,
                w - r,
                t.colors[*tool]
            );
            body += &format!(r#"<text x="{:.1}" y="{:.1}" font-size="13" fill="{}" style="font-variant-numeric:tabular-nums">{}</text>"#, X0 + w + 8.0, ry + 13.5, t.ink, esc(label));
        }
        let bottom = by + f.bars.len() as f64 * ROW - (ROW - BAR);
        body += &format!(r#"<line x1="{X0}" x2="{X0}" y1="{:.1}" y2="{:.1}" stroke="{}" stroke-width="1"/>"#, by - 4.0, bottom + 4.0, t.axis);
        y = bottom + 30.0;
    }
    let h = y - 30.0 + PAD + 8.0;
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{h:.0}" viewBox="0 0 {W} {h:.0}" font-family="{font}" role="img" aria-label="{}">
<rect x="0.5" y="0.5" width="{:.0}" height="{:.0}" rx="12" fill="{}" stroke="{}"/>
<text x="{PAD}" y="{:.1}" font-size="18" font-weight="600" fill="{}">{}</text>
<text x="{PAD}" y="{:.1}" font-size="13" fill="{}">{}</text>
{body}
</svg>
"#,
        esc(title),
        W - 1.0,
        h - 1.0,
        t.surface,
        t.border,
        PAD + 18.0,
        t.ink,
        esc(title),
        PAD + 40.0,
        t.ink2,
        esc(subtitle)
    )
}

fn secs_label(v: f64) -> String {
    if v < 10.0 { format!("{v:.2} s") } else if v < 100.0 { format!("{v:.1} s") } else { format!("{v:.0} s") }
}

fn mb_label(v: f64) -> String {
    if v < 10.0 { format!("{v:.1} MB") } else { format!("{v:.0} MB") }
}

fn chart(args: &[String]) -> Result<(), String> {
    let (mut results, mut datasets, mut outdir) = (None, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--results" => results = it.next().map(PathBuf::from),
            "--datasets" => datasets = it.next().map(PathBuf::from),
            "--outdir" => outdir = it.next().map(PathBuf::from),
            _ => return Err(USAGE.to_string()),
        }
    }
    let (Some(results), Some(datasets), Some(outdir)) = (results, datasets, outdir) else { return Err(USAGE.to_string()) };
    let text = fs::read_to_string(&results).map_err(|e| format!("can't read {}: {e}", results.display()))?;
    let mut recs = Vec::new();
    for line in text.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let c: Vec<&str> = line.split(',').collect();
        if c.len() < 12 {
            continue;
        }
        let f = |i: usize| c[i].parse::<f64>().unwrap_or(f64::NAN);
        recs.push(Rec { op: c[0].into(), ds: c[1].into(), tool: c[2].into(), wall: f(4), cpu: f(5), ws: f(6), private: f(7), out: f(10), ok: c[11] == "0" });
    }
    // A run whose output was incomplete is still charted, marked "incomplete".
    let failed = |op: &str, d: &str, tool: &str| recs.iter().any(|r| r.op == op && r.ds == d && r.tool == tool && !r.ok);
    for r in recs.iter().filter(|r| !r.ok) {
        eprintln!("note: {} {} {} rep failed its check; charted as incomplete", r.op, r.ds, r.tool);
    }
    // name <TAB> title <TAB> note
    let ds_text = fs::read_to_string(&datasets).map_err(|e| format!("can't read {}: {e}", datasets.display()))?;
    let ds: Vec<(String, String, String)> = ds_text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut p = l.split('\t');
            Some((p.next()?.to_string(), p.next()?.to_string(), p.next().unwrap_or("").to_string()))
        })
        .collect();

    let med = |op: &str, d: &str, tool: &str, m: &dyn Fn(&Rec) -> f64| -> Option<f64> {
        let v: Vec<f64> = recs.iter().filter(|r| r.op == op && r.ds == d && r.tool == tool).map(m).collect();
        (!v.is_empty()).then(|| median(v))
    };

    fs::create_dir_all(&outdir).map_err(|e| e.to_string())?;
    let mut md = String::from("<!-- Generated by `vaultzip-bench chart` from results.csv. Medians. -->\n");

    struct Spec<'a> {
        file: &'a str,
        op: &'a str,
        title: &'a str,
        subtitle: &'a str,
        metric: &'a dyn Fn(&Rec) -> f64,
        label: fn(f64) -> String,
        better: &'a str,
        worse: &'a str,
    }
    let wall = |r: &Rec| r.wall;
    let cpu = |r: &Rec| r.cpu;
    let ws = |r: &Rec| r.ws;
    let private = |r: &Rec| r.private;
    let specs = [
        Spec { file: "extract-time", op: "extract", title: "Extracting a zip", subtitle: "Seconds, median of runs. Shorter is better.", metric: &wall, label: secs_label, better: "faster than WinRAR", worse: "slower than WinRAR" },
        Spec { file: "test-time", op: "test", title: "Testing a zip (checking every file's CRC)", subtitle: "Seconds, median of runs. Shorter is better.", metric: &wall, label: secs_label, better: "faster than WinRAR", worse: "slower than WinRAR" },
        Spec { file: "create-time", op: "create", title: "Creating a zip (normal level)", subtitle: "Seconds, median of runs. Shorter is better.", metric: &wall, label: secs_label, better: "faster than WinRAR", worse: "slower than WinRAR" },
        Spec { file: "peak-memory", op: "extract", title: "Peak memory while extracting", subtitle: "Peak working set in MB, median of runs. Shorter is better.", metric: &ws, label: mb_label, better: "less memory than WinRAR", worse: "more memory than WinRAR" },
        Spec { file: "peak-private", op: "extract", title: "Peak private memory while extracting", subtitle: "Peak private bytes in MB (memory that is not file cache), median of runs. Shorter is better.", metric: &private, label: mb_label, better: "less memory than WinRAR", worse: "more memory than WinRAR" },
        Spec { file: "cpu-time", op: "extract", title: "CPU time used while extracting", subtitle: "Seconds of CPU time summed over all cores, median of runs. Shorter is better.", metric: &cpu, label: secs_label, better: "less CPU time than WinRAR", worse: "more CPU time than WinRAR" },
    ];
    for s in &specs {
        let mut facets = Vec::new();
        md += &format!("\n### {}\n\n| Data | VaultZip | WinRAR | Windows tar | VaultZip vs WinRAR |\n|---|---:|---:|---:|---|\n", s.title);
        for (name, title, note) in &ds {
            let vals: Vec<Option<f64>> = TOOLS.iter().map(|t| med(s.op, name, t, s.metric)).collect();
            if vals.iter().all(Option::is_none) {
                continue;
            }
            // "9.40 s", or "9.40 s, incomplete" when that tool's output failed its check
            // ("failed" for an archive that couldn't be made at all).
            let text = |i: usize| match vals[i] {
                Some(v) if failed(s.op, name, TOOLS[i]) => {
                    let made = med(s.op, name, TOOLS[i], &|r: &Rec| r.out).unwrap_or(0.0) > 0.0;
                    let word = if s.op == "create" && !made { "failed" } else { "incomplete" };
                    format!("{}, {word}", (s.label)(v))
                }
                Some(v) => (s.label)(v),
                None => "n/a".into(),
            };
            let remark = match (vals[0], vals[1]) {
                (Some(v), Some(w)) if (v / w - 1.0).abs() < 0.05 => "VaultZip about the same as WinRAR".to_string(),
                (Some(v), Some(w)) if v <= w => format!("VaultZip {:.1}x {}", w / v, s.better),
                (Some(v), Some(w)) => format!("VaultZip {:.1}x {}", v / w, s.worse),
                _ => String::new(),
            };
            let bars = vals.iter().enumerate().filter_map(|(i, v)| v.map(|v| (i, v, text(i)))).collect();
            md += &format!("| {title} | {} | {} | {} | {} |\n", text(0), text(1), text(2), remark.trim_start_matches("VaultZip "));
            facets.push(Facet { title: title.clone(), note: note.clone(), remark, bars });
        }
        for t in [&LIGHT, &DARK] {
            let p = outdir.join(format!("{}{}.svg", s.file, t.name));
            fs::write(&p, svg(s.title, s.subtitle, &facets, t)).map_err(|e| format!("can't write {}: {e}", p.display()))?;
        }
    }

    // Archive sizes from the create runs.
    md += "\n### Size of the zip each tool made (normal level)\n\n| Data | VaultZip | WinRAR | Windows tar |\n|---|---:|---:|---:|\n";
    for (name, title, _) in &ds {
        let v: Vec<String> = TOOLS
            .iter()
            .map(|t| match med("create", name, t, &|r: &Rec| r.out) {
                Some(_) if failed("create", name, t) => "failed".into(),
                Some(m) => mb_label(m),
                None => "n/a".into(),
            })
            .collect();
        if v.iter().all(|s| s == "n/a") {
            continue;
        }
        md += &format!("| {title} | {} | {} | {} |\n", v[0], v[1], v[2]);
    }

    // Idle window memory.
    let idle: BTreeMap<&str, (f64, f64)> = ["VaultZip", "WinRAR"]
        .iter()
        .filter_map(|t| Some((*t, (med("idle", "window", t, &|r: &Rec| r.ws)?, med("idle", "window", t, &|r: &Rec| r.private)?))))
        .collect();
    if !idle.is_empty() {
        md += "\n### Memory of the open window, idle\n\n| Program | Working set | Private bytes |\n|---|---:|---:|\n";
        for (t, (w, p)) in &idle {
            md += &format!("| {t} | {} | {} |\n", mb_label(*w), mb_label(*p));
        }
    }
    let p = outdir.join("summary.md");
    fs::write(&p, md).map_err(|e| format!("can't write {}: {e}", p.display()))?;
    println!("wrote charts and {}", p.display());
    Ok(())
}
