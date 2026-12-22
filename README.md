# VaultZip

A fast, inspectable archive manager for Windows, macOS and Linux, written in Rust.

[![Release](https://img.shields.io/github/v/release/flounder1911/vaultzip)](https://github.com/flounder1911/vaultzip/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-22c55e)](LICENSE)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%2010%2F11%20%7C%20macOS%20%7C%20Linux-22c55e)](#download-and-install)

VaultZip opens zip, 7z, RAR and tar archives, creates the common ones, and shows you what is inside before you extract anything: where the space went, which files are damaged, and whether something in the archive is disguised or tries to write outside its folder. It also has its own format, `.vzip`, made to pack and unpack on every core and to encrypt with hidden file names.

It is for people who handle archives often: developers unpacking builds and datasets, anyone who receives archives from others and wants to check them first, and anyone who wants the same jobs in a script. Windows 10 and 11 also get File Explorer menus and file types. On macOS and Linux the archive engine and the window work the same way.

![VaultZip](docs/images/screenshot.png)

## Free to use and change

VaultZip is open source under the [MIT License](LICENSE). You can use it, copy it, change it, share it and sell it, at home, at school or at work, and you don't have to ask. Edit it by hand or with any AI tool, take only the parts you need, or turn it into something else.

- **Make it yours.** Fork the repository, or download the code and start editing. [docs/BUILDING.md](docs/BUILDING.md) covers building it.
- **Edit it with AI.** Open the folder in your AI coding tool and say what you want changed. [AGENTS.md](AGENTS.md) and [CLAUDE.md](CLAUDE.md) tell the tool how the project works.
- **What the license asks.** Keep the copyright and license text from [LICENSE](LICENSE) with copies of the code. It comes without a warranty.
- **One limit from outside.** RAR archives are opened with UnRAR, which has its own license: it is free to use, but not for making a RAR-compatible archiver. [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) has the details.

## Highlights

- **Every core, where the format allows it.** `.vzip` archives are packed, unpacked and tested through a parallel pipeline that keeps memory bounded and writes results in order. Zip extraction and testing run one thread per file, largest first, and a large Deflate entry is decoded on all cores at once. Zip creation compresses many files at once, and 7z decodes its independent blocks in parallel. xz decodes on all cores. RAR and gzip, bzip2, zstd and plain tar streams are single streams, so they run in order.
- **`.vzip`, a format made for this.** Each file is split into independent frames, 4 MiB by default, of Zstandard, LZ4 or stored data. Every frame and every file carries a BLAKE3 hash, and `inspect` can account for every byte of the file. An archive with many small files gets a trained Zstandard dictionary, and files that are already compressed, such as photos, videos and archives, are stored as they are. The byte layout is in [`crates/format/SPEC.md`](crates/format/SPEC.md).
- **Encryption that is verified on read.** A password-protected `.vzip` derives its keys with Argon2id and seals every frame and the index with AES-256-GCM or XChaCha20-Poly1305, so a changed byte is noticed. File names can be hidden. A wrong password is rejected from the header alone, before any data is read. Zip and 7z archives you create with a password use AES-256. There is no password recovery, by design.
- **Inspection and analysis.**
  - The *inspector* (Ctrl+I) works on every format VaultZip reads. Its *Binary map* tab lays the file out by region (magic, header, data, index, trailer, padding, unexplained bytes) and draws each chunk sized by its packed bytes and colored by how much it saved. *Chunks* lists up to 100,000 frames or entries with offset, sizes, codec, level and hash. *Header* shows the magic bytes, the size totals, overhead, the encryption parameters and each header field with its byte offset. *Telemetry* follows a running job with throughput, busy threads and chunk latency.
  - *X-ray* draws a treemap colored by compression or by file type, next to file types, where the space went, the largest files and a timeline.
  - *Health* gives a verdict with findings such as paths that try to leave the folder or programs disguised as documents, runs a check for damage, and shows a SHA-256 fingerprint you can compare with a published hash.
- **In the right-click menu.** Windows 11 gets a top-level VaultZip entry with its icon: *Extract here*, *Extract to "<Folder>"*, *Extract files...*, *Inspect binary & telemetry* and *Add to "<Name>.vzip"*. Windows 10, and *Show more options* on Windows 11, get a cascading VaultZip menu that adds *Test for damage* and *Open in VaultZip*. Select many files or folders at once and they still run as one job in one window. In Settings, VaultZip shows for each file type whether it is registered and whether it is the default, and opens the Windows Default apps page.
- **Careful extraction.** Nothing is written outside the destination folder. Paths with `..` or a drive letter are skipped, symbolic links are never created, and an existing file is replaced only once the new copy is complete. On Windows, when an archive carries the mark that says it was downloaded from the internet, the extracted files that can run code keep that mark, so Windows still warns before opening them.
- **No network.** The app makes no network connections. Telemetry is a local log of each job, one JSON line per record: job start and end, per-chunk timing, throughput and key derivation time. You can view it, filter it and save it yourself. It is never uploaded.

### Formats

| Format | Opens, extracts and tests | Creates | Password |
|---|---|---|---|
| `.vzip` | Yes | Yes | Yes, with hidden file names |
| `.zip`, also `.jar`, `.apk` and self-extracting `.exe` | Yes | Yes | Yes |
| `.7z` | Yes | Yes | Yes |
| `.rar` | Yes | No | Yes |
| `.tar` | Yes | No | No |
| `.tar.gz`, `.tgz` | Yes | Yes | No |
| `.tar.zst`, `.tzst` | Yes | Yes | No |
| `.tar.xz`, `.txz` | Yes | No | No |
| `.tar.bz2`, `.tbz2` | Yes | No | No |
| `.gz`, `.zst`, `.xz`, `.bz2` (one compressed file) | Yes | No | No |

- *Test* reads every file and checks it against the archive's checksums, without writing anything.
- *Password* means encrypted archives open with their password: zip with WinZip AES or the older ZipCrypto (the inspector warns about ZipCrypto), 7z and RAR. Zip and 7z archives you create with a password use AES-256.
- RAR is read-only, because only RARLAB's tools can create RAR archives.
- Zip entries packed with Deflate, Deflate64, BZip2, LZMA, XZ or Zstandard are read.
- An existing zip can be edited in the window: add files to it or delete entries. Nothing else is recompressed.

## Download and install

The files are on the [releases page](https://github.com/flounder1911/vaultzip/releases).

| File | For | Notes |
|---|---|---|
| `VaultZip-Setup.exe` | Windows 10 and 11, x64 | Installs for the current Windows account in `%LOCALAPPDATA%\Programs\VaultZip`. No admin rights needed. Also runs on Windows 11 on Arm through x64 emulation. |
| `.dmg` | macOS, Apple Silicon and Intel | |
| `.deb` | Linux x64 (Debian, Ubuntu) | |
| `.rpm` | Linux x64 (Fedora, RHEL, openSUSE) | |
| `.AppImage` | Linux x64 | Runs without installing. |

- **Windows SmartScreen.** The installer is not code-signed, so Windows may show "Windows protected your PC". Click **More info**, then **Run anyway**.
- **macOS Gatekeeper.** The app is not signed with an Apple Developer certificate, so Gatekeeper stops it the first time. Right-click `VaultZip.app` and choose **Open**. On macOS 15 and later, if **Open** is not offered there, open **System Settings**, go to **Privacy & Security** and click **Open Anyway**.
- **WebView2.** The window needs the Microsoft Edge WebView2 Runtime. Windows 11 always has it. When a Windows 10 PC doesn't, the installer downloads Microsoft's bootstrapper, after checking that it is signed by Microsoft.
- **Windows 11 menu.** Setup can add VaultZip to the main right-click menu of Windows 11. That step needs VaultZip's menu certificate to be trusted once, which Windows asks for as administrator. You can turn the menu on or off later in Settings.
- **Silent install.** `VaultZip-Setup.exe /S` installs without any dialogs. Add `--win11` or `--no-win11` to decide the Windows 11 menu. The exit code is 0 when done, 1 when it failed and 1602 when it was cancelled.

The file manager menus and the file type registration are Windows only. On macOS and Linux, use the system's *Open with* menu to pick VaultZip for a file type.

## Speed

Measured on one laptop (Intel Core i7, 8 cores and 16 threads, NVMe SSD, Windows 11) against
WinRAR 7.30 and the `tar` built into Windows, on four sets of public software of up to 66,074 files
and 1.4 GB. Medians of 5 runs, 3 for creating.

| Job | VaultZip compared with WinRAR |
|---|---|
| Extract a zip | **3.7x to 6.3x faster** |
| Test a zip (check every file) | **6.9x to 13x faster** |
| Create a zip | **8.8x to 9.7x faster** with many files, about even with a few large files, 1.5x slower for one huge file |
| CPU time while extracting | 1.2x to 1.6x less with many files, about the same with big files |
| Memory while extracting | more: 46 to 302 MB private, against WinRAR's 8.5 MB |
| Memory with the window open | more: 146 MB private against 8 MB, because the window runs in WebView2 |

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/extract-time-dark.svg">
  <img alt="Bar chart of seconds to extract each zip. VaultZip is 3.7 to 6.3 times faster than WinRAR: source code 3.86 s against 14.4 s, toolchain with docs 7.54 s against 30.2 s, large binaries 0.51 s against 3.23 s, one big file 0.57 s against 3.49 s." src="docs/bench/extract-time.svg">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/test-time-dark.svg">
  <img alt="Bar chart of seconds to test each zip. VaultZip is 6.9 to 13 times faster than WinRAR: source code 0.14 s against 1.87 s, toolchain with docs 0.46 s against 5.72 s, large binaries 0.41 s against 2.88 s, one big file 0.43 s against 3.21 s." src="docs/bench/test-time.svg">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/create-time-dark.svg">
  <img alt="Bar chart of seconds to create each zip. VaultZip is 9.7 times faster than WinRAR on source code (1.44 s against 13.9 s) and 8.8 times on the toolchain with docs (6.12 s against 53.8 s), about even on large binaries (6.19 s against 6.57 s), and 1.5 times slower on one big file (10.7 s against 7.20 s)." src="docs/bench/create-time.svg">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/cpu-time-dark.svg">
  <img alt="Bar chart of CPU seconds used while extracting. VaultZip uses 1.6 times less CPU time than WinRAR on source code (9.03 s against 14.1 s), 1.2 times less on the toolchain with docs (23.8 s against 29.3 s), and about the same on large binaries and one big file." src="docs/bench/cpu-time.svg">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench/peak-private-dark.svg">
  <img alt="Bar chart of peak private memory while extracting. VaultZip uses more than WinRAR: 46 MB against 8.5 MB on source code, and 239 to 302 MB against 8.5 MB on the larger sets." src="docs/bench/peak-private.svg">
</picture>

In short: VaultZip finishes sooner because it works on many files, and on one big Deflate stream,
with every core at once, and on archives with many files it also does less total work than WinRAR.
It pays for that with more memory while a job runs, and its window, drawn by WebView2, uses far
more memory than WinRAR's. One huge file is compressed on a single core, which is why WinRAR wins
that case. [docs/BENCHMARKS.md](docs/BENCHMARKS.md) has the method, every table and the raw data;
[docs/TECHNIQUES.md](docs/TECHNIQUES.md) explains each technique behind the numbers.

## Quick start

**In the window.** Press Ctrl+O or drop an archive on the window. Browse its folders, search with Ctrl+F, and extract everything or a selection with Ctrl+E. Open a file from the list and it is unpacked to a temporary folder and opened with its default app. Ctrl+N starts a new archive, and Ctrl+I opens the inspector.

**In File Explorer.** Right-click an archive and pick VaultZip. Select several files or folders first to run one job on all of them.

**From the command line.** `vaultzip` below is `vaultzip.exe` on Windows. After installing, it is in `%LOCALAPPDATA%\Programs\VaultZip`, and that folder is not added to `PATH`.

```sh
# Extract into a folder named after the archive, next to it
vaultzip x photos.zip

# Extract to a chosen folder and keep the files that are already there
vaultzip x backup.7z -o restore --skip

# Read every file and check it against the archive's checksums
vaultzip t dataset.tar.zst

# Pack a folder. The format follows the output name.
vaultzip a release.zip release --level max

# Pack a .vzip with a password. File names are hidden by default.
vaultzip a project.vzip project -p "<password>"
```

`x` overwrites existing files unless you give `--skip`. Without `-o`, it extracts into a folder named after the archive, or into the archive's own folder when everything inside is already in one top folder. `a` also takes `--format vzip|zip|7z|tar.zst|tar.gz`. These commands exit with 0 when everything worked, 1 when something failed (a file that fails its test counts) and 2 on a usage error.

`vaultzip inspect --json <archive>` prints the inspection report as JSON, and `vaultzip <archive>` opens the archive in the window. On Windows, `vaultzip install` and `vaultzip status` manage the integration, and `vaultzip --uninstall` removes VaultZip after you confirm.

## Building from source

You need Rust 1.93 or later. The front end is plain HTML, CSS and JavaScript with no build step, so there is no Node.js.

```sh
cargo build --release     # target/release/vaultzip (vaultzip.exe on Windows)
cargo test -p vaultzip-engine -p vaultzip-format -p vaultzip-codec -p vaultzip-crypto -p vaultzip-io-pipeline -p vaultzip-pinflate
```

On Windows, `cargo test --workspace` also covers the File Explorer menu and the installer, which are
Windows-only crates.

Windows builds use the GNU toolchain with a MinGW-w64 toolchain, not Visual Studio. On Windows, `WebView2Loader.dll` is written next to the exe and has to stay there. The Windows 11 menu package, the installer and the macOS and Linux bundles have their own steps, all in [docs/BUILDING.md](docs/BUILDING.md).

## Project layout

| Path | Package | What it holds |
|---|---|---|
| `crates/ui` | `vaultzip` | The app: Tauri 2 window, commands, command line and right-click actions. The front end is in `crates/ui/web`. |
| `crates/engine` | `vaultzip-engine` | Listing, extracting, testing and creating archives in every format except `.vzip`, and byte-level inspection of them. |
| `crates/format` | `vaultzip-format` | The `.vzip` container: writer, reader and inspector, and the inspection report every format shares. |
| `crates/codec` | `vaultzip-codec` | Zstandard, LZ4 and stored frames, and Zstandard dictionaries. |
| `crates/crypto` | `vaultzip-crypto` | Argon2id, AES-256-GCM, XChaCha20-Poly1305 and BLAKE3. |
| `crates/io-pipeline` | `vaultzip-io-pipeline` | The parallel chunk pipeline with bounded memory and ordered output, and the telemetry records. |
| `crates/pinflate` | `vaultzip-pinflate` | The parallel Deflate decoder for large zip entries. |
| `crates/os-integration` | `vaultzip-os-integration` | File types, the classic File Explorer menu, Default apps, install and uninstall. |
| `crates/shell-ext` | `vaultzip-shell` | `vaultzip-shell.dll`, the Windows 11 top-level menu. |
| `crates/setup` | `vaultzip-setup` | `VaultZip-Setup.exe`, the Windows installer. |
| `crates/build-support` | `vaultzip-build-support` | Build-script helpers for the icon resources. |
| `packaging/` | | The Windows 11 menu package (`AppxManifest.xml`) and its signing scripts. |

More on the design is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Security and privacy

- A password-protected `.vzip` uses Argon2id and authenticated encryption on every frame and on the index, so damage and tampering are detected when the archive is read. Zip and 7z archives you create with a password use AES-256.
- There is no password recovery, by design. Passwords are only used to create and open archives their owner made or was given, and a lost password means the archive can't be opened.
- Extraction stays inside the destination folder, never creates symbolic links, and keeps the "downloaded from the internet" mark on files that can run code.
- The app makes no network connections, and its telemetry never leaves the machine. The only download is the installer's, when it has to fetch the WebView2 Runtime from Microsoft.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Contributing

Changes are welcome, whether you wrote them by hand or with an AI tool. Read [CONTRIBUTING.md](CONTRIBUTING.md) before you open a pull request. Its rules are for changes to this repository. In your own copy you decide.

## License

VaultZip is released under the [MIT License](LICENSE). The libraries it uses keep their own licenses, listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
