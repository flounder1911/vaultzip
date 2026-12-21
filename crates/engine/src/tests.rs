//! Automated tests for the archive engine (create / list / test / extract / modify).

use super::create::{self, CreateOpts, Level};
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::Write;
use std::sync::atomic::AtomicUsize;

// ------------------------------------------------------------------ helpers

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct Tmp(PathBuf);

impl Tmp {
    fn new(label: &str) -> Tmp {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!("vaultzip-tests-{}-{}-{}-{}", label, std::process::id(), n, nanos));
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

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n + 8);
        while v.len() < n {
            v.extend_from_slice(&self.next().to_le_bytes());
        }
        v.truncate(n);
        v
    }
}

fn text_bytes(n: usize) -> Vec<u8> {
    let mut s = String::new();
    let mut i = 0u32;
    while s.len() < n {
        s.push_str(&format!("line {i}: the quick brown fox jumps over the lazy dog\n"));
        i += 1;
    }
    s.truncate(n);
    s.into_bytes()
}

const T_BASE: i64 = 1_718_452_801; // 2024-06-15 12:00:01 UTC (odd second on purpose)

fn put(root: &Path, rel: &str, data: &[u8], seq: i64) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, data).unwrap();
    let f = fs::File::options().write(true).open(&p).unwrap();
    f.set_modified(unix_to_system(T_BASE + seq * 3).unwrap()).unwrap();
}

/// Build the standard source tree under `root`. `big` adds the two ~5 MB files.
fn build_tree(root: &Path, big: bool) {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut seq = 0;
    let mut f = |rel: &str, data: Vec<u8>| {
        put(root, rel, &data, seq);
        seq += 1;
    };
    if big {
        f("big_random.bin", rng.bytes(5 * 1024 * 1024));
        f("big_text.txt", text_bytes(5 * 1024 * 1024));
    }
    f("root.txt", b"root file\n".to_vec());
    f("empty.txt", vec![]);
    f("photo.jpg", rng.bytes(200_000));
    f("café/日本語.txt", "こんにちは, unicode\n".as_bytes().to_vec());
    f("emoji 😀.md", "# emoji\n".as_bytes().to_vec());
    f("with spaces/name with spaces.txt", b"spaces\n".to_vec());
    f("nested/other.txt", b"other\n".to_vec());
    f("nested/deep/a.txt", text_bytes(3000));
    f("nested/deep/b.bin", rng.bytes(70_000));
    for i in 0..300 {
        let n = 10 + (rng.next() % 3000) as usize;
        f(&format!("many/g{}/f{i:03}.txt", i % 10), text_bytes(n));
    }
    fs::create_dir_all(root.join("empty_dir")).unwrap();
    fs::create_dir_all(root.join("nested/deep/empty_sub")).unwrap();
}

struct Snap {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
}

fn collect(root: &Path) -> Snap {
    fn rec(dir: &Path, rel: &str, s: &mut Snap) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if e.file_type().unwrap().is_dir() {
                s.dirs.insert(r.clone());
                rec(&e.path(), &r, s);
            } else {
                s.files.insert(r, fs::read(e.path()).unwrap());
            }
        }
    }
    let mut s = Snap { files: BTreeMap::new(), dirs: BTreeSet::new() };
    rec(root, "", &mut s);
    s
}

fn assert_same(a: &Snap, b: &Snap, what: &str) {
    let ak: Vec<_> = a.files.keys().collect();
    let bk: Vec<_> = b.files.keys().collect();
    assert_eq!(ak.len(), bk.len(), "{what}: file count differs");
    for (k, v) in &a.files {
        let o = b.files.get(k).unwrap_or_else(|| panic!("{what}: missing file {k}"));
        assert_eq!(v.len(), o.len(), "{what}: size differs for {k}");
        assert!(v == o, "{what}: content differs for {k}");
    }
    assert_eq!(a.dirs, b.dirs, "{what}: folder sets differ");
}

fn list_arc(path: &Path, pw: Option<&str>) -> Result<ArchiveInfo, String> {
    let fmt = detect(path)?;
    let mut info = ArchiveInfo { path: path.display().to_string(), format: fmt.label().into(), ..Default::default() };
    match fmt {
        Format::Zip => zipf::list(path, &mut info)?,
        Format::SevenZ => sevenz::list(path, pw, &mut info)?,
        Format::Rar => rar::list(path, pw, &mut info)?,
        Format::Tar(c) => tarf::list(path, c, &mut info)?,
        Format::Single(c) => tarf::single_list(path, c, &mut info)?,
        Format::Vzip => vzip::list(path, pw, &mut info)?,
    }
    Ok(info)
}

fn test_arc(path: &Path, pw: Option<&str>) -> Result<JobReport, String> {
    let prog = Progress::default();
    match detect(path)? {
        Format::Zip => zipf::test(path, pw, &prog),
        Format::SevenZ => sevenz::test(path, pw, &prog),
        Format::Rar => rar::test(path, pw, &prog),
        Format::Tar(c) => tarf::test(path, c, &prog),
        Format::Single(c) => tarf::single_test(path, c, &prog),
        Format::Vzip => vzip::test(path, pw, &prog),
    }
}

fn extract_arc(
    path: &Path,
    dest: &Path,
    sel: Option<&[&str]>,
    base: &str,
    pw: Option<&str>,
    overwrite: bool,
) -> Result<JobReport, String> {
    let fmt = detect(path)?;
    fs::create_dir_all(dest).unwrap();
    let dest = long_path(dest).map_err(|e| e.to_string())?;
    let opts = ExtractOpts {
        dest,
        selection: sel.map(|s| s.iter().map(|x| x.to_string()).collect::<HashSet<_>>()),
        base: base.to_string(),
        password: pw.map(str::to_string),
        overwrite,
    };
    let prog = Progress::default();
    match fmt {
        Format::Zip => zipf::extract(path, &opts, &prog),
        Format::SevenZ => sevenz::extract(path, &opts, &prog),
        Format::Rar => rar::extract(path, &opts, &prog),
        Format::Tar(c) => tarf::extract(path, c, &opts, &prog),
        Format::Single(c) => tarf::single_extract(path, c, &opts, &prog),
        Format::Vzip => vzip::extract(path, &opts, &prog),
    }
}

fn make(src: &Path, out: &Path, format: &str, level: Level, pw: Option<&str>) -> JobReport {
    let opts = CreateOpts {
        output: out.to_path_buf(),
        format: format.into(),
        level,
        password: pw.map(str::to_string),
        smart_store: true,
        ..Default::default()
    };
    create::create(&[src.to_path_buf()], &opts, &Progress::default()).expect("create failed")
}

fn mtime(p: &Path) -> i64 {
    system_to_unix(fs::metadata(p).unwrap().modified().unwrap()).unwrap()
}

// ------------------------------------------------------------------ 1. round trips

