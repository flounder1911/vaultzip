//! Index and name listing (de)serialization with strict bounds checks.
use crate::layout::*;
use crate::util::safe_entry_path;
use crate::FormatError;
use vaultzip_codec::Codec;

pub const NO_MTIME: i64 = i64::MIN;

#[derive(Debug, Clone)]
pub struct EntryRec {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
    pub attrs: u32,
    pub first_frame: u64,
    pub frame_count: u32,
    pub hash: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct FrameRec {
    pub offset: u64,
    pub packed: u32,
    pub raw: u32,
    pub codec: u8,
    pub level: i8,
    pub dict_id: u32,
    pub hash: [u8; 32],
}

pub fn serialize_index(entries: &[EntryRec], frames: &[FrameRec]) -> Vec<u8> {
    let path_bytes: usize = entries.iter().map(|e| e.path.len()).sum();
    let mut v = Vec::with_capacity(16 + entries.len() * 80 + path_bytes + frames.len() * 56);
    v.extend_from_slice(b"VZIX");
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&[0u8; 10]);
    for e in entries {
        v.extend_from_slice(&(e.path.len() as u32).to_le_bytes());
        v.push(e.is_dir as u8);
        v.extend_from_slice(&[0u8; 3]);
        v.extend_from_slice(&e.size.to_le_bytes());
        v.extend_from_slice(&e.mtime.to_le_bytes());
        v.extend_from_slice(&e.attrs.to_le_bytes());
        v.extend_from_slice(&[0u8; 4]);
        v.extend_from_slice(&e.first_frame.to_le_bytes());
        v.extend_from_slice(&e.frame_count.to_le_bytes());
        v.extend_from_slice(&[0u8; 4]);
        v.extend_from_slice(&e.hash);
        v.extend_from_slice(e.path.as_bytes());
    }
    for f in frames {
        v.extend_from_slice(&f.offset.to_le_bytes());
        v.extend_from_slice(&f.packed.to_le_bytes());
        v.extend_from_slice(&f.raw.to_le_bytes());
        v.push(f.codec);
        v.push(f.level as u8);
        v.extend_from_slice(&[0u8; 2]);
        v.extend_from_slice(&f.dict_id.to_le_bytes());
        v.extend_from_slice(&f.hash);
    }
    v
}

struct Cur<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], FormatError> {
        let end = self.p.checked_add(n).filter(|&e| e <= self.b.len());
        match end {
            Some(e) => {
                let s = &self.b[self.p..e];
                self.p = e;
                Ok(s)
            }
            None => corrupt("the index ends unexpectedly"),
        }
    }
    fn u32(&mut self) -> Result<u32, FormatError> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> Result<u64, FormatError> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn i64(&mut self) -> Result<i64, FormatError> { Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
}

pub fn parse_index(raw: &[u8], entry_count: u64, frame_count: u64) -> Result<(Vec<EntryRec>, Vec<FrameRec>), FormatError> {
    let mut c = Cur { b: raw, p: 0 };
    if c.take(4)? != b"VZIX" {
        return corrupt("the index isn't in a format this version understands");
    }
    let ver = u16::from_le_bytes(c.take(2)?.try_into().unwrap());
    if ver != 1 {
        return corrupt("the index has an unknown version");
    }
    c.take(10)?;
    let mut entries = Vec::with_capacity((entry_count as usize).min(raw.len() / 80 + 1));
    for _ in 0..entry_count {
        let path_len = c.u32()? as usize;
        let kind = c.take(4)?[0];
        let size = c.u64()?;
        let mtime = c.i64()?;
        let attrs = c.u32()?;
        c.take(4)?;
        let first_frame = c.u64()?;
        let frame_count = c.u32()?;
        c.take(4)?;
        let hash: [u8; 32] = c.take(32)?.try_into().unwrap();
        if path_len > MAX_PATH_BYTES {
            return corrupt("a file name in the index is too long");
        }
        let path = match std::str::from_utf8(c.take(path_len)?) {
            Ok(s) => s.to_string(),
            Err(_) => return corrupt("a file name in the index isn't valid text"),
        };
        if kind > 1 {
            return corrupt("the index has an unknown entry kind");
        }
        entries.push(EntryRec { path, is_dir: kind == 1, size, mtime, attrs, first_frame, frame_count, hash });
    }
    let mut frames = Vec::with_capacity((frame_count as usize).min(raw.len() / 56 + 1));
    for _ in 0..frame_count {
        let offset = c.u64()?;
        let packed = c.u32()?;
        let rawl = c.u32()?;
        let b = c.take(4)?;
        let (codec, level) = (b[0], b[1] as i8);
        let dict_id = c.u32()?;
        let hash: [u8; 32] = c.take(32)?.try_into().unwrap();
        frames.push(FrameRec { offset, packed, raw: rawl, codec, level, dict_id, hash });
    }
    if c.p != raw.len() {
        return corrupt("the index has extra bytes at the end");
    }
    Ok((entries, frames))
}

