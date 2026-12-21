use std::io::{self, Cursor, Read};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vaultzip_io_pipeline::*;

#[derive(Default)]
struct Rec {
    cancel: AtomicBool,
    events: Mutex<Vec<Telemetry>>,
}
impl Observer for Rec {
    fn cancelled(&self) -> bool { self.cancel.load(Ordering::SeqCst) }
    fn telemetry(&self, t: Telemetry) { self.events.lock().unwrap().push(t); }
}

fn cfg(threads: usize, depth: usize, chunk: usize) -> PipelineConfig {
    PipelineConfig { threads, chunk_size: chunk, queue_depth: depth, job: "t".into() }
}

fn rnd(mut x: u64) -> u64 {
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

#[test]
fn default_config_is_sane() {
    let c = PipelineConfig::default();
    assert!(c.threads >= 1);
    assert_eq!(c.chunk_size, 4 * 1024 * 1024);
    assert_eq!(c.queue_depth, c.threads * 2);
}

#[test]
fn ordering_preserved_with_random_sleeps() {
    let mut seen = Vec::new();
    let stats = map_ordered(
        0..200u64,
        &cfg(8, 16, 0),
        &NullObserver,
        |i, v| {
            std::thread::sleep(Duration::from_micros(rnd(i + 1) % 3000));
            Ok(v * 2)
        },
        |v, t| {
            assert_eq!(v, t.index * 2);
            assert!(t.thread < 8);
            seen.push(t.index);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(seen, (0..200).collect::<Vec<_>>());
    assert_eq!(stats.items, 200);
    assert_eq!(stats.threads, 8);
    assert!(stats.max_queue <= 16 && stats.max_queue >= 1);
}

#[test]
fn zero_config_values_resolve_at_run_time() {
    let stats = map_ordered(0..50u32, &cfg(0, 0, 0), &NullObserver, |_, v| Ok(v), |_, _| Ok(())).unwrap();
    assert_eq!(stats.threads, cores());
    assert!(stats.max_queue <= cores() * 2);
}

#[test]
fn in_flight_never_exceeds_queue_depth_even_with_slow_head() {
    let inflight = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let depth = 6;
    let stats = map_ordered(
        0..120u64,
        &cfg(8, depth, 0),
        &NullObserver,
        |i, v| {
            let n = inflight.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(n, Ordering::SeqCst);
            // Item 0 is slow: everything behind it piles up in the reorder buffer.
            std::thread::sleep(Duration::from_millis(if i == 0 { 150 } else { 1 }));
            Ok(v)
        },
        |_, _| {
            inflight.fetch_sub(1, Ordering::SeqCst);
            Ok(())
        },
    )
    .unwrap();
    assert!(peak.load(Ordering::SeqCst) <= depth, "peak {}", peak.load(Ordering::SeqCst));
    assert!(stats.max_queue <= depth);
    assert_eq!(stats.items, 120);
}

#[test]
fn queue_depth_one_still_works() {
    let mut n = 0;
    map_ordered(0..20u8, &cfg(4, 1, 0), &NullObserver, |_, v| Ok(v), |_, _| { n += 1; Ok(()) }).unwrap();
    assert_eq!(n, 20);
}

#[test]
fn cancellation_mid_run_returns_quickly() {
    let obs = Rec::default();
    let t0 = Instant::now();
    let mut sunk = 0;
    let r = map_ordered(
        0..1_000_000u64,
        &cfg(4, 8, 0),
        &obs,
        |_, v| {
            std::thread::sleep(Duration::from_millis(2));
            Ok(v)
        },
        |_, _| {
            sunk += 1;
            if sunk == 10 {
                obs.cancel.store(true, Ordering::SeqCst);
            }
            Ok(())
        },
    );
    assert!(matches!(r, Err(PipelineError::Cancelled)), "{r:?}");
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert!(sunk < 100);
}

#[test]
fn cancelled_before_start() {
    let obs = Rec::default();
    obs.cancel.store(true, Ordering::SeqCst);
    let r = run_ordered(Cursor::new(vec![1u8; 100]), &cfg(2, 4, 10), &obs, |_, c| Ok(c), |_, _| Ok(()));
    assert!(matches!(r, Err(PipelineError::Cancelled)));
}

#[test]
fn cancellation_while_reader_blocks_on_backpressure() {
    // Endless reader; the sink never finishes quickly, cancel arrives from another thread.
    struct Endless;
    impl Read for Endless {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> { b.fill(7); Ok(b.len()) }
    }
    let obs = Rec::default();
    let t0 = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            obs.cancel.store(true, Ordering::SeqCst);
        });
        let r = run_ordered(Endless, &cfg(2, 2, 1024), &obs, |_, c| Ok(c.len()), |_, _| { std::thread::sleep(Duration::from_millis(5)); Ok(()) });
        assert!(matches!(r, Err(PipelineError::Cancelled)));
    });
    assert!(t0.elapsed() < Duration::from_secs(2));
}

