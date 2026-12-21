//! Round trips against flate2 (zlib-rs): every size, data kind, level, flush pattern,
//! chunk size and thread count must give byte-identical output.

mod common;

use common::*;

const CHUNKS: [usize; 5] = [1024, 4096, 64 << 10, 1 << 20, 0];
const THREADS: [usize; 4] = [1, 2, 8, 16];

fn check_all(name: &str, data: &[u8], stream: &[u8], chunks: &[usize], threads: &[usize]) {
    let (want, used) = reference(stream).unwrap_or_else(|e| panic!("{name}: flate2 failed: {e}"));
    assert!(want == data, "{name}: flate2 round trip differs");
    check_ok(&format!("{name} serial"), &serial(stream), data, used);
    for &c in chunks {
        for &t in threads {
            let got = parallel(stream, t, c, None);
            check_ok(&format!("{name} chunk {c} threads {t}"), &got, data, used);
        }
    }
    // With the size hint (sets chunk size and cap).
    let got = parallel(stream, 8, 0, Some(data.len() as u64));
    check_ok(&format!("{name} expected_output"), &got, data, used);
}

#[test]
fn small_sizes_all_kinds_levels_and_flushes() {
    with_timeout(600, "small matrix", || {
        let mut seed = 1;
        for &n in &[0usize, 1, 1024, 100 << 10] {
            for kind in KINDS {
                let data = make_data(kind, n, seed);
                for level in [0, 1, 6, 9] {
                    seed += 1;
                    let s = deflate(&data, level);
                    check_all(&format!("{kind:?} n={n} L{level}"), &data, &s, &CHUNKS, &THREADS);
                    let s = deflate_flushy(&data, level, seed);
                    check_all(&format!("{kind:?} n={n} L{level} flushy"), &data, &s, &CHUNKS, &THREADS);
                }
            }
        }
    });
}

#[test]
fn ten_mib_all_kinds() {
    with_timeout(900, "10 MiB", || {
        let n = 10 << 20;
        for (i, kind) in KINDS.into_iter().enumerate() {
            let data = make_data(kind, n, 100 + i as u64);
            for level in [0, 1, 6, 9] {
                if level == 0 && kind != Kind::Random && kind != Kind::Skewed {
                    continue;
                }
                let s = deflate(&data, level);
                check_all(&format!("{kind:?} 10MiB L{level}"), &data, &s, &[4096, 64 << 10, 1 << 20, 0], &[2, 8, 16]);
            }
            let s = deflate_flushy(&data, 6, 7 + i as u64);
            check_all(&format!("{kind:?} 10MiB L6 flushy"), &data, &s, &[1024, 64 << 10, 0], &[1, 16]);
        }
    });
}

#[test]
fn sixty_four_mib() {
    with_timeout(1200, "64 MiB", || {
        let n = 64 << 20;
        for (kind, level) in [(Kind::Skewed, 6), (Kind::Text, 6), (Kind::Runs, 6), (Kind::Random, 1), (Kind::Text, 9)] {
            let data = make_data(kind, n, 200 + level as u64);
            let s = deflate(&data, level);
            check_all(&format!("{kind:?} 64MiB L{level}"), &data, &s, &[4096, 1 << 20, 0], &[2, 16]);
        }
    });
}

#[test]
fn output_cap_on_long_runs() {
    // Runs compress about 1000:1, so 16 KiB chunks hold far more output than the cap that a
    // (deliberately wrong) small size hint sets; workers hand back partial chunks.
    with_timeout(600, "output cap", || {
        let data = make_data(Kind::Runs, 64 << 20, 77);
        let s = deflate(&data, 9);
        let (_, used) = reference(&s).unwrap();
        for threads in [1, 4, 16] {
            for chunk in [16 << 10, 64 << 10] {
                let got = parallel(&s, threads, chunk, Some(1 << 20));
                check_ok(&format!("runs cap chunk {chunk} threads {threads}"), &got, &data, used);
            }
        }
        // Mixed: runs then skewed data, size hint far too small.
        let mut mixed = make_data(Kind::Runs, 40 << 20, 78);
        mixed.extend(make_data(Kind::Skewed, 8 << 20, 79));
        mixed.extend(make_data(Kind::Runs, 40 << 20, 80));
        let s = deflate(&mixed, 6);
        let (_, used) = reference(&s).unwrap();
        let got = parallel(&s, 16, 0, Some(4 << 20));
        check_ok("mixed runs cap", &got, &mixed, used);
    });
}

#[test]
fn odd_encoder_streams() {
    // Random block types, deep codes (subtables), one-bit codes, empty distance codes,
    // long blocks, stored blocks of every size.
    with_timeout(900, "odd encoder", || {
        for seed in 0..300u64 {
            let target = match seed % 10 {
                0 => 2 << 20,
                1..=3 => 200 << 10,
                _ => 20 << 10,
            };
            let s = weird_stream(seed, target);
            let (want, used) = reference(&s).unwrap_or_else(|e| panic!("seed {seed}: flate2 rejects: {e}"));
            check_ok(&format!("odd {seed} serial"), &serial(&s), &want, used);
            for (t, c) in [(4, 256), (2, 1024), (16, 4096), (8, 64 << 10)] {
                check_ok(&format!("odd {seed} chunk {c} threads {t}"), &parallel(&s, t, c, None), &want, used);
            }
        }
    });
}

#[test]
#[ignore]
fn print_ratios() {
    for kind in KINDS {
        let d = make_data(kind, 16 << 20, 1);
        for level in [1, 6, 9] {
            let s = deflate(&d, level);
            println!("{kind:?} L{level}: {:.2}%", s.len() as f64 * 100.0 / d.len() as f64);
        }
    }
}
