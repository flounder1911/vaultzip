//! Byte-level inspection of every format the engine reads, in the shared
//! `InspectReport` schema. Nothing here trusts the file: every read is bounds
//! checked, sizes are clamped, and anything that does not add up becomes a
//! warning or a `gap` region instead of a panic.

use super::*;
use memmap2::Mmap;
use vaultzip_format::{ChunkInfo, EncryptionInfo, Field, InspectReport, MAX_CHUNKS, Region, Totals, magic_of};

/// Most decompressed bytes read to find entries inside a compressed tar.
const TAR_SCAN_CAP: u64 = 2 << 30;
/// Most warnings of one kind that are listed.
const WARN_CAP: usize = 20;

/// Inspect any archive VaultZip can open.
pub fn inspect_archive(path: &Path, password: Option<&str>) -> Result<InspectReport, String> {
    let fmt = detect(path)?;
    let pw = password.filter(|s| !s.is_empty());
    if fmt == Format::Vzip {
        return vaultzip_format::inspect(path, pw).map_err(|e| e.code());
    }
    let file = File::open(path).map_err(|e| format!("Can't open {}: {e}", path.display()))?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let mut b = Builder::new(path, size);
    if size == 0 {
        b.warn("The file is empty.");
        return Ok(b.finish());
    }
    // SAFETY: read-only map; a concurrent writer can at worst produce odd numbers in the report.
    let map = unsafe { Mmap::map(&file) }.map_err(|e| format!("Can't read the archive: {e}"))?;
    let data: &[u8] = &map;
    b.rep.magic_hex = magic_of(data).0;
    b.rep.magic_ascii = magic_of(data).1;
    match fmt {
        Format::Zip => zip(&mut b, data),
        Format::SevenZ => sevenz(&mut b, data, path, pw),
        Format::Rar => rar(&mut b, data, path, pw),
        Format::Tar(Codec::None) => {
            b.rep.format = "tar".into();
            plain_tar(&mut b, data);
        }
        Format::Tar(c) => compressed(&mut b, data, path, c, true),
        Format::Single(Codec::None) => return Err("This file isn't an archive.".into()),
        Format::Single(c) => compressed(&mut b, data, path, c, false),
        Format::Vzip => unreachable!(),
    }
    Ok(b.finish())
}

// ------------------------------------------------------------------ builder

struct Builder {
    rep: InspectReport,
    regions: Vec<Region>,
    warn_counts: HashMap<&'static str, usize>,
}

use std::collections::HashMap;

impl Builder {
    fn new(path: &Path, size: u64) -> Builder {
        Builder {
            rep: InspectReport { path: display_path(path), file_size: size, ..Default::default() },
            regions: Vec::new(),
            warn_counts: HashMap::new(),
        }
    }

    fn warn(&mut self, m: impl Into<String>) {
        self.rep.warnings.push(m.into());
    }

    /// A warning that may repeat for every entry: only the first few are kept.
    fn warn_kind(&mut self, kind: &'static str, m: impl Into<String>) {
        let n = self.warn_counts.entry(kind).or_insert(0);
        *n += 1;
        if *n <= WARN_CAP {
            self.rep.warnings.push(m.into());
        }
    }

    fn field(&mut self, group: &str, label: &str, value: impl Into<String>, offset: Option<u64>) {
        self.rep.fields.push(Field { group: group.into(), label: label.into(), value: value.into(), offset });
    }

    fn region(&mut self, kind: &str, offset: u64, len: u64, label: impl Into<String>) {
        if len > 0 {
            self.regions.push(Region { kind: kind.into(), offset, len, label: label.into() });
        }
    }

    fn chunk(&mut self, mut c: ChunkInfo) {
        if self.rep.chunks.len() >= MAX_CHUNKS {
            self.rep.chunks_truncated = true;
            return;
        }
        c.index = self.rep.chunks.len() as u64;
        self.rep.chunks.push(c);
    }

    fn finish(mut self) -> InspectReport {
        let size = self.rep.file_size;
        self.regions.sort_by_key(|r| r.offset);
        let mut out: Vec<Region> = Vec::with_capacity(self.regions.len() + 2);
        let mut cursor = 0u64;
        for r in self.regions.drain(..) {
            if r.len == 0 || r.offset >= size {
                continue;
            }
            let end = r.offset.saturating_add(r.len).min(size);
            if end <= cursor {
                continue;
            }
            let start = r.offset.max(cursor);
            if start > cursor {
                out.push(gap(cursor, start));
            }
            out.push(Region { kind: r.kind, offset: start, len: end - start, label: r.label });
            cursor = end;
        }
        if cursor < size {
            out.push(gap(cursor, size));
        }
        let data_bytes: u64 = out.iter().filter(|r| r.kind == "data").map(|r| r.len).sum();
        self.rep.regions = out;
        self.rep.totals.overhead = size.saturating_sub(data_bytes);
        if self.rep.totals.raw > 0 {
            self.rep.totals.ratio = self.rep.totals.packed as f64 / self.rep.totals.raw as f64;
        }
        self.rep
    }
}

fn gap(from: u64, to: u64) -> Region {
    Region { kind: "gap".into(), offset: from, len: to - from, label: "Bytes the reader could not explain".into() }
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o.checked_add(8)?)?.try_into().ok()?))
}
fn slice(b: &[u8], off: u64, len: u64) -> Option<&[u8]> {
    let end = off.checked_add(len)?;
    b.get(usize::try_from(off).ok()?..usize::try_from(end).ok()?)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn utc(t: i64) -> String {
    let days = t.div_euclid(86_400);
    let s = t.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", s / 3600, (s % 3600) / 60, s % 60)
}

fn bytes_h(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[i]) }
}

fn clamp32(n: u64) -> u32 {
    n.min(u32::MAX as u64) as u32
}

// ------------------------------------------------------------------ zip

#[derive(Default)]
struct ZipEnt {
    name: String,
    method: u16,
    aes: Option<(u8, u16, u16)>, // (strength code, AE version, real method)
    flags: u16,
    crc: u32,
    csize: u64,
    usize: u64,
    lh: u64,
    needed: u16,
}

fn zip_method(m: u16) -> String {
    match m {
        0 => "store".into(),
        1 => "shrink".into(),
        6 => "implode".into(),
        8 => "deflate".into(),
        9 => "deflate64".into(),
        12 => "bzip2".into(),
        14 => "lzma".into(),
        93 => "zstd".into(),
        95 => "xz".into(),
        96 => "jpeg".into(),
        97 => "wavpack".into(),
        98 => "ppmd".into(),
        n => format!("method {n}"),
    }
}

