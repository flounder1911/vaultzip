# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- `AGENTS.md`, which points any AI coding tool to the project guide.
- `THIRD_PARTY_NOTICES.md`, with the UnRAR license terms and the licenses of the other libraries.
- The README and CONTRIBUTING say plainly that anyone may use, change and share VaultZip, by hand or with AI tools.

## [1.0.0] - 2026-12-21

First public release, under the MIT license.

### Added

- **Archive formats** (`crates/engine/src/lib.rs`):
  - Open, list, extract and test zip (including `.jar`, `.apk` and self-extracting `.exe` files), 7z, rar, tar, tar.gz, tar.zst, tar.xz, tar.bz2, single-file gz, zst, xz and bz2, and VaultZip's own .vzip.
  - Open password-protected zip, 7z and rar archives.
  - Create .vzip, zip, 7z, tar.zst and tar.gz archives (`crates/engine/src/create.rs`). The other formats are read only.
  - Add files to, and delete entries from, an existing zip without recompressing the other entries (`crates/engine/src/zipf.rs`).
- **The .vzip format**, format 1.0 ([`crates/format/SPEC.md`](crates/format/SPEC.md)):
  - Each file is split into independent frames, 4 MiB by default, compressed with Zstandard or LZ4 or stored as is (`crates/format/src/writer.rs`, `crates/codec/src/lib.rs`).
  - A trained Zstandard dictionary is added when the input has at least 32 files smaller than 64 KiB and the codec is Zstandard (`crates/format/src/writer.rs`).
  - Files that are already compressed, such as photos, videos and archives, are stored as they are.
  - Every frame and every file has a BLAKE3 hash in the index, and `inspect` can account for every byte of the file.
- **Encryption**:
  - A password-protected .vzip derives its keys with Argon2id (64 MiB and 3 passes, or 256 MiB and 4 passes on the strong setting), seals every frame and the index with AES-256-GCM or XChaCha20-Poly1305, and hides file names by default. A wrong password is rejected from the header alone, before any data is read (`crates/crypto/src/lib.rs`, `crates/format/src/writer.rs`, `crates/format/src/reader.rs`).
  - AES-256 encryption for zip and 7z archives you create (`crates/engine/src/create.rs`). tar.gz and tar.zst take no password.
  - No password recovery, by design (`crates/crypto/src/lib.rs`).
- **The archive window** (`crates/ui/web`):
  - Home screen with the open archive, recent archives and shortcuts to the common tasks (`js/home.js`).
  - Files view: a virtualized table built for archives with hundreds of thousands of entries, with folder navigation, search, sorting, a compression overview per folder and a details panel (`js/files.js`).
  - Create view: files and folders in, with a format, one of three compression levels, a password with a strength meter and, for .vzip, the codec, cipher, key strength and hidden file names. For zip, an option not to recompress photos, videos and archives (`js/create.js`).
  - Extract everything or a selection, with a destination picker, a switch to replace existing files and a free-space check (`js/core.js`).
  - Open a file inside an archive with its default app (`crates/ui/src/main.rs`).
  - Drop archives or files on the window to open or pack them. Keyboard shortcuts such as Ctrl+O, Ctrl+N, Ctrl+E, Ctrl+F and Ctrl+I (`js/core.js`, `js/inspect.js`).
  - A compact progress window for the Explorer actions Extract here, Extract to folder, Test for damage and Add to quick .vzip, which closes by itself after a successful job (`js/home.js`, `crates/ui/src/launch.rs`).
- **Inspector**, the "Inspection & telemetry" drawer, for every format the engine reads (`crates/ui/web/js/inspect.js`, `crates/engine/src/inspect.rs`):
  - Binary map: the file laid out by region (magic, header, key setup, data, index, trailer, padding or unexplained bytes), and a grid of chunks sized by packed bytes and colored by how much they saved.
  - Chunks: a sortable, filterable list of up to 100,000 chunks with offset, packed and raw size, codec, level, dictionary and hash.
  - Header: magic bytes, size totals, overhead, encryption parameters, header fields with their byte offsets, and warnings about damage and odd values.
  - Telemetry: live throughput, busy threads, chunk latency and key derivation time, over JSON Lines records that can be filtered and saved as a .jsonl file.
  - Encrypted .vzip archives can be inspected without the password: the header, the key derivation settings and the frame layout are always reported, while the hashes, and the file names when they are hidden, appear only after the archive is unlocked (`crates/format/src/inspector.rs`).
