//! vaultzip-shell.dll: the Windows 11 top-level "VaultZip" entry in File Explorer's right-click
//! menu, as an in-process COM server implementing IExplorerCommand, registered by the sparse
//! package in packaging/AppxManifest.xml.
//!
//! CLSID {B1D858B9-0E02-41F1-836A-A8130ADB3A2D}. Subcommands launch
//! `vaultzip.exe context <verb> <paths...>` once for the whole selection.
//!
//! This code runs inside File Explorer: nothing here may panic, hang or leak. Every entry point
//! returns an HRESULT, and clippy denies unwrap/expect/indexing outside tests.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic))]

pub mod logic;

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicUsize, Ordering};

use logic::{Item, Launch, VERBS, Verb};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, CloseHandle, E_FAIL, E_INVALIDARG, E_NOTIMPL, E_POINTER,
    HINSTANCE, HMODULE, S_FALSE, S_OK, TRUE,
};
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, GetCurrentProcessId, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    ECF_DEFAULT, ECF_HASSUBCOMMANDS, ECS_ENABLED, ECS_HIDDEN, IEnumExplorerCommand, IEnumExplorerCommand_Impl,
    IExplorerCommand, IExplorerCommand_Impl, IShellItem, IShellItemArray, SHStrDupW, SIGDN_FILESYSPATH,
};
use windows::core::{BOOL, GUID, HRESULT, Interface, PCWSTR, PWSTR, Ref, implement};

/// CLSID of the root command (matches packaging/AppxManifest.xml).
pub const CLSID_VAULTZIP_MENU: GUID = GUID::from_u128(0xB1D858B9_0E02_41F1_836A_A8130ADB3A2D);
const CANON_ROOT: GUID = GUID::from_u128(0x5E0C2D9A_7B31_4C8E_9A14_3F6B0D2E8A51);
const CANON_BASE: u128 = 0x5E0C2D9A_7B31_4C8E_9A14_3F6B0D2E8A60;

static MODULE: AtomicIsize = AtomicIsize::new(0);
static OBJECTS: AtomicU32 = AtomicU32::new(0);
static LOCKS: AtomicU32 = AtomicU32::new(0);
static DLL_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Runs `f`, turning a panic (possible only in unwinding builds) into E_FAIL.
fn guard<T>(f: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(_) => Err(E_FAIL.into()),
    }
}

fn guard_hr(f: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_FAIL)
}

// ---------------------------------------------------------------- DLL exports

/// # Safety
/// Called by the loader with the module handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(hinst: HINSTANCE, reason: u32, _reserved: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(hinst.0 as isize, Ordering::Release);
    }
    TRUE
}

/// # Safety
/// COM contract: `rclsid`, `riid` are valid GUID pointers (or null) and `ppv` is writable (or null).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    guard_hr(|| {
        if ppv.is_null() {
            return E_POINTER;
        }
        // SAFETY: ppv checked non-null above.
        unsafe { *ppv = std::ptr::null_mut() };
        if rclsid.is_null() || riid.is_null() {
            return E_INVALIDARG;
        }
        // SAFETY: both pointers checked non-null; COM callers pass valid GUIDs.
        let (clsid, iid) = unsafe { (*rclsid, riid) };
        if clsid != CLSID_VAULTZIP_MENU {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = Factory::new().into();
        // SAFETY: iid is a valid GUID pointer, ppv is writable.
        unsafe { factory.query(iid, ppv) }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::Acquire) == 0 && LOCKS.load(Ordering::Acquire) == 0 { S_OK } else { S_FALSE }
}

// ---------------------------------------------------------------- helpers

fn module_handle() -> HMODULE {
    HMODULE(MODULE.load(Ordering::Acquire) as *mut c_void)
}

/// Folder holding this DLL (and vaultzip.exe).
fn dll_dir() -> Option<&'static PathBuf> {
    DLL_DIR
        .get_or_init(|| {
            let mut buf = vec![0u16; 4096];
            // SAFETY: buf is a valid writable slice; the module handle is ours (or null = exe, harmless).
            let n = unsafe { GetModuleFileNameW(Some(module_handle()), &mut buf) } as usize;
            if n == 0 || n >= buf.len() {
                return None;
            }
            let path = PathBuf::from(String::from_utf16_lossy(buf.get(..n)?));
            path.parent().map(|p| p.to_path_buf())
        })
        .as_ref()
}

fn exe_path() -> Option<String> {
    Some(dll_dir()?.join("vaultzip.exe").to_string_lossy().into_owned())
}

fn dup_string(s: &str) -> windows::core::Result<PWSTR> {
    let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: wide is NUL-terminated and outlives the call; the result is CoTaskMem-allocated for Explorer to free.
    unsafe { SHStrDupW(PCWSTR(wide.as_ptr())) }
}

