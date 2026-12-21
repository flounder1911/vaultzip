# The .vzip container, format 1.0

All integers are little-endian. All structures are fixed-size unless stated. Offsets are byte offsets
from the start of the structure. "Reserved" bytes are written as zero and ignored on read (they are
still covered by the header digest). A reader refuses a **major** version it does not know and accepts
any **minor** version of a known major.

```
offset 0     Header            256 bytes
offset 256   Dictionary        dict_stored_len bytes (0 when flag "has dictionary" is clear)
             Data frames       frame 0, frame 1, ...   (each: 64-byte frame header + payload)
index_off    Index             index_len bytes (zstd, sealed when encrypted)
listing_off  Name listing      listing_len bytes (only: password set and names NOT hidden)
EOF-160      Trailer           160 bytes
```

The pieces are contiguous: a valid file has no gaps and nothing after the trailer.

## 1. Header (256 bytes at offset 0)

| Off | Size | Field | Notes |
|---|---|---|---|
| 0 | 8 | magic | `89 56 5A 49 50 0D 0A 1A` = 0x89 "VZIP" CR LF Ctrl-Z. High bit set, CRLF and Ctrl-Z catch 7-bit and line-ending transfer damage (PNG style). |
| 8 | 2 | version_major | 1. Unknown major: refuse. |
| 10 | 2 | version_minor | 0. |
| 12 | 4 | flags | bit0 encrypted, bit1 names hidden (index sealed, no listing), bit2 has dictionary, bit3 has plaintext listing. Unknown bits ignored. |
| 16 | 4 | header_len | 256. |
| 20 | 1 | default_codec | 0 store, 1 zstd, 2 lz4. |
| 21 | 1 | default_level | signed. |
| 22 | 1 | aead | 0 none, 1 AES-256-GCM, 2 XChaCha20-Poly1305. |
| 23 | 1 | kdf | 0 none, 1 Argon2id v0x13. |
| 24 | 4 | chunk_size | bytes per frame, 1..=67108864 (64 MiB cap enforced on read). |
| 28 | 4 | reserved | |
| 32 | 8 | created | Unix seconds, signed. |
| 40 | 16 | reserved | |
| 56 | 24 | writer | UTF-8, zero padded ("VaultZip 1.0"). |
| 80 | 4 | kdf_m_cost_kib | Argon2id memory in KiB (0 when unencrypted). |
| 84 | 4 | kdf_t_cost | passes. |
| 88 | 4 | kdf_p_cost | lanes. |
| 92 | 4 | reserved | |
| 96 | 16 | kdf_salt | random. |
| 112 | 16 | key_check | `vaultzip_crypto::key_check(master)`; compared before anything else is read. |
| 128 | 24 | data_nonce | base nonce for frames; first `nonce_len` bytes used (12 AES-GCM, 24 XChaCha). |
| 152 | 24 | index_nonce | base nonce for the index. |
| 176 | 4 | dict_id | zstd dictionary id (0 none). |
| 180 | 4 | dict_stored_len | bytes at offset 256 (includes the 16-byte tag when sealed). |
| 184 | 4 | dict_raw_len | dictionary size before sealing. |
| 188 | 4 | reserved | |
| 192 | 32 | reserved | |
| 224 | 32 | header_digest | BLAKE3 of bytes 0..224. |

When encrypted, `header_digest` is appended to the AAD of every sealed item, so changing any header
byte (KDF parameters included) makes authentication fail.

Key schedule: `master = Argon2id(password, m, t, p, salt)`; `data_key = subkey(master, "vaultzip 2026 data key")`;
`index_key = subkey(master, "vaultzip 2026 index key")`; `key_check = key_check(master)`.

## 2. Dictionary (offset 256)

A zstd dictionary (trained when at least 32 files smaller than 64 KiB exist), `dict_raw_len` bytes.
Sealed when encrypted: nonce = `chunk_nonce(data_nonce, 0xFFFF_FFFF_FFFF_FFFF)`, AAD = `"VZDICT" || header_digest`, key = data_key.

## 3. Data frame

Frame k (0-based over the whole archive) = 64-byte frame header + `packed_len` payload bytes.

