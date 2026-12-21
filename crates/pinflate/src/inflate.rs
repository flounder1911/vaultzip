//! The decoder core: bit reader, block state machine and the Huffman hot loop.
//!
//! The output buffer is generic over `Sym`: `u8` for ordinary output and `u16` for
//! "marker" output, where 0..=255 are bytes and 256 + i stands for byte i of a 32 KiB
//! window that is not known yet. Back-references are plain copies either way, so the
//! caller makes marker mode work by putting 32768 marker symbols in front of the output.

use crate::tables::{
    self, DIST_ROOT_MASK, D_EXC, D_SUB, DistTable, Kind, L_EOB, L_EXC, L_LIT, L_SUB, LIT_ROOT_MASK,
    LitTable, PRE_SIZE,
};

/// Room the Huffman loop needs past the write position: three literals, the longest
/// match and the over-copy of the wide match copier.
pub(crate) const MARGIN: usize = 3 + 258 + 32;

pub(crate) const E_TRUNCATED: &str = "the data ends before the stream does";
const E_BLOCK_TYPE: &str = "invalid block type";
const E_STORED_LEN: &str = "invalid stored block lengths";
const E_TOO_MANY: &str = "too many length or distance symbols";
const E_CODE_LENGTHS: &str = "invalid code lengths set";
const E_REPEAT: &str = "invalid bit length repeat";
const E_NO_EOB: &str = "invalid code -- missing end-of-block";
const E_LIT_SET: &str = "invalid literal/lengths set";
const E_DIST_SET: &str = "invalid distances set";
const E_LIT_CODE: &str = "invalid literal/length code";
const E_DIST_CODE: &str = "invalid distance code";
const E_TOO_FAR: &str = "invalid distance too far back";

pub(crate) type DResult<T> = Result<T, &'static str>;

/// An output symbol: a byte, or a byte-or-marker.
pub(crate) trait Sym: Copy + Default + Send + Sync + 'static {
    fn lit(b: u8) -> Self;
    fn copy_bytes(src: &[u8], dst: &mut [Self]);
}

impl Sym for u8 {
    #[inline(always)]
    fn lit(b: u8) -> Self {
        b
    }
    #[inline(always)]
    fn copy_bytes(src: &[u8], dst: &mut [Self]) {
        dst.copy_from_slice(src);
    }
}

impl Sym for u16 {
    #[inline(always)]
    fn lit(b: u8) -> Self {
        b as u16
    }
    #[inline(always)]
    fn copy_bytes(src: &[u8], dst: &mut [Self]) {
        for (d, &s) in dst.iter_mut().zip(src) {
            *d = s as u16;
        }
    }
}

/// LSB-first bit reader with a 64-bit buffer. Past the end of the input it reads zeros;
/// callers detect truncation by comparing `bit_pos()` with the input length.
#[derive(Clone)]
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// Next byte to load (may run past `data.len()` while zeros are fed).
    pos: usize,
    buf: u64,
    /// Valid bits in `buf` (0..=63). Bits above `cnt` are zero or the true next input bits.
    cnt: u32,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8], bit: u64) -> Self {
        let mut r = BitReader { data, pos: 0, buf: 0, cnt: 0 };
        r.seek(bit);
        r
    }

    pub(crate) fn seek(&mut self, bit: u64) {
        let byte = (bit >> 3).min(self.data.len() as u64 + 8) as usize;
        self.pos = byte;
        self.buf = 0;
        self.cnt = 0;
        self.refill();
        let skip = (bit - (byte as u64) * 8).min(56) as u32;
        self.consume(skip);
    }

    #[inline(always)]
    pub(crate) fn bit_pos(&self) -> u64 {
        (self.pos as u64) * 8 - self.cnt as u64
    }

    #[inline(always)]
    pub(crate) fn overrun(&self) -> bool {
        self.bit_pos() > (self.data.len() as u64) * 8
    }

    #[inline(always)]
    pub(crate) fn refill(&mut self) {
        if let Some(w) = self.data.get(self.pos..self.pos + 8) {
            let w = u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]);
            self.buf |= w << self.cnt;
            self.pos += ((63 - self.cnt) >> 3) as usize;
            self.cnt |= 56;
        } else {
            self.refill_slow();
        }
    }

    #[cold]
    fn refill_slow(&mut self) {
        while self.cnt < 56 {
            let b = self.data.get(self.pos).copied().unwrap_or(0);
            self.buf |= (b as u64) << self.cnt;
            self.pos += 1;
            self.cnt += 8;
        }
    }

    /// Take `n` bits (n <= cnt, n <= 32).
    #[inline(always)]
    pub(crate) fn bits(&mut self, n: u32) -> u32 {
        let v = (self.buf & ((1u64 << n) - 1)) as u32;
        self.consume(n);
        v
    }

    #[inline(always)]
    pub(crate) fn consume(&mut self, n: u32) {
        self.buf >>= n;
        self.cnt -= n;
    }

    /// Drop the bits up to the next byte boundary and empty the buffer; returns the byte
    /// position that follows.
    fn align(&mut self) -> usize {
        let byte = self.bit_pos().div_ceil(8) as usize;
        self.pos = byte;
        self.buf = 0;
        self.cnt = 0;
        byte
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Header,
    Stored(u32),
    Huff,
}