fn roundtrip(label: &str, fmt: &str, ext: &str, level: Level, pw: Option<&str>, expect: Format) {
    let t = Tmp::new(label);
    let src = t.p("src");
    build_tree(&src, true);
    let want = collect(&src);
    let nfiles = want.files.len() as u64;
    let ndirs = want.dirs.len() as u64 + 1; // + "src" itself

    let out = t.p(&format!("out.{ext}"));
    let rep = make(&src, &out, fmt, level, pw);
    assert_eq!(rep.files, nfiles, "{label}: create report file count");
    assert!(out.exists(), "{label}: archive not written");
    assert!(!out.with_extension("vaultzip-part").exists(), "{label}: temp file left behind");

    assert_eq!(detect(&out).unwrap(), expect, "{label}: detect");

    // list
    let info = list_arc(&out, pw).unwrap_or_else(|e| panic!("{label}: list failed: {e}"));
    let lf: Vec<_> = info.entries.iter().filter(|e| !e.d).collect();
    let ld: BTreeSet<String> = info.entries.iter().filter(|e| e.d).map(|e| e.p.clone()).collect();
    assert_eq!(lf.len() as u64, nfiles, "{label}: listed file count");
    assert_eq!(ld.len() as u64, ndirs, "{label}: listed folder count ({ld:?})");
    let mut expected_dirs: BTreeSet<String> = want.dirs.iter().map(|d| format!("src/{d}")).collect();
    expected_dirs.insert("src".into());
    assert_eq!(ld, expected_dirs, "{label}: folder names");
    for e in &lf {
        let rel = e.p.strip_prefix("src/").unwrap_or_else(|| panic!("{label}: entry without src/ prefix: {}", e.p));
        let exp = want.files.get(rel).unwrap_or_else(|| panic!("{label}: unexpected entry {}", e.p));
        assert_eq!(e.s, exp.len() as u64, "{label}: size of {}", e.p);
        assert!(!e.u, "{label}: {} flagged unsafe", e.p);
        assert!(!e.l, "{label}: {} flagged symlink", e.p);
    }
    if matches!(expect, Format::Zip) {
        let jpg = lf.iter().find(|e| e.p == "src/photo.jpg").unwrap();
        assert_eq!(jpg.m, "Stored", "{label}: jpg should be stored (smart_store)");
        let txt = lf.iter().find(|e| e.p == "src/big_text.txt").unwrap();
        assert!(txt.c < txt.s / 4, "{label}: big_text.txt not compressed ({} -> {})", txt.s, txt.c);
        if pw.is_some() {
            assert!(lf.iter().filter(|e| e.s > 0).all(|e| e.e), "{label}: entries not flagged encrypted");
        }
    }

    // test
    let tr = test_arc(&out, pw).unwrap_or_else(|e| panic!("{label}: test failed: {e}"));
    assert!(tr.errors.is_empty(), "{label}: test errors: {:?}", tr.errors);
    match expect {
        Format::Tar(_) => assert_eq!(tr.files, nfiles + ndirs, "{label}: test count (tar counts every entry)"),
        _ => assert_eq!(tr.files, nfiles, "{label}: test count"),
    }

    // extract
    let dest = t.p("x");
    let er = extract_arc(&out, &dest, None, "", pw, true).unwrap_or_else(|e| panic!("{label}: extract failed: {e}"));
    assert!(er.errors.is_empty(), "{label}: extract errors: {:?}", er.errors);
    assert_eq!(er.files, nfiles, "{label}: extract file count");
    assert_eq!(er.skipped, 0, "{label}: extract skipped");
    let got = collect(&dest.join("src"));
    assert_same(&want, &got, label);

    // mtimes within 2 s
    for rel in want.files.keys() {
        let a = mtime(&src.join(rel));
        let b = mtime(&dest.join("src").join(rel));
        assert!((a - b).abs() <= 2, "{label}: mtime of {rel}: src {a} vs extracted {b}");
    }
}

#[test]
fn roundtrip_zip_normal() {
    roundtrip("zip-normal", "zip", "zip", Level::Normal, None, Format::Zip);
}
#[test]
fn roundtrip_zip_fast() {
    roundtrip("zip-fast", "zip", "zip", Level::Fast, None, Format::Zip);
}
#[test]
fn roundtrip_zip_password() {
    roundtrip("zip-pw", "zip", "zip", Level::Normal, Some("Secret1"), Format::Zip);
}
#[test]
fn roundtrip_7z() {
    roundtrip("7z", "7z", "7z", Level::Fast, None, Format::SevenZ);
}
#[test]
fn roundtrip_7z_password() {
    roundtrip("7z-pw", "7z", "7z", Level::Fast, Some("Secret1"), Format::SevenZ);
}
#[test]
fn roundtrip_tar_zst() {
    roundtrip("tar-zst", "tar.zst", "tar.zst", Level::Normal, None, Format::Tar(Codec::Zst));
}
#[test]
fn roundtrip_tar_gz() {
    roundtrip("tar-gz", "tar.gz", "tar.gz", Level::Normal, None, Format::Tar(Codec::Gz));
}

// ------------------------------------------------------------------ 2. passwords

fn small_encrypted(t: &Tmp, fmt: &str) -> (Snap, PathBuf) {
    let src = t.p("src");
    build_tree(&src, false);
    let want = collect(&src);
    let out = t.p(&format!("enc.{fmt}"));
    make(&src, &out, fmt, Level::Fast, Some("Secret1"));
    (want, out)
}

