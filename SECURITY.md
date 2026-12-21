# Security policy

VaultZip opens archives that other people made, so it treats every archive as untrusted input. This page says which versions get fixes, how to report a problem, and what the code does to stop an archive from putting files where you didn't choose, from getting a program to run unnoticed, or from changing data without leaving a trace.

Windows 10 and 11 is the main platform. On macOS and Linux the archive engine and the window work the same way, but the File Explorer integration, the mark-of-the-web, the local pipe and the installer do not exist there.

## Supported versions

| Version | Gets security fixes |
|---|---|
| The latest 1.0.x release | Yes |
| Earlier 1.0.x releases | No. Update to the latest 1.0.x release. |

Fixes are released as a new 1.0.x version on the [releases page](https://github.com/flounder1911/vaultzip/releases).

## Reporting a vulnerability

1. Open the [Security tab](https://github.com/flounder1911/vaultzip/security) of the repository and choose **Report a vulnerability**. That is GitHub's private reporting form: only the people who maintain the repository see the report.
2. Describe the VaultZip version, your operating system, the archive or the steps that show the problem, and what you expected instead. A small file that reproduces it helps most; attach it to the private report.
3. Say whether the problem is already public, for example in an issue or a blog post, and include a fix if you have one.

Please don't open a public issue, pull request or discussion for a vulnerability. A private report lets the fix be released before the details are visible to everyone. Please test only with files and on machines that are yours, or that you are allowed to test.

Anything in this repository is in scope: the app on Windows, macOS and Linux, the archive engine, the `.vzip` format, the installer and the Windows shell integration. A way to write outside the chosen folder, to make VaultZip create a link, to lose the mark-of-the-web, to skip a checksum, or to weaken the encryption is exactly what should be reported.

There is no password recovery, by design. A lost password can't be recovered, and that is not a vulnerability.

## How VaultZip protects you

Each point names the file where it is implemented, so it can be checked against the code.

### Unsafe paths in archives

An archive can name an entry `..\Windows\evil.dll` or `C:\Windows\evil.dll`. An archiver that uses such a name as a path writes outside the folder the user chose (often called *zip slip*). VaultZip never uses an entry's name as a path. For every format it extracts, it rebuilds the output path from the entry's name with `safe_rel` and joins it onto the destination folder (`ExtractOpts::out_path` in `crates/engine/src/lib.rs`, used by `zipf.rs`, `sevenz.rs`, `rar.rs`, `tarf.rs` and `vzip.rs` in the same folder). The rules are the same on every platform.

| Name in the archive | What happens |
|---|---|
| A `..` component anywhere | The entry is skipped, even where it would be harmless (`a/../b`). |
| A drive letter at the start (`C:\x`, `D:/x`) | The entry is skipped. |
| An absolute path (`/etc/hosts`) | Extracted inside the destination with the leading separator removed (`<destination>\etc\hosts`). |
| Anything else | Extracted under the destination, after the clean-up below. |

The clean-up (`clean_component`) is applied to each component:

- `/` and `\` both separate components. Empty and `.` components are dropped.
- `<`, `>`, `:`, `"`, `|`, `?` and `*` become `_`, as do control characters (code points below 32). Because `:` is replaced, no entry name can address an NTFS alternate data stream such as `file.txt:Zone.Identifier`. (RAR archives have a second way to carry streams; see the limits under [Mark-of-the-Web](#mark-of-the-web).)
- Trailing dots and spaces are removed, because Windows ignores them.
- A device name gets a leading underscore: `CON`, `PRN`, `AUX`, `NUL`, and `COM` or `LPT` followed by a digit, with or without an extension, in any letter case. `CON.txt` becomes `_CON.txt`.

Entries with `..` or a drive letter are counted as skipped in the job report, and the rest of the archive is extracted. They and the absolute paths carry a warning badge in the file list, and the Health tab lists them under *Paths that try to leave the folder* (`crates/ui/web/js/files.js`, `crates/ui/web/js/health.js`).

Two formats check more:

- **zip.** An entry is extracted only if the `zip` crate's `enclosed_name()` accepts its name as well. On Windows, that also skips names with a trailing dot or space, a device name, a colon, an invalid character or a component over 255 UTF-16 code units, instead of rewriting them (`crates/engine/src/zipf.rs`).
- **`.vzip`.** The format allows only clean relative names. Every name is checked when a `.vzip` is opened (`safe_entry_path` in `crates/format/src/util.rs`). If one fails, the whole archive is refused as damaged (`validate_index` in `crates/format/src/index.rs`), so nothing from it is listed or extracted.

VaultZip applies the same check when it packs: a source whose name fails `safe_entry_path` is left out of a `.vzip` (`crates/format/src/writer.rs`).

### Symbolic links and reparse points

A link stored in an archive can point anywhere on the disk. If an archiver created it, a later entry in the same archive could be written through it and land outside the destination. VaultZip doesn't recreate the symbolic links an archive contains.

| Format | On extraction |
|---|---|
| zip | An entry stored as a symlink is skipped (`crates/engine/src/zipf.rs`). |
| tar | Only regular files and folders are written. Symbolic links, hard links and device nodes are skipped (`tarf.rs`). |
| RAR | A RAR 5 entry with a link record (symbolic link, junction, hard link, or a reference to another file) never reaches the unrar library, and neither does an entry whose attributes mark a link or a Windows reparse point. Symbolic links and junctions are skipped. A hard link or a reference (WinRAR's "save identical files as references") becomes a plain copy of the file it names, but only if that file was extracted by the same job into the destination; otherwise it is skipped. unrar alone would resolve such a name against the program's working folder, so a crafted archive could copy a file from outside the archive. As a second line of defense, every other entry is unpacked under a temporary name and discarded if it turned out to be a link (`rar.rs`). VaultZip reads the link records through a patched copy of the `unrar` crate (`third_party/unrar`), because the published binding reads them from the wrong place. |
| 7z | Every entry is written as a regular file. An entry that stores a link comes out as an ordinary file with whatever data the entry holds, not as a link (`sevenz.rs`). |
| `.vzip` | The format has only files and folders. Any other entry kind is refused when the archive is opened (`crates/format/src/index.rs`). |

When VaultZip packs files, no link is stored as a link: `crates/engine/src/create.rs` skips the symbolic links inside the folders it packs for zip, 7z and tar, and `crates/format/src/writer.rs` leaves out every reparse point on Windows, and every symbolic link on macOS and Linux, for `.vzip`.

An existing file is replaced only once the new copy is complete. VaultZip writes the new data under a temporary name next to it, `<name>.vaultzip-part` (`<name>.vzip-part` for `.vzip`), and renames it over the old file at the end, so a failed or cancelled job doesn't leave a half-written file in place of yours (`write_with` in `crates/engine/src/lib.rs`, `PartFile` in `crates/format/src/reader.rs`, and `rar.rs`).

### Mark-of-the-Web

When a browser or mail program saves a downloaded file on Windows, Windows attaches a mark to it, the `Zone.Identifier` stream (the *mark-of-the-web*). Windows and apps such as Office respect it: a marked program asks before it runs, and a marked document opens in protected view. An archiver that ignores the mark would hand over a program that looks like it was made on your own PC.

VaultZip passes the mark on:

- Before extracting, it reads the mark from the archive itself (`read_zone` in `crates/engine/src/lib.rs`) and uses it only when the zone number is 3 or higher: 3 is the internet and 4 is restricted sites.
- Every extracted file whose extension can run code or carry macros gets the same stream written onto it (`mark_from_internet`). The list (`can_run_code`) covers programs and libraries (`exe`, `dll`, `scr`, `msi`, `msix`), scripts (`bat`, `cmd`, `ps1`, `vbs`, `js`), Office documents (`doc`, `docm`, `xls`, `xlsm`, `ppt`, `pptm`), `pdf`, `html`, `svg`, `lnk`, `chm`, disk images (`iso`, `img`, `vhd`, `vhdx`) and other archives (`zip`, `vzip`, `7z`, `rar`, `cab`, `tar`, `gz`). Because those archives are on the list, the mark is passed on again when one of them is unpacked.
- This holds for every way of extracting: the window, the right-click menu and the `x` command (`crates/ui/src/main.rs`). A file opened from the file list is unpacked to `%TEMP%\VaultZip` and opened with its default app, with the mark (`open_entry`).

Limits:

- An archive without the mark, for example one made on your own PC, passes nothing on.
- Only the extensions in the list are marked.
- The mark is an NTFS alternate data stream. It can't be saved on a file system without streams, such as FAT32 or exFAT. If writing it fails, extraction continues without it.
- A RAR archive can store NTFS streams for an entry, and the unrar library writes them onto the extracted file on Windows. When the archive carries the mark, VaultZip then replaces `Zone.Identifier` on file types that can run code with the archive's own mark.
- There is no equivalent on macOS or Linux.

### Integrity checks

*Test* reads every file and compares it with the checksum the archive stores, where the format has one. Extraction runs the same checks while it writes.

| Format | Check |
|---|---|
| zip | CRC-32 of each entry (`crates/engine/src/zipf.rs`) |
| 7z | CRC-32 of each entry, when the archive stores one (`sevenz.rs`) |
| RAR | The hash of each file: CRC-32, or the BLAKE2 hash that a RAR 5 archive can store instead. The unrar library checks it (`rar.rs`). |
| `.vzip` | BLAKE3 of every frame and of every file, and the authentication tag when the archive is encrypted (`crates/format/src/reader.rs`) |
| tar, and single compressed files (`.gz`, `.xz`, `.bz2`, `.zst`) | No check of each file (`tarf.rs`). tar has no checksum for file data. The compressed formats can carry a checksum of the whole stream, which the decoder library verifies when it reaches it. |

A file that fails its check is reported as damaged, and what was written for it is deleted. A file of yours that already existed at that path stays as it was (`write_with` in `crates/engine/src/lib.rs`).

Work is split across the cores in two places, and neither one skips the check:

- A large zip entry (unencrypted DEFLATE, at least 64 MiB packed, and big enough to hold up the job) is decoded on all cores, and the result is used only if it has the size the archive declared and the right CRC-32. Otherwise the entry is decoded again by the ordinary decoder, which alone decides whether the data is damaged (`decode_parallel` in `crates/engine/src/zipf.rs`).
- A `.vzip` decodes frames in parallel and hands them over in archive order (`map_ordered` in `crates/io-pipeline/src/lib.rs`). Each frame is verified before any of its bytes is passed on (`decode_frame`). A file that spans several frames is assembled under a temporary name and renamed to its real name only after the BLAKE3 hash of the whole file matched (`extract_inner`, both in `crates/format/src/reader.rs`).

A checksum is not a signature. CRC-32 and BLAKE3 detect damage, but anyone who can change an archive can also recompute them. To know who made an archive, compare its SHA-256 with a hash the publisher gave you through another channel. The Health tab computes the SHA-256 of the open archive (`hash_archive` in `crates/ui/src/main.rs`). A `.vzip` with a password goes further: every byte is authenticated, so a change is noticed unless the person making it has the password.

### Encryption in `.vzip`

All cryptography lives in one crate, `vaultzip-crypto` (`crates/crypto/src/lib.rs`). No other crate of VaultZip calls a cipher or a key derivation function.

A `.vzip` made with a password uses:

- **Argon2id** (version 0x13) to turn the password into a 256-bit key. The *Standard* setting uses 64 MiB of memory, 3 passes and 4 lanes; *Strong* uses 256 MiB, 4 passes and 4 lanes. Each archive gets a new random 16-byte salt from the operating system's random generator (`KdfParams`, `derive_key`).
- **Separate keys for separate jobs.** The master key is never used directly. The data, the index and the password check each get their own key, derived with BLAKE3 (`subkey`).
- **Authenticated encryption.** AES-256-GCM or XChaCha20-Poly1305, with a 16-byte authentication tag (`seal`, `open`). In the window, AES-256-GCM is selected by default and XChaCha20-Poly1305 is a choice. With the `a` command there is no choice: the default is AES-256-GCM on an x86 processor with AES instructions and XChaCha20-Poly1305 on any other (`WriteOptions` in `crates/format/src/lib.rs`).
- **Fresh nonces.** Each archive gets random base nonces, and every frame uses the data nonce with the frame's number XORed into it, so no nonce is repeated inside an archive (`chunk_nonce`). The index has its own base nonce.
- Keys are zeroed from memory when they are dropped, and they are never printed (`Key`).

Sealed: every data frame, the index (file names, sizes, dates, hashes) and the compression dictionary. The frame header and a digest of the archive header are bound into each frame's authentication as associated data, so any change to the archive header, the key-derivation settings included, makes the archive fail to open (`crates/format/src/writer.rs`, `crates/format/src/reader.rs`, [`crates/format/SPEC.md`](crates/format/SPEC.md)). A wrong password is rejected from a 16-byte key check in the header, before the index or any file data is read (`Archive::open` in `crates/format/src/reader.rs`).

Not encrypted:

- The header and the trailer: creation time, which program wrote the archive, cipher, key-derivation settings, salt, nonces, block size, number of entries and total uncompressed size.
- Each frame's header: entry number, chunk number, compression method and sizes. So the number of files, and how big each one is, can be seen even when the names are hidden.
- File names, sizes and dates, unless **Hide file names** is on. It is on by default in the window and always on with the `a` command, which has no option to turn it off. When it is off, the archive carries a compressed but unencrypted list of names, sizes and dates, so they can be shown without a password (`crates/format/src/writer.rs`, section 5 of [`crates/format/SPEC.md`](crates/format/SPEC.md)).

The key-derivation settings come from the file, so VaultZip checks them before using them: 8 MiB to 2 GiB of memory, 1 to 32 passes and 1 to 16 lanes. Anything outside that range is refused as damaged (`KdfParams::validate`), so a crafted file can't make VaultZip run out of memory or spend an unbounded time on a password.

**Other formats.** Password protection in zip, 7z and RAR archives is whatever those formats define, and it is handled by the format libraries, not by `vaultzip-crypto`. VaultZip opens zip entries encrypted with WinZip AES and with the older ZipCrypto; the inspector warns about ZipCrypto because it is weak (`crates/engine/src/inspect.rs`). Zip and 7z archives that VaultZip creates with a password use AES-256, never ZipCrypto, and their file names stay visible (`crates/engine/src/create.rs`).

**Passwords.** The window keeps a password in memory for the archive it is used on; it isn't saved (`crates/ui/web/js/core.js`, `crates/ui/web/js/create.js`). A password given on the command line (`-p`, `--password`, see [docs/CLI.md](docs/CLI.md)) can be seen by other processes while the command runs, and it may stay in the shell's history.

### No network access

- None of the code in this repository makes a network connection. No crate in the workspace depends on an HTTP client or a socket library (`reqwest` is in `Cargo.lock` only because Tauri lists it), the front end has no `fetch` or WebSocket, there is no update check, and VaultZip never downloads a new version of itself. The window loads only the HTML, CSS and JavaScript shipped in the app (`crates/ui/web`, `crates/ui/tauri.conf.json`). A Content Security Policy in `tauri.conf.json` enforces that: only the app's own scripts run (no inline handlers, no `eval`), nothing is loaded from another origin, and the page can reach only Tauri's IPC. A file name inside an archive that tries to smuggle in HTML therefore can't run code even if it were ever shown unescaped.
- The telemetry that the inspector shows is a record of each job (timing, sizes, file names and paths) kept by the app while it runs. It is not sent anywhere (`crates/ui/src/main.rs`, `crates/io-pipeline/src/lib.rs`). It reaches a disk only when you choose *Save .jsonl* in the Telemetry tab, and it names files, so look through it before you share it (`crates/ui/web/js/inspect.js`).
- One component downloads: `VaultZip-Setup.exe`, and only when the PC lacks the Microsoft Edge WebView2 Runtime that the window needs. Setup says so in its dialog before you agree; a silent install does it without asking. It downloads Microsoft's bootstrapper with Windows' own downloader from `https://go.microsoft.com/fwlink/p/?LinkId=2124703`, checks the file with `WinVerifyTrust`, and runs it only if the signature is valid and the signer is exactly `Microsoft Corporation`. If the download or the check fails, Setup installs VaultZip without the runtime and says how to get it from Microsoft (`get_webview2`, `signed_by_microsoft` in `crates/setup/src/main.rs`).

### No password recovery

VaultZip has no password-cracking or password-recovery feature and will not get one. That is a rule for the code base (`CLAUDE.md`, `crates/crypto/src/lib.rs`). A password is used only to open or create an archive. A wrong password is answered with an error and nothing else: VaultZip doesn't try other passwords, and there is no back door. If the password of a `.vzip` is lost, the archive can't be opened.

### The Windows 11 menu and its certificate

On Windows 11, VaultZip can appear at the top level of the File Explorer right-click menu. Windows shows a top-level entry only for a *package* that is registered for the user, and it registers a package only if the certificate it is signed with is trusted.

VaultZip's package, `VaultZip.msix`, is signed with a self-signed certificate, `CN=VaultZip`, that no PC trusts by default. To turn the menu on, VaultZip asks Windows to add the public half of that certificate (`VaultZip.cer`) to the Trusted People store of the PC. That needs administrator rights, so Windows shows one UAC prompt, for its own `certutil` tool (`elevated_add_trusted_people` in `crates/os-integration/src/win.rs`). VaultZip then registers the package (`crates/os-integration/src/imp.rs`). The package contains only a manifest and logos; `vaultzip.exe` and `vaultzip-shell.dll` stay in the install folder (`packaging/AppxManifest.xml`).

What trusting the certificate means, in plain words:

- From then on, this PC trusts things signed with that certificate, for every account on it. That is what the menu needs. It applies to anything signed with the certificate's private key, not only to this package. The private key belongs to the maintainer and is not part of the source repository. Someone who got hold of it could sign a package that a PC with this trust would accept.
- The certificate is for signing code only. It is not a certification authority, and it is not added to the Trusted Root Certification Authorities store (`packaging/make-cert.ps1`, `crates/os-integration/src/win.rs`).
- It says nothing about the other files. `vaultzip.exe`, `vaultzip-shell.dll` and the installer are not signed.

The menu is optional:

- Everything else works without the certificate: the window, the command line, the file types and the classic menu, which is the right-click menu on Windows 10 and *Show more options* on Windows 11. The classic menu is registered under `HKEY_CURRENT_USER` without administrator rights (`crates/os-integration/src/reg.rs`).
- In Setup, the Windows 11 menu is a checkbox. It is shown only on Windows 11 and is on by default for a new install. Clear it to skip the certificate step. A silent install (`/S`) doesn't ask unless you pass `--win11`. The menu can be turned on later in Settings, under Integration.
- Declining the prompt is safe. VaultZip goes on without the top-level menu (`trust_certificate` in `crates/os-integration/src/imp.rs`).
- Uninstalling VaultZip removes the package and the registry entries, but it does not remove the certificate from Trusted People. To remove it yourself, run `certutil -store TrustedPeople` in an administrator terminal to find its thumbprint, then `certutil -delstore TrustedPeople <thumbprint>`.

### Unsigned program files

`VaultZip-Setup.exe`, `vaultzip.exe` and `vaultzip-shell.dll` are not signed with an Authenticode certificate. The only signed file is `VaultZip.msix`, with the self-signed certificate above (`packaging/build-package.ps1`). The macOS app is signed ad hoc and not notarized by Apple (`packaging/tauri-bundle.json`), and the Linux packages are not signed either (`.github/workflows/release.yml`).

- When you run the installer for the first time, Windows may show a SmartScreen warning, *Windows protected your PC*. The warning means Windows has no signature to check, not that it found something wrong. Choose *More info* and then *Run anyway* only for a file you got from the [releases page](https://github.com/flounder1911/vaultzip/releases).
- On macOS, Gatekeeper will warn about the app the first time you open it, because it isn't notarized. [README.md](README.md#download-and-install) says how to open it anyway.
- VaultZip doesn't update itself. The program files change only when you run a newer installer or package.
- The installer needs no administrator rights. Each file it carries is compressed with a content checksum that is verified before the file is written (`crates/setup/build.rs`, `unpack` in `crates/setup/src/main.rs`). It installs for the current account into `%LOCALAPPDATA%\Programs\VaultZip` (`crates/os-integration/src/imp.rs`). The only administrator prompt is the optional certificate step.

### Limits on what a crafted file can make VaultZip do

Sizes and counts in an archive header are chosen by whoever made the file. VaultZip limits what it will believe:

- It never pre-allocates more than 1 GiB for a file on the strength of a header (`PREALLOC_MAX` in `crates/engine/src/lib.rs`).
- A 7z decoder may use at most 2 GiB of memory, and all decoders together are meant to stay under 6 GiB (`crates/engine/src/sevenz.rs`).
- A `.vzip` is refused if its block size is over 64 MiB, a frame's stored size is larger than its data could need, the decompressed index would be over 1 GiB or over 64 times its stored size, or it claims more than 8,000,000 entries, 16,000,000 frames or names over 32,000 bytes. Every offset and length is checked against the file size before it is used (`Header::validate`, `Trailer::validate`, `validate_index`; `crates/format/SPEC.md`).
- Decoding one `.vzip` frame never allocates an output buffer larger than the size the index declares, and it fails if the output isn't exactly that size (`decompress` in `crates/codec/src/lib.rs`).

The Health tab also points out files that unpack to more than 1,000 times their packed size (above 50 MB), and archives that unpack to more than 100 times their size (above 1 GB), so you can check for room before extracting (`crates/ui/web/js/health.js`).

### Memory safety

VaultZip is written in Rust. `vaultzip-codec`, `vaultzip-crypto`, `vaultzip-format`, `vaultzip-io-pipeline`, `vaultzip-pinflate` and `vaultzip-build-support` compile with `#![deny(unsafe_code)]`. The only unsafe code in `vaultzip-engine` is two read-only memory maps of the archive file (`crates/engine/src/zipf.rs`, `crates/engine/src/inspect.rs`). Unsafe code remains only in the app shell (`crates/ui`), `vaultzip-os-integration`, `vaultzip-shell` and the installer (`vaultzip-setup`), for calls into the operating system.

### The local pipe for the right-click menu

This exists on Windows only. The classic File Explorer menu starts one `vaultzip.exe` per selected item. For one action, the later processes hand their paths to the first one over a local named pipe, `\\.\pipe\VaultZip-<action>-<session>`, so that one selection becomes one job and one window. The pipe refuses remote clients and is created with Windows' default security descriptor, so only processes on the same PC that the descriptor admits can write to it. What arrives is treated as untrusted: reading stops after 8 MiB per connection, and a path is dropped unless it is absolute, exists and contains no quote character (`crates/ui/src/launch.rs`).

## What VaultZip does not protect against

- Opening a file is your decision. A file you open from the file list, or after extracting, runs with its default app and with your rights. The mark-of-the-web, when there is one, makes Windows ask first.
- VaultZip checks the names in an archive, not what is already in the destination folder. If a folder there is a link (a junction or a symbolic link) that some program created earlier, Windows follows it and the files land where the link points. An archive alone can't create that link, because VaultZip skips or discards the symbolic links an archive contains.
- An intact checksum means a file wasn't damaged. It doesn't mean the file is safe to open.
- Archives nested inside an archive aren't checked until you open them yourself.