fn zip(b: &mut Builder, data: &[u8]) {
    b.rep.format = "zip".into();
    let size = data.len() as u64;

    // End of central directory: the last "PK\5\6" whose comment fits the file.
    let tail_start = data.len().saturating_sub(65_557);
    let tail = &data[tail_start..];
    let mut eocd = None;
    if tail.len() >= 22 {
        for i in (0..=tail.len() - 22).rev() {
            if &tail[i..i + 4] == b"PK\x05\x06" {
                let clen = u16_at(tail, i + 20).unwrap_or(0) as usize;
                if i + 22 + clen <= tail.len() {
                    eocd = Some(tail_start + i);
                    break;
                }
            }
        }
    }
    let Some(eocd) = eocd else {
        b.warn("No end-of-archive record found. The file may be cut short or isn't a zip.");
        return;
    };
    let e = &data[eocd..];
    let disk = u16_at(e, 4).unwrap_or(0);
    let cd_disk = u16_at(e, 6).unwrap_or(0);
    let mut total = u16_at(e, 10).unwrap_or(0) as u64;
    let mut cd_size = u32_at(e, 12).unwrap_or(0) as u64;
    let mut cd_off = u32_at(e, 16).unwrap_or(0) as u64;
    let clen = u16_at(e, 20).unwrap_or(0) as u64;

    // Zip64 locator and record.
    let mut trailer_start = eocd as u64;
    let mut z64 = false;
    if eocd >= 20 && &data[eocd - 20..eocd - 16] == b"PK\x06\x07" {
        let rec = u64_at(data, eocd - 12).unwrap_or(u64::MAX);
        if let Some(r) = slice(data, rec, 56).filter(|r| &r[..4] == b"PK\x06\x06") {
            z64 = true;
            trailer_start = rec;
            let t = u64_at(r, 32).unwrap_or(0);
            let s = u64_at(r, 40).unwrap_or(0);
            let o = u64_at(r, 48).unwrap_or(0);
            if total == 0xFFFF || total == 0 && t > 0 {
                total = t;
            }
            if cd_size == 0xFFFF_FFFF || cd_size == 0 && s > 0 {
                cd_size = s;
            }
            if cd_off == 0xFFFF_FFFF {
                cd_off = o;
            }
        } else {
            b.warn("The zip64 locator points at a record that isn't there.");
            trailer_start = (eocd - 20) as u64;
            z64 = true;
        }
    }
    b.rep.magic_hex = magic_of(data).0;
    if disk != 0 || cd_disk != 0 {
        b.warn("This is one part of a split zip. Only this part is shown.");
    }

    // Where the central directory really is (the file may carry a prefix, e.g. a self-extractor).
    let phys = trailer_start.checked_sub(cd_size).filter(|&p| slice(data, p, 4).is_some_and(|s| s == b"PK\x01\x02"));
    let cd_start = phys.or_else(|| slice(data, cd_off, 4).filter(|s| *s == b"PK\x01\x02").map(|_| cd_off));
    let prefix = cd_start.map(|p| p.saturating_sub(cd_off)).unwrap_or(0);
    if prefix > 0 {
        b.field("Layout", "Bytes before the zip", prefix.to_string(), Some(0));
        b.region("header", 0, prefix, "Data before the first entry (for example a self-extractor)");
    }

    let mut ents: Vec<ZipEnt> = Vec::new();
    let mut cd_len_used = 0u64;
    if let Some(cs) = cd_start {
        let cd = slice(data, cs, cd_size.min(size)).unwrap_or(&[]);
        let mut pos = 0usize;
        while pos + 46 <= cd.len() && &cd[pos..pos + 4] == b"PK\x01\x02" {
            let needed = u16_at(cd, pos + 6).unwrap_or(0);
            let flags = u16_at(cd, pos + 8).unwrap_or(0);
            let method = u16_at(cd, pos + 10).unwrap_or(0);
            let crc = u32_at(cd, pos + 16).unwrap_or(0);
            let mut csize = u32_at(cd, pos + 20).unwrap_or(0) as u64;
            let mut usize_ = u32_at(cd, pos + 24).unwrap_or(0) as u64;
            let nlen = u16_at(cd, pos + 28).unwrap_or(0) as usize;
            let elen = u16_at(cd, pos + 30).unwrap_or(0) as usize;
            let cmlen = u16_at(cd, pos + 32).unwrap_or(0) as usize;
            let mut lh = u32_at(cd, pos + 42).unwrap_or(0) as u64;
            let end = pos + 46 + nlen + elen + cmlen;
            if end > cd.len() {
                b.warn("The central directory is cut off in the middle of an entry.");
                break;
            }
            let name = String::from_utf8_lossy(&cd[pos + 46..pos + 46 + nlen]).into_owned();
            let extra = &cd[pos + 46 + nlen..pos + 46 + nlen + elen];
            let mut aes = None;
            let mut x = 0usize;
            while x + 4 <= extra.len() {
                let id = u16_at(extra, x).unwrap_or(0);
                let l = u16_at(extra, x + 2).unwrap_or(0) as usize;
                let body = extra.get(x + 4..x + 4 + l).unwrap_or(&[]);
                if id == 0x0001 {
                    // zip64: only the fields that were 0xFFFFFFFF, in this order
                    let mut o = 0usize;
                    if usize_ == 0xFFFF_FFFF {
                        usize_ = u64_at(body, o).unwrap_or(usize_);
                        o += 8;
                    }
                    if csize == 0xFFFF_FFFF {
                        csize = u64_at(body, o).unwrap_or(csize);
                        o += 8;
                    }
                    if lh == 0xFFFF_FFFF {
                        lh = u64_at(body, o).unwrap_or(lh);
                    }
                } else if id == 0x9901 && body.len() >= 7 {
                    aes = Some((body[4], u16_at(body, 0).unwrap_or(0), u16_at(body, 5).unwrap_or(0)));
                }
                x += 4 + l;
            }
            ents.push(ZipEnt { name, method, aes, flags, crc, csize, usize: usize_, lh: lh.saturating_add(prefix), needed });
            pos = end;
        }
        cd_len_used = pos as u64;
        if cd_len_used < cd_size {
            b.warn_kind("cd", "Part of the central directory couldn't be read as entries.");
        }
        b.region("index", cs, cd_size.min(size - cs.min(size)), "Central directory");
    } else {
        b.warn("The central directory isn't where the end-of-archive record says. The entry list may be damaged.");
    }
    let _ = cd_len_used;
    if ents.len() as u64 != total && !(z64 && total == 0xFFFF) {
        b.warn(format!("The end-of-archive record says {total} entries, but {} could be read.", ents.len()));
    }

    // Trailer: zip64 record + locator + end record, then the comment.
    b.region("trailer", trailer_start, (eocd as u64 + 22) - trailer_start, if z64 { "Zip64 end record, locator and end of central directory" } else { "End of central directory" });
    if clen > 0 {
        b.region("trailer", eocd as u64 + 22, clen, "Archive comment");
    }

    // Entries: header + data, in file order.
    let mut order: Vec<usize> = (0..ents.len()).collect();
    order.sort_by_key(|&i| ents[i].lh);
    let boundary = cd_start.unwrap_or(trailer_start);
    let mut mx_needed = 0u16;
    let (mut files, mut dirs, mut raw_sum, mut packed_sum) = (0u64, 0u64, 0u64, 0u64);
    let (mut zipcrypto, mut aes_n, mut enc_n) = (0u64, 0u64, 0u64);
    let mut aes_seen: Option<(u8, u16)> = None;
    let mut first_off: Option<u64> = None;
    for (k, &i) in order.iter().enumerate() {
        let en = &ents[i];
        mx_needed = mx_needed.max(en.needed);
        let is_dir = en.name.ends_with('/');
        if is_dir {
            dirs += 1;
        } else {
            files += 1;
            raw_sum = raw_sum.saturating_add(en.usize);
            packed_sum = packed_sum.saturating_add(en.csize);
        }
        let encrypted = en.flags & 1 != 0;
        if encrypted {
            enc_n += 1;
            if let Some((s, v, _)) = en.aes {
                aes_n += 1;
                aes_seen.get_or_insert((s, v));
            } else {
                zipcrypto += 1;
            }
        }
        // Local header length comes from the file itself (its extra field can differ from the directory's).
        let header_len = match slice(data, en.lh, 30) {
            Some(h) if &h[..4] == b"PK\x03\x04" => {
                30 + u16_at(h, 26).unwrap_or(0) as u64 + u16_at(h, 28).unwrap_or(0) as u64
            }
            _ => {
                b.warn_kind("lh", format!("{}: no entry header at offset {}.", en.name, en.lh));
                0
            }
        };
        first_off = Some(first_off.map_or(en.lh, |f| f.min(en.lh)));
        let mut data_end = en.lh.saturating_add(header_len).saturating_add(en.csize);
        if data_end > boundary {
            b.warn_kind("past", format!("{}: its data runs past the central directory.", en.name));
            data_end = boundary.max(en.lh);
        } else {
            // A data descriptor (12 to 24 bytes) may follow the data.
            let next = order.get(k + 1).map(|&j| ents[j].lh).unwrap_or(boundary).min(boundary);
            let g = next.saturating_sub(data_end);
            if en.flags & 8 != 0 && matches!(g, 12 | 16 | 20 | 24) {
                data_end = next;
            }
        }
        if k < MAX_CHUNKS {
            b.region("data", en.lh, data_end.saturating_sub(en.lh), en.name.clone());
        }
        if !is_dir {
            let codec = match en.aes {
                Some((_, _, real)) => format!("{}+aes", zip_method(real)),
                None => zip_method(en.method),
            };
            b.chunk(ChunkInfo {
                index: 0,
                entry: Some(en.name.clone()),
                offset: Some(en.lh),
                header_len: clamp32(header_len),
                packed: en.csize,
                raw: en.usize,
                codec,
                level: None,
                dict_id: None,
                hash: Some(format!("crc32:{:08x}", en.crc)),
                encrypted,
            });
        }
    }
    if ents.len() > MAX_CHUNKS {
        // One region for the entries past the list limit.
        let rest_start = order.get(MAX_CHUNKS).map(|&i| ents[i].lh).unwrap_or(boundary);
        b.region("data", rest_start, boundary.saturating_sub(rest_start), "Remaining entries");
    }
    if let Some(f) = first_off
        && f > prefix
    {
        b.region("gap", prefix, f - prefix, "Bytes before the first entry");
    }

    b.rep.version = (mx_needed > 0).then(|| format!("{}.{}", mx_needed / 10, mx_needed % 10));
    b.rep.totals = Totals {
        entries: ents.len() as u64,
        files,
        dirs,
        raw: raw_sum,
        packed: packed_sum,
        ratio: 0.0,
        overhead: 0,
    };
    b.field("End of central directory", "Entries", total.to_string(), Some(eocd as u64 + 10));
    b.field("End of central directory", "Central directory offset", cd_off.to_string(), Some(eocd as u64 + 16));
    b.field("End of central directory", "Central directory size", cd_size.to_string(), Some(eocd as u64 + 12));
    b.field("End of central directory", "Zip64", if z64 { "yes" } else { "no" }, Some(trailer_start));
    b.field("End of central directory", "Comment length", clen.to_string(), Some(eocd as u64 + 20));
    b.field("Entries", "Files", files.to_string(), None);
    b.field("Entries", "Folders", dirs.to_string(), None);
    if enc_n > 0 {
        b.field("Encryption", "Encrypted entries", enc_n.to_string(), None);
        if aes_n > 0 {
            let (s, v) = aes_seen.unwrap_or((3, 2));
            let bits = match s {
                1 => 128,
                2 => 192,
                _ => 256,
            };
            b.field("Encryption", "WinZip AES", format!("AES-{bits}, AE-{v}"), None);
            b.rep.encryption = Some(EncryptionInfo {
                kdf: format!("AES-{bits} (WinZip AE-{v})"),
                aead: format!("AES-{bits}-CTR"),
                ..Default::default()
            });
        }
        if zipcrypto > 0 {
            b.field("Encryption", "ZipCrypto entries", zipcrypto.to_string(), None);
            b.warn("Some entries use ZipCrypto, which is weak. Re-pack them with AES-256 or .vzip.");
            if aes_n == 0 {
                b.rep.encryption = Some(EncryptionInfo { kdf: "ZipCrypto".into(), aead: "ZipCrypto".into(), ..Default::default() });
            }
        }
    }
}

