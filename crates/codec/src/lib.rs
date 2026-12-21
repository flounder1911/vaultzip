//! VaultZip codecs: one call compresses or restores one frame (a chunk of up to a few MiB).
//!
//! Every compress/decompress emits a `tracing` event on target `vaultzip::codec` with the codec,
//! level, raw size, packed size and dictionary id, so a subscriber can audit every frame.
#![deny(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::fmt;

/// Stored in each frame header as its `u8` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Codec {
    Store = 0,
    Zstd = 1,
    Lz4 = 2,
}

impl Codec {
    /// "store" / "zstd" / "lz4".
    pub fn name(self) -> &'static str {
        match self {
            Codec::Store => "store",
            Codec::Zstd => "zstd",
            Codec::Lz4 => "lz4",
        }
    }
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Codec::Store),
            1 => Some(Codec::Zstd),
            2 => Some(Codec::Lz4),
            _ => None,
        }
    }
    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "store" => Some(Codec::Store),
            "zstd" => Some(Codec::Zstd),
            "lz4" => Some(Codec::Lz4),
            _ => None,
        }
    }
    /// zstd 3, lz4 0 (lz4 has no levels here), store 0.
    pub fn default_level(self) -> i32 {
        match self {
            Codec::Zstd => 3,
            _ => 0,
        }
    }
    /// zstd 1..=22 (negative fast levels allowed down to -7), lz4 and store 0..=0.
    pub fn clamp_level(self, level: i32) -> i32 {
        match self {
            Codec::Zstd => level.clamp(-7, 22),
            _ => 0,
        }
    }
}

/// What one frame turned into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameInfo {
    pub codec: Codec,
    pub level: i32,
    pub raw_len: u64,
    pub packed_len: u64,
    /// zstd dictionary id the frame was made with, if any.
    pub dict_id: Option<u32>,
}

fn trace_frame(op: &str, info: &FrameInfo) {
    tracing::trace!(
        target: "vaultzip::codec",
        codec = info.codec.name(),
        level = info.level,
        raw = info.raw_len,
        packed = info.packed_len,
        dict_id = ?info.dict_id,
        op = op,
    );
}

fn info(codec: Codec, level: i32, raw: usize, packed: usize, dict_id: Option<u32>) -> FrameInfo {
    FrameInfo { codec, level, raw_len: raw as u64, packed_len: packed as u64, dict_id }
}

fn store(input: &[u8]) -> (Vec<u8>, FrameInfo) {
    let fi = info(Codec::Store, 0, input.len(), input.len(), None);
    (input.to_vec(), fi)
}

/// Compress one frame with exactly `codec` at `level`.
pub fn compress(codec: Codec, level: i32, input: &[u8]) -> Result<(Vec<u8>, FrameInfo), CodecError> {
    let level = codec.clamp_level(level);
    let out = match codec {
        Codec::Store => input.to_vec(),
        Codec::Zstd => zstd::bulk::compress(input, level).map_err(|e| CodecError::Internal(e.to_string()))?,
        Codec::Lz4 => lz4_flex::block::compress(input),
    };
    let fi = info(codec, level, input.len(), out.len(), None);
    trace_frame("compress", &fi);
    Ok((out, fi))
}

/// Like `compress`, but falls back to `Codec::Store` when the input looks incompressible
/// (`looks_compressible` is false) or when the packed result is not smaller than the input.
pub fn compress_auto(codec: Codec, level: i32, input: &[u8]) -> Result<(Vec<u8>, FrameInfo), CodecError> {
    if codec != Codec::Store && looks_compressible(input) {
        let (out, fi) = compress(codec, level, input)?;
        if out.len() < input.len() {
            return Ok((out, fi));
        }
    }
    let (out, fi) = store(input);
    trace_frame("compress", &fi);
    Ok((out, fi))
}

fn check_len(got: usize, raw_len: usize) -> Result<(), CodecError> {
    if got != raw_len {
        return Err(CodecError::SizeMismatch { expected: raw_len as u64, got: got as u64 });
    }
    Ok(())
}

