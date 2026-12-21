# Architecture

VaultZip is a Cargo workspace of small crates behind one Tauri 2 app. This page explains what each crate owns,
how a job travels from the window to the disk, and how the Windows integration is wired. Build commands are in
[docs/BUILDING.md](BUILDING.md) and the command line in [docs/CLI.md](CLI.md). The commands and events the page
uses are listed in `crates/ui/CONTRACT.md`, and the `.vzip` layout in
[`crates/format/SPEC.md`](../crates/format/SPEC.md). [docs/TECHNIQUES.md](TECHNIQUES.md) explains where the
speed comes from and [docs/BENCHMARKS.md](BENCHMARKS.md) how it is measured.

Windows 10 and 11 are the main platforms. Only there do the installer, the File Explorer menus and the file
type registration exist. macOS and Linux packages come from `.github/workflows/release.yml`, which runs when a
GitHub release is published: a universal macOS `.dmg` (ad-hoc signed, not notarized) and Linux x64 `.deb`,
`.rpm` and `.AppImage` files, built with `cargo tauri build --config ../../packaging/tauri-bundle.json`. That
config also declares the file associations of those packages. On macOS and Linux the archive engine and the
window work. The Explorer integration does not exist there: `crates/os-integration/src/other.rs` provides the
same functions as stubs, so `install`, `apply`, `trust_certificate` and `open_default_apps` return an error
that says the setting is for Windows, and `uninstall` says how to remove the app there. The named-pipe batching
and Mark-of-the-Web are skipped too. On macOS, files opened from Finder arrive as `RunEvent::Opened`
(`launch::open_later` in `crates/ui/src/launch.rs`). `.github/workflows/ci.yml` runs the tests of the portable
crates (`engine`, `format`, `codec`, `crypto`, `io-pipeline` and `pinflate`) on Linux and macOS for every push
to `main` and every pull request.

## Crate map

Each crate uses the crates indented under it.

```
vaultzip                  crates/ui: the app (vaultzip.exe on Windows) and its front end
|-- vaultzip-engine       listing, extract, test, create and inspect: one entry point per job
|   |-- vaultzip-format   the .vzip container (reader, writer, inspection report)
|   |   |-- vaultzip-codec        one compressed frame per call: store, zstd, lz4
|   |   |-- vaultzip-crypto       Argon2id, AES-256-GCM or XChaCha20-Poly1305, BLAKE3
|   |   +-- vaultzip-io-pipeline  bounded parallel pipeline, telemetry records
|   |-- vaultzip-io-pipeline
|   +-- vaultzip-pinflate  parallel DEFLATE decoder
|-- vaultzip-format
|-- vaultzip-io-pipeline
+-- vaultzip-os-integration   registry, file types, menus, sparse package (Windows)

vaultzip-shell            crates/shell-ext: vaultzip-shell.dll, loaded by Explorer
vaultzip-setup            crates/setup: VaultZip-Setup.exe, runs `vaultzip.exe install`
vaultzip-build-support    build dependency of vaultzip, vaultzip-shell and vaultzip-setup
```

`bench/` is not part of the workspace. It holds `vaultzip-bench`, a separate Cargo project that
[docs/BENCHMARKS.md](BENCHMARKS.md) describes.

Two rules hold across the workspace:

- `codec`, `crypto`, `format`, `io-pipeline`, `pinflate` and `build-support` are `#![deny(unsafe_code)]`.
  Elsewhere `unsafe` is limited to memory maps and Win32/COM calls, in small blocks with a `SAFETY` comment.
- Job errors are strings: `"PASSWORD_NEEDED"`, `"WRONG_PASSWORD"` and `"Cancelled"` are special, anything else
  is a sentence a person can act on. Passwords are only used to create and open archives, and there is no
  password recovery ([SECURITY.md](../SECURITY.md)).

### vaultzip (`crates/ui`)