/// Why `Inflater::run` returned.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Event {
    /// A block ended; `bit_pos()` is the next block's start, `last()` says if it was final.
    BlockEnd,
    /// The output slice is (nearly) full; call again with more room.
    Full,
}

pub(crate) struct Inflater<'a> {
    pub(crate) br: BitReader<'a>,
    state: State,
    last: bool,
    fixed: bool,
    lit: Box<LitTable>,
    dist: Box<DistTable>,
    lens: [u8; 320],
}

impl<'a> Inflater<'a> {
    pub(crate) fn new(data: &'a [u8], bit: u64) -> Self {
        Inflater {
            br: BitReader::new(data, bit),
            state: State::Header,
            last: false,
            fixed: false,
            lit: Box::new([0; tables::LIT_SIZE]),
            dist: Box::new([0; tables::DIST_SIZE]),
            lens: [0; 320],
        }
    }

    /// Start over at a block header at `bit`.
    pub(crate) fn reset(&mut self, bit: u64) {
        self.br.seek(bit);
        self.state = State::Header;
        self.last = false;
    }

    pub(crate) fn bit_pos(&self) -> u64 {
        self.br.bit_pos()
    }

    /// Whether the block that just ended had BFINAL set.
    pub(crate) fn last(&self) -> bool {
        self.last
    }

    /// Parse the block header at the current position (used by the block finder to validate
    /// a candidate). Leaves the inflater ready to decode that block.
    pub(crate) fn header(&mut self) -> DResult<()> {
        self.read_header(true)
    }

    /// Decode into `out[*o..]` until a block ends or the slice is nearly full. Back-references
    /// may reach down to `out[hist]`.
    pub(crate) fn run<T: Sym>(&mut self, out: &mut [T], o: &mut usize, hist: usize) -> DResult<Event> {
        loop {
            match self.state {
                State::Header => self.read_header(false)?,
                State::Stored(left) => {
                    if left == 0 {
                        self.state = State::Header;
                        return Ok(Event::BlockEnd);
                    }
                    let room = out.len() - *o;
                    if room == 0 {
                        return Ok(Event::Full);
                    }
                    let data = self.br.data;
                    let pos = self.br.pos;
                    let avail = data.len().saturating_sub(pos);
                    if avail == 0 {
                        return Err(E_TRUNCATED);
                    }
                    let n = (left as usize).min(room).min(avail);
                    T::copy_bytes(&data[pos..pos + n], &mut out[*o..*o + n]);
                    self.br.pos = pos + n;
                    *o += n;
                    self.state = State::Stored(left - n as u32);
                }
                State::Huff => {
                    let fixed = tables::fixed();
                    let (lit, dist): (&LitTable, &DistTable) =
                        if self.fixed { (&*fixed.lit, &*fixed.dist) } else { (&*self.lit, &*self.dist) };
                    let ev = huffman(&mut self.br, lit, dist, out, o, hist)?;
                    if ev == Event::BlockEnd {
                        if self.br.overrun() {
                            return Err(E_TRUNCATED);
                        }
                        self.state = State::Header;
                    }
                    return Ok(ev);
                }
            }
        }
    }