// ------------------------------------------------------------------ 7z

fn aes_props(p: &[u8]) -> Option<(u32, Vec<u8>, Vec<u8>)> {
    let b0 = *p.first()?;
    let cycles = (b0 & 0x3F) as u32;
    if b0 & 0xC0 == 0 {
        return Some((cycles, vec![], vec![]));
    }
    let b1 = *p.get(1)?;
    let salt_n = (((b0 >> 7) & 1) + (b1 >> 4)) as usize;
    let iv_n = (((b0 >> 6) & 1) + (b1 & 0xF)) as usize;
    let salt = p.get(2..2 + salt_n)?.to_vec();
    let iv = p.get(2 + salt_n..2 + salt_n + iv_n)?.to_vec();
    Some((cycles, salt, iv))
}

fn sz_coder_name(id: &[u8]) -> &'static str {
    use sevenz_rust2::EncoderMethod as M;
    match id {
        x if x == M::ID_LZMA2 => "lzma2",
        x if x == M::ID_LZMA => "lzma",
        x if x == M::ID_PPMD => "ppmd",
        x if x == M::ID_BZIP2 => "bzip2",
        x if x == M::ID_ZSTD => "zstd",
        x if x == M::ID_BROTLI => "brotli",
        x if x == M::ID_LZ4 => "lz4",
        x if x == M::ID_COPY => "store",
        x if x == M::ID_DEFLATE => "deflate",
        x if x == M::ID_DEFLATE64 => "deflate64",
        x if x == M::ID_DELTA => "delta",
        x if x == M::ID_AES256_SHA256 => "aes",
        x if x == M::ID_BCJ_X86 || x == M::ID_BCJ2 => "bcj",
        _ => "filter",
    }
}

