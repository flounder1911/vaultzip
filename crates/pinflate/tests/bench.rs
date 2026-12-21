//! Speed measurements (release build, ignored by default):
//! `cargo test -p vaultzip-pinflate --release --test bench -- --ignored --nocapture --test-threads 1`

mod common;

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use common::*;
use flate2::{Decompress, FlushDecompress, Status};
use vaultzip_pinflate::{Options, inflate, inflate_serial};

fn best<F: FnMut() -> u64>(reps: usize, mut f: F) -> (f64, u64) {
    let mut best = f64::MAX;
    let mut n = 0;
    for _ in 0..reps {
        let t = Instant::now();
        n = f();
        best = best.min(t.elapsed().as_secs_f64());
    }
    (best, n)
}

fn flate2_decode(input: &[u8], with_crc: bool) -> u64 {
    let mut d = Decompress::new(false);
    let mut buf = vec![0u8; 1 << 20];
    let mut h = crc32fast::Hasher::new();
    loop {
        let (bi, bo) = (d.total_in(), d.total_out());
        let st = d.decompress(&input[bi as usize..], &mut buf, FlushDecompress::None).unwrap();
        let n = (d.total_out() - bo) as usize;
        if with_crc {
            h.update(&buf[..n]);
        }
        if st == Status::StreamEnd {
            std::hint::black_box(h.finalize());
            return d.total_out();
        }
        assert!(d.total_in() != bi || n != 0, "flate2 stalled");
    }
}

fn bench(name: &str, input: &[u8], out_len: u64) {
    let cancel = AtomicBool::new(false);
    let mb = |secs: f64| out_len as f64 / secs / 1e6;
    let reps = 3;
    println!("== {name}: {:.1} MB in, {:.1} MB out ({:.2}%)", input.len() as f64 / 1e6, out_len as f64 / 1e6,
        input.len() as f64 * 100.0 / out_len as f64);
    let (t, n) = best(reps, || flate2_decode(input, false));
    assert_eq!(n, out_len);
    let base = mb(t);
    println!("  flate2 (zlib-rs) 1 thread      {:>8.0} MB/s", base);
    let (t, _) = best(reps, || flate2_decode(input, true));
    println!("  flate2 + crc32fast 1 thread    {:>8.0} MB/s", mb(t));
    let (t, n) = best(reps, || inflate_serial(input, &cancel, &mut |_b| Ok(())).unwrap().output_len);
    assert_eq!(n, out_len);
    println!("  inflate_serial (with CRC)      {:>8.0} MB/s  {:.2}x flate2", mb(t), mb(t) / base);
    for (threads, hint) in [(16, true), (16, false), (8, true), (4, true)] {
        let opts = Options { threads, chunk_size: 0, expected_output: hint.then_some(out_len) };
        let (t, n) = best(reps, || inflate(input, &opts, &cancel, &mut |_b| Ok(())).unwrap().output_len);
        assert_eq!(n, out_len);
        println!(
            "  inflate {threads:>2} threads{}  {:>8.0} MB/s  {:.2}x flate2",
            if hint { " (size hint)" } else { "  (no hint) " },
            mb(t),
            mb(t) / base
        );
    }
}

#[test]
#[ignore]
fn bench_synthetic() {
    for kind in [Kind::Skewed, Kind::Text] {
        let data = make_data(kind, 512 << 20, 4242);
        let s = deflate(&data, 6);
        let n = data.len() as u64;
        drop(data);
        bench(&format!("{kind:?} 512 MiB level 6"), &s, n);
    }
}

#[test]
#[ignore]
fn bench_real_zip_entry() {
    use std::io::{Read, Seek, SeekFrom};
    // Point PINFLATE_BENCH_ZIP at any zip with a large Deflate entry.
    let Ok(path) = std::env::var("PINFLATE_BENCH_ZIP") else {
        eprintln!("set PINFLATE_BENCH_ZIP to a zip file to run this benchmark");
        return;
    };
    let mut f = std::fs::File::open(&path).expect("bench zip");
    let mut z = zip::ZipArchive::new(&mut f).expect("zip");
    let mut best_i = None;
    let mut best_size = 0;
    for i in 0..z.len() {
        let e = z.by_index_raw(i).unwrap();
        if e.compression() == zip::CompressionMethod::Deflated && e.compressed_size() > best_size {
            best_size = e.compressed_size();
            best_i = Some(i);
        }
    }
    let i = best_i.expect("a deflated entry");
    let (name, header, csize, usize_, crc) = {
        let e = z.by_index_raw(i).unwrap();
        (e.name().unwrap().to_string(), e.header_start(), e.compressed_size(), e.size(), e.crc32())
    };
    drop(z);
    let mut h = [0u8; 30];
    f.seek(SeekFrom::Start(header)).unwrap();
    f.read_exact(&mut h).unwrap();
    let start = header + 30 + u16::from_le_bytes([h[26], h[27]]) as u64 + u16::from_le_bytes([h[28], h[29]]) as u64;
    let mut input = vec![0u8; csize as usize];
    f.seek(SeekFrom::Start(start)).unwrap();
    f.read_exact(&mut input).unwrap();
    let cancel = AtomicBool::new(false);
    let s = inflate(&input, &Options { threads: 16, chunk_size: 0, expected_output: Some(usize_) }, &cancel, &mut |_b| Ok(()))
        .unwrap();
    assert_eq!((s.output_len, s.crc32, s.input_used), (usize_, crc, csize), "decode of {name}");
    bench(&format!("real entry {name}"), &input, usize_);
}