    /// `quick`: validating a guessed block start; give up on oversubscribed code lengths as
    /// soon as they appear (the true-position path keeps zlib's order of errors).
    fn read_header(&mut self, quick: bool) -> DResult<()> {
        let br = &mut self.br;
        br.refill();
        let h = br.bits(3);
        self.last = h & 1 != 0;
        match h >> 1 {
            0 => {
                let p = br.align();
                let d = br.data;
                if p + 4 > d.len() {
                    return Err(E_TRUNCATED);
                }
                let len = u16::from_le_bytes([d[p], d[p + 1]]);
                let nlen = u16::from_le_bytes([d[p + 2], d[p + 3]]);
                if len != !nlen {
                    return Err(E_STORED_LEN);
                }
                br.pos = p + 4;
                self.state = State::Stored(len as u32);
            }
            1 => {
                if br.overrun() {
                    return Err(E_TRUNCATED);
                }
                self.fixed = true;
                self.state = State::Huff;
            }
            2 => {
                self.read_dynamic(quick)?;
                self.fixed = false;
                self.state = State::Huff;
            }
            _ => return Err(E_BLOCK_TYPE),
        }
        Ok(())
    }

    fn read_dynamic(&mut self, quick: bool) -> DResult<()> {
        const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
        let br = &mut self.br;
        br.refill();
        let nlit = br.bits(5) as usize + 257;
        let ndist = br.bits(5) as usize + 1;
        let ncode = br.bits(4) as usize + 4;
        if nlit > 286 || ndist > 30 {
            return Err(E_TOO_MANY);
        }
        let mut pre_lens = [0u8; 19];
        for &slot in &ORDER[..ncode] {
            br.refill();
            pre_lens[slot] = br.bits(3) as u8;
        }
        let mut pre = [0u32; PRE_SIZE];
        tables::build(&pre_lens, Kind::Pre, &mut pre).map_err(|_| E_CODE_LENGTHS)?;

        let total = nlit + ndist;
        let lens = &mut self.lens;
        let mut i = 0usize;
        // Kraft sums (units of 2^-15) of the literal/length and distance lengths so far.
        let (mut kl, mut kd) = (0usize, 0usize);
        while i < total {
            br.refill();
            let e = pre[(br.buf & (PRE_SIZE as u64 - 1)) as usize];
            br.consume(e & 0xff);
            let sym = e >> 8;
            let (val, rep) = match sym {
                0..=15 => (sym as u8, 1),
                16 => {
                    if i == 0 {
                        return Err(E_REPEAT);
                    }
                    (lens[i - 1], 3 + br.bits(2) as usize)
                }
                17 => (0, 3 + br.bits(3) as usize),
                _ => (0, 11 + br.bits(7) as usize),
            };
            if i + rep > total {
                return Err(E_REPEAT);
            }
            lens[i..i + rep].fill(val);
            if quick && val != 0 {
                let in_lit = (i + rep).min(nlit).saturating_sub(i);
                kl += in_lit << (15 - val);
                kd += (rep - in_lit) << (15 - val);
                if kl > 1 << 15 || kd > 1 << 15 {
                    return Err(E_LIT_SET);
                }
            }
            i += rep;
        }
        if br.overrun() {
            return Err(E_TRUNCATED);
        }
        if lens[256] == 0 {
            return Err(E_NO_EOB);
        }
        tables::build(&lens[..nlit], Kind::Lit, &mut self.lit[..]).map_err(|_| E_LIT_SET)?;
        tables::build(&lens[nlit..total], Kind::Dist, &mut self.dist[..]).map_err(|_| E_DIST_SET)?;
        Ok(())
    }
}

