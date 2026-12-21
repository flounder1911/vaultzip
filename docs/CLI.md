# Command-line reference

VaultZip is one program that opens the window and runs commands: `vaultzip.exe` on Windows, `vaultzip` on macOS and Linux. The Windows installer puts it in `%LOCALAPPDATA%\Programs\VaultZip` and does not add that folder to `PATH`. Add the folder to `PATH` yourself, or type the full path:

```bat
"%LOCALAPPDATA%\Programs\VaultZip\vaultzip.exe" x photos.zip
```

```powershell
& "$env:LOCALAPPDATA\Programs\VaultZip\vaultzip.exe" x photos.zip
```

The examples further down leave that out and write `vaultzip`.

The first argument decides what happens.

| Command | What it does | Window | Platform |
|---|---|---|---|
| `x <archive>` | Extracts an archive | None | All |
| `t <archive>` | Checks every file against its checksum | None | All |
| `a <output> <sources...>` | Creates an archive | None | All |
| `inspect <archive>` | Prints a report on an archive | None | All |
| `status` | Prints the install state as JSON | None | Windows |
| `install` | Installs VaultZip with its file types and menus | None | Windows only |
| `--uninstall` | Removes VaultZip after you confirm | Small | Windows only |
| `context <verb> <paths...>` | Runs a File Explorer menu action | Small or full | Windows |
| `<archive>` | Opens the archive | Full | All |
| (nothing) | Opens VaultZip on its Home view | Full | All |

`status` runs everywhere, but only Windows has something to report. `context` is accepted everywhere, but only Windows has menus that call it.

## Rules common to all commands

**Output.** Everything a command prints goes to standard output, errors included, one message per line. `vaultzip.exe` is built as a window program, not a console program, so it has no console of its own. Started from a console, it prints to that console. Started with standard output redirected to a file or a pipe, it writes there. With neither, for example from a shortcut, the output is discarded. The installer relies on the second case: it runs `vaultzip.exe status` and `vaultzip.exe install` and reads their output and exit codes.

**Exit codes.**

| Code | Meaning |
|---|---|
| `0` | The command finished without errors. `status` always ends with `0`. |
| `1` | The command failed, or it finished with errors (`x`, `t` and `a`). |
| `2` | Usage error: `x`, `t`, `a` or `inspect` got no file name. A usage line is printed. |

The commands that open a window print nothing and end with `0`. In a batch file the exit code is in `%ERRORLEVEL%`, in PowerShell in `$LASTEXITCODE`.

**Errors.** `x`, `t` and `a` print one line for an error. Two of those lines are fixed values that a script can test for: `PASSWORD_NEEDED` and `WRONG_PASSWORD`. Every other error is a sentence, such as `Damaged: the data doesn't match its checksum`.

**Options.**

- An option that takes a value (`-o`, `-p`, `--format`, `--level`, `--password`) takes the next argument as its value. Options can come before or after the file names.
- `x`, `t` and `a` know only the options listed with them below. Any other argument counts as a file name, and in `a` as a source.
- `inspect` ignores every argument that starts with `--`, except `--json` and `--password`. `install` ignores every argument except its four switches.
- There is no `--help` and no `--version`. `vaultzip --help` opens the window.

**Passwords.** `-p` and `--password` put the password on the command line, where the shell's history keeps it. An empty password counts as no password.

## `x`: extract

```
vaultzip x <archive> [-o <folder>] [-p <password>] [--skip]
```

Extracts the whole archive. `x` can't pick single files from the command line. `--out` and `--password` are the long forms of `-o` and `-p`.

| Option | Meaning |
|---|---|
| `-o`, `--out` `<folder>` | Where to extract. The folder is created when it doesn't exist, along with any missing folders above it. |
| `-p`, `--password` `<password>` | The password of an encrypted archive. |
| `--skip` | Leaves the files that already exist in the destination as they are. |

Without `-o`, VaultZip extracts into a new folder named after the archive, next to it. `photos.zip` goes into a folder `photos`, and `dataset.tar.gz` into `dataset`. When everything in the archive is inside one top-level folder, it extracts into the archive's own folder instead.

