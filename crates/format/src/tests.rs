use super::*;
use crate::index::*;
use crate::layout::*;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use vaultzip_crypto::KdfParams;

struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Tmp {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!("vzfmt-{}-{}-{}", std::process::id(), tag, N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn p(&self, s: &str) -> PathBuf { self.0.join(s) }
}
impl Drop for Tmp {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> { (0..n).map(|_| self.next() as u8).collect() }
}

fn text(n: usize, seed: u64) -> Vec<u8> {
    let words = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet"];
    let mut r = Rng(seed | 1);
    let mut s = String::new();
    while s.len() < n {
        s.push_str(words[(r.next() % 10) as usize]);
        s.push(' ');
    }
    s.truncate(n);
    s.into_bytes()
}

fn kdf() -> KdfParams {
    let mut k = KdfParams::recommended();
    k.m_cost_kib = 8192;
    k.t_cost = 1;
    k.p_cost = 1;
    k
}

fn opts(pw: Option<&str>, aead: AeadKind) -> WriteOptions {
    WriteOptions { chunk_size: 64 * 1024, threads: 4, password: pw.map(String::from), aead, kdf: Some(kdf()), ..WriteOptions::default() }
}

fn make_tree(root: &Path) {
    fs::create_dir_all(root.join("a/b/c")).unwrap();
    fs::create_dir_all(root.join("empty_dir")).unwrap();
    fs::create_dir_all(root.join("a/also empty")).unwrap();
    fs::write(root.join("empty.txt"), b"").unwrap();
    fs::write(root.join("a/small.txt"), b"hello world").unwrap();
    fs::write(root.join("a/b/c/deep.txt"), text(5000, 3)).unwrap();
    fs::write(root.join("unicodé-файл-日本語.txt"), "ünïcödé content").unwrap();
    fs::write(root.join("a/big.bin"), text(300_000, 9)).unwrap();
    let mut r = Rng(77);
    fs::write(root.join("a/exact.bin"), r.bytes(128 * 1024)).unwrap(); // exact multiple of the chunk size
    fs::write(root.join("photo.jpg"), text(100_000, 5)).unwrap();
}

fn list(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    fn rec(base: &Path, dir: &Path, out: &mut Vec<(String, Option<Vec<u8>>)>) {
        let mut v: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        v.sort();
        for p in v {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            if p.is_dir() {
                out.push((rel, None));
                rec(base, &p, out);
            } else {
                out.push((rel, Some(fs::read(&p).unwrap())));
            }
        }
    }
    let mut out = Vec::new();
    rec(root, root, &mut out);
    out
}

fn pack(t: &Tmp, src: &Path, name: &str, o: &WriteOptions) -> PathBuf {
    let out = t.p(name);
    create(&out, &[src.to_path_buf()], o, &NullObserver).unwrap();
    assert!(!util::part_path(&out).exists());
    out
}

fn roundtrip(pw: Option<&str>, aead: AeadKind) {
    let t = Tmp::new("rt");
    let src = t.p("tree");
    make_tree(&src);
    let o = opts(pw, aead);
    let out = pack(&t, &src, "x.vzip", &o);
    assert!(is_vzip(&out));
    let a = Archive::open(&out, pw).unwrap();
    assert_eq!(a.encrypted(), pw.is_some());
    let dest = t.p("out");
    let rep = a.extract(&dest, false, &NullObserver).unwrap();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert_eq!(rep.files, 7);
    assert_eq!(list(&src), list(&dest.join("tree")));
    let tr = a.test(&NullObserver).unwrap();
    assert!(tr.errors.is_empty());
    assert_eq!(tr.files, 7);
    // Streaming one entry.
    let i = a.entries().iter().position(|e| e.path == "tree/a/big.bin").unwrap();
    let mut buf = Vec::new();
    let n = a.read_entry(i, &mut buf, &NullObserver).unwrap();
    assert_eq!(n as usize, buf.len());
    assert_eq!(buf, fs::read(src.join("a/big.bin")).unwrap());
    assert!(a.entries()[i].chunks > 1);
}

#[test]
fn roundtrip_plain() { roundtrip(None, AeadKind::Aes256Gcm); }
#[test]
fn roundtrip_aes() { roundtrip(Some("correct horse"), AeadKind::Aes256Gcm); }
#[test]
fn roundtrip_xchacha() { roundtrip(Some("correct horse"), AeadKind::XChaCha20Poly1305); }

#[test]
fn smart_store_media() {
    let t = Tmp::new("media");
    let src = t.p("tree");
    make_tree(&src);
    let out = pack(&t, &src, "x.vzip", &opts(None, AeadKind::Aes256Gcm));
    let rep = inspect(&out, None).unwrap();
    let jpg: Vec<_> = rep.chunks.iter().filter(|c| c.entry.as_deref() == Some("tree/photo.jpg")).collect();
    assert!(!jpg.is_empty() && jpg.iter().all(|c| c.codec == "store"));
    let txt: Vec<_> = rep.chunks.iter().filter(|c| c.entry.as_deref() == Some("tree/a/big.bin")).collect();
    assert!(txt.iter().all(|c| c.codec == "zstd"));
}

#[test]
fn many_small_files_use_dictionary() {
    let t = Tmp::new("dict");
    let src = t.p("tree");
    fs::create_dir_all(&src).unwrap();
    for i in 0..200 {
        let body = format!("{{\"id\":{i},\"name\":\"item number {i}\",\"tags\":[\"alpha\",\"bravo\",\"charlie\"],\"desc\":\"{}\"}}", String::from_utf8(text(1500 + i * 7, i as u64 + 1)).unwrap());
        fs::write(src.join(format!("f{i:03}.json")), body).unwrap();
    }
    for pw in [None, Some("pw")] {
        let out = pack(&t, &src, "d.vzip", &opts(pw, AeadKind::Aes256Gcm));
        let rep = inspect(&out, pw).unwrap();
        assert!(rep.fields.iter().any(|f| f.label == "Dictionary"), "no dictionary was trained");
        let with = rep.chunks.iter().filter(|c| c.dict_id.is_some()).count();
        assert!(with > 100, "only {with} frames used the dictionary");
        let a = Archive::open(&out, pw).unwrap();
        let dest = t.p("o");
        let _ = fs::remove_dir_all(&dest);
        a.extract(&dest, false, &NullObserver).unwrap();
        assert_eq!(list(&src), list(&dest.join("tree")));
    }
}

#[test]
fn wrong_and_missing_password() {
    let t = Tmp::new("pw");
    let src = t.p("tree");
    make_tree(&src);
    let out = pack(&t, &src, "x.vzip", &opts(Some("right"), AeadKind::Aes256Gcm));
    assert!(matches!(Archive::open(&out, None), Err(FormatError::PasswordNeeded)));
    let start = std::time::Instant::now();
    assert!(matches!(Archive::open(&out, Some("wrong")), Err(FormatError::WrongPassword)));
    assert!(start.elapsed().as_secs() < 5);
    assert!(matches!(inspect(&out, Some("wrong")), Err(FormatError::WrongPassword)));
    let rep = inspect(&out, None).unwrap();
    let e = rep.encryption.unwrap();
    assert!(!e.unlocked && e.names_encrypted);
    assert!(rep.chunks.iter().all(|c| c.entry.is_none() && c.hash.is_none()));
    let rep = inspect(&out, Some("right")).unwrap();
    assert!(rep.encryption.unwrap().unlocked);
    assert!(rep.chunks.iter().all(|c| c.entry.is_some() && c.hash.is_some()));
    assert_eq!(FormatError::WrongPassword.code(), "WRONG_PASSWORD");
}

#[test]
fn hidden_names_not_in_raw_bytes_and_listing_mode() {
    let t = Tmp::new("names");
    let src = t.p("tree");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("topsecret_filename_zq.txt"), text(3000, 1)).unwrap();
    for (hide, expect) in [(true, false), (false, true)] {
        let mut o = opts(Some("pw"), AeadKind::Aes256Gcm);
        o.encrypt_names = hide;
        let out = pack(&t, &src, "n.vzip", &o);
        let raw = fs::read(&out).unwrap();
        let needle = b"topsecret_filename_zq";
        let found = raw.windows(needle.len()).any(|w| w == needle);
        if hide {
            assert!(!found, "hidden names must not appear in the raw bytes");
        }
        let rep = inspect(&out, None).unwrap();
        let visible = rep.chunks.iter().any(|c| c.entry.as_deref().is_some_and(|n| n.contains("topsecret")));
        assert_eq!(visible, expect);
        assert!(Archive::open(&out, None).is_err());
        assert_eq!(rep.encryption.unwrap().names_encrypted, hide);
    }
}

