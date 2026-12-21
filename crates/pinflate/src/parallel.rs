//! Worker threads (speculative chunk decoding, marker replacement) and the in-order
//! stitcher.
//!
//! The stitcher runs on the calling thread and owns the true position `p` (always a block
//! boundary) and the real 32 KiB window. A worker result is used only when its start is
//! exactly `p`; anything else is decoded again from `p` by the serial decoder, which is
//! also the only place where a decode error becomes `Error::Data`.
//!
//! For an accepted chunk the stitcher only resolves the chunk's last 32 KiB (that is the
//! next window); replacing the rest of its markers and the CRC run as tasks on the workers
//! (or on the stitcher while it waits). Chunks reach the sink in order.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};

use crate::Error;
use crate::finder;
use crate::inflate::{Event, Inflater, MARGIN};
use crate::serial::{self, Out, WINDOW};

/// Wide (marker) output between marker-free checks.
const STEP: usize = 64 * 1024;
/// Marker parts up to this many symbols are resolved by the stitcher itself (larger ones
/// go to the workers so the stitcher stays light).
const INLINE_RESOLVE: usize = 4096;

pub(crate) struct Plan {
    /// Chunk raw starts in bits; `bounds[n]` is the end of the input.
    pub bounds: Vec<u64>,
    pub workers: usize,
    /// Most output a worker produces for one chunk before stopping early.
    pub cap: usize,
    /// Chunks a worker may run ahead of the stitcher, and chunks the stitcher may have
    /// accepted but not yet written.
    pub ahead: usize,
    /// Output bytes held in chunk results before workers pause.
    pub budget: usize,
    /// Expected output of one chunk (sizes the buffers up front).
    pub chunk_out: usize,
}

struct ChunkResult {
    lo: u64,
    hi: u64,
    end: u64,
    last: bool,
    /// Marker output `wide[w0..w1]` (symbols; > 255 = window byte), then plain bytes.
    wide: Vec<u16>,
    w0: usize,
    w1: usize,
    bytes: Vec<u8>,
    b0: usize,
    b1: usize,
    /// CRC of `bytes[b0..b1]`.
    crc: crc32fast::Hasher,
}

impl ChunkResult {
    fn size(&self) -> usize {
        (self.w1 - self.w0) * 2 + (self.b1 - self.b0)
    }
}

/// An accepted chunk whose markers still need replacing with `window` bytes.
struct Task {
    seq: u64,
    chunk: ChunkResult,
    window: Vec<u8>,
}

/// An accepted chunk ready for the sink: `resolved` (its marker part as bytes), then its
/// byte part.
struct Ready {
    chunk: ChunkResult,
    resolved: Vec<u8>,
    rcrc: crc32fast::Hasher,
}

enum Job {
    Decode(usize),
    Resolve(Task),
    Exit,
}

struct St {
    next: usize,
    stitch: usize,
    results: BTreeMap<usize, Option<ChunkResult>>,
    tasks: VecDeque<Task>,
    ready: BTreeMap<u64, Ready>,
    /// Bytes held by chunk results that are not yet written or dropped.
    pending: usize,
    alive: usize,
}

struct Shared<'d> {
    data: &'d [u8],
    plan: Plan,
    st: Mutex<St>,
    /// Wakes the stitcher: a decode result or a resolved chunk arrived, or a worker quit.
    cv_res: Condvar,
    /// Wakes workers: a task was queued, the stitcher moved on, or stop.
    cv_room: Condvar,
    stop: AtomicBool,
    stitch_at: AtomicUsize,
    cancel: &'d AtomicBool,
    pool8: Mutex<Vec<Vec<u8>>>,
    pool16: Mutex<Vec<Vec<u16>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn wait<'a, T>(cv: &Condvar, g: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    cv.wait(g).unwrap_or_else(|e| e.into_inner())
}