A file that already exists is replaced. The new copy is written next to it and moved into place once it is complete, so an interrupted job leaves the old file as it was. With `--skip`, existing files are left alone and aren't counted in the summary.

`x` reads every format VaultZip opens: `.vzip`, zip (also `.jar`, `.apk` and self-extracting `.exe`), 7z, RAR, tar, `.tar.gz`, `.tgz`, `.tar.zst`, `.tzst`, `.tar.xz`, `.txz`, `.tar.bz2`, `.tbz2`, and single compressed files (`.gz`, `.zst`, `.xz`, `.bz2`). A single compressed file comes out in the destination under the archive's name without its extension, so `notes.gz` gives a file named `notes`.

Nothing is written outside the destination folder. Paths with `..` or a drive letter are skipped, and symbolic links are never created. On Windows, when the archive carries the mark of a file downloaded from the internet, the extracted files that can run code keep that mark, so Windows still warns before it opens them.

The output is one summary line, then one line for each of up to 10 errors:

```
Extracted <files> files, <MB> MB in <seconds> s (<MB/s> MB/s)[, <n> errors]
  <path inside the archive>: <error>
```

`<MB>` is the amount written. Sizes are decimal, so 1 MB is 1,000,000 bytes. The exit code is `1` when there is at least one error.

```sh
# Into a new folder "photos", next to the archive
vaultzip x photos.zip

# Into a folder of your choice, keeping the files that are already there
vaultzip x backup.7z -o restore --skip

# An encrypted archive, into a subfolder of a chosen folder
vaultzip x release.vzip -o out/release -p "<password>"
```

## `t`: test

```
vaultzip t <archive> [-p <password>]
```

Reads every file in the archive and checks it against the checksums the archive carries. Nothing is written. `-o` and `--skip` are accepted and ignored.

```
Tested <files> files, <MB> MB in <seconds> s (<MB/s> MB/s)[, <n> errors]
  <path inside the archive>: <error>
```

`<MB>` is the amount read. The exit code is `1` when at least one file fails its check.

```sh
vaultzip t dataset.tar.zst
vaultzip t backup.vzip -p "<password>"
```

From a batch file, check a folder of archives and name the ones that fail:

```bat
for %%a in (*.zip) do @vaultzip t "%%~fa" || echo %%a
```

## `a`: create

```
vaultzip a <output> <sources...> [--format <format>] [--level <level>] [-p <password>]
```

Packs the sources into `<output>`. Each source is stored at the top of the archive under its own name, and a folder is added with everything inside it, recursively. Links are not followed. Missing folders in the output's path are created. `-o` and `--skip` are accepted and ignored: the output is the first file name.

| Option | Meaning |
|---|---|
| `--format` `<format>` | `vzip`, `zip`, `7z`, `tar.zst` or `tar.gz`. The default follows the output name. |
| `--level` `<level>` | `fast`, `normal` or `max`. The default is `normal`. |
| `-p`, `--password` `<password>` | Encrypts the archive. It does nothing for the two tar formats. |

The archive is written to `<output>.vaultzip-part` (`<output>.vzip-part` for `.vzip`) and renamed to `<output>` when it is complete. A failed job removes that file and leaves whatever was at `<output>` alone.

### Formats

| `--format` | Output names that choose it | Compression | `-p` |
|---|---|---|---|
| `vzip` | Any other name, which makes it the default | Zstandard | Encrypts, with hidden file names |
| `zip` | `.zip` | Deflate | Encrypts with AES-256 |
| `7z` | `.7z` | LZMA2, on several threads | Encrypts with AES-256 |
| `tar.zst` | `.tar.zst` | Zstandard | Ignored |
| `tar.gz` | `.tar.gz`, `.tgz` | Deflate | Ignored |

- The output name is matched without regard to case. Any other name gives `.vzip`, so `vaultzip a data.tzst data` would write a `.vzip` called `data.tzst`. Add `--format tar.zst` to get the tar archive.
- An unknown `--format` stops with `Unknown format <name>.` and exit code `1`.
- `.tar.xz` and `.tar.bz2` can be opened but not created, and RAR archives can't be created.
- For `zip` and `vzip`, files that are already compressed by their type, such as JPEG, PNG, MP4, zip and 7z, are stored as they are instead of being compressed again.

