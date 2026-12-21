//! Parallel decoding of one raw DEFLATE stream (RFC 1951), as stored in a zip entry.
//!
//! A zip compresses each file as one DEFLATE stream, which ordinary decoders can only
//! unpack on one core (about 300 MB/s). For big entries `inflate` splits the compressed
//! bytes into chunks, lets each worker find the first block boundary in its chunk and
//! decode from there with placeholders ("markers") for back-references into the unknown
//! 32 KiB window before it, then resolves the markers in order once the previous chunk's
//! last 32 KiB are known. Speculation never decides the output: a chunk whose guessed
//! start turns out wrong is decoded again from the true position.
#![deny(unsafe_code)]

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

mod finder;
mod inflate;
mod parallel;
mod serial;
mod tables;

/// Tuning for `inflate`.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Worker threads; 0 = `std::thread::available_parallelism()`.
    pub threads: usize,
    /// Compressed bytes per chunk; 0 = choose from `expected_output` (about 1 MiB of output
    /// per chunk), else 1 MiB.
    pub chunk_size: usize,
    /// Uncompressed size when known (zip headers carry it). Used to size chunks and to
    /// bound memory; never trusted for correctness.
    pub expected_output: Option<u64>,
}

/// What a finished decode produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub output_len: u64,
    /// CRC-32 (zip/gzip polynomial) of all output.
    pub crc32: u32,
    /// Compressed bytes consumed, up to and including the final block.
    pub input_used: u64,
}

#[derive(Debug)]
pub enum Error {
    /// Not valid DEFLATE, or truncated.
    Data(String),
    /// The sink returned an error.
    Sink(io::Error),
    /// `cancel` was set.
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Data(s) => write!(f, "Damaged: {s}"),
            Error::Sink(e) => write!(f, "write: {e}"),
            Error::Cancelled => write!(f, "Cancelled"),
        }
    }
}

impl std::error::Error for Error {}

/// Output a chunk aims for when the chunk size is derived from `expected_output`. Measured
/// on an 8-core laptop: about 1 MiB keeps each worker's buffers cache-sized and the pool
/// warm; 8 MiB chunks were up to 40% slower on text-like data, whose markers never die out.
const TARGET_CHUNK_OUTPUT: u64 = 1 << 20;
const MIN_AUTO_CHUNK: usize = 128 << 10;
const MAX_AUTO_CHUNK: usize = 16 << 20;
const DEFAULT_CHUNK: usize = 1 << 20;
/// Most output one worker produces for one chunk before handing back what it has
/// (lowered to 8x the expected chunk output when `expected_output` is known).
const CHUNK_OUTPUT_CAP: usize = 64 << 20;
const MIN_CHUNK_OUTPUT_CAP: usize = 4 << 20;

/// The chunk size `inflate` uses for `input_len` compressed bytes with these options.
pub fn chunk_size_for(input_len: usize, opts: &Options) -> usize {
    if opts.chunk_size > 0 {
        return opts.chunk_size;
    }
    match opts.expected_output {
        Some(out) if out > 0 => {
            let c = (input_len as u128 * TARGET_CHUNK_OUTPUT as u128 / out as u128) as usize;
            c.clamp(MIN_AUTO_CHUNK, MAX_AUTO_CHUNK)
        }
        _ => DEFAULT_CHUNK,
    }
}

/// Decode `input` (one complete raw DEFLATE stream) on several threads. Output goes to
/// `sink` strictly in order, in pieces, always from the calling thread. Safe to call from
/// inside a rayon worker and from several threads at once (uses its own threads).
pub fn inflate(
    input: &[u8],
    opts: &Options,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> Result<Summary, Error> {
    let threads = match opts.threads {
        0 => std::thread::available_parallelism().map_or(1, |n| n.get()),
        t => t,
    };
    let chunk = chunk_size_for(input.len(), opts).max(1);
    let n = input.len().div_ceil(chunk);
    if n <= 1 {
        return inflate_serial(input, cancel, sink);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let mut bounds: Vec<u64> = (0..n).map(|k| (k * chunk) as u64 * 8).collect();
    bounds.push(input.len() as u64 * 8);
    let workers = threads.min(n).max(1);
    // Chunks in flight beyond the one being stitched. Measured on 8 cores / 16 threads: half the
    // worker count keeps full speed while holding about 300 MB instead of about 750 MB (2x workers).
    let ahead = (workers / 2).max(2);
    let cap = match opts.expected_output {
        Some(e) if e > 0 => {
            let per_chunk = (e as u128 * chunk as u128 / input.len() as u128).min(usize::MAX as u128) as usize;
            per_chunk.saturating_mul(8).clamp(MIN_CHUNK_OUTPUT_CAP, CHUNK_OUTPUT_CAP)
        }
        _ => CHUNK_OUTPUT_CAP,
    };
    let chunk_out = match opts.expected_output {
        Some(e) if e > 0 => (e as u128 * chunk as u128 / input.len() as u128).min(cap as u128) as usize,
        _ => chunk.saturating_mul(3).min(cap),
    };
    let plan = parallel::Plan {
        chunk_out,
        bounds,
        workers,
        cap,
        ahead,
        budget: (ahead * (4 << 20)).max(32 << 20),
    };
    let mut out = serial::Out::new(sink);
    let end = parallel::run(input, plan, cancel, &mut out)?;
    Ok(Summary { output_len: out.total, crc32: out.crc(), input_used: end.div_ceil(8) })
}

/// Single-threaded decode (reference and fallback).
pub fn inflate_serial(
    input: &[u8],
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> Result<Summary, Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let mut out = serial::Out::new(sink);
    let mut inf = inflate::Inflater::new(input, 0);
    let mut buf = Vec::new();
    let (end, _) = serial::decode_range(&mut inf, &mut buf, 0, u64::MAX, &mut out, cancel)?;
    Ok(Summary { output_len: out.total, crc32: out.crc(), input_used: end.div_ceil(8) })
}