#[test]
fn work_error_reports_failing_index() {
    for k in [0u64, 7, 50] {
        let mut sunk = Vec::new();
        let r = map_ordered(
            0..100u64,
            &cfg(8, 16, 0),
            &NullObserver,
            |i, v| {
                std::thread::sleep(Duration::from_micros(rnd(i + 3) % 500));
                if i >= k && i % 5 == k % 5 { Err(format!("bad {i}")) } else { Ok(v) }
            },
            |v, _| { sunk.push(v); Ok(()) },
        );
        match r {
            Err(PipelineError::Work { index, msg }) => {
                assert_eq!(index, k);
                assert_eq!(msg, format!("bad {k}"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(sunk, (0..k).collect::<Vec<_>>());
    }
}

#[test]
fn sink_error_stops_everything() {
    let mut n = 0;
    let r = map_ordered(0..1000u64, &cfg(4, 8, 0), &NullObserver, |_, v| Ok(v), |_, _| {
        n += 1;
        if n == 5 { Err("disk full".into()) } else { Ok(()) }
    });
    match r {
        Err(PipelineError::Sink(m)) => assert_eq!(m, "disk full"),
        other => panic!("{other:?}"),
    }
    assert_eq!(n, 5);
}

#[test]
fn panic_in_work_becomes_error() {
    let r = map_ordered(0..40u64, &cfg(4, 8, 0), &NullObserver, |i, v| {
        if i == 13 { panic!("boom {}", i); }
        Ok(v)
    }, |_, _| Ok(()));
    match r {
        Err(PipelineError::Work { index, msg }) => {
            assert_eq!(index, 13);
            assert!(msg.starts_with("panicked: ") && msg.contains("boom 13"), "{msg}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn panic_in_every_worker_does_not_hang() {
    let r = map_ordered(0..100u64, &cfg(4, 8, 0), &NullObserver, |_, _| -> Result<u8, String> { panic!("x") }, |_, _| Ok(()));
    assert!(matches!(r, Err(PipelineError::Work { index: 0, .. })));
}

#[test]
fn panic_in_input_iterator_is_an_io_error() {
    let it = (0..10u32).map(|i| if i == 4 { panic!("iter") } else { i });
    let mut n = 0;
    let r = map_ordered(it, &cfg(2, 4, 0), &NullObserver, |_, v| Ok(v), |_, _| { n += 1; Ok(()) });
    assert!(matches!(r, Err(PipelineError::Io(_))), "{r:?}");
    assert_eq!(n, 4);
}

#[test]
fn panic_in_sink_does_not_deadlock() {
    let r = std::panic::catch_unwind(|| {
        let _ = map_ordered(0..100u64, &cfg(2, 2, 0), &NullObserver, |_, v| Ok(v), |_, _| -> Result<(), String> { panic!("sink") });
    });
    assert!(r.is_err());
}

#[test]
fn empty_input() {
    let stats = run_ordered(io::empty(), &cfg(4, 8, 1024), &NullObserver, |_, c| Ok(c), |_, _| panic!("no items")).unwrap();
    assert_eq!(stats.items, 0);
    assert_eq!(stats.bytes_in, 0);
    let stats = map_ordered(Vec::<u8>::new(), &cfg(4, 8, 0), &NullObserver, |_, c| Ok(c), |_, _| panic!("no items")).unwrap();
    assert_eq!(stats.items, 0);
}

fn pattern(n: usize) -> Vec<u8> { (0..n).map(|i| (i.wrapping_mul(31) ^ (i >> 8)) as u8).collect() }

#[test]
fn chunk_boundaries_exact() {
    let mib = 1024 * 1024;
    let data = pattern(10 * mib + 123);
    let mut out = Vec::new();
    let mut sizes = Vec::new();
    let stats = run_ordered(Cursor::new(data.clone()), &cfg(4, 8, mib), &NullObserver, |_, c| Ok(c), |c, t| {
        sizes.push((t.index, c.len()));
        out.extend_from_slice(&c);
        Ok(())
    })
    .unwrap();
    assert_eq!(out, data);
    assert_eq!(stats.items, 11);
    assert_eq!(stats.bytes_in, data.len() as u64);
    assert!(sizes.iter().take(10).all(|&(_, l)| l == mib));
    assert_eq!(sizes[10], (10, 123));
}

#[test]
fn exact_multiple_has_no_empty_tail() {
    let data = pattern(4096);
    let mut sizes = Vec::new();
    run_ordered(Cursor::new(data), &cfg(2, 4, 1024), &NullObserver, |_, c| Ok(c.len()), |l, _| { sizes.push(l); Ok(()) }).unwrap();
    assert_eq!(sizes, vec![1024; 4]);
}

struct Dribble { data: Vec<u8>, pos: usize, n: u64, interrupt: bool }
impl Read for Dribble {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.n += 1;
        if self.interrupt && self.n.is_multiple_of(7) { return Err(io::Error::from(io::ErrorKind::Interrupted)); }
        let take = ((rnd(self.n) % 97) as usize + 1).min(buf.len()).min(self.data.len() - self.pos);
        buf[..take].copy_from_slice(&self.data[self.pos..self.pos + take]);
        self.pos += take;
        Ok(take)
    }
}

#[test]
fn short_reads_and_interrupts_do_not_end_input() {
    let data = pattern(100_000 + 17);
    let mut sizes = Vec::new();
    let mut out = Vec::new();
    run_ordered(Dribble { data: data.clone(), pos: 0, n: 0, interrupt: true }, &cfg(3, 6, 10_000), &NullObserver, |_, c| Ok(c), |c, _| {
        sizes.push(c.len());
        out.extend_from_slice(&c);
        Ok(())
    })
    .unwrap();
    assert_eq!(out, data);
    assert_eq!(&sizes[..10], &[10_000; 10]);
    assert_eq!(sizes[10], 100_017 - 100_000);
}

#[test]
fn read_error_surfaces_after_earlier_chunks() {
    struct Bad(usize);
    impl Read for Bad {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            if self.0 >= 3000 { return Err(io::Error::other("disk gone")); }
            let n = b.len().min(1000);
            b[..n].fill(1);
            self.0 += n;
            Ok(n)
        }
    }
    let mut n = 0;
    let r = run_ordered(Bad(0), &cfg(2, 4, 1000), &NullObserver, |_, c| Ok(c), |_, _| { n += 1; Ok(()) });
    match r {
        Err(PipelineError::Io(e)) => assert!(e.to_string().contains("disk gone")),
        other => panic!("{other:?}"),
    }
    assert_eq!(n, 3);
}

#[test]
fn thread_slot_matches_timing_and_is_zero_outside() {
    assert_eq!(thread_slot(), 0);
    let mut ok = true;
    map_ordered(0..100u64, &cfg(4, 8, 0), &NullObserver, |_, _| Ok(thread_slot()), |slot, t| {
        ok &= slot == t.thread && t.thread < 4;
        Ok(())
    })
    .unwrap();
    assert!(ok);
    assert_eq!(thread_slot(), 0);
}

#[test]
fn timing_fields_are_populated() {
    let mut micros = 0;
    let mut qmax = 0;
    let stats = map_ordered(0..8u64, &cfg(2, 4, 0), &NullObserver, |_, _| { std::thread::sleep(Duration::from_millis(5)); Ok(()) }, |_, t| {
        micros += t.micros;
        qmax = qmax.max(t.queue);
        Ok(())
    })
    .unwrap();
    assert!(micros >= 8 * 4000);
    assert!((1..=4).contains(&qmax));
    assert!(stats.busy_micros >= 8 * 4000);
    assert!(stats.wall_micros > 0);
}

#[test]
fn throughput_telemetry_is_emitted_and_rate_limited() {
    let obs = Rec::default();
    let data = pattern(60_000);
    run_ordered(Cursor::new(data), &cfg(2, 4, 1000), &obs, |_, c| { std::thread::sleep(Duration::from_millis(12)); Ok(c) }, |_, _| Ok(())).unwrap();
    let ev = obs.events.lock().unwrap();
    let tp: Vec<_> = ev.iter().filter_map(|e| match e {
        Telemetry::Throughput { job, bytes, ts_ms, .. } => { assert_eq!(job, "t"); Some((*ts_ms, *bytes)) }
        _ => None,
    }).collect();
    assert!(tp.len() >= 2, "{tp:?}");
    // 60 chunks * 12ms / 2 threads = ~360ms: one periodic sample plus the final one, never more than ~4/s.
    assert!(tp.len() <= 12, "{tp:?}");
    assert_eq!(tp.last().unwrap().1, 60_000);
    assert!(tp.windows(2).all(|w| w[0].1 <= w[1].1));
    // Pipeline itself emits nothing but throughput.
    assert!(ev.iter().all(|e| matches!(e, Telemetry::Throughput { .. })));
}

#[test]
fn throughput_emitted_even_for_tiny_jobs_and_map() {
    let obs = Rec::default();
    map_ordered(0..3u8, &cfg(1, 2, 0), &obs, |_, v| Ok(v), |_, _| Ok(())).unwrap();
    let ev = obs.events.lock().unwrap();
    // One final sample (a second periodic one is possible only if the machine stalls for 250 ms).
    assert!(!ev.is_empty() && ev.len() <= 2);
    assert!(ev.iter().all(|e| matches!(e, Telemetry::Throughput { bytes: 0, .. })));
}

#[test]
fn telemetry_jsonl_shape_for_each_variant() {
    use serde_json::Value;
    let all = vec![
        (Telemetry::JobStart { job: "j".into(), ts_ms: 1, threads: 2, chunk_size: 3, detail: "d".into() }, "job_start", vec!["job", "ts_ms", "threads", "chunk_size", "detail"]),
        (Telemetry::Chunk { job: "j".into(), ts_ms: 1, stream: 0, index: 1, thread: 2, raw: 3, packed: 4, micros: 5, codec: "zstd".into(), level: 3, queue: 6 }, "chunk", vec!["job", "ts_ms", "stream", "index", "thread", "raw", "packed", "micros", "codec", "level", "queue"]),
        (Telemetry::File { job: "j".into(), ts_ms: 1, path: "a\\b".into(), raw: 1, packed: 2, micros: 3, thread: 0 }, "file", vec!["job", "ts_ms", "path", "raw", "packed", "micros", "thread"]),
        (Telemetry::Throughput { job: "j".into(), ts_ms: 1, bytes: 2, mb_per_s: 1.5, busy_threads: 1, queue: 2 }, "throughput", vec!["job", "ts_ms", "bytes", "mb_per_s", "busy_threads", "queue"]),
        (Telemetry::Kdf { job: "j".into(), ts_ms: 1, algorithm: "argon2id".into(), m_cost_kib: 65536, t_cost: 3, p_cost: 4, millis: 80 }, "kdf", vec!["job", "ts_ms", "algorithm", "m_cost_kib", "t_cost", "p_cost", "millis"]),
        (Telemetry::JobEnd { job: "j".into(), ts_ms: 1, bytes_in: 2, bytes_out: 1, millis: 5, ok: true }, "job_end", vec!["job", "ts_ms", "bytes_in", "bytes_out", "millis", "ok"]),
        (Telemetry::Note { job: "j".into(), ts_ms: 1, level: "warn".into(), msg: "hi \"there\"\n".into() }, "note", vec!["job", "ts_ms", "level", "msg"]),
    ];
    for (t, ev, keys) in all {
        let line = t.to_jsonl();
        assert!(!line.contains('\n'), "{line}");
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["ev"], ev);
        let obj = v.as_object().unwrap();
        assert_eq!(obj.len(), keys.len() + 1, "{line}");
        for k in keys { assert!(obj.contains_key(k), "{ev} missing {k}"); }
    }
    assert!(Telemetry::Note { job: "j".into(), ts_ms: 1, level: "info".into(), msg: "m".into() }.to_jsonl().starts_with("{\"ev\":\"note\""));
}

#[test]
fn error_display_strings() {
    assert_eq!(PipelineError::Cancelled.to_string(), "Cancelled");
    assert_eq!(PipelineError::Work { index: 3, msg: "x".into() }.to_string(), "chunk 3: x");
    assert_eq!(PipelineError::Sink("s".into()).to_string(), "s");
}

#[test]
fn many_small_runs_do_not_leak_or_hang() {
    for i in 0..60u64 {
        let n = (i % 13) as usize;
        let mut c = 0;
        map_ordered(0..n, &cfg(3, 5, 0), &NullObserver, |_, v| Ok(v), |_, _| { c += 1; Ok(()) }).unwrap();
        assert_eq!(c, n);
    }
}