- `vaultzip inspect --json` prints the inspection report of any archive the engine reads as JSON, and `vzip-inspect`, built with the workspace, prints the same report for .vzip files (`crates/ui/src/main.rs`, `crates/format/src/bin/vzip-inspect.rs`).
- **X-ray view**: stat tiles, a treemap, file types, a saving histogram, the largest files, a timeline, compression methods and the deepest paths (`crates/ui/web/js/xray.js`).
- **Health view**: a verdict with findings such as paths that try to leave the folder, programs disguised as documents and hidden control characters in names; a test that checks every file against its stored checksum; a SHA-256 fingerprint to compare with a published hash; and the archive's properties (`crates/ui/web/js/health.js`).
- **Windows integration**:
  - Classic cascading VaultZip menu, on Windows 10 and under "Show more options" on Windows 11. For archives: Extract here, Extract to folder, Extract files..., Inspect binary & telemetry, Test for damage, Open in VaultZip, Add to archive... and Add to quick .vzip. For any file or folder: the two add actions (`crates/os-integration/src/reg.rs`).
  - A top-level VaultZip entry, with its icon, in the Windows 11 right-click menu: `Extract here`, `Extract to "<Folder>\"`, `Extract files...`, `Inspect binary & telemetry`, `Add to "<Name>.vzip"` and `Add to archive...` (`crates/shell-ext/src/lib.rs`, `packaging/AppxManifest.xml`). Turning it on asks once, as administrator, to trust VaultZip's menu certificate (`crates/os-integration/src/imp.rs`).
  - File types: .vzip, .zip, .7z, .rar, .tar, .gz, .tgz, .zst, .tzst, .xz, .txz, .bz2 and .tbz2 can be registered for the current user, each can be turned off in Settings, `.vzip` is bound to VaultZip directly, the others only add VaultZip to their Open with list, and VaultZip is listed in Windows' Default apps (`crates/os-integration/src/reg.rs`).
  - The Integration and default apps section of Settings shows, for each file type, whether VaultZip is registered, whether it is the default and which app is, and opens VaultZip's page in Windows Settings for choosing defaults (`crates/ui/web/js/settings.js`).
  - Per-user install from the Home screen, from Settings or with `vaultzip install`: the program goes to `%LOCALAPPDATA%\Programs\VaultZip` without admin rights, with a Start menu shortcut and an entry in Apps & features. Uninstalling removes the menu package, the registry keys and the shortcut, refreshes Explorer, and deletes the program folder once the app has closed (`crates/os-integration/src/imp.rs`).
- **Installer**: `VaultZip-Setup.exe`, one file that installs VaultZip for the current Windows account on Windows 10 and 11 (`crates/setup/src/main.rs`, `packaging/build-setup.sh`):
  - Installs without admin rights. Adding the Windows 11 menu is a choice during setup and needs one administrator prompt. A silent install adds it only with `--win11`.
  - Carries the program inside it and runs the same install step as the app.
  - Gets Microsoft Edge WebView2 Runtime from Microsoft when it is missing, after checking that the download is signed by Microsoft.
  - `/S` or `--silent` installs without dialogs; `--win11` and `--no-win11` choose the Windows 11 menu.
- **macOS and Linux packages**: a universal macOS app and .dmg, and Linux .deb, .rpm and AppImage packages, built by [`.github/workflows/release.yml`](.github/workflows/release.yml) when a GitHub release is published. The archive engine and the window work on both systems; File Explorer integration is Windows only, so file types are chosen with the system's own settings (`crates/os-integration/src/other.rs`, `crates/ui/src/launch.rs`, `packaging/tauri-bundle.json`). The macOS build is ad-hoc signed and not notarized.
- **Multi-selection batching**: selecting several files or folders in Explorer and choosing a VaultZip action runs one job in one window (`crates/ui/src/launch.rs`). The classic menu, which starts one process per item, batches them over a named pipe; the Windows 11 menu hands the whole selection to one process, through a list file when the command line would be longer than 30,000 characters (`crates/shell-ext/src/logic.rs`).
- **Command line** (`crates/ui/src/main.rs`; `vaultzip.exe` on Windows, `vaultzip` on macOS and Linux; the full reference is [docs/CLI.md](docs/CLI.md)):
  - `vaultzip x <archive> [-o <dir>] [-p <password>] [--skip]` extracts into `-o <dir>`, or into a new folder named after the archive, overwriting existing files unless `--skip` is given.
  - `vaultzip t <archive> [-p <password>]` tests every file.
  - `vaultzip a <output> <sources...> [--format vzip|zip|7z|tar.zst|tar.gz] [--level fast|normal|max] [-p <password>]` creates an archive. Without `--format`, the format follows the output name.
  - `vaultzip inspect [--json] [--password <pw>] <archive>` prints the inspection report, as JSON with `--json`.
  - `vaultzip <archive>` opens the archive in the window.
  - Windows only: `vaultzip install [--win11] [--no-win11] [--no-classic] [--keep]` installs from the program's folder without opening the window (`--keep` leaves the menus and file types of an existing install as they are), `vaultzip status` prints the install state as JSON, and `vaultzip --uninstall` removes VaultZip after a confirmation.