/// Restore one frame. Never allocates more than `raw_len`, and fails with `SizeMismatch` when the
/// output is not exactly `raw_len` bytes (guards against decompression bombs and damage).
pub fn decompress(codec: Codec, input: &[u8], raw_len: usize) -> Result<Vec<u8>, CodecError> {
    let out = match codec {
        Codec::Store => {
            check_len(input.len(), raw_len)?;
            input.to_vec()
        }
        Codec::Zstd => {
            let mut d = zstd::bulk::Decompressor::new().map_err(|e| CodecError::Internal(e.to_string()))?;
            zstd_run(&mut d, input, raw_len)?
        }
        Codec::Lz4 => {
            let mut buf = vec![0u8; raw_len];
            let n = lz4_flex::block::decompress_into(input, &mut buf).map_err(lz4_err(raw_len))?;
            check_len(n, raw_len)?;
            buf
        }
    };
    trace_frame("decompress", &info(codec, 0, raw_len, input.len(), None));
    Ok(out)
}

fn lz4_err(raw_len: usize) -> impl Fn(lz4_flex::block::DecompressError) -> CodecError {
    move |e| match e {
        // Output buffer too small: the frame holds more than it claims.
        lz4_flex::block::DecompressError::OutputTooSmall { .. } => CodecError::SizeMismatch { expected: raw_len as u64, got: raw_len as u64 + 1 },
        other => CodecError::Corrupt(other.to_string()),
    }
}

fn zstd_run(d: &mut zstd::bulk::Decompressor<'_>, input: &[u8], raw_len: usize) -> Result<Vec<u8>, CodecError> {
    // Capacity is exactly raw_len, so a frame that holds more fails instead of growing.
    match d.decompress(input, raw_len) {
        Ok(v) => {
            check_len(v.len(), raw_len)?;
            Ok(v)
        }
        Err(e) => {
            // zstd reports "Destination buffer is too small" when the frame is larger than claimed.
            let msg = e.to_string();
            if msg.contains("too small") {
                Err(CodecError::SizeMismatch { expected: raw_len as u64, got: raw_len as u64 + 1 })
            } else {
                Err(CodecError::Corrupt(msg))
            }
        }
    }
}

const SAMPLE_SLICES: usize = 16;
const SAMPLE_SLICE_LEN: usize = 4096;

/// Cheap sampled check (byte entropy over up to 64 KiB spread through the input).
/// False for data that is already compressed or encrypted (entropy above ~7.6 bits/byte).
pub fn looks_compressible(input: &[u8]) -> bool {
    if input.len() < 64 {
        return true;
    }
    let mut hist = [0u32; 256];
    let mut total = 0u64;
    if input.len() <= SAMPLE_SLICES * SAMPLE_SLICE_LEN {
        for &b in input {
            hist[b as usize] += 1;
        }
        total = input.len() as u64;
    } else {
        let stride = (input.len() - SAMPLE_SLICE_LEN) / (SAMPLE_SLICES - 1);
        for k in 0..SAMPLE_SLICES {
            let start = k * stride;
            for &b in &input[start..start + SAMPLE_SLICE_LEN] {
                hist[b as usize] += 1;
            }
            total += SAMPLE_SLICE_LEN as u64;
        }
    }
    let t = total as f64;
    let entropy: f64 = hist.iter().filter(|&&c| c > 0).map(|&c| {
        let p = c as f64 / t;
        -p * p.log2()
    }).sum();
    entropy < 7.6
}

/// A trained zstd dictionary (for many small, similar files).
#[derive(Clone)]
pub struct Dictionary {
    pub id: u32,
    pub bytes: Vec<u8>,
}

const ZSTD_DICT_MAGIC: [u8; 4] = [0x37, 0xA4, 0x30, 0xEC];

/// Dictionary id stored in a zstd dictionary (`None` for raw-content dictionaries).
pub fn dictionary_id(bytes: &[u8]) -> Option<u32> {
    if bytes.len() >= 8 && bytes[..4] == ZSTD_DICT_MAGIC {
        Some(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]))
    } else {
        None
    }
}

