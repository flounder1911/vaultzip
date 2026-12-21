//! Windows implementation: registry, sparse package, shortcuts, shell notifications.

use super::reg::Reg;
use super::win;
use super::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// %LOCALAPPDATA%\Programs\VaultZip
pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Programs").join("VaultZip")
}

fn start_menu_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs"))
}

fn running_exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.display().to_string().trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// Folder that has both VaultZip.msix and VaultZip.cer: the install dir, else the running exe's folder.
fn package_dir() -> Option<PathBuf> {
    let has = |d: &Path| d.join(PACKAGE_FILE).is_file() && d.join(CERT_FILE).is_file();
    let inst = install_dir();
    if has(&inst) {
        return Some(inst);
    }
    running_exe_dir().filter(|d| has(d))
}

/// Keep only known extensions, lower case, no dots, no duplicates, in `ARCHIVE_EXTS` order.
fn normalize_exts(exts: &[String]) -> Vec<String> {
    let wanted: Vec<String> = exts.iter().map(|e| e.trim().trim_start_matches('.').to_lowercase()).collect();
    ARCHIVE_EXTS.iter().filter(|e| wanted.iter().any(|w| w == *e)).map(|e| e.to_string()).collect()
}

/// Windows 11 starts at build 22000.
pub fn win11_supported() -> bool {
    win::windows_build() >= 22000
}

/// Is VaultZip.cer in LocalMachine\TrustedPeople? (`false` when the file or store can't be read.)
pub fn cert_trusted() -> bool {
    use winreg::RegKey;
    use winreg::enums::*;
    let Some(dir) = package_dir() else { return false };
    let Ok(thumb) = win::cert_thumbprint(&dir.join(CERT_FILE)) else { return false };
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(format!(r"SOFTWARE\Microsoft\SystemCertificates\TrustedPeople\Certificates\{thumb}"))
        .is_ok()
}

/// "File Explorer", "WinRAR", ... when the ProgID is a well-known one, else the friendly type
/// name, else the ProgID itself.
pub fn friendly_default_name(progid: &str, friendly_type: Option<&str>) -> String {
    let lower = progid.to_lowercase();
    if lower.starts_with("compressedfolder") {
        "File Explorer".into()
    } else if lower.starts_with("winrar") {
        "WinRAR".into()
    } else if lower.starts_with("7-zip") || lower.starts_with("7zfm") || lower.starts_with("7z.") {
        "7-Zip".into()
    } else if lower.starts_with("vaultzip") {
        APP_NAME.into()
    } else if lower.starts_with("peazip") {
        "PeaZip".into()
    } else if lower.starts_with("bandizip") {
        "Bandizip".into()
    } else {
        match friendly_type.map(str::trim) {
            Some(f) if !f.is_empty() && !f.starts_with('@') => f.to_string(),
            _ => progid.to_string(),
        }
    }
}

fn read_friendly_type(progid: &str) -> Option<String> {
    use winreg::RegKey;
    use winreg::enums::*;
    let k = RegKey::predef(HKEY_CLASSES_ROOT).open_subkey(progid).ok()?;
    k.get_value::<String, _>("FriendlyTypeName").ok().or_else(|| k.get_value::<String, _>("").ok())
}

fn query_defaults() -> Vec<(String, Option<String>, Option<String>)> {
    win::on_com_thread(Duration::from_secs(8), || {
        ARCHIVE_EXTS
            .iter()
            .map(|ext| {
                let progid = win::query_current_default(ext);
                let friendly = progid.as_deref().map(|p| friendly_default_name(p, read_friendly_type(p).as_deref()));
                (ext.to_string(), progid, friendly)
            })
            .collect()
    })
    .unwrap_or_default()
}

fn package_registered() -> bool {
    win::on_com_thread(Duration::from_secs(15), || matches!(win::find_package_full_name(), Ok(Some(_)))).unwrap_or(false)
}

fn registry_status(reg: &Reg) -> IntegrationStatus {
    let dir = install_dir();
    let extensions = ARCHIVE_EXTS
        .iter()
        .map(|e| ExtStatus { ext: e.to_string(), registered: reg.ext_registered(e), is_default: false, current_default: None })
        .collect();
    IntegrationStatus {
        installed: reg.key_exists(&reg.uninstall_path()),
        install_dir: dir.display().to_string(),
        running_from_install: running_exe_dir().is_some_and(|d| same_dir(&d, &dir)),
        version: reg.get(&reg.uninstall_path(), "DisplayVersion"),
        classic_menu: reg.classic_menu_present(),
        extensions,
        ..Default::default()
    }
}