### Levels

| Format | `fast` | `normal` | `max` |
|---|---|---|---|
| `vzip` | Zstandard 1 | Zstandard 3 | Zstandard 19 |
| `zip` | Deflate 1 | Deflate 6 | Deflate 9 |
| `7z` | LZMA2 1 | LZMA2 5 | LZMA2 9 |
| `tar.zst` | Zstandard 1 | Zstandard 6 | Zstandard 19 |
| `tar.gz` | Deflate 1 | Deflate 6 | Deflate 9 |

The numbers are the codec's own levels. Any other `--level` value gives `normal`.

### Sources

- Give at least one source. `.vzip` refuses with `There is nothing to add to the archive.`. The other formats would write an empty archive.
- For `.vzip`, a source that can't be read, or a link, is reported as an error and the rest is packed.
- For the other formats, a source that can't be read stops the job with `Can't read <path>: ...`.

### `.vzip` from the command line

The command line has no options for the codec, the cipher or the key strength of `.vzip`. It uses the defaults: Zstandard frames of 4 MiB, one thread per logical core, a trained dictionary when the archive has many small files, and the recommended Argon2id settings. With `-p`, the file names are hidden, and the cipher is AES-256-GCM when the CPU has AES instructions and XChaCha20-Poly1305 otherwise.

### Output

```
Packed <files> files, <MB> MB in <seconds> s (<MB/s> MB/s)[, <n> errors]
  <source>: <error>
```

`<MB>` is the size of the input. The size of the archive and its path aren't printed. The exit code is `1` when a source was skipped, even though the archive was written.

```sh
# A zip at the highest Deflate level
vaultzip a release.zip release --level max

# An encrypted .vzip with hidden file names
vaultzip a project.vzip project -p "<password>"

# The output name picks tar.gz
vaultzip a logs.tgz logs

# Two files at the top of the archive, with no folder around them
vaultzip a photos.vzip pics/a.jpg pics/b.jpg
```

## `inspect`

```
vaultzip inspect [--json] [--password <password>] <archive>
```

Prints a report on an archive without opening the window. It works on every format VaultZip opens. Without `--json` it prints a summary. `notes.tar` here is a 10,240-byte tar archive with one 12-byte file in it:

```console
> vaultzip inspect notes.tar
tar  notes.tar
  size      10240 bytes
  magic     6E 6F 74 65 73 2E 74 78 74 00 00 00 00 00 00 00 (notes.txt.......)
  entries   1 files, 0 folders
  data      12 bytes packed from 12 (100.0%)
  chunks    1
