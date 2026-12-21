//! The one small layer every registry write goes through. The two bases are normally
//! `Software\Classes` and `Software`; tests point them at `HKCU\Software\VaultZipTest\...`.

use crate::{APP_NAME, ARCHIVE_EXTS, EXE_NAME};
use winreg::RegKey;
use winreg::enums::*;

pub(crate) const PROGID_VZIP: &str = "VaultZip.vzip";

/// `"<path>"`. Windows paths can't contain quotes, so plain wrapping is enough.
pub fn quote(path: &str) -> String {
    format!("\"{path}\"")
}

pub fn progid_for(ext: &str) -> String {
    format!("VaultZip.{ext}")
}

pub fn friendly_type_name(ext: &str) -> String {
    match ext {
        "vzip" => "VaultZip archive".into(),
        "zip" => "ZIP archive".into(),
        "7z" => "7z archive".into(),
        "rar" => "RAR archive".into(),
        "tar" => "TAR archive".into(),
        "gz" => "Gzip archive".into(),
        "tgz" => "Gzip tar archive".into(),
        "zst" => "Zstandard archive".into(),
        "tzst" => "Zstandard tar archive".into(),
        "xz" => "XZ archive".into(),
        "txz" => "XZ tar archive".into(),
        "bz2" => "Bzip2 archive".into(),
        "tbz2" => "Bzip2 tar archive".into(),
        other => format!("{} archive", other.to_uppercase()),
    }
}

/// `"<exe>" context <verb> "%1"`
pub fn context_command(exe: &str, verb: &str) -> String {
    format!("{} context {verb} \"%1\"", quote(exe))
}

/// (key name with ordering prefix, label, `context` verb)
pub const ARCHIVE_VERBS: &[(&str, &str, &str)] = &[
    ("01_extract_here", "Extract here", "extract-here"),
    ("02_extract_to_folder", "Extract to folder", "extract-to-folder"),
    ("03_extract_dialog", "Extract files...", "extract-dialog"),
    ("04_inspect", "Inspect binary & telemetry", "inspect"),
    ("05_test", "Test for damage", "test"),
    ("06_open", "Open in VaultZip", "open"),
    ("07_add_dialog", "Add to archive...", "compress-dialog"),
    ("08_add_quick", "Add to quick .vzip", "compress-vzip"),
];
/// Verbs under `*\shell\VaultZip` and `Directory\shell\VaultZip`.
pub const ADD_VERBS: &[(&str, &str, &str)] = &[
    ("01_add_dialog", "Add to archive...", "compress-dialog"),
    ("02_add_quick", "Add to quick .vzip", "compress-vzip"),
];

pub struct Reg {
    classes: String,
    software: String,
    root: RegKey,
}

impl Reg {
    /// The real per-user registry.
    pub fn real() -> Reg {
        Reg { classes: r"Software\Classes".into(), software: "Software".into(), root: RegKey::predef(HKEY_CURRENT_USER) }
    }

    #[cfg(test)]
    /// Everything under `HKCU\<base>\Classes` and `HKCU\<base>\Software` (used by tests).
    pub fn with_base(base: &str) -> Reg {
        Reg {
            classes: format!(r"{base}\Classes"),
            software: format!(r"{base}\Software"),
            root: RegKey::predef(HKEY_CURRENT_USER),
        }
    }

    pub fn classes_path(&self, rel: &str) -> String {
        format!(r"{}\{rel}", self.classes)
    }
    pub fn software_path(&self, rel: &str) -> String {
        format!(r"{}\{rel}", self.software)
    }
    pub fn uninstall_path(&self) -> String {
        self.software_path(r"Microsoft\Windows\CurrentVersion\Uninstall\VaultZip")
    }

    // ---- primitives ----

    pub fn set(&self, path: &str, name: &str, value: &str) -> Result<(), String> {
        let (k, _) = self.root.create_subkey(path).map_err(|e| format!("Couldn't write to the registry ({path}): {e}"))?;
        k.set_value(name, &value).map_err(|e| format!("Couldn't write to the registry ({path}): {e}"))
    }
    pub fn set_dword(&self, path: &str, name: &str, value: u32) -> Result<(), String> {
        let (k, _) = self.root.create_subkey(path).map_err(|e| format!("Couldn't write to the registry ({path}): {e}"))?;
        k.set_value(name, &value).map_err(|e| format!("Couldn't write to the registry ({path}): {e}"))
    }
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn ensure_key(&self, path: &str) -> Result<(), String> {
        self.root.create_subkey(path).map(|_| ()).map_err(|e| format!("Couldn't write to the registry ({path}): {e}"))
    }
    pub fn get(&self, path: &str, name: &str) -> Option<String> {
        self.root.open_subkey(path).ok()?.get_value::<String, _>(name).ok()
    }
    pub fn key_exists(&self, path: &str) -> bool {
        self.root.open_subkey(path).is_ok()
    }
    pub fn value_exists(&self, path: &str, name: &str) -> bool {
        self.root.open_subkey(path).ok().is_some_and(|k| k.get_raw_value(name).is_ok())
    }
    pub fn delete_tree(&self, path: &str) {
        let _ = self.root.delete_subkey_all(path);
    }
    pub fn delete_value(&self, path: &str, name: &str) {
        if let Ok(k) = self.root.open_subkey_with_flags(path, KEY_SET_VALUE) {
            let _ = k.delete_value(name);
        }
    }
    /// Delete `path` if it has no values and no subkeys.
    pub fn prune_if_empty(&self, path: &str) {
        let empty = self
            .root
            .open_subkey(path)
            .ok()
            .and_then(|k| k.query_info().ok())
            .is_some_and(|i| i.sub_keys == 0 && i.values == 0);
        if empty {
            let _ = self.root.delete_subkey(path);
        }
    }
    /// Delete every key in `paths` (deepest first) that is empty.
    pub fn prune_chain(&self, paths: &[String]) {
        for p in paths {
            self.prune_if_empty(p);
        }
    }