fn sz_dict(id: &[u8], p: &[u8]) -> Option<u64> {
    use sevenz_rust2::EncoderMethod as M;
    if id == M::ID_LZMA2 && !p.is_empty() {
        let bits = p[0].min(40) as u32;
        Some(if bits >= 40 { u32::MAX as u64 } else { (2 | (bits as u64 & 1)) << (bits / 2 + 11) })
    } else if id == M::ID_LZMA && p.len() >= 5 {
        Some(u32::from_le_bytes([p[1], p[2], p[3], p[4]]) as u64)
    } else {
        None
    }
}

fn sevenz(b: &mut Builder, data: &[u8], path: &Path, pw: Option<&str>) {
    b.rep.format = "7z".into();
    let size = data.len() as u64;
    if data.len() < 32 {
        b.warn("The file is shorter than a 7z start header (32 bytes).");
        return;
    }
    let (major, minor) = (data[6], data[7]);
    b.rep.version = Some(format!("{major}.{minor}"));
    let start_crc = u32_at(data, 8).unwrap_or(0);
    let nho = u64_at(data, 12).unwrap_or(0);
    let nhs = u64_at(data, 20).unwrap_or(0);
    let nh_crc = u32_at(data, 28).unwrap_or(0);
    b.region("magic", 0, 6, "7z signature");
    b.region("header", 6, 26, "Start header (version, next header offset, size, CRC)");
    let mut crc = flate2::Crc::new();
    crc.update(&data[12..32]);
    if crc.sum() != start_crc {
        b.warn("The start header doesn't match its checksum. The archive is damaged.");
    }
    b.field("Start header", "Version", format!("{major}.{minor}"), Some(6));
    b.field("Start header", "Start header CRC", format!("{start_crc:08x}"), Some(8));
    b.field("Start header", "Next header offset", format!("{nho} (file offset {})", 32 + nho), Some(12));
    b.field("Start header", "Next header size", nhs.to_string(), Some(20));
    b.field("Start header", "Next header CRC", format!("{nh_crc:08x}"), Some(28));

    let hdr_off = 32u64.saturating_add(nho);
    let mut encoded_header = false;
    match slice(data, hdr_off, nhs) {
        Some(h) => {
            let mut c = flate2::Crc::new();
            c.update(h);
            if c.sum() != nh_crc {
                b.warn("The archive header doesn't match its checksum. The archive is damaged.");
            }
            encoded_header = h.first() == Some(&0x17);
            b.region("index", hdr_off, nhs, if encoded_header { "Header (compressed)" } else { "Header (plain)" });
        }
        None => {
            b.warn("The archive header lies past the end of the file. The file may be cut short.");
            if nhs == 0 && nho == 0 {
                b.warn("This looks like an empty or unfinished 7z.");
            }
        }
    }
    b.field("Header", "Header kind", if encoded_header { "encoded (compressed or encrypted)" } else { "plain" }, Some(hdr_off));

    let ar = match super::sevenz::open_for_inspect(path, pw) {
        Ok(a) => a,
        Err(e) => {
            if e == "PASSWORD_NEEDED" || e == "WRONG_PASSWORD" {
                b.warn(if e == "PASSWORD_NEEDED" {
                    "The file names are encrypted. Enter the password to see the contents."
                } else {
                    "That password didn't unlock the archive."
                });
                b.rep.encryption = Some(EncryptionInfo {
                    kdf: "AES-256 + SHA-256 (7z)".into(),
                    aead: "AES-256-CBC".into(),
                    names_encrypted: true,
                    unlocked: false,
                    ..Default::default()
                });
                let known_end = 32u64.min(size);
                let _ = known_end;
                if hdr_off > 32 {
                    b.region("data", 32, hdr_off - 32, "Packed streams (encrypted)");
                }
            } else {
                b.warn(format!("The archive header can't be read: {e}"));
            }
            return;
        }
    };

    let pack_pos = 32 + ar.pack_pos();
    let packs = ar.pack_sizes();
    let pack_total: u64 = packs.iter().fold(0u64, |a, &x| a.saturating_add(x));
    let data_end = pack_pos.saturating_add(pack_total);
    b.region("data", pack_pos, pack_total, "Packed streams");
    if encoded_header && data_end < hdr_off {
        b.region("index", data_end, hdr_off - data_end, "Compressed header stream");
    }
    b.field("Streams", "Packed streams", packs.len().to_string(), Some(pack_pos));
    b.field("Streams", "Compression blocks", ar.blocks.len().to_string(), None);
    b.field("Streams", "Solid", if ar.is_solid { "yes" } else { "no" }, None);

    let sm = &ar.stream_map;
    let first_pack = sm.block_first_pack_stream_index();
    let offs = sm.pack_stream_offsets();
    let mut per_block_files = vec![0u64; ar.blocks.len()];
    let mut block_name: Vec<Option<String>> = vec![None; ar.blocks.len()];
    let (mut files, mut dirs, mut raw_sum) = (0u64, 0u64, 0u64);
    for (i, e) in ar.files.iter().enumerate() {
        if e.is_anti_item {
            continue;
        }
        if e.is_directory {
            dirs += 1;
            continue;
        }
        files += 1;
        raw_sum = raw_sum.saturating_add(e.size);
        if let Some(bi) = sm.file_block_index.get(i).copied().flatten()
            && bi < per_block_files.len()
        {
            per_block_files[bi] += 1;
            block_name[bi].get_or_insert_with(|| e.name.replace('\\', "/"));
        }
    }
    let mut max_dict = 0u64;
    let mut methods: Vec<String> = Vec::new();
    let mut aes_info: Option<(u32, Vec<u8>, Vec<u8>)> = None;
    let mut packed_sum = 0u64;
    for (bi, blk) in ar.blocks.iter().enumerate() {
        let mut names: Vec<&str> = Vec::new();
        let mut has_aes = false;
        for c in &blk.coders {
            let id = c.encoder_method_id();
            let n = sz_coder_name(id);
            if n == "aes" {
                has_aes = true;
                if aes_info.is_none() {
                    aes_info = aes_props(c.properties());
                }
            } else {
                names.push(n);
            }
            if let Some(d) = sz_dict(id, c.properties()) {
                max_dict = max_dict.max(d);
            }
        }
        let mut codec = names.join("+");
        if has_aes {
            codec = if codec.is_empty() { "aes".into() } else { format!("{codec}+aes") };
        }
        if !methods.contains(&codec) {
            methods.push(codec.clone());
        }
        let fi = first_pack.get(bi).copied().unwrap_or(0);
        let ni = first_pack.get(bi + 1).copied().unwrap_or(packs.len());
        let packed: u64 = packs.get(fi..ni.min(packs.len())).map(|s| s.iter().fold(0u64, |a, &x| a.saturating_add(x))).unwrap_or(0);
        packed_sum = packed_sum.saturating_add(packed);
        let off = offs.get(fi).map(|o| pack_pos.saturating_add(*o));
        b.chunk(ChunkInfo {
            index: 0,
            entry: if per_block_files[bi] == 1 { block_name[bi].clone() } else { None },
            offset: off,
            header_len: 0,
            packed,
            raw: blk.get_unpack_size(),
            codec,
            level: None,
            dict_id: None,
            hash: blk.has_crc.then(|| format!("crc32:{:08x}", blk.crc as u32)),
            encrypted: has_aes,
        });
    }
    if max_dict > 0 {
        b.field("Compression", "Dictionary size", bytes_h(max_dict), None);
    }
    if !methods.is_empty() {
        b.field("Compression", "Methods", methods.join(", "), None);
    }
    if let Some((cycles, salt, iv)) = aes_info {
        let rounds = if cycles == 0x3F { "1".to_string() } else { format!("2^{cycles}") };
        b.field("Encryption", "Key derivation", format!("SHA-256, {rounds} rounds"), None);
        b.rep.encryption = Some(EncryptionInfo {
            kdf: format!("AES-256 + SHA-256 ({rounds} rounds)"),
            salt_hex: (!salt.is_empty()).then(|| hex(&salt)),
            aead: "AES-256-CBC".into(),
            nonce_hex: (!iv.is_empty()).then(|| hex(&iv)),
            names_encrypted: false,
            unlocked: pw.is_some(),
            ..Default::default()
        });
    }
    b.rep.totals = Totals {
        entries: files + dirs,
        files,
        dirs,
        raw: raw_sum,
        packed: packed_sum,
        ratio: 0.0,
        overhead: 0,
    };
}

