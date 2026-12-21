//! Damaged input, trailing bytes, cancel, sink errors and concurrent calls. Every decode
//! runs under a hang guard; serial and parallel must always agree, and agree with flate2.

mod common;

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use common::*;
use vaultzip_pinflate::{Error, Options, inflate, inflate_serial};

/// Several kinds of valid streams to damage or extend.
fn base_streams() -> Vec<(String, Vec<u8>)> {
    let mut v = Vec::new();
    for (i, &(kind, n)) in [
        (Kind::Text, 2_000),
        (Kind::Skewed, 40_000),
        (Kind::Text, 150_000),
        (Kind::Runs, 300_000),
        (Kind::Random, 60_000),
        (Kind::Text, 1 << 20),
        (Kind::Skewed, 1 << 20),
    ]
    .iter()
    .enumerate()
    {
        let data = make_data(kind, n, 100 + i as u64);
        for level in [1, 6, 9] {
            v.push((format!("{kind:?} {n} L{level}"), deflate(&data, level)));
        }
        v.push((format!("{kind:?} {n} flushy"), deflate_flushy(&data, 6, 7 + i as u64)));
    }
    for seed in 0..6 {
        v.push((format!("odd encoder {seed}"), weird_stream(900 + seed, 20_000 + seed as usize * 60_000)));
    }
    v
}

fn check_case(name: &str, input: Vec<u8>, threads: usize, chunk: usize, expected: Option<u64>) {
    let input = Arc::new(input);
    let i2 = Arc::clone(&input);
    let (s, p) = with_timeout(60, name, move || {
        let s = serial(&i2);
        let p = parallel(&i2, threads, chunk, expected);
        (s, p)
    });
    if !same(&s, &p) {
        panic!("{name}: serial {} but parallel {}", describe(&s), describe(&p));
    }
    if let Err(e) = &s {
        assert!(matches!(e, Error::Data(_)), "{name}: unexpected error kind {e}");
    }
    let r = reference(&input);
    match (&s, &r) {
        (Ok((out, sum)), Ok((want, used))) => {
            assert!(out == want, "{name}: output differs from flate2");
            assert_eq!(sum.input_used, *used, "{name}: input_used differs from flate2");
            assert_eq!(sum.crc32, crc(want), "{name}: crc32");
        }
        (Err(_), Err(_)) => {}
        (Ok(_), Err(e)) => panic!("{name}: we decoded it, flate2 says {e}"),
        (Err(e), Ok(_)) => panic!("{name}: flate2 decoded it, we say {e}"),
    }
}

#[test]
fn corrupted_streams_never_panic_or_hang() {
    let mut r = Rng::new(0xC0FFEE);
    let mut cases = 0;
    let bases = base_streams();
    for (name, stream) in &bases {
        check_case(&format!("{name} undamaged"), stream.clone(), 4, 1024, None);
    }
    for (name, stream) in bases {
        for k in 0..100 {
            let mut s = stream.clone();
            let len = s.len();
            let what = match r.below(5) {
                0 => {
                    let flips = 1 + r.below(8);
                    for _ in 0..flips {
                        let i = r.below(len as u64) as usize;
                        s[i] ^= 1 << r.below(8);
                    }
                    format!("{flips} bit flips")
                }
                1 => {
                    let at = r.below(len as u64) as usize;
                    s.truncate(at);
                    format!("cut at {at}")
                }
                2 => {
                    let at = r.below(len as u64) as usize;
                    let n = (1 + r.below(64) as usize).min(len - at);
                    s[at..at + n].fill(0);
                    format!("{n} zeros at {at}")
                }
                3 => {
                    let at = r.below(len as u64) as usize;
                    let n = (1 + r.below(256) as usize).min(len - at);
                    r.fill(&mut s[at..at + n]);
                    format!("{n} random bytes at {at}")
                }
                _ => {
                    let at = r.below(len as u64) as usize;
                    let n = (1 + r.below(512) as usize).min(len - at);
                    s.drain(at..at + n);
                    format!("{n} bytes removed at {at}")
                }
            };
            let threads = [2, 4, 16][r.below(3) as usize];
            let chunk = [512, 1024, 4096, 16 << 10][r.below(4) as usize];
            let expected = match r.below(3) {
                0 => None,
                1 => Some(len as u64 * 3),
                _ => Some(1 + r.below(len as u64 / 4 + 1)),
            };
            let label = format!("{name} #{k}: {what}, {threads} threads, chunk {chunk}, expected {expected:?}");
            check_case(&label, s, threads, chunk, expected);
            cases += 1;
        }
    }
    assert!(cases >= 3000, "only {cases} cases");
}