`src/main.rs` holds the Tauri commands, job tracking, the telemetry relay and the command line (`x`, `t`, `a`,
`inspect`, `install`, `status`, the `context` verbs and `--uninstall`). `src/launch.rs` parses the arguments
and, on Windows, batches a right-click selection. `web/` is the front end: plain HTML, CSS and JS with no build
step, embedded in the exe at build time. Scratch files go to `%TEMP%\VaultZip`: entries unpacked to be opened,
the temporary zips of large files and `--list` files. Anything there older than a day is deleted at the next
start.

### vaultzip-engine (`crates/engine`)

The front door for every job: `list_any`, `extract_any`, `test_any`, `create::create` and `inspect_archive`.
The window also calls `zipf::rewrite` directly, to add files to a zip or delete entries from it.
`detect()` picks the format from the file's first bytes (its name as fallback), peeks at a compressed stream to
tell a tarball from a single file, and dispatches to one module per family: `zipf.rs`, `sevenz.rs`, `rar.rs`,
`tarf.rs` (tar and single gz/xz/bz2/zst streams) or `vzip.rs`. `create.rs` writes the other formats, and
`inspect.rs` builds the byte-level report for them.

### vaultzip-format (`crates/format`)

The `.vzip` container, format 1.0. `layout.rs` has the byte-exact header, frame header and trailer; `index.rs`
the index and name listing; `reader.rs` the `Archive` (open, extract, test, stream one entry); `writer.rs`
`create()`; `inspector.rs` the byte-level inspection. `inspect.rs` defines `InspectReport`, the one schema every
format's inspection is reported in: `vaultzip inspect --json` prints it and the inspector in the window draws
it. `FormatError::code()` maps errors to the shared strings. The crate also builds `vzip-inspect`, a small
binary that prints the report of a `.vzip` as JSON.

### vaultzip-pinflate (`crates/pinflate`)

A parallel DEFLATE decoder. One DEFLATE stream normally decodes on one core, so a big entry can leave the other
threads idle. `inflate()` decodes one raw stream on several threads:

1. The compressed bytes are split into chunks, sized for about 1 MiB of output each when the uncompressed size
   is known.
2. A finder (`finder.rs`) looks in each chunk for the likely start of a DEFLATE block: a dynamic-Huffman header
   that validates completely, or a stored block whose length check adds up. A fixed-Huffman block has no
   checkable header, so it is never a candidate.
3. Each worker decodes its chunk speculatively from that start. A back-reference into the unknown 32 KiB before
   the chunk is written as a two-byte marker instead of being copied.
4. A stitcher on the calling thread (`parallel.rs`) takes the chunks in order. Once the real 32 KiB window
   before a chunk is known, the markers are replaced with window bytes and the output goes to the sink in order.
5. A speculative chunk is used only when its guessed start is exactly where the previous chunk really ended.
   Otherwise that part is decoded serially from the true position, so a wrong guess costs time and can't change
   the output.

Memory is bounded: about two chunks per worker are in flight and pending output has a cap. A stream that fits
in one chunk, or that has only fixed-Huffman blocks, decodes on one thread (`serial.rs`).

The engine uses the crate in `zipf.rs` for long-pole entries: unencrypted Deflate, at least 64 MiB packed, and
at least a fair share of the job's compressed bytes (`choose_parallel`). It hands `inflate()` the raw bytes,
the expected size, the job's cancel flag and an output sink. It accepts the result only if the length and CRC-32
match the zip headers. Otherwise the ordinary decoder (the `zip` crate on zlib-rs) decodes the entry again and
alone decides whether the data is damaged.

### vaultzip-codec (`crates/codec`)