fn array_items(array: Option<&IShellItemArray>) -> Vec<Item> {
    let Some(array) = array else { return Vec::new() };
    // SAFETY: plain COM calls on a live interface.
    let count = unsafe { array.GetCount() }.unwrap_or(0);
    let mut items = Vec::new();
    for i in 0..count {
        // SAFETY: i < count.
        let Ok(item) = (unsafe { array.GetItemAt(i) }) else { continue };
        if let Some(it) = item_to_entry(&item) {
            items.push(it);
        }
    }
    items
}

fn item_to_entry(item: &IShellItem) -> Option<Item> {
    // SAFETY: GetDisplayName returns a CoTaskMem string that we copy and free.
    let path = unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s?
    };
    // A zip is a "folder" to the shell but also a stream; real folders are not streams.
    // SAFETY: plain COM call.
    let is_dir = unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM) }
        .map(|a| a.contains(SFGAO_FOLDER) && !a.contains(SFGAO_STREAM))
        .unwrap_or(false);
    Some(Item { path, is_dir })
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Start `command_line` (already quoted, starts with the exe path) without waiting.
fn spawn(exe: &str, command_line: &str, cwd: Option<&std::path::Path>) -> windows::core::Result<()> {
    let exe_w = to_wide(exe);
    let mut cmd_w = to_wide(command_line);
    let cwd_w = cwd.map(|c| to_wide(&c.to_string_lossy()));
    let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    // SAFETY: all buffers are NUL-terminated and live across the call; cmd_w is mutable as required.
    unsafe {
        CreateProcessW(
            PCWSTR(exe_w.as_ptr()),
            Some(PWSTR(cmd_w.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            match &cwd_w {
                Some(c) => PCWSTR(c.as_ptr()),
                None => PCWSTR::null(),
            },
            &si,
            &mut pi,
        )?;
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    Ok(())
}

fn write_list_file(paths: &[String]) -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir().join("VaultZip");
    std::fs::create_dir_all(&dir)?;
    // SAFETY: no arguments.
    let pid = unsafe { GetCurrentProcessId() };
    let tick = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let file = dir.join(format!("sel-{pid}-{tick}.txt"));
    std::fs::write(&file, paths.join("\n").as_bytes())?;
    Ok(file)
}

fn run_verb(verb: Verb, items: &[Item]) -> windows::core::Result<()> {
    if items.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    let exe = exe_path().ok_or(windows::core::Error::from(E_FAIL))?;
    let paths: Vec<String> = items.iter().map(|i| i.path.clone()).collect();
    let line = match logic::build_command_line(&exe, verb, &paths) {
        Launch::Inline(l) => l,
        Launch::NeedsList => {
            let file = write_list_file(&paths).map_err(|_| windows::core::Error::from(E_FAIL))?;
            logic::list_command_line(&exe, verb, &file.to_string_lossy())
        }
    };
    spawn(&exe, &line, dll_dir().map(|p| p.as_path()))
}

// ---------------------------------------------------------------- class factory

#[implement(IClassFactory)]
struct Factory;

impl Factory {
    fn new() -> Self {
        OBJECTS.fetch_add(1, Ordering::AcqRel);
        Factory
    }
}
impl Drop for Factory {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::AcqRel);
    }
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, punkouter: Ref<'_, windows::core::IUnknown>, riid: *const GUID, ppvobject: *mut *mut c_void) -> windows::core::Result<()> {
        guard(|| {
            if ppvobject.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: checked non-null.
            unsafe { *ppvobject = std::ptr::null_mut() };
            if riid.is_null() {
                return Err(E_INVALIDARG.into());
            }
            if punkouter.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let cmd: IExplorerCommand = RootCommand::new().into();
            // SAFETY: riid non-null, ppvobject writable.
            unsafe { cmd.query(riid, ppvobject) }.ok()
        })
    }

    fn LockServer(&self, flock: BOOL) -> windows::core::Result<()> {
        if flock.as_bool() {
            LOCKS.fetch_add(1, Ordering::AcqRel);
        } else {
            let _ = LOCKS.try_update(Ordering::AcqRel, Ordering::Acquire, |v| v.checked_sub(1));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- root command

#[implement(IExplorerCommand)]
struct RootCommand;

impl RootCommand {
    fn new() -> Self {
        OBJECTS.fetch_add(1, Ordering::AcqRel);
        RootCommand
    }
}
impl Drop for RootCommand {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::AcqRel);
    }
}

impl IExplorerCommand_Impl for RootCommand_Impl {
    fn GetTitle(&self, _items: Ref<'_, IShellItemArray>) -> windows::core::Result<PWSTR> {
        guard(|| dup_string("VaultZip"))
    }

    fn GetIcon(&self, _items: Ref<'_, IShellItemArray>) -> windows::core::Result<PWSTR> {
        guard(|| {
            let exe = exe_path().ok_or(windows::core::Error::from(E_FAIL))?;
            dup_string(&format!("{exe},-1"))
        })
    }

    fn GetToolTip(&self, _items: Ref<'_, IShellItemArray>) -> windows::core::Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> windows::core::Result<GUID> {
        Ok(CANON_ROOT)
    }

