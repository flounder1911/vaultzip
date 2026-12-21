//! Tests for the dispatch functions, inspection, telemetry and the vzip path.

use super::create::{self, CreateOpts, Level};
use super::*;
use std::fs;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use vaultzip_format::InspectReport;
use vaultzip_io_pipeline::{Observer, Telemetry};

static N: AtomicUsize = AtomicUsize::new(0);

struct Tmp(PathBuf);
impl Tmp {
    fn new(label: &str) -> Tmp {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!("vaultzip-api-{label}-{}-{n}-{nanos}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(n: usize) -> Vec<u8> {
    let mut s = String::new();
    let mut i = 0;
    while s.len() < n {
        s.push_str(&format!("line {i}: the quick brown fox\n"));
        i += 1;
    }
    s.truncate(n);
    s.into_bytes()
}

/// src/ with 4 files and 1 folder (plus the src folder itself).
fn tree(root: &Path) -> PathBuf {
    let src = root.join("src");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("a.txt"), text(50_000)).unwrap();
    fs::write(src.join("empty.txt"), b"").unwrap();
    fs::write(src.join("sub/b.txt"), text(300)).unwrap();
    fs::write(src.join("sub/c.bin"), (0..20_000u32).map(|i| (i * 7 % 251) as u8).collect::<Vec<_>>()).unwrap();
    src
}

fn make(src: &Path, out: &Path, format: &str, pw: Option<&str>) {
    let opts = CreateOpts {
        output: out.to_path_buf(),
        format: format.into(),
        level: Level::Fast,
        password: pw.map(str::to_string),
        ..Default::default()
    };
    create::create(&[src.to_path_buf()], &opts, &Progress::default()).expect("create");
}

fn ext_opts(dest: &Path, pw: Option<&str>) -> ExtractOpts {
    ExtractOpts { dest: dest.to_path_buf(), selection: None, base: String::new(), password: pw.map(str::to_string), overwrite: true }
}

fn same_tree(a: &Path, b: &Path) {
    for rel in ["a.txt", "empty.txt", "sub/b.txt", "sub/c.bin"] {
        assert_eq!(fs::read(a.join(rel)).unwrap(), fs::read(b.join(rel)).unwrap(), "{rel} differs");
    }
}

fn check_regions(r: &InspectReport) {
    let mut cursor = 0u64;
    for reg in &r.regions {
        assert_eq!(reg.offset, cursor, "regions must be contiguous: {:?}", r.regions);
        assert!(reg.len > 0);
        cursor += reg.len;
    }
    assert_eq!(cursor, r.file_size, "regions must cover the whole file");
}

#[test]
fn any_roundtrip_zip_and_targz() {
    let t = Tmp::new("any");
    let src = tree(&t.0);
    for fmt in ["zip", "tar.gz", "7z", "tar.zst"] {
        let arc = t.p(&format!("a.{fmt}"));
        make(&src, &arc, fmt, None);
        let info = list_any(&arc, None).unwrap();
        assert_eq!(info.entries.iter().filter(|e| !e.d).count(), 4, "{fmt}");
        assert!(info.list_ms < 60_000);
        let rep = test_any(&arc, None, &Progress::default()).unwrap();
        assert!(rep.errors.is_empty(), "{fmt}: {:?}", rep.errors);
        let dest = t.p(&format!("out-{fmt}"));
        let rep = extract_any(&arc, &ext_opts(&dest, None), &Progress::default()).unwrap();
        assert!(rep.errors.is_empty(), "{fmt}: {:?}", rep.errors);
        same_tree(&src, &dest.join("src"));
    }
}

#[test]
fn any_selection_and_password() {
    let t = Tmp::new("sel");
    let src = tree(&t.0);
    let arc = t.p("p.zip");
    make(&src, &arc, "zip", Some("hunter2"));
    assert_eq!(extract_any(&arc, &ext_opts(&t.p("x"), None), &Progress::default()).unwrap_err(), "PASSWORD_NEEDED");
    assert_eq!(test_any(&arc, Some("nope"), &Progress::default()).unwrap_err(), "WRONG_PASSWORD");
    let mut o = ext_opts(&t.p("y"), Some("hunter2"));
    o.selection = Some(["src/sub".to_string()].into_iter().collect());
    o.base = "src".into();
    extract_any(&arc, &o, &Progress::default()).unwrap();
    assert!(t.p("y/sub/b.txt").is_file());
    assert!(!t.p("y/a.txt").exists());
}

#[test]
fn telemetry_file_events_on_zip_extract() {
    let t = Tmp::new("tele");
    let src = tree(&t.0);
    let arc = t.p("t.zip");
    make(&src, &arc, "zip", None);
    let prog = Progress::default();
    let seen: Arc<Mutex<Vec<Telemetry>>> = Arc::default();
    let s2 = seen.clone();
    prog.set_telemetry(Arc::new(move |t| s2.lock().unwrap().push(t)));
    extract_any(&arc, &ext_opts(&t.p("o"), None), &prog).unwrap();
    let ev = seen.lock().unwrap();
    let files: Vec<_> = ev.iter().filter(|e| matches!(e, Telemetry::File { job, .. } if job == "extract")).collect();
    assert_eq!(files.len(), 4, "{ev:?}");
    // test and create emit too
    drop(ev);
    seen.lock().unwrap().clear();
    test_any(&arc, None, &prog).unwrap();
    assert_eq!(seen.lock().unwrap().iter().filter(|e| matches!(e, Telemetry::File { job, .. } if job == "test")).count(), 4);
    seen.lock().unwrap().clear();
    let p2 = Progress::default();
    let s3 = seen.clone();
    p2.set_telemetry(Arc::new(move |t| s3.lock().unwrap().push(t)));
    let opts = CreateOpts { output: t.p("n.zip"), format: "zip".into(), ..Default::default() };
    create::create(&[src], &opts, &p2).unwrap();
    assert_eq!(seen.lock().unwrap().iter().filter(|e| matches!(e, Telemetry::File { job, .. } if job == "create")).count(), 4);
}

#[test]
fn no_telemetry_sink_is_a_noop() {
    let p = Progress::default();
    p.tele(Telemetry::Note { job: "x".into(), ts_ms: 0, level: "info".into(), msg: "m".into() });
    assert!(p.tele_start().is_none());
}

#[test]
fn progress_observer_impl() {
    let p = Progress::default();
    let o: &dyn Observer = &p;
    o.bytes(10);
    o.bytes(5);
    o.file_done();
    assert_eq!(p.done.load(Ordering::Relaxed), 15);
    assert_eq!(p.files_done.load(Ordering::Relaxed), 1);
    assert!(!o.cancelled());
    p.cancel.store(true, Ordering::Relaxed);
    assert!(o.cancelled());
    let seen: Arc<Mutex<u32>> = Arc::default();
    let s2 = seen.clone();
    p.set_telemetry(Arc::new(move |_| *s2.lock().unwrap() += 1));
    o.telemetry(Telemetry::Note { job: "x".into(), ts_ms: 0, level: "info".into(), msg: "m".into() });
    assert_eq!(*seen.lock().unwrap(), 1);
    // Mark-of-the-Web: only runs on Windows, when a zone is set and the file can run code
    if !cfg!(windows) {
        return;
    }
    let t = Tmp::new("motw");
    let f = t.p("a.txt");
    fs::write(&f, b"x").unwrap();
    o.file_written(&f);
    let q = Progress::default();
    let _ = q.zone.set(b"[ZoneTransfer]\r\nZoneId=3\r\n".to_vec());
    let exe = t.p("run.exe");
    fs::write(&exe, b"x").unwrap();
    (&q as &dyn Observer).file_written(&exe);
    let mut ads = exe.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    assert!(fs::read(PathBuf::from(ads)).is_ok(), "exe should carry the mark");
    let mut ads = f.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    assert!(fs::read(PathBuf::from(ads)).is_err());
}

#[test]
fn inspect_zip_covers_file_and_counts_chunks() {
    let t = Tmp::new("iz");
    let src = tree(&t.0);
    for pw in [None, Some("pw")] {
        let arc = t.p("i.zip");
        make(&src, &arc, "zip", pw);
        let r = inspect_archive(&arc, pw).unwrap();
        assert_eq!(r.format, "zip");
        check_regions(&r);
        assert_eq!(r.chunks.len(), 4);
        assert_eq!(r.totals.files, 4);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(r.chunks.iter().all(|c| c.hash.as_deref().is_some_and(|h| h.starts_with("crc32:"))));
        assert!(r.regions.iter().any(|g| g.kind == "index") && r.regions.iter().any(|g| g.kind == "trailer"));
        assert_eq!(r.magic_ascii.chars().take(2).collect::<String>(), "PK");
        if pw.is_some() {
            let e = r.encryption.as_ref().unwrap();
            assert!(e.kdf.contains("AES-256"), "{}", e.kdf);
            assert!(r.chunks.iter().all(|c| c.encrypted && c.codec.ends_with("+aes")));
        }
        // chunk offsets point at real local headers
        let bytes = fs::read(&arc).unwrap();
        for c in &r.chunks {
            let o = c.offset.unwrap() as usize;
            assert_eq!(&bytes[o..o + 4], b"PK\x03\x04");
        }
    }
}

#[test]
fn inspect_7z_tar_targz_and_singles() {
    let t = Tmp::new("im");
    let src = tree(&t.0);

    let z7 = t.p("i.7z");
    make(&src, &z7, "7z", None);
    let r = inspect_archive(&z7, None).unwrap();
    assert_eq!(r.format, "7z");
    check_regions(&r);
    assert_eq!(&r.regions[0].kind, "magic");
    assert!(r.regions.iter().any(|g| g.kind == "data") && r.regions.iter().any(|g| g.kind == "index"));
    assert!(!r.chunks.is_empty() && r.chunks[0].codec.contains("lzma2"));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);