/// Cross-check entries against frames and the file layout.
pub fn validate_index(
    entries: &[EntryRec],
    frames: &[FrameRec],
    chunk_size: u32,
    data_start: u64,
    index_offset: u64,
    header_dict_id: u32,
) -> Result<(), FormatError> {
    let mut next_frame = 0u64;
    for (i, e) in entries.iter().enumerate() {
        if !safe_entry_path(&e.path) {
            return Err(FormatError::Corrupt(format!("entry {} has an unsafe name and was refused", i + 1)));
        }
        if e.is_dir {
            if e.frame_count != 0 || e.size != 0 {
                return corrupt("a folder in the index has data");
            }
            continue;
        }
        if e.first_frame != next_frame {
            return corrupt("the file table doesn't match the data layout");
        }
        let end = next_frame + e.frame_count as u64;
        if end > frames.len() as u64 {
            return corrupt("a file claims data blocks that don't exist");
        }
        let mut sum = 0u64;
        for f in &frames[next_frame as usize..end as usize] {
            sum += f.raw as u64;
        }
        if sum != e.size {
            return corrupt("a file's size doesn't match its data blocks");
        }
        next_frame = end;
    }
    if next_frame != frames.len() as u64 {
        return corrupt("some data blocks belong to no file");
    }
    let mut pos = data_start;
    for f in frames {
        if f.offset != pos {
            return corrupt("the data blocks aren't laid out as the index says");
        }
        if f.raw > chunk_size || f.packed as u64 > max_packed(f.raw) {
            return corrupt("a data block is larger than allowed");
        }
        if Codec::from_u8(f.codec).is_none() {
            return corrupt("a data block uses an unknown compression method");
        }
        if f.dict_id != 0 && f.dict_id != header_dict_id {
            return corrupt("a data block needs a dictionary the archive doesn't have");
        }
        pos += FRAME_HEADER_SIZE as u64 + f.packed as u64;
    }
    if pos != index_offset {
        return corrupt("the data blocks don't end where the index begins");
    }
    Ok(())
}

#[allow(dead_code)]
pub struct ListEntry {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
}

pub fn serialize_listing(entries: &[EntryRec]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(b"VZLS");
    v.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        v.extend_from_slice(&(e.path.len() as u32).to_le_bytes());
        v.push(e.is_dir as u8);
        v.extend_from_slice(&[0u8; 3]);
        v.extend_from_slice(&e.size.to_le_bytes());
        v.extend_from_slice(&e.mtime.to_le_bytes());
        v.extend_from_slice(e.path.as_bytes());
    }
    v
}

pub fn parse_listing(raw: &[u8]) -> Result<Vec<ListEntry>, FormatError> {
    let mut c = Cur { b: raw, p: 0 };
    if c.take(4)? != b"VZLS" {
        return corrupt("the name listing isn't in a format this version understands");
    }
    let n = c.u32()? as usize;
    if n as u64 > MAX_ENTRIES || n > raw.len() / 24 {
        return corrupt("the name listing is too large");
    }
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let len = c.u32()? as usize;
        let kind = c.take(4)?[0];
        let size = c.u64()?;
        let mtime = c.i64()?;
        if len > MAX_PATH_BYTES {
            return corrupt("a name in the listing is too long");
        }
        let path = String::from_utf8_lossy(c.take(len)?).into_owned();
        out.push(ListEntry { path, is_dir: kind == 1, size, mtime });
    }
    Ok(out)
}
