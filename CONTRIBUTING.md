# Contributing to VaultZip

Thanks for helping. This page covers setting up a build, finding your way around the code, the
rules the code follows, and how to send a change.

## Your own version

You don't need permission to change VaultZip. The [MIT license](LICENSE) lets you fork it and take it
in any direction, by hand or with AI tools. The rules on this page are only for changes you want
merged into this repository.

If you publish your own Windows version, give it its own names, so it doesn't clash with VaultZip on
the same PC: the install folder, the registry keys and file types, the package identity and the menu
CLSID. The shell integration contract in `CLAUDE.md` lists them. For the Windows 11 menu, make your own
certificate with `packaging/make-cert.ps1`.

## Changes made with AI

They are welcome and are reviewed like any other change. `AGENTS.md` and `CLAUDE.md` tell AI tools how
the project works. Read the change yourself before you send it, run the checks below, and be ready to
explain it.

## A rule that never changes

VaultZip has no password-cracking or password-recovery component, and it never will. Passwords
are only used to create and open archives that their owner made or was given. The first lines
of `crates/crypto/src/lib.rs` say the same. A pull request that adds password recovery, in any
form and under any name, will not be merged.

## Set up a development environment

[docs/BUILDING.md](docs/BUILDING.md) lists the prerequisites for each operating system and every
build step. You need Rust 1.93 or later, because of the versions in `Cargo.lock`; the current
stable toolchain is the safest choice. The short version on Windows, after the one-time setup in
that page (the Rust GNU toolchain and a MinGW-w64 toolchain):

```powershell
git clone https://github.com/flounder1911/vaultzip.git
cd vaultzip
cargo build --release
.\target\release\vaultzip.exe
```

`cargo build --release` builds the `vaultzip` package and the crates it needs, and writes
`vaultzip.exe` and `WebView2Loader.dll` to `target\release`. Windows builds use the GNU
toolchain (`x86_64-pc-windows-gnu`) with MinGW-w64, not Visual Studio.

A release build embeds the front end, so build again to see a change in `crates/ui/web`. On
macOS and Linux, follow the section for your system in `docs/BUILDING.md`.

## Project layout

VaultZip is a Cargo workspace with all its crates under `crates/`.
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains what each crate owns and how a job travels
from the window to the disk. The places you will need most:

- `crates/ui/web` is the front end: plain HTML, CSS and JavaScript, with no framework and no
  build step.
- [`crates/ui/CONTRACT.md`](crates/ui/CONTRACT.md) is the contract between the Rust commands and the
  front end: every command, event and shared helper.
- [`crates/format/SPEC.md`](crates/format/SPEC.md) is the byte layout of `.vzip` archives.
- [`docs/CLI.md`](docs/CLI.md) is the command-line reference.
- [`docs/TECHNIQUES.md`](docs/TECHNIQUES.md) explains where the speed comes from, with the file
  and function of each technique.
- `packaging/` holds the Windows 11 menu package, the scripts that sign it, `build-setup.sh` and
  `tauri-bundle.json`, the bundle settings of the macOS and Linux packages.
- `CLAUDE.md` holds the notes that AI coding agents follow here, including the command-line and
  shell-integration contracts. `AGENTS.md` points other AI tools to it.

Each crate is a Cargo package named after its folder, so `crates/io-pipeline` is
`vaultzip-io-pipeline`. Three differ: `crates/ui` is `vaultzip`, `crates/shell-ext` is
`vaultzip-shell` and `crates/setup` is `vaultzip-setup`. The package name is what `cargo test -p`
and `cargo clippy -p` take.

Windows 10 and 11 are the main platforms. On macOS and Linux the archive engine and the window
work, but there is no File Explorer integration: `crates/os-integration` has stubs there
(`src/other.rs`), and `crates/shell-ext` and `crates/setup` are for Windows only. Those two
crates make `cargo build --workspace` and `cargo test --workspace` fail there, so build and test
single packages with `-p`. `crates/ui` and `crates/os-integration` have to build on all three
systems, so keep Windows-only code in them behind `cfg(windows)`.

## Coding rules

These rules hold across the whole workspace. Most of them come from `CLAUDE.md`.

### `unsafe`

Safe code is the default. `crates/codec`, `crates/crypto`, `crates/format`, `crates/io-pipeline`,
`crates/pinflate` and `crates/build-support` declare `#![deny(unsafe_code)]` at the top of their
`lib.rs`. Keep it there, and give every new crate the same line unless it has to call into Windows
or map a file into memory.

`unsafe` exists for two reasons: calls into the operating system, Win32 and COM on Windows
(`crates/ui`, `crates/os-integration`, `crates/shell-ext`, `crates/setup`), and read-only memory
maps of files (`crates/engine`, and one in `crates/ui`). Where you can't avoid it, keep each
block as small as it can be and put a `// SAFETY:` comment on it that says why the block is
sound. `crates/engine/src/zipf.rs` has a short example.

