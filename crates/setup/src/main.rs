//! VaultZip-Setup.exe: one file that installs VaultZip for the current Windows account.
//!
//! - Windows 10 and 11, x64 (and x64 emulation on Windows 11 on Arm). No admin rights: the app
//!   goes to `%LOCALAPPDATA%\Programs\VaultZip`.
//! - Carries the release files inside it (zstd, checksummed; see build.rs), unpacks them to a
//!   temporary folder and runs `vaultzip.exe install`, which does the real work (files, Start
//!   menu, Apps & features, file types, menus). The same code path as the app's own installer.
//! - Gets Microsoft Edge WebView2 Runtime when it's missing (Windows 11 always has it; most
//!   Windows 10 PCs do): Microsoft's bootstrapper, checked to be signed by Microsoft first.
//! - The Windows 11 top-level menu is a choice: it needs VaultZip's certificate trusted once,
//!   which Windows asks about with an admin prompt.
//!
//! Command line: `/S` (or `--silent`) installs without windows; add `--win11` / `--no-win11`.
//! Exit codes: 0 done, 1 failed, 1602 cancelled.

#![windows_subsystem = "windows"]

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, IDCANCEL, SendMessageW};
use windows::core::{HRESULT, PCWSTR};

const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ASFW_ANY: u32 = u32::MAX;
const WEBVIEW2_CLIENT: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
const WEBVIEW2_BOOTSTRAPPER: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const TITLE: &str = "VaultZip Setup";
const ID_INSTALL: i32 = 100;
const ID_OPEN: i32 = 101;
const EXIT_CANCELLED: i32 = 1602;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).map(|a| a.to_ascii_lowercase()).collect();
    let silent = args.iter().any(|a| matches!(a.as_str(), "/s" | "-s" | "/silent" | "--silent" | "/verysilent"));
    let win11 = if args.iter().any(|a| a == "--win11") {
        Some(true)
    } else if args.iter().any(|a| a == "--no-win11") {
        Some(false)
    } else {
        None
    };
    let temp = std::env::temp_dir().join(format!("VaultZip-Setup-{}", std::process::id()));
    let code = if silent { run_silent(&temp, win11) } else { run_ui(&temp) };
    let _ = std::fs::remove_dir_all(&temp);
    std::process::exit(code);
}

// ---------------------------------------------------------------------------------------------
// The two front ends