#[test]
fn trailing_bytes_are_ignored() {
    let mut r = Rng::new(77);
    for (i, &(kind, n)) in [(Kind::Text, 30_000), (Kind::Skewed, 400_000), (Kind::Text, 2 << 20), (Kind::Random, 200_000)]
        .iter()
        .enumerate()
    {
        let data = make_data(kind, n, 500 + i as u64);
        let stream = deflate(&data, 6);
        let used = stream.len() as u64;
        let tails: Vec<(&str, Vec<u8>)> = vec![
            ("one byte", vec![0x5a]),
            ("zeros", vec![0; 5000]),
            ("random 3x", {
                let mut t = vec![0; stream.len() * 3];
                r.fill(&mut t);
                t
            }),
            ("ones", vec![0xff; 20_000]),
            ("the stream again", stream.clone()),
        ];
        for (tname, tail) in tails {
            let mut input = stream.clone();
            input.extend_from_slice(&tail);
            let name = format!("{kind:?} {n} + {tname}");
            let input = Arc::new(input);
            let (i2, d2, label) = (Arc::clone(&input), data.clone(), name.clone());
            with_timeout(120, &label, move || {
                check_ok(&format!("{name} serial"), &serial(&i2), &d2, used);
                for chunk in [1024, 16 << 10, 0] {
                    for threads in [3, 16] {
                        let got = parallel(&i2, threads, chunk, Some(d2.len() as u64));
                        check_ok(&format!("{name} chunk {chunk} threads {threads}"), &got, &d2, used);
                        let got = parallel(&i2, threads, chunk, None);
                        check_ok(&format!("{name} chunk {chunk} threads {threads} no hint"), &got, &d2, used);
                    }
                }
            });
        }
    }
}

#[test]
fn empty_and_tiny_inputs() {
    for input in [&[][..], &[0x00][..], &[0x01][..], &[0x03][..], &[0x05, 0x00][..], &[0x07][..]] {
        let name = format!("{input:02x?}");
        check_case(&name, input.to_vec(), 4, 1, None);
        check_case(&format!("{name} default"), input.to_vec(), 0, 0, None);
    }
    // An empty fixed block: valid, no output, two bytes used.
    let got = serial(&[0x03, 0x00, 0xaa]);
    check_ok("empty fixed block", &got, &[], 2);
}

/// Stored blocks giving `prefix` bytes, then a final fixed block with one match of
/// length 3 at `dist`.
fn stored_then_match(prefix: usize, dist: u32) -> Vec<u8> {
    let mut r = Rng::new(prefix as u64);
    let mut w = BitWriter::new();
    let mut left = prefix;
    while left > 0 {
        let n = left.min(700);
        w.put(0, 1);
        w.put(0, 2);
        w.align();
        w.put(n as u32, 16);
        w.put(!(n as u32) & 0xffff, 16);
        for _ in 0..n {
            w.put(r.below(256) as u32, 8);
        }
        left -= n;
    }
    w.put(1, 1);
    w.put(1, 2);
    w.code(1, 7); // length 3
    assert!((24577..=32768).contains(&dist));
    w.code(29, 5);
    w.put(dist - 24577, 13);
    w.code(0, 7); // end of block
    w.finish()
}

#[test]
fn distance_before_the_start_is_an_error() {
    for prefix in [0, 1000, 20_000, 25_000, 29_999, 30_000, 40_000] {
        let stream = stored_then_match(prefix, 30_000);
        for chunk in [512, 1024, 4096] {
            let name = format!("prefix {prefix} chunk {chunk}");
            check_case(&name, stream.clone(), 8, chunk, None);
            let ok = serial(&stream).is_ok();
            assert_eq!(ok, prefix >= 30_000, "{name}");
        }
    }
}

#[test]
fn cancel_before_start() {
    let data = make_data(Kind::Text, 4 << 20, 3);
    let stream = deflate(&data, 6);
    let cancel = AtomicBool::new(true);
    let mut calls = 0;
    let r = inflate_serial(&stream, &cancel, &mut |_: &[u8]| {
        calls += 1;
        Ok(())
    });
    assert!(matches!(r, Err(Error::Cancelled)), "serial: {r:?}");
    let opts = Options { threads: 8, chunk_size: 64 << 10, expected_output: None };
    let r = inflate(&stream, &opts, &cancel, &mut |_: &[u8]| {
        calls += 1;
        Ok(())
    });
    assert!(matches!(r, Err(Error::Cancelled)), "parallel: {r:?}");
    assert_eq!(calls, 0);
}