impl Shared<'_> {
    fn chunks(&self) -> usize {
        self.plan.bounds.len() - 1
    }

    fn halted(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.cancel.load(Ordering::Relaxed)
    }

    /// The stitcher no longer needs chunk `j`.
    fn obsolete(&self, j: usize) -> bool {
        self.halted() || self.stitch_at.load(Ordering::Relaxed) > j
    }

    /// Next thing for a worker to do: replacing markers first (it unblocks output), then
    /// decoding the next chunk inside the window.
    fn job(&self) -> Job {
        let mut st = lock(&self.st);
        loop {
            if self.halted() {
                return Job::Exit;
            }
            if let Some(t) = st.tasks.pop_front() {
                return Job::Resolve(t);
            }
            if st.next < st.stitch {
                st.next = st.stitch;
            }
            let j = st.next;
            if j < self.chunks()
                && (j == st.stitch || (j < st.stitch + self.plan.ahead && st.pending < self.plan.budget))
            {
                st.next += 1;
                return Job::Decode(j);
            }
            st = wait(&self.cv_room, st);
        }
    }

    fn deposit(&self, j: usize, r: Option<ChunkResult>) {
        let mut st = lock(&self.st);
        if j >= st.stitch && !self.halted() {
            st.pending += r.as_ref().map_or(0, ChunkResult::size);
            st.results.insert(j, r);
            drop(st);
            self.cv_res.notify_all();
        } else {
            drop(st);
            if let Some(r) = r {
                self.recycle(r);
            }
        }
    }

    fn put_ready(&self, seq: u64, r: Ready) {
        lock(&self.st).ready.insert(seq, r);
        self.cv_res.notify_all();
    }

    /// The stitcher is done with a result it fetched.
    fn release(&self, r: ChunkResult) {
        let mut st = lock(&self.st);
        st.pending -= r.size();
        drop(st);
        self.cv_room.notify_all();
        self.recycle(r);
    }

    fn recycle(&self, r: ChunkResult) {
        self.give8(r.bytes);
        if r.wide.capacity() > 0 {
            let mut p = lock(&self.pool16);
            if p.len() < self.plan.ahead + self.plan.workers + 2 {
                p.push(r.wide);
            }
        }
    }

    fn give8(&self, v: Vec<u8>) {
        if v.capacity() > 0 {
            let mut p = lock(&self.pool8);
            if p.len() < 2 * self.plan.ahead + self.plan.workers + 2 {
                p.push(v);
            }
        }
    }

    fn take8(&self) -> Vec<u8> {
        lock(&self.pool8).pop().unwrap_or_default()
    }

    fn take16(&self) -> Vec<u16> {
        lock(&self.pool16).pop().unwrap_or_default()
    }
}

/// Make `v` at least `n` long. A fresh buffer is allocated zeroed in one go (the OS hands
/// out zero pages, so nothing is copied or cleared); growing an old one doubles it.
fn ensure<T: Copy + Default>(v: &mut Vec<T>, n: usize) {
    if v.len() >= n {
        return;
    }
    if v.capacity() == 0 {
        *v = vec![T::default(); n];
    } else {
        let m = n.max(v.len() * 2);
        v.resize(m, T::default());
    }
}

/// Index of the last marker (value > 255) in `s`.
fn last_marker(s: &[u16]) -> Option<usize> {
    let mut end = s.len();
    while end > 0 {
        let start = end.saturating_sub(64);
        let block = &s[start..end];
        if block.iter().fold(0u16, |a, &x| a | (x & 0xff00)) != 0 {
            return block.iter().rposition(|&x| x > 255).map(|k| start + k);
        }
        end = start;
    }
    None
}

/// Symbol -> byte table for a window (shorter at the start of the stream: its missing
/// front never appears, `Stitch::accept` checks that).
fn fill_lut(lut: &mut [u8; 65536], window: &[u8]) {
    for (i, v) in lut[..256].iter_mut().enumerate() {
        *v = i as u8;
    }
    let missing = WINDOW - window.len();
    lut[256 + missing..256 + WINDOW].copy_from_slice(window);
}

fn new_lut() -> Box<[u8; 65536]> {
    vec![0u8; 65536].into_boxed_slice().try_into().unwrap_or_else(|_| Box::new([0u8; 65536]))
}