/// Copy a match of `len` symbols from `dist` back. May write up to 32 bytes past the end
/// of the match (the caller keeps `MARGIN` room).
#[inline(always)]
fn copy_match<T: Sym>(out: &mut [T], o: usize, dist: usize, len: usize) {
    let src = o - dist;
    if dist >= 16 {
        let end = o + len;
        let mut s = src;
        let mut d = o;
        loop {
            let w: [T; 16] = out[s..s + 16].try_into().unwrap_or([T::default(); 16]);
            out[d..d + 16].copy_from_slice(&w);
            s += 16;
            d += 16;
            if d >= end {
                break;
            }
        }
    } else if dist >= 8 {
        let end = o + len;
        let mut s = src;
        let mut d = o;
        loop {
            let w: [T; 8] = out[s..s + 8].try_into().unwrap_or([T::default(); 8]);
            out[d..d + 8].copy_from_slice(&w);
            s += 8;
            d += 8;
            if d >= end {
                break;
            }
        }
    } else if dist == 1 {
        let v = out[src];
        out[o..o + len].fill(v);
    } else {
        // Period `dist` pattern: copy in doubling runs whose length stays a multiple of dist.
        let mut done = 0;
        while done < len {
            let n = (o + done - src).min(len - done);
            out.copy_within(src..src + n, o + done);
            done += n;
        }
    }
}