    fn GetState(&self, _items: Ref<'_, IShellItemArray>, _slow: BOOL) -> windows::core::Result<u32> {
        Ok(ECS_ENABLED.0 as u32)
    }

    fn Invoke(&self, _items: Ref<'_, IShellItemArray>, _bc: Ref<'_, windows::Win32::System::Com::IBindCtx>) -> windows::core::Result<()> {
        Ok(())
    }

    fn GetFlags(&self) -> windows::core::Result<u32> {
        Ok(ECF_HASSUBCOMMANDS.0 as u32)
    }

    fn EnumSubCommands(&self) -> windows::core::Result<IEnumExplorerCommand> {
        guard(|| {
            let commands: Vec<IExplorerCommand> = VERBS.iter().map(|&v| SubCommand::new(v).into()).collect();
            Ok(SubEnum::new(commands, 0).into())
        })
    }
}

// ---------------------------------------------------------------- subcommands

#[implement(IExplorerCommand)]
struct SubCommand {
    verb: Verb,
}

impl SubCommand {
    fn new(verb: Verb) -> Self {
        OBJECTS.fetch_add(1, Ordering::AcqRel);
        SubCommand { verb }
    }
}
impl Drop for SubCommand {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::AcqRel);
    }
}

impl IExplorerCommand_Impl for SubCommand_Impl {
    fn GetTitle(&self, items: Ref<'_, IShellItemArray>) -> windows::core::Result<PWSTR> {
        guard(|| {
            let items = array_items(items.as_ref());
            dup_string(&logic::title(self.verb, &items))
        })
    }

    fn GetIcon(&self, _items: Ref<'_, IShellItemArray>) -> windows::core::Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetToolTip(&self, _items: Ref<'_, IShellItemArray>) -> windows::core::Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> windows::core::Result<GUID> {
        let idx = VERBS.iter().position(|&v| v == self.verb).unwrap_or(0) as u128;
        Ok(GUID::from_u128(CANON_BASE + idx))
    }

    fn GetState(&self, items: Ref<'_, IShellItemArray>, _slow: BOOL) -> windows::core::Result<u32> {
        guard(|| {
            let items = array_items(items.as_ref());
            let state = if logic::verb_visible(self.verb, &items) { ECS_ENABLED } else { ECS_HIDDEN };
            Ok(state.0 as u32)
        })
    }

    fn Invoke(&self, items: Ref<'_, IShellItemArray>, _bc: Ref<'_, windows::Win32::System::Com::IBindCtx>) -> windows::core::Result<()> {
        guard(|| {
            let items = array_items(items.as_ref());
            run_verb(self.verb, &items)
        })
    }

    fn GetFlags(&self) -> windows::core::Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> windows::core::Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

// ---------------------------------------------------------------- enumerator

#[implement(IEnumExplorerCommand)]
struct SubEnum {
    commands: Vec<IExplorerCommand>,
    pos: AtomicUsize,
}

impl SubEnum {
    fn new(commands: Vec<IExplorerCommand>, pos: usize) -> Self {
        OBJECTS.fetch_add(1, Ordering::AcqRel);
        SubEnum { commands, pos: AtomicUsize::new(pos) }
    }
}
impl Drop for SubEnum {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::AcqRel);
    }
}

impl IEnumExplorerCommand_Impl for SubEnum_Impl {
    fn Next(&self, celt: u32, out: *mut Option<IExplorerCommand>, fetched: *mut u32) -> HRESULT {
        guard_hr(|| {
            if out.is_null() && celt > 0 {
                return E_POINTER;
            }
            let mut got = 0u32;
            while got < celt {
                let pos = self.pos.load(Ordering::Acquire);
                let Some(cmd) = self.commands.get(pos) else { break };
                // SAFETY: out points to at least celt slots (COM contract); slot `got` < celt.
                unsafe { out.add(got as usize).write(Some(cmd.clone())) };
                self.pos.store(pos + 1, Ordering::Release);
                got += 1;
            }
            if !fetched.is_null() {
                // SAFETY: non-null, caller-provided.
                unsafe { *fetched = got };
            }
            if got == celt { S_OK } else { S_FALSE }
        })
    }

    fn Skip(&self, celt: u32) -> windows::core::Result<()> {
        let end = self.commands.len();
        let pos = self.pos.load(Ordering::Acquire).saturating_add(celt as usize);
        if pos > end {
            self.pos.store(end, Ordering::Release);
            return Err(S_FALSE.into());
        }
        self.pos.store(pos, Ordering::Release);
        Ok(())
    }

    fn Reset(&self) -> windows::core::Result<()> {
        self.pos.store(0, Ordering::Release);
        Ok(())
    }

    fn Clone(&self) -> windows::core::Result<IEnumExplorerCommand> {
        Ok(SubEnum::new(self.commands.clone(), self.pos.load(Ordering::Acquire)).into())
    }
}