// ------------------------------------------------------------------ rar

fn vint(b: &[u8], mut o: usize) -> Option<(u64, usize)> {
    let mut v = 0u64;
    for i in 0..10 {
        let x = *b.get(o)?;
        o += 1;
        v |= ((x & 0x7F) as u64) << (7 * i);
        if x & 0x80 == 0 {
            return Some((v, o));
        }
    }
    None
}

fn rar(b: &mut Builder, data: &[u8], path: &Path, pw: Option<&str>) {
    b.rep.format = "rar".into();
    let mut sig_len = 0u64;
    let mut hdr_len = 0u64;
    let mut v5 = false;
    let mut flag_notes: Vec<String> = Vec::new();
    if data.starts_with(b"Rar!\x1a\x07\x01\x00") {
        v5 = true;
        sig_len = 8;
        b.rep.version = Some("5".into());
        // CRC32(4), header size vint, then header: type, flags, [extra size], archive flags...
        if let Some((hsize, p)) = vint(data, 8 + 4) {
            hdr_len = (p as u64 - 8).saturating_add(hsize);
            if let Some((typ, p2)) = vint(data, p)
                && typ == 1
                && let Some((hflags, p3)) = vint(data, p2)
            {
                let mut q = p3;
                if hflags & 1 != 0 {
                    q = vint(data, q).map(|x| x.1).unwrap_or(q);
                }
                if let Some((aflags, _)) = vint(data, q) {
                    if aflags & 1 != 0 {
                        flag_notes.push("part of a multi-volume set".into());
                    }
                    if aflags & 4 != 0 {
                        flag_notes.push("solid".into());
                    }
                    if aflags & 8 != 0 {
                        flag_notes.push("has a recovery record".into());
                    }
                    if aflags & 16 != 0 {
                        flag_notes.push("locked".into());
                    }
                    b.field("Main header", "Archive flags", format!("0x{aflags:x}"), Some(8));
                }
            }
        }
    } else if data.starts_with(b"Rar!\x1a\x07\x00") {
        sig_len = 7;
        b.rep.version = Some("4".into());
        if data.get(9) == Some(&0x73) {
            let flags = u16_at(data, 10).unwrap_or(0);
            hdr_len = u16_at(data, 12).unwrap_or(0) as u64;
            for (bit, t) in [(0x1, "part of a multi-volume set"), (0x8, "solid"), (0x40, "has a recovery record"), (0x80, "headers are encrypted"), (0x4, "locked")] {
                if flags & bit != 0 {
                    flag_notes.push(t.into());
                }
            }
            b.field("Main header", "Archive flags", format!("0x{flags:04x}"), Some(10));
        }
    } else {
        b.warn("The RAR signature is damaged.");
    }
    b.region("magic", 0, sig_len, if v5 { "RAR 5 signature" } else { "RAR signature" });
    b.region("header", sig_len, hdr_len, "Main archive header");
    b.field("Header", "Format generation", if v5 { "RAR 5" } else { "RAR 4 or older" }, Some(0));
    if !flag_notes.is_empty() {
        b.field("Header", "Archive properties", flag_notes.join(", "), None);
    }
    let body = sig_len + hdr_len;
    b.region("data", body, (data.len() as u64).saturating_sub(body), "Entry headers and packed data");

    let mut info = ArchiveInfo::default();
    match super::rar::list(path, pw, &mut info) {
        Ok(()) => {
            let (mut files, mut dirs, mut raw) = (0u64, 0u64, 0u64);
            let mut enc = false;
            for e in &info.entries {
                if e.d {
                    dirs += 1;
                    continue;
                }
                files += 1;
                raw = raw.saturating_add(e.s);
                enc |= e.e;
                b.chunk(ChunkInfo {
                    index: 0,
                    entry: Some(e.p.clone()),
                    offset: None,
                    header_len: 0,
                    packed: e.c,
                    raw: e.s,
                    codec: format!("rar {}", e.m.to_lowercase()),
                    level: None,
                    dict_id: None,
                    hash: e.r.map(|c| format!("crc32:{c:08x}")),
                    encrypted: e.e,
                });
            }
            b.rep.totals = Totals { entries: files + dirs, files, dirs, raw, packed: data.len() as u64 - body.min(data.len() as u64), ratio: 0.0, overhead: 0 };
            if enc || info.encrypted_headers {
                b.rep.encryption = Some(EncryptionInfo {
                    kdf: if v5 { "PBKDF2-HMAC-SHA256 (RAR 5)".into() } else { "SHA-1 key schedule (RAR 3/4)".into() },
                    aead: if v5 { "AES-256-CBC".into() } else { "AES-128-CBC".into() },
                    names_encrypted: info.encrypted_headers,
                    unlocked: pw.is_some(),
                    ..Default::default()
                });
            }
            b.field("Entries", "Files", files.to_string(), None);
            b.field("Entries", "Folders", dirs.to_string(), None);
            b.warn("RAR hides the position of each entry, so entries have no file offsets and the body is one block.");
        }
        Err(e) if e == "PASSWORD_NEEDED" || e == "WRONG_PASSWORD" => {
            b.warn(if e == "PASSWORD_NEEDED" {
                "The file names are encrypted. Enter the password to see the contents."
            } else {
                "That password didn't unlock the archive."
            });
            b.rep.encryption = Some(EncryptionInfo {
                kdf: if v5 { "PBKDF2-HMAC-SHA256 (RAR 5)".into() } else { "SHA-1 key schedule (RAR 3/4)".into() },
                aead: if v5 { "AES-256-CBC".into() } else { "AES-128-CBC".into() },
                names_encrypted: true,
                ..Default::default()
            });
        }
        Err(e) => b.warn(format!("The entry list can't be read: {e}")),
    }
}

// ------------------------------------------------------------------ tar