fn damaged(path: &Path, pw: Option<&str>) -> bool {
    match Archive::open(path, pw) {
        Err(_) => true,
        Ok(a) => match a.test(&NullObserver) {
            Err(_) => true,
            Ok(r) => !r.errors.is_empty(),
        },
    }
}

fn flip(path: &Path, at: u64) {
    let mut b = fs::read(path).unwrap();
    b[at as usize] ^= 0x40;
    fs::write(path, b).unwrap();
}

#[test]
fn tamper_detected() {
    for pw in [None, Some("pw")] {
        let t = Tmp::new("tamper");
        let src = t.p("tree");
        make_tree(&src);
        let good = pack(&t, &src, "x.vzip", &opts(pw, AeadKind::Aes256Gcm));
        assert!(!damaged(&good, pw));
        let rep = inspect(&good, pw).unwrap();
        let c = rep.chunks.iter().find(|c| c.packed > 100).unwrap();
        let off = c.offset.unwrap();
        let idx = rep.regions.iter().find(|r| r.kind == "index").unwrap().clone();
        let targets: Vec<(&str, u64)> = vec![
            ("frame payload", off + 64 + 40),
            ("frame header", off + 17),
            ("frame header reserved", off + 15),
            ("index", idx.offset + idx.len / 2),
            ("header kdf params", 84),
            ("header chunk size", 24),
            ("trailer", rep.file_size - 100),
        ];
        for (what, at) in targets {
            let bad = t.p("bad.vzip");
            fs::copy(&good, &bad).unwrap();
            flip(&bad, at);
            assert!(damaged(&bad, pw), "{what} tamper (password {pw:?}) went unnoticed");
            let _ = inspect(&bad, pw);
        }
    }
}