/// Read the live state (registry, package manager, cert store, current defaults).
pub fn status() -> IntegrationStatus {
    let mut s = registry_status(&Reg::real());
    s.win11_supported = win11_supported();
    s.package_ready = package_dir().is_some();
    s.cert_trusted = cert_trusted();
    s.win11_menu = package_registered();
    for (ext, progid, friendly) in query_defaults() {
        if let Some(e) = s.extensions.iter_mut().find(|e| e.ext == ext) {
            e.is_default = progid.as_deref().is_some_and(|p| p.to_lowercase().starts_with("vaultzip."));
            e.current_default = friendly;
        }
    }
    s
}

fn old_name(path: &Path, n: u32) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(format!(".old-{n}"));
    PathBuf::from(s)
}

/// Move a (possibly running) file out of the way. Windows lets a running exe be renamed.
fn rename_aside(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    for n in 0..100 {
        let target = old_name(path, n);
        if !target.exists() {
            return std::fs::rename(path, &target).map_err(|e| format!("Couldn't replace {}: {e}", path.display()));
        }
    }
    Err(format!("Too many old copies of {} are still around.", path.display()))
}

/// Delete `*.old-*` leftovers from earlier updates. Call at startup; failures (still running) are ignored.
pub fn cleanup_old_files() {
    let Ok(rd) = std::fs::read_dir(install_dir()) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.contains(".old-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn copy_into(src: &Path, dst: &Path) -> Result<(), String> {
    rename_aside(dst)?;
    std::fs::copy(src, dst).map(|_| ()).map_err(|e| format!("Couldn't copy {} to {}: {e}", src.display(), dst.display()))
}

/// The exe the registry should point at.
fn installed_exe() -> PathBuf {
    let p = install_dir().join(EXE_NAME);
    if p.is_file() { p } else { std::env::current_exe().unwrap_or(p) }
}

/// Copy vaultzip.exe, WebView2Loader.dll, vaultzip-shell.dll, VaultZip.msix and VaultZip.cer from
/// the running exe's folder into `install_dir()` (works while an older copy is running), add the
/// Start menu shortcut and the Apps & features entry, then `apply(settings)`.
pub fn install(settings: &Settings) -> Result<IntegrationStatus, String> {
    let dir = install_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    cleanup_old_files();
    let src_dir = running_exe_dir().ok_or("Couldn't tell where VaultZip is running from.")?;
    let from_elsewhere = !same_dir(&src_dir, &dir);
    // Re-registering an unchanged menu package makes Windows wait minutes for Explorer to let go
    // of it, so refresh it only when the package file changes (or when repairing in place).
    let refresh_package = !from_elsewhere || !same_bytes(&src_dir.join(PACKAGE_FILE), &dir.join(PACKAGE_FILE));
    if from_elsewhere {
        for name in [EXE_NAME, "WebView2Loader.dll", SHELL_DLL, PACKAGE_FILE, CERT_FILE] {
            let src = src_dir.join(name);
            if src.is_file() {
                copy_into(&src, &dir.join(name))?;
            } else if name == EXE_NAME {
                return Err(format!("Couldn't find {name} next to the running app."));
            }
        }
    }
    let exe = dir.join(EXE_NAME);
    let size_kb = std::fs::read_dir(&dir)
        .map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum::<u64>() / 1024)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let reg = Reg::real();
    reg.write_uninstall_entry(&exe.display().to_string(), &dir.display().to_string(), size_kb)?;
    if let Some(menu) = start_menu_dir() {
        let lnk = menu.join("VaultZip.lnk");
        let (e, d) = (exe.clone(), dir.clone());
        // A missing shortcut isn't worth failing the install for.
        let _ = win::on_com_thread(Duration::from_secs(15), move || win::create_shortcut(&lnk, &e, &d));
    }
    apply_inner(settings, refresh_package)
}