/// Where tar bytes come from: a memory map (plain tar) or a decompressing reader.
enum Src<'a> {
    Mem(&'a [u8], u64),
    Stream(Box<dyn Read + Send>, u64),
}

impl Src<'_> {
    fn pos(&self) -> u64 {
        match self {
            Src::Mem(_, p) | Src::Stream(_, p) => *p,
        }
    }
    /// Up to `n` bytes (fewer at the end of the stream).
    fn read(&mut self, n: usize) -> Vec<u8> {
        match self {
            Src::Mem(d, p) => {
                let s = (*p).min(d.len() as u64) as usize;
                let e = s.saturating_add(n).min(d.len());
                *p = e as u64;
                d[s..e].to_vec()
            }
            Src::Stream(r, p) => {
                let mut v = vec![0u8; n];
                let mut got = 0;
                while got < n {
                    match r.read(&mut v[got..]) {
                        Ok(0) | Err(_) => break,
                        Ok(k) => got += k,
                    }
                }
                v.truncate(got);
                *p += got as u64;
                v
            }
        }
    }
    /// Skip up to `n` bytes; returns how many were skipped.
    fn skip(&mut self, n: u64) -> u64 {
        match self {
            Src::Mem(d, p) => {
                let avail = (d.len() as u64).saturating_sub(*p);
                let k = n.min(avail);
                *p += k;
                k
            }
            Src::Stream(r, p) => {
                let k = io::copy(&mut r.by_ref().take(n), &mut io::sink()).unwrap_or(0);
                *p += k;
                k
            }
        }
    }
}

struct TarScan {
    entries: u64,
    files: u64,
    dirs: u64,
    raw: u64,
    /// Position of the first end-of-archive zero block, if reached.
    end_pos: Option<u64>,
    /// Position where scanning stopped.
    stop_pos: u64,
    truncated: bool,
    capped: bool,
    format: &'static str,
}

fn octal(f: &[u8]) -> Option<u64> {
    if f.first().is_some_and(|b| b & 0x80 != 0) {
        let mut v = 0u64;
        for (i, &x) in f.iter().enumerate() {
            let x = if i == 0 { x & 0x7F } else { x };
            v = v.checked_mul(256)?.checked_add(x as u64)?;
        }
        return Some(v);
    }
    let s: String = f.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect();
    let s = s.trim();
    if s.is_empty() { Some(0) } else { u64::from_str_radix(s, 8).ok() }
}

fn cstr(f: &[u8]) -> String {
    String::from_utf8_lossy(&f[..f.iter().position(|&c| c == 0).unwrap_or(f.len())]).into_owned()
}

fn pax_path(data: &[u8]) -> Option<String> {
    let mut p = 0usize;
    let mut out = None;
    while p < data.len() {
        let sp = data[p..].iter().position(|&c| c == b' ')?;
        let len: usize = std::str::from_utf8(&data[p..p + sp]).ok()?.parse().ok()?;
        if len == 0 || p + len > data.len() {
            break;
        }
        let rec = &data[p + sp + 1..p + len];
        if let Some(v) = rec.strip_prefix(b"path=") {
            out = Some(String::from_utf8_lossy(v.strip_suffix(b"\n").unwrap_or(v)).into_owned());
        }
        p += len;
    }
    out
}

/// Walk tar headers. `cap` limits how much of the stream is consumed.
fn scan_tar(b: &mut Builder, src: &mut Src, cap: u64, region_offset: Option<u64>, packed_known: bool) -> TarScan {
    let mut sc = TarScan { entries: 0, files: 0, dirs: 0, raw: 0, end_pos: None, stop_pos: 0, truncated: false, capped: false, format: "v7" };
    let mut regions_left = MAX_CHUNKS;
    let mut guard = 0u64;
    'outer: loop {
        guard += 1;
        if guard > 20_000_000 {
            sc.capped = true;
            break;
        }
        if src.pos() > cap {
            sc.capped = true;
            break;
        }
        let start = src.pos();
        let mut hlen = 0u64;
        let mut long_name: Option<String> = None;
        let blk = loop {
            let blk = src.read(512);
            if blk.is_empty() {
                sc.stop_pos = src.pos();
                break 'outer;
            }
            if blk.len() < 512 {
                sc.truncated = true;
                sc.stop_pos = src.pos();
                break 'outer;
            }
            if blk.iter().all(|&x| x == 0) {
                sc.end_pos = Some(start);
                sc.stop_pos = src.pos();
                break 'outer;
            }
            let t = blk[156];
            if matches!(t, b'L' | b'K' | b'x' | b'g' | b'X') {
                let n = octal(&blk[124..136]).unwrap_or(0);
                let padded = n.div_ceil(512).saturating_mul(512);
                hlen += 512 + padded;
                if matches!(t, b'L' | b'x') && n <= (1 << 20) {
                    let body = src.read(padded as usize);
                    if body.len() as u64 != padded {
                        sc.truncated = true;
                        sc.stop_pos = src.pos();
                        break 'outer;
                    }
                    let body = &body[..(n as usize).min(body.len())];
                    if t == b'L' {
                        long_name = Some(cstr(body));
                    } else if let Some(p) = pax_path(body) {
                        long_name = Some(p);
                    }
                } else if src.skip(padded) < padded {
                    sc.truncated = true;
                    sc.stop_pos = src.pos();
                    break 'outer;
                }
                if matches!(t, b'x' | b'g' | b'X') {
                    sc.format = "pax";
                } else if sc.format == "v7" {
                    sc.format = "gnu";
                }
                if src.pos() > cap {
                    sc.capped = true;
                    sc.stop_pos = src.pos();
                    break 'outer;
                }
                continue;
            }
            break blk;
        };
        hlen += 512;
        if &blk[257..262] == b"ustar" && sc.format == "v7" {
            sc.format = if &blk[257..265] == b"ustar  \0" { "gnu" } else { "ustar" };
        }
        let t = blk[156];
        let size = octal(&blk[124..136]).unwrap_or(0);
        let mut name = long_name.unwrap_or_else(|| {
            let n = cstr(&blk[0..100]);
            let prefix = if &blk[257..262] == b"ustar" { cstr(&blk[345..500]) } else { String::new() };
            if prefix.is_empty() { n } else { format!("{prefix}/{n}") }
        });
        let is_dir = t == b'5' || name.ends_with('/');
        let has_data = matches!(t, b'0' | 0 | b'7' | b'S');
        let data_len = if has_data { size } else { 0 };
        let padded = data_len.div_ceil(512).saturating_mul(512);
        let data_off = src.pos();
        let got = src.skip(padded);
        sc.entries += 1;
        if is_dir {
            sc.dirs += 1;
        } else {
            sc.files += 1;
            sc.raw = sc.raw.saturating_add(data_len);
        }
        if got < padded {
            sc.truncated = true;
            sc.stop_pos = src.pos();
            b.warn_kind("trunc", format!("{name}: the file ends in the middle of this entry's data."));
        }
        if region_offset.is_some() && regions_left > 0 {
            regions_left -= 1;
            b.region("header", start, hlen, format!("{} (header)", name.trim_end_matches('/')));
            if padded > 0 {
                b.region("data", data_off, got, name.trim_end_matches('/').to_string());
            }
        }
        if !is_dir {
            b.chunk(ChunkInfo {
                index: 0,
                entry: Some(std::mem::take(&mut name).trim_end_matches('/').to_string()),
                offset: Some(start),
                header_len: clamp32(hlen),
                packed: if packed_known { data_len } else { 0 },
                raw: data_len,
                codec: "store".into(),
                level: None,
                dict_id: None,
                hash: None,
                encrypted: false,
            });
        }
        if got < padded {
            break;
        }
    }
    if sc.stop_pos == 0 {
        sc.stop_pos = src.pos();
    }
    sc
}