#[test]
fn fuzz_truncate_and_flip() {
    for pw in [None, Some("pw")] {
        let t = Tmp::new("fuzz");
        let src = t.p("tree");
        make_tree(&src);
        let good = pack(&t, &src, "x.vzip", &opts(pw, AeadKind::XChaCha20Poly1305));
        let raw = fs::read(&good).unwrap();
        let mut r = Rng(0xC0FFEE);
        let bad = t.p("bad.vzip");
        for _ in 0..50 {
            let cut = (r.next() as usize) % raw.len();
            fs::write(&bad, &raw[..cut]).unwrap();
            assert!(Archive::open(&bad, pw).is_err(), "truncated at {cut} opened");
            let _ = inspect(&bad, pw);
            let _ = is_vzip(&bad);
        }
        for _ in 0..120 {
            let mut b = raw.clone();
            let n = 1 + (r.next() % 3) as usize;
            for _ in 0..n {
                let at = (r.next() as usize) % b.len();
                b[at] ^= 1 << (r.next() % 8);
            }
            fs::write(&bad, &b).unwrap();
            if b != raw {
                assert!(damaged(&bad, pw), "random flips went unnoticed");
            }
            let _ = inspect(&bad, pw);
        }
    }
}

fn rewrite_names(path: &Path, f: impl Fn(&mut Vec<EntryRec>)) {
    let raw = fs::read(path).unwrap();
    let tr: [u8; TRAILER_SIZE] = raw[raw.len() - TRAILER_SIZE..].try_into().unwrap();
    let (mut tr, _) = Trailer::decode(&tr).unwrap();
    let stored = &raw[tr.index_offset as usize..(tr.index_offset + tr.index_len) as usize];
    let idx = vaultzip_codec::decompress(Codec::Zstd, stored, tr.index_raw_len as usize).unwrap();
    let (mut e, fr) = parse_index(&idx, tr.entry_count, tr.frame_count).unwrap();
    f(&mut e);
    let nraw = serialize_index(&e, &fr);
    let (z, _) = vaultzip_codec::compress(Codec::Zstd, 3, &nraw).unwrap();
    tr.index_len = z.len() as u64;
    tr.index_raw_len = nraw.len() as u64;
    tr.index_digest = vaultzip_crypto::blake3(&z);
    let mut out = raw[..tr.index_offset as usize].to_vec();
    out.extend_from_slice(&z);
    out.extend_from_slice(&tr.encode());
    fs::write(path, out).unwrap();
}

