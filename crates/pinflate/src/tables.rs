//! Canonical Huffman decode tables (RFC 1951 section 3.2.2).
//!
//! Every table is a primary table indexed by the next `ROOT` input bits (LSB first, so the
//! index is the bit-reversed code) plus second-level subtables for longer codes, built the
//! way zlib's `inflate_table` does. Tables are fixed-size, power-of-two arrays so lookups
//! with a masked index need no bounds checks.
//!
//! Entry layout (u32), literal/length table:
//! - bits 0..6   bits to consume (code length, plus extra bits for lengths)
//! - bits 8..12  code length alone (lengths), or subtable index bits (pointers)
//! - bits 16..   literal byte, length base, or subtable start
//! - bit 31 `L_LIT`, bit 30 `L_EXC` (end of block, subtable pointer or invalid code),
//!   bit 29 `L_EOB`, bit 28 `L_SUB`.
//!
//! Distance table: same low fields, bit 31 `D_EXC` (pointer or invalid), bit 14 `D_SUB`.

pub(crate) const LIT_ROOT: u32 = 11;
pub(crate) const LIT_SIZE: usize = 4096;
pub(crate) const LIT_ROOT_MASK: usize = (1 << LIT_ROOT) - 1;
pub(crate) const DIST_ROOT: u32 = 8;
pub(crate) const DIST_SIZE: usize = 512;
pub(crate) const DIST_ROOT_MASK: usize = (1 << DIST_ROOT) - 1;
pub(crate) const PRE_ROOT: u32 = 7;
pub(crate) const PRE_SIZE: usize = 128;

pub(crate) const L_LIT: u32 = 1 << 31;
pub(crate) const L_EXC: u32 = 1 << 30;
pub(crate) const L_EOB: u32 = 1 << 29;
pub(crate) const L_SUB: u32 = 1 << 28;
pub(crate) const D_EXC: u32 = 1 << 31;
pub(crate) const D_SUB: u32 = 1 << 14;

pub(crate) type LitTable = [u32; LIT_SIZE];
pub(crate) type DistTable = [u32; DIST_SIZE];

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Pre,
    Lit,
    Dist,
}

impl Kind {
    fn root(self) -> u32 {
        match self {
            Kind::Pre => PRE_ROOT,
            Kind::Lit => LIT_ROOT,
            Kind::Dist => DIST_ROOT,
        }
    }

    fn invalid(self) -> u32 {
        match self {
            Kind::Pre => 0,
            Kind::Lit => L_EXC,
            Kind::Dist => D_EXC,
        }
    }

    /// Entry for `sym` whose code has `len` bits left at this table level.
    fn leaf(self, sym: u32, len: u32) -> u32 {
        match self {
            Kind::Pre => (sym << 8) | len,
            Kind::Lit => {
                if sym < 256 {
                    L_LIT | (sym << 16) | len
                } else if sym == 256 {
                    L_EXC | L_EOB | len
                } else if sym < 286 {
                    let i = (sym - 257) as usize;
                    (LEN_BASE[i] << 16) | (len << 8) | (len + LEN_EXTRA[i])
                } else {
                    // 286 and 287 exist only in the fixed code and are invalid there.
                    L_EXC | len
                }
            }
            Kind::Dist => {
                if sym < 30 {
                    let i = sym as usize;
                    (DIST_BASE[i] << 16) | (len << 8) | (len + DIST_EXTRA[i])
                } else {
                    D_EXC | len
                }
            }
        }
    }

    fn pointer(self, start: u32, bits: u32, root: u32) -> u32 {
        match self {
            Kind::Pre => 0,
            Kind::Lit => L_EXC | L_SUB | (start << 16) | (bits << 8) | root,
            Kind::Dist => D_EXC | D_SUB | (start << 16) | (bits << 8) | root,
        }
    }
}