fn tar_fields(b: &mut Builder, sc: &TarScan, inside_stream: bool) {
    b.field("Tar", "Header format", sc.format, None);
    b.field("Tar", "Entries", sc.entries.to_string(), None);
    b.field("Tar", "Files", sc.files.to_string(), None);
    b.field("Tar", "Folders", sc.dirs.to_string(), None);
    if inside_stream {
        b.field("Tar", "Offsets", "Entry offsets are positions inside the decompressed stream, not in the file", None);
    }
    if let Some(e) = sc.end_pos {
        b.field("Tar", "End-of-archive marker", format!("at {e}"), if inside_stream { None } else { Some(e) });
    } else if !sc.capped {
        b.warn("The tar has no end-of-archive marker (two empty blocks). It may be cut short.");
    }
    if sc.truncated {
        b.warn("The tar ends in the middle of an entry. The file may be cut short.");
    }
    if sc.capped {
        b.warn("Entries after the first part of a very large tar aren't listed, to keep inspection quick.");
    }
}

fn plain_tar(b: &mut Builder, data: &[u8]) {
    let mut src = Src::Mem(data, 0);
    let sc = scan_tar(b, &mut src, u64::MAX, Some(0), true);
    if let Some(e) = sc.end_pos {
        b.region("padding", e, (data.len() as u64).saturating_sub(e), "End-of-archive blocks and padding");
    }
    tar_fields(b, &sc, false);
    b.rep.totals = Totals { entries: sc.entries, files: sc.files, dirs: sc.dirs, raw: sc.raw, packed: sc.raw, ratio: 0.0, overhead: 0 };
}

// ------------------------------------------------------------------ compressed streams

struct Outer {
    header_len: u64,
    trailer_len: u64,
    /// xz index (offset, len)
    index: Option<(u64, u64)>,
    raw_total: Option<u64>,
    crc: Option<u32>,
    /// xz blocks: (offset, packed, raw)
    blocks: Vec<(u64, u64, u64)>,
    label: &'static str,
}

