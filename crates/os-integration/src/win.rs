//! Win32 / WinRT calls: COM threads, default-app queries, shortcuts, the sparse package,
//! certificate checks, elevation, shell notifications. Unsafe blocks are kept tiny.

use crate::{APP_NAME, PACKAGE_NAME};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
use windows::core::{HSTRING, Interface, PCWSTR, w};

/// Initialises COM on this thread (multithreaded) and undoes it on drop. If the thread already
/// has an apartment of another kind, that one is used and left alone.
pub struct ComGuard(bool);
impl ComGuard {
    pub fn new() -> ComGuard {
        // SAFETY: plain initialisation call; paired with CoUninitialize in Drop when it succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        ComGuard(hr.is_ok())
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx in `new` on this same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Run `f` on a fresh thread with COM initialised and wait at most `timeout` for it.
pub fn on_com_thread<T: Send + 'static>(timeout: Duration, f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("vaultzip-com".into())
        .spawn(move || {
            let _com = ComGuard::new();
            let _ = tx.send(f());
        })
        .map_err(|e| format!("Couldn't start a helper thread: {e}"))?;
    rx.recv_timeout(timeout).map_err(|_| "Windows took too long to answer.".to_string())
}

// ---- Windows build ----

pub fn windows_build() -> u32 {
    use winreg::RegKey;
    use winreg::enums::*;
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .ok()
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber").ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

// ---- default apps ----

/// The ProgID Windows would use today for `.ext`, if it will say.
pub fn query_current_default(ext: &str) -> Option<String> {
    // SAFETY: COM calls on a thread that initialised COM; the returned string is freed below.
    unsafe {
        let reg: IApplicationAssociationRegistration = CoCreateInstance(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER).ok()?;
        let q = HSTRING::from(format!(".{ext}"));
        let out = reg.QueryCurrentDefault(&q, AT_FILEEXTENSION, AL_EFFECTIVE).ok()?;
        let s = out.to_string().ok();
        CoTaskMemFree(Some(out.as_ptr() as *const _));
        s.filter(|s| !s.is_empty())
    }
}

pub fn launch_advanced_association_ui() -> Result<(), String> {
    // SAFETY: COM calls on a thread that initialised COM.
    unsafe {
        let ui: IApplicationAssociationRegistrationUI = CoCreateInstance(&ApplicationAssociationRegistrationUI, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Couldn't open Default apps: {}", e.message()))?;
        ui.LaunchAdvancedAssociationUI(&HSTRING::from(APP_NAME)).map_err(|e| format!("Couldn't open Default apps: {}", e.message()))
    }
}

pub fn shell_open(target: &str) -> bool {
    let t = HSTRING::from(target);
    // SAFETY: strings outlive the call; ShellExecuteW returns a pseudo handle, > 32 means success.
    let r = unsafe { ShellExecuteW(None, w!("open"), &t, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    (r.0 as isize) > 32
}

pub fn notify_assoc_changed() {
    // SAFETY: documented call; null items are required for SHCNE_ASSOCCHANGED.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

// ---- shortcut ----

pub fn create_shortcut(lnk: &Path, target: &Path, work_dir: &Path) -> Result<(), String> {
    if let Some(parent) = lnk.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let target_w = HSTRING::from(target.as_os_str());
    let dir_w = HSTRING::from(work_dir.as_os_str());
    let lnk_w = HSTRING::from(lnk.as_os_str());
    let err = |e: windows::core::Error| format!("Couldn't create the Start menu shortcut: {}", e.message());
    // SAFETY: COM calls on a thread that initialised COM; all interfaces are released on drop.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(err)?;
        link.SetPath(&target_w).map_err(err)?;
        link.SetWorkingDirectory(&dir_w).map_err(err)?;
        link.SetIconLocation(&target_w, 0).map_err(err)?;
        link.SetDescription(&HSTRING::from("VaultZip, the fast and inspectable archiver")).map_err(err)?;
        let file: IPersistFile = link.cast().map_err(err)?;
        file.Save(&lnk_w, true).map_err(err)
    }
}

// ---- certificate ----

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// DER bytes of a .cer file that is either DER or PEM.
pub fn cer_der(bytes: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok().filter(|t| t.contains("-----BEGIN"));
    match text {
        Some(t) => {
            let body: String = t.lines().filter(|l| !l.starts_with("-----")).collect();
            base64_decode(&body)
        }
        None => Some(bytes.to_vec()),
    }
}

/// Upper-case SHA-1 thumbprint of a certificate file.
pub fn cert_thumbprint(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let der = cer_der(&bytes).ok_or("The certificate file isn't valid.")?;
    // SAFETY: `der` outlives the context; the context is freed before returning.
    unsafe {
        let ctx = CertCreateCertificateContext(X509_ASN_ENCODING, &der);
        if ctx.is_null() {
            return Err("The certificate file isn't valid.".into());
        }
        let mut hash = [0u8; 20];
        let mut len = hash.len() as u32;
        let r = CertGetCertificateContextProperty(ctx, CERT_HASH_PROP_ID, Some(hash.as_mut_ptr() as *mut _), &mut len);
        let _ = CertFreeCertificateContext(Some(ctx));
        r.map_err(|_| "Couldn't read the certificate's thumbprint.".to_string())?;
        Ok(hash[..len as usize].iter().map(|b| format!("{b:02X}")).collect())
    }
}

/// Run `certutil -addstore TrustedPeople "<cer>"` elevated (one UAC prompt).
pub fn elevated_add_trusted_people(cer: &Path) -> Result<(), String> {
    let params = HSTRING::from(format!("-addstore TrustedPeople \"{}\"", cer.display()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: w!("certutil.exe"),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to live through the call.
    let launched = unsafe { ShellExecuteExW(&mut info) };
    if let Err(e) = launched {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Err("You said no to the Windows prompt, so the Windows 11 menu stays off.".into());
        }
        return Err(format!("Windows wouldn't start the certificate step: {}", e.message()));
    }
    let process = info.hProcess;
    if process.is_invalid() {
        return Err("Windows didn't report whether the certificate step finished.".into());
    }
    // SAFETY: `process` is a valid handle we own (SEE_MASK_NOCLOSEPROCESS); closed once below.
    let code = unsafe {
        let waited = WaitForSingleObject(process, 120_000);
        let mut code = 1u32;
        let ok = waited == WAIT_OBJECT_0 && GetExitCodeProcess(process, &mut code).is_ok();
        let _ = CloseHandle(process);
        if ok { Some(code) } else { None }
    };
    match code {
        Some(0) => Ok(()),
        Some(c) => Err(format!("Windows couldn't trust the VaultZip certificate (certutil stopped with code {c:#x}), so the Windows 11 menu stays off.")),
        None => Err("The certificate step took too long, so the Windows 11 menu stays off.".into()),
    }
}

// ---- sparse package ----

/// `file:///C:/Some%20Folder/x.msix`
pub fn file_uri(path: &Path) -> String {
    let s = path.display().to_string().replace('\\', "/");
    let s = s.strip_prefix("//?/").unwrap_or(&s);
    let mut out = String::from("file:///");
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A plain sentence for a deployment failure.
pub fn explain_package_error(code: i32, text: &str) -> String {
    let c = code as u32;
    match c {
        0x800B0109 | 0x800B010A | 0x800B0100 | 0x800B0101 | 0x800B0004 | 0x80073CFF | 0x800B0111 => {
            "Windows refused the menu package: its certificate isn't trusted on this PC yet.".to_string()
        }
        0x80073CFB => "Windows refused the menu package: a different version is already installed.".to_string(),
        0x80070005 => "Windows refused the menu package: access was denied.".to_string(),
        0x80073D02 | 0x80073CF9 => {
            "Windows couldn't install the menu package because Explorer or another program is using the old one. Sign out and back in, then try again.".to_string()
        }
        _ => {
            let t = text.trim();
            if t.is_empty() {
                format!("Windows couldn't set up the menu package (error {c:#010x}).")
            } else {
                format!("Windows couldn't set up the menu package: {t}")
            }
        }
    }
}

fn deployment_failure(e: &windows::core::Error) -> String {
    explain_package_error(e.code().0, &e.message())
}

/// Full name of the installed VaultZip menu package for this user, if any.
pub fn find_package_full_name() -> Result<Option<String>, String> {
    use windows::Management::Deployment::PackageManager;
    let pm = PackageManager::new().map_err(|e| deployment_failure(&e))?;
    let found = pm
        .FindPackagesByUserSecurityIdNamePublisher(&HSTRING::new(), &HSTRING::from(PACKAGE_NAME), &HSTRING::from("CN=VaultZip"))
        .map_err(|e| deployment_failure(&e))?;
    for p in found {
        if let Ok(id) = p.Id()
            && let Ok(name) = id.FullName()
        {
            return Ok(Some(name.to_string_lossy()));
        }
    }
    Ok(None)
}

/// Register the sparse package. Call on a COM thread.
pub fn add_package(msix: &Path, external_dir: &Path) -> Result<(), String> {
    use windows::Foundation::Uri;
    use windows::Management::Deployment::{AddPackageOptions, PackageManager};
    let fail = |e: windows::core::Error| deployment_failure(&e);
    let pm = PackageManager::new().map_err(fail)?;
    let package_uri = Uri::CreateUri(&HSTRING::from(file_uri(msix))).map_err(fail)?;
    let mut dir_uri = file_uri(external_dir);
    if !dir_uri.ends_with('/') {
        dir_uri.push('/');
    }
    let external_uri = Uri::CreateUri(&HSTRING::from(dir_uri)).map_err(fail)?;
    let options = AddPackageOptions::new().map_err(fail)?;
    options.SetExternalLocationUri(&external_uri).map_err(fail)?;
    let _ = options.SetForceUpdateFromAnyVersion(true);
    let op = pm.AddPackageByUriAsync(&package_uri, &options).map_err(fail)?;
    match op.join() {
        Ok(result) => {
            if let Ok(code) = result.ExtendedErrorCode()
                && code.0 != 0
            {
                let text = result.ErrorText().map(|t| t.to_string_lossy()).unwrap_or_default();
                return Err(explain_package_error(code.0, &text));
            }
            Ok(())
        }
        Err(e) => Err(fail(e)),
    }
}

/// Remove the sparse package by full name. Call on a COM thread.
pub fn remove_package(full_name: &str) -> Result<(), String> {
    use windows::Management::Deployment::PackageManager;
    let fail = |e: windows::core::Error| deployment_failure(&e);
    let pm = PackageManager::new().map_err(fail)?;
    let op = pm.RemovePackageAsync(&HSTRING::from(full_name)).map_err(fail)?;
    match op.join() {
        Ok(result) => {
            if let Ok(code) = result.ExtendedErrorCode()
                && code.0 != 0
            {
                let text = result.ErrorText().map(|t| t.to_string_lossy()).unwrap_or_default();
                return Err(explain_package_error(code.0, &text));
            }
            Ok(())
        }
        Err(e) => Err(fail(e)),
    }
}
