// Benchmark harness for the engine (see examples/xbench.rs). Not shipped.
//
//   xbench t <archive>                 test through the engine
//   xbench x <archive> <out>           extract through the engine (deletes <out> first)
//   xbench w <zip> <out> [variant]     disk floor: write the zip's files as zeros
//                                      (variant: empty | plain | mtime)
//   xbench layout <zip>                file sizes and methods from the central directory
//   xbench timed <zip> <secs> old|new  bytes decoded in <secs> with the old rayon
//                                      scheduling or the largest-first queue
#![allow(clippy::all)]
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Instant;
use vaultzip_engine::{ExtractOpts, Progress};

pub fn run() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let verb = a.first().map(String::as_str).unwrap_or("");
    let prog = Progress::default();
    match verb {
        "t" => {
            let t = Instant::now();
            let r = vaultzip_engine::test_any(Path::new(&a[1]), None, &prog).unwrap();
            println!("test: {} files in {:.3}s", r.files, t.elapsed().as_secs_f64());
        }
        "x" => {
            let _ = fs::remove_dir_all(&a[2]);
            let t = Instant::now();
            let opts = ExtractOpts { dest: PathBuf::from(&a[2]), selection: None, base: String::new(), password: None, overwrite: true };
            let r = vaultzip_engine::extract_any(Path::new(&a[1]), &opts, &prog).unwrap();
            println!("extract: {} files, {} errors in {:.3}s", r.files, r.errors.len(), t.elapsed().as_secs_f64());
        }
        "w" => write_floor(&a[1], &a[2], a.get(3).map(String::as_str).unwrap_or("plain")),
        "layout" => layout(&a[1]),
        "timed" => timed(&a[1], a[2].parse().unwrap(), a[3] == "new"),
        _ => eprintln!("see the comment at the top of examples/common/xbench_core.rs"),
    }
}

fn write_floor(zip_path: &str, out: &str, variant: &str) {
    let data = fs::read(zip_path).unwrap();
    let mut ar = zip::ZipArchive::new(std::io::Cursor::new(&data[..])).unwrap();
    let dest = PathBuf::from(out);
    let mut jobs: Vec<(PathBuf, u64)> = Vec::new();
    for i in 0..ar.len() {
        let f = ar.by_index_raw(i).unwrap();
        if f.is_dir() {
            continue;
        }
        jobs.push((dest.join(f.name().map(|c| c.into_owned()).unwrap_or_default().trim_end_matches('/')), f.size()));
    }
    let _ = fs::remove_dir_all(&dest);
    jobs.sort_unstable_by(|x, y| y.1.cmp(&x.1));
    let t = Instant::now();
    let dirs: HashSet<PathBuf> = jobs.iter().filter_map(|(p, _)| p.parent().map(Path::to_path_buf)).collect();
    for d in &dirs {
        fs::create_dir_all(d).unwrap();
    }
    let zeros = vec![0u8; 1 << 20];
    let st = std::time::SystemTime::now();
    vaultzip_engine::par_lpt(&jobs, || (), |_, (p, size)| {
        let mut f = File::options().write(true).create_new(true).open(p).unwrap();
        let mut left = if variant == "empty" { 0 } else { *size };
        while left > 0 {
            let n = left.min(zeros.len() as u64) as usize;
            f.write_all(&zeros[..n]).unwrap();
            left -= n as u64;
        }
        if variant == "mtime" {
            f.set_modified(st).unwrap();
        }
    });
    println!("write[{variant}]: {} files, {} dirs in {:.3}s", jobs.len(), dirs.len(), t.elapsed().as_secs_f64());
    let _ = fs::remove_dir_all(&dest);
}

fn layout(path: &str) {
    let f = File::open(path).unwrap();
    let mut ar = zip::ZipArchive::new(std::io::BufReader::new(f)).unwrap();
    let mut v: Vec<(u64, u64, String, String)> = Vec::new();
    for i in 0..ar.len() {
        let e = ar.by_index_raw(i).unwrap();
        if e.is_dir() {
            continue;
        }
        v.push((e.size(), e.compressed_size(), format!("{:?}", e.compression()), e.name().map(|c| c.into_owned()).unwrap_or_default()));
    }
    v.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let tot: u64 = v.iter().map(|x| x.0).sum();
    let mut methods: HashMap<String, (u64, u64)> = HashMap::new();
    for x in &v {
        let m = methods.entry(x.2.clone()).or_default();
        m.0 += 1;
        m.1 += x.0;
    }
    println!("{} files, {:.1} GB raw, methods {:?}", v.len(), tot as f64 / 1e9, methods);
    for x in v.iter().take(15) {
        println!("  {:>8.2} GB raw {:>8.2} GB packed {:<10} {}", x.0 as f64 / 1e9, x.1 as f64 / 1e9, x.2, x.3);
    }
}

fn timed(path: &str, secs: f64, new: bool) {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    let map = unsafe { memmap2::Mmap::map(&File::open(path).unwrap()).unwrap() };
    let ar = zip::ZipArchive::new(std::io::Cursor::new(&map[..])).unwrap();
    let mut jobs: Vec<(usize, u64)> = (0..ar.len())
        .filter_map(|i| {
            let mut a2 = ar.clone();
            let f = a2.by_index_raw(i).ok()?;
            (!f.is_dir()).then(|| (i, f.size()))
        })
        .collect();
    jobs.sort_unstable_by(|x, y| y.1.cmp(&x.1));
    let done = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    let t = Instant::now();
    let work = |ar: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>, buf: &mut Vec<u8>, i: usize| {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let mut f = ar.by_index(i).unwrap();
        while !stop.load(Ordering::Relaxed) {
            let n = std::io::Read::read(&mut f, buf).unwrap();
            if n == 0 {
                break;
            }
            done.fetch_add(n as u64, Ordering::Relaxed);
        }
    };
    std::thread::scope(|s| {
        s.spawn(|| {
            while t.elapsed().as_secs_f64() < secs {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            stop.store(true, Ordering::Relaxed);
        });
        if new {
            vaultzip_engine::par_lpt(&jobs, || (ar.clone(), vec![0u8; 1 << 20]), |(ar, buf), (i, _)| work(ar, buf, *i));
        } else {
            jobs.par_iter().for_each_init(|| (ar.clone(), vec![0u8; 1 << 20]), |(ar, buf), (i, _)| work(ar, buf, *i));
        }
    });
    let b = done.load(Ordering::Relaxed) as f64;
    let s = t.elapsed().as_secs_f64();
    println!("{}: {:.1} GB out in {s:.1}s = {:.0} MB/s", if new { "new" } else { "old" }, b / 1e9, b / 1e6 / s);
}