fn xz_vint(b: &[u8], p: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for i in 0..9 {
        let x = *b.get(*p)?;
        *p += 1;
        v |= ((x & 0x7F) as u64) << (7 * i);
        if x & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

fn outer_stream(b: &mut Builder, data: &[u8], codec: Codec) -> Outer {
    let size = data.len() as u64;
    let mut o = Outer { header_len: 0, trailer_len: 0, index: None, raw_total: None, crc: None, blocks: Vec::new(), label: "" };
    match codec {
        Codec::Gz => {
            o.label = "Deflate stream";
            let flg = data.get(3).copied().unwrap_or(0);
            let mtime = u32_at(data, 4).unwrap_or(0);
            let xfl = data.get(8).copied().unwrap_or(0);
            let os = data.get(9).copied().unwrap_or(255);
            let mut p = 10usize;
            if flg & 4 != 0 {
                p += 2 + u16_at(data, p).unwrap_or(0) as usize;
            }
            let mut name = None;
            if flg & 8 != 0 {
                let end = data.get(p..).and_then(|s| s.iter().position(|&c| c == 0)).map(|e| p + e);
                if let Some(e) = end {
                    name = Some(String::from_utf8_lossy(&data[p..e]).into_owned());
                    p = e + 1;
                } else {
                    p = data.len();
                }
            }
            if flg & 16 != 0 {
                let end = data.get(p..).and_then(|s| s.iter().position(|&c| c == 0)).map(|e| p + e + 1);
                p = end.unwrap_or(data.len());
            }
            if flg & 2 != 0 {
                p += 2;
            }
            o.header_len = (p as u64).min(size);
            b.field("Header", "Method", "deflate", Some(2));
            let mut fl = Vec::new();
            for (bit, t) in [(1, "text"), (2, "header CRC"), (4, "extra field"), (8, "name"), (16, "comment")] {
                if flg & bit != 0 {
                    fl.push(t);
                }
            }
            b.field("Header", "Flags", if fl.is_empty() { "none".into() } else { fl.join(", ") }, Some(3));
            b.field("Header", "Modified", if mtime == 0 { "not set".into() } else { utc(mtime as i64) }, Some(4));
            b.field("Header", "Compression hint", match xfl { 2 => "best".to_string(), 4 => "fastest".into(), n => format!("default ({n})") }, Some(8));
            b.field(
                "Header",
                "Made on",
                match os {
                    0 => "FAT (MS-DOS)", 3 => "Unix", 7 => "Macintosh", 10 => "NTFS (Windows)", 11 => "Acorn", _ => "other",
                },
                Some(9),
            );
            if let Some(n) = name {
                b.field("Header", "Original name", n, Some(10));
            }
            if size >= o.header_len + 8 {
                o.trailer_len = 8;
                let c = u32_at(data, data.len() - 8).unwrap_or(0);
                let isize = u32_at(data, data.len() - 4).unwrap_or(0);
                o.crc = Some(c);
                o.raw_total = Some(isize as u64);
                b.field("Trailer", "CRC32 of the data", format!("{c:08x}"), Some(size - 8));
                b.field("Trailer", "Size mod 4 GiB", isize.to_string(), Some(size - 4));
            }
        }
        Codec::Zst => {
            o.label = "Zstandard frames";
            let fd = data.get(4).copied().unwrap_or(0);
            let fcs_flag = fd >> 6;
            let single = fd & 0x20 != 0;
            let checksum = fd & 4 != 0;
            let dict_flag = fd & 3;
            let mut p = 5usize;
            let mut window = None;
            if !single {
                let wd = data.get(p).copied().unwrap_or(0);
                p += 1;
                let exp = (wd >> 3) as u32;
                let man = (wd & 7) as u64;
                let base = 1u64 << (10 + exp.min(40));
                window = Some(base + (base / 8) * man);
            }
            let dsz = [0usize, 1, 2, 4][dict_flag as usize];
            let dict_id = match dsz {
                1 => data.get(p).map(|&x| x as u32),
                2 => u16_at(data, p).map(|x| x as u32),
                4 => u32_at(data, p),
                _ => None,
            };
            p += dsz;
            let fcs_len = match fcs_flag {
                0 => usize::from(single),
                1 => 2,
                2 => 4,
                _ => 8,
            };
            let fcs = match fcs_len {
                1 => data.get(p).map(|&x| x as u64),
                2 => u16_at(data, p).map(|x| x as u64 + 256),
                4 => u32_at(data, p).map(|x| x as u64),
                8 => u64_at(data, p),
                _ => None,
            };
            p += fcs_len;
            o.header_len = (p as u64).min(size);
            o.raw_total = fcs;
            b.field("Frame header", "Descriptor", format!("0x{fd:02x}"), Some(4));
            b.field("Frame header", "Single segment", if single { "yes" } else { "no" }, Some(4));
            b.field("Frame header", "Content checksum", if checksum { "yes (XXH64)" } else { "no" }, Some(4));
            if let Some(w) = window {
                b.field("Frame header", "Window size", bytes_h(w), Some(5));
            }
            b.field("Frame header", "Dictionary id", dict_id.map_or("none".into(), |d| d.to_string()), None);
            b.field("Frame header", "Content size", fcs.map_or("not stored".into(), |s| s.to_string()), None);
            if checksum && size >= o.header_len + 4 {
                o.trailer_len = 4;
                b.field("Trailer", "Content checksum (low 32 bits of XXH64)", hex(&data[data.len() - 4..]), Some(size - 4));
            }
        }
        Codec::Xz => {
            o.label = "XZ blocks";
            o.header_len = 12.min(size);
            let check = data.get(7).copied().unwrap_or(0) & 0x0F;
            let check_name = match check {
                0 => "none".to_string(),
                1 => "CRC32".into(),
                4 => "CRC64".into(),
                10 => "SHA-256".into(),
                n => format!("type {n}"),
            };
            b.field("Stream header", "Stream flags", format!("{:02x} {:02x}", data.get(6).copied().unwrap_or(0), data.get(7).copied().unwrap_or(0)), Some(6));
            b.field("Stream header", "Integrity check", check_name, Some(7));
            if size >= 24 && &data[data.len() - 2..] == b"YZ" {
                o.trailer_len = 12;
                let bs = (u32_at(data, data.len() - 8).unwrap_or(0) as u64 + 1) * 4;
                b.field("Stream footer", "Index size", bs.to_string(), Some(size - 8));
                let idx_start = size.saturating_sub(12).saturating_sub(bs);
                if idx_start >= 12 && bs <= size {
                    o.index = Some((idx_start, bs));
                    if let Some(ix) = slice(data, idx_start, bs)
                        && ix.first() == Some(&0)
                    {
                        let mut p = 1usize;
                        if let Some(n) = xz_vint(ix, &mut p) {
                            let mut off = 12u64;
                            let mut raw = 0u64;
                            for _ in 0..n.min(200_000) {
                                let (Some(unp), Some(un)) = (xz_vint(ix, &mut p), xz_vint(ix, &mut p)) else { break };
                                let packed = unp.saturating_add(3) / 4 * 4;
                                o.blocks.push((off, packed.saturating_add(0), un));
                                off = off.saturating_add(packed);
                                raw = raw.saturating_add(un);
                            }
                            o.raw_total = Some(raw);
                            b.field("Index", "Blocks", n.to_string(), Some(idx_start));
                        }
                    }
                } else {
                    b.warn("The XZ index doesn't fit the file. The file may be damaged.");
                }
            } else {
                b.warn("The XZ footer is missing. The file may be cut short.");
            }
        }
        Codec::Bz2 => {
            o.label = "BZip2 blocks";
            o.header_len = 4.min(size);
            let level = data.get(3).copied().unwrap_or(b'0');
            if (b'1'..=b'9').contains(&level) {
                b.field("Header", "Block size", format!("{} KB", (level - b'0') as u32 * 100), Some(3));
            } else {
                b.warn("The BZip2 header has an unusual block-size digit.");
            }
        }
        Codec::None => {}
    }
    o
}

fn compressed(b: &mut Builder, data: &[u8], path: &Path, codec: Codec, is_tar: bool) {
    let size = data.len() as u64;
    let short = match codec {
        Codec::Gz => "gz",
        Codec::Zst => "zst",
        Codec::Xz => "xz",
        Codec::Bz2 => "bz2",
        Codec::None => "",
    };
    b.rep.format = if is_tar { format!("tar.{short}") } else { short.to_string() };
    let o = outer_stream(b, data, codec);
    let stream_name = match codec {
        Codec::Gz => "gzip header",
        Codec::Zst => "zstd frame header",
        Codec::Xz => "xz stream header",
        _ => "bzip2 header",
    };
    b.region("header", 0, o.header_len, stream_name);
    let body_start = o.header_len;
    let body_end = size.saturating_sub(o.trailer_len + o.index.map_or(0, |i| i.1));
    b.region("data", body_start, body_end.saturating_sub(body_start), if is_tar { format!("Compressed tar ({})", o.label) } else { o.label.to_string() });
    if let Some((s, l)) = o.index {
        b.region("index", s, l, "XZ block index");
    }
    b.region("trailer", size.saturating_sub(o.trailer_len), o.trailer_len, "Stream trailer");

    let codec_name = match codec {
        Codec::Gz => "deflate",
        Codec::Zst => "zstd",
        Codec::Xz => "lzma2",
        _ => "bzip2",
    };
    if is_tar {
        let mut src = match tarf::reader(path, codec) {
            Ok(r) => Src::Stream(r, 0),
            Err(e) => {
                b.warn(format!("The compressed stream can't be opened: {e}"));
                return;
            }
        };
        let sc = scan_tar(b, &mut src, TAR_SCAN_CAP, None, false);
        tar_fields(b, &sc, true);
        b.field("Tar", "Codec", codec_name, None);
        b.rep.totals = Totals { entries: sc.entries, files: sc.files, dirs: sc.dirs, raw: sc.raw, packed: size, ratio: 0.0, overhead: 0 };
    } else {
        let stem = archive_stem(path);
        let raw = o.raw_total.unwrap_or(0);
        if o.blocks.len() > 1 {
            for (i, (off, packed, un)) in o.blocks.iter().enumerate() {
                if i >= MAX_CHUNKS {
                    b.rep.chunks_truncated = true;
                    break;
                }
                b.chunk(ChunkInfo {
                    index: 0,
                    entry: Some(stem.clone()),
                    offset: Some(*off),
                    header_len: 0,
                    packed: *packed,
                    raw: *un,
                    codec: codec_name.into(),
                    level: None,
                    dict_id: None,
                    hash: None,
                    encrypted: false,
                });
            }
        } else {
            b.chunk(ChunkInfo {
                index: 0,
                entry: Some(stem),
                offset: Some(body_start),
                header_len: clamp32(o.header_len),
                packed: body_end.saturating_sub(body_start),
                raw,
                codec: codec_name.into(),
                level: None,
                dict_id: None,
                hash: o.crc.map(|c| format!("crc32:{c:08x}")),
                encrypted: false,
            });
        }
        b.rep.totals = Totals { entries: 1, files: 1, dirs: 0, raw, packed: size, ratio: 0.0, overhead: 0 };
        if raw == 0 {
            b.warn("This format doesn't store the unpacked size, so the ratio isn't known.");
        }
    }
}