### Errors

Jobs report errors as plain strings: the engine's functions return `Result<_, String>`
(`crates/engine/src/lib.rs`). Three strings are codes that callers compare against, so they
must stay exactly as they are:

| String | When it comes back |
|---|---|
| `"PASSWORD_NEEDED"` | The archive needs a password and none was given. |
| `"WRONG_PASSWORD"` | The password doesn't open the archive. |
| `"Cancelled"` | The job was cancelled. |

The window asks for the password on the first two and retries. On the third it stops and shows
`Stopped. Files already written are kept.` instead of an error (`V.runJob` in
`crates/ui/web/js/core.js`). Every other error is a sentence a person can act on: what went
wrong and, where it helps, what to do next. `vaultzip inspect` turns the two password codes
into such sentences for the command line (`crates/ui/src/main.rs`), for example
`This archive needs its password: add --password <password>.`

Don't add new codes. The engine, `crates/format` and the front end all compare against these
three by value. In the engine, fail with `CANCELLED` for the third
(`crates/engine/src/lib.rs`). Inside `crates/format`, return the matching `FormatError` variant
(`PasswordNeeded`, `WrongPassword`, `Cancelled`); `FormatError::code()` produces the string.

### The registry

Installing writes its registry keys under `HKCU`, for the current user. A test must never write
to those keys or touch real file associations, certificate stores or packages. Tests that need
the registry use a key of their own under `HKCU\Software\VaultZipTest` and delete it when they
finish. `crates/os-integration/src/tests.rs` has the `Sandbox` that does both, and
`Reg::delete_test_base` refuses any base outside `Software\VaultZipTest`. Keep new tests to the
same key.

### Crypto stays in one crate

`crates/crypto` holds Argon2id, AES-256-GCM, XChaCha20-Poly1305 and BLAKE3, and nothing else
touches those primitives: the other crates call `vaultzip-crypto`. New cryptographic code goes
into that crate, or it doesn't go in.

### No network

The app makes no network connections, and the front end loads no script and no font from the
internet. Keep it that way. The installer is the one exception: it downloads the Microsoft Edge
WebView2 Runtime when the machine doesn't have it.

### The front end

`crates/ui/web` stays plain: no framework, no build step, no network requests, no fonts from
outside. Its scripts are classic `<script>` tags that share one global, `window.V`. Each script owns
one style sheet, prefixes its CSS classes and uses only the tokens and shared components in
`crates/ui/web/css/tokens.css`. When you add or change a command, an event or a
shared helper, update `crates/ui/CONTRACT.md` in the same change. That file also has the rules
for the look.

### UI text

Text in the window follows a few rules, so that all of it sounds the same:

- Sentence case for titles, labels and buttons.
- Plain verbs. A button or a menu item says what it does, as `Remove VaultZip` does.
- No ALL-CAPS labels.
- No middle dots as separators.
- No arrows in button text.
- No exclamation marks, and no numbered markers such as `01 / 02`.
- Errors say what happened and what to do next.

## Tests and lints

Tests sit next to the code they cover: a `tests` module in `src/` or a file in the crate's
`tests/` folder. Run them one crate at a time, with the package name:

```sh
cargo test -p vaultzip-engine
```

`cargo test --workspace` runs every crate's tests. Run that on Windows, where all the crates
build. A few things to know:

- GitHub Actions ([.github/workflows/ci.yml](.github/workflows/ci.yml)) tests `vaultzip-engine`,
  `vaultzip-format`, `vaultzip-codec`, `vaultzip-crypto`, `vaultzip-io-pipeline` and
  `vaultzip-pinflate` on Linux and macOS for every pull request. It runs on no other system and
  leaves out the other crates, so test `vaultzip`, `vaultzip-os-integration`, `vaultzip-shell`
  and `vaultzip-setup` yourself.
- `cargo test -p vaultzip-os-integration` writes to the registry of your account, only under
  `HKCU\Software\VaultZipTest`, and deletes what it wrote.
- `cargo test -p vaultzip-shell` loads `vaultzip_shell.dll` into the test. Build it first with
  `cargo build -p vaultzip-shell`. Without the DLL, the test prints a note and passes without
  checking anything.
- `vaultzip-shell` runs inside File Explorer, so Clippy denies `unwrap`, `expect`, indexing and
  `panic` in it, outside tests.
- Benchmarks are kept apart from the tests. `crates/format/tests/bench.rs`, the `throughput`
  test in `crates/codec/src/lib.rs` and `crates/pinflate/tests/bench.rs` are marked `#[ignore]`;
  `crates/engine/examples/xbench.rs` and `crates/io-pipeline/examples/bench.rs` are examples. Each
  explains how to run it in a comment at the top.

