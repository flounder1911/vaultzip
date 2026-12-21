//! Shared test helpers: deterministic data, flate2 reference, a deliberately odd DEFLATE
//! encoder, and a hang guard.
#![allow(dead_code)]

use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use vaultzip_pinflate::{Error, Options, Summary};

// ---------------------------------------------------------------------------------------
// RNG

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03 | 1)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
    pub fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.below((hi - lo + 1) as u64) as usize
    }
    pub fn chance(&mut self, num: u64, den: u64) -> bool {
        self.below(den) < num
    }
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn fill(&mut self, buf: &mut [u8]) {
        for c in buf.chunks_mut(8) {
            let v = self.next().to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
    }
}

// ---------------------------------------------------------------------------------------
// Data

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Incompressible: zlib writes stored blocks.
    Random,
    /// Skewed bytes with a few short repeats: about 97% at level 6 (like game data).
    Skewed,
    /// Words, spaces, punctuation, lines.
    Text,
    /// Long runs of one byte: very high ratio.
    Runs,
}

pub const KINDS: [Kind; 4] = [Kind::Random, Kind::Skewed, Kind::Text, Kind::Runs];

pub fn make_data(kind: Kind, n: usize, seed: u64) -> Vec<u8> {
    let mut r = Rng::new(seed ^ (kind as u64) << 40);
    let mut v = Vec::with_capacity(n + 64);
    match kind {
        Kind::Random => {
            v.resize(n, 0);
            r.fill(&mut v);
        }
        Kind::Skewed => {
            let common: Vec<u8> = (0..16).map(|_| r.next() as u8).collect();
            while v.len() < n {
                let x = r.next();
                if x.is_multiple_of(2500) && v.len() > 64 {
                    let len = 4 + (x >> 20) as usize % 24;
                    let back = 1 + (x >> 32) as usize % v.len().min(30000);
                    let s = v.len() - back;
                    for i in 0..len {
                        let b = v[s + i];
                        v.push(b);
                    }
                    continue;
                }
                let b = if (x >> 8) % 100 < 20 { common[(x >> 16) as usize % 16] } else { (x >> 24) as u8 };
                v.push(b);
            }
            v.truncate(n);
        }
        Kind::Text => {
            let vocab: Vec<Vec<u8>> = (0..4000)
                .map(|_| {
                    let len = 1 + r.below(9) as usize;
                    (0..len).map(|_| b'a' + r.below(26) as u8).collect()
                })
                .collect();
            let mut col = 0;
            let mut since_dot = 0;
            while v.len() < n {
                let u = r.unit();
                let w = &vocab[((u * u * u) * vocab.len() as f64) as usize];
                v.extend_from_slice(w);
                col += w.len();
                since_dot += 1;
                if since_dot > 6 && r.chance(1, 8) {
                    v.push(b'.');
                    since_dot = 0;
                } else if r.chance(1, 20) {
                    v.push(b',');
                }
                if col > 70 {
                    v.push(b'\n');
                    col = 0;
                } else {
                    v.push(b' ');
                    col += 1;
                }
            }
            v.truncate(n);
        }
        Kind::Runs => {
            while v.len() < n {
                let b = r.next() as u8;
                let len = 100 + r.below(20000) as usize;
                v.resize(v.len() + len, b);
            }
            v.truncate(n);
        }
    }
    v
}

// ---------------------------------------------------------------------------------------
// flate2 (zlib-rs): compression and the reference decoder

fn compress_into(c: &mut Compress, mut input: &[u8], flush: FlushCompress, out: &mut Vec<u8>) {
    loop {
        out.reserve(input.len() + 4096);
        let before = c.total_in();
        let st = c.compress_vec(input, out, flush).expect("compress");
        let used = (c.total_in() - before) as usize;
        input = &input[used..];
        let full = out.len() == out.capacity();
        match flush {
            FlushCompress::Finish if st == Status::StreamEnd => return,
            FlushCompress::Finish => {}
            _ if input.is_empty() && !full => return,
            _ => {}
        }
    }
}

pub fn deflate(data: &[u8], level: u32) -> Vec<u8> {
    let mut c = Compress::new(Compression::new(level), false);
    let mut out = Vec::with_capacity(data.len() / 2 + 1024);
    compress_into(&mut c, data, FlushCompress::Finish, &mut out);
    out
}