    let z7e = t.p("e.7z");
    make(&src, &z7e, "7z", Some("pw"));
    let r = inspect_archive(&z7e, Some("pw")).unwrap();
    check_regions(&r);
    assert!(r.chunks[0].codec.ends_with("+aes") && r.chunks[0].encrypted);
    let e = r.encryption.unwrap();
    assert!(e.kdf.starts_with("AES-256 + SHA-256 (2^"), "{}", e.kdf);
    assert!(e.salt_hex.is_some() || e.nonce_hex.is_some());

    // plain tar built by hand
    let tar_path = t.p("i.tar");
    {
        let f = File::create(&tar_path).unwrap();
        let mut b = tar::Builder::new(f);
        b.append_dir_all("src", &src).unwrap();
        let long = format!("src/{}/file.txt", "d".repeat(150));
        let mut h = tar::Header::new_gnu();
        h.set_size(5);
        h.set_cksum();
        b.append_data(&mut h, &long, &b"hello"[..]).unwrap();
        b.finish().unwrap();
    }
    let r = inspect_archive(&tar_path, None).unwrap();
    assert_eq!(r.format, "tar");
    check_regions(&r);
    assert_eq!(r.chunks.len(), 5, "{:?}", r.chunks.iter().map(|c| &c.entry).collect::<Vec<_>>());
    let long_chunk = r.chunks.iter().find(|c| c.entry.as_deref().is_some_and(|n| n.ends_with("/file.txt") && n.len() > 150)).expect("long name entry");
    assert!(long_chunk.header_len > 512, "long names add header blocks");
    assert!(r.regions.iter().any(|g| g.kind == "padding"));
    let bytes = fs::read(&tar_path).unwrap();
    for c in &r.chunks {
        let o = c.offset.unwrap() as usize;
        assert_eq!(o % 512, 0);
        assert!(o + 512 <= bytes.len());
    }

