# VaultZip

A fast, inspectable archive manager in Rust (Tauri 2 desktop app, WebView2 on Windows). This file is
the working guide for contributors and coding agents. User documentation lives in `README.md` and
`docs/`; the byte layout of `.vzip` is `crates/format/SPEC.md`.

**No password-cracking or password-recovery component, ever.** Passwords are only used to
create and open archives their owner made or was given.

## Workspace

| Crate | Package | Job |
|---|---|---|
| `crates/ui` | `vaultzip` (bin `vaultzip.exe`) | Tauri shell: commands, context verbs, single-instance batching, `inspect --json` CLI, telemetry relay. Frontend in `crates/ui/web` (plain HTML/CSS/JS, no build step). |
| `crates/engine` | `vaultzip-engine` | Multi-format engine: zip, 7z, rar, tar(.gz/.zst/.xz/.bz2), single gz/zst/xz/bz2, and .vzip through `vaultzip-format`. Legacy-format inspection. |
| `crates/format` | `vaultzip-format` | The `.vzip` container (see `crates/format/SPEC.md`), writer, reader, `inspect` and the shared `InspectReport` schema. Bin `vzip-inspect`. |
| `crates/codec` | `vaultzip-codec` | zstd / lz4 / store frames, zstd dictionaries, per-frame `tracing` output. |
| `crates/crypto` | `vaultzip-crypto` | Argon2id, AES-256-GCM, XChaCha20-Poly1305, BLAKE3. Nothing else touches crypto primitives. |
| `crates/io-pipeline` | `vaultzip-io-pipeline` | Bounded parallel chunk pipeline (ordered output), `Observer` trait, JSONL `Telemetry`. |
| `crates/os-integration` | `vaultzip-os-integration` | Install/uninstall, ProgIDs, Capabilities, RegisteredApplications, classic menus, sparse package, Default Apps, `SHChangeNotify`. |
| `crates/shell-ext` | `vaultzip-shell` (cdylib, shipped as `vaultzip-shell.dll`) | Windows 11 top-level menu: `IExplorerCommand` COM server. |
| `crates/build-support` | `vaultzip-build-support` | build.rs helpers: PNG to multi-size .ico, icon resource with a chosen ID. |
| `packaging/` | | Sparse MSIX (`AppxManifest.xml`), signing cert scripts, package build script. |

`#![deny(unsafe_code)]` in every crate except `ui`, `os-integration` and `shell-ext` (Win32/COM FFI).
Where unsafe is needed, keep each block small with a `// SAFETY:` comment.

## Build (Windows, MinGW toolchain, no MSVC)

Install the Rust GNU toolchain and a MinGW-w64 UCRT toolchain (for example WinLibs), and put its
`mingw64\bin` folder and `~/.cargo/bin` on `PATH` (see `docs/BUILDING.md`).

```bash
cargo build --release                      # target/release/vaultzip.exe (+ WebView2Loader.dll next to it)
cargo build --release -p vaultzip-shell    # target/release/vaultzip_shell.dll -> packaged as vaultzip-shell.dll
cargo test -p vaultzip-engine              # each crate has its own tests
```

- Toolchain `stable-x86_64-pc-windows-gnu` + WinLibs UCRT MinGW (gcc, windres, objdump).
- `link/libpthread.a` (static) beats the DLL import lib that unrar_sys's `-lpthread` would pick.
- `link/default-manifest.o` is empty: it replaces MinGW's so the app has exactly one manifest
  (ours, with Common Controls 6; without it the exe dies with 0xc0000139).
- The exe needs `WebView2Loader.dll` beside it.
- Icon: `crates/ui/icons/vaultzip.svg` -> `vaultzip.png` (resvg, `~/.cargo/bin/resvg.exe`) -> build.rs
  makes `icons/icon.ico` (16, 24, 32, 48, 64, 256) and links an RT_GROUP_ICON with **ID 1**
  (images 101..106). Tauri adds its own group 32512. `vaultzip.exe,0` and `vaultzip.exe,-1` both work.
- Release profile: fat LTO, 1 codegen unit, `panic = "abort"`.

### Working rules
- Keep changes to the crate or files the task is about. When several people or agents work at
  once, give each its own target dir so builds don't wait on each other (`export CARGO_TARGET_DIR=target/<name>`).