| Off | Size | Field |
|---|---|---|
| 0 | 4 | magic `56 5A 46 52` ("VZFR") |
| 4 | 4 | entry id (index into the entry list) |
| 8 | 4 | chunk index within the entry |
| 12 | 1 | codec (0 store, 1 zstd, 2 lz4) |
| 13 | 1 | level (signed) |
| 14 | 1 | flags: bit0 payload sealed, bit1 `hash` valid |
| 15 | 1 | reserved |
| 16 | 4 | raw_len (<= chunk_size) |
| 20 | 4 | packed_len (payload bytes on disk, includes the 16-byte tag when sealed) |
| 24 | 4 | dict_id (0 none) |
| 28 | 32 | hash: BLAKE3 of the raw bytes when unencrypted; all zero when encrypted |
| 60 | 4 | checksum: first 4 bytes of BLAKE3 of bytes 0..60 |

Payload = codec frame. When encrypted: `seal(aead, data_key, chunk_nonce(data_nonce, k), aad, codec_frame)`,
`aad = frame_header(64) || header_digest(32)`.
Read limits: `raw_len <= chunk_size`, `packed_len <= raw_len + raw_len/8 + 4096 + 16`.

## 4. Index

`stored = seal(index_key, chunk_nonce(index_nonce, 0), "VZIDX" || header_digest, zstd(raw))` (plain `zstd(raw)` when unencrypted).

```
0   4  magic "VZIX"      4 2 index version = 1     6 2 reserved     8 8 reserved
16  entries: entry_count x { 80-byte record, then path_len bytes of UTF-8 path }
    frames:  frame_count x 56-byte record
```
Entry record: 0 path_len u32; 4 kind u8 (0 file, 1 dir); 5 reserved[3]; 8 size u64; 16 mtime i64 (i64::MIN none);
24 attrs u32 (Windows attributes); 28 reserved; 32 first_frame u64; 40 frame_count u32; 44 reserved; 48 blake3[32] of the whole file (zero for dirs).
Paths use `/`, are relative, and are validated on open (no absolute, drive letters, "..", empty parts, ':', control characters, reserved device names).

Frame record (56): 0 offset u64 (of the frame header); 8 packed u32; 12 raw u32; 16 codec u8; 17 level i8; 18 reserved[2]; 20 dict_id u32; 24 blake3[32] of raw.

Required on open: file entries own consecutive runs of frames in entry order; entry size = sum of its frames' raw; frame offsets contiguous from the
end of the dictionary to `index_off`. Caps: raw size 1 GiB and at most 64 x stored + 64 KiB, 8,000,000 entries, 16,000,000 frames, path 32,000 bytes.

## 5. Name listing

Present when a password is set and names are not hidden: `zstd(raw)`, unsealed. `raw`: "VZLS", count u32, then per entry
`path_len u32, kind u8, reserved[3], size u64, mtime i64, path`. No hashes. Advisory only; with the password the sealed index is authoritative.

## 6. Trailer (160 bytes at EOF-160)

| Off | Size | Field |
|---|---|---|
| 0 | 8 | index_offset |
| 8 | 8 | index_len (stored) |
| 16 | 8 | index_raw_len |
| 24 | 8 | entry_count |
| 32 | 8 | frame_count |
| 40 | 8 | listing_offset (0 none) |
| 48 | 8 | listing_len |
| 56 | 8 | listing_raw_len |
| 64 | 8 | total_raw (sum of file sizes) |
| 72 | 8 | reserved |
| 80 | 32 | index_digest: BLAKE3 of stored index bytes |
| 112 | 32 | listing_digest: BLAKE3 of stored listing bytes (zero if none) |
| 144 | 8 | checksum: first 8 bytes of BLAKE3 of bytes 0..144 |
| 152 | 8 | magic `56 5A 49 50 45 4E 44 1A` ("VZIPEND" Ctrl-Z) |

Every offset/length is checked against the file size before use.

## 7. Open sequence

Magic, version, header digest. If encrypted: password required (`PasswordNeeded`), derive, compare key_check (`WrongPassword`).
Trailer. Index: digest, open, decompress, parse, validate. Dictionary. Frames are read afterwards, each verified (frame checksum, AEAD tag,
BLAKE3, entry and chunk id).
