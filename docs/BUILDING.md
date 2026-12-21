# Building VaultZip from source

VaultZip is a Cargo workspace. Library crates hold the archive engine and the `.vzip` format, and
`crates/ui` is a Tauri 2 desktop app that builds to `vaultzip.exe` on Windows. The front end in
`crates/ui/web` is plain HTML, CSS and JavaScript with no build step, so there is no Node.js and
nothing to install for it. The table of crates is under
[Project layout](../README.md#project-layout) in the README.

You need Rust 1.93 or later. The 2024 edition alone needs 1.85, but with the versions in
`Cargo.lock` the `sevenz-rust2` dependency of `vaultzip-engine` needs 1.93. CI and the release
workflow use the current stable toolchain, which is the safest choice. Commands run from the
repository root unless a section says otherwise, and paths are relative to it.

## Windows 10 and 11

Windows is the main platform. Builds use the GNU toolchain (`x86_64-pc-windows-gnu`) and a
MinGW-w64 toolchain. The build scripts call MinGW's `windres` and pass MinGW linker flags, so
Visual Studio and the MSVC build tools are not needed.

### One-time setup

**Rust with the GNU toolchain**

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup default stable-x86_64-pc-windows-gnu
```

The second line makes the GNU toolchain the default for the whole user account. To use it in
this folder only, run `rustup override set stable-x86_64-pc-windows-gnu` in the repository root
instead.

**A MinGW-w64 UCRT toolchain.** The build links with `gcc` and calls `windres` for the icon
(`crates/build-support/src/lib.rs`). WinLibs is one; `link/README.md` says that the
`libpthread.a` in `link/` was taken from its UCRT POSIX build. winget installs it with
`winget install BrechtSanders.WinLibs.POSIX.UCRT`. Its `mingw64\bin` folder has to be on PATH.
winget puts the package under `%LOCALAPPDATA%\Microsoft\WinGet\Packages`, so for the current
PowerShell window:

```powershell
$mingw = "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin"
$env:PATH = "$mingw;$env:PATH"
where.exe gcc windres
```

`where.exe` prints a path for each of the two tools. If it finds nothing, look for the
`mingw64\bin` folder inside the `BrechtSanders.WinLibs.POSIX.UCRT…` folder under
`%LOCALAPPDATA%\Microsoft\WinGet\Packages` and use that path.

### Build the app

```powershell
cargo build --release
```

This builds the `vaultzip` package (`crates/ui`) and the library crates it needs, and writes two
files to `target\release`:

| File | What it is |
|---|---|
| `vaultzip.exe` | The app, with the front end and the icon built in. Build again after a change in `crates/ui/web`. |
| `WebView2Loader.dll` | Has to stay next to `vaultzip.exe`, wherever you copy it. |

`cargo build --release --workspace` builds every crate at once. It adds `vaultzip_shell.dll`,
`vzip-inspect.exe` and `VaultZip-Setup.exe`. That last one has no payload, though (see
[Installer](#installer)), so build the installer with its script.

### Try the build

Run `target\release\vaultzip.exe`. Its window needs the Microsoft Edge WebView2 Runtime, which
Windows 11 always has and most Windows 10 PCs have. The installer gets the runtime from
Microsoft when it is missing; a build you run yourself needs it on the machine already.

Two command-line modes help when testing a build:

- `vaultzip.exe inspect --json <archive>` prints a report on an archive without opening the
  window.
- `vaultzip.exe install` installs from the build folder without opening the window, and
  `VaultZip-Setup.exe` runs the same command. It copies the files next to the exe to
  `%LOCALAPPDATA%\Programs\VaultZip`, adds the Start menu shortcut and the Apps & features
  entry, and registers the Explorer menus and file types. Its flags:
  - `--win11` also turns on the Windows 11 top-level menu. A plain `install` turns that menu off
    when it is on. The menu needs `VaultZip.msix` and `VaultZip.cer` next to the exe, and the
    first time it asks Windows to trust the certificate, which shows one administrator prompt.
  - `--no-classic` leaves out the classic menu.
  - `--keep` keeps the menus and file types of an existing install as they are.

`vaultzip.exe status` prints the install state as JSON, and `vaultzip.exe --uninstall` removes
VaultZip after you confirm. [CLI.md](CLI.md) has every command.

### Run the tests

Each crate has its own tests. Run one crate's tests with its package name, or all of them at
once:

```powershell
cargo test -p vaultzip-engine
cargo test --workspace
```

Two things to know:

- `cargo test -p vaultzip-os-integration` writes to the registry, only under
  `HKCU\Software\VaultZipTest`, and deletes that key afterwards.
- `cargo test -p vaultzip-shell` loads the built `vaultzip_shell.dll`. Build it first with
  `cargo build -p vaultzip-shell`. Without the DLL, the test prints a note and passes without
  checking anything.

[CONTRIBUTING.md](../CONTRIBUTING.md#tests-and-lints) says what to run before a pull request.

### Benchmark harness

`bench/` is a separate Cargo project, `vaultzip-bench`, with its own lockfile, so the workspace
commands above leave it out. It runs on Windows only and times `vaultzip.exe` against WinRAR and
the `tar.exe` that ships with Windows. Build it in its own folder:

```powershell
cd bench
cargo build --release     # bench\target\release\vaultzip-bench.exe
```

[`docs/BENCHMARKS.md`](BENCHMARKS.md) lists its commands and explains the method.

### Windows 11 top-level menu

The Windows 11 top-level menu lives in a DLL of its own, `vaultzip-shell.dll`. Windows loads it
only when it has package identity, which comes from a small signed package, `VaultZip.msix`.
Building the package needs the Windows SDK, for `makeappx.exe` and `signtool.exe`. Windows 10,
and "Show more options" on Windows 11, use registry entries instead and need none of this.

```powershell
cargo build --release -p vaultzip-shell   # target\release\vaultzip_shell.dll
.\packaging\build-package.ps1             # into target\release
```

If Windows PowerShell refuses the script because running scripts is disabled, allow it for that
one run: `powershell -ExecutionPolicy Bypass -File packaging\build-package.ps1`.

`packaging\build-package.ps1` looks for the newest Windows SDK under
`C:\Program Files (x86)\Windows Kits\10\bin`, packs `packaging\AppxManifest.xml` and
`packaging\Assets` into `VaultZip.msix`, signs it, and puts three files into `target\release`,
next to `vaultzip.exe`: `VaultZip.msix`, `VaultZip.cer` and a copy of the DLL named
`vaultzip-shell.dll`. Its own working files go to `packaging\out`. Run the script again after
rebuilding the DLL, so that copy stays current. `-DllPath` and `-OutDir` point the script at
other folders.

The package is signed with a self-signed certificate with the subject `CN=VaultZip`, the
publisher named in `AppxManifest.xml`. The first run creates it (`packaging\make-cert.ps1`) and
later runs reuse it; `-ForceCert` makes a new one. `VaultZip.pfx` and `cert-password.txt` stay
in `packaging\`. They are gitignored and should stay private. Nothing is added to a trusted store
at build time; the app asks before doing that, at install time.

The package holds only the manifest and the logos, so it needs rebuilding only when
`AppxManifest.xml` or the certificate changes. [`packaging/README.md`](../packaging/README.md)
has the details.

### Installer

`VaultZip-Setup.exe` is the one-file installer for Windows 10 and 11. It carries the release
files inside it and installs them for the current Windows account to
`%LOCALAPPDATA%\Programs\VaultZip`. `packaging/build-setup.sh` builds it from Git Bash:

```bash
bash packaging/build-setup.sh         # HEAD
bash packaging/build-setup.sh <ref>   # a commit hash, branch or tag
```

MinGW has to be on PATH in the Git Bash window as well. The script:

1. Resolves the ref to a commit and checks it out in a git worktree at `target/setup-src`. The
   worktree stays between runs, so builds stay incremental.
2. Builds `vaultzip` and `vaultzip-shell` from that commit into the shared `target\release`,
   with `--remap-path-prefix` so the source paths Rust keeps for panic messages read `/cargo/...`
   and `/vaultzip/...` instead of folders under your home folder.
3. Copies `vaultzip.exe`, `WebView2Loader.dll` and `vaultzip_shell.dll` (as
   `vaultzip-shell.dll`) into `target\setup-payload`, along with `VaultZip.msix` and
   `VaultZip.cer` when they are in `target\release`.
4. Builds `VaultZip-Setup.exe` with that payload and copies it to `dist\VaultZip-Setup.exe`.

The installer is built from a commit, so uncommitted changes in the working tree don't ship.
Commit them first, then pass the ref. Without `VaultZip.msix` and `VaultZip.cer` the script
prints a warning and the installer leaves out the Windows 11 menu.

`VaultZip-Setup.exe /S` (or `--silent`) installs without any dialogs of its own. A silent
install leaves the Windows 11 menu as it is, which means off on a PC without VaultZip. Add
`--win11` to turn it on or `--no-win11` to keep it off. The first `--win11` install still shows
the one Windows prompt for the certificate.

In short, from a clean checkout to the installer:

| Step | Command | Needs | Result |
|---|---|---|---|
| 1 | `cargo build --release` | Rust, MinGW | `target\release\vaultzip.exe` and `WebView2Loader.dll` |
| 2 | `cargo build --release -p vaultzip-shell` | Rust, MinGW | `target\release\vaultzip_shell.dll` |
| 3 | `.\packaging\build-package.ps1` | Windows SDK | `VaultZip.msix` and `VaultZip.cer` in `target\release` |
| 4 | `bash packaging/build-setup.sh` | Git Bash, MinGW | `dist\VaultZip-Setup.exe` |

Step 1 is only for running the app yourself. The setup script builds the app again from the
commit.

### The `link/` folder

`link/` at the repository root holds two files that the Windows build needs. Don't remove or
rename them.

**`link/libpthread.a`.** `vaultzip-engine` depends on the `unrar` crate, and its C++ part
(`unrar_sys`) asks the linker for `-lpthread`. With MinGW that picks the DLL import library, and
the link then sees the pthread symbols twice. `crates/engine/build.rs` puts `link/` on the
library search path, so the static `libpthread.a` there is found first.

**`link/default-manifest.o`.** This file is empty. The app has to end up with exactly one
application manifest, and VaultZip has its own: it turns on Common Controls version 6, long
paths and per-monitor DPI awareness. `tauri-build` embeds it (`crates/ui/build.rs`). MinGW's gcc
links its own `default-manifest.o` into every exe, and two manifests make the link fail.
`crates/ui/build.rs` and `crates/setup/build.rs` pass `-B` with the `link/` folder, so gcc finds
the empty stand-in first.

## macOS and Linux

On macOS and Linux VaultZip is a regular Tauri 2 app. The archive engine and the window work
there. The File Explorer integration does not exist, and `vaultzip-shell` (`crates/shell-ext`)
and `vaultzip-setup` (`crates/setup`) are Windows-only crates without stubs, so
`cargo build --workspace` and `cargo test --workspace` fail there. Build the app package instead:

```bash
cargo build --release -p vaultzip     # target/release/vaultzip, the program on its own
```

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) runs the tests of the portable crates
on Linux and macOS for every push to `main` and every pull request:

```bash
cargo test --release -p vaultzip-engine -p vaultzip-format -p vaultzip-codec \
  -p vaultzip-crypto -p vaultzip-io-pipeline -p vaultzip-pinflate
```

To build the installers, as [`.github/workflows/release.yml`](../.github/workflows/release.yml)
does:

1. Install the Tauri 2 prerequisites.
   - macOS: the Xcode command line tools, with `xcode-select --install`.
   - Debian or Ubuntu:
     `sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev patchelf rpm`
     (`rpm` is for the `.rpm` bundle.)
   - Other systems: the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) page.
2. Install the Tauri command-line interface:
   `cargo install tauri-cli --version "^2" --locked`
3. From `crates/ui`, generate the icon set once and build the bundles. The icon files this adds
   are not kept in the repository, so run it once per checkout and again when `vaultzip.png`
   changes.

   ```bash
   cd crates/ui
   cargo tauri icon icons/vaultzip.png
   # macOS, universal. Needs `rustup target add aarch64-apple-darwin x86_64-apple-darwin`.
   cargo tauri build --ci --config ../../packaging/tauri-bundle.json --bundles app,dmg \
     --target universal-apple-darwin
   # Linux
   cargo tauri build --ci --config ../../packaging/tauri-bundle.json --bundles deb,rpm,appimage
   ```

   Leave out `--target` to build for the Mac you are on.

Bundling is switched off in `crates/ui/tauri.conf.json` (`bundle.active` is `false`), so the
bundles need the extra config in `packaging/tauri-bundle.json`. That file also holds the file
associations of the package and signs the macOS app ad hoc (`signingIdentity` is `-`); the app is
not notarized. The bundles go under the workspace `target/` folder, into `release/bundle`, and
the end of the build output lists their paths.

`release.yml` runs these steps when a GitHub release is published: Linux x64 `.deb`, `.rpm` and
`.AppImage` on `ubuntu-22.04`, and a universal macOS `.dmg` on `macos-14`. It attaches them to
the release. Started by hand from the Actions tab, it offers the same files as artifacts.

## Troubleshooting

**Cargo says a package `cannot be built because it requires rustc 1.93 or newer`.**
The toolchain is too old. Run `rustup update`, or install a current stable toolchain, and build
again.

**The build stops with `can't run windres (MinGW bin must be on PATH)`.**
The build scripts turn the icon into a Windows resource with MinGW's `windres`
(`crates/build-support/src/lib.rs`), and it isn't on PATH. Install a MinGW-w64 toolchain, put
its `mingw64\bin` folder on PATH, open a new terminal and check with `where.exe gcc windres`.

**The linker sees the pthread symbols twice.**
`link/libpthread.a` is missing from the checkout, so `-lpthread` picks MinGW's DLL import
library. Restore the `link/` folder and build again.

**`vaultzip.exe` exits at once with `0xc0000139`, or the link fails over a manifest.**
The app has to end up with exactly one manifest, VaultZip's own, and without it the exe dies
with `0xc0000139`. Check that `link/default-manifest.o` is in the checkout and that
`crates/ui/build.rs` still passes `-B` with the `link/` folder, then build again.

**On macOS or Linux, `cargo build --workspace` or `cargo test --workspace` stops in
`vaultzip-shell` or `vaultzip-setup`.**
Those two crates are Windows-only. Build and test single packages with `-p`, as described under
[macOS and Linux](#macos-and-linux).

**`DLL not found` from `build-package.ps1`.**
`vaultzip_shell.dll` isn't in `target\release` yet. Run `cargo build --release -p vaultzip-shell`
first, or pass `-DllPath`.

**`makeappx.exe / signtool.exe not found` from `build-package.ps1`.**
Install the Windows SDK. Only this step needs it.

**`warning: no VaultZip.msix, setup will have no Windows 11 menu` from `build-setup.sh`.**
`VaultZip.msix` or `VaultZip.cer` isn't in `target\release`. Run
`packaging\build-package.ps1` first, then the setup script again.

**`VaultZip-Setup.exe` says "This setup file was built without VaultZip inside it."**
It was built by plain `cargo`, for example `cargo build --release --workspace`, which leaves out
the payload. Build it with `bash packaging/build-setup.sh`.