    // ---- file types ----

    fn write_progid(&self, exe: &str, ext: &str) -> Result<(), String> {
        let id = progid_for(ext);
        let base = self.classes_path(&id);
        self.set(&base, "", &friendly_type_name(ext))?;
        self.set(&base, "FriendlyTypeName", &friendly_type_name(ext))?;
        self.set(&format!(r"{base}\DefaultIcon"), "", &format!("{},0", quote(exe)))?;
        self.set(&format!(r"{base}\shell"), "", "open")?;
        self.set(&format!(r"{base}\shell\open"), "FriendlyAppName", APP_NAME)?;
        self.set(&format!(r"{base}\shell\open\command"), "", &format!("{} \"%1\"", quote(exe)))
    }

    /// ProgID + `.ext` hookup + Capabilities and Applications entries for one extension.
    pub fn register_ext(&self, exe: &str, ext: &str) -> Result<(), String> {
        let id = progid_for(ext);
        self.write_progid(exe, ext)?;
        let dot = format!(".{ext}");
        if ext == "vzip" {
            self.set(&self.classes_path(&dot), "", PROGID_VZIP)?;
        }
        self.set(&self.classes_path(&format!(r"{dot}\OpenWithProgids")), &id, "")?;
        self.set(&self.software_path(r"VaultZip\Capabilities\FileAssociations"), &dot, &id)?;
        self.set(&self.classes_path(&format!(r"Applications\{EXE_NAME}\SupportedTypes")), &dot, "")
    }

    /// Remove exactly what `register_ext` added for `ext`.
    pub fn unregister_ext(&self, ext: &str) {
        let id = progid_for(ext);
        let dot = format!(".{ext}");
        let dot_path = self.classes_path(&dot);
        if ext == "vzip" && self.get(&dot_path, "").as_deref() == Some(PROGID_VZIP) {
            self.delete_value(&dot_path, "");
        }
        let owp = format!(r"{dot_path}\OpenWithProgids");
        self.delete_value(&owp, &id);
        self.delete_tree(&self.classes_path(&id));
        self.delete_value(&self.software_path(r"VaultZip\Capabilities\FileAssociations"), &dot);
        self.delete_value(&self.classes_path(&format!(r"Applications\{EXE_NAME}\SupportedTypes")), &dot);
        self.prune_chain(&[owp, dot_path]);
    }

    /// Per-app (not per-extension) keys: Applications\vaultzip.exe, Capabilities, RegisteredApplications.
    pub fn write_app_keys(&self, exe: &str) -> Result<(), String> {
        let app = self.classes_path(&format!(r"Applications\{EXE_NAME}"));
        self.set(&app, "FriendlyAppName", APP_NAME)?;
        self.set(&format!(r"{app}\DefaultIcon"), "", &format!("{},0", quote(exe)))?;
        self.set(&format!(r"{app}\shell\open"), "FriendlyAppName", APP_NAME)?;
        self.set(&format!(r"{app}\shell\open\command"), "", &format!("{} \"%1\"", quote(exe)))?;
        let cap = self.software_path(r"VaultZip\Capabilities");
        self.set(&cap, "ApplicationName", APP_NAME)?;
        self.set(&cap, "ApplicationDescription", "Fast, inspectable archives: open and create .vzip, zip, 7z, rar, tar and more.")?;
        self.set(&cap, "ApplicationIcon", &format!("{},0", quote(exe)))?;
        self.set(&self.software_path("RegisteredApplications"), APP_NAME, r"Software\VaultZip\Capabilities")
    }

    pub fn remove_app_keys(&self) {
        self.delete_tree(&self.classes_path(&format!(r"Applications\{EXE_NAME}")));
        self.delete_tree(&self.software_path("VaultZip"));
        self.delete_value(&self.software_path("RegisteredApplications"), APP_NAME);
        self.prune_if_empty(&self.software_path("RegisteredApplications"));
        self.prune_if_empty(&self.classes_path("Applications"));
    }

