//! VaultZip crypto: Argon2id KDF, AEAD sealing (AES-256-GCM or XChaCha20-Poly1305) and BLAKE3.
//!
//! Isolated on purpose: nothing else in the workspace touches a cipher or a KDF directly.
//! There is no password-recovery or cracking code here, and there must never be.
#![deny(unsafe_code)]

use serde::{Deserialize, Serialize};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use std::fmt;
use zeroize::{Zeroize, Zeroizing};

/// Which AEAD seals the data. Stored in the container as its `u8` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AeadKind {
    Aes256Gcm = 1,
    XChaCha20Poly1305 = 2,
}

impl AeadKind {
    /// 12 for AES-256-GCM, 24 for XChaCha20-Poly1305.
    pub fn nonce_len(self) -> usize {
        match self {
            AeadKind::Aes256Gcm => 12,
            AeadKind::XChaCha20Poly1305 => 24,
        }
    }
    /// 16 for both.
    pub fn tag_len(self) -> usize { 16 }
    /// "AES-256-GCM" / "XChaCha20-Poly1305".
    pub fn name(self) -> &'static str {
        match self {
            AeadKind::Aes256Gcm => "AES-256-GCM",
            AeadKind::XChaCha20Poly1305 => "XChaCha20-Poly1305",
        }
    }
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(AeadKind::Aes256Gcm),
            2 => Some(AeadKind::XChaCha20Poly1305),
            _ => None,
        }
    }
}

/// Argon2id (v0x13) parameters, stored in the container header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub salt: [u8; 16],
}

impl KdfParams {
    /// 64 MiB, 3 passes, 4 lanes, fresh random salt.
    pub fn recommended() -> Self { Self { m_cost_kib: 64 * 1024, t_cost: 3, p_cost: 4, salt: random_bytes() } }
    /// 256 MiB, 4 passes, 4 lanes, fresh random salt.
    pub fn strong() -> Self { Self { m_cost_kib: 256 * 1024, t_cost: 4, p_cost: 4, salt: random_bytes() } }
    /// Refuse parameters read from an untrusted file that would hang or exhaust memory:
    /// m_cost 8 MiB..=2 GiB, t_cost 1..=32, p_cost 1..=16.
    pub fn validate(&self) -> Result<(), CryptoError> {
        if !(8 * 1024..=2 * 1024 * 1024).contains(&self.m_cost_kib) {
            return Err(CryptoError::BadParams(format!("memory cost {} KiB is outside 8 MiB..2 GiB", self.m_cost_kib)));
        }
        if !(1..=32).contains(&self.t_cost) {
            return Err(CryptoError::BadParams(format!("time cost {} is outside 1..32", self.t_cost)));
        }
        if !(1..=16).contains(&self.p_cost) {
            return Err(CryptoError::BadParams(format!("parallelism {} is outside 1..16", self.p_cost)));
        }
        Ok(())
    }
}

/// A 256-bit key. Zeroed on drop; never printed.
pub struct Key([u8; 32]);

impl Key {
    pub fn from_bytes(b: [u8; 32]) -> Self { Key(b) }
    pub fn as_bytes(&self) -> &[u8; 32] { &self.0 }
}

impl Drop for Key {
    fn drop(&mut self) { self.0.zeroize(); }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("Key(..)") }
}

/// Argon2id(password, params) -> 32-byte master key. Calls `params.validate()` first.
pub fn derive_key(password: &str, params: &KdfParams) -> Result<Key, CryptoError> {
    params.validate()?;
    let p = argon2::Params::new(params.m_cost_kib, params.t_cost, params.p_cost, Some(32))
        .map_err(|e| CryptoError::BadParams(e.to_string()))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p);
    let mut out = Zeroizing::new([0u8; 32]);
    a.hash_password_into(password.as_bytes(), &params.salt, &mut *out)
        .map_err(|e| CryptoError::Internal(e.to_string()))?;
    Ok(Key::from_bytes(*out))
}

/// A purpose-bound sub-key: BLAKE3 `derive_key(context, master)`. Contexts used by the format:
/// "vaultzip 2026 data key", "vaultzip 2026 index key", "vaultzip 2026 key check".
pub fn subkey(master: &Key, context: &str) -> Key { Key::from_bytes(::blake3::derive_key(context, &master.0)) }