Add --json for the full report.
```

An encrypted archive adds a `key` line with the key derivation and the cipher. Each problem found adds a `warning` line.

With `--json` the full report is printed as JSON with camelCase field names. The real output gives every field its own line. Each object here is folded onto one line to keep it short.

```json
{
  "format": "tar",
  "path": "notes.tar",
  "fileSize": 10240,
  "magicHex": "6E 6F 74 65 73 2E 74 78 74 00 00 00 00 00 00 00",
  "magicAscii": "notes.txt.......",
  "version": null,
  "fields": [
    { "group": "Tar", "label": "Header format", "value": "ustar", "offset": null },
    { "group": "Tar", "label": "Entries", "value": "1", "offset": null },
    { "group": "Tar", "label": "Files", "value": "1", "offset": null },
    { "group": "Tar", "label": "Folders", "value": "0", "offset": null },
    { "group": "Tar", "label": "End-of-archive marker", "value": "at 1024", "offset": 1024 }
  ],
  "encryption": null,
  "regions": [
    { "kind": "header", "offset": 0, "len": 512, "label": "notes.txt (header)" },
    { "kind": "data", "offset": 512, "len": 512, "label": "notes.txt" },
    { "kind": "padding", "offset": 1024, "len": 9216, "label": "End-of-archive blocks and padding" }
  ],
  "chunks": [
    { "index": 0, "entry": "notes.txt", "offset": 0, "headerLen": 512, "packed": 12, "raw": 12, "codec": "store", "level": null, "dictId": null, "hash": null, "encrypted": false }
  ],
  "chunksTruncated": false,
  "totals": { "entries": 1, "files": 1, "dirs": 0, "raw": 12, "packed": 12, "ratio": 1.0, "overhead": 9728 },
  "warnings": []
}
```

Offsets and lengths are in bytes.

| Field | Content |
|---|---|
| `format`, `path`, `fileSize` | The format (`vzip`, `zip`, `7z`, `rar`, `tar`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, `gz`, `zst`, `xz` or `bz2`), the path as you gave it, and the size in bytes. |
| `magicHex`, `magicAscii` | The first 16 bytes as upper-case hex, and as text with `.` for anything that isn't printable. |
| `version` | The format's version when it has one, otherwise `null`. |
| `fields` | Header facts: `group`, `label`, `value` and `offset`. The offset is where the field sits in the file, or `null`. |
| `encryption` | `null`, or the key derivation and cipher settings: `kdf`, `mCostKib`, `tCost`, `pCost`, `saltHex`, `aead`, `nonceHex`, `keyCheckHex`, `namesEncrypted` and `unlocked`. |
| `regions` | The file as a byte map, in offset order and without overlaps: `kind`, `offset`, `len` and `label`. `kind` is `magic`, `header`, `kdf`, `data`, `index`, `trailer`, `padding` or `gap`. |
| `chunks` | The data frames or entries in offset order: `index`, `entry`, `offset`, `headerLen`, `packed`, `raw`, `codec`, `level`, `dictId`, `hash` and `encrypted`. |
| `chunksTruncated` | `true` when the archive has more than 100,000 chunks and the list stops early. |
| `totals` | `entries`, `files`, `dirs`, `raw`, `packed`, `ratio` and `overhead`. `ratio` is `packed` divided by `raw`. |
| `warnings` | Problems found while reading, as sentences. |

**Passwords.** For a `.vzip`, the header, the encryption settings and the frame layout are always reported. The file names and the BLAKE3 hashes that live in the sealed index need the password, so add `--password` to get them. A 7z or RAR archive with hidden file names still gives a report, with a warning that says the names are encrypted.

**Errors.** An error is printed as one sentence, or as `{"error":"..."}` with `--json`, and the exit code is `1`. A wrong password on a `.vzip` gives `That password doesn't open this archive.`

```sh
vaultzip inspect --json notes.tar
vaultzip inspect --json backup.vzip --password "<password>" > backup.report.json
vaultzip inspect --json old.rar
```

`cargo build --workspace` also builds `vzip-inspect`, a tool for `.vzip` files alone: `vzip-inspect [--password <pw>] <file.vzip>` prints the same JSON report.

## `status`

```
vaultzip status
```

Prints what is installed and registered, as JSON, and always exits with `0`. The path and the version here stand in for the real ones, and each file type is folded onto one line:

```json
{
  "installed": true,
  "installDir": "%LOCALAPPDATA%\\Programs\\VaultZip",
  "runningFromInstall": true,
  "version": "<version>",
  "classicMenu": true,
  "win11Menu": false,
  "win11Supported": true,
  "packageReady": true,
  "certTrusted": false,
  "extensions": [
    { "ext": "vzip", "registered": true, "isDefault": true, "currentDefault": "VaultZip" },
    { "ext": "zip", "registered": true, "isDefault": false, "currentDefault": "File Explorer" },
    { "ext": "7z", "registered": true, "isDefault": false, "currentDefault": "7-Zip" }
  ]
}
```

| Field | Content |
|---|---|
| `installed` | VaultZip has an entry in Apps & features. |
| `installDir` | `%LOCALAPPDATA%\Programs\VaultZip`. |
| `runningFromInstall` | The `vaultzip.exe` that ran is the installed copy. |
| `version` | The installed version, or `null`. |
| `classicMenu` | The cascading VaultZip menu is registered. |
| `win11Menu` | The Windows 11 top-level menu is registered. |
| `win11Supported` | This is Windows 11. |
| `packageReady` | `VaultZip.msix` and `VaultZip.cer` are next to `vaultzip.exe` or in the install folder. The Windows 11 menu needs them. |
| `certTrusted` | VaultZip's certificate is in the machine's TrustedPeople store. |
| `extensions` | One entry for each of the 13 file types VaultZip can register, in a fixed order: `ext` without the dot, `registered`, `isDefault`, and `currentDefault`, the name of the app that opens the type now when Windows knows it. |