/// Many small blocks: random-size pieces with sync / full / partial flushes in between
/// (empty stored blocks, empty fixed blocks, small fixed blocks).
pub fn deflate_flushy(data: &[u8], level: u32, seed: u64) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let mut c = Compress::new(Compression::new(level), false);
    let mut out = Vec::with_capacity(data.len() / 2 + 1024);
    let mut pos = 0;
    while pos < data.len() {
        let n = (1 + r.below(3000) as usize).min(data.len() - pos);
        let flush = match r.below(5) {
            0 => FlushCompress::Sync,
            1 => FlushCompress::Full,
            2 => FlushCompress::Partial,
            _ => FlushCompress::None,
        };
        compress_into(&mut c, &data[pos..pos + n], flush, &mut out);
        pos += n;
    }
    compress_into(&mut c, &[], FlushCompress::Finish, &mut out);
    out
}

/// flate2's decode of a raw stream: output and compressed bytes used.
pub fn reference(input: &[u8]) -> Result<(Vec<u8>, u64), String> {
    let mut d = Decompress::new(false);
    let mut out: Vec<u8> = Vec::with_capacity(input.len() * 3 + 1024);
    loop {
        if out.capacity() - out.len() < 1 << 16 {
            out.reserve(out.capacity().max(1 << 16));
        }
        let (bi, bo) = (d.total_in(), d.total_out());
        let st = d
            .decompress_vec(&input[d.total_in() as usize..], &mut out, FlushDecompress::None)
            .map_err(|e| e.to_string())?;
        if st == Status::StreamEnd {
            return Ok((out, d.total_in()));
        }
        if d.total_in() == bi && d.total_out() == bo {
            return Err("truncated".into());
        }
    }
}

// ---------------------------------------------------------------------------------------
// Ours

pub type Decoded = Result<(Vec<u8>, Summary), Error>;

pub fn serial(input: &[u8]) -> Decoded {
    let cancel = AtomicBool::new(false);
    let mut out = Vec::new();
    let s = vaultzip_pinflate::inflate_serial(input, &cancel, &mut |b: &[u8]| {
        out.extend_from_slice(b);
        Ok(())
    })?;
    Ok((out, s))
}

pub fn parallel(input: &[u8], threads: usize, chunk: usize, expected: Option<u64>) -> Decoded {
    let cancel = AtomicBool::new(false);
    let mut out = Vec::new();
    let opts = Options { threads, chunk_size: chunk, expected_output: expected };
    let s = vaultzip_pinflate::inflate(input, &opts, &cancel, &mut |b: &[u8]| {
        out.extend_from_slice(b);
        Ok(())
    })?;
    Ok((out, s))
}

pub fn crc(data: &[u8]) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(data);
    h.finalize()
}

/// Check a successful decode against the original data and the stream.
#[track_caller]
pub fn check_ok(what: &str, got: &Decoded, data: &[u8], input_used: u64) {
    match got {
        Ok((out, s)) => {
            assert!(out.len() == data.len(), "{what}: length {} != {}", out.len(), data.len());
            if let Some(i) = out.iter().zip(data).position(|(a, b)| a != b) {
                panic!("{what}: first difference at byte {i}");
            }
            assert_eq!(s.output_len, data.len() as u64, "{what}: output_len");
            assert_eq!(s.crc32, crc(data), "{what}: crc32");
            assert_eq!(s.input_used, input_used, "{what}: input_used");
        }
        Err(e) => panic!("{what}: {e}"),
    }
}

/// Same outcome: equal output and summary, or both errors of the same kind.
pub fn same(a: &Decoded, b: &Decoded) -> bool {
    match (a, b) {
        (Ok(x), Ok(y)) => x == y,
        (Err(Error::Data(x)), Err(Error::Data(y))) => x == y,
        _ => false,
    }
}

pub fn describe(d: &Decoded) -> String {
    match d {
        Ok((o, s)) => format!("Ok({} bytes, used {})", o.len(), s.input_used),
        Err(e) => format!("Err({e})"),
    }
}

// ---------------------------------------------------------------------------------------
// Hang guard

pub fn with_timeout<T: Send + 'static>(secs: u64, name: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    let h = std::thread::spawn(move || {
        let r = f();
        let _ = tx.send(r);
    });
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(v) => {
            let _ = h.join();
            v
        }
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{name}: no result after {secs} s (hang)"),
        Err(mpsc::RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => panic!("{name}: worker ended without a result"),
        },
    }
}

// ---------------------------------------------------------------------------------------
// An odd but valid encoder: random block types, random complete (often deep) Huffman codes,
// single one-bit codes, empty distance codes, long blocks, stored blocks of any size.

