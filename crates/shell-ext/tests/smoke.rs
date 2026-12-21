//! Loads the built DLL like Explorer would and walks the COM objects with an empty selection.
#![cfg(windows)]

use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::Foundation::{FreeLibrary, S_FALSE, S_OK};
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::{IExplorerCommand, IShellItemArray};
use windows::core::{GUID, HRESULT, Interface, PCSTR, PCWSTR};

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnload = unsafe extern "system" fn() -> HRESULT;

fn dll_path() -> Option<PathBuf> {
    // Cargo's layout varies (build-dir may be split from the target dir), so walk up from the
    // test exe looking for the DLL next to it or in a `debug` / `release` folder.
    let exe = std::env::current_exe().ok()?;
    for dir in exe.ancestors().skip(1) {
        for sub in ["", "debug", "release"] {
            let p = dir.join(sub).join("vaultzip_shell.dll");
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

fn take(p: windows::core::PWSTR) -> String {
    // SAFETY: Explorer-style CoTaskMem string returned by the DLL.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

#[test]
fn loads_and_lists_commands() {
    let Some(path) = dll_path() else {
        eprintln!("vaultzip_shell.dll not built next to the test profile; run `cargo build -p vaultzip-shell` first");
        return;
    };
    let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: loading our own freshly built DLL; every COM object is dropped before FreeLibrary.
    unsafe {
        let module = LoadLibraryW(PCWSTR(wide.as_ptr())).expect("LoadLibraryW");
        let get = GetProcAddress(module, PCSTR(c"DllGetClassObject".as_ptr() as *const u8)).expect("DllGetClassObject export");
        let can = GetProcAddress(module, PCSTR(c"DllCanUnloadNow".as_ptr() as *const u8)).expect("DllCanUnloadNow export");
        let get: GetClassObject = std::mem::transmute(get);
        let can: CanUnload = std::mem::transmute(can);

        let clsid = GUID::from_u128(0xB1D858B9_0E02_41F1_836A_A8130ADB3A2D);
        // Wrong CLSID is refused.
        let mut raw: *mut c_void = std::ptr::null_mut();
        let bad = GUID::from_u128(1);
        assert!(get(&bad, &IClassFactory::IID, &mut raw).is_err());
        assert!(raw.is_null());

        let hr = get(&clsid, &IClassFactory::IID, &mut raw);
        assert_eq!(hr, S_OK);
        let factory = IClassFactory::from_raw(raw);
        let root: IExplorerCommand = factory.CreateInstance(None).expect("CreateInstance");

        let none: Option<&IShellItemArray> = None;
        assert_eq!(take(root.GetTitle(none).expect("title")), "VaultZip");
        let icon = take(root.GetIcon(none).expect("icon"));
        assert!(icon.ends_with("vaultzip.exe,-1"), "{icon}");
        assert_eq!(root.GetFlags().expect("flags"), 1); // ECF_HASSUBCOMMANDS
        assert_eq!(root.GetState(none, false).expect("state"), 0); // ECS_ENABLED
        root.Invoke(none, None).expect("root invoke is a no-op");

        let en = root.EnumSubCommands().expect("enum");
        let mut titles = Vec::new();
        let mut states = Vec::new();
        loop {
            let mut slot: [Option<IExplorerCommand>; 1] = [None];
            let mut fetched = 0u32;
            let hr = en.Next(&mut slot, Some(&mut fetched));
            if fetched == 0 {
                assert_eq!(hr, S_FALSE);
                break;
            }
            let cmd = slot[0].take().expect("cmd");
            titles.push(take(cmd.GetTitle(none).expect("sub title")));
            states.push(cmd.GetState(none, false).expect("sub state"));
            // Invoke with no selection must fail cleanly, not crash.
            assert!(cmd.Invoke(none, None).is_err());
        }
        assert_eq!(
            titles,
            [
                "Extract here",
                "Extract to folder",
                "Extract files...",
                "Inspect binary && telemetry",
                "Add to .vzip",
                "Add to archive..."
            ]
        );
        // Empty selection: archive verbs hidden (2), add verbs enabled (0).
        assert_eq!(states, [2, 2, 2, 2, 0, 0]);

        en.Reset().expect("reset");
        let cloned = en.Clone().expect("clone");
        drop(cloned);

        assert_eq!(can(), S_FALSE, "objects still alive");
        drop(en);
        drop(root);
        drop(factory);
        assert_eq!(can(), S_OK, "all objects released");
        FreeLibrary(module).expect("FreeLibrary");
    }
}
