//! VaultZip I/O pipeline: read input in chunks, process chunks on every core with bounded memory,
//! and hand results back strictly in order, with per-chunk latency/throughput telemetry.
#![deny(unsafe_code)]

use serde::Serialize;
use std::fmt;
use std::io::Read;
use std::cell::Cell;
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// One telemetry record. Serialized as one JSON object per line (JSONL), tagged by `ev`.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum Telemetry {
    JobStart { job: String, ts_ms: u64, threads: usize, chunk_size: usize, detail: String },
    /// One chunk/frame finished by a worker.
    Chunk { job: String, ts_ms: u64, stream: u64, index: u64, thread: usize, raw: u64, packed: u64, micros: u64, codec: String, level: i32, queue: usize },
    /// One whole file finished (legacy formats report per file, not per chunk).
    File { job: String, ts_ms: u64, path: String, raw: u64, packed: u64, micros: u64, thread: usize },
    /// Rolling throughput sample (at most ~4 per second).
    Throughput { job: String, ts_ms: u64, bytes: u64, mb_per_s: f64, busy_threads: usize, queue: usize },
    /// Key derivation timing (no secrets, only parameters).
    Kdf { job: String, ts_ms: u64, algorithm: String, m_cost_kib: u32, t_cost: u32, p_cost: u32, millis: u64 },
    JobEnd { job: String, ts_ms: u64, bytes_in: u64, bytes_out: u64, millis: u64, ok: bool },
    /// Free-form note; `level` is "info", "warn" or "error".
    Note { job: String, ts_ms: u64, level: String, msg: String },
}

impl Telemetry {
    /// One line of JSON, no trailing newline.
    pub fn to_jsonl(&self) -> String { serde_json::to_string(self).unwrap_or_default() }
}

/// Unix time in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// How the caller follows and controls a job. Every method has a no-op default.
pub trait Observer: Sync {
    /// Uncompressed bytes processed (read while packing, written while unpacking).
    fn bytes(&self, _n: u64) {}
    /// One file fully finished.
    fn file_done(&self) {}
    /// A file was written to disk (lets the caller mark downloads, index, etc.).
    fn file_written(&self, _path: &Path) {}
    /// Polled often; return true to stop as soon as possible.
    fn cancelled(&self) -> bool { false }
    /// A telemetry record.
    fn telemetry(&self, _t: Telemetry) {}
}

/// Observer that ignores everything.
pub struct NullObserver;
impl Observer for NullObserver {}

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    /// Worker threads; 0 = one per logical core.
    pub threads: usize,
    /// Bytes per chunk for `run_ordered`. Default 4 MiB.
    pub chunk_size: usize,
    /// Most chunks in flight (read but not yet handed to the sink). Default threads * 2.
    /// Bounds memory to about chunk_size * queue_depth * 2.
    pub queue_depth: usize,
    /// Name used in telemetry records.
    pub job: String,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        let threads = cores();
        PipelineConfig { threads, chunk_size: DEFAULT_CHUNK_SIZE, queue_depth: threads * 2, job: "job".to_string() }
    }
}

/// Default chunk size for `run_ordered` (4 MiB).
pub const DEFAULT_CHUNK_SIZE: usize = 4 * 1024 * 1024;

/// Timing for one processed item, given to the sink with its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkTiming {
    pub index: u64,
    /// Small stable worker number, 0..threads.
    pub thread: usize,
    /// Time spent inside `work`.
    pub micros: u64,
    /// Items in flight when this one finished.
    pub queue: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PipelineStats {
    pub items: u64,
    pub bytes_in: u64,
    pub busy_micros: u64,
    pub wall_micros: u64,
    pub max_queue: usize,
    pub threads: usize,
}

