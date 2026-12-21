//! The `.vzip` container. See `SPEC.md` in this crate for the byte layout.
//!
//! Design goals, in order: every byte is explainable by `inspect`; data is authenticated
//! (AEAD tags, BLAKE3); packing and unpacking use every core with bounded memory; a wrong
//! password is caught from the header alone; names can be hidden.
#![deny(unsafe_code)]

pub mod inspect;
pub use inspect::*;

mod index;
mod inspector;
mod layout;
mod reader;
mod util;
mod writer;
#[cfg(test)]
mod tests;

pub use vaultzip_codec::Codec;
pub use vaultzip_crypto::{AeadKind, KdfParams};
pub use vaultzip_io_pipeline::{NullObserver, Observer, Telemetry};

use serde::Serialize;
use std::fmt;
use std::path::{Path, PathBuf};

pub const EXTENSION: &str = "vzip";

/// True when the file starts with the .vzip magic bytes.
pub fn is_vzip(path: &Path) -> bool {
    use std::io::Read;
    let mut b = [0u8; 8];
    std::fs::File::open(util::fs_path(path)).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == layout::MAGIC
}

#[derive(Debug, Clone)]
pub struct WriteOptions {
    pub codec: Codec,
    pub level: i32,
    /// Bytes per frame. Default 4 MiB.
    pub chunk_size: usize,
    /// 0 = one per logical core.
    pub threads: usize,
    pub password: Option<String>,
    /// Default: AES-256-GCM when `vaultzip_crypto::has_aes_hardware()`, else XChaCha20-Poly1305.
    pub aead: AeadKind,
    /// None = `KdfParams::recommended()`.
    pub kdf: Option<KdfParams>,
    /// Hide names (the index is sealed). Only used with a password. Default true.
    pub encrypt_names: bool,
    /// Train a zstd dictionary for many small files. Default true.
    pub dictionary: bool,
    /// Store frames that don't shrink, and skip compressing media/archives. Default true.
    pub smart_store: bool,
}

impl Default for WriteOptions {
    fn default() -> Self {
        WriteOptions {
            codec: Codec::Zstd,
            level: 3,
            chunk_size: 4 << 20,
            threads: 0,
            password: None,
            aead: if vaultzip_crypto::has_aes_hardware() { AeadKind::Aes256Gcm } else { AeadKind::XChaCha20Poly1305 },
            kdf: None,
            encrypt_names: true,
            dictionary: true,
            smart_store: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct WriteReport {
    pub files: u64,
    pub dirs: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub chunks: u64,
    pub millis: u64,
    /// (path, reason) for sources that could not be read.
    pub skipped: Vec<(String, String)>,
}

/// Pack `sources` (files and folders; each stored under its own name, folders recursively) into
/// `output`. Writes `<output>.vzip-part` and renames it on success; removes it on error or cancel.
pub fn create(output: &Path, sources: &[PathBuf], opts: &WriteOptions, obs: &dyn Observer) -> Result<WriteReport, FormatError> {
    writer::create(output, sources, opts, obs)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Entry {
    /// Forward slashes, no leading slash, never ".." components.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub packed: u64,
    /// Unix seconds.
    pub mtime: Option<i64>,
    /// Windows file attributes.
    pub attrs: u32,
    pub chunks: u32,
    /// BLAKE3 of the whole file, lowercase hex.
    pub blake3: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ExtractReport {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub errors: Vec<(String, String)>,
    pub millis: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TestReport {
    pub files: u64,
    pub bytes: u64,
    pub errors: Vec<(String, String)>,
    pub millis: u64,
}

pub use reader::Archive;

/// Inspect the container. Works without the password: header, KDF/AEAD parameters and the frame
/// layout are always reported; names and hashes that live in the sealed index need the password.
/// A password that is supplied but wrong gives `WrongPassword`.
pub fn inspect(path: &Path, password: Option<&str>) -> Result<InspectReport, FormatError> { inspector::inspect(path, password) }

#[derive(Debug)]
pub enum FormatError {
    NotVzip,
    UnsupportedVersion(u16),
    PasswordNeeded,
    WrongPassword,
    Corrupt(String),
    Io(std::io::Error),
    Cancelled,
    Other(String),
}

impl FormatError {
    /// The engine's error strings: "PASSWORD_NEEDED", "WRONG_PASSWORD", "Cancelled", or a plain message.
    pub fn code(&self) -> String {
        match self {
            FormatError::PasswordNeeded => "PASSWORD_NEEDED".into(),
            FormatError::WrongPassword => "WRONG_PASSWORD".into(),
            FormatError::Cancelled => "Cancelled".into(),
            other => other.to_string(),
        }
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::NotVzip => f.write_str("This isn't a VaultZip archive."),
            FormatError::UnsupportedVersion(v) => write!(f, "This archive was made by a newer VaultZip (format {v})."),
            FormatError::PasswordNeeded => f.write_str("PASSWORD_NEEDED"),
            FormatError::WrongPassword => f.write_str("WRONG_PASSWORD"),
            FormatError::Corrupt(m) => write!(f, "Damaged: {m}"),
            FormatError::Io(e) => write!(f, "{e}"),
            FormatError::Cancelled => f.write_str("Cancelled"),
            FormatError::Other(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for FormatError {}
impl From<std::io::Error> for FormatError {
    fn from(e: std::io::Error) -> Self { FormatError::Io(e) }
}