/// 16 bytes stored in the header so a wrong password is caught before any data is read:
/// the first 16 bytes of `subkey(master, "vaultzip 2026 key check")`.
pub fn key_check(master: &Key) -> [u8; 16] {
    let k = subkey(master, "vaultzip 2026 key check");
    let mut out = [0u8; 16];
    out.copy_from_slice(&k.0[..16]);
    out
}

/// Fresh random nonce of `kind.nonce_len()` bytes.
pub fn random_nonce(kind: AeadKind) -> Vec<u8> {
    let mut v = vec![0u8; kind.nonce_len()];
    fill_random(&mut v);
    v
}

fn fill_random(buf: &mut [u8]) {
    // An OS RNG failure is unrecoverable: continuing with weak randomness would break every guarantee.
    getrandom::fill(buf).expect("operating system random number generator failed");
}

/// Per-chunk nonce: `base` with `counter` XORed into its last 8 bytes (little-endian).
/// Unique per (key, counter) as long as each counter is used once per archive.
pub fn chunk_nonce(base: &[u8], counter: u64) -> Vec<u8> {
    let mut n = base.to_vec();
    let c = counter.to_le_bytes();
    let start = n.len().saturating_sub(8);
    for (b, x) in n[start..].iter_mut().zip(c.iter()) {
        *b ^= *x;
    }
    n
}

/// Encrypt and authenticate. Returns ciphertext followed by the 16-byte tag.
pub fn seal(kind: AeadKind, key: &Key, nonce: &[u8], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    check_nonce(kind, nonce)?;
    let payload = Payload { msg: plaintext, aad };
    let r = match kind {
        AeadKind::Aes256Gcm => aes_gcm::Aes256Gcm::new(key.0.as_ref().into()).encrypt(nonce.into(), payload),
        AeadKind::XChaCha20Poly1305 => chacha20poly1305::XChaCha20Poly1305::new(key.0.as_ref().into()).encrypt(nonce.into(), payload),
    };
    r.map_err(|_| CryptoError::Internal("encryption failed".into()))
}

/// Verify and decrypt. `CryptoError::AuthFailed` on a wrong key or any tampering.
pub fn open(kind: AeadKind, key: &Key, nonce: &[u8], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CryptoError> {
    check_nonce(kind, nonce)?;
    if sealed.len() < kind.tag_len() {
        return Err(CryptoError::AuthFailed);
    }
    let payload = Payload { msg: sealed, aad };
    let r = match kind {
        AeadKind::Aes256Gcm => aes_gcm::Aes256Gcm::new(key.0.as_ref().into()).decrypt(nonce.into(), payload),
        AeadKind::XChaCha20Poly1305 => chacha20poly1305::XChaCha20Poly1305::new(key.0.as_ref().into()).decrypt(nonce.into(), payload),
    };
    r.map_err(|_| CryptoError::AuthFailed)
}

fn check_nonce(kind: AeadKind, nonce: &[u8]) -> Result<(), CryptoError> {
    if nonce.len() != kind.nonce_len() {
        return Err(CryptoError::BadParams(format!("{} needs a {}-byte nonce, got {}", kind.name(), kind.nonce_len(), nonce.len())));
    }
    Ok(())
}

/// Cryptographically secure random bytes from the OS.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    fill_random(&mut b);
    b
}

/// One-shot BLAKE3-256.
pub fn blake3(data: &[u8]) -> [u8; 32] { *::blake3::hash(data).as_bytes() }

/// Incremental BLAKE3 for streams (`update` + `finalize`).
pub struct Hasher(::blake3::Hasher);
impl Hasher {
    pub fn new() -> Self { Hasher(::blake3::Hasher::new()) }
    pub fn update(&mut self, data: &[u8]) -> &mut Self {
        self.0.update(data);
        self
    }
    pub fn finalize(&self) -> [u8; 32] { *self.0.finalize().as_bytes() }
}
impl Default for Hasher {
    fn default() -> Self { Self::new() }
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }

/// True when this CPU has AES-NI + PCLMULQDQ (AES-256-GCM is then the faster choice).
pub fn has_aes_hardware() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("aes") && std::is_x86_feature_detected!("pclmulqdq")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryptoError {
    /// KDF parameters out of the accepted range, or a bad nonce/key length.
    BadParams(String),
    /// Wrong key, or the data was changed.
    AuthFailed,
    Internal(String),
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CryptoError::BadParams(m) => write!(f, "bad crypto parameters: {m}"),
            CryptoError::AuthFailed => f.write_str("authentication failed (wrong password or damaged data)"),
            CryptoError::Internal(m) => write!(f, "crypto error: {m}"),
        }
    }
}
impl std::error::Error for CryptoError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> Key { Key::from_bytes([b; 32]) }

    #[test]
    fn argon2id_rfc9106_vector() {
        // RFC 9106 section 5.3 (Argon2id): m=32 KiB, t=3, p=4, secret and associated data present.
        use argon2::{Algorithm, Argon2, AssociatedData, ParamsBuilder, Version};
        let params = ParamsBuilder::new().m_cost(32).t_cost(3).p_cost(4).data(AssociatedData::new(&[0x04; 12]).unwrap()).output_len(32).build().unwrap();
        let a = Argon2::new_with_secret(&[0x03; 8], Algorithm::Argon2id, Version::V0x13, params).unwrap();
        let mut out = [0u8; 32];
        a.hash_password_into(&[0x01; 32], &[0x02; 16], &mut out).unwrap();
        assert_eq!(hex(&out), "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659");
    }

    #[test]
    fn derive_key_deterministic_and_password_sensitive() {
        let p = KdfParams { m_cost_kib: 8 * 1024, t_cost: 1, p_cost: 1, salt: [7; 16] };
        let a = derive_key("hunter2", &p).unwrap();
        let b = derive_key("hunter2", &p).unwrap();
        let c = derive_key("hunter3", &p).unwrap();
        assert_eq!(a.as_bytes(), b.as_bytes());
        assert_ne!(a.as_bytes(), c.as_bytes());
        assert_ne!(key_check(&a), key_check(&c));
        assert_eq!(key_check(&a), key_check(&b));
    }

    #[test]
    fn derive_key_validates_first() {
        let p = KdfParams { m_cost_kib: u32::MAX, t_cost: 1, p_cost: 1, salt: [0; 16] };
        assert!(matches!(derive_key("x", &p), Err(CryptoError::BadParams(_))));
    }

    #[test]
    fn blake3_known_answers() {
        assert_eq!(hex(&blake3(b"")), "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262");
        assert_eq!(hex(&blake3(b"abc")), "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85");
        let mut h = Hasher::new();
        h.update(b"a").update(b"bc");
        assert_eq!(h.finalize(), blake3(b"abc"));
    }

    #[test]
    fn params_presets_and_validate() {
        let r = KdfParams::recommended();
        assert_eq!((r.m_cost_kib, r.t_cost, r.p_cost), (65536, 3, 4));
        let s = KdfParams::strong();
        assert_eq!((s.m_cost_kib, s.t_cost, s.p_cost), (262144, 4, 4));
        assert_ne!(r.salt, KdfParams::recommended().salt);
        assert!(r.validate().is_ok() && s.validate().is_ok());
        let ok = KdfParams { m_cost_kib: 8192, t_cost: 1, p_cost: 1, salt: [0; 16] };
        assert!(ok.validate().is_ok());
        let edge = KdfParams { m_cost_kib: 2 * 1024 * 1024, t_cost: 32, p_cost: 16, salt: [0; 16] };
        assert!(edge.validate().is_ok());
        for bad in [
            KdfParams { m_cost_kib: 8191, ..ok.clone() },
            KdfParams { m_cost_kib: 2 * 1024 * 1024 + 1, ..ok.clone() },
            KdfParams { t_cost: 0, ..ok.clone() },
            KdfParams { t_cost: 33, ..ok.clone() },
            KdfParams { p_cost: 0, ..ok.clone() },
            KdfParams { p_cost: 17, ..ok.clone() },
        ] {
            assert!(matches!(bad.validate(), Err(CryptoError::BadParams(_))), "{bad:?}");
        }
    }

    #[test]
    fn aead_roundtrip_and_tamper() {
        for kind in [AeadKind::Aes256Gcm, AeadKind::XChaCha20Poly1305] {
            let k = key(9);
            let nonce = random_nonce(kind);
            assert_eq!(nonce.len(), kind.nonce_len());
            let sealed = seal(kind, &k, &nonce, b"hdr", b"hello world").unwrap();
            assert_eq!(sealed.len(), 11 + kind.tag_len());
            assert_eq!(open(kind, &k, &nonce, b"hdr", &sealed).unwrap(), b"hello world");
            // empty plaintext
            let e = seal(kind, &k, &nonce, b"", b"").unwrap();
            assert_eq!(open(kind, &k, &nonce, b"", &e).unwrap(), b"");
            // wrong key / aad / nonce
            assert_eq!(open(kind, &key(8), &nonce, b"hdr", &sealed), Err(CryptoError::AuthFailed));
            assert_eq!(open(kind, &k, &nonce, b"hdR", &sealed), Err(CryptoError::AuthFailed));
            assert_eq!(open(kind, &k, &chunk_nonce(&nonce, 1), b"hdr", &sealed), Err(CryptoError::AuthFailed));
            // every single bit flip in ciphertext+tag fails
            for i in 0..sealed.len() {
                for bit in 0..8 {
                    let mut t = sealed.clone();
                    t[i] ^= 1 << bit;
                    assert_eq!(open(kind, &k, &nonce, b"hdr", &t), Err(CryptoError::AuthFailed));
                }
            }
            // truncated
            assert_eq!(open(kind, &k, &nonce, b"hdr", &sealed[..5]), Err(CryptoError::AuthFailed));
            assert_eq!(open(kind, &k, &nonce, b"hdr", &[]), Err(CryptoError::AuthFailed));
        }
    }

    #[test]
    fn nonce_length_errors() {
        let k = key(1);
        for (kind, bad) in [(AeadKind::Aes256Gcm, 24usize), (AeadKind::XChaCha20Poly1305, 12), (AeadKind::Aes256Gcm, 0)] {
            let n = vec![0u8; bad];
            assert!(matches!(seal(kind, &k, &n, b"", b"x"), Err(CryptoError::BadParams(_))));
            assert!(matches!(open(kind, &k, &n, b"", &[0u8; 32]), Err(CryptoError::BadParams(_))));
        }
    }

    #[test]
    fn chunk_nonce_properties() {
        for len in [12usize, 24] {
            let base: Vec<u8> = (0..len as u8).map(|i| i.wrapping_mul(37).wrapping_add(5)).collect();
            assert_eq!(chunk_nonce(&base, 0), base);
            let mut seen = std::collections::HashSet::new();
            for c in 0..2000u64 {
                let n = chunk_nonce(&base, c);
                assert_eq!(n.len(), len);
                assert_eq!(&n[..len - 8], &base[..len - 8]);
                assert!(seen.insert(n));
            }
            assert!(seen.insert(chunk_nonce(&base, u64::MAX)));
        }
        let n = chunk_nonce(&[0u8; 12], 0x0102);
        assert_eq!(&n[4..], &[2, 1, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn subkeys_are_separated() {
        let m = key(3);
        let a = subkey(&m, "vaultzip 2026 data key");
        let b = subkey(&m, "vaultzip 2026 index key");
        assert_ne!(a.as_bytes(), b.as_bytes());
        assert_ne!(a.as_bytes(), m.as_bytes());
        assert_eq!(a.as_bytes(), subkey(&m, "vaultzip 2026 data key").as_bytes());
        assert_eq!(key_check(&m), subkey(&m, "vaultzip 2026 key check").as_bytes()[..16]);
    }

    #[test]
    fn misc() {
        assert_eq!(format!("{:?}", key(1)), "Key(..)");
        assert_ne!(random_bytes::<32>(), random_bytes::<32>());
        assert_eq!(AeadKind::from_u8(1), Some(AeadKind::Aes256Gcm));
        assert_eq!(AeadKind::from_u8(2), Some(AeadKind::XChaCha20Poly1305));
        assert_eq!(AeadKind::from_u8(0), None);
        assert_eq!(AeadKind::Aes256Gcm.name(), "AES-256-GCM");
        let _ = has_aes_hardware();
    }
}