/// Read `reader` in `cfg.chunk_size` chunks, run `work(index, chunk)` on worker threads, and call
/// `sink(result, timing)` on the calling thread in index order. Stops early (returning
/// `PipelineError::Cancelled`) when `obs.cancelled()`. Emits `Throughput` telemetry through `obs`.
///
/// Chunks are filled completely (a short read is not the end of input; only a 0-byte read is), so
/// every chunk but the last is exactly `chunk_size` bytes. `obs.bytes()` is not called here: the
/// caller knows what "processed" means and reports it from `work` or `sink`.
pub fn run_ordered<R, T, W, S>(reader: R, cfg: &PipelineConfig, obs: &dyn Observer, work: W, sink: S) -> Result<PipelineStats, PipelineError>
where
    R: Read + Send,
    T: Send,
    W: Fn(u64, Vec<u8>) -> Result<T, String> + Sync,
    S: FnMut(T, ChunkTiming) -> Result<(), String>,
{
    let chunk = if cfg.chunk_size == 0 { DEFAULT_CHUNK_SIZE } else { cfg.chunk_size };
    let chunks = ChunkReader { reader, chunk, done: false };
    core(chunks, |c: &Vec<u8>| c.len() as u64, cfg, obs, work, sink)
}

/// Same as `run_ordered`, but over ready-made items (e.g. many small files). `work(index, item)`
/// runs in parallel; `sink` sees results in input order. At most `cfg.queue_depth` items are in
/// flight, so a huge iterator never sits in memory at once.
pub fn map_ordered<I, T, U, W, S>(items: I, cfg: &PipelineConfig, obs: &dyn Observer, work: W, sink: S) -> Result<PipelineStats, PipelineError>
where
    I: IntoIterator<Item = T>,
    I::IntoIter: Send,
    T: Send,
    U: Send,
    W: Fn(u64, T) -> Result<U, String> + Sync,
    S: FnMut(U, ChunkTiming) -> Result<(), String>,
{
    core(items.into_iter().map(Ok::<T, std::io::Error>), |_: &T| 0, cfg, obs, work, sink)
}

thread_local! {
    static THREAD_SLOT: Cell<usize> = const { Cell::new(0) };
}

/// Worker number of the current pipeline thread (0 outside a pipeline).
pub fn thread_slot() -> usize { THREAD_SLOT.with(|c| c.get()) }

/// Iterator of full-size chunks; yields one `Err` on a read error, then ends.
struct ChunkReader<R> {
    reader: R,
    chunk: usize,
    done: bool,
}

