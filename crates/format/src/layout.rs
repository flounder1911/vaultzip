//! Byte-exact structures from SPEC.md.
use crate::FormatError;
use vaultzip_crypto::blake3;

pub const MAGIC: [u8; 8] = [0x89, b'V', b'Z', b'I', b'P', 0x0D, 0x0A, 0x1A];
pub const TRAILER_MAGIC: [u8; 8] = [b'V', b'Z', b'I', b'P', b'E', b'N', b'D', 0x1A];
pub const FRAME_MAGIC: [u8; 4] = *b"VZFR";
pub const HEADER_SIZE: usize = 256;
pub const FRAME_HEADER_SIZE: usize = 64;
pub const TRAILER_SIZE: usize = 160;
pub const VERSION_MAJOR: u16 = 1;
pub const VERSION_MINOR: u16 = 0;
pub const WRITER: &str = "VaultZip 1.0";

pub const FLAG_ENCRYPTED: u32 = 1;
pub const FLAG_NAMES_HIDDEN: u32 = 2;
pub const FLAG_DICT: u32 = 4;
pub const FLAG_LISTING: u32 = 8;

pub const FRAME_SEALED: u8 = 1;
pub const FRAME_HASH: u8 = 2;

pub const MAX_CHUNK_SIZE: u32 = 64 << 20;
pub const MAX_INDEX_RAW: u64 = 1 << 30;
pub const MAX_ENTRIES: u64 = 8_000_000;
pub const MAX_FRAMES: u64 = 16_000_000;
pub const MAX_PATH_BYTES: usize = 32_000;
pub const MAX_DICT: u32 = 16 << 20;
pub const DICT_NONCE_COUNTER: u64 = u64::MAX;
pub const TAG_LEN: u64 = 16;

pub fn corrupt<T>(msg: &str) -> Result<T, FormatError> {
    Err(FormatError::Corrupt(msg.to_string()))
}

pub fn max_packed(raw: u32) -> u64 {
    raw as u64 + raw as u64 / 8 + 4096 + TAG_LEN
}

fn u16_at(b: &[u8], o: usize) -> u16 { u16::from_le_bytes(b[o..o + 2].try_into().unwrap()) }
fn u32_at(b: &[u8], o: usize) -> u32 { u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) }
fn u64_at(b: &[u8], o: usize) -> u64 { u64::from_le_bytes(b[o..o + 8].try_into().unwrap()) }
fn i64_at(b: &[u8], o: usize) -> i64 { i64::from_le_bytes(b[o..o + 8].try_into().unwrap()) }

#[derive(Debug, Clone)]
pub struct Header {
    pub major: u16,
    pub minor: u16,
    pub flags: u32,
    pub header_len: u32,
    pub codec: u8,
    pub level: i8,
    pub aead: u8,
    pub kdf: u8,
    pub chunk_size: u32,
    pub created: i64,
    pub writer: String,
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub salt: [u8; 16],
    pub key_check: [u8; 16],
    pub data_nonce: [u8; 24],
    pub index_nonce: [u8; 24],
    pub dict_id: u32,
    pub dict_stored_len: u32,
    pub dict_raw_len: u32,
    pub digest: [u8; 32],
    /// True when the stored digest matches the bytes.
    pub digest_ok: bool,
}

impl Header {
    pub fn encrypted(&self) -> bool { self.flags & FLAG_ENCRYPTED != 0 }
    pub fn names_hidden(&self) -> bool { self.flags & FLAG_NAMES_HIDDEN != 0 }
    pub fn has_listing(&self) -> bool { self.flags & FLAG_LISTING != 0 }

