//! The inspection report: one schema for every archive type VaultZip reads (.vzip, zip, 7z, rar,
//! tar, single-stream gz/zst/xz/bz2). `vaultzip inspect --json` prints it; the UI's Inspection &
//! Telemetry drawer draws it. Field names are camelCase in JSON.
//!
//! Do not rename fields: the UI (crates/ui/web/js/inspect.js) reads them by name.

use serde::{Deserialize, Serialize};

/// At most this many chunks are listed; `chunks_truncated` says when more exist.
pub const MAX_CHUNKS: usize = 100_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InspectReport {
    /// "vzip", "zip", "7z", "rar", "tar", "tar.gz", "tar.zst", "tar.xz", "tar.bz2", "gz", "zst", "xz", "bz2".
    pub format: String,
    pub path: String,
    pub file_size: u64,
    /// First 16 bytes, upper-case hex pairs separated by spaces: "56 5A 49 50 ...".
    pub magic_hex: String,
    /// Same bytes as text, '.' for anything not printable ASCII.
    pub magic_ascii: String,
    /// Container version, e.g. "1.0" for .vzip or "0.4" for 7z, when the format has one.
    pub version: Option<String>,
    /// Ordered header facts, grouped for display ("Header", "Index", "Defaults", ...).
    pub fields: Vec<Field>,
    pub encryption: Option<EncryptionInfo>,
    /// The file as a byte map, in offset order, covering 0..file_size with no overlaps.
    /// Unexplained bytes are `kind: "gap"`.
    pub regions: Vec<Region>,
    /// Data frames / entries in offset order (at most MAX_CHUNKS).
    pub chunks: Vec<ChunkInfo>,
    pub chunks_truncated: bool,
    pub totals: Totals,
    /// Plain-language problems found while reading (damage, odd values, unusual layout).
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub group: String,
    pub label: String,
    pub value: String,
    /// Byte offset of the field in the file, when it has one.
    pub offset: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EncryptionInfo {
    /// "Argon2id (v19)" for .vzip; "AES-256 (WinZip AE-2)", "AES-256 + SHA-256 (7z)", "ZipCrypto", "RAR 5 AES-256" for others.
    pub kdf: String,
    pub m_cost_kib: Option<u32>,
    pub t_cost: Option<u32>,
    pub p_cost: Option<u32>,
    pub salt_hex: Option<String>,
    /// "AES-256-GCM", "XChaCha20-Poly1305", "AES-256-CTR", "AES-256-CBC", "ZipCrypto".
    pub aead: String,
    pub nonce_hex: Option<String>,
    pub key_check_hex: Option<String>,
    /// File names hidden without the password.
    pub names_encrypted: bool,
    /// The report was made with the right password (index, names and hashes are included).
    pub unlocked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    /// "magic", "header", "kdf", "data", "index", "trailer", "padding", "gap".
    pub kind: String,
    pub offset: u64,
    pub len: u64,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChunkInfo {
    pub index: u64,
    /// Entry the chunk belongs to (None when names are encrypted and locked, or for solid blocks).
    pub entry: Option<String>,
    /// Offset of the chunk's header in the file (None when the format does not expose it, e.g. rar).
    pub offset: Option<u64>,
    pub header_len: u32,
    pub packed: u64,
    pub raw: u64,
    /// "zstd", "lz4", "store", "deflate", "lzma2", "bzip2", ...
    pub codec: String,
    pub level: Option<i32>,
    pub dict_id: Option<u32>,
    /// "blake3:<hex>" or "crc32:<hex>" when known.
    pub hash: Option<String>,
    pub encrypted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub entries: u64,
    pub files: u64,
    pub dirs: u64,
    pub raw: u64,
    pub packed: u64,
    /// packed / raw (0 when raw is 0).
    pub ratio: f64,
    /// Bytes that are not file data (headers, index, padding).
    pub overhead: u64,
}

/// (magic_hex, magic_ascii) for the first 16 bytes of `head`.
pub fn magic_of(head: &[u8]) -> (String, String) {
    let h = &head[..head.len().min(16)];
    let hex = h.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");
    let ascii = h.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
    (hex, ascii)
}