/// Both files exist and hold the same bytes.
fn same_bytes(a: &Path, b: &Path) -> bool {
    match (std::fs::read(a), std::fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// Make the registry and the sparse package match `settings` (adds and removes), then notify Explorer.
pub fn apply(settings: &Settings) -> Result<IntegrationStatus, String> {
    apply_inner(settings, false)
}

fn apply_inner(settings: &Settings, refresh_package: bool) -> Result<IntegrationStatus, String> {
    let exe = installed_exe().display().to_string();
    let exts = normalize_exts(&settings.exts);
    let reg = Reg::real();
    let registry_result = reg.apply(&exe, &exts, settings.classic_menu);
    let package_result = if registry_result.is_ok() { apply_package(settings.win11_menu, refresh_package) } else { Ok(()) };
    win::notify_assoc_changed();
    registry_result?;
    package_result?;
    Ok(status())
}

/// Add or remove the Windows 11 sparse package. Quietly does nothing when it can't be added yet
/// (no package files, certificate not trusted, older Windows).
fn apply_package(want: bool, refresh: bool) -> Result<(), String> {
    if !want {
        return remove_package_if_present();
    }
    if !win11_supported() || !cert_trusted() {
        return Ok(());
    }
    let Some(pkg_dir) = package_dir() else { return Ok(()) };
    let msix = pkg_dir.join(PACKAGE_FILE);
    let external = install_dir();
    win::on_com_thread(Duration::from_secs(180), move || {
        if !refresh && matches!(win::find_package_full_name(), Ok(Some(_))) {
            return Ok(());
        }
        win::add_package(&msix, &external)
    })?
}

fn remove_package_if_present() -> Result<(), String> {
    win::on_com_thread(Duration::from_secs(120), || match win::find_package_full_name()? {
        Some(name) => win::remove_package(&name),
        None => Ok(()),
    })?
}

/// Remove the sparse package, every registry key and value VaultZip
/// wrote, the shortcut and the uninstall entry; notify Explorer; schedule the install folder for
/// deletion after this process exits. Returns the folder that will be removed.
pub fn uninstall() -> Result<String, String> {
    // The package may not exist (or Windows 10); neither stops the rest of the cleanup.
    let package_result = remove_package_if_present();
    let reg = Reg::real();
    reg.remove_all();
    if let Some(menu) = start_menu_dir() {
        let _ = std::fs::remove_file(menu.join("VaultZip.lnk"));
    }
    win::notify_assoc_changed();
    let dir = install_dir();
    schedule_dir_removal(&dir);
    package_result.map_err(|e| format!("VaultZip's files and settings were removed, but: {e}"))?;
    Ok(dir.display().to_string())
}

/// `cmd /c ping 127.0.0.1 -n 3 >nul & rmdir /s /q "<dir>"`, detached, after we exit.
fn schedule_dir_removal(dir: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    // Never run rmdir on anything that isn't our own folder.
    if !dir.ends_with(r"Programs\VaultZip") {
        return;
    }
    let _ = std::process::Command::new("cmd")
        .raw_arg(removal_command_line(dir))
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

fn removal_command_line(dir: &Path) -> String {
    format!("/c ping 127.0.0.1 -n 3 >nul & rmdir /s /q \"{}\"", dir.display())
}

/// Ask Windows (one UAC prompt) to add VaultZip.cer to LocalMachine\TrustedPeople so the signed
/// sparse package can be registered. Needed once per PC for the Windows 11 top-level menu.
pub fn trust_certificate() -> Result<(), String> {
    let dir = package_dir().ok_or("The menu package files (VaultZip.msix and VaultZip.cer) are missing, so the Windows 11 menu can't be turned on.")?;
    let cer = dir.join(CERT_FILE);
    win::elevated_add_trusted_people(&cer)?;
    if cert_trusted() {
        Ok(())
    } else {
        Err("Windows ran the certificate step but doesn't list the certificate as trusted yet.".into())
    }
}

/// Open Settings > Default apps on VaultZip's page (`ms-settings:defaultapps?registeredAppUser=VaultZip`),
/// falling back to `IApplicationAssociationRegistrationUI::LaunchAdvancedAssociationUI`.
pub fn open_default_apps() -> Result<(), String> {
    if win::shell_open("ms-settings:defaultapps?registeredAppUser=VaultZip") {
        return Ok(());
    }
    win::on_com_thread(Duration::from_secs(15), win::launch_advanced_association_ui)?
}

/// SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, null, null).
pub fn notify_assoc_changed() {
    win::notify_assoc_changed();
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