/// The Huffman block loop. Returns at end of block (EOB consumed) or when fewer than
/// `MARGIN` slots are left in `out`.
#[inline(never)]
fn huffman<T: Sym>(
    br: &mut BitReader<'_>,
    lit: &LitTable,
    dist: &DistTable,
    out: &mut [T],
    op: &mut usize,
    hist: usize,
) -> DResult<Event> {
    let data = br.data;
    let mut pos = br.pos;
    let mut buf = br.buf;
    let mut cnt = br.cnt;
    let mut o = *op;

    macro_rules! save {
        () => {
            br.pos = pos;
            br.buf = buf;
            br.cnt = cnt;
            *op = o;
        };
    }
    // Entries keep the bit count in their low 6 bits, so the shift can take the entry as is.
    macro_rules! consume {
        ($e:expr) => {{
            buf = buf.wrapping_shr($e);
            cnt -= $e & 63;
        }};
    }
    macro_rules! refill_fast {
        () => {{
            let w = &data[pos..pos + 8];
            let w = u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]);
            buf |= w << cnt;
            pos += ((63 - cnt) >> 3) as usize;
            cnt |= 56;
        }};
    }
    macro_rules! refill_any {
        () => {{
            if let Some(w) = data.get(pos..pos + 8) {
                let w = u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]);
                buf |= w << cnt;
                pos += ((63 - cnt) >> 3) as usize;
                cnt |= 56;
            } else {
                while cnt < 56 {
                    let b = data.get(pos).copied().unwrap_or(0);
                    buf |= (b as u64) << cnt;
                    pos += 1;
                    cnt += 8;
                }
            }
        }};
    }
    // Value of a length/distance entry: base plus extra bits taken from `saved`.
    macro_rules! value {
        ($e:expr, $saved:expr) => {{
            let total = $e & 63;
            let code = ($e >> 8) & 15;
            (($e >> 16) & 0x7fff) as usize
                + ((($saved as u32) & ((1u32 << total) - 1)) >> code) as usize
        }};
    }

    // Fast loop: enough input for wide refills and enough output for any symbol group.
    let in_fast_end = data.len().saturating_sub(32);
    let out_fast_end = out.len().saturating_sub(MARGIN);
    while pos < in_fast_end && o < out_fast_end {
        refill_fast!();
        let mut e = lit[buf as usize & LIT_ROOT_MASK];
        if e & L_LIT != 0 {
            consume!(e);
            out[o] = T::lit((e >> 16) as u8);
            o += 1;
            e = lit[buf as usize & LIT_ROOT_MASK];
            if e & L_LIT != 0 {
                consume!(e);
                out[o] = T::lit((e >> 16) as u8);
                o += 1;
                e = lit[buf as usize & LIT_ROOT_MASK];
                if e & L_LIT != 0 {
                    consume!(e);
                    out[o] = T::lit((e >> 16) as u8);
                    o += 1;
                    continue;
                }
            }
        }
        if e & L_EXC != 0 {
            if e & L_SUB != 0 {
                consume!(e);
                let sub = (e >> 16) as usize + (buf as usize & ((1usize << ((e >> 8) & 15)) - 1));
                e = lit[sub & (tables::LIT_SIZE - 1)];
                if e & L_LIT != 0 {
                    consume!(e);
                    out[o] = T::lit((e >> 16) as u8);
                    o += 1;
                    continue;
                }
                if e & L_EXC != 0 {
                    if e & L_EOB != 0 {
                        consume!(e);
                        save!();
                        return Ok(Event::BlockEnd);
                    }
                    save!();
                    return Err(E_LIT_CODE);
                }
            } else if e & L_EOB != 0 {
                consume!(e);
                save!();
                return Ok(Event::BlockEnd);
            } else {
                save!();
                return Err(E_LIT_CODE);
            }
        }
        // Length, then distance.
        let saved = buf;
        consume!(e);
        let len = value!(e, saved);
        refill_fast!();
        let mut d = dist[buf as usize & DIST_ROOT_MASK];
        if d & D_EXC != 0 {
            if d & D_SUB == 0 {
                save!();
                return Err(E_DIST_CODE);
            }
            consume!(d);
            let sub = (d >> 16) as usize + (buf as usize & ((1usize << ((d >> 8) & 15)) - 1));
            d = dist[sub & (tables::DIST_SIZE - 1)];
            if d & D_EXC != 0 {
                save!();
                return Err(E_DIST_CODE);
            }
        }
        let saved = buf;
        consume!(d);
        let distance = value!(d, saved);
        if distance > o - hist {
            save!();
            return Err(E_TOO_FAR);
        }
        copy_match(out, o, distance, len);
        o += len;
    }

    // Careful loop: near the end of the input (zero-fed) or of the output.
    let end_bits = data.len() as u64 * 8;
    loop {
        if o + MARGIN > out.len() {
            save!();
            return Ok(Event::Full);
        }
        if (pos as u64) * 8 - cnt as u64 > end_bits {
            save!();
            return Err(E_TRUNCATED);
        }
        refill_any!();
        let mut e = lit[buf as usize & LIT_ROOT_MASK];
        if e & L_SUB != 0 {
            consume!(e);
            let sub = (e >> 16) as usize + (buf as usize & ((1usize << ((e >> 8) & 15)) - 1));
            e = lit[sub & (tables::LIT_SIZE - 1)];
        }
        if e & L_LIT != 0 {
            consume!(e);
            out[o] = T::lit((e >> 16) as u8);
            o += 1;
            continue;
        }
        if e & L_EXC != 0 {
            if e & L_EOB != 0 {
                consume!(e);
                save!();
                return Ok(Event::BlockEnd);
            }
            save!();
            return Err(E_LIT_CODE);
        }
        let saved = buf;
        consume!(e);
        let len = value!(e, saved);
        refill_any!();
        let mut d = dist[buf as usize & DIST_ROOT_MASK];
        if d & D_EXC != 0 {
            if d & D_SUB == 0 {
                save!();
                return Err(E_DIST_CODE);
            }
            consume!(d);
            let sub = (d >> 16) as usize + (buf as usize & ((1usize << ((d >> 8) & 15)) - 1));
            d = dist[sub & (tables::DIST_SIZE - 1)];
            if d & D_EXC != 0 {
                save!();
                return Err(E_DIST_CODE);
            }
        }
        let saved = buf;
        consume!(d);
        let distance = value!(d, saved);
        if distance > o - hist {
            save!();
            return Err(E_TOO_FAR);
        }
        copy_match(out, o, distance, len);
        o += len;
    }
}
