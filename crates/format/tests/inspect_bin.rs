use std::fs;
use std::process::Command;
use vaultzip_format::*;

#[test]
fn vzip_inspect_prints_valid_json() {
    let dir = std::env::temp_dir().join(format!("vzfmt-bin-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.txt"), "hello hello hello hello").unwrap();
    let out = dir.join("a.vzip");
    let mut o = WriteOptions { password: Some("pw".into()), ..WriteOptions::default() };
    let mut k = KdfParams::recommended();
    k.m_cost_kib = 8192;
    k.t_cost = 1;
    k.p_cost = 1;
    o.kdf = Some(k);
    create(&out, &[dir.join("src")], &o, &NullObserver).unwrap();
    let exe = env!("CARGO_BIN_EXE_vzip-inspect");
    for args in [vec![out.to_str().unwrap()], vec!["--password", "pw", out.to_str().unwrap()]] {
        let r = Command::new(exe).args(&args).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        let rep: InspectReport = serde_json::from_slice(&r.stdout).unwrap();
        assert_eq!(rep.format, "vzip");
        assert_eq!(rep.file_size, fs::metadata(&out).unwrap().len());
        assert!(rep.encryption.is_some());
    }
    let bad = Command::new(exe).args(["--password", "nope", out.to_str().unwrap()]).output().unwrap();
    assert!(!bad.status.success());
    let _ = fs::remove_dir_all(&dir);
}