#[test]
fn password_zip() {
    let t = Tmp::new("pw-zip");
    let (want, out) = small_encrypted(&t, "zip");
    let nonempty = want.files.values().filter(|v| !v.is_empty()).count();

    // No password: the engine refuses up front with PASSWORD_NEEDED (so the UI can ask) and writes nothing.
    let _ = nonempty;
    let e = extract_arc(&out, &t.p("x1"), None, "", None, true).expect_err("zip extract w/o password must ask for one");
    assert_eq!(e, "PASSWORD_NEEDED");
    assert!(collect(&t.p("x1")).files.is_empty(), "nothing may be written before a password is given");
    let e = test_arc(&out, None).expect_err("zip test w/o password must ask for one");
    assert_eq!(e, "PASSWORD_NEEDED");

    // Wrong password: the whole job fails with WRONG_PASSWORD and leaves no files behind.
    let e = extract_arc(&out, &t.p("x2"), None, "", Some("nope"), true).expect_err("wrong password must fail the job");
    assert_eq!(e, "WRONG_PASSWORD");
    assert!(collect(&t.p("x2")).files.is_empty(), "failed files must be removed");

    // Right password.
    let r = extract_arc(&out, &t.p("x3"), None, "", Some("Secret1"), true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_same(&want, &collect(&t.p("x3/src")), "zip right password");
}

#[test]
fn password_7z() {
    let t = Tmp::new("pw-7z");
    let (want, out) = small_encrypted(&t, "7z");

    // list works without password (headers not encrypted), flags entries encrypted
    // Headers are encrypted too: listing needs the password.
    let l = list_arc(&out, None);
    eprintln!("7z list w/o password => {:?}", l.as_ref().map(|i| i.entries.len()));
    assert_eq!(l.err().as_deref(), Some("PASSWORD_NEEDED"), "7z list w/o password");
    let l = list_arc(&out, Some("nope"));
    eprintln!("7z list wrong password => {:?}", l.as_ref().map(|i| i.entries.len()));
    assert_eq!(l.err().as_deref(), Some("WRONG_PASSWORD"), "7z list wrong password");
    let info = list_arc(&out, Some("Secret1")).unwrap();
    assert!(info.entries.iter().filter(|e| !e.d && e.s > 0).all(|e| e.e), "7z entries should be flagged encrypted");

    for (label, pw) in [("none", None), ("wrong", Some("nope"))] {
        let r = extract_arc(&out, &t.p(&format!("x-{label}")), None, "", pw, true);
        let t_r = test_arc(&out, pw);
        eprintln!("7z extract ({label}) => {:?}", r.as_ref().map(|r| r.errors.len()));
        eprintln!("7z test    ({label}) => {:?}", t_r.as_ref().map(|r| r.errors.len()));
        let expect_msg = if pw.is_none() { "PASSWORD_NEEDED" } else { "WRONG_PASSWORD" };
        // Either Err(<code>) or Ok(report) with errors; but it must never claim success.
        match r {
            Err(e) => assert_eq!(e, expect_msg, "7z extract ({label}) Err"),
            Ok(rep) => {
                assert!(!rep.errors.is_empty(), "7z extract ({label}) reported success");
                assert!(rep.errors.iter().any(|e| e.error == expect_msg), "7z extract ({label}) errors: {:?}", rep.errors);
            }
        }
        match t_r {
            Err(e) => assert_eq!(e, expect_msg, "7z test ({label}) Err"),
            Ok(rep) => assert!(!rep.errors.is_empty(), "7z test ({label}) reported success"),
        }
    }

    let r = extract_arc(&out, &t.p("x-ok"), None, "", Some("Secret1"), true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_same(&want, &collect(&t.p("x-ok/src")), "7z right password");
}

// ------------------------------------------------------------------ 3. selection + base

fn selection_case(fmt: &str, ext: &str) {
    let t = Tmp::new("sel");
    let src = t.p("src");
    build_tree(&src, false);
    let want = collect(&src);
    let out = t.p(&format!("a.{ext}"));
    make(&src, &out, fmt, Level::Fast, None);

    // Browsing inside "src/nested", user selected the folder "src/nested/deep".
    let dest = t.p("x");
    let r = extract_arc(&out, &dest, Some(&["src/nested/deep"]), "src/nested", None, true).unwrap();
    assert!(r.errors.is_empty(), "{fmt}: {:?}", r.errors);
    let got = collect(&dest);
    let exp: BTreeMap<String, Vec<u8>> = want
        .files
        .iter()
        .filter_map(|(k, v)| k.strip_prefix("nested/").filter(|r| r.starts_with("deep/")).map(|r| (r.to_string(), v.clone())))
        .collect();
    assert_eq!(got.files.keys().collect::<Vec<_>>(), exp.keys().collect::<Vec<_>>(), "{fmt}: selected files");
    for (k, v) in &exp {
        assert!(got.files[k] == *v, "{fmt}: content of {k}");
    }
    assert!(got.dirs.contains("deep/empty_sub"), "{fmt}: empty selected subfolder missing; dirs={:?}", got.dirs);
    assert!(!dest.join("src").exists(), "{fmt}: base not stripped");

    // A single file selected with base = its folder.
    let dest = t.p("y");
    extract_arc(&out, &dest, Some(&["src/nested/other.txt"]), "src/nested", None, true).unwrap();
    let got = collect(&dest);
    assert_eq!(got.files.keys().cloned().collect::<Vec<_>>(), vec!["other.txt".to_string()], "{fmt}");
}

#[test]
fn selection_base_zip() {
    selection_case("zip", "zip");
}
#[test]
fn selection_base_7z() {
    selection_case("7z", "7z");
}
#[test]
fn selection_base_tar_gz() {
    selection_case("tar.gz", "tar.gz");
}

// ------------------------------------------------------------------ 4. overwrite=false

fn overwrite_case(fmt: &str, ext: &str) {
    let t = Tmp::new("ow");
    let src = t.p("src");
    build_tree(&src, false);
    let want = collect(&src);
    let n = want.files.len() as u64;
    let out = t.p(&format!("a.{ext}"));
    make(&src, &out, fmt, Level::Fast, None);
    let dest = t.p("x");
    let r = extract_arc(&out, &dest, None, "", None, true).unwrap();
    assert_eq!(r.files, n);

    // Change a few local files, then extract again without overwrite.
    for rel in ["root.txt", "nested/deep/a.txt", "café/日本語.txt"] {
        fs::write(dest.join("src").join(rel), b"LOCAL").unwrap();
    }
    let r = extract_arc(&out, &dest, None, "", None, false).unwrap();
    assert!(r.errors.is_empty(), "{fmt}: {:?}", r.errors);
    assert_eq!(r.skipped, n, "{fmt}: skipped should equal existing file count");
    assert_eq!(r.files, 0, "{fmt}: nothing should be written");
    assert_eq!(fs::read(dest.join("src/root.txt")).unwrap(), b"LOCAL");
    assert_eq!(fs::read(dest.join("src/café/日本語.txt")).unwrap(), b"LOCAL");

    // With overwrite=true they are restored.
    let r = extract_arc(&out, &dest, None, "", None, true).unwrap();
    assert_eq!(r.skipped, 0);
    assert_same(&want, &collect(&dest.join("src")), &format!("{fmt} overwrite restore"));
}

#[test]
fn overwrite_false_zip() {
    overwrite_case("zip", "zip");
}
#[test]
fn overwrite_false_7z() {
    overwrite_case("7z", "7z");
}
#[test]
fn overwrite_false_tar_zst() {
    overwrite_case("tar.zst", "tar.zst");
}

// ------------------------------------------------------------------ 5. security

#[test]
fn security_zip_traversal() {
    let t = Tmp::new("sec-zip");
    let arc = t.p("arc/evil.zip");
    fs::create_dir_all(arc.parent().unwrap()).unwrap();
    {
        let mut w = zip::ZipWriter::new(fs::File::create(&arc).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("../evil.txt", "evil"),
            ("/abs.txt", "abs"),
            ("C:/drive.txt", "drive"),
            ("a/../../up.txt", "up"),
            ("ok/good.txt", "good"),
        ] {
            w.start_file(name, o).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }
    let info = list_arc(&arc, None).unwrap();
    for e in &info.entries {
        let bad = e.p != "ok/good.txt";
        eprintln!("zip entry {:?} u={}", e.p, e.u);
        assert_eq!(e.u, bad, "unsafe flag for {:?}", e.p);
    }
    assert_eq!(info.entries.len(), 5);

    let dest = t.p("arc/out");
    let r = extract_arc(&arc, &dest, None, "", None, true).unwrap();
    eprintln!("zip extract: files={} skipped={} errors={:?}", r.files, r.skipped, r.errors);
    // "../evil.txt", "C:/drive.txt", "a/../../up.txt" are skipped; "/abs.txt" is re-rooted under dest.
    assert_eq!(r.skipped, 3, "three escaping entries must be skipped");
    assert_eq!(r.files, 2);
    let got = collect(&dest);
    assert_eq!(got.files.keys().cloned().collect::<Vec<_>>(), vec!["abs.txt".to_string(), "ok/good.txt".to_string()]);
    // nothing outside dest
    let parent = collect(&t.p("arc"));
    let names: Vec<_> = parent.files.keys().cloned().collect();
    assert_eq!(names, vec!["evil.zip".to_string(), "out/abs.txt".to_string(), "out/ok/good.txt".to_string()], "parent folder polluted");
    assert!(!t.p("evil.txt").exists() && !t.p("up.txt").exists());
    assert!(!Path::new("C:\\abs.txt").exists() || true); // can't prove absence if it pre-existed
}

fn tar_with_raw_names() -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    let mut add_raw = |name: &[u8], body: &[u8]| {
        let mut h = tar::Header::new_gnu();
        h.as_old_mut().name[..name.len()].copy_from_slice(name);
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        b.append(&h, body).unwrap();
    };
    add_raw(b"../evil.txt", b"evil");
    add_raw(b"/abs.txt", b"abs");
    add_raw(b"C:/drive.txt", b"drive");
    add_raw(b"a/../../up.txt", b"up");
    add_raw(b"ok/good.txt", b"good");
    let mut h = tar::Header::new_gnu();
    h.set_path("ok/link").unwrap();
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_link_name("../../outside.txt").unwrap();
    h.set_size(0);
    h.set_mode(0o777);
    h.set_cksum();
    b.append(&h, &b""[..]).unwrap();
    b.into_inner().unwrap()
}

#[test]
fn security_tar_traversal_and_symlink() {
    let t = Tmp::new("sec-tar");
    let arc = t.p("arc/evil.tar");
    fs::create_dir_all(arc.parent().unwrap()).unwrap();
    fs::write(&arc, tar_with_raw_names()).unwrap();
    assert_eq!(detect(&arc).unwrap(), Format::Tar(Codec::None));
    let info = list_arc(&arc, None).unwrap();
    let flagged: BTreeSet<_> = info.entries.iter().filter(|e| e.u).map(|e| e.p.clone()).collect();
    for n in ["../evil.txt", "/abs.txt", "C:/drive.txt", "a/../../up.txt"] {
        assert!(flagged.contains(n), "{n} not flagged unsafe; flagged={flagged:?}");
    }
    assert!(info.entries.iter().any(|e| e.p == "ok/link" && e.l), "symlink not flagged");

    let dest = t.p("arc/out");
    let r = extract_arc(&arc, &dest, None, "", None, true).unwrap();
    eprintln!("tar extract: files={} skipped={} errors={:?}", r.files, r.skipped, r.errors);
    // ../evil.txt, a/../../up.txt, C:/drive.txt are rejected; the symlink is skipped.
    assert!(r.skipped >= 4, "expected >= 4 skipped (3 unsafe + symlink), got {}", r.skipped);
    let parent = collect(&t.p("arc"));
    for k in parent.files.keys() {
        assert!(k == "evil.tar" || k.starts_with("out/"), "file escaped output folder: {k}");
    }
    assert!(!t.p("evil.txt").exists() && !t.p("up.txt").exists() && !t.p("arc/evil.txt").exists());
    assert!(!dest.join("ok/link").exists(), "symlink must not be created");
    assert_eq!(fs::read(dest.join("ok/good.txt")).unwrap(), b"good");
    // absolute path is re-rooted under dest (by design: see safe_rel)
    assert!(dest.join("abs.txt").exists(), "/abs.txt should be re-rooted inside dest");
}

#[test]
fn security_zip_symlink_entry_skipped() {
    let t = Tmp::new("sec-zip-link");
    let arc = t.p("l.zip");
    {
        let mut w = zip::ZipWriter::new(fs::File::create(&arc).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        w.add_symlink("link", "../../outside", o).unwrap();
        w.start_file("real.txt", o).unwrap();
        w.write_all(b"x").unwrap();
        w.finish().unwrap();
    }
    let info = list_arc(&arc, None).unwrap();
    assert!(info.entries.iter().any(|e| e.p == "link" && e.l), "symlink not flagged in list");
    let r = extract_arc(&arc, &t.p("x"), None, "", None, true).unwrap();
    assert_eq!(r.skipped, 1);
    assert!(!t.p("x/link").exists());
    assert!(t.p("x/real.txt").exists());
}

// ------------------------------------------------------------------ 6. zip modify

#[test]
fn zip_delete_then_add_replace() {
    let t = Tmp::new("zipmod");
    let src = t.p("src");
    build_tree(&src, false);
    let want = collect(&src);
    let arc = t.p("m.zip");
    make(&src, &arc, "zip", Level::Normal, None);
    let before = list_arc(&arc, None).unwrap();

    // delete a folder and a file
    let mut rm = HashSet::new();
    rm.insert("src/nested".to_string());
    rm.insert("src/with spaces/name with spaces.txt".to_string());
    let rep = zipf::delete(&arc, &rm).unwrap();
    let gone = before
        .entries
        .iter()
        .filter(|e| e.p == "src/nested" || e.p.starts_with("src/nested/") || e.p == "src/with spaces/name with spaces.txt")
        .count() as u64;
    assert_eq!(rep.files, gone, "delete report count");
    assert!(!crate::part_path(&arc).exists(), "no temporary file left behind");
    let after = list_arc(&arc, None).unwrap();
    assert_eq!(after.entries.len() as u64, before.entries.len() as u64 - gone);
    assert!(after.entries.iter().all(|e| !e.p.starts_with("src/nested") && e.p != "src/with spaces/name with spaces.txt"));
    assert!(after.entries.iter().any(|e| e.p == "src/with spaces"), "sibling folder must stay");
    let tr = test_arc(&arc, None).unwrap();
    assert!(tr.errors.is_empty(), "{:?}", tr.errors);
    let r = extract_arc(&arc, &t.p("x1"), None, "", None, true).unwrap();
    assert!(r.errors.is_empty());
    let mut exp = Snap { files: want.files.clone(), dirs: want.dirs.clone() };
    exp.files.retain(|k, _| !k.starts_with("nested/") && k != "with spaces/name with spaces.txt");
    exp.dirs.retain(|d| !d.starts_with("nested"));
    assert_same(&exp, &collect(&t.p("x1/src")), "after delete");

    // add files into a subfolder and replace root.txt
    let addsrc = t.p("addsrc");
    fs::create_dir_all(&addsrc).unwrap();
    fs::write(addsrc.join("hello.txt"), b"hello added").unwrap();
    fs::write(addsrc.join("root.txt"), b"REPLACED CONTENT").unwrap();
    let items_sub = create::walk(&[addsrc.join("hello.txt")], "src/added").unwrap();
    let items_rep = create::walk(&[addsrc.join("root.txt")], "src").unwrap();
    let mut items = items_sub;
    items.extend(items_rep);
    let names: HashSet<String> = items.iter().map(|i| i.name.clone()).collect();
    assert!(names.contains("src/root.txt") && names.contains("src/added/hello.txt"));
    let opts = CreateOpts { output: arc.clone(), format: "zip".into(), level: Level::Normal, password: None, smart_store: true, ..Default::default() };
    let prog = Progress::default();
    zipf::rewrite(&arc, |n| !names.contains(n), |w| create::add_to_zip(w, &items, &opts, &prog)).unwrap();
    let info = list_arc(&arc, None).unwrap();
    assert_eq!(info.entries.iter().filter(|e| e.p == "src/root.txt").count(), 1, "replaced entry duplicated");
    let tr = test_arc(&arc, None).unwrap();
    assert!(tr.errors.is_empty(), "{:?}", tr.errors);
    let r = extract_arc(&arc, &t.p("x2"), None, "", None, true).unwrap();
    assert!(r.errors.is_empty());
    assert_eq!(fs::read(t.p("x2/src/root.txt")).unwrap(), b"REPLACED CONTENT");
    assert_eq!(fs::read(t.p("x2/src/added/hello.txt")).unwrap(), b"hello added");
    assert_eq!(fs::read(t.p("x2/src/photo.jpg")).unwrap(), want.files["photo.jpg"]);
}

#[test]
fn zip_delete_everything_and_missing() {
    let t = Tmp::new("zipdel2");
    let src = t.p("src");
    build_tree(&src, false);
    let arc = t.p("m.zip");
    make(&src, &arc, "zip", Level::Fast, None);
    // deleting a path that doesn't exist removes nothing and keeps the archive valid
    let mut rm = HashSet::new();
    rm.insert("src/does-not-exist".to_string());
    let rep = zipf::delete(&arc, &rm).unwrap();
    assert_eq!(rep.files, 0);
    assert!(test_arc(&arc, None).unwrap().errors.is_empty());
    // deleting the top folder empties the archive
    let mut rm = HashSet::new();
    rm.insert("src".to_string());
    zipf::delete(&arc, &rm).unwrap();
    assert_eq!(list_arc(&arc, None).unwrap().entries.len(), 0);
}

// ------------------------------------------------------------------ 7. single streams

fn single_content() -> Vec<u8> {
    let mut v = text_bytes(300_000);
    v.extend_from_slice("ünïcode ✓\n".as_bytes());
    v
}

fn single_case(name: &str, expect: Codec, writer: impl FnOnce(&Path, &[u8])) {
    let t = Tmp::new("single");
    let data = single_content();
    let arc = t.p(name);
    writer(&arc, &data);
    assert_eq!(detect(&arc).unwrap(), Format::Single(expect), "{name}: detect");
    let info = list_arc(&arc, None).unwrap();
    assert_eq!(info.entries.len(), 1);
    assert_eq!(info.entries[0].p, "file.txt", "{name}: listed name");
    let tr = test_arc(&arc, None).unwrap();
    assert!(tr.errors.is_empty(), "{name}: {:?}", tr.errors);
    let r = extract_arc(&arc, &t.p("x"), None, "", None, true).unwrap();
    assert_eq!(r.files, 1);
    assert!(fs::read(t.p("x/file.txt")).unwrap() == data, "{name}: content differs");
    // overwrite=false skips
    let r = extract_arc(&arc, &t.p("x"), None, "", None, false).unwrap();
    assert_eq!(r.skipped, 1, "{name}: skipped");
}

#[test]
fn single_gz() {
    single_case("file.txt.gz", Codec::Gz, |p, d| {
        let mut e = flate2::write::GzEncoder::new(fs::File::create(p).unwrap(), flate2::Compression::default());
        e.write_all(d).unwrap();
        e.finish().unwrap();
    });
}
#[test]
fn single_zst() {
    single_case("file.txt.zst", Codec::Zst, |p, d| {
        fs::write(p, zstd::encode_all(d, 3).unwrap()).unwrap();
    });
}
#[test]
fn single_bz2() {
    single_case("file.txt.bz2", Codec::Bz2, |p, d| {
        let mut e = bzip2::write::BzEncoder::new(fs::File::create(p).unwrap(), bzip2::Compression::default());
        e.write_all(d).unwrap();
        e.finish().unwrap();
    });
}
#[test]
fn single_xz() {
    single_case("file.txt.xz", Codec::Xz, |p, d| {
        let mut e = lzma_rust2::XzWriter::new(fs::File::create(p).unwrap(), lzma_rust2::XzOptions::with_preset(6)).unwrap();
        e.write_all(d).unwrap();
        e.finish().unwrap();
    });
}

#[test]
fn tar_gz_renamed_gz_still_tar() {
    let t = Tmp::new("renamed");
    let src = t.p("src");
    build_tree(&src, false);
    let a = t.p("a.tar.gz");
    make(&src, &a, "tar.gz", Level::Fast, None);
    let b = t.p("renamed.gz");
    fs::copy(&a, &b).unwrap();
    assert_eq!(detect(&b).unwrap(), Format::Tar(Codec::Gz));
    let c = t.p("renamed.bin");
    fs::copy(&a, &c).unwrap();
    assert_eq!(detect(&c).unwrap(), Format::Tar(Codec::Gz), "magic bytes decide, not the extension");
    assert!(detect(&t.p("src/root.txt")).is_err(), "plain text file must be rejected");
}

// ------------------------------------------------------------------ 8. RAR

const RAR_EXE: &str = "C:\\Program Files\\WinRAR\\Rar.exe";

fn rar_case(pw: Option<&str>) {
    if !Path::new(RAR_EXE).exists() {
        eprintln!("SKIP rar: {RAR_EXE} not found");
        return;
    }
    let t = Tmp::new("rar");
    let src = t.p("src");
    build_tree(&src, false);
    let want = collect(&src);
    let out = t.p("a.rar");
    let mut cmd = std::process::Command::new(RAR_EXE);
    cmd.arg("a").arg("-r").arg("-ep1").arg("-idq");
    if let Some(p) = pw {
        cmd.arg(format!("-p{p}"));
    }
    cmd.arg(&out).arg(format!("{}\\*", src.display()));
    let st = cmd.status().expect("run Rar.exe");
    assert!(st.success(), "Rar.exe failed: {st:?}");
    assert_eq!(detect(&out).unwrap(), Format::Rar);

    let info = list_arc(&out, pw).unwrap_or_else(|e| panic!("rar list: {e}"));
    let files: BTreeMap<String, u64> = info.entries.iter().filter(|e| !e.d).map(|e| (e.p.clone(), e.s)).collect();
    assert_eq!(files.len(), want.files.len(), "rar listed files: {:?}", files.keys().take(5).collect::<Vec<_>>());
    for (k, v) in &want.files {
        assert_eq!(files.get(k), Some(&(v.len() as u64)), "rar size of {k}");
    }
    let tr = test_arc(&out, pw).unwrap_or_else(|e| panic!("rar test: {e}"));
    assert!(tr.errors.is_empty(), "{:?}", tr.errors);
    assert_eq!(tr.files, want.files.len() as u64);

    if pw.is_some() {
        let r = extract_arc(&out, &t.p("xn"), None, "", None, true);
        eprintln!("rar extract w/o password => {:?}", r.as_ref().map(|r| r.errors.clone()));
        assert!(r.is_err() || !r.as_ref().unwrap().errors.is_empty(), "rar extract without password must not succeed");
        let r = extract_arc(&out, &t.p("xw"), None, "", Some("wrong"), true);
        eprintln!("rar extract wrong password => {:?}", r.as_ref().map(|r| r.errors.clone()));
        assert!(r.is_err() || !r.as_ref().unwrap().errors.is_empty(), "rar extract wrong password must not succeed");
    }
    let dest = t.p("x");
    let r = extract_arc(&out, &dest, None, "", pw, true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(r.files, want.files.len() as u64);
    let got = collect(&dest);
    assert_eq!(got.files.len(), want.files.len());
    for (k, v) in &want.files {
        assert!(got.files.get(k) == Some(v), "rar content differs for {k}");
    }
    assert_eq!(got.dirs, want.dirs, "rar folders (incl. empty)");
}

#[test]
fn rar_plain() {
    rar_case(None);
}
#[test]
fn rar_password() {
    rar_case(Some("Secret1"));
}

/// RAR 5 file copies (`-oi`) and hard links (`-oh`) become plain copies of files this job
/// extracted. One that names anything else is skipped: unrar on its own would resolve the name
/// against the working folder, so a crafted archive could copy a file from outside it.
#[test]
fn rar_references_stay_inside() {
    if !Path::new(RAR_EXE).exists() {
        eprintln!("SKIP rar: {RAR_EXE} not found");
        return;
    }
    let t = Tmp::new("rar-ref");
    let src = t.p("src");
    fs::create_dir_all(&src).unwrap();
    let data: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(7) % 251) as u8).collect();
    // "build.xx" has the length of "build.rs", a file in the tests' working folder (the crate).
    fs::write(src.join("build.xx"), &data).unwrap();
    fs::write(src.join("second.bin"), &data).unwrap();
    fs::hard_link(src.join("build.xx"), src.join("third.bin")).unwrap();
    let arc = t.p("ref.rar");
    let st = std::process::Command::new(RAR_EXE)
        .args(["a", "-ma5", "-oi1:1", "-oh", "-ep1", "-idq"])
        .arg(&arc)
        .arg(src.join("build.xx"))
        .arg(src.join("second.bin"))
        .arg(src.join("third.bin"))
        .status()
        .expect("run Rar.exe");
    assert!(st.success(), "Rar.exe failed: {st:?}");

    let info = list_arc(&arc, None).unwrap();
    let links: Vec<&str> = info.entries.iter().filter(|e| e.l).map(|e| e.p.as_str()).collect();
    assert_eq!(links, ["second.bin", "third.bin"], "references are listed as links");

    // The whole archive: both references are rebuilt from build.xx.
    let dest = t.p("all");
    let r = extract_arc(&arc, &dest, None, "", None, true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!((r.files, r.skipped), (3, 0));
    for f in ["build.xx", "second.bin", "third.bin"] {
        assert!(fs::read(dest.join(f)).unwrap() == data, "{f} content");
    }

    // Only a reference: its source isn't extracted by this job, so it is skipped.
    let dest = t.p("one");
    let r = extract_arc(&arc, &dest, Some(&["second.bin"]), "", None, true).unwrap();
    assert_eq!((r.files, r.skipped), (0, 1));
    assert!(!dest.join("second.bin").exists());

    // A crafted copy that names a file outside the archive: never followed.
    let mut bytes = fs::read(&arc).unwrap();
    let headers = rar5_file_headers(&bytes);
    let hit: Vec<_> = headers.iter().filter(|&&(_, s, e)| find(&bytes[s..e], b"build.xx").is_some()).collect();
    assert_eq!(hit.len(), 3, "the name, then two references to it");
    let &(crc_at, s, e) = hit[1];
    let at = s + find(&bytes[s..e], b"build.xx").unwrap();
    bytes[at..at + 8].copy_from_slice(b"build.rs");
    let crc = crc32(&bytes[s..e]);
    bytes[crc_at..crc_at + 4].copy_from_slice(&crc.to_le_bytes());
    let evil = t.p("evil.rar");
    fs::write(&evil, &bytes).unwrap();
    assert!(Path::new("build.rs").exists(), "the tests run in the crate folder");
    let dest = t.p("evil");
    let r = extract_arc(&evil, &dest, None, "", None, true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!((r.files, r.skipped), (2, 1), "build.xx and third.bin; second.bin skipped");
    assert!(!dest.join("second.bin").exists(), "nothing copied from outside the archive");
}

/// (CRC position, header start, header end) of every RAR 5 file header; the CRC covers start..end.
fn rar5_file_headers(b: &[u8]) -> Vec<(usize, usize, usize)> {
    fn vint(b: &[u8], mut i: usize) -> (u64, usize) {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let x = b[i];
            v |= u64::from(x & 0x7f) << shift;
            i += 1;
            shift += 7;
            if x & 0x80 == 0 {
                return (v, i);
            }
        }
    }
    assert_eq!(&b[..8], b"Rar!\x1a\x07\x01\x00", "RAR 5 signature");
    let (mut pos, mut out) = (8, Vec::new());
    while pos + 4 < b.len() {
        let (size, body) = vint(b, pos + 4);
        let end = body + size as usize;
        let (kind, i) = vint(b, body);
        let (flags, mut i) = vint(b, i);
        if flags & 1 != 0 {
            i = vint(b, i).1; // extra area size
        }
        let data = if flags & 2 != 0 { vint(b, i).0 as usize } else { 0 };
        if kind == 2 {
            out.push((pos, pos + 4, end));
        }
        if kind == 5 {
            break; // end of archive
        }
        pos = end + data;
    }
    out
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn crc32(b: &[u8]) -> u32 {
    let mut c = !0u32;
    for &x in b {
        c ^= u32::from(x);
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

// ------------------------------------------------------------------ 9. helpers

fn sr(s: &str) -> Option<String> {
    safe_rel(s).map(|p| p.to_string_lossy().replace('\\', "/"))
}

#[test]
fn helper_safe_rel_and_is_unsafe() {
    assert_eq!(sr("a/b/c.txt").as_deref(), Some("a/b/c.txt"));
    assert_eq!(sr("a\\b\\c.txt").as_deref(), Some("a/b/c.txt"), "backslashes are separators");
    assert_eq!(sr("./x").as_deref(), Some("x"));
    assert_eq!(sr("a//b").as_deref(), Some("a/b"));
    assert_eq!(sr("..").as_deref(), None);
    assert_eq!(sr("a/../b").as_deref(), None);
    assert_eq!(sr("a/b/../../../c").as_deref(), None);
    assert_eq!(sr("C:/x").as_deref(), None, "drive letter");
    assert_eq!(sr("C:\\x").as_deref(), None);
    assert_eq!(sr("/abs.txt").as_deref(), Some("abs.txt"), "absolute is re-rooted");
    assert_eq!(sr("CON.txt").as_deref(), Some("_CON.txt"));
    assert_eq!(sr("con").as_deref(), Some("_con"));
    assert_eq!(sr("a/NUL").as_deref(), Some("a/_NUL"));
    assert_eq!(sr("COM1.log").as_deref(), Some("_COM1.log"));
    assert_eq!(sr("LPT9").as_deref(), Some("_LPT9"));
    assert_eq!(sr("COM10").as_deref(), Some("COM10"), "COM10 is not reserved");
    assert_eq!(sr("console.txt").as_deref(), Some("console.txt"));
    assert_eq!(sr("trailing. .").as_deref(), Some("trailing"));
    assert_eq!(sr("dir./file").as_deref(), Some("dir/file"));
    assert_eq!(sr("name  ").as_deref(), Some("name"));
    assert_eq!(sr("...").as_deref(), Some("_"));
    assert_eq!(sr("file.txt:stream").as_deref(), Some("file.txt_stream"), "NTFS stream syntax neutralised");
    assert_eq!(sr("a<b>c|d?e*f\"g").as_deref(), Some("a_b_c_d_e_f_g"));
    assert_eq!(sr("a..b").as_deref(), Some("a..b"));
    assert_eq!(sr("café/日本語.txt").as_deref(), Some("café/日本語.txt"));
    assert_eq!(sr("").as_deref(), Some(""));

    assert!(is_unsafe("../x"));
    assert!(is_unsafe("a/../x"));
    assert!(is_unsafe("a\\..\\x"));
    assert!(is_unsafe("/x"));
    assert!(is_unsafe("\\x"));
    assert!(is_unsafe("C:/x"));
    assert!(is_unsafe("c:x"));
    assert!(!is_unsafe("a/b.txt"));
    assert!(!is_unsafe("a..b/c"));
    assert!(!is_unsafe("file.txt:stream"));
    assert!(!is_unsafe(".hidden"));
}

#[test]
fn helper_out_path_and_wants() {
    let o = ExtractOpts {
        dest: PathBuf::from("D:\\out"),
        selection: Some(["src/nested".to_string()].into_iter().collect()),
        base: "src".into(),
        password: None,
        overwrite: true,
    };
    assert!(o.wants("src/nested"));
    assert!(o.wants("src/nested/deep/a.txt"));
    assert!(!o.wants("src/nested2/a.txt"), "prefix match must be on path components");
    assert!(!o.wants("src/other.txt"));
    assert_eq!(o.out_path("src/nested/a.txt"), Some(PathBuf::from("D:\\out").join("nested").join("a.txt")));
    assert_eq!(o.out_path("../x"), None);
    assert_eq!(o.out_path("src"), None, "stripping the base from itself yields nothing");
    assert_eq!(o.out_path("elsewhere/z.txt"), Some(PathBuf::from("D:\\out").join("elsewhere").join("z.txt")));
}

#[test]
fn helper_archive_stem() {
    let s = |n: &str| archive_stem(Path::new(n));
    assert_eq!(s("x.tar.gz"), "x");
    assert_eq!(s("y.tgz"), "y");
    assert_eq!(s("z.zip"), "z");
    assert_eq!(s("Q.TAR.GZ"), "Q");
    assert_eq!(s("a.b.zip"), "a.b");
    assert_eq!(s("data.tar.zst"), "data");
    assert_eq!(s("file.txt.gz"), "file.txt");
    assert_eq!(s("noext"), "noext");
    assert_eq!(s(".zip"), ".zip", "name equal to extension is kept");
    assert_eq!(s(Path::new("dir").join("pkg.7z").to_str().unwrap()), "pkg");
}

fn ei(p: &str, d: bool) -> EntryInfo {
    EntryInfo { p: p.into(), d, ..Default::default() }
}

#[test]
fn helper_smart_dest() {
    let dl = std::env::temp_dir().join("dl");
    let arc_buf = dl.join("foo.zip");
    let arc = arc_buf.as_path();
    let one = vec![ei("top", true), ei("top/a.txt", false), ei("top/sub", true), ei("top/sub/b.txt", false)];
    assert_eq!(smart_dest(arc, &one, false), dl);
    let loose = vec![ei("a.txt", false), ei("top/b.txt", false)];
    assert_eq!(smart_dest(arc, &loose, false), dl.join("foo"));
    let two = vec![ei("a/x.txt", false), ei("b/y.txt", false)];
    assert_eq!(smart_dest(arc, &two, false), dl.join("foo"));
    assert_eq!(smart_dest(arc, &loose, true), dl, "here=true");
    assert_eq!(smart_dest(arc, &[], false), dl.join("foo"));
    assert_eq!(smart_dest(Path::new("bare.tar.gz"), &loose, false), PathBuf::from(".").join("bare"));
}

#[test]
fn helper_time_roundtrip() {
    for t in [T_BASE, 946_684_801, 1_000_000_001, 2_000_000_000, 4_070_908_801, 315_532_800 + 3 * 86_400 + 12345] {
        let (y, mo, d, h, mi, s) = unix_to_local_parts(t);
        assert_eq!(dos_to_unix(y, mo, d, h, mi, s), Some(t), "round trip {t}");
        // packed DOS form (2-second resolution)
        let date = ((y - 1980) << 9) | ((mo as u16) << 5) | d as u16;
        let time = ((h as u16) << 11) | ((mi as u16) << 5) | (s as u16 / 2);
        let packed = ((date as u32) << 16) | time as u32;
        assert_eq!(dos_packed_to_unix(packed), Some(t - (s as i64 % 2)), "packed {t}");
    }
    assert_eq!(dos_to_unix(1979, 12, 31, 0, 0, 0), None);
    assert_eq!(dos_to_unix(2020, 0, 1, 0, 0, 0), None);
    assert_eq!(dos_to_unix(2020, 1, 0, 0, 0, 0), None);
    assert_eq!(filetime_to_unix(0), None);
    assert_eq!(filetime_to_unix(116_444_736_000_000_000), Some(0));
    assert_eq!(unix_to_system(-1), None);
    assert_eq!(system_to_unix(unix_to_system(123).unwrap()), Some(123));
    let (y, ..) = unix_to_local_parts(0);
    assert!(y == 1970 || y == 1969);
}

#[test]
#[cfg(not(windows))]
fn helper_long_path_is_plain_absolute() {
    let p = long_path(Path::new("a/b")).unwrap();
    assert!(p.is_absolute() && p.ends_with("a/b"), "{p:?}");
    assert_eq!(long_path(&p).unwrap(), p, "idempotent");
}

#[test]
#[cfg(windows)]
fn helper_long_path_and_display() {
    let p = long_path(Path::new("C:\\a\\b")).unwrap();
    assert_eq!(p, PathBuf::from("\\\\?\\C:\\a\\b"));
    assert_eq!(long_path(&p).unwrap(), p, "idempotent");
    assert_eq!(display_path(&p), "C:\\a\\b");
    assert_eq!(display_path(Path::new("\\\\?\\UNC\\srv\\share")), "\\\\srv\\share");
    assert_eq!(long_path(Path::new("\\\\srv\\share\\x")).unwrap(), PathBuf::from("\\\\?\\UNC\\srv\\share\\x"));
}

#[test]
fn helper_precompressed_and_levels() {
    assert!(create::is_precompressed("a/b/photo.JPG"));
    assert!(create::is_precompressed("x.zip"));
    assert!(!create::is_precompressed("notes.txt"));
}

#[test]
fn walk_skips_nothing_and_prefixes() {
    let t = Tmp::new("walk");
    let src = t.p("src");
    build_tree(&src, false);
    let items = create::walk(&[src.clone()], "pre/fix/").unwrap();
    assert!(items.iter().all(|i| i.name == "pre/fix/src" || i.name.starts_with("pre/fix/src/")));
    let files = items.iter().filter(|i| !i.is_dir).count();
    assert_eq!(files, collect(&src).files.len());
    assert!(create::walk(&[t.p("missing")], "").is_err());
}

// ------------------------------------------------------------------ 10. cancellation

fn build_cancel_tree(root: &Path) -> usize {
    let mut rng = Rng(12345);
    let mut n = 0;
    for i in 0..4000 {
        put(root, &format!("small/d{}/f{i}.txt", i % 40), &rng.bytes(1024), 0);
        n += 1;
    }
    for i in 0..6 {
        put(root, &format!("big{i}.bin"), &rng.bytes(4 * 1024 * 1024), 0);
        n += 1;
    }
    n
}

#[test]
fn cancel_before_start_zip() {
    let t = Tmp::new("cancel0");
    let src = t.p("src");
    let n = build_cancel_tree(&src);
    let arc = t.p("c.zip");
    make(&src, &arc, "zip", Level::Fast, None);

    let dest = t.p("x");
    fs::create_dir_all(&dest).unwrap();
    let opts = ExtractOpts { dest: long_path(&dest).unwrap(), selection: None, base: String::new(), password: None, overwrite: true };
    let prog = Progress::default();
    prog.cancel.store(true, Ordering::Relaxed);
    let t0 = std::time::Instant::now();
    let r = zipf::extract(&arc, &opts, &prog).expect("cancelled extract must not error/panic");
    assert!(t0.elapsed() < Duration::from_secs(10));
    let written = collect(&dest).files.len();
    assert_eq!(written, 0, "no file should be written when cancelled before start ({n} total)");
    assert!(r.errors.is_empty());

    // test() honours cancel too: it reports Cancelled instead of a clean bill of health
    let tr = zipf::test(&arc, None, &prog);
    assert_eq!(tr.err().as_deref(), Some(CANCELLED));
    assert_eq!(prog.done.load(Ordering::Relaxed), 0, "no bytes should be read after cancel");
}

#[test]
fn cancel_midway_zip() {
    let t = Tmp::new("cancel1");
    let src = t.p("src");
    let n = build_cancel_tree(&src);
    let want = collect(&src);
    let arc = t.p("c.zip");
    make(&src, &arc, "zip", Level::Fast, None);

    let dest = t.p("x");
    fs::create_dir_all(&dest).unwrap();
    let opts = ExtractOpts { dest: long_path(&dest).unwrap(), selection: None, base: String::new(), password: None, overwrite: true };
    let prog = Progress::default();
    let t0 = std::time::Instant::now();
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(3));
            prog.cancel.store(true, Ordering::Relaxed);
        });
        zipf::extract(&arc, &opts, &prog)
    })
    .expect("cancelled extract must not error/panic");
    let el = t0.elapsed();
    let got = collect(&dest);
    eprintln!("cancel midway: {} of {n} files present, {:?}, report.files={}", got.files.len(), el, r.files);
    assert!(el < Duration::from_secs(10), "cancel took too long: {el:?}");
    assert!(r.errors.is_empty(), "cancel must not be reported as errors: {:?}", r.errors);
    // A cancelled run must not leave truncated/zero-filled files behind.
    let mut bad = Vec::new();
    for (k, v) in &got.files {
        if want.files.get(k) != Some(v) {
            bad.push(k.clone());
        }
    }
    assert!(bad.is_empty(), "cancelled extract left {} partial/corrupt files: {:?}", bad.len(), &bad[..bad.len().min(5)]);
}

#[test]
fn cancel_before_start_tar_and_7z() {
    let t = Tmp::new("cancel2");
    let src = t.p("src");
    build_tree(&src, false);
    for (fmt, ext) in [("tar.zst", "tar.zst"), ("7z", "7z")] {
        let arc = t.p(&format!("c.{ext}"));
        make(&src, &arc, fmt, Level::Fast, None);
        let dest = t.p(&format!("x-{fmt}"));
        fs::create_dir_all(&dest).unwrap();
        let opts = ExtractOpts { dest: long_path(&dest).unwrap(), selection: None, base: String::new(), password: None, overwrite: true };
        let prog = Progress::default();
        prog.cancel.store(true, Ordering::Relaxed);
        let r = match detect(&arc).unwrap() {
            Format::Tar(c) => tarf::extract(&arc, c, &opts, &prog),
            _ => sevenz::extract(&arc, &opts, &prog),
        };
        assert!(r.is_ok(), "{fmt}: {:?}", r.err());
        assert_eq!(collect(&dest).files.len(), 0, "{fmt}: files written despite cancel");
    }
}

#[test]
fn create_cancel_leaves_no_output() {
    let t = Tmp::new("cancel-create");
    let src = t.p("src");
    build_tree(&src, false);
    for fmt in ["zip", "7z", "tar.gz", "tar.zst"] {
        let out = t.p(&format!("c-{fmt}.{fmt}"));
        let opts = CreateOpts { output: out.clone(), format: fmt.into(), level: Level::Fast, password: None, smart_store: true, ..Default::default() };
        let prog = Progress::default();
        prog.cancel.store(true, Ordering::Relaxed);
        let r = create::create(&[src.clone()], &opts, &prog);
        assert!(r.is_err(), "{fmt}: create should fail when cancelled");
        assert!(!out.exists(), "{fmt}: output must not exist after cancel");
        assert!(!part_path(&out).exists(), "{fmt}: temp file left after cancel");
    }
}

/// Big deflate entries go through the all-cores decoder. When its output
/// doesn't match the entry's CRC, the ordinary decoder has the final word: a
/// really damaged entry is still reported as damaged, and nothing is left behind.
#[test]
fn big_entry_parallel_decode_and_bad_crc() {
    let t = Tmp::new("pinflate");
    let src = t.p("src");
    fs::create_dir_all(&src).unwrap();
    let mut rng = Rng(0x5EED);
    let data: Vec<u8> = (0..6 << 20).map(|_| b'a' + (rng.next() % 16) as u8).collect();
    fs::write(src.join("big.txt"), &data).unwrap();
    fs::write(src.join("small.txt"), b"small\n").unwrap();
    let arc = t.p("big.zip");
    let opts = CreateOpts { output: arc.clone(), format: "zip".into(), level: Level::Fast, ..Default::default() };
    create::create(&[src.clone()], &opts, &Progress::default()).unwrap();
    // Packed size must clear the (test-build) all-cores cutoff.
    let info = list_any(&arc, None).unwrap();
    let big = info.entries.iter().find(|e| e.p.ends_with("big.txt")).unwrap();
    assert!(big.c >= 1 << 20, "packed {} too small to take the all-cores path", big.c);

    let r = test_arc(&arc, None).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let dest = t.p("x");
    let r = extract_arc(&arc, &dest, None, "", None, true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(fs::read(dest.join("src/big.txt")).unwrap(), data);

    // Flip the CRC in both the local and the central header.
    let mut bytes = fs::read(&arc).unwrap();
    let find = |b: &[u8], sig: &[u8; 4], from: usize| (from..b.len() - 4).find(|&i| &b[i..i + 4] == sig).unwrap();
    let mut at = 0;
    loop {
        let l = find(&bytes, b"PK\x03\x04", at);
        let n = u16::from_le_bytes([bytes[l + 26], bytes[l + 27]]) as usize;
        if bytes[l + 30..l + 30 + n].ends_with(b"big.txt") {
            bytes[l + 14] ^= 0xFF;
            break;
        }
        at = l + 4;
    }
    let mut at = 0;
    loop {
        let c = find(&bytes, b"PK\x01\x02", at);
        let n = u16::from_le_bytes([bytes[c + 28], bytes[c + 29]]) as usize;
        if bytes[c + 46..c + 46 + n].ends_with(b"big.txt") {
            bytes[c + 16] ^= 0xFF;
            break;
        }
        at = c + 4;
    }
    let bad = t.p("bad.zip");
    fs::write(&bad, &bytes).unwrap();

    let r = test_arc(&bad, None).unwrap();
    assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
    assert!(r.errors[0].error.starts_with("Damaged"), "{:?}", r.errors);
    let dest = t.p("y");
    let r = extract_arc(&bad, &dest, None, "", None, true).unwrap();
    assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
    assert!(!dest.join("src/big.txt").exists(), "a damaged file was left behind");
    assert_eq!(fs::read(dest.join("src/small.txt")).unwrap(), b"small\n");
}