pub struct BitWriter {
    pub out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Default for BitWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl BitWriter {
    pub fn new() -> Self {
        BitWriter { out: Vec::new(), acc: 0, n: 0 }
    }
    pub fn put(&mut self, v: u32, bits: u32) {
        if bits == 0 {
            return;
        }
        self.acc |= ((v as u64) & ((1u64 << bits) - 1)) << self.n;
        self.n += bits;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// A Huffman code (MSB-first in the RFC's notation).
    pub fn code(&mut self, code: u32, len: u32) {
        let mut rev = 0;
        for i in 0..len {
            rev |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(rev, len);
    }
    pub fn align(&mut self) {
        if self.n > 0 {
            self.put(0, 8 - self.n);
        }
    }
    pub fn finish(mut self) -> Vec<u8> {
        self.align();
        self.out
    }
}

pub fn canonical(lens: &[u8]) -> Vec<u32> {
    let mut count = [0u32; 16];
    for &l in lens {
        if l > 0 {
            count[l as usize] += 1;
        }
    }
    let mut next = [0u32; 16];
    let mut code = 0;
    for bits in 1..16 {
        code = (code + count[bits - 1]) << 1;
        next[bits] = code;
    }
    lens.iter()
        .map(|&l| {
            if l == 0 {
                0
            } else {
                let c = next[l as usize];
                next[l as usize] += 1;
                c
            }
        })
        .collect()
}

/// `k` code lengths forming a complete code (k >= 2) with lengths <= max; [1] for k == 1.
pub fn random_code(r: &mut Rng, k: usize, max: u8) -> Vec<u8> {
    if k == 1 {
        return vec![1];
    }
    let mut v = vec![1u8, 1];
    let deep = r.chance(1, 2);
    while v.len() < k {
        let i = if deep && r.chance(3, 4) {
            let mut best = usize::MAX;
            for (i, &l) in v.iter().enumerate() {
                if l < max && (best == usize::MAX || l > v[best]) {
                    best = i;
                }
            }
            best
        } else {
            loop {
                let i = r.below(v.len() as u64) as usize;
                if v[i] < max {
                    break i;
                }
            }
        };
        let l = v[i] + 1;
        v[i] = l;
        v.push(l);
    }
    v
}

const LEN_BASE: [u32; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LEN_EXTRA: [u32; 29] =
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u32; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

fn pick_syms(r: &mut Rng, pool: &[u32], k: usize) -> Vec<u32> {
    let mut p = pool.to_vec();
    for i in 0..k.min(p.len()) {
        let j = i + r.below((p.len() - i) as u64) as usize;
        p.swap(i, j);
    }
    p.truncate(k);
    p
}

struct Code {
    lens: Vec<u8>,
    codes: Vec<u32>,
    used: Vec<u32>,
}

fn make_code(r: &mut Rng, nsyms: usize, used: Vec<u32>, max: u8) -> Code {
    let mut lens = vec![0u8; nsyms];
    if !used.is_empty() {
        let l = random_code(r, used.len(), max);
        for (s, &len) in used.iter().zip(&l) {
            lens[*s as usize] = len;
        }
    }
    let codes = canonical(&lens);
    Code { lens, codes, used }
}

fn emit_tokens(r: &mut Rng, w: &mut BitWriter, lit: &Code, dist: &Code, out_len: &mut usize, tokens: usize) {
    let lits: Vec<u32> = lit.used.iter().copied().filter(|&s| s < 256).collect();
    let lens: Vec<u32> = lit.used.iter().copied().filter(|&s| s > 256).collect();
    for _ in 0..tokens {
        let want_match = !lens.is_empty() && !dist.used.is_empty() && *out_len > 0 && (lits.is_empty() || r.chance(1, 3));
        if want_match {
            let ds: Vec<u32> =
                dist.used.iter().copied().filter(|&d| (DIST_BASE[d as usize] as usize) <= (*out_len).min(32768)).collect();
            if !ds.is_empty() {
                let ls = lens[r.below(lens.len() as u64) as usize];
                let li = (ls - 257) as usize;
                let lx = r.below(1u64 << LEN_EXTRA[li]) as u32;
                let ds = ds[r.below(ds.len() as u64) as usize] as usize;
                let room = (*out_len).min(32768) - DIST_BASE[ds] as usize;
                let dx = (r.below(1u64 << DIST_EXTRA[ds]) as usize).min(room) as u32;
                w.code(lit.codes[ls as usize], lit.lens[ls as usize] as u32);
                w.put(lx, LEN_EXTRA[li]);
                w.code(dist.codes[ds], dist.lens[ds] as u32);
                w.put(dx, DIST_EXTRA[ds]);
                *out_len += (LEN_BASE[li] + lx) as usize;
                continue;
            }
        }
        if lits.is_empty() {
            break;
        }
        let s = lits[r.below(lits.len() as u64) as usize] as usize;
        w.code(lit.codes[s], lit.lens[s] as u32);
        *out_len += 1;
    }
    w.code(lit.codes[256], lit.lens[256] as u32);
}

fn write_dynamic_header(r: &mut Rng, w: &mut BitWriter, lit: &Code, dist: &Code) {
    let hlit = (lit.lens.iter().rposition(|&l| l > 0).unwrap_or(0) + 1).max(257);
    let hdist = (dist.lens.iter().rposition(|&l| l > 0).unwrap_or(0) + 1).max(1);
    let all: Vec<u8> = lit.lens[..hlit].iter().chain(&dist.lens[..hdist]).copied().collect();
    // Run-length items: (symbol, extra value, extra bits).
    let mut items = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let l = all[i];
        let run = all[i..].iter().take_while(|&&x| x == l).count();
        if l == 0 && run >= 3 && r.chance(3, 4) {
            let m = run.min(138);
            if m >= 11 {
                items.push((18u32, (m - 11) as u32, 7u32));
            } else {
                items.push((17, (m - 3) as u32, 3));
            }
            i += m;
        } else if l != 0 && i > 0 && all[i - 1] == l && run >= 3 && r.chance(3, 4) {
            let m = run.min(6);
            items.push((16, (m - 3) as u32, 2));
            i += m;
        } else {
            items.push((l as u32, 0, 0));
            i += 1;
        }
    }
    let mut used: Vec<u32> = items.iter().map(|it| it.0).collect();
    used.sort_unstable();
    used.dedup();
    if used.len() == 1 {
        used.push(if used[0] == 0 { 1 } else { 0 });
    }
    let pre = make_code(r, 19, used, 7);
    let hclen = (ORDER.iter().rposition(|&s| pre.lens[s] > 0).unwrap_or(0) + 1).max(4);
    w.put((hlit - 257) as u32, 5);
    w.put((hdist - 1) as u32, 5);
    w.put((hclen - 4) as u32, 4);
    for &s in &ORDER[..hclen] {
        w.put(pre.lens[s] as u32, 3);
    }
    for (s, x, b) in items {
        w.code(pre.codes[s as usize], pre.lens[s as usize] as u32);
        w.put(x, b);
    }
}

/// A valid raw DEFLATE stream of about `target` output bytes, built from odd choices.
pub fn weird_stream(seed: u64, target: usize) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let mut w = BitWriter::new();
    let mut out_len = 0usize;
    let fixed_lit = {
        let mut l = vec![8u8; 288];
        l[144..256].fill(9);
        l[256..280].fill(7);
        let codes = canonical(&l);
        Code { lens: l, codes, used: (0..286).collect() }
    };
    let fixed_dist = {
        let l = vec![5u8; 30];
        let codes = canonical(&l);
        Code { lens: l, codes, used: (0..30).collect() }
    };
    loop {
        let last = out_len >= target;
        w.put(last as u32, 1);
        let tokens = if r.chance(1, 20) { r.range(20_000, 80_000) } else { r.range(0, 3000) };
        match r.below(10) {
            0..=1 => {
                w.put(0, 2);
                w.align();
                let len = if r.chance(1, 10) { r.range(0, 65535) } else { r.range(0, 3000) };
                w.put(len as u32, 16);
                w.put(!len as u32 & 0xffff, 16);
                for _ in 0..len {
                    w.put(r.next() as u32 & 0xff, 8);
                }
                out_len += len;
            }
            2..=3 => {
                w.put(1, 2);
                emit_tokens(&mut r, &mut w, &fixed_lit, &fixed_dist, &mut out_len, tokens);
            }
            _ => {
                w.put(2, 2);
                let lit_pool: Vec<u32> = (0..256).collect();
                let k = match r.below(4) {
                    0 => r.range(0, 4),
                    1 => r.range(1, 40),
                    _ => r.range(1, 256),
                };
                let mut used = pick_syms(&mut r, &lit_pool, k);
                used.push(256);
                let nlen = if r.chance(1, 5) { 0 } else { r.range(1, 29) };
                let len_pool: Vec<u32> = (257..286).collect();
                used.extend(pick_syms(&mut r, &len_pool, nlen));
                let lit = make_code(&mut r, 286, used, 15);
                let dist_pool: Vec<u32> = (0..30).collect();
                let dist = if nlen == 0 && r.chance(1, 2) {
                    // No distance codes at all (HDIST = 1, length 0).
                    Code { lens: vec![0; 30], codes: vec![0; 30], used: Vec::new() }
                } else {
                    let kd = if r.chance(1, 4) { 1 } else { r.range(1, 30) };
                    let mut d = pick_syms(&mut r, &dist_pool, kd);
                    if out_len > 0 && !d.contains(&0) && r.chance(1, 2) {
                        d[0] = 0;
                    }
                    make_code(&mut r, 30, d, 15)
                };
                write_dynamic_header(&mut r, &mut w, &lit, &dist);
                emit_tokens(&mut r, &mut w, &lit, &dist, &mut out_len, tokens);
            }
        }
        if last {
            break;
        }
    }
    w.finish()
}
