//! Finds plausible block starts at arbitrary bit offsets (the speculative part).
//!
//! Candidates are non-final dynamic-Huffman headers that validate completely (field ranges,
//! complete precode, code lengths that decode without overrun and form valid codes with an
//! end-of-block code) and non-final stored blocks with zero padding and LEN == !NLEN.
//! Fixed-Huffman blocks have no checkable header, so they are never candidates.

use crate::inflate::Inflater;

/// Kraft sum (in units of 2^-7) of four 3-bit precode lengths.
static KRAFT4: [u16; 4096] = {
    let mut t = [0u16; 4096];
    let mut i = 0;
    while i < 4096 {
        let mut s = 0u16;
        let mut k = 0;
        while k < 4 {
            let l = (i >> (3 * k)) & 7;
            if l != 0 {
                s += 128 >> l;
            }
            k += 1;
        }
        t[i] = s;
        i += 1;
    }
    t
};

/// At least 57 valid bits starting at `bit` (zeros past the end of `data`).
#[inline(always)]
pub(crate) fn peek(data: &[u8], bit: u64) -> u64 {
    let byte = (bit >> 3) as usize;
    let w = match data.get(byte..byte + 8) {
        Some(s) => u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]),
        None => {
            let mut b = [0u8; 8];
            for (i, v) in b.iter_mut().enumerate() {
                *v = data.get(byte + i).copied().unwrap_or(0);
            }
            u64::from_le_bytes(b)
        }
    };
    w >> (bit & 7)
}

/// First candidate block start in `[from, to)`. Returns `(lo, hi)`: every start in that range
/// decodes identically (a range only for stored blocks, whose zero header bits and padding
/// can begin anywhere in a few bits). `None` if there is none or `stop()` says so.
pub(crate) fn find(
    data: &[u8],
    from: u64,
    to: u64,
    inf: &mut Inflater<'_>,
    stop: &dyn Fn() -> bool,
) -> Option<(u64, u64)> {
    let to = to.min(data.len() as u64 * 8);
    if from >= to {
        return None;
    }
    // One 64-bit load per byte covers its 8 bit offsets; cheap tests run on all 8 at once
    // and only the survivors are looked at one by one.
    let mut byte = from / 8;
    let end = to.div_ceil(8);
    while byte < end {
        if byte & 0xfff == 0 && stop() {
            return None;
        }
        let base = byte * 8;
        let x = peek(data, base);
        let nx = !x;
        // Bit k of each mask is about the header at offset k. BFINAL = 0 and a zero low BTYPE bit.
        let z2 = nx & (nx >> 1);
        // Dynamic (BTYPE bits 0, 1), HLIT <= 29, HDIST <= 29 (30 and 31 have their top four bits set).
        let hlit_bad = (x >> 4) & (x >> 5) & (x >> 6) & (x >> 7);
        let hdist_bad = (x >> 9) & (x >> 10) & (x >> 11) & (x >> 12);
        let mut dynamic = z2 & (x >> 2) & !hlit_bad & !hdist_bad & 0xff;
        // Stored (BTYPE 0) with zero padding up to the byte boundary: offsets 0..=5 end in this
        // byte, 6 and 7 in the next. `smear` sets every bit at or below the highest set bit.
        let smear = |mut v: u64| {
            v |= v >> 1;
            v |= v >> 2;
            v |= v >> 4;
            v |= v >> 8;
            v
        };
        let pad_ok = (!(smear(x & 0xff) >> 3) & 0x3f) | (!(smear(x & 0xffff) >> 3) & 0xc0);
        let mut stored = z2 & (nx >> 2) & pad_ok & 0xff;
        if base < from {
            let keep = 0xff << (from - base);
            dynamic &= keep;
            stored &= keep;
        }
        if base + 8 > to {
            let keep = (1u64 << (to - base)) - 1;
            dynamic &= keep;
            stored &= keep;
        }
        let mut cands = dynamic | stored;
        while cands != 0 {
            let k = cands.trailing_zeros() as u64;
            cands &= cands - 1;
            let b = base + k;
            if dynamic >> k & 1 != 0 {
                // The precode must be complete (Kraft sum 1), then the whole header must parse.
                let ncode = ((x >> (k + 13)) & 15) as u32 + 4;
                let m = peek(data, b + 17) & ((1u64 << (3 * ncode)) - 1);
                let kraft = KRAFT4[(m & 0xfff) as usize]
                    + KRAFT4[((m >> 12) & 0xfff) as usize]
                    + KRAFT4[((m >> 24) & 0xfff) as usize]
                    + KRAFT4[((m >> 36) & 0xfff) as usize]
                    + KRAFT4[((m >> 48) & 0xfff) as usize];
                if kraft == 128 {
                    inf.reset(b);
                    if inf.header().is_ok() {
                        return Some((b, b));
                    }
                }
            } else {
                // LEN == !NLEN at the next byte boundary.
                let q = (b + 3).div_ceil(8) as usize;
                if let Some(h) = data.get(q..q + 4)
                    && h[0] == !h[2]
                    && h[1] == !h[3]
                {
                    return Some((b, q as u64 * 8 - 3));
                }
            }
        }
        byte += 1;
    }
    None
}
