//! `cargo test -p vaultzip-format --release --test bench -- --ignored --nocapture`
use std::fs;
use std::time::Instant;
use vaultzip_format::*;

#[test]
#[ignore]
fn bench_mixed_gib() {
    let dir = std::env::temp_dir().join(format!("vzfmt-bench-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let src = dir.join("data");
    fs::create_dir_all(&src).unwrap();
    let words = ["lorem", "ipsum", "dolor", "sit", "amet", "consectetur", "adipiscing", "elit", "sed", "do", "eiusmod", "tempor"];
    let mut x = 0x9E3779B97F4A7C15u64;
    let mut next = move || { x ^= x >> 12; x ^= x << 25; x ^= x >> 27; x.wrapping_mul(0x2545F4914F6CDD1D) };
    for i in 0..64 {
        let mut s = String::with_capacity(8 << 20);
        while s.len() < 8 << 20 { s.push_str(words[(next() % 12) as usize]); s.push(if next() % 9 == 0 { '\n' } else { ' ' }); }
        fs::write(src.join(format!("text{i:02}.log")), s).unwrap();
        let rnd: Vec<u8> = (0..(8usize << 20)).map(|_| next() as u8).collect();
        fs::write(src.join(format!("blob{i:02}.dat")), rnd).unwrap();
    }
    let total = 128.0 * 8.0;
    for pw in [None, Some("benchmark password")] {
        let out = dir.join("b.vzip");
        let o = WriteOptions { password: pw.map(String::from), ..WriteOptions::default() };
        let t = Instant::now();
        let rep = create(&out, &[src.clone()], &o, &NullObserver).unwrap();
        let tp = t.elapsed().as_secs_f64();
        let a = Archive::open(&out, pw).unwrap();
        let dest = dir.join("out");
        let _ = fs::remove_dir_all(&dest);
        let t = Instant::now();
        a.extract(&dest, false, &NullObserver).unwrap();
        let tu = t.elapsed().as_secs_f64();
        let t = Instant::now();
        let r = a.test(&NullObserver).unwrap();
        let tt = t.elapsed().as_secs_f64();
        assert!(r.errors.is_empty());
        println!("password={:?}: {} MiB in -> {} MiB out; pack {:.2}s = {:.0} MB/s; unpack {:.2}s = {:.0} MB/s; test {:.2}s = {:.0} MB/s",
            pw.is_some(), rep.bytes_in >> 20, rep.bytes_out >> 20, tp, total * 1.048576 / tp, tu, total * 1.048576 / tu, tt, total * 1.048576 / tt);
    }
    let _ = fs::remove_dir_all(&dir);
}