#[test]
fn traversal_names_refused() {
    let t = Tmp::new("trav");
    let src = t.p("tree");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("one.txt"), b"data").unwrap();
    let out = pack(&t, &src, "x.vzip", &opts(None, AeadKind::Aes256Gcm));
    // Sanity: rewriting with the same names keeps it valid.
    rewrite_names(&out, |_| {});
    assert!(Archive::open(&out, None).is_ok());
    for bad in [
        "../evil.txt", "/abs.txt", "C:/x.txt", "C:evil", "a/../b", "a//b", "a/b/", "", "a:stream", "x\ty", "dir\\file", "tree/con", "tree/..", "tree/./x",
        "a/nul.txt", "trailingdot.", "q?.txt", "\u{1}ctl",
    ] {
        rewrite_names(&out, |e| {
            let i = e.iter().position(|x| !x.is_dir).unwrap();
            e[i].path = bad.to_string();
        });
        let r = Archive::open(&out, None);
        assert!(matches!(r, Err(FormatError::Corrupt(_))), "{bad:?} was accepted");
        // restore for the next iteration
        rewrite_names(&out, |e| {
            let i = e.iter().position(|x| !x.is_dir).unwrap();
            e[i].path = "tree/one.txt".to_string();
        });
        let dest = t.p("dest");
        assert!(Archive::open(&out, None).unwrap().extract(&dest, false, &NullObserver).is_ok());
        assert!(!t.0.join("evil.txt").exists());
    }
    assert!(util::safe_entry_path("tree/ok name.txt"));
}

struct CancelOnBytes(AtomicBool);
impl Observer for CancelOnBytes {
    fn bytes(&self, _n: u64) { self.0.store(true, Ordering::SeqCst); }
    fn cancelled(&self) -> bool { self.0.load(Ordering::SeqCst) }
}

fn has_part_files(root: &Path) -> bool {
    fn rec(d: &Path) -> bool {
        fs::read_dir(d).map(|rd| rd.filter_map(|e| e.ok()).any(|e| {
            let p = e.path();
            p.to_string_lossy().ends_with(".vzip-part") || (p.is_dir() && rec(&p))
        })).unwrap_or(false)
    }
    rec(root)
}

#[test]
fn cancel_removes_part_files() {
    let t = Tmp::new("cancel");
    let src = t.p("tree");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("big.bin"), text(3_000_000, 4)).unwrap();
    fs::write(src.join("big2.bin"), text(3_000_000, 5)).unwrap();
    let out = t.p("c.vzip");
    let r = create(&out, &[src.clone()], &opts(None, AeadKind::Aes256Gcm), &CancelOnBytes(AtomicBool::new(false)));
    assert!(matches!(r, Err(FormatError::Cancelled)));
    assert!(!out.exists() && !util::part_path(&out).exists());
    // Extraction cancel.
    let good = pack(&t, &src, "g.vzip", &opts(None, AeadKind::Aes256Gcm));
    let a = Archive::open(&good, None).unwrap();
    let dest = t.p("dest");
    let r = a.extract(&dest, false, &CancelOnBytes(AtomicBool::new(false)));
    assert!(matches!(r, Err(FormatError::Cancelled)));
    assert!(!has_part_files(&dest));
    assert!(!dest.join("tree/big.bin").exists() || fs::metadata(dest.join("tree/big.bin")).unwrap().len() == 3_000_000);
}

#[test]
fn regions_cover_whole_file() {
    let t = Tmp::new("regions");
    let src = t.p("tree");
    make_tree(&src);
    for (pw, hide) in [(None, true), (Some("pw"), true), (Some("pw"), false)] {
        let mut o = opts(pw, AeadKind::Aes256Gcm);
        o.encrypt_names = hide;
        let out = pack(&t, &src, "r.vzip", &o);
        for rep in [inspect(&out, None).unwrap(), inspect(&out, pw).unwrap()] {
            let mut pos = 0;
            for r in &rep.regions {
                assert_eq!(r.offset, pos, "regions must be contiguous: {:?}", rep.regions);
                assert!(r.len > 0);
                pos += r.len;
            }
            assert_eq!(pos, rep.file_size);
            assert!(rep.regions.iter().all(|r| r.kind != "gap"));
            assert!(rep.warnings.is_empty(), "{:?}", rep.warnings);
            assert_eq!(rep.magic_hex.split(' ').count(), 16);
            assert_eq!(rep.version.as_deref(), Some("1.0"));
        }
        // Trailing bytes: gap + warning.
        let mut b = fs::read(&out).unwrap();
        b.extend_from_slice(&[1, 2, 3, 4, 5]);
        fs::write(&out, &b).unwrap();
        let rep = inspect(&out, None).unwrap();
        assert!(rep.warnings.iter().any(|w| w.contains("extra bytes")));
        assert_eq!(rep.regions.iter().map(|r| r.len).sum::<u64>(), rep.file_size);
        assert_eq!(rep.regions.last().unwrap().kind, "gap");
        assert!(Archive::open(&out, pw).is_err());
    }
}