/// Build a decode table for code lengths `lens` (each 0..=15). Same acceptance rules as
/// zlib: oversubscribed codes are rejected; incomplete codes are rejected except a single
/// one-bit code for literal/length and distance; an all-zero distance code is accepted (any
/// distance then fails to decode).
pub(crate) fn build(lens: &[u8], kind: Kind, table: &mut [u32]) -> Result<(), ()> {
    let root = kind.root();
    let primary = 1usize << root;
    let mut count = [0u16; 16];
    for &l in lens {
        count[(l & 15) as usize] += 1;
    }
    count[0] = 0;
    let mut max = 15usize;
    while max >= 1 && count[max] == 0 {
        max -= 1;
    }
    if max == 0 {
        if kind == Kind::Dist {
            table[..primary].fill(kind.invalid());
            return Ok(());
        }
        return Err(());
    }
    let mut min = 1usize;
    while count[min] == 0 {
        min += 1;
    }
    let mut left: i32 = 1;
    for &c in &count[1..] {
        left <<= 1;
        left -= c as i32;
        if left < 0 {
            return Err(());
        }
    }
    if left > 0 && (kind == Kind::Pre || max != 1) {
        return Err(());
    }
    if left > 0 {
        table[..primary].fill(kind.invalid());
    }

    // Symbols sorted by (length, symbol) = canonical code order.
    let mut offs = [0u16; 16];
    for len in 1..15 {
        offs[len + 1] = offs[len] + count[len];
    }
    let mut sorted = [0u16; 320];
    for (sym, &l) in lens.iter().enumerate() {
        if l != 0 {
            let l = (l & 15) as usize;
            sorted[offs[l] as usize] = sym as u16;
            offs[l] += 1;
        }
    }

    let root = root as usize;
    let mask = (1u32 << root) - 1;
    let mut huff: u32 = 0; // bit-reversed code of the current symbol
    let mut si = 0usize;
    let mut len = min;
    let mut drop = 0usize;
    let mut curr = root;
    let mut base = 0usize;
    let mut next = primary;
    let mut low = u32::MAX;
    loop {
        let sym = sorted[si] as u32;
        let e = kind.leaf(sym, (len - drop) as u32);
        let incr = 1usize << (len - drop);
        let fill = 1usize << curr;
        let mut idx = (huff >> drop) as usize;
        while idx < fill {
            table[base + idx] = e;
            idx += incr;
        }
        let mut inc = 1u32 << (len - 1);
        while huff & inc != 0 {
            inc >>= 1;
        }
        if inc != 0 {
            huff &= inc - 1;
            huff += inc;
        } else {
            huff = 0;
        }
        si += 1;
        count[len] -= 1;
        if count[len] == 0 {
            if len == max {
                break;
            }
            len = (lens[sorted[si] as usize] & 15) as usize;
        }
        if len > root && (huff & mask) != low {
            if drop == 0 {
                drop = root;
            }
            curr = len - drop;
            let mut room: i32 = 1 << curr;
            while curr + drop < max {
                room -= count[curr + drop] as i32;
                if room <= 0 {
                    break;
                }
                curr += 1;
                room <<= 1;
            }
            let size = 1usize << curr;
            if next + size > table.len() {
                return Err(());
            }
            base = next;
            next += size;
            low = huff & mask;
            table[low as usize] = kind.pointer(base as u32, curr as u32, root as u32);
        }
    }
    Ok(())
}

pub(crate) struct Fixed {
    pub lit: Box<LitTable>,
    pub dist: Box<DistTable>,
}

pub(crate) fn fixed() -> &'static Fixed {
    static FIXED: std::sync::OnceLock<Fixed> = std::sync::OnceLock::new();
    FIXED.get_or_init(|| {
        let mut lens = [0u8; 288];
        lens[..144].fill(8);
        lens[144..256].fill(9);
        lens[256..280].fill(7);
        lens[280..].fill(8);
        let mut lit = Box::new([0u32; LIT_SIZE]);
        build(&lens, Kind::Lit, &mut lit[..]).expect("fixed literal code");
        let mut dist = Box::new([0u32; DIST_SIZE]);
        build(&[5u8; 32], Kind::Dist, &mut dist[..]).expect("fixed distance code");
        Fixed { lit, dist }
    })
}
