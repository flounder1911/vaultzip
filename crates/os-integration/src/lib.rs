//! Windows integration for VaultZip, per user (HKCU) and without admin rights, except the one
//! optional step that trusts the package certificate.
//!
//! - ProgIDs `VaultZip.vzip` (owned) and `VaultZip.<ext>` with DefaultIcon `vaultzip.exe,0`.
//! - `.vzip` bound directly; other extensions only offered via `OpenWithProgids`.
//! - `Software\VaultZip\Capabilities\FileAssociations` + `Software\RegisteredApplications`.
//! - Classic cascading "VaultZip" menu (Windows 10, and "Show more options" on 11).
//! - Windows 11 top-level menu through the sparse package (vaultzip-shell.dll, IExplorerCommand).
//! - `SHChangeNotify(SHCNE_ASSOCCHANGED)` after every change.
//!
//! Windows does not let apps set themselves as default for an extension someone else owns:
//! `open_default_apps` sends the person to Settings to choose.

use serde::{Deserialize, Serialize};

#[cfg(windows)]
mod imp;
#[cfg(not(windows))]
#[path = "other.rs"]
mod imp;
#[cfg(windows)]
mod reg;
#[cfg(windows)]
mod win;

pub use imp::*;
#[cfg(windows)]
pub use reg::{ADD_VERBS, ARCHIVE_VERBS, context_command, friendly_type_name, progid_for, quote};
pub const APP_NAME: &str = "VaultZip";
pub const EXE_NAME: &str = "vaultzip.exe";
pub const SHELL_DLL: &str = "vaultzip-shell.dll";
pub const PACKAGE_FILE: &str = "VaultZip.msix";
pub const CERT_FILE: &str = "VaultZip.cer";
/// Package identity name in packaging/AppxManifest.xml.
pub const PACKAGE_NAME: &str = "VaultZip.ShellMenu";

/// Every extension VaultZip can open, without the dot.
pub const ARCHIVE_EXTS: &[&str] = &["vzip", "zip", "7z", "rar", "tar", "gz", "tgz", "zst", "tzst", "xz", "txz", "bz2", "tbz2"];
/// Turned on by a default install.
pub const DEFAULT_EXTS: &[&str] = &["vzip", "zip", "7z", "rar", "tar", "gz", "zst"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtStatus {
    /// Without the dot.
    pub ext: String,
    /// VaultZip is registered for it (ProgID + OpenWithProgids + Capabilities entry).
    pub registered: bool,
    /// VaultZip is the current default (IApplicationAssociationRegistration::QueryCurrentDefault).
    pub is_default: bool,
    /// Friendly name of the current default app, or its ProgID, when known.
    pub current_default: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationStatus {
    pub installed: bool,
    pub install_dir: String,
    /// The running exe is the installed copy.
    pub running_from_install: bool,
    pub version: Option<String>,
    pub classic_menu: bool,
    pub win11_menu: bool,
    /// Windows 11 (build 22000+), where the top-level menu exists.
    pub win11_supported: bool,
    /// VaultZip.msix and VaultZip.cer sit next to the exe (or in the install dir).
    pub package_ready: bool,
    /// The package certificate is in LocalMachine\TrustedPeople.
    pub cert_trusted: bool,
    pub extensions: Vec<ExtStatus>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Extensions to register, without the dot.
    pub exts: Vec<String>,
    pub classic_menu: bool,
    pub win11_menu: bool,
}