#[test]
fn overwrite_attrs_and_mtime() {
    let t = Tmp::new("attrs");
    let src = t.p("tree");
    fs::create_dir_all(&src).unwrap();
    let f = src.join("ro.txt");
    fs::write(&f, b"readonly data").unwrap();
    let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
    fs::File::options().write(true).open(&f).unwrap().set_modified(when).unwrap();
    let mut p = fs::metadata(&f).unwrap().permissions();
    p.set_readonly(true);
    fs::set_permissions(&f, p).unwrap();
    let out = pack(&t, &src, "x.vzip", &opts(None, AeadKind::Aes256Gcm));
    let a = Archive::open(&out, None).unwrap();
    let dest = t.p("dest");
    let rep = a.extract(&dest, false, &NullObserver).unwrap();
    assert_eq!(rep.files, 1);
    let got = dest.join("tree/ro.txt");
    // attrs holds Windows file attributes (SPEC.md), so read-only comes back on Windows only.
    if cfg!(windows) {
        assert!(fs::metadata(&got).unwrap().permissions().readonly());
    }
    assert_eq!(fs::metadata(&got).unwrap().modified().unwrap(), when);
    // Existing target: skipped without overwrite, replaced with it.
    let rep = a.extract(&dest, false, &NullObserver).unwrap();
    assert_eq!((rep.files, rep.skipped), (0, 1));
    let rep = a.extract(&dest, true, &NullObserver).unwrap();
    assert_eq!(rep.files, 1);
    assert_eq!(fs::read(&got).unwrap(), b"readonly data");
    let mut p = fs::metadata(&f).unwrap().permissions();
    p.set_readonly(false);
    let _ = fs::set_permissions(&f, p);
    let mut p = fs::metadata(&got).unwrap().permissions();
    p.set_readonly(false);
    let _ = fs::set_permissions(&got, p);
}

#[test]
fn unreadable_sources_are_skipped_and_version_checked() {
    let t = Tmp::new("skip");
    let src = t.p("tree");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"x").unwrap();
    let out = t.p("s.vzip");
    let rep = create(&out, &[src.clone(), t.p("does-not-exist")], &opts(None, AeadKind::Aes256Gcm), &NullObserver).unwrap();
    assert_eq!(rep.files, 1);
    assert_eq!(rep.skipped.len(), 1);
    // Future major version.
    let mut b = fs::read(&out).unwrap();
    b[8] = 2;
    fs::write(&out, &b).unwrap();
    assert!(matches!(Archive::open(&out, None), Err(FormatError::UnsupportedVersion(2))));
    // Not a vzip.
    fs::write(&out, b"PK\x03\x04 not ours, long enough to pass the size check ..............").unwrap();
    assert!(matches!(Archive::open(&out, None), Err(FormatError::NotVzip)));
    assert!(!is_vzip(&out));
    assert!(create(&t.p("e.vzip"), &[], &WriteOptions::default(), &NullObserver).is_err());
}

#[test]
fn hostile_header_values_do_not_allocate() {
    // A header claiming a gigantic block size / dictionary must be refused, not honoured.
    let t = Tmp::new("hostile");
    let src = t.p("tree");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"x").unwrap();
    let out = pack(&t, &src, "x.vzip", &opts(None, AeadKind::Aes256Gcm));
    let mut b = fs::read(&out).unwrap();
    b[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    let d = vaultzip_crypto::blake3(&b[..224]);
    b[224..256].copy_from_slice(&d); // even with a correct digest
    fs::write(&out, &b).unwrap();
    assert!(matches!(Archive::open(&out, None), Err(FormatError::Corrupt(_))));
    let _ = inspect(&out, None);
}