impl<R: Read> Iterator for ChunkReader<R> {
    type Item = Result<Vec<u8>, std::io::Error>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let mut buf = Vec::with_capacity(self.chunk);
        // read_to_end on a Take retries on Interrupted and keeps going through short reads.
        match (&mut self.reader).take(self.chunk as u64).read_to_end(&mut buf) {
            Ok(0) => {
                self.done = true;
                None
            }
            Ok(n) => {
                if n < self.chunk {
                    self.done = true; // Take only stops early at end of input
                }
                Some(Ok(buf))
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}

const POLL: Duration = Duration::from_millis(20);
const EMIT_EVERY: Duration = Duration::from_millis(250);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

/// State shared by the feeder, the workers and the sink thread.
struct Shared {
    stop: AtomicBool,
    /// Items read but not yet sunk.
    inflight: AtomicUsize,
    max_inflight: AtomicUsize,
    busy: AtomicUsize,
    /// Items the feeder has handed out (for the panic path).
    fed: AtomicU64,
    gate: Mutex<()>,
    cv: Condvar,
}

impl Shared {
    /// Wait for a free in-flight slot. False when the run is stopping or cancelled.
    fn acquire(&self, depth: usize, obs: &dyn Observer) -> bool {
        let mut g = lock(&self.gate);
        loop {
            if self.stop.load(Ordering::Acquire) || obs.cancelled() {
                return false;
            }
            if self.inflight.load(Ordering::Acquire) < depth {
                let n = self.inflight.fetch_add(1, Ordering::AcqRel) + 1;
                self.max_inflight.fetch_max(n, Ordering::Relaxed);
                return true;
            }
            g = self.cv.wait_timeout(g, POLL).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn release(&self) {
        self.inflight.fetch_sub(1, Ordering::AcqRel);
        let _g = lock(&self.gate);
        self.cv.notify_one();
    }
}

/// Sets `stop` when dropped, so even a panicking sink cannot leave the feeder waiting forever.
struct StopGuard<'a>(&'a Shared);
impl Drop for StopGuard<'_> {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Release);
        let _g = lock(&self.0.gate);
        self.0.cv.notify_all();
    }
}

enum Msg<U> {
    Done { index: u64, size: u64, res: Result<U, String>, micros: u64, thread: usize, queue: usize },
    End { total: u64, err: Option<std::io::Error> },
}

/// A finished item waiting for its turn: size, result, micros, thread, queue.
type Pending<U> = (u64, Result<U, String>, u64, usize, usize);

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

fn core<I, T, U, W, S>(iter: I, size_of: fn(&T) -> u64, cfg: &PipelineConfig, obs: &dyn Observer, work: W, mut sink: S) -> Result<PipelineStats, PipelineError>
where
    I: Iterator<Item = Result<T, std::io::Error>> + Send,
    T: Send,
    U: Send,
    W: Fn(u64, T) -> Result<U, String> + Sync,
    S: FnMut(U, ChunkTiming) -> Result<(), String>,
{
    let threads = if cfg.threads == 0 { cores() } else { cfg.threads }.max(1);
    let depth = if cfg.queue_depth == 0 { threads * 2 } else { cfg.queue_depth }.max(1);
    let started = Instant::now();
    let shared = Shared {
        stop: AtomicBool::new(false),
        inflight: AtomicUsize::new(0),
        max_inflight: AtomicUsize::new(0),
        busy: AtomicUsize::new(0),
        fed: AtomicU64::new(0),
        gate: Mutex::new(()),
        cv: Condvar::new(),
    };
    let mut stats = PipelineStats { threads, ..PipelineStats::default() };
    let emit = |bytes: u64, mbps: f64| {
        obs.telemetry(Telemetry::Throughput {
            job: cfg.job.clone(),
            ts_ms: now_ms(),
            bytes,
            mb_per_s: mbps,
            busy_threads: shared.busy.load(Ordering::Relaxed),
            queue: shared.inflight.load(Ordering::Relaxed),
        });
    };

    let (work_tx, work_rx) = mpsc::channel::<(u64, u64, T)>();
    let work_rx = Mutex::new(work_rx);
    let work_rx = &work_rx;
    let outcome: Result<(), PipelineError> = std::thread::scope(|s| {
        let shared = &shared;
        let work = &work;
        let _stop = StopGuard(shared);
        let (res_tx, res_rx) = mpsc::channel::<Msg<U>>();

        // Feeder: reads input, one in-flight slot per item.
        let feed_tx = res_tx.clone();
        s.spawn(move || {
            let mut iter = iter;
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                let mut index = 0u64;
                loop {
                    if !shared.acquire(depth, obs) {
                        return None;
                    }
                    match iter.next() {
                        None => {
                            shared.release();
                            return None;
                        }
                        Some(Err(e)) => {
                            shared.release();
                            return Some(e);
                        }
                        Some(Ok(item)) => {
                            let size = size_of(&item);
                            if work_tx.send((index, size, item)).is_err() {
                                return None;
                            }
                            index += 1;
                            shared.fed.store(index, Ordering::Release);
                        }
                    }
                }
            }));
            let err = match outcome {
                Ok(e) => e,
                Err(p) => Some(std::io::Error::other(format!("input panicked: {}", panic_text(&*p)))),
            };
            drop(work_tx);
            let _ = feed_tx.send(Msg::End { total: shared.fed.load(Ordering::Acquire), err });
        });

