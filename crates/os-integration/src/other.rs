//! macOS and Linux: there is no shell integration to manage here. The app's package (the .dmg,
//! .deb, .rpm or AppImage) declares the archive types it opens, and the system's own settings
//! choose the default app. Same API as the Windows module so the app builds everywhere.

use super::*;
use std::path::PathBuf;

const WINDOWS_ONLY: &str = "This setting is for Windows. On this system, pick VaultZip in your file manager's \"Open with\" menu to make it the default for a file type.";

/// The folder the running app lives in.
pub fn install_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default()
}

pub fn win11_supported() -> bool {
    false
}

pub fn cert_trusted() -> bool {
    false
}

pub fn status() -> IntegrationStatus {
    IntegrationStatus {
        installed: true,
        install_dir: install_dir().display().to_string(),
        running_from_install: true,
        version: Some(env!("CARGO_PKG_VERSION").to_string()),
        ..Default::default()
    }
}

pub fn cleanup_old_files() {}

pub fn install(_settings: &Settings) -> Result<IntegrationStatus, String> {
    Err(WINDOWS_ONLY.into())
}

pub fn apply(_settings: &Settings) -> Result<IntegrationStatus, String> {
    Err(WINDOWS_ONLY.into())
}

pub fn uninstall() -> Result<String, String> {
    Err("Remove VaultZip the way you installed it: drag it to the Trash on macOS, or use your package manager on Linux.".into())
}

pub fn trust_certificate() -> Result<(), String> {
    Err(WINDOWS_ONLY.into())
}

pub fn open_default_apps() -> Result<(), String> {
    Err(WINDOWS_ONLY.into())
}

pub fn notify_assoc_changed() {}