    pub fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut b = [0u8; HEADER_SIZE];
        b[0..8].copy_from_slice(&MAGIC);
        b[8..10].copy_from_slice(&self.major.to_le_bytes());
        b[10..12].copy_from_slice(&self.minor.to_le_bytes());
        b[12..16].copy_from_slice(&self.flags.to_le_bytes());
        b[16..20].copy_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
        b[20] = self.codec;
        b[21] = self.level as u8;
        b[22] = self.aead;
        b[23] = self.kdf;
        b[24..28].copy_from_slice(&self.chunk_size.to_le_bytes());
        b[32..40].copy_from_slice(&self.created.to_le_bytes());
        let w = self.writer.as_bytes();
        let n = w.len().min(24);
        b[56..56 + n].copy_from_slice(&w[..n]);
        b[80..84].copy_from_slice(&self.m_cost.to_le_bytes());
        b[84..88].copy_from_slice(&self.t_cost.to_le_bytes());
        b[88..92].copy_from_slice(&self.p_cost.to_le_bytes());
        b[96..112].copy_from_slice(&self.salt);
        b[112..128].copy_from_slice(&self.key_check);
        b[128..152].copy_from_slice(&self.data_nonce);
        b[152..176].copy_from_slice(&self.index_nonce);
        b[176..180].copy_from_slice(&self.dict_id.to_le_bytes());
        b[180..184].copy_from_slice(&self.dict_stored_len.to_le_bytes());
        b[184..188].copy_from_slice(&self.dict_raw_len.to_le_bytes());
        let d = blake3(&b[..224]);
        b[224..256].copy_from_slice(&d);
        b
    }

    /// Parse without judging the digest or limits (see `validate`). Magic must already match.
    pub fn decode(b: &[u8; HEADER_SIZE]) -> Header {
        let wend = b[56..80].iter().position(|&c| c == 0).unwrap_or(24);
        let digest: [u8; 32] = b[224..256].try_into().unwrap();
        Header {
            major: u16_at(b, 8),
            minor: u16_at(b, 10),
            flags: u32_at(b, 12),
            header_len: u32_at(b, 16),
            codec: b[20],
            level: b[21] as i8,
            aead: b[22],
            kdf: b[23],
            chunk_size: u32_at(b, 24),
            created: i64_at(b, 32),
            writer: String::from_utf8_lossy(&b[56..56 + wend]).into_owned(),
            m_cost: u32_at(b, 80),
            t_cost: u32_at(b, 84),
            p_cost: u32_at(b, 88),
            salt: b[96..112].try_into().unwrap(),
            key_check: b[112..128].try_into().unwrap(),
            data_nonce: b[128..152].try_into().unwrap(),
            index_nonce: b[152..176].try_into().unwrap(),
            dict_id: u32_at(b, 176),
            dict_stored_len: u32_at(b, 180),
            dict_raw_len: u32_at(b, 184),
            digest,
            digest_ok: blake3(&b[..224]) == digest,
        }
    }

    /// Limits that make the rest of the file safe to read.
    pub fn validate(&self, file_size: u64) -> Result<(), FormatError> {
        if !self.digest_ok {
            return corrupt("the header's checksum doesn't match, so the header was changed or damaged");
        }
        if self.header_len as usize != HEADER_SIZE {
            return corrupt("the header has an unexpected size");
        }
        if self.chunk_size == 0 || self.chunk_size > MAX_CHUNK_SIZE {
            return corrupt("the header's block size is out of range");
        }
        if vaultzip_codec::Codec::from_u8(self.codec).is_none() {
            return corrupt("the header names an unknown compression method");
        }
        if self.encrypted() {
            if vaultzip_crypto::AeadKind::from_u8(self.aead).is_none() {
                return corrupt("the header names an unknown cipher");
            }
            if self.kdf != 1 {
                return corrupt("the header names an unknown key derivation");
            }
        }
        if self.dict_stored_len > MAX_DICT || self.dict_raw_len > MAX_DICT {
            return corrupt("the dictionary size is out of range");
        }
        if (self.dict_stored_len == 0) != (self.flags & FLAG_DICT == 0) {
            return corrupt("the dictionary flag and size disagree");
        }
        if HEADER_SIZE as u64 + self.dict_stored_len as u64 + TRAILER_SIZE as u64 > file_size {
            return corrupt("the file is too short for its header");
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FrameHeader {
    pub entry: u32,
    pub chunk: u32,
    pub codec: u8,
    pub level: i8,
    pub flags: u8,
    pub raw_len: u32,
    pub packed_len: u32,
    pub dict_id: u32,
    pub hash: [u8; 32],
}

impl FrameHeader {
    pub fn encode(&self) -> [u8; FRAME_HEADER_SIZE] {
        let mut b = [0u8; FRAME_HEADER_SIZE];
        b[0..4].copy_from_slice(&FRAME_MAGIC);
        b[4..8].copy_from_slice(&self.entry.to_le_bytes());
        b[8..12].copy_from_slice(&self.chunk.to_le_bytes());
        b[12] = self.codec;
        b[13] = self.level as u8;
        b[14] = self.flags;
        b[16..20].copy_from_slice(&self.raw_len.to_le_bytes());
        b[20..24].copy_from_slice(&self.packed_len.to_le_bytes());
        b[24..28].copy_from_slice(&self.dict_id.to_le_bytes());
        b[28..60].copy_from_slice(&self.hash);
        let c = blake3(&b[..60]);
        b[60..64].copy_from_slice(&c[..4]);
        b
    }

    /// (header, checksum_ok). None when the magic is wrong.
    pub fn decode(b: &[u8]) -> Option<(FrameHeader, bool)> {
        if b.len() < FRAME_HEADER_SIZE || b[0..4] != FRAME_MAGIC {
            return None;
        }
        let ok = blake3(&b[..60])[..4] == b[60..64];
        Some((
            FrameHeader {
                entry: u32_at(b, 4),
                chunk: u32_at(b, 8),
                codec: b[12],
                level: b[13] as i8,
                flags: b[14],
                raw_len: u32_at(b, 16),
                packed_len: u32_at(b, 20),
                dict_id: u32_at(b, 24),
                hash: b[28..60].try_into().unwrap(),
            },
            ok,
        ))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Trailer {
    pub index_offset: u64,
    pub index_len: u64,
    pub index_raw_len: u64,
    pub entry_count: u64,
    pub frame_count: u64,
    pub listing_offset: u64,
    pub listing_len: u64,
    pub listing_raw_len: u64,
    pub total_raw: u64,
    pub index_digest: [u8; 32],
    pub listing_digest: [u8; 32],
}

impl Trailer {
    pub fn encode(&self) -> [u8; TRAILER_SIZE] {
        let mut b = [0u8; TRAILER_SIZE];
        let nums = [
            self.index_offset, self.index_len, self.index_raw_len, self.entry_count, self.frame_count,
            self.listing_offset, self.listing_len, self.listing_raw_len, self.total_raw,
        ];
        for (i, n) in nums.iter().enumerate() {
            b[i * 8..i * 8 + 8].copy_from_slice(&n.to_le_bytes());
        }
        b[80..112].copy_from_slice(&self.index_digest);
        b[112..144].copy_from_slice(&self.listing_digest);
        let c = blake3(&b[..144]);
        b[144..152].copy_from_slice(&c[..8]);
        b[152..160].copy_from_slice(&TRAILER_MAGIC);
        b
    }

    /// None when the magic is wrong; the bool says whether the checksum matched.
    pub fn decode(b: &[u8; TRAILER_SIZE]) -> Option<(Trailer, bool)> {
        if b[152..160] != TRAILER_MAGIC {
            return None;
        }
        let ok = blake3(&b[..144])[..8] == b[144..152];
        Some((
            Trailer {
                index_offset: u64_at(b, 0),
                index_len: u64_at(b, 8),
                index_raw_len: u64_at(b, 16),
                entry_count: u64_at(b, 24),
                frame_count: u64_at(b, 32),
                listing_offset: u64_at(b, 40),
                listing_len: u64_at(b, 48),
                listing_raw_len: u64_at(b, 56),
                total_raw: u64_at(b, 64),
                index_digest: b[80..112].try_into().unwrap(),
                listing_digest: b[112..144].try_into().unwrap(),
            },
            ok,
        ))
    }

    /// Check every offset against the file layout. `data_start` = end of header + dictionary.
    pub fn validate(&self, file_size: u64, data_start: u64, listing_expected: bool) -> Result<(), FormatError> {
        let tstart = file_size - TRAILER_SIZE as u64;
        if self.index_offset < data_start {
            return corrupt("the index starts inside the header");
        }
        let iend = self.index_offset.checked_add(self.index_len);
        if iend.is_none() || self.index_len == 0 {
            return corrupt("the index size is invalid");
        }
        let iend = iend.unwrap();
        if listing_expected {
            if self.listing_offset != iend || self.listing_len == 0 || self.listing_offset.checked_add(self.listing_len) != Some(tstart) {
                return corrupt("the name listing doesn't line up with the rest of the file");
            }
        } else if iend != tstart || self.listing_len != 0 {
            return corrupt("the index doesn't end where the trailer begins");
        }
        if self.entry_count > MAX_ENTRIES || self.frame_count > MAX_FRAMES {
            return corrupt("the archive claims more entries than this version supports");
        }
        if self.frame_count.saturating_mul(FRAME_HEADER_SIZE as u64) > self.index_offset - data_start {
            return corrupt("the archive claims more data blocks than fit in the file");
        }
        if self.index_raw_len > MAX_INDEX_RAW
            || self.index_raw_len > self.index_len.saturating_mul(64).saturating_add(65536)
            || self.index_raw_len < 16 + self.entry_count * 80 + self.frame_count * 56
        {
            return corrupt("the index size is out of range");
        }
        if listing_expected && self.listing_raw_len > self.listing_len.saturating_mul(64).saturating_add(65536).min(MAX_INDEX_RAW) {
            return corrupt("the name listing size is out of range");
        }
        Ok(())
    }
}