#[test]
fn cancel_mid_stream() {
    let data = make_data(Kind::Text, 32 << 20, 4);
    let stream = Arc::new(deflate(&data, 6));
    let total = data.len();
    for (name, threads) in [("serial", 0usize), ("parallel 4", 4), ("parallel 16", 16)] {
        let s = Arc::clone(&stream);
        let (r, got) = with_timeout(60, name, move || {
            let cancel = AtomicBool::new(false);
            let mut got = 0usize;
            let mut sink = |b: &[u8]| {
                got += b.len();
                cancel.store(true, Ordering::Relaxed);
                Ok(())
            };
            let r = if threads == 0 {
                inflate_serial(&s, &cancel, &mut sink)
            } else {
                let opts = Options { threads, chunk_size: 64 << 10, expected_output: Some(total as u64) };
                inflate(&s, &opts, &cancel, &mut sink)
            };
            (r.map(|_| ()), got)
        });
        assert!(matches!(r, Err(Error::Cancelled)), "{name}: {r:?}");
        assert!(got < total, "{name}: everything was written ({got})");
    }
}

#[test]
fn cancel_from_another_thread() {
    let data = make_data(Kind::Skewed, 64 << 20, 5);
    let stream = Arc::new(deflate(&data, 6));
    let total = data.len();
    let r = with_timeout(60, "cancel from another thread", move || {
        let cancel = Arc::new(AtomicBool::new(false));
        let written = Arc::new(AtomicUsize::new(0));
        let (c2, w2) = (Arc::clone(&cancel), Arc::clone(&written));
        let t = std::thread::spawn(move || {
            while w2.load(Ordering::Relaxed) == 0 {
                std::thread::yield_now();
            }
            c2.store(true, Ordering::Relaxed);
        });
        let opts = Options { threads: 8, chunk_size: 32 << 10, expected_output: None };
        let r = inflate(&stream, &opts, &cancel, &mut |b: &[u8]| {
            written.fetch_add(b.len(), Ordering::Relaxed);
            // Slow sink so the decode cannot finish before the flag is seen.
            std::thread::sleep(std::time::Duration::from_micros(200));
            Ok(())
        });
        let _ = t.join();
        (r.map(|_| ()), written.load(Ordering::Relaxed))
    });
    assert!(matches!(r.0, Err(Error::Cancelled)), "{:?}", r.0);
    assert!(r.1 < total);
}

#[test]
fn sink_errors_propagate() {
    let data = make_data(Kind::Text, 16 << 20, 6);
    let stream = Arc::new(deflate(&data, 6));
    for (name, threads) in [("serial", 0usize), ("parallel 2", 2), ("parallel 16", 16)] {
        for fail_at in [1usize, 3, 10] {
            let s = Arc::clone(&stream);
            let label = format!("{name} fail at call {fail_at}");
            let r = with_timeout(60, &label, move || {
                let cancel = AtomicBool::new(false);
                let mut calls = 0;
                let mut sink = |_: &[u8]| {
                    calls += 1;
                    if calls == fail_at { Err(io::Error::other("disk full")) } else { Ok(()) }
                };
                let r = if threads == 0 {
                    inflate_serial(&s, &cancel, &mut sink)
                } else {
                    let opts = Options { threads, chunk_size: 64 << 10, expected_output: None };
                    inflate(&s, &opts, &cancel, &mut sink)
                };
                (r.map(|_| ()), calls)
            });
            match r.0 {
                Err(Error::Sink(e)) => assert_eq!(e.to_string(), "disk full", "{label}"),
                other => panic!("{label}: {other:?}"),
            }
            assert_eq!(r.1, fail_at, "{label}: the sink was called again after failing");
        }
    }
}

#[test]
fn concurrent_calls() {
    let mut handles = Vec::new();
    for i in 0..6u64 {
        handles.push(std::thread::spawn(move || {
            let kind = KINDS[i as usize % KINDS.len()];
            let data = make_data(kind, (3 << 20) + i as usize * 100_000, 40 + i);
            let stream = deflate(&data, 6);
            let used = stream.len() as u64;
            for _ in 0..3 {
                let got = parallel(&stream, 4, 32 << 10, Some(data.len() as u64));
                check_ok(&format!("thread {i} {kind:?}"), &got, &data, used);
            }
        }));
    }
    for h in handles {
        h.join().expect("a concurrent decode failed");
    }
}

#[test]
fn sink_runs_on_the_calling_thread() {
    let data = make_data(Kind::Skewed, 8 << 20, 8);
    let stream = deflate(&data, 6);
    let me = std::thread::current().id();
    let cancel = AtomicBool::new(false);
    let opts = Options { threads: 8, chunk_size: 16 << 10, expected_output: None };
    let mut out = Vec::new();
    let s = inflate(&stream, &opts, &cancel, &mut |b: &[u8]| {
        assert_eq!(std::thread::current().id(), me);
        out.extend_from_slice(b);
        Ok(())
    })
    .expect("decode");
    assert_eq!(s.output_len, data.len() as u64);
    assert!(out == data);
}