One call handles one frame: `compress`, `compress_auto` (stores a frame that doesn't shrink) and `decompress`,
for store, zstd and lz4, plus zstd dictionaries (`train_dictionary`, `compress_with_dict`,
`decompress_with_dict`). `decompress` never allocates more than the claimed raw size and fails with
`SizeMismatch` otherwise, which guards against decompression bombs. Each call emits a `tracing` event on the
`vaultzip::codec` target with the codec, level and sizes.

### vaultzip-crypto (`crates/crypto`)

The only workspace crate that calls a cipher or a key-derivation function: Argon2id (`derive_key`), `seal` and
`open` for AES-256-GCM or XChaCha20-Poly1305, purpose-bound subkeys (`subkey`), the `key_check` that catches a
wrong password from the header alone, and BLAKE3. `KdfParams::recommended()` is 64 MiB, 3 passes and 4 lanes;
`strong()` is 256 MiB, 4 passes and 4 lanes. Parameters read from a header are refused outside 8 MiB to 2 GiB,
1 to 32 passes and 1 to 16 lanes. Encrypted zip, 7z and RAR archives are handled by their libraries' own
encryption (`zip`, `sevenz-rust2`, `unrar`).

### vaultzip-io-pipeline (`crates/io-pipeline`)

`run_ordered` reads a reader in `chunk_size` chunks, and `map_ordered` takes ready-made items, such as the
frames of an archive. Both run a closure on each item on a thread per logical core and hand the results to a
sink on the calling thread strictly in input order. At most `queue_depth` items are in flight (threads × 2 by
default), so memory stays near `chunk_size × queue_depth × 2`. A panic in a worker becomes that item's error.
The crate also defines `Observer`, the progress, cancel and telemetry callbacks, and the `Telemetry` records.

### vaultzip-os-integration (`crates/os-integration`)

Everything that touches the registry, the package manager and the certificate store: `status`, `apply`,
`install`, `uninstall`, `trust_certificate` and `open_default_apps`, split over `imp.rs` (steps), `reg.rs` (the
only layer that writes to the registry) and `win.rs` (the Win32, COM and WinRT calls; the ones that can be slow
run on a fresh thread with a timeout). On other platforms `other.rs` has the same functions as stubs.

### vaultzip-shell (`crates/shell-ext`)

`vaultzip-shell.dll`, the Windows 11 menu: the COM server Explorer loads (`lib.rs`) and the pure, unit-tested
logic behind it (`logic.rs`). It depends on no other workspace crate; its only job is to start `vaultzip.exe`.
Because it runs inside Explorer, clippy denies `unwrap`, `expect`, indexing and `panic` outside tests.

### vaultzip-setup (`crates/setup`)

`VaultZip-Setup.exe`, the installer. See [Installer](#installer).

### vaultzip-build-support (`crates/build-support`)

Build-time helpers for `vaultzip`, `vaultzip-shell` and `vaultzip-setup`: the icon PNG becomes a multi-size
`.ico` (16 to 256 pixels) and a Win32 icon resource with group ID 1, so Explorer can use `vaultzip.exe,-1` as
well as `vaultzip.exe,0`.

## Data flow

Opening, extracting, testing and inspecting an archive take the same route: `V.call` in the page reaches a
Tauri command in `crates/ui/src/main.rs`, which runs the engine on a blocking thread (`spawn_blocking`).
`engine::detect()` hands the work to one format module, and `job-progress` and `telemetry` events report back
to the page while it runs. Creating an archive goes straight to `engine::create::create`.

### Open

1. `V.openArchive(path)` in `core.js` calls `open_archive` inside `V.runJob`, which handles the password prompt.
   The command runs `engine::list_any`, and the format module fills an `ArchiveInfo` (entries with path, size,
   packed size, method, CRC32, time and flags; one-letter field names keep the JSON small).
2. The page builds the folder tree, adds the file to the recent list, emits `archive-opened` and shows the
   Files view. Nothing is extracted. Opening one entry from the list (`open_entry`) extracts only that entry to
   `%TEMP%\VaultZip` and opens it with its default app.

Zip is memory-mapped and read through its central directory, 7z goes through `sevenz-rust2` (with a limit of
2 GiB on what one block decoder may allocate), RAR through `unrar` (read-only: only RARLAB's tools create RAR),
tar and single streams sequentially, and `.vzip` through `vaultzip_format::Archive::open`, which checks the
header and trailer digests, the index digest and every offset against the file before any data is read. The
key check in the header rejects a wrong password before any data is read.

### Extract

1. `V.extractFlow` opens the extract sheet (destination, replace toggle, open-folder toggle, free space), then
   calls `extract`.
2. `run_extract` picks the destination: the one asked for, or a folder named after the archive next to it,
   unless "here" is set or the archive has a single top-level folder. On Windows it also reads the archive's
   Mark-of-the-Web, which is copied onto extracted files that can run code.
3. `engine::extract_any` creates the destination and dispatches:
   - zip: entries largest first, taken from one shared queue by a worker per thread (`par_lpt`); long-pole
     entries use `vaultzip-pinflate`.
   - 7z: the needed blocks are decoded in parallel on a pool sized by a 6 GiB memory budget.
   - rar and tar: sequential, as only xz decodes on several threads.
   - vzip: `Archive::extract_to` runs a `map_ordered` pipeline; each frame is read, authenticated, decompressed
     and hashed by a worker. A file that fits in one frame is written by that worker; the frames of a larger
     file are written in order by the sink, which also checks the whole-file hash.
4. Entry paths that would escape the destination are made harmless: `..` and drive letters are refused, an
   absolute path loses its root, characters Windows can't store become `_`, and links are never created. An
   existing file is replaced only once the new copy is complete (written as `<name>.vaultzip-part` beside it,
   then renamed over; `.vzip-part` for `.vzip` archives). The `JobReport` (files, bytes, time, output folder,
   skipped, errors) then returns to the page, which offers to show the folder.

### Test

The Health view calls `test_archive`, which runs `engine::test_any` down the same paths as extract with the
output discarded: zip entries are decoded and their CRC32 checked, `.vzip` frames are authenticated and hashed,
RAR entries go through `unrar`'s test, and tar streams are read to the end. Damaged files land in `errors`.

### Create

1. The Create view, or the right-click "Add to" actions, calls `create_archive` with the sources, the output
   path, the format (`vzip`, `zip`, `7z`, `tar.zst`, `tar.gz`), a level (`fast`, `normal`, `max`) and an
   optional password. A `.vzip` also takes the codec (`zstd`, `lz4`, `store`), the cipher, the key strength
   (`standard` or `strong`) and whether to hide names.
2. `engine::create::create` walks the sources without following links and writes everything to
   `<output>.vaultzip-part` (`<output>.vzip-part` for `.vzip`), renamed over the output only on success and
   removed on error or cancel. Only zip can be edited in place: `zip_add` and `zip_delete` go through
   `zipf::rewrite`, which copies the kept entries raw into a new file and swaps it into place.
   - zip: files are compressed on all cores in batches of up to 512 MiB of input and appended in order; files
     larger than 256 MiB are each compressed into a temporary one-file zip and copied in raw. With a password
     they are streamed one at a time with AES-256. Already-compressed file types are stored.
   - 7z: LZMA2 on several threads, with optional AES (`sevenz-rust2`).
   - tar.zst and tar.gz: one stream through `tar::Builder` and a zstd or gzip encoder.
   - vzip: `vaultzip_format::create`, next.
3. `crates/format/src/writer.rs` writes a `.vzip` in one pass: walk, derive the key when a password is set,
   train a zstd dictionary of at most 112 KiB when at least 32 files are under 64 KiB, write the header, then
   run a `map_ordered` pipeline. The feeder reads each file in chunks (4 MiB by default) and hashes it; a worker
   compresses (or stores) each chunk and seals it when encrypting; the sink writes frames in order, then the
   index, an optional name listing and the trailer.

## The front end and Rust

- The page is `crates/ui/web`: eight classic scripts sharing one global, `window.V`, one JS file and one CSS
  file per view, no framework, no build step. In a normal browser (no `window.__TAURI__`) they run on a
  built-in mock.
- Commands: `V.call(cmd, args)` is `window.__TAURI__.core.invoke` with camelCase JSON arguments, registered in
  `main.rs` and described in `CONTRACT.md`. Events from Rust (`job-progress`, `telemetry`, `launch`, `drag-enter`,
  `drag-leave`, `files-dropped`) arrive through `__TAURI__.event.listen`. `core.js` re-emits `job-progress` and
  `launch` on `V.on` / `V.emit` for the views, and `inspect.js` consumes `telemetry` itself.
- Errors reject with a string. `V.runJob` turns `PASSWORD_NEEDED` and `WRONG_PASSWORD` into the password prompt
  and a retry, reports `Cancelled` as "Stopped. Files already written are kept." instead of an error, and shows
  other errors as toasts.
- Startup: `main()` parses the arguments into a launch (mode and paths) and builds the window hidden and
  frameless (`visible` and `decorations` are `false` in `crates/ui/tauri.conf.json`). The page calls
  `launch_args` for it on boot (`V.home.boot` in `home.js`) and shows the window when it is ready. Five modes
  (`extract-to-folder`, `extract-here`, `test`, `compress-vzip`, `uninstall`) use a small fixed-size window;
  later right-clicks arrive as `launch` events.

## Progress and cancellation

- `Progress` (`crates/engine/src/lib.rs`) is the shared state of one job: atomics for bytes and files done and
  total, a `cancel` flag, and on Windows the archive's Mark-of-the-Web. It implements the pipeline's
  `Observer`, so the format crate drives it directly.
- `start_job` (`main.rs`) creates it, makes it the current job, and starts a thread that emits `job-progress`
  `{done, total, filesDone, filesTotal, elapsedMs, running}` every 90 ms until the job ends.
- Cancel is cooperative: the Cancel button calls `cancel_job`, which sets the flag. Engine loops check it
  between buffers and the pipeline between items; a pipeline waiting for results polls it every 20 ms. The job
  then fails with `Cancelled`; `.part` files are removed and finished files stay.

## Telemetry

Telemetry stays on the machine. Nothing is uploaded, and no file is written unless the person saves one.

- Records are defined in `crates/io-pipeline`: `job_start`, `chunk`, `file`, `throughput`, `kdf`, `job_end` and
  `note`, each one JSON object per line (JSONL), tagged by `ev`, with a `job` id and `ts_ms`. The pipeline
  reports throughput (about four samples a second), the format crate its jobs, chunks and key-derivation time,
  and the engine finished files for the formats it decodes itself.
- For jobs that aren't `.vzip`, `start_job` in `main.rs` adds job start, throughput, an error note and job end
  itself.
- Route: `Progress::tele` calls `tele_push` in `main.rs`, which appends the line to a ring of the last 2000
  lines (served by `telemetry_recent`) and to a pending queue. A relay thread sends up to 500 pending lines to
  the page every 90 ms as a `telemetry` event. The page (`inspect.js`) shows them in its Telemetry tab, and
  "Save" downloads a `.jsonl` file: the only way they reach the disk.
- Checked by search: no workspace crate lists an HTTP client or socket library among its dependencies, none of
  their sources opens a network connection, and the front end has no `fetch` or WebSocket. (`reqwest` is in
  `Cargo.lock` because Tauri lists it.) The installer's WebView2 download is the only outbound request
  VaultZip's own code makes.
- Records name files inside archives and carry error text, so a saved file can be personal.

## Windows integration

Everything here is per user (HKCU) and needs no admin rights, except the optional step that trusts the certificate.

**File types and Default Apps.** ProgIDs `VaultZip.vzip` (bound directly to `.vzip`) and `VaultZip.<ext>` for the
other 12 archive types carry the icon and the open command `"<exe>" "%1"`; those other types are only offered
through `OpenWithProgids`. `HKCU\Software\VaultZip\Capabilities` and `HKCU\Software\RegisteredApplications`
register the app with Default Apps. `status()` asks Windows which app is the current default for each
extension, so Settings > Integration shows the live state. An app can't set its own defaults, so "Set as
default" just opens VaultZip's Default Apps page (`ms-settings:defaultapps?registeredAppUser=VaultZip`), with
`IApplicationAssociationRegistrationUI` as the fallback. Every change ends with `SHChangeNotify`.

**Classic menu and multi-select batching.** Windows 10 (and "Show more options" on 11) gets a cascading VaultZip
submenu under `HKCU\Software\Classes\*\shell` and `Directory\shell` (the add verbs) and
`SystemFileAssociations\.<ext>\shell` (extract, inspect, test, open and add verbs, extract first). Each verb runs
`"<exe>" context <verb> "%1"`, so Explorer starts one process per selected item. `launch.rs` makes that one job:

- The first process for a verb creates the pipe `\\.\pipe\VaultZip-<verb>-<session id>` and becomes the
  collector; later processes write their paths, one per line, and exit. Only existing absolute paths count.
- The collector starts once 150 ms pass with no new path, at most 1.5 s. It keeps listening, so paths that
  arrive later reach the open window as `launch` events and join the running job.

**Windows 11 menu.** `vaultzip-shell.dll` is an in-process COM server implementing `IExplorerCommand`. Explorer
loads it only with package identity, which comes from a sparse package:

- `packaging/AppxManifest.xml` declares the identity (`VaultZip.ShellMenu`, publisher `CN=VaultZip`), the
  context-menu entry for `*` and `Directory`, and the COM class `{B1D858B9-0E02-41F1-836A-A8130ADB3A2D}` served
  by `vaultzip-shell.dll`. `packaging/build-package.ps1` packs the manifest and logos into `VaultZip.msix` and
  signs it with a self-signed `CN=VaultZip` certificate (`packaging/make-cert.ps1`), using the Windows SDK's
  `makeappx.exe` and `signtool.exe`.
- The package holds only the manifest and logos. `vaultzip.exe` and the DLL stay in the install folder, which
  is registered as the package's external location (`PackageManager.AddPackageByUriAsync`). The package is
  registered again only when its file changes or VaultZip is installed in place again: re-registering an
  unchanged package makes Windows wait for Explorer to let go of it.
- Windows requires the certificate in `LocalMachine\TrustedPeople`. `trust_certificate` adds it with one UAC
  prompt (`certutil -addstore TrustedPeople`); without it the Windows 11 menu stays off and the rest works.
- This code runs inside Explorer, so it may not panic, hang or leak: entry points return an `HRESULT` and
  panics are caught. A click starts `vaultzip.exe context <verb> <paths...>` once for the whole selection;
  past 30,000 characters the paths go in a UTF-8 list file under `%TEMP%\VaultZip` (`--list <file>`). The
  extract verbs and Inspect appear only when every selected item is an archive, and Inspect only for one.

**Install and uninstall.** `install` copies `vaultzip.exe`, `WebView2Loader.dll`, the shell DLL, `VaultZip.msix`
and `VaultZip.cer` (those that exist) from the folder it runs in into `%LOCALAPPDATA%\Programs\VaultZip`, adds
the Start menu shortcut and the "Apps & features" entry, then applies the settings. `uninstall` removes the
sparse package, every registry key and value VaultZip wrote, the shortcut and the uninstall entry, notifies
Explorer, and schedules the install folder for deletion after the process exits. The trusted certificate stays.
The same code runs from Settings > Integration, from `vaultzip.exe install` and from the installer.

## Installer

`VaultZip-Setup.exe` embeds the release files, zstd-compressed by `crates/setup/build.rs`
(`VAULTZIP_PAYLOAD_DIR` names the folder to embed).

1. Check the Windows build, unpack to `%TEMP%\VaultZip-Setup-<pid>`, and ask the unpacked `vaultzip.exe status`
   for the current state.
2. If the WebView2 Runtime is missing, download Microsoft's bootstrapper, check that it is signed by
   "Microsoft Corporation", and run it. If that fails, setup says so and still finishes.
3. Run `vaultzip.exe install` (`--keep` on an upgrade keeps the file types and menus; `--win11` adds the
   Windows 11 menu): the same code path as the app's own installer. `status` is then asked again.

No admin rights are needed; the only prompt is the certificate step. `/S` installs silently. Exit codes: 0
done, 1 failed, 1602 cancelled.

The installer is built locally, with `packaging/build-setup.sh`, from a committed ref into
`dist/VaultZip-Setup.exe`. It needs `VaultZip.msix` and `VaultZip.cer` from `packaging/build-package.ps1`;
without them the installer leaves out the Windows 11 menu. GitHub Actions builds only the macOS and Linux
packages.