- Build and test only your crate: `cargo test -p <package>`, `cargo build -p <package>`.
- Public signatures are the contract between crates: add items freely, but don't rename or change
  existing ones without updating every caller.
- Tests must not touch real file associations, certificate stores or packages. Tests that need the registry use a throwaway key under
  `HKCU\Software\VaultZipTest` and delete it.
- No new paid services, no network calls at runtime.
- Finish with `cargo clippy -p <package>` clean of errors and every test passing.

## Errors shared across crates
Job errors are strings. Special values: `"PASSWORD_NEEDED"`, `"WRONG_PASSWORD"`, `"Cancelled"`.
Anything else is a sentence a person can act on ("Damaged: the data doesn't match its checksum").

## Shell integration contract

CLI (all in `vaultzip.exe`):
```
vaultzip.exe <archive>                                   open it in the window
vaultzip.exe context <verb> [--list <file>] <paths...>   right-click actions
vaultzip.exe inspect --json [--password <pw>] <archive>  print InspectReport JSON to stdout
vaultzip.exe install [--win11|--no-win11] [--no-classic] [--keep]  install from this folder without the window (--keep: same settings)
vaultzip.exe status                                      print the install state (JSON)
vaultzip.exe --uninstall                                 Apps & features entry
```
Verbs: `extract-here`, `extract-to-folder`, `extract-dialog`, `compress-vzip`, `compress-dialog`,
`inspect`, `test`, `open`. `--list <file>` names a UTF-8 file with one path per line (used when the
selection is too long for a command line; vaultzip.exe deletes it after reading).

Multi-select batching: the classic menu starts one process per selected item. The first process
for a verb owns the named pipe `\\.\pipe\VaultZip-<verb>-<session id>`, collects paths that later
processes send (each sends its paths and exits), and starts work once no new path has arrived for
150 ms (at most 1.5 s). The Windows 11 menu hands the whole selection to one process.

Windows 11 menu: `vaultzip-shell.dll`, CLSID `{B1D858B9-0E02-41F1-836A-A8130ADB3A2D}`, sparse
package identity `VaultZip.ShellMenu`, publisher `CN=VaultZip`, files `VaultZip.msix` + `VaultZip.cer`
next to the exe. Root title "VaultZip", icon `<install dir>\vaultzip.exe,-1`, flags `ECF_HASSUBCOMMANDS`.
Subcommands: Extract here, Extract to "<Folder>\", Extract files..., Inspect binary & telemetry,
Add to "<Name>.vzip", Add to archive...

Classic menu (Windows 10, and "Show more options" on 11): cascading `VaultZip` under
`HKCU\Software\Classes\*\shell`, `Directory\shell` and `SystemFileAssociations\.<ext>\shell`,
extract and inspect verbs first for archives.

Associations: ProgIDs `VaultZip.vzip` and `VaultZip.<ext>`, `.vzip` owned directly, others via
`OpenWithProgids`; `Software\VaultZip\Capabilities` + `Software\RegisteredApplications`;
"Set as default" opens `ms-settings:defaultapps?registeredAppUser=VaultZip`.

## UI
See `crates/ui/CONTRACT.md` (commands, events, `window.V`). Look: dark charcoal, green
`#107c10` with bright `#22c55e`, rounded panels, Segoe UI Variable. Writing: sentence case, plain
verbs, no ALL CAPS labels, no middle dots, no arrows in buttons, errors say what to do next.

## Release checklist
1. Workspace compiles cleanly with `vaultzip.exe`, `vaultzip-shell.dll`, and the multi-size .ico embedded as resource ID 1.
2. `vaultzip inspect --json <file.vzip>` dumps magic bytes, chunk offsets, compression ratios, BLAKE3 hashes and KDF metadata.
3. Right-clicking a .zip or .vzip on Windows 11 shows VaultZip with its green stacked-archive icon on the primary menu.
4. Multi-file selections batch into one operation without spawning several windows.
5. Settings > Integration shows live default-app status and deep-links to Windows Default Apps.
6. Uninstall removes the sparse package, all registry keys, COM registrations, and refreshes Explorer.
