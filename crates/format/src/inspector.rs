//! `inspect` for .vzip: reads the container structure without a password.
use crate::index::parse_listing;
use crate::layout::*;
use crate::reader::{read_header, read_trailer};
use crate::util::*;
use crate::{Archive, ChunkInfo, EncryptionInfo, Field, FormatError, InspectReport, Region, Totals, MAX_CHUNKS};
use std::fs::File;
use std::path::Path;
use vaultzip_codec::Codec;
use vaultzip_crypto::{self as crypto, AeadKind};

const MAX_FRAME_WARNINGS: usize = 20;

fn field(v: &mut Vec<Field>, group: &str, label: &str, value: impl Into<String>, offset: u64) {
    v.push(Field { group: group.into(), label: label.into(), value: value.into(), offset: Some(offset) });
}

fn civil(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn mib(n: u64) -> String {
    if n >= 1 << 20 { format!("{} bytes ({:.1} MiB)", n, n as f64 / 1048576.0) } else { format!("{n} bytes") }
}

/// Sort, clamp to the file and fill gaps so the regions cover 0..size exactly once.
pub fn finish_regions(size: u64, mut regions: Vec<Region>) -> Vec<Region> {
    regions.sort_by_key(|r| (r.offset, r.len == 0));
    let mut out: Vec<Region> = Vec::new();
    let mut cur = 0u64;
    for mut r in regions {
        if r.len == 0 || r.offset >= size {
            continue;
        }
        let mut end = r.offset.saturating_add(r.len).min(size);
        if r.offset < cur {
            r.offset = cur;
        }
        if end <= r.offset {
            continue;
        }
        if end > size {
            end = size;
        }
        if r.offset > cur {
            out.push(Region { kind: "gap".into(), offset: cur, len: r.offset - cur, label: "Unexplained bytes".into() });
        }
        r.len = end - r.offset;
        cur = end;
        out.push(r);
    }
    if cur < size {
        out.push(Region { kind: "gap".into(), offset: cur, len: size - cur, label: "Unexplained bytes".into() });
    }
    out
}

fn region(kind: &str, offset: u64, len: u64, label: impl Into<String>) -> Region {
    Region { kind: kind.into(), offset, len, label: label.into() }
}

pub fn inspect(path: &Path, password: Option<&str>) -> Result<InspectReport, FormatError> {
    let file = File::open(fs_path(path))?;
    let size = file.metadata()?.len();
    let mut head = [0u8; 16];
    let hn = read_at_most(&file, &mut head, 0)?;
    let (magic_hex, magic_ascii) = crate::inspect::magic_of(&head[..hn]);
    let hdr = read_header(&file, size)?;
    let mut warnings: Vec<String> = Vec::new();
    if !hdr.digest_ok {
        warnings.push("The header's checksum doesn't match: the header was changed or damaged.".into());
    } else if let Err(FormatError::Corrupt(m)) = hdr.validate(size) {
        warnings.push(format!("Header problem: {m}."));
    }
    let encrypted = hdr.encrypted();
    let aead = AeadKind::from_u8(hdr.aead);
    let nonce_len = aead.map(|a| a.nonce_len()).unwrap_or(24);
    let data_start = (HEADER_SIZE as u64 + hdr.dict_stored_len as u64).min(size);

    // Locate the trailer: at EOF, or (with a warning) just before trailing bytes.
    let mut trailer_off: Option<u64> = None;
    let mut trailer: Option<Trailer> = None;
    match read_trailer(&file, size) {
        Ok(t) => {
            trailer_off = Some(size - TRAILER_SIZE as u64);
            trailer = Some(t);
        }
        Err(e) => {
            // Maybe garbage follows a good archive: look for the trailer magic near the end.
            let win = size.min(8192 + TRAILER_SIZE as u64);
            let mut buf = vec![0u8; win as usize];
            let base = size - win;
            let found = if read_exact_at(&file, &mut buf, base).is_ok() {
                buf.windows(8).rposition(|w| w == TRAILER_MAGIC)
            } else {
                None
            };
            match found {
                Some(p) if base + p as u64 + 8 >= TRAILER_SIZE as u64 + HEADER_SIZE as u64 => {
                    let end = base + p as u64 + 8;
                    let off = end - TRAILER_SIZE as u64;
                    let mut tb = [0u8; TRAILER_SIZE];
                    if read_exact_at(&file, &mut tb, off).is_ok() {
                        if let Some((t, ok)) = Trailer::decode(&tb) {
                            if !ok {
                                warnings.push("The trailer's checksum doesn't match.".into());
                            }
                            trailer = Some(t);
                            trailer_off = Some(off);
                            warnings.push(format!("There are {} extra bytes after the end of the archive.", size - end));
                        }
                    }
                }
                _ => {}
            }
            if trailer.is_none() {
                warnings.push(format!("The end of the archive couldn't be read: {e}"));
            }
        }
    }
    let eff_size = trailer_off.map(|o| o + TRAILER_SIZE as u64).unwrap_or(size);
    // Only trust the trailer's layout when it checks out.
    let tr_good = match (&trailer, trailer_off) {
        (Some(t), Some(_)) if eff_size >= (HEADER_SIZE + TRAILER_SIZE) as u64 => {
            match t.validate(eff_size, data_start, hdr.has_listing()) {
                Ok(()) => true,
                Err(FormatError::Corrupt(m)) => {
                    warnings.push(format!("The trailer doesn't make sense: {m}."));
                    false
                }
                Err(_) => false,
            }
        }
        _ => false,
    };

    // Index digest check.
    if let (Some(t), true) = (&trailer, tr_good) {
        if t.index_len <= MAX_INDEX_RAW {
            let mut stored = vec![0u8; t.index_len as usize];
            match read_exact_at(&file, &mut stored, t.index_offset) {
                Ok(()) if crypto::blake3(&stored) != t.index_digest => {
                    warnings.push("The index doesn't match its checksum: it was changed or damaged.".into());
                }
                Err(_) => warnings.push("The index couldn't be read.".into()),
                _ => {}
            }
        }
    }

    // Unlock / open the index when possible.
    let mut archive: Option<Archive> = None;
    let mut unlocked = false;
    if encrypted {
        if let Some(pw) = password {
            match Archive::open(path, Some(pw)) {
                Ok(a) => {
                    unlocked = true;
                    archive = Some(a);
                }
                Err(FormatError::WrongPassword) => return Err(FormatError::WrongPassword),
                Err(e) => warnings.push(format!("The index couldn't be read: {e}")),
            }
        }
    } else {
        match Archive::open(path, None) {
            Ok(a) => archive = Some(a),
            Err(e) => warnings.push(format!("The index couldn't be read: {e}")),
        }
    }

    // Names from the plaintext listing (encrypted archives that don't hide names).
    let mut listing: Option<Vec<crate::index::ListEntry>> = None;
    if archive.is_none() && encrypted && hdr.has_listing() && tr_good {
        if let Some(t) = &trailer {
            let mut lz = vec![0u8; t.listing_len as usize];
            if read_exact_at(&file, &mut lz, t.listing_offset).is_ok() && crypto::blake3(&lz) == t.listing_digest {
                if let Ok(raw) = vaultzip_codec::decompress(Codec::Zstd, &lz, t.listing_raw_len as usize) {
                    listing = parse_listing(&raw).ok();
                }
            } else {
                warnings.push("The name listing doesn't match its checksum.".into());
            }
        }
    }

    // Walk frame headers.
    let walk_end = if tr_good { trailer.as_ref().unwrap().index_offset } else { trailer_off.unwrap_or(size) };
    let mut chunks: Vec<ChunkInfo> = Vec::new();
    let mut truncated = false;
    let mut pos = data_start;
    let mut walked_raw = 0u64;
    let mut walked_packed = 0u64;
    let mut frame_warns = 0usize;
    let mut stopped_early = false;
    let mut gidx = 0u64;
    let mut hb = [0u8; FRAME_HEADER_SIZE];
    while pos + FRAME_HEADER_SIZE as u64 <= walk_end {
        if chunks.len() >= MAX_CHUNKS {
            truncated = true;
            break;
        }
        if read_exact_at(&file, &mut hb, pos).is_err() {
            break;
        }
        let Some((fh, ok)) = FrameHeader::decode(&hb) else {
            warnings.push(format!("No data block header at offset {pos}; the data after it can't be listed."));
            stopped_early = true;
            break;
        };
        if !ok {
            frame_warns += 1;
            if frame_warns <= MAX_FRAME_WARNINGS {
                warnings.push(format!("The data block header at offset {pos} doesn't match its checksum."));
            }
        }
        let end = pos + FRAME_HEADER_SIZE as u64 + fh.packed_len as u64;
        if fh.raw_len > hdr.chunk_size.max(1) || fh.packed_len as u64 > max_packed(fh.raw_len) || end > walk_end {
            warnings.push(format!("The data block at offset {pos} has an impossible size; the data after it can't be listed."));
            stopped_early = true;
            break;
        }
        let (entry, hash) = match &archive {
            Some(a) if (gidx as usize) < a.frames.len() => {
                let name = a.entries.get(fh.entry as usize).map(|e| e.path.clone());
                (name, Some(format!("blake3:{}", crypto::hex(&a.frames[gidx as usize].hash))))
            }
            _ => {
                let name = listing.as_ref().and_then(|l| l.get(fh.entry as usize)).map(|e| e.path.clone());
                let h = if fh.flags & FRAME_HASH != 0 { Some(format!("blake3:{}", crypto::hex(&fh.hash))) } else { None };
                (name, h)
            }
        };
        chunks.push(ChunkInfo {
            index: gidx,
            entry,
            offset: Some(pos),
            header_len: FRAME_HEADER_SIZE as u32,
            packed: fh.packed_len as u64,
            raw: fh.raw_len as u64,
            codec: Codec::from_u8(fh.codec).map(|c| c.name().to_string()).unwrap_or_else(|| format!("unknown({})", fh.codec)),
            level: Some(fh.level as i32),
            dict_id: if fh.dict_id != 0 { Some(fh.dict_id) } else { None },
            hash,
            encrypted: fh.flags & FRAME_SEALED != 0,
        });
        walked_raw += fh.raw_len as u64;
        walked_packed += fh.packed_len as u64;
        gidx += 1;
        pos = end;
    }
    if frame_warns > MAX_FRAME_WARNINGS {
        warnings.push(format!("{} more data block headers have bad checksums.", frame_warns - MAX_FRAME_WARNINGS));
    }
    if tr_good && !stopped_early && !truncated {
        let t = trailer.as_ref().unwrap();
        if gidx != t.frame_count {
            warnings.push(format!("The trailer says {} data blocks but {} were found.", t.frame_count, gidx));
        }
        if pos != t.index_offset {
            warnings.push("The data blocks don't end exactly where the index begins.".into());
        }
    }

    // Regions.
    let mut regions = vec![
        region("magic", 0, 8, "Magic bytes"),
        region("header", 8, 72, "Header: version, flags, sizes, writer"),
        region("kdf", 80, 96, if encrypted { "Encryption block: Argon2id settings, key check, nonces" } else { "Encryption block (unused)" }),
        region("header", 176, 80, "Header: dictionary info, header checksum"),
    ];
    if hdr.dict_stored_len > 0 {
        regions.push(region("data", HEADER_SIZE as u64, hdr.dict_stored_len as u64, format!("Dictionary (zstd id {})", hdr.dict_id)));
    }
    let data_end = if tr_good { walk_end } else { pos };
    regions.push(region("data", data_start, data_end.saturating_sub(data_start), format!("Data frames ({})", if truncated { "many".to_string() } else { gidx.to_string() })));
    if let (Some(t), true) = (&trailer, tr_good) {
        regions.push(region("index", t.index_offset, t.index_len, if encrypted && hdr.names_hidden() { "Index (sealed, names hidden)" } else if encrypted { "Index (sealed)" } else { "Index (compressed)" }));
        if hdr.has_listing() {
            regions.push(region("index", t.listing_offset, t.listing_len, "Name listing (readable without the password)"));
        }
    }
    if let Some(o) = trailer_off {
        regions.push(region("trailer", o, TRAILER_SIZE as u64, "Trailer"));
    }
    let regions = finish_regions(size, regions);

    // Fields.
    let mut fields = Vec::new();
    field(&mut fields, "Header", "Magic", magic_hex.clone(), 0);
    field(&mut fields, "Header", "Format version", format!("{}.{}", hdr.major, hdr.minor), 8);
    let mut fl = Vec::new();
    if encrypted { fl.push("encrypted"); }
    if hdr.names_hidden() { fl.push("names hidden"); }
    if hdr.flags & FLAG_DICT != 0 { fl.push("dictionary"); }
    if hdr.has_listing() { fl.push("name listing"); }
    field(&mut fields, "Header", "Flags", if fl.is_empty() { format!("0x{:X}", hdr.flags) } else { format!("0x{:X} ({})", hdr.flags, fl.join(", ")) }, 12);
    field(&mut fields, "Header", "Default codec", Codec::from_u8(hdr.codec).map(|c| c.name().to_string()).unwrap_or_else(|| format!("unknown({})", hdr.codec)), 20);
    field(&mut fields, "Header", "Default level", hdr.level.to_string(), 21);
    field(&mut fields, "Header", "Block size", mib(hdr.chunk_size as u64), 24);
    field(&mut fields, "Header", "Created", civil(hdr.created), 32);
    field(&mut fields, "Header", "Written by", hdr.writer.clone(), 56);
    if hdr.dict_stored_len > 0 {
        field(&mut fields, "Header", "Dictionary", format!("id {}, {} bytes", hdr.dict_id, hdr.dict_raw_len), 176);
    }
    field(&mut fields, "Header", "Header checksum (BLAKE3)", format!("{}{}", crypto::hex(&hdr.digest), if hdr.digest_ok { "" } else { " (does not match)" }), 224);
    let enc_info = if encrypted {
        field(&mut fields, "Encryption", "Key derivation", "Argon2id (v19)", 80);
        field(&mut fields, "Encryption", "Memory", format!("{} KiB", hdr.m_cost), 80);
        field(&mut fields, "Encryption", "Passes", hdr.t_cost.to_string(), 84);
        field(&mut fields, "Encryption", "Lanes", hdr.p_cost.to_string(), 88);
        field(&mut fields, "Encryption", "Salt", crypto::hex(&hdr.salt), 96);
        field(&mut fields, "Encryption", "Cipher", aead.map(|a| a.name().to_string()).unwrap_or_else(|| format!("unknown({})", hdr.aead)), 22);
        field(&mut fields, "Encryption", "Key check", crypto::hex(&hdr.key_check), 112);
        field(&mut fields, "Encryption", "Data nonce", crypto::hex(&hdr.data_nonce[..nonce_len]), 128);
        field(&mut fields, "Encryption", "Index nonce", crypto::hex(&hdr.index_nonce[..nonce_len]), 152);
        field(&mut fields, "Encryption", "File names", if hdr.names_hidden() { "hidden (index is sealed)" } else { "visible without the password" }, 12);
        Some(EncryptionInfo {
            kdf: "Argon2id (v19)".into(),
            m_cost_kib: Some(hdr.m_cost),
            t_cost: Some(hdr.t_cost),
            p_cost: Some(hdr.p_cost),
            salt_hex: Some(crypto::hex(&hdr.salt)),
            aead: aead.map(|a| a.name().to_string()).unwrap_or_else(|| format!("unknown({})", hdr.aead)),
            nonce_hex: Some(crypto::hex(&hdr.data_nonce[..nonce_len])),
            key_check_hex: Some(crypto::hex(&hdr.key_check)),
            names_encrypted: hdr.names_hidden(),
            unlocked,
        })
    } else {
        field(&mut fields, "Encryption", "Encrypted", "no", 12);
        None
    };
    if let Some(t) = &trailer {
        let off = trailer_off.unwrap_or(0);
        field(&mut fields, "Index", "Offset", t.index_offset.to_string(), off);
        field(&mut fields, "Index", "Stored size", mib(t.index_len), off + 8);
        field(&mut fields, "Index", "Size before compression", mib(t.index_raw_len), off + 16);
        field(&mut fields, "Index", "Entries", t.entry_count.to_string(), off + 24);
        field(&mut fields, "Index", "Data blocks", t.frame_count.to_string(), off + 32);
        field(&mut fields, "Index", "Checksum (BLAKE3)", crypto::hex(&t.index_digest), off + 80);
        if hdr.has_listing() {
            field(&mut fields, "Index", "Name listing", format!("offset {}, {} bytes", t.listing_offset, t.listing_len), off + 40);
        }
        field(&mut fields, "Trailer", "Offset", off.to_string(), off);
        field(&mut fields, "Trailer", "Total file data", mib(t.total_raw), off + 64);
        field(&mut fields, "Trailer", "Trailer magic", "56 5A 49 50 45 4E 44 1A", off + 152);
    }

    // Totals.
    let (entries_n, files_n, dirs_n, raw_total, packed_total) = if let Some(a) = &archive {
        let dirs = a.entries.iter().filter(|e| e.is_dir).count() as u64;
        (
            a.entries.len() as u64,
            a.entries.len() as u64 - dirs,
            dirs,
            a.entries.iter().map(|e| e.size).sum::<u64>(),
            a.entries.iter().map(|e| e.packed).sum::<u64>(),
        )
    } else {
        let (n, raw) = match (&trailer, tr_good) {
            (Some(t), true) => (t.entry_count, t.total_raw),
            _ => (0, walked_raw),
        };
        let (f, d) = match &listing {
            Some(l) => {
                let d = l.iter().filter(|e| e.is_dir).count() as u64;
                (l.len() as u64 - d, d)
            }
            None => (0, 0),
        };
        let packed = if truncated {
            let t = trailer.as_ref().unwrap();
            (t.index_offset - data_start).saturating_sub(t.frame_count * FRAME_HEADER_SIZE as u64)
        } else {
            walked_packed
        };
        (n, f, d, raw, packed)
    };
    let totals = Totals {
        entries: entries_n,
        files: files_n,
        dirs: dirs_n,
        raw: raw_total,
        packed: packed_total,
        ratio: if raw_total == 0 { 0.0 } else { packed_total as f64 / raw_total as f64 },
        overhead: size.saturating_sub(packed_total),
    };

    Ok(InspectReport {
        format: "vzip".into(),
        path: path.display().to_string(),
        file_size: size,
        magic_hex,
        magic_ascii,
        version: Some(format!("{}.{}", hdr.major, hdr.minor)),
        fields,
        encryption: enc_info,
        regions,
        chunks,
        chunks_truncated: truncated,
        totals,
        warnings,
    })
}