On macOS and Linux, `status` only reports the folder the app runs from and its version.

```sh
vaultzip status
vaultzip status > status.json
```

## `install`

```
vaultzip install [--win11] [--no-win11] [--no-classic] [--keep]
```

Windows only. Installs VaultZip for the current Windows account without opening the window. `VaultZip-Setup.exe` runs this same command. It needs no admin rights, except for the certificate step of `--win11`. On macOS and Linux it exits with `1` and says that the setting is for Windows.

It does three things:

1. It copies `vaultzip.exe`, `WebView2Loader.dll`, `vaultzip-shell.dll`, `VaultZip.msix` and `VaultZip.cer` from the folder it runs in to `%LOCALAPPDATA%\Programs\VaultZip`.
2. It adds VaultZip to the Start menu and to Apps & features, where its uninstall entry runs `vaultzip --uninstall`.
3. It registers the file types and menus to match the switches, then tells Explorer to refresh.

Without switches, `install` registers every file type VaultZip opens: `.vzip`, `.zip`, `.7z`, `.rar`, `.tar`, `.gz`, `.tgz`, `.zst`, `.tzst`, `.xz`, `.txz`, `.bz2` and `.tbz2`. `.vzip` opens with VaultZip. The other types only get VaultZip in their Open with list, so their default apps stay as they are. `install` adds the cascading VaultZip menu, and it does not add the Windows 11 top-level menu.

| Switch | Meaning |
|---|---|
| `--win11` | Also adds VaultZip to the top-level right-click menu of Windows 11. That needs `VaultZip.msix` and `VaultZip.cer` next to `vaultzip.exe`, and VaultZip's certificate trusted once, for which Windows shows an administrator prompt. When the certificate isn't trusted in the end, the rest is still installed. |
| `--no-win11` | Leaves the Windows 11 menu off, and removes it when it is on. |
| `--no-classic` | Leaves out the cascading VaultZip menu: the one Windows 10 shows, and the one Windows 11 shows under Show more options. |
| `--keep` | Keeps the file types and menus that an existing install has. It is meant for updates, and `--no-classic` has no effect with it. Without `--keep`, or when VaultZip isn't installed yet, `install` goes back to the defaults described above. |

A plain `vaultzip install` turns the Windows 11 top-level menu off when it is on. Add `--win11` to turn it on, or `--keep` to leave it as it is.

Windows 10 has no top-level menu. There, `--win11` can still ask to trust the certificate, but it adds no menu.

The output is one line, then the same JSON as `status`:

```
Installed in <folder>
<JSON>
```

When the install fails, the output is `Install didn't finish: <reason>`, then the JSON, and the exit code is `1`.