        // Workers.
        for slot in 0..threads {
            let tx = res_tx.clone();
            s.spawn(move || {
                THREAD_SLOT.with(|c| c.set(slot));
                loop {
                    let next = lock(work_rx).recv();
                    let Ok((index, size, item)) = next else { break };
                    if shared.stop.load(Ordering::Acquire) {
                        continue; // drain without working
                    }
                    shared.busy.fetch_add(1, Ordering::Relaxed);
                    let t0 = Instant::now();
                    let r = catch_unwind(AssertUnwindSafe(|| work(index, item)));
                    let micros = t0.elapsed().as_micros() as u64;
                    shared.busy.fetch_sub(1, Ordering::Relaxed);
                    let res = match r {
                        Ok(r) => r,
                        Err(p) => Err(format!("panicked: {}", panic_text(&*p))),
                    };
                    let queue = shared.inflight.load(Ordering::Acquire);
                    if tx.send(Msg::Done { index, size, res, micros, thread: slot, queue }).is_err() {
                        break;
                    }
                }
            });
        }
        drop(res_tx);

        // Sink side, on the calling thread.
        let mut pending: HashMap<u64, Pending<U>> = HashMap::new();
        let mut next = 0u64;
        let mut end: Option<(u64, Option<std::io::Error>)> = None;
        let mut last_emit = Instant::now();
        let mut last_bytes = 0u64;
        loop {
            if obs.cancelled() {
                return Err(PipelineError::Cancelled);
            }
            while let Some((size, res, micros, thread, queue)) = pending.remove(&next) {
                let value = match res {
                    Ok(v) => v,
                    Err(msg) => return Err(PipelineError::Work { index: next, msg }),
                };
                sink(value, ChunkTiming { index: next, thread, micros, queue }).map_err(PipelineError::Sink)?;
                shared.release();
                next += 1;
                stats.items += 1;
                stats.bytes_in += size;
                stats.busy_micros += micros;
                if obs.cancelled() {
                    return Err(PipelineError::Cancelled);
                }
            }
            if matches!(&end, Some((total, _)) if *total == next) {
                if let Some((_, Some(e))) = end.take() {
                    return Err(PipelineError::Io(e));
                }
                return Ok(());
            }
            let since = last_emit.elapsed();
            if since >= EMIT_EVERY {
                let mbps = (stats.bytes_in - last_bytes) as f64 / 1e6 / since.as_secs_f64();
                emit(stats.bytes_in, mbps);
                last_emit = Instant::now();
                last_bytes = stats.bytes_in;
            }
            match res_rx.recv_timeout(POLL) {
                Ok(Msg::Done { index, size, res, micros, thread, queue }) => {
                    pending.insert(index, (size, res, micros, thread, queue));
                }
                Ok(Msg::End { total, err }) => end = Some((total, err)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    if end.is_none() {
                        return Err(PipelineError::Io(std::io::Error::other("pipeline stopped unexpectedly")));
                    }
                }
            }
        }
    });

    stats.wall_micros = started.elapsed().as_micros() as u64;
    stats.max_queue = shared.max_inflight.load(Ordering::Relaxed);
    let secs = started.elapsed().as_secs_f64();
    emit(stats.bytes_in, if secs > 0.0 { stats.bytes_in as f64 / 1e6 / secs } else { 0.0 });
    outcome.map(|()| stats)
}

/// Number of logical cores.
pub fn cores() -> usize { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) }

#[derive(Debug)]
pub enum PipelineError {
    Io(std::io::Error),
    /// `work` failed on item `index`.
    Work { index: u64, msg: String },
    Sink(String),
    Cancelled,
}

impl fmt::Display for PipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PipelineError::Io(e) => write!(f, "read error: {e}"),
            PipelineError::Work { index, msg } => write!(f, "chunk {index}: {msg}"),
            PipelineError::Sink(m) => f.write_str(m),
            PipelineError::Cancelled => f.write_str("Cancelled"),
        }
    }
}
impl std::error::Error for PipelineError {}