    pub fn ext_registered(&self, ext: &str) -> bool {
        let id = progid_for(ext);
        let dot = format!(".{ext}");
        self.value_exists(&self.classes_path(&format!(r"{dot}\OpenWithProgids")), &id)
            && self.key_exists(&self.classes_path(&id))
            && self.value_exists(&self.software_path(r"VaultZip\Capabilities\FileAssociations"), &dot)
    }

    // ---- classic menus ----

    fn write_menu(&self, root: &str, exe: &str, verbs: &[(&str, &str, &str)]) -> Result<(), String> {
        let icon = format!("{},0", quote(exe));
        self.set(root, "MUIVerb", APP_NAME)?;
        self.set(root, "Icon", &icon)?;
        self.set(root, "SubCommands", "")?;
        self.set(root, "MultiSelectModel", "Player")?;
        for (key, label, verb) in verbs {
            let v = format!(r"{root}\shell\{key}");
            self.set(&v, "MUIVerb", label)?;
            self.set(&v, "Icon", &icon)?;
            self.set(&format!(r"{v}\command"), "", &context_command(exe, verb))?;
        }
        Ok(())
    }

    pub fn menu_key_all(&self) -> String {
        self.classes_path(r"*\shell\VaultZip")
    }
    pub fn menu_key_dir(&self) -> String {
        self.classes_path(r"Directory\shell\VaultZip")
    }
    pub fn menu_key_ext(&self, ext: &str) -> String {
        self.classes_path(&format!(r"SystemFileAssociations\.{ext}\shell\VaultZip"))
    }

    pub fn write_generic_menus(&self, exe: &str) -> Result<(), String> {
        self.write_menu(&self.menu_key_all(), exe, ADD_VERBS)?;
        self.write_menu(&self.menu_key_dir(), exe, ADD_VERBS)
    }
    pub fn write_ext_menu(&self, exe: &str, ext: &str) -> Result<(), String> {
        self.write_menu(&self.menu_key_ext(ext), exe, ARCHIVE_VERBS)
    }
    pub fn remove_ext_menu(&self, ext: &str) {
        self.delete_tree(&self.menu_key_ext(ext));
        let sfa = self.classes_path(&format!(r"SystemFileAssociations\.{ext}"));
        self.prune_chain(&[format!(r"{sfa}\shell"), sfa, self.classes_path("SystemFileAssociations")]);
    }
    pub fn remove_generic_menus(&self) {
        self.delete_tree(&self.menu_key_all());
        self.delete_tree(&self.menu_key_dir());
        self.prune_chain(&[self.classes_path(r"*\shell"), self.classes_path("*"), self.classes_path(r"Directory\shell"), self.classes_path("Directory")]);
    }
    pub fn classic_menu_present(&self) -> bool {
        self.key_exists(&self.menu_key_all())
    }

    // ---- Apps & features ----

    pub fn write_uninstall_entry(&self, exe: &str, dir: &str, size_kb: u32) -> Result<(), String> {
        let p = self.uninstall_path();
        self.set(&p, "DisplayName", APP_NAME)?;
        self.set(&p, "DisplayIcon", exe)?;
        self.set(&p, "DisplayVersion", env!("CARGO_PKG_VERSION"))?;
        self.set(&p, "Publisher", APP_NAME)?;
        self.set(&p, "InstallLocation", dir)?;
        self.set(&p, "UninstallString", &format!("{} --uninstall", quote(exe)))?;
        self.set_dword(&p, "NoModify", 1)?;
        self.set_dword(&p, "NoRepair", 1)?;
        self.set_dword(&p, "EstimatedSize", size_kb)
    }

    // ---- everything at once ----

    /// Make the registry match: `exts` registered (when non-empty), menus per `classic`.
    pub fn apply(&self, exe: &str, exts: &[String], classic: bool) -> Result<(), String> {
        for ext in ARCHIVE_EXTS {
            if exts.iter().any(|e| e == ext) {
                self.register_ext(exe, ext)?;
            } else {
                self.unregister_ext(ext);
                self.remove_ext_menu(ext);
            }
        }
        if exts.is_empty() {
            self.remove_app_keys();
        } else {
            self.write_app_keys(exe)?;
        }
        if classic {
            self.write_generic_menus(exe)?;
            for ext in exts {
                self.write_ext_menu(exe, ext)?;
            }
        } else {
            self.remove_generic_menus();
            for ext in ARCHIVE_EXTS {
                self.remove_ext_menu(ext);
            }
        }
        Ok(())
    }

    /// Remove everything VaultZip wrote (all extensions, menus, app keys, uninstall entry).
    pub fn remove_all(&self) {
        for ext in ARCHIVE_EXTS {
            self.unregister_ext(ext);
            self.remove_ext_menu(ext);
        }
        self.remove_generic_menus();
        self.remove_app_keys();
        self.delete_tree(&self.uninstall_path());
    }

    #[cfg(test)]
    /// Delete a whole test base. Refuses anything that isn't under `Software\VaultZipTest`.
    pub fn delete_test_base(base: &str) {
        if base.starts_with(r"Software\VaultZipTest\") {
            let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(base);
            let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey(r"Software\VaultZipTest");
        }
    }
}