/// Train a zstd dictionary of at most `max_size` bytes from `samples`.
/// Returns `Ok(None)` when there is too little material to be worth it.
pub fn train_dictionary(samples: &[&[u8]], max_size: usize) -> Result<Option<Dictionary>, CodecError> {
    let material: usize = samples.iter().map(|s| s.len()).sum();
    if samples.len() < 8 || material < 4096 || max_size < 256 {
        return Ok(None);
    }
    let bytes = match zstd::dict::from_samples(samples, max_size) {
        Ok(b) => b,
        // Too little or too uniform data for the trainer: not worth a dictionary.
        Err(_) => return Ok(None),
    };
    match dictionary_id(&bytes) {
        Some(id) => Ok(Some(Dictionary { id, bytes })),
        None => Ok(None),
    }
}

/// zstd with a dictionary. Falls back to Store like `compress_auto`.
pub fn compress_with_dict(level: i32, dict: &Dictionary, input: &[u8]) -> Result<(Vec<u8>, FrameInfo), CodecError> {
    let level = Codec::Zstd.clamp_level(level);
    // Small, similar inputs are the point of a dictionary, so skip the entropy gate and just compare sizes.
    let mut c = zstd::bulk::Compressor::with_dictionary(level, &dict.bytes).map_err(|e| CodecError::Internal(e.to_string()))?;
    let out = c.compress(input).map_err(|e| CodecError::Internal(e.to_string()))?;
    if out.len() < input.len() {
        let fi = info(Codec::Zstd, level, input.len(), out.len(), Some(dict.id));
        trace_frame("compress", &fi);
        return Ok((out, fi));
    }
    let (out, fi) = store(input);
    trace_frame("compress", &fi);
    Ok((out, fi))
}