fn run_silent(temp: &Path, win11: Option<bool>) -> i32 {
    let res = prepare(temp).and_then(|st| {
        let plan = Plan {
            upgrade: st.installed,
            win11: st.win11_supported && win11.unwrap_or(st.installed && st.win11_menu),
            win11_now: st.win11_menu,
        };
        install(temp, &plan, &|_| {})
    });
    match res {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

fn run_ui(temp: &Path) -> i32 {
    let st = match prepare(temp) {
        Ok(st) => st,
        Err(e) => {
            message(Icon::Error, "VaultZip can't be installed", &e, &[]);
            return 1;
        }
    };
    let upgrade = st.installed;
    let mut content = if upgrade {
        "VaultZip is already installed for your Windows account. This updates it to version ".to_string()
            + env!("CARGO_PKG_VERSION")
            + " and keeps your settings."
    } else {
        "VaultZip installs for your Windows account, so no admin rights are needed.\n\n\
         It adds VaultZip to the Start menu and the right-click menu, and opens .vzip files. \
         Your current apps stay the default for .zip, .7z and .rar; you can change that in VaultZip's settings."
            .to_string()
    };
    if !webview2_present() {
        content.push_str(
            "\n\nSetup will also get Microsoft Edge WebView2 Runtime from Microsoft, which VaultZip needs to show its window. \
             This needs an internet connection.",
        );
    }
    let verify = st.win11_supported.then_some((
        "Add VaultZip to the main Windows 11 right-click menu (Windows asks once, as admin, to trust VaultZip's certificate)",
        if upgrade { st.win11_menu } else { true },
    ));
    let action = if upgrade { "Update" } else { "Install" };
    let (button, checked) = show(&Dialog {
        icon: Icon::App,
        instruction: if upgrade { "Update VaultZip" } else { "Install VaultZip" },
        content: &content,
        buttons: &[(ID_INSTALL, action)],
        common: TDCBF_CANCEL_BUTTON,
        verify,
        footer: Some(&format!("Installs to {}", st.install_dir)),
        callback: None,
    });
    if button != ID_INSTALL {
        return EXIT_CANCELLED;
    }
    let plan = Plan { upgrade, win11: st.win11_supported && checked, win11_now: st.win11_menu };

    // Do the work on another thread while a progress dialog shows what's happening.
    let shared = Arc::new(Progress { text: Mutex::new("Getting ready".into()), shown: Mutex::new(String::new()), done: AtomicBool::new(false) });
    let worker = {
        let shared = shared.clone();
        let temp = temp.to_path_buf();
        std::thread::spawn(move || {
            let res = install(&temp, &plan, &|t| *shared.text.lock().unwrap() = t.to_string());
            shared.done.store(true, Ordering::SeqCst);
            res
        })
    };
    show(&Dialog {
        icon: Icon::App,
        instruction: if upgrade { "Updating VaultZip" } else { "Installing VaultZip" },
        content: "Getting ready",
        buttons: &[],
        common: TDCBF_CANCEL_BUTTON,
        verify: None,
        footer: None,
        callback: Some(&shared),
    });
    let res = worker.join().unwrap_or_else(|_| Err("Setup stopped unexpectedly.".into()));

    match res {
        Ok(done) => {
            let mut text = String::new();
            if done.webview2_failed.is_some() || !webview2_present() {
                text.push_str(
                    "VaultZip needs Microsoft Edge WebView2 Runtime to show its window, and setup couldn't get it",
                );
                if let Some(e) = &done.webview2_failed {
                    text.push_str(&format!(" ({e})"));
                }
                text.push_str(". Install it from microsoft.com (search for \"WebView2 Runtime\"), then open VaultZip.\n\n");
            }
            text.push_str("Right-click a file or folder to use VaultZip, or find it in the Start menu.");
            if plan.win11 && !done.win11_on {
                text.push_str(
                    "\n\nThe main Windows 11 menu wasn't added (the certificate wasn't trusted). VaultZip is under \
                     \"Show more options\"; you can try again in VaultZip's Settings > Integration.",
                );
            }
            text.push_str("\n\nTo remove VaultZip, use Settings > Apps > Installed apps.");
            let (b, _) = show(&Dialog {
                icon: Icon::App,
                instruction: if upgrade { "VaultZip is updated" } else { "VaultZip is installed" },
                content: &text,
                buttons: &[(ID_OPEN, "Open VaultZip")],
                common: TDCBF_CLOSE_BUTTON,
                verify: None,
                footer: None,
                callback: None,
            });
            if b == ID_OPEN {
                let _ = Command::new(done.install_dir.join("vaultzip.exe")).current_dir(&done.install_dir).spawn();
            }
            0
        }
        Err(e) => {
            message(Icon::Error, "VaultZip wasn't installed", &e, &[]);
            1
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The steps

struct Status {
    installed: bool,
    install_dir: String,
    win11_supported: bool,
    win11_menu: bool,
}

#[derive(Clone, Copy)]
struct Plan {
    upgrade: bool,
    win11: bool,
    win11_now: bool,
}

struct Done {
    install_dir: PathBuf,
    win11_on: bool,
    webview2_failed: Option<String>,
}

/// Check Windows, unpack the payload, read the current install state.
fn prepare(temp: &Path) -> Result<Status, String> {
    let build = windows_build();
    if build != 0 && build < 10240 {
        return Err("VaultZip needs Windows 10 or Windows 11.".into());
    }
    unpack(temp)?;
    status(temp)
}

fn install(temp: &Path, plan: &Plan, progress: &dyn Fn(&str)) -> Result<Done, String> {
    let mut webview2_failed = None;
    if !webview2_present() {
        progress("Getting Microsoft Edge WebView2 Runtime from Microsoft. This can take a minute.");
        if let Err(e) = get_webview2(temp) {
            webview2_failed = Some(e);
        }
    }
    progress(if plan.win11 && !plan.win11_now {
        "Installing VaultZip. If Windows asks to trust VaultZip's certificate, choose Yes to get the Windows 11 menu."
    } else {
        "Installing VaultZip"
    });
    let mut args = vec!["install"];
    if plan.upgrade {
        args.push("--keep");
    }
    if plan.win11 {
        args.push("--win11");
    } else if plan.win11_now {
        args.push("--no-win11");
    }
    // Let the certificate prompt come to the front.
    // SAFETY: no pointers.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let out = Command::new(temp.join("vaultzip.exe"))
        .args(&args)
        .current_dir(temp)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Couldn't start the installer step: {e}"))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        let why = text
            .lines()
            .find(|l| l.starts_with("Install didn't finish"))
            .unwrap_or("The install step stopped without saying why.")
            .to_string();
        return Err(why);
    }
    progress("Checking the install");
    let st = status(temp)?;
    if !st.installed {
        return Err("The install step finished, but Windows doesn't list VaultZip as installed.".into());
    }
    Ok(Done { install_dir: PathBuf::from(st.install_dir), win11_on: st.win11_menu, webview2_failed })
}

/// Ask the unpacked vaultzip.exe for the install state (`vaultzip.exe status`, JSON).
fn status(temp: &Path) -> Result<Status, String> {
    let out = Command::new(temp.join("vaultzip.exe"))
        .arg("status")
        .current_dir(temp)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Couldn't start VaultZip from the setup files: {e}"))?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| "VaultZip from the setup files didn't start properly. The setup file may be damaged; download it again.".to_string())?;
    let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    Ok(Status {
        installed: flag("installed"),
        install_dir: v.get("installDir").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
        win11_supported: flag("win11Supported"),
        win11_menu: flag("win11Menu"),
    })
}

/// payload.bin: repeated [u16 name length][name][u64 size][u64 packed size][zstd frame].
fn unpack(dir: &Path) -> Result<(), String> {
    const DAMAGED: &str = "This setup file is damaged. Download it again.";
    if PAYLOAD.is_empty() {
        return Err("This setup file was built without VaultZip inside it.".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't make a temporary folder at {}: {e}", dir.display()))?;
    let mut pos = 0usize;
    let mut take = |n: usize| -> Result<&'static [u8], String> {
        let end = pos.checked_add(n).filter(|&e| e <= PAYLOAD.len()).ok_or(DAMAGED)?;
        let s = &PAYLOAD[pos..end];
        pos = end;
        Ok(s)
    };
    let mut names = Vec::new();
    while names.len() < 16 {
        let Ok(head) = take(2) else { break };
        let n = u16::from_le_bytes([head[0], head[1]]) as usize;
        let name = std::str::from_utf8(take(n)?).map_err(|_| DAMAGED)?.to_string();
        let size = u64::from_le_bytes(take(8)?.try_into().unwrap()) as usize;
        let packed = u64::from_le_bytes(take(8)?.try_into().unwrap()) as usize;
        let bytes = zstd::bulk::decompress(take(packed)?, size).map_err(|_| DAMAGED)?;
        if bytes.len() != size || name.is_empty() || name.contains(['/', '\\', ':']) {
            return Err(DAMAGED.into());
        }
        std::fs::write(dir.join(&name), bytes).map_err(|e| format!("Couldn't write {name} to {}: {e}", dir.display()))?;
        names.push(name);
    }
    if !names.iter().any(|n| n == "vaultzip.exe") {
        return Err(DAMAGED.into());
    }
    Ok(())
}

fn windows_build() -> u32 {
    use winreg::RegKey;
    use winreg::enums::HKEY_LOCAL_MACHINE;
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// Microsoft's documented check: a `pv` version under EdgeUpdate\Clients\{WebView2 client id}.
fn webview2_present() -> bool {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY};
    let path = format!(r"Software\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}");
    let good = |v: Result<String, std::io::Error>| v.map(|s| !s.is_empty() && s != "0.0.0.0").unwrap_or(false);
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    good(hklm.open_subkey_with_flags(&path, KEY_READ | KEY_WOW64_32KEY).and_then(|k| k.get_value("pv")))
        || good(hklm.open_subkey(&path).and_then(|k| k.get_value("pv")))
        || good(RegKey::predef(HKEY_CURRENT_USER).open_subkey(&path).and_then(|k| k.get_value("pv")))
}

fn get_webview2(dir: &Path) -> Result<(), String> {
    let exe = dir.join("MicrosoftEdgeWebview2Setup.exe");
    download(WEBVIEW2_BOOTSTRAPPER, &exe)?;
    signed_by_microsoft(&exe)?;
    let st = Command::new(&exe)
        .args(["/silent", "/install"])
        .status()
        .map_err(|e| format!("its installer wouldn't start: {e}"))?;
    if !st.success() && !webview2_present() {
        return Err(format!("its installer stopped with code {}", st.code().unwrap_or(-1)));
    }
    if webview2_present() { Ok(()) } else { Err("its installer finished but Windows doesn't list it".into()) }
}

fn download(url: &str, to: &Path) -> Result<(), String> {
    use windows::Win32::System::Com::Urlmon::URLDownloadToFileW;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    let url = wide(url);
    let path = wide(&to.display().to_string());
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        URLDownloadToFileW(None, PCWSTR(url.as_ptr()), PCWSTR(path.as_ptr()), 0, None)
    }
    .map_err(|e| format!("couldn't download it ({})", e.message().trim()))
}

/// Authenticode check: a valid signature, and the signer is Microsoft Corporation.
fn signed_by_microsoft(path: &Path) -> Result<(), String> {
    use windows::Win32::Security::Cryptography::CertGetNameStringW;
    use windows::Win32::Security::WinTrust::*;
    let p = wide(&path.display().to_string());
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(p.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let no_ui = HWND(-1isize as *mut c_void);
    // SAFETY: `data` points at `file`, which points at `p`; all live through both calls. The
    // provider data is only read between VERIFY and CLOSE, and each pointer is checked for null.
    let (rc, signer) = unsafe {
        let rc = WinVerifyTrust(no_ui, &mut action, &mut data as *mut _ as *mut c_void);
        let mut signer = String::new();
        if rc == 0 {
            let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
            if !prov.is_null() {
                let sgnr = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
                if !sgnr.is_null() && (*sgnr).csCertChain > 0 && !(*sgnr).pasCertChain.is_null() {
                    let cert = (*(*sgnr).pasCertChain).pCert;
                    if !cert.is_null() {
                        let mut buf = [0u16; 256];
                        let n = CertGetNameStringW(cert, 4 /* CERT_NAME_SIMPLE_DISPLAY_TYPE */, 0, None, Some(&mut buf));
                        signer = String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]);
                    }
                }
            }
        }
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(no_ui, &mut action, &mut data as *mut _ as *mut c_void);
        (rc, signer)
    };
    if rc != 0 {
        return Err(format!("the download's signature didn't check out (0x{:08X})", rc as u32));
    }
    if signer != "Microsoft Corporation" {
        return Err(format!("the download was signed by \"{signer}\", not Microsoft"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Task dialogs

#[derive(Clone, Copy)]
enum Icon {
    App,
    Error,
}

struct Progress {
    text: Mutex<String>,
    shown: Mutex<String>,
    done: AtomicBool,
}

struct Dialog<'a> {
    icon: Icon,
    instruction: &'a str,
    content: &'a str,
    buttons: &'a [(i32, &'a str)],
    common: TASKDIALOG_COMMON_BUTTON_FLAGS,
    verify: Option<(&'a str, bool)>,
    footer: Option<&'a str>,
    /// A progress dialog: marquee bar, content follows `Progress::text`, closes itself when done.
    callback: Option<&'a Arc<Progress>>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn message(icon: Icon, instruction: &str, content: &str, buttons: &[(i32, &str)]) -> i32 {
    show(&Dialog { icon, instruction, content, buttons, common: TDCBF_CLOSE_BUTTON, verify: None, footer: None, callback: None }).0
}

/// Returns (button id, verification box checked).
fn show(d: &Dialog) -> (i32, bool) {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    let title = wide(TITLE);
    let instruction = wide(d.instruction);
    let content = wide(d.content);
    let footer = d.footer.map(wide);
    let verify = d.verify.map(|(t, _)| wide(t));
    let texts: Vec<Vec<u16>> = d.buttons.iter().map(|(_, t)| wide(t)).collect();
    let buttons: Vec<TASKDIALOG_BUTTON> = d
        .buttons
        .iter()
        .zip(&texts)
        .map(|((id, _), t)| TASKDIALOG_BUTTON { nButtonID: *id, pszButtonText: PCWSTR(t.as_ptr()) })
        .collect();
    let mut flags = TDF_SIZE_TO_CONTENT;
    if d.callback.is_none() {
        flags |= TDF_ALLOW_DIALOG_CANCELLATION;
    }
    if d.verify.is_some_and(|(_, on)| on) {
        flags |= TDF_VERIFICATION_FLAG_CHECKED;
    }
    if d.callback.is_some() {
        flags |= TDF_SHOW_MARQUEE_PROGRESS_BAR | TDF_CALLBACK_TIMER;
    }
    let main_icon = match d.icon {
        Icon::App => PCWSTR(std::ptr::without_provenance(1)), // our icon resource, ID 1
        Icon::Error => TD_ERROR_ICON,
    };
    // SAFETY: plain module handle query.
    let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hInstance: windows::Win32::Foundation::HINSTANCE(hinstance.0),
        dwFlags: flags,
        dwCommonButtons: d.common,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: main_icon },
        pszMainInstruction: PCWSTR(instruction.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: if buttons.is_empty() { std::ptr::null() } else { buttons.as_ptr() },
        nDefaultButton: d.buttons.first().map(|b| b.0).unwrap_or(0),
        pszVerificationText: verify.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
        pszFooter: footer.as_ref().map(|f| PCWSTR(f.as_ptr())).unwrap_or(PCWSTR::null()),
        pfCallback: if d.callback.is_some() { Some(progress_callback) } else { None },
        lpCallbackData: d.callback.map(|p| Arc::as_ptr(p) as isize).unwrap_or(0),
        ..Default::default()
    };
    let mut button = 0i32;
    let mut checked = windows::core::BOOL(0);
    // SAFETY: every string and the button array live until TaskDialogIndirect returns; the
    // callback data is an Arc the caller keeps alive for the same time.
    let ok = unsafe { TaskDialogIndirect(&config, Some(&mut button), None, Some(&mut checked)) };
    if ok.is_err() {
        return (IDCANCEL.0, false);
    }
    (button, checked.as_bool())
}

unsafe extern "system" fn progress_callback(hwnd: HWND, msg: TASKDIALOG_NOTIFICATIONS, _w: WPARAM, _l: LPARAM, data: isize) -> HRESULT {
    // SAFETY: `data` is the Arc<Progress> pointer `show` passed; it outlives the dialog.
    let p = unsafe { &*(data as *const Progress) };
    let send = |m: TASKDIALOG_MESSAGES, w: usize, l: isize| {
        // SAFETY: messages to the task dialog's own window, from its own thread.
        unsafe { SendMessageW(hwnd, m.0 as u32, Some(WPARAM(w)), Some(LPARAM(l))) };
    };
    match msg {
        TDN_CREATED => {
            send(TDM_SET_PROGRESS_BAR_MARQUEE, 1, 30);
            send(TDM_ENABLE_BUTTON, IDCANCEL.0 as usize, 0);
        }
        TDN_TIMER => {
            let text = p.text.lock().unwrap().clone();
            let mut shown = p.shown.lock().unwrap();
            if *shown != text {
                let w = wide(&text);
                send(TDM_SET_ELEMENT_TEXT, TDE_CONTENT.0 as usize, w.as_ptr() as isize);
                *shown = text;
            }
            drop(shown);
            if p.done.load(Ordering::SeqCst) {
                send(TDM_ENABLE_BUTTON, IDCANCEL.0 as usize, 1);
                send(TDM_CLICK_BUTTON, IDCANCEL.0 as usize, 0);
            }
        }
        TDN_BUTTON_CLICKED if !p.done.load(Ordering::SeqCst) => return S_FALSE,
        _ => {}
    }
    S_OK
}