- **Multi-core performance** ([docs/TECHNIQUES.md](docs/TECHNIQUES.md)):
  - .vzip archives are created, extracted and tested on every logical core, through a pipeline that keeps memory bounded (`crates/io-pipeline/src/lib.rs`, `crates/format/src/writer.rs`, `crates/format/src/reader.rs`).
  - zip: extraction and testing run one thread per file, largest first; creation compresses the files on all cores, except for encrypted zips, which are written one file at a time (`crates/engine/src/zipf.rs`, `crates/engine/src/create.rs`).
  - 7z: independent compression blocks are decoded in parallel within a memory budget, and creation uses multi-threaded LZMA2 (`crates/engine/src/sevenz.rs`, `crates/engine/src/create.rs`).
  - xz is read with a multi-threaded decoder. tar, gz, bz2 and zst streams are processed in order, as those formats require (`crates/engine/src/tarf.rs`).
  - Parallel DEFLATE for huge zip entries: an unencrypted Deflate entry of 64 MiB or more packed that would hold up the job is decoded on all cores while extracting and testing. The stream is split into chunks that are decoded speculatively and resolved in order. The single-threaded decoder takes over, and has the final say on damage, when the result does not match the entry's size and checksum (`crates/engine/src/zipf.rs`, `crates/pinflate`).
  - Measured on an 8-core laptop against WinRAR 7.30: zip extraction 3.7 to 6.3 times faster, testing 6.9 to 13 times faster, and creation 8.8 to 9.7 times faster for archives of many files ([docs/BENCHMARKS.md](docs/BENCHMARKS.md)).

- **Safe extraction** (`crates/engine/src/lib.rs`):
  - Nothing is written outside the destination folder: paths with `..` or a drive letter are skipped, symbolic links are never created, and names Windows cannot use are renamed.
  - An existing file is replaced only once the new copy is complete, so a failed or cancelled job leaves it as it was.
  - RAR link records never reach the unrar library: symbolic links and junctions are skipped, and hard links and file references are rebuilt only from files the same job extracted. `third_party/unrar` carries a patched copy of the `unrar` crate, because the published binding reads those header fields from the wrong offsets (`crates/engine/src/rar.rs`).
  - On Windows, a file that can run code keeps the "downloaded from the internet" warning of the archive it came from, and the window extracts paths longer than 260 characters.
- **A locked-down window**: a Content Security Policy lets only the app's own scripts run and lets the page reach nothing but Tauri's IPC (`crates/ui/tauri.conf.json`).
- **Local telemetry**: each job produces JSON Lines records (job start and end, per-chunk and per-file timing, throughput, key derivation time, notes) that contain no passwords or keys. The app keeps them in memory while it runs, and they reach a disk only when you save them from the Telemetry tab as a .jsonl file. The app makes no network connections; the only download in the repository's own code is the Windows setup file fetching WebView2 (`crates/io-pipeline/src/lib.rs`, `crates/ui/src/main.rs`, `crates/ui/web/js/inspect.js`).
- **Builds and tests**: [`.github/workflows/ci.yml`](.github/workflows/ci.yml) tests the portable crates (engine, format, codec, crypto, io-pipeline and pinflate) on Linux and macOS for every push to `main` and every pull request. The Windows installer is built locally with `packaging/build-setup.sh`; see [docs/BUILDING.md](docs/BUILDING.md).
- **Benchmark harness**: `vaultzip-bench` in `bench/`, a Windows tool with `run`, `idle` and `chart` commands that times VaultZip against WinRAR and the `tar` that ships with Windows on the same archives and turns the results into charts and tables. The method is in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).
- **Documentation**: [README.md](README.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/TECHNIQUES.md](docs/TECHNIQUES.md), [docs/CLI.md](docs/CLI.md), [docs/BENCHMARKS.md](docs/BENCHMARKS.md), [docs/BUILDING.md](docs/BUILDING.md), [SECURITY.md](SECURITY.md) and [CONTRIBUTING.md](CONTRIBUTING.md), plus the byte-level spec in [`crates/format/SPEC.md`](crates/format/SPEC.md).

[Unreleased]: https://github.com/flounder1911/vaultzip/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/flounder1911/vaultzip/releases/tag/v1.0.0