    for fmt in ["tar.gz", "tar.zst"] {
        let p = t.p(&format!("i.{fmt}"));
        make(&src, &p, fmt, None);
        let r = inspect_archive(&p, None).unwrap();
        assert_eq!(r.format, fmt);
        check_regions(&r);
        assert_eq!(r.chunks.len(), 4, "{fmt}");
        assert!(r.fields.iter().any(|f| f.label == "Offsets"), "{fmt} must say offsets are inside the stream");
        assert!(r.regions.iter().any(|g| g.kind == "data"));
    }

    // gzip fields
    let gz = t.p("i.tar.gz");
    let r = inspect_archive(&gz, None).unwrap();
    assert!(r.fields.iter().any(|f| f.label == "Modified") && r.fields.iter().any(|f| f.label == "Made on"));

    // single streams
    let single = t.p("note.txt.gz");
    {
        let mut e = flate2::write::GzEncoder::new(File::create(&single).unwrap(), flate2::Compression::default());
        io::Write::write_all(&mut e, &text(10_000)).unwrap();
        e.finish().unwrap();
    }
    let r = inspect_archive(&single, None).unwrap();
    assert_eq!(r.format, "gz");
    check_regions(&r);
    assert_eq!(r.chunks.len(), 1);
    assert_eq!(r.chunks[0].raw, 10_000);