/// Replace a chunk's markers (resolved bytes and their CRC, taken piece by piece while
/// each piece is still in cache).
fn resolve(chunk: ChunkResult, window: &[u8], lut: &mut [u8; 65536], mut buf: Vec<u8>) -> Ready {
    fill_lut(lut, window);
    buf.clear();
    buf.reserve(chunk.w1 - chunk.w0);
    let mut rcrc = crc32fast::Hasher::new();
    for piece in chunk.wide[chunk.w0..chunk.w1].chunks(16 << 10) {
        let at = buf.len();
        buf.extend(piece.iter().map(|&s| lut[s as usize]));
        rcrc.update(&buf[at..]);
    }
    Ready { chunk, resolved: buf, rcrc }
}

/// Per-thread decode state.
struct Worker<'d> {
    inf: Inflater<'d>,
    wide: Vec<u16>,
    bytes: Vec<u8>,
}

impl<'d> Worker<'d> {
    /// Decode from `start` (a block boundary, maybe a false one) to the first block boundary
    /// at or after `target`, or the end of the final block. `marker`: the window before
    /// `start` is unknown (else: `start` is the beginning of the stream).
    /// `Err` = not a valid DEFLATE stream from here; `Ok(None)` = stopped or over the cap
    /// with no block boundary to stop at.
    fn decode(
        &mut self,
        sh: &Shared<'d>,
        j: usize,
        start: u64,
        target: u64,
        marker: bool,
    ) -> Result<Option<ChunkResult>, ()> {
        let cap = sh.plan.cap;
        // Room for a typical chunk plus the block it ends in.
        let typical = (sh.plan.chunk_out + sh.plan.chunk_out / 2).min(cap) + WINDOW + STEP + 2 * MARGIN;
        self.inf.reset(start);
        if self.bytes.capacity() == 0 {
            self.bytes = sh.take8();
        }
        let (w0, mut ow) = if marker { (WINDOW, WINDOW) } else { (0, 0) };
        if marker {
            if self.wide.capacity() == 0 {
                self.wide = sh.take16();
            }
            ensure(&mut self.wide, typical);
            for (i, s) in self.wide[..WINDOW].iter_mut().enumerate() {
                *s = 256 + i as u16;
            }
        }
        let mut wide_mode = marker;
        let mut w1 = w0;
        let (mut b0, mut ob) = (0usize, 0usize);
        let mut last_mark = WINDOW - 1;
        let mut scanned = WINDOW;
        // Last block boundary seen: (bit, wide mode?, ow, ob).
        let mut boundary: Option<(u64, bool, usize, usize)> = None;
        loop {
            if sh.obsolete(j) {
                return Ok(None);
            }
            let ev = if wide_mode {
                let limit = ow + STEP + MARGIN;
                ensure(&mut self.wide, limit);
                let ev = self.inf.run(&mut self.wide[..limit], &mut ow, 0).map_err(|_| ())?;
                if let Some(k) = last_marker(&self.wide[scanned..ow]) {
                    last_mark = scanned + k;
                }
                scanned = ow;
                ev
            } else {
                // Below the cap here, so `need` stays under b0 + cap + 2 * MARGIN.
                let need = ob + 2 * MARGIN;
                if self.bytes.len() < need {
                    let n = (self.bytes.len() * 2).max(typical).min(b0 + cap + 2 * MARGIN).max(need);
                    ensure(&mut self.bytes, n);
                }
                self.inf.run(&mut self.bytes[..], &mut ob, 0).map_err(|_| ())?
            };
            let produced = (if wide_mode { ow } else { w1 }) - w0 + (ob - b0);
            if ev == Event::BlockEnd {
                let p = self.inf.bit_pos();
                if self.inf.last() || p >= target {
                    let last = self.inf.last();
                    if wide_mode {
                        w1 = ow;
                    }
                    return Ok(Some(self.finish(start, p, last, w0, w1, b0, ob)));
                }
                boundary = Some((p, wide_mode, ow, ob));
            }
            if produced >= cap {
                // Hand back what ends at the last block boundary; the stitcher decodes the rest.
                return Ok(boundary.map(|(p, was_wide, bw, bb)| {
                    if was_wide {
                        self.finish(start, p, false, w0, bw, b0, b0)
                    } else {
                        self.finish(start, p, false, w0, w1, b0, bb)
                    }
                }));
            }
            if wide_mode && ow - (last_mark + 1) >= WINDOW {
                // The last 32 KiB hold no markers: later output cannot reach one.
                ensure(&mut self.bytes, typical);
                for (d, &s) in self.bytes[..WINDOW].iter_mut().zip(&self.wide[ow - WINDOW..ow]) {
                    *d = s as u8;
                }
                b0 = WINDOW;
                ob = WINDOW;
                w1 = ow;
                wide_mode = false;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(&mut self, lo: u64, end: u64, last: bool, w0: usize, w1: usize, b0: usize, b1: usize) -> ChunkResult {
        let mut crc = crc32fast::Hasher::new();
        crc.update(&self.bytes[b0..b1]);
        let (wide, w0, w1) =
            if w1 > w0 { (std::mem::take(&mut self.wide), w0, w1) } else { (Vec::new(), 0, 0) };
        let (bytes, b0, b1) =
            if b1 > b0 { (std::mem::take(&mut self.bytes), b0, b1) } else { (Vec::new(), 0, 0) };
        ChunkResult { lo, hi: lo, end, last, wide, w0, w1, bytes, b0, b1, crc }
    }

    fn chunk(&mut self, sh: &Shared<'d>, j: usize) -> Option<ChunkResult> {
        let b = &sh.plan.bounds;
        let n = sh.chunks();
        let target = if j + 1 == n { u64::MAX } else { b[j + 1] };
        if j == 0 {
            return self.decode(sh, j, 0, target, false).ok().flatten();
        }
        let mut s = b[j];
        while s < b[j + 1] {
            let (lo, hi) = finder::find(sh.data, s, b[j + 1], &mut self.inf, &|| sh.obsolete(j))?;
            match self.decode(sh, j, lo, target, true) {
                Ok(Some(mut r)) => {
                    r.hi = hi;
                    return Some(r);
                }
                Ok(None) => return None,
                Err(()) => s = hi + 1,
            }
        }
        None
    }
}

fn worker(sh: &Shared<'_>) {
    struct Alive<'a, 'd>(&'a Shared<'d>);
    impl Drop for Alive<'_, '_> {
        fn drop(&mut self) {
            let mut st = lock(&self.0.st);
            st.alive -= 1;
            drop(st);
            self.0.cv_res.notify_all();
        }
    }
    let _alive = Alive(sh);
    let mut w = Worker { inf: Inflater::new(sh.data, 0), wide: Vec::new(), bytes: Vec::new() };
    let mut lut = new_lut();
    loop {
        match sh.job() {
            Job::Decode(j) => {
                let r = w.chunk(sh, j);
                sh.deposit(j, r);
            }
            Job::Resolve(t) => {
                let r = resolve(t.chunk, &t.window, &mut lut, sh.take8());
                sh.put_ready(t.seq, r);
            }
            Job::Exit => break,
        }
    }
}

struct Stitch<'a, 'd, 's> {
    sh: &'a Shared<'d>,
    out: &'a mut Out<'s>,
    lut: Box<[u8; 65536]>,
    /// Sequence number of the next accepted chunk, and of the next one to write.
    seq_next: u64,
    seq_emit: u64,
}

impl Stitch<'_, '_, '_> {
    fn write(&mut self, r: Ready) -> Result<(), Error> {
        self.out.emit_with_crc(&r.resolved, &r.rcrc)?;
        let c = &r.chunk;
        self.out.emit_with_crc(&c.bytes[c.b0..c.b1], &c.crc)?;
        self.seq_emit += 1;
        self.sh.give8(r.resolved);
        self.sh.release(r.chunk);
        Ok(())
    }

    /// Write accepted chunks in order. `all`: wait until every accepted chunk is written,
    /// doing queued marker work meanwhile.
    fn drain(&mut self, all: bool) -> Result<(), Error> {
        while self.seq_emit < self.seq_next {
            let mut st = lock(&self.sh.st);
            if let Some(r) = st.ready.remove(&self.seq_emit) {
                drop(st);
                self.write(r)?;
                continue;
            }
            if !all {
                return Ok(());
            }
            if self.sh.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if let Some(t) = st.tasks.pop_front() {
                drop(st);
                let buf = self.sh.take8();
                let r = resolve(t.chunk, &t.window, &mut self.lut, buf);
                self.sh.put_ready(t.seq, r);
                continue;
            }
            drop(wait(&self.sh.cv_res, st));
        }
        Ok(())
    }

    /// Wait for chunk `j`'s decode result, writing and resolving queued chunks meanwhile.
    /// Results for earlier chunks are dropped. `None` = nothing usable.
    fn fetch(&mut self, j: usize) -> Result<Option<ChunkResult>, Error> {
        let sh = self.sh;
        let mut old = Vec::new();
        {
            let mut st = lock(&sh.st);
            if st.stitch < j {
                st.stitch = j;
                sh.stitch_at.store(j, Ordering::Relaxed);
                let keep = st.results.split_off(&j);
                for (_, r) in std::mem::replace(&mut st.results, keep) {
                    if let Some(r) = r {
                        st.pending -= r.size();
                        old.push(r);
                    }
                }
                drop(st);
                sh.cv_room.notify_all();
            }
        }
        for r in old {
            sh.recycle(r);
        }
        loop {
            if sh.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let mut st = lock(&sh.st);
            if let Some(r) = st.results.remove(&j) {
                return Ok(r);
            }
            if st.alive == 0 {
                return Ok(None);
            }
            if let Some(r) = st.ready.remove(&self.seq_emit) {
                drop(st);
                self.write(r)?;
                continue;
            }
            if let Some(t) = st.tasks.pop_front() {
                drop(st);
                let buf = sh.take8();
                let r = resolve(t.chunk, &t.window, &mut self.lut, buf);
                sh.put_ready(t.seq, r);
                continue;
            }
            drop(wait(&sh.cv_res, st));
        }
    }

    /// Take a result whose start is the true position: compute the next window now, queue
    /// the rest. `Err(r)` if it can't be used (it reads window bytes from before the start
    /// of the stream; the serial path then reports the error).
    fn accept(&mut self, r: ChunkResult) -> Result<(), Box<ChunkResult>> {
        let window = &self.out.window;
        let wide = &r.wide[r.w0..r.w1];
        let bytes = &r.bytes[r.b0..r.b1];
        if !wide.is_empty() {
            let missing = WINDOW - window.len();
            if missing > 0 && wide.iter().any(|&s| s >= 256 && ((s - 256) as usize) < missing) {
                return Err(Box::new(r));
            }
            fill_lut(&mut self.lut, window);
        }
        let mut next = Vec::with_capacity(WINDOW);
        if bytes.len() >= WINDOW {
            next.extend_from_slice(&bytes[bytes.len() - WINDOW..]);
        } else {
            let take = (WINDOW - bytes.len()).min(wide.len());
            let keep = WINDOW - bytes.len() - take;
            next.extend_from_slice(&window[window.len().saturating_sub(keep)..]);
            next.extend(wide[wide.len() - take..].iter().map(|&s| self.lut[s as usize]));
            next.extend_from_slice(bytes);
        }
        let seq = self.seq_next;
        self.seq_next += 1;
        let n = r.w1 - r.w0;
        if n == 0 {
            self.sh.put_ready(seq, Ready { chunk: r, resolved: Vec::new(), rcrc: crc32fast::Hasher::new() });
        } else if n <= INLINE_RESOLVE {
            // `lut` already holds the old window.
            let mut buf = self.sh.take8();
            buf.clear();
            buf.extend(r.wide[r.w0..r.w1].iter().map(|&s| self.lut[s as usize]));
            let mut rcrc = crc32fast::Hasher::new();
            rcrc.update(&buf);
            self.sh.put_ready(seq, Ready { chunk: r, resolved: buf, rcrc });
        } else {
            let window = std::mem::take(&mut self.out.window);
            lock(&self.sh.st).tasks.push_back(Task { seq, chunk: r, window });
            self.sh.cv_room.notify_all();
        }
        self.out.window = next;
        Ok(())
    }
}

fn stitch(st: &mut Stitch<'_, '_, '_>) -> Result<u64, Error> {
    let sh = st.sh;
    let n = sh.chunks();
    let bounds = &sh.plan.bounds;
    let mut inf = Inflater::new(sh.data, 0);
    let mut sbuf = Vec::new();
    let mut p = 0u64;
    let mut j = 0usize;
    let mut held: Option<ChunkResult> = None;
    let mut held_j = usize::MAX;
    loop {
        if sh.cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        st.drain(false)?;
        while j < n && bounds[j + 1] <= p {
            j += 1;
        }
        if j >= n {
            st.drain(true)?;
            let (end, _) = serial::decode_range(&mut inf, &mut sbuf, p, u64::MAX, st.out, sh.cancel)?;
            return Ok(end);
        }
        if held_j != j {
            if let Some(r) = held.take() {
                sh.release(r);
            }
            held = st.fetch(j)?;
            held_j = j;
        }
        let mut target = if j + 1 == n { u64::MAX } else { bounds[j + 1] };
        if let Some(r) = held.take() {
            if r.lo <= p && p <= r.hi {
                while st.seq_next - st.seq_emit >= sh.plan.ahead as u64 {
                    st.drain(true)?;
                }
                let (end, last) = (r.end, r.last);
                match st.accept(r) {
                    Ok(()) => {
                        p = end;
                        if last {
                            st.drain(true)?;
                            return Ok(p);
                        }
                        continue;
                    }
                    Err(r) => held = Some(*r),
                }
            } else {
                if r.lo > p {
                    target = r.lo;
                }
                held = Some(r);
            }
        }
        st.drain(true)?;
        let (end, last) = serial::decode_range(&mut inf, &mut sbuf, p, target, st.out, sh.cancel)?;
        p = end;
        if last {
            return Ok(p);
        }
    }
}

/// Run the parallel decode; returns the bit position after the final block.
pub(crate) fn run(data: &[u8], plan: Plan, cancel: &AtomicBool, out: &mut Out<'_>) -> Result<u64, Error> {
    let workers = plan.workers;
    let sh = Shared {
        data,
        plan,
        st: Mutex::new(St {
            next: 0,
            stitch: 0,
            results: BTreeMap::new(),
            tasks: VecDeque::new(),
            ready: BTreeMap::new(),
            pending: 0,
            alive: 0,
        }),
        cv_res: Condvar::new(),
        cv_room: Condvar::new(),
        stop: AtomicBool::new(false),
        stitch_at: AtomicUsize::new(0),
        cancel,
        pool8: Mutex::new(Vec::new()),
        pool16: Mutex::new(Vec::new()),
    };
    std::thread::scope(|s| {
        for i in 0..workers {
            lock(&sh.st).alive += 1;
            let shr = &sh;
            let spawned = std::thread::Builder::new()
                .name(format!("pinflate-{i}"))
                .spawn_scoped(s, move || worker(shr));
            if spawned.is_err() {
                lock(&sh.st).alive -= 1;
                sh.cv_res.notify_all();
                break;
            }
        }
        let mut st = Stitch { sh: &sh, out, lut: new_lut(), seq_next: 0, seq_emit: 0 };
        let r = stitch(&mut st);
        sh.stop.store(true, Ordering::Relaxed);
        {
            let _g = lock(&sh.st);
            sh.cv_room.notify_all();
            sh.cv_res.notify_all();
        }
        r
    })
}