Finish with Clippy clean of errors, and every test passing, for each crate you touched:

```sh
cargo clippy -p vaultzip-engine
```

For a change that is about speed, say how you measured it: the command, the archive, the machine
and the numbers before and after. [docs/BENCHMARKS.md](docs/BENCHMARKS.md) describes the method
behind the published numbers. Those come from `bench/`, a separate Cargo project
(`vaultzip-bench`) that the workspace commands leave out. It runs on Windows only, times
`vaultzip.exe` against WinRAR and the `tar.exe` that ships with Windows, and needs a build of
VaultZip and WinRAR installed.

## Line endings

Some files in the repository end their lines with CRLF and others with LF, sometimes side by
side in one folder, and there is no `.gitattributes` to convert them. Keep whatever a file
already has when you edit it:

- Set your editor to detect the line endings of each file, not to force one style.
- Don't run a formatter or a conversion tool over files you aren't changing anyway.
- If `git diff --stat` shows every line of a file changed, chances are its line endings were
  converted. Restore the file with `git restore <file>` and make the edit again.

## Propose a change

### Big changes start with an issue

Some changes are too large, or too hard to take back once released, to start unannounced: a new
archive format, a change to the `.vzip` container, or a change to what installing writes to the
registry. For those, open an [issue](https://github.com/flounder1911/vaultzip/issues) that
describes the problem and the approach, and wait for agreement before writing much code.
Anything else can go straight to a pull request.

### Pull requests stay small

One change per pull request. A fix that also reformats a file, renames things or fixes a second
bug is hard to review, so split those up.

1. Fork the repository and create a branch from its default branch.
2. Make the change and run the checks below.
3. Open the pull request against the default branch. Say what changes and why, link the issue
   if there is one, and list what you ran to test it and on which system.

A commit subject is one line that says what changed. Start it with the part of the code that
changed where that helps, as in `install: re-register the Windows 11 menu package only when it
changed`.

Before you open the pull request:

- [ ] `cargo test -p <package>` passes for every crate you touched.
- [ ] `cargo clippy -p <package>` reports no errors.
- [ ] A test covers the new behaviour or the fixed bug, where that is possible.
- [ ] The change has no personal data and no local path in it: no names, e-mail addresses, home
  folders, user names or machine names.
- [ ] `CHANGELOG.md` has a line under **Unreleased** when people will notice the change.
- [ ] Whatever described the old behaviour is updated: `crates/ui/CONTRACT.md`,
  `crates/format/SPEC.md` or a page in `docs/`.
- [ ] The diff contains only your change, with the line endings of each file intact.

VaultZip is released under the [MIT license](LICENSE), and so is what you contribute to it.

### Report a bug

Open an [issue](https://github.com/flounder1911/vaultzip/issues) with:

- the VaultZip version, and your operating system and its version,
- what you did step by step, what you expected and what happened instead,
- the format of the archive, and a small archive that shows the problem if you can share one,
- the exact text of any error message,
- how you started the action: in the window, from File Explorer's right-click menu, from the
  command line, or somewhere else such as Settings or the installer.

A saved telemetry record lists file names inside archives and paths, so look through it and
remove anything private before you attach one. Check an archive the same way before you share
it. To report a vulnerability, follow [SECURITY.md](SECURITY.md) and don't open a public issue.

## Releases

### Windows installer

`packaging/build-setup.sh` builds `dist/VaultZip-Setup.exe`, the one-file installer for Windows
10 and 11. Run it from Git Bash:

```bash
bash packaging/build-setup.sh          # the current commit
bash packaging/build-setup.sh <ref>    # a commit, branch or tag
```

The script builds from a git worktree of that commit (`target/setup-src`), so whatever should
ship has to be committed first. It also needs MinGW on PATH, and `VaultZip.msix` and
`VaultZip.cer` in `target/release`, which `packaging/build-package.ps1` produces with the
Windows SDK. Without those two files the installer leaves out the Windows 11 top-level menu.
[docs/BUILDING.md](docs/BUILDING.md) has every step, and
[packaging/README.md](packaging/README.md) explains the package and its certificate.

`VaultZip.pfx` and `cert-password.txt` in `packaging/` are that certificate and its password.
They are gitignored on purpose. Keep them private: never commit them or attach them to an issue
or a pull request.

### macOS and Linux

[.github/workflows/release.yml](.github/workflows/release.yml) is the GitHub Actions workflow
that builds the macOS and Linux packages. It runs when a GitHub release is published, makes a
macOS `.dmg` and Linux `.deb`, `.rpm` and `.AppImage` packages, and attaches them to the
release. Started by hand from the Actions tab, it offers the same files as artifacts. It runs the
`cargo tauri build` command that [docs/BUILDING.md](docs/BUILDING.md) describes for building
those packages yourself.