[ARCHITECTURE.md](ARCHITECTURE.md#windows-integration) lists the registry keys and the package behind all this.

```sh
vaultzip install
vaultzip install --win11
vaultzip install --keep
vaultzip install --no-classic --no-win11
```

## `--uninstall`

```
vaultzip --uninstall
```

Windows only. Apps & features runs this command for VaultZip. A small window asks whether to remove VaultZip from the PC. After you choose Remove, VaultZip:

- removes the Windows 11 top-level menu,
- removes the registry entries it wrote: the file types, both Explorer menus and the Apps & features entry,
- removes the Start menu shortcut,
- tells Explorer to refresh, and
- deletes `%LOCALAPPDATA%\Programs\VaultZip` a few seconds after it has exited.

Archives and extracted files are not touched. The command takes no other argument. On macOS and Linux the Remove button answers with how to uninstall there: drag the app to the Trash, or use the package manager.

```bat
vaultzip --uninstall
"%LOCALAPPDATA%\Programs\VaultZip\vaultzip.exe" --uninstall
```

## Open an archive in the window

```
vaultzip <archive> [<archive>...]
```

Opens the archive in the window. This is also what Windows runs when you open an archive with VaultZip: `"<exe>" "<archive>"`. When you give several archives, only the first one opens. On macOS, files chosen with Open with arrive as events and are handled the same way.

```sh
vaultzip photos.zip
```

```powershell
vaultzip "$env:USERPROFILE\Downloads\build.vzip"
```

## `context`: the File Explorer actions

```
vaultzip context <verb> [--list <file>] <paths...>
```

File Explorer's VaultZip menus run these commands. They are public, so a script, a shortcut or another file manager can run the same actions. Each verb opens a window and prints nothing.

The paths have to be absolute, and a path that contains a quote character is dropped. When no path is left, VaultZip exits at once. The exit code is `0` in every case.

| Verb | Menu entry | Window | What it does |
|---|---|---|---|
| `extract-here` | Extract here | Small | Extracts each archive into the folder that contains it. Existing files are replaced. |
| `extract-to-folder` | Extract to folder | Small | Extracts each archive the way `x` does without `-o`: into a folder named after it, or into its own folder when everything in it has one top-level folder. |
| `extract-dialog` | Extract files... | Full | Opens the archive and its extract sheet, where you choose the destination. |
| `inspect` | Inspect binary & telemetry | Full | Opens the archive and the inspector. This is not the `inspect` command. |
| `test` | Test for damage | Small | Tests the first archive in the selection and reports what it finds. |
| `open` | Open in VaultZip | Full | Opens the first archive in the window. |
| `compress-vzip` | Add to quick .vzip | Small | Packs the selection into one new `.vzip`, next to the first item. |
| `compress-dialog` | Add to archive... | Full | Opens the Create view with the selection as its sources. |

The small window shows the progress and a Cancel button, and it closes by itself 5 seconds after a successful job.

- The extract verbs, `inspect`, `test` and `open` are offered on archives only, the 13 file types above. `compress-vzip` and `compress-dialog` are offered on any file and on folders.
- The Windows 11 top-level menu has no Test for damage and no Open in VaultZip. Those two are in the cascading menu.
- `compress-vzip` names the archive after the first item. A folder keeps its name, a file loses its last extension, and several items take the name of the folder that contains the first. When that name is taken, VaultZip adds a number, as in `notes (2).vzip`. The archive gets no password and the `normal` level.
- The verbs work in any case. The short forms `extract` (for `extract-to-folder`) and `add` (for `compress-dialog`) have to be lowercase.
- A word after `context` that isn't a verb is ignored, and the paths open in the window.

### `--list`

`--list <file>` reads the paths from a text file instead of the command line. The file is UTF-8 with one path per line. Blank lines are skipped, and a pair of quotes around a line is removed. The same rule applies to these paths: they have to be absolute and exist. VaultZip deletes the file after reading it when it is under `%TEMP%\VaultZip`, which is where the Windows 11 menu writes its own list files.

### Many selected files on Windows

The cascading menu starts one `vaultzip.exe` process per selected item, each with `context <verb>` and one path. VaultZip still runs one job in one window:

1. The first process for a verb in a Windows session becomes the collector. Every later process for the same verb sends it their paths through the named pipe `\\.\pipe\VaultZip-<verb>-<session id>`, then exits without a window.
2. The collector starts the job when 150 ms pass without a new path, and at the latest after 1.5 s.
3. The collector keeps listening. Another right-click on the same verb while the job runs adds its files to that job instead of opening a second window.

The Windows 11 top-level menu needs none of this. It starts one process with the whole selection. When that command line would be longer than 30,000 characters, it writes the paths to a list file and passes `--list <file>`.

```powershell
# What Extract here runs
vaultzip context extract-here "$env:USERPROFILE\Downloads\photos.zip"

# One job for a folder and a file, as when they are selected together
vaultzip context compress-vzip D:\work\project D:\work\notes.txt

# What Add to archive... runs: "add" is a short form of "compress-dialog"
vaultzip context add D:\work\project
```

In the Command Prompt, `%CD%` and `%USERPROFILE%` give absolute paths:

```bat
vaultzip context test "%CD%\photos.zip"
vaultzip context extract-to-folder --list "%TEMP%\selection.txt"
```

### Switches that do without `context`

Four switches run a verb without the word `context`:

| Switch | Same action as |
|---|---|
| `--extract <paths...>` | `context extract-to-folder <paths...>` |
| `--extract-here <paths...>` | `context extract-here <paths...>` |
| `--test <paths...>` | `context test <paths...>` |
| `--add <paths...>` | `context compress-dialog <paths...>` |

These launches don't join up across processes, and they take relative paths too.

## `VaultZip-Setup.exe`

The installer for Windows 10 and 11. It installs for the current Windows account into `%LOCALAPPDATA%\Programs\VaultZip` and needs no admin rights, except for the certificate step of the Windows 11 menu.

```
VaultZip-Setup.exe [/S | --silent] [--win11 | --no-win11]
```

| Argument | Meaning |
|---|---|
| (none) | Shows the setup dialog, with an Install or Update button and Cancel. On Windows 11 it also has a checkbox for the top-level right-click menu. It is ticked for a new install. For an update it shows whether the menu is on now. |
| `/S`, `--silent` | Installs without dialogs and without output. `/silent` and `/verysilent` do the same, and the case doesn't matter. |
| `--win11` | Adds VaultZip to the top-level right-click menu of Windows 11. |
| `--no-win11` | Leaves that menu off, and removes it when it is on. |
| (neither) | Interactive setup follows the checkbox. Silent setup keeps the menu as it is, so a new silent install leaves it off. |

When both `--win11` and `--no-win11` are given, `--win11` wins.

| Exit code | Meaning |
|---|---|
| `0` | VaultZip is installed or updated. |
| `1` | Setup failed: Windows is older than Windows 10, the setup file is damaged, or the install step stopped. Interactive setup shows the reason. |
| `1602` | Cancelled at the first dialog. Silent setup asks nothing, so it never returns this code. |

- Setup unpacks its files to a temporary folder, runs `vaultzip.exe install` from there, and removes the folder. That command gets `--keep` when VaultZip is already installed, `--win11` when the Windows 11 menu should be on, and `--no-win11` when the menu is on now and should go. On a PC without VaultZip, `/S --win11` does the same as `vaultzip install --win11`.
- `--win11` needs VaultZip's certificate to be trusted once. When it isn't, Windows asks with an administrator prompt, in silent mode too. If that is declined, the install finishes without the menu and the exit code is still `0`.
- VaultZip's window needs the Microsoft Edge WebView2 Runtime. When it is missing, setup downloads Microsoft's bootstrapper, checks that it is signed by Microsoft, and runs it. That needs an internet connection. When it fails, the exit code is still `0`, but the window can't open until the runtime is installed.
- Silent setup prints nothing. Run `vaultzip status` to see what was installed.

```bat
VaultZip-Setup.exe /S
VaultZip-Setup.exe /S --win11
VaultZip-Setup.exe /S --no-win11
```

From a batch file:

```bat
VaultZip-Setup.exe /S
if errorlevel 1 echo Setup failed
```

[BUILDING.md](BUILDING.md#installer) explains how the installer is built.

## Where the commands live in the code

| Code | What it holds |
|---|---|
| `crates/ui/src/main.rs` | `main` picks the command. `run_job_cli` is `x`, `t` and `a`, `run_inspect_cli` is `inspect`, `run_install_cli` is `install`, and the `status` arm prints the JSON. |
| `crates/ui/src/launch.rs` | `parse` reads the verbs, `--list` and the short switches. The `pipes` module holds the console output and the named-pipe batching. |
| `crates/ui/web/js/home.js` | What each `context` verb does in the window. |
| `crates/engine/src/create.rs` | The formats and levels of `a`, and the folder rules of `x` without `-o` (with `lib.rs`). |
| `crates/engine/src/inspect.rs` | The report for every format except `.vzip`. |
| `crates/format/src/inspect.rs` | The `InspectReport` schema that the JSON follows. |
| `crates/os-integration/src/lib.rs` | `IntegrationStatus`, the schema of `status`, and the extensions VaultZip registers. |
| `crates/shell-ext/src/logic.rs` | The verbs of the Windows 11 menu, and when it uses `--list`. |
| `crates/setup/src/main.rs` | The installer. |