/// Restore a frame made by `compress_with_dict`. Same size guard as `decompress`.
pub fn decompress_with_dict(dict: &Dictionary, input: &[u8], raw_len: usize) -> Result<Vec<u8>, CodecError> {
    let mut d = zstd::bulk::Decompressor::with_dictionary(&dict.bytes).map_err(|e| CodecError::Internal(e.to_string()))?;
    let out = zstd_run(&mut d, input, raw_len)?;
    trace_frame("decompress", &info(Codec::Zstd, 0, raw_len, input.len(), Some(dict.id)));
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    Corrupt(String),
    SizeMismatch { expected: u64, got: u64 },
    Unsupported(u8),
    Internal(String),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodecError::Corrupt(m) => write!(f, "damaged compressed data: {m}"),
            CodecError::SizeMismatch { expected, got } => write!(f, "frame size mismatch: expected {expected} bytes, got {got}"),
            CodecError::Unsupported(c) => write!(f, "unknown codec {c}"),
            CodecError::Internal(m) => write!(f, "codec error: {m}"),
        }
    }
}
impl std::error::Error for CodecError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(n: usize, mut x: u64) -> Vec<u8> {
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 24) as u8 }).collect()
    }
    fn text(n: usize) -> Vec<u8> {
        let w = ["alpha", "beta", "gamma", "vault", "zip", "archive", "frame", "chunk", "the", "of"];
        let mut s = String::new();
        let mut x = 12345u32;
        while s.len() < n {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            s.push_str(w[(x >> 16) as usize % w.len()]);
            s.push(' ');
        }
        s.truncate(n);
        s.into_bytes()
    }

    #[test]
    fn roundtrip_all_codecs() {
        let inputs: Vec<Vec<u8>> = vec![text(100_000), vec![0u8; 100_000], rng(100_000, 99), vec![], vec![7], text(63)];
        for codec in [Codec::Store, Codec::Zstd, Codec::Lz4] {
            for inp in &inputs {
                let (p, fi) = compress(codec, codec.default_level(), inp).unwrap();
                assert_eq!(fi.codec, codec);
                assert_eq!(fi.raw_len, inp.len() as u64);
                assert_eq!(fi.packed_len, p.len() as u64);
                assert_eq!(decompress(codec, &p, inp.len()).unwrap(), *inp, "{codec:?} {}", inp.len());
                let (p, fi) = compress_auto(codec, codec.default_level(), inp).unwrap();
                assert_eq!(decompress(fi.codec, &p, inp.len()).unwrap(), *inp);
            }
        }
    }

    #[test]
    fn auto_stores_random_and_compresses_text() {
        let r = rng(200_000, 5);
        assert!(!looks_compressible(&r));
        for c in [Codec::Zstd, Codec::Lz4] {
            let (p, fi) = compress_auto(c, 3, &r).unwrap();
            assert_eq!((fi.codec, fi.level, fi.dict_id), (Codec::Store, 0, None));
            assert_eq!(p, r);
            let t = text(200_000);
            assert!(looks_compressible(&t));
            let (p, fi) = compress_auto(c, 3, &t).unwrap();
            assert_eq!(fi.codec, c);
            assert!(p.len() < t.len() / 2);
        }
        assert!(looks_compressible(&rng(63, 1)));
        assert!(looks_compressible(&[]));
        assert!(!looks_compressible(&rng(2000, 3)));
    }

    #[test]
    fn size_mismatch_and_bombs() {
        let t = text(50_000);
        for c in [Codec::Store, Codec::Zstd, Codec::Lz4] {
            let (p, _) = compress(c, 3, &t).unwrap();
            // frame holds more than claimed
            assert!(matches!(decompress(c, &p, 100), Err(CodecError::SizeMismatch { .. })), "{c:?} smaller");
            // frame holds less than claimed
            assert!(matches!(decompress(c, &p, t.len() + 10), Err(CodecError::SizeMismatch { .. })), "{c:?} larger");
            assert_eq!(decompress(c, &p, t.len()).unwrap(), t);
        }
        // a 100 MB zero bomb claiming 1 KiB
        let bomb = vec![0u8; 100 << 20];
        let (p, _) = compress(Codec::Zstd, 1, &bomb).unwrap();
        assert!(matches!(decompress(Codec::Zstd, &p, 1024), Err(CodecError::SizeMismatch { .. })));
        let (p, _) = compress(Codec::Lz4, 0, &bomb).unwrap();
        assert!(matches!(decompress(Codec::Lz4, &p, 1024), Err(CodecError::SizeMismatch { .. })));
    }

    #[test]
    fn garbage_is_corrupt_not_panic() {
        let g = rng(5000, 77);
        for c in [Codec::Zstd, Codec::Lz4] {
            assert!(decompress(c, &g, 10_000).is_err());
            assert!(decompress(c, &[], 10).is_err());
            let (mut p, _) = compress(c, 3, &text(20_000)).unwrap();
            let n = p.len();
            p[n / 2] ^= 0xFF;
            p.truncate(n - 3);
            let _ = decompress(c, &p, 20_000); // must not panic
        }
        assert!(matches!(decompress(Codec::Zstd, &g, 10_000), Err(CodecError::Corrupt(_))));
        assert!(matches!(decompress(Codec::Zstd, &[], 0), Err(CodecError::Corrupt(_)) | Err(CodecError::Internal(_))) || decompress(Codec::Zstd, &[], 0).is_ok());
    }

    #[test]
    fn levels_and_names() {
        assert_eq!(Codec::Zstd.clamp_level(100), 22);
        assert_eq!(Codec::Zstd.clamp_level(-100), -7);
        assert_eq!(Codec::Zstd.clamp_level(5), 5);
        assert_eq!(Codec::Lz4.clamp_level(9), 0);
        assert_eq!(Codec::Store.clamp_level(-3), 0);
        assert_eq!(Codec::Zstd.default_level(), 3);
        assert_eq!(Codec::from_name("ZSTD"), Some(Codec::Zstd));
        assert_eq!(Codec::from_name("Lz4"), Some(Codec::Lz4));
        assert_eq!(Codec::from_name("store"), Some(Codec::Store));
        assert_eq!(Codec::from_name("rar"), None);
        assert_eq!(Codec::from_u8(2), Some(Codec::Lz4));
        assert_eq!(Codec::from_u8(3), None);
        // out-of-range level is clamped and reported
        let (_, fi) = compress(Codec::Zstd, 999, b"hello hello hello hello").unwrap();
        assert_eq!(fi.level, 22);
        for l in [-7, 1, 9, 19] {
            let t = text(30_000);
            let (p, _) = compress(Codec::Zstd, l, &t).unwrap();
            assert_eq!(decompress(Codec::Zstd, &p, t.len()).unwrap(), t);
        }
    }

    fn json_samples() -> Vec<Vec<u8>> {
        (0..200).map(|i| format!(
            "{{\"id\":{i},\"name\":\"user{i}\",\"email\":\"user{i}@example.com\",\"active\":{},\"roles\":[\"reader\",\"writer\"],\"profile\":{{\"city\":\"Town{}\",\"score\":{}}}}}",
            i % 2 == 0, i % 17, i * 31 % 1000).into_bytes()).collect()
    }

    #[test]
    fn dictionary_roundtrip() {
        let owned = json_samples();
        let refs: Vec<&[u8]> = owned.iter().map(|v| v.as_slice()).collect();
        let d = train_dictionary(&refs, 4096).unwrap().expect("dictionary");
        assert_eq!(Some(d.id), dictionary_id(&d.bytes));
        assert!(d.bytes.len() <= 4096);
        let mut with = 0usize;
        let mut without = 0usize;
        for s in owned.iter().take(50) {
            let (p, fi) = compress_with_dict(3, &d, s).unwrap();
            assert_eq!(fi.dict_id, Some(d.id));
            assert_eq!(fi.codec, Codec::Zstd);
            assert_eq!(decompress_with_dict(&d, &p, s.len()).unwrap(), *s);
            assert!(matches!(decompress_with_dict(&d, &p, 5), Err(CodecError::SizeMismatch { .. })));
            with += p.len();
            without += compress(Codec::Zstd, 3, s).unwrap().0.len();
        }
        assert!(with < without, "dict {with} vs plain {without}");
    }

    #[test]
    fn dictionary_too_little_material() {
        let few: Vec<&[u8]> = vec![b"aaaa"; 5];
        assert!(train_dictionary(&few, 4096).unwrap().is_none());
        let small: Vec<&[u8]> = vec![b"abcdefgh"; 20];
        assert!(train_dictionary(&small, 4096).unwrap().is_none());
        assert!(train_dictionary(&[], 4096).unwrap().is_none());
    }

    #[test]
    #[ignore = "throughput measurement; run with --release -- --ignored --nocapture"]
    fn throughput() {
        let mut data = Vec::new();
        let mut i = 0u64;
        while data.len() < 64 << 20 {
            data.extend_from_slice(format!("2026-12-20T10:{:02}:{:02}Z INFO request id={} path=/api/v{}/items/{} status={} took={}ms\n",
                i % 60, i % 59, i * 7919 % 100003, i % 3, i % 977, 200 + (i % 4) * 100, i % 250).as_bytes());
            i += 1;
        }
        data.truncate(64 << 20);
        let mb = data.len() as f64 / 1e6;
        for (c, l) in [(Codec::Zstd, 3), (Codec::Lz4, 0)] {
            let frames: Vec<&[u8]> = data.chunks(1 << 20).collect();
            let t = std::time::Instant::now();
            let packed: Vec<Vec<u8>> = frames.iter().map(|f| compress(c, l, f).unwrap().0).collect();
            let ct = t.elapsed().as_secs_f64();
            let psz: usize = packed.iter().map(|p| p.len()).sum();
            let t = std::time::Instant::now();
            for (p, f) in packed.iter().zip(&frames) {
                assert_eq!(decompress(c, p, f.len()).unwrap().len(), f.len());
            }
            let dt = t.elapsed().as_secs_f64();
            println!("{} level {l}: compress {:.0} MB/s, decompress {:.0} MB/s, ratio {:.2}", c.name(), mb / ct, mb / dt, mb * 1e6 / psz as f64);
        }
    }
}
