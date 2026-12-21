//! Registry tests run against `HKCU\Software\VaultZipTest\<unique>` only and delete it afterwards.

use super::*;
use crate::reg::Reg;
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);
const EXE: &str = r"C:\Program Files Test\VaultZip\vaultzip.exe";

struct Sandbox {
    base: String,
    reg: Reg,
}
impl Sandbox {
    fn new() -> Sandbox {
        let base = format!(r"Software\VaultZipTest\t{}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
        Sandbox { reg: Reg::with_base(&base), base }
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        Reg::delete_test_base(&self.base);
    }
}

fn exts(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn quoting_and_commands() {
    assert_eq!(quote(r"C:\a b\c.exe"), "\"C:\\a b\\c.exe\"");
    assert_eq!(context_command(EXE, "extract-here"), format!("\"{EXE}\" context extract-here \"%1\""));
}

#[test]
fn friendly_names() {
    assert_eq!(friendly_default_name("CompressedFolder", None), "File Explorer");
    assert_eq!(friendly_default_name("WinRAR.ZIP", Some("WinRAR ZIP archive")), "WinRAR");
    assert_eq!(friendly_default_name("7-Zip.7z", None), "7-Zip");
    assert_eq!(friendly_default_name("VaultZip.zip", None), "VaultZip");
    assert_eq!(friendly_default_name("Foo.zip", Some("Foo archive")), "Foo archive");
    assert_eq!(friendly_default_name("Foo.zip", Some("@shell32.dll,-1")), "Foo.zip");
    assert_eq!(friendly_default_name("Foo.zip", None), "Foo.zip");
}

#[test]
fn verb_order_and_commands_in_registry() {
    let s = Sandbox::new();
    s.reg.apply(EXE, &exts(&["zip"]), true).unwrap();
    let keys: Vec<&str> = ARCHIVE_VERBS.iter().map(|v| v.0).collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted, "verb keys sort in display order");
    assert_eq!(ARCHIVE_VERBS[0].2, "extract-here");
    assert_eq!(ARCHIVE_VERBS[6].2, "compress-dialog");
    assert_eq!(ARCHIVE_VERBS[7].2, "compress-vzip");
    let root = s.reg.menu_key_ext("zip");
    assert_eq!(s.reg.get(&root, "MUIVerb").as_deref(), Some("VaultZip"));
    assert_eq!(s.reg.get(&root, "MultiSelectModel").as_deref(), Some("Player"));
    assert_eq!(s.reg.get(&root, "Icon"), Some(format!("\"{EXE}\",0")));
    assert!(s.reg.value_exists(&root, "SubCommands"));
    for (key, label, verb) in ARCHIVE_VERBS {
        let v = format!(r"{root}\shell\{key}");
        assert_eq!(s.reg.get(&v, "MUIVerb").as_deref(), Some(*label));
        assert!(s.reg.get(&v, "Icon").is_some());
        assert_eq!(s.reg.get(&format!(r"{v}\command"), "").unwrap(), context_command(EXE, verb));
    }
    for root in [s.reg.menu_key_all(), s.reg.menu_key_dir()] {
        let v = format!(r"{root}\shell\02_add_quick\command");
        assert_eq!(s.reg.get(&v, "").unwrap(), context_command(EXE, "compress-vzip"));
        assert!(s.reg.key_exists(&format!(r"{root}\shell\01_add_dialog")));
    }
}

#[test]
fn registers_exactly_the_documented_keys() {
    let s = Sandbox::new();
    let r = &s.reg;
    r.apply(EXE, &exts(&["vzip", "zip"]), false).unwrap();
    // ProgIDs
    for (ext, name) in [("vzip", "VaultZip archive"), ("zip", "ZIP archive")] {
        let id = format!("VaultZip.{ext}");
        let p = r.classes_path(&id);
        assert_eq!(r.get(&p, "FriendlyTypeName").as_deref(), Some(name));
        assert_eq!(r.get(&format!(r"{p}\DefaultIcon"), ""), Some(format!("\"{EXE}\",0")));
        assert_eq!(r.get(&format!(r"{p}\shell\open\command"), ""), Some(format!("\"{EXE}\" \"%1\"")));
        assert!(r.value_exists(&r.classes_path(&format!(r".{ext}\OpenWithProgids")), &id));
    }
    // .vzip is owned, .zip is not
    assert_eq!(r.get(&r.classes_path(".vzip"), "").as_deref(), Some("VaultZip.vzip"));
    assert_eq!(r.get(&r.classes_path(".zip"), ""), None);
    // Applications + Capabilities + RegisteredApplications
    let app = r.classes_path(r"Applications\vaultzip.exe");
    assert_eq!(r.get(&app, "FriendlyAppName").as_deref(), Some("VaultZip"));
    assert_eq!(r.get(&format!(r"{app}\shell\open\command"), ""), Some(format!("\"{EXE}\" \"%1\"")));
    assert!(r.value_exists(&format!(r"{app}\SupportedTypes"), ".zip"));
    let cap = r.software_path(r"VaultZip\Capabilities");
    assert_eq!(r.get(&cap, "ApplicationName").as_deref(), Some("VaultZip"));
    assert!(r.get(&cap, "ApplicationDescription").is_some());
    assert_eq!(r.get(&cap, "ApplicationIcon"), Some(format!("\"{EXE}\",0")));
    assert_eq!(r.get(&format!(r"{cap}\FileAssociations"), ".zip").as_deref(), Some("VaultZip.zip"));
    assert_eq!(r.get(&r.software_path("RegisteredApplications"), "VaultZip").as_deref(), Some(r"Software\VaultZip\Capabilities"));
    // Status from the registry sees exactly these.
    assert!(r.ext_registered("vzip") && r.ext_registered("zip"));
    for e in ARCHIVE_EXTS.iter().filter(|e| !["vzip", "zip"].contains(e)) {
        assert!(!r.ext_registered(e), "{e} must not be registered");
        assert!(!r.key_exists(&r.classes_path(&format!("VaultZip.{e}"))));
    }
    // Classic menus off
    assert!(!r.classic_menu_present());
    assert!(!r.key_exists(&r.menu_key_ext("zip")));
}

#[test]
fn removing_an_extension_removes_only_its_keys() {
    let s = Sandbox::new();
    let r = &s.reg;
    r.apply(EXE, &exts(&["vzip", "zip", "7z"]), true).unwrap();
    r.apply(EXE, &exts(&["vzip", "7z"]), true).unwrap();
    assert!(!r.ext_registered("zip"));
    assert!(!r.key_exists(&r.classes_path("VaultZip.zip")));
    assert!(!r.key_exists(&r.classes_path(".zip")), "empty .zip key pruned");
    assert!(!r.key_exists(&r.menu_key_ext("zip")));
    assert!(!r.value_exists(&r.software_path(r"VaultZip\Capabilities\FileAssociations"), ".zip"));
    assert!(!r.value_exists(&r.classes_path(r"Applications\vaultzip.exe\SupportedTypes"), ".zip"));
    assert!(r.ext_registered("vzip") && r.ext_registered("7z"));
    assert!(r.key_exists(&r.menu_key_ext("7z")));
    assert!(r.classic_menu_present());
    assert_eq!(r.get(&r.classes_path(".vzip"), "").as_deref(), Some("VaultZip.vzip"));
}

#[test]
fn does_not_remove_other_apps_defaults() {
    let s = Sandbox::new();
    let r = &s.reg;
    r.set(&r.classes_path(".zip"), "", "OtherApp.zip").unwrap();
    r.apply(EXE, &exts(&["zip", "vzip"]), false).unwrap();
    r.apply(EXE, &[], false).unwrap();
    assert_eq!(r.get(&r.classes_path(".zip"), "").as_deref(), Some("OtherApp.zip"));
    assert_eq!(r.get(&r.classes_path(".vzip"), ""), None, "our own default is removed");
    assert!(!r.key_exists(&r.classes_path(r".zip\OpenWithProgids")));
}

#[test]
fn idempotent_apply_and_full_removal_leaves_nothing() {
    let s = Sandbox::new();
    let r = &s.reg;
    let all: Vec<String> = ARCHIVE_EXTS.iter().map(|e| e.to_string()).collect();
    r.apply(EXE, &all, true).unwrap();
    r.write_uninstall_entry(EXE, r"C:\Program Files Test\VaultZip", 1234).unwrap();
    let once = snapshot(r);
    r.apply(EXE, &all, true).unwrap();
    r.write_uninstall_entry(EXE, r"C:\Program Files Test\VaultZip", 1234).unwrap();
    assert_eq!(once, snapshot(r));
    assert_eq!(r.get(&r.uninstall_path(), "UninstallString"), Some(format!("\"{EXE}\" --uninstall")));
    r.remove_all();
    // The shared Windows containers (Uninstall's parents) are real keys on every PC; not ours.
    let shared = ["\\Classes", "\\Software", "\\Software\\Microsoft", "\\Software\\Microsoft\\Windows", "\\Software\\Microsoft\\Windows\\CurrentVersion", "\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall"];
    let left: Vec<String> = snapshot(r).into_iter().filter(|k| !shared.contains(&k.as_str())).collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

/// Every key and value under the sandbox, as sorted text.
fn snapshot(reg: &Reg) -> Vec<String> {
    use winreg::RegKey;
    use winreg::enums::*;
    fn walk(key: &RegKey, path: &str, out: &mut Vec<String>) {
        for (name, value) in key.enum_values().flatten() {
            out.push(format!("{path}|{name}={value:?}"));
        }
        for sub in key.enum_keys().flatten() {
            let child = format!("{path}\\{sub}");
            out.push(child.clone());
            if let Ok(k) = key.open_subkey(&sub) {
                walk(&k, &child, out);
            }
        }
    }
    let mut out = Vec::new();
    let root = RegKey::predef(HKEY_CURRENT_USER);
    // Classes and Software share one parent: the sandbox base.
    let base = reg.classes_path("").trim_end_matches('\\').trim_end_matches("Classes").trim_end_matches('\\').to_string();
    if let Ok(k) = root.open_subkey(&base) {
        walk(&k, "", &mut out);
    }
    out.sort();
    out
}

#[test]
fn normalizes_extension_lists() {
    let n = normalize_exts(&exts(&[".ZIP", "vzip", "zip", "exe", " 7z "]));
    assert_eq!(n, exts(&["vzip", "zip", "7z"]));
}

#[test]
fn package_error_sentences() {
    let s = win::explain_package_error(0x800B0109u32 as i32, "");
    assert_eq!(s, "Windows refused the menu package: its certificate isn't trusted on this PC yet.");
    assert!(win::explain_package_error(1, "boom").ends_with("boom"));
}

#[test]
fn file_uris_and_pem() {
    assert_eq!(win::file_uri(Path::new(r"C:\Users\A B\x.msix")), "file:///C:/Users/A%20B/x.msix");
    let der = vec![1u8, 2, 3, 4, 250];
    let pem = "-----BEGIN CERTIFICATE-----\nAQIDBPo=\n-----END CERTIFICATE-----\n";
    assert_eq!(win::cer_der(pem.as_bytes()).unwrap(), der);
    assert_eq!(win::cer_der(&der).unwrap(), der);
}

#[test]
fn removal_command_is_quoted() {
    let c = removal_command_line(Path::new(r"C:\Users\A B\AppData\Local\Programs\VaultZip"));
    assert!(c.starts_with("/c ping 127.0.0.1 -n 3 >nul & rmdir /s /q \""));
    assert!(c.ends_with("VaultZip\""));
}