    let zs = t.p("note.txt.zst");
    fs::write(&zs, zstd::encode_all(&text(10_000)[..], 3).unwrap()).unwrap();
    let r = inspect_archive(&zs, None).unwrap();
    assert_eq!(r.format, "zst");
    check_regions(&r);
    assert!(r.fields.iter().any(|f| f.label == "Content size" && f.value == "10000"), "{:?}", r.fields);
}

#[test]
fn inspect_survives_damage() {
    let t = Tmp::new("dmg");
    let src = tree(&t.0);
    for fmt in ["zip", "7z", "tar.gz", "tar.zst"] {
        let p = t.p(&format!("d.{fmt}"));
        make(&src, &p, fmt, None);
        let bytes = fs::read(&p).unwrap();
        for cut in [bytes.len() / 2, bytes.len() - 7, 40, 5] {
            let q = t.p(&format!("cut-{cut}.{fmt}"));
            fs::write(&q, &bytes[..cut]).unwrap();
            if let Ok(r) = inspect_archive(&q, None) {
                check_regions(&r);
            }
        }
        // flipped bytes in the middle and at the start
        let mut b2 = bytes.clone();
        for i in (0..b2.len()).step_by(37) {
            b2[i] ^= 0xA5;
        }
        let q = t.p(&format!("flip.{fmt}"));
        fs::write(&q, &b2).unwrap();
        if let Ok(r) = inspect_archive(&q, None) {
            check_regions(&r);
        }
    }
}

#[test]
fn vzip_roundtrip_plain_and_password() {
    let t = Tmp::new("vz");
    let src = tree(&t.0);
    let arc = t.p("a.vzip");
    make(&src, &arc, "vzip", None);
    assert_eq!(detect(&arc).unwrap(), Format::Vzip);
    let info = list_any(&arc, None).unwrap();
    assert_eq!(info.format, "VZIP");
    assert_eq!(info.entries.iter().filter(|e| !e.d).count(), 4);
    assert!(test_any(&arc, None, &Progress::default()).unwrap().errors.is_empty());
    let dest = t.p("o1");
    extract_any(&arc, &ext_opts(&dest, None), &Progress::default()).unwrap();
    same_tree(&src, &dest.join("src"));
    let r = inspect_archive(&arc, None).unwrap();
    check_regions(&r);

    let enc = t.p("e.vzip");
    let opts = CreateOpts {
        output: enc.clone(),
        format: "vzip".into(),
        password: Some("correct horse".into()),
        codec: Some("lz4".into()),
        aead: Some("xchacha20-poly1305".into()),
        kdf: Some("standard".into()),
        encrypt_names: true,
        ..Default::default()
    };
    create::create(&[src.clone()], &opts, &Progress::default()).unwrap();
    assert_eq!(list_any(&enc, None).unwrap_err(), "PASSWORD_NEEDED");
    assert_eq!(list_any(&enc, Some("wrong")).unwrap_err(), "WRONG_PASSWORD");
    assert_eq!(test_any(&enc, None, &Progress::default()).unwrap_err(), "PASSWORD_NEEDED");
    assert_eq!(extract_any(&enc, &ext_opts(&t.p("bad"), Some("wrong")), &Progress::default()).unwrap_err(), "WRONG_PASSWORD");
    let info = list_any(&enc, Some("correct horse")).unwrap();
    assert!(info.entries.iter().any(|e| e.p == "src/a.txt" && e.e));
    assert!(test_any(&enc, Some("correct horse"), &Progress::default()).unwrap().errors.is_empty());
    let dest = t.p("o2");
    extract_any(&enc, &ext_opts(&dest, Some("correct horse")), &Progress::default()).unwrap();
    same_tree(&src, &dest.join("src"));
}
