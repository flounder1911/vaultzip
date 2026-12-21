# Benchmarks

How fast VaultZip extracts, tests and creates zip archives compared with WinRAR and with the
`tar` that ships with Windows, and what each program costs in CPU time and memory while it works.
Every number here comes from `results.csv` in [`docs/bench`](bench), and every chart and table is
generated from that file by the harness in [`bench/`](../bench).

Why VaultZip is faster is explained in [TECHNIQUES.md](TECHNIQUES.md).

## The machine

One laptop, plugged in:

- Intel Core i7 laptop processor, 8 cores and 16 threads (11th generation)
- 32 GB of RAM
- NVMe SSD, NTFS
- Windows 11

## The programs

| Program | Version | How it was run |
|---|---|---|
| VaultZip | 1.0.0 (this repository) | `vaultzip.exe x`, `t` and `a` (the command line in [CLI.md](CLI.md)) |
| WinRAR | 7.30 x64 | `WinRAR.exe x`, `t` and `a -afzip`, with `-ibck` (no window) |
| Windows tar | bsdtar 3.8.9 (libarchive 3.8.9), part of Windows 11 | `tar.exe -xf` and `tar.exe -a -cf` |

Windows tar has no command that checks an archive's checksums, so it is not in the test results.

## The data

Four folders of public software that were already on the machine. No personal files were used.

| Name | What it is | Files | Size |
|---|---|---:|---:|
| Source code | Open-source Rust libraries (source of crates from crates.io) | 27,755 | 643 MB |
| Toolchain with docs | A Rust toolchain with its offline HTML documentation: many small files and a few large ones | 66,074 | 1,404 MB |
| Large binaries | A Rust compiler toolchain without documentation: mostly large executables and libraries | 210 | 937 MB |
| One big file | A C/C++ compiler toolchain (MinGW-w64) packed into a single `.tar` file | 1 | 978 MB |

The archives every program reads were made once by WinRAR (zip, Deflate, normal level), so all
three programs read exactly the same files. The one-big-file zip holds a single Deflate stream, the
case that a one-thread-per-file design cannot speed up.

## Method

- Each measurement is one warm-up run followed by 5 timed runs (3 for creating), and the charts show
  the median. The programs take turns within each round, so slow drift in the machine's state
  affects all of them alike.
- The archive is read from the file cache (warm cache), which is the usual case right after a
  download or a copy. The output folder is deleted before each run and is not timed.
- Every extraction is checked: the output must have the same number of files and the same total
  bytes as the original folder, or the run counts as failed. Every zip a program creates is
  unpacked again by a different program and checked the same way: WinRAR checks VaultZip's zips,
  and VaultZip checks the others.
- Time is wall-clock time from starting the program to its exit. CPU time is user plus kernel time
  of the process, summed over all its threads. Peak memory is the process's peak working set and
  peak private bytes, read with `GetProcessTimes` and `GetProcessMemoryInfo` after it exits.
- VaultZip reads archives through a memory map. Pages of a mapped file count toward the working set
  but are file cache that Windows can drop at any time; the private bytes chart leaves them out.

## Results

Each chart follows your GitHub theme. The tables under them hold the same medians; all of them
are in [`summary.md`](bench/summary.md), generated from [`results.csv`](bench/results.csv).

### Extracting a zip

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="bench/extract-time-dark.svg">
  <img alt="Bar chart of seconds to extract each zip. VaultZip is 3.7 to 6.3 times faster than WinRAR: source code 3.86 s against 14.4 s, toolchain with docs 7.54 s against 30.2 s, large binaries 0.51 s against 3.23 s, one big file 0.57 s against 3.49 s." src="bench/extract-time.svg">
</picture>

| Data | VaultZip | WinRAR | Windows tar | VaultZip vs WinRAR |
|---|---:|---:|---:|---|
| Source code | 3.86 s | 14.4 s | 9.42 s, incomplete | 3.7x faster than WinRAR |
| Toolchain with docs | 7.54 s | 30.2 s | 19.2 s | 4.0x faster than WinRAR |
| Large binaries | 0.51 s | 3.23 s | 1.52 s | 6.3x faster than WinRAR |
| One big file | 0.57 s | 3.49 s | 1.62 s | 6.1x faster than WinRAR |

VaultZip is 3.7 to 6.3 times faster than WinRAR on every set. The gap is widest on big files, where
the all-cores Deflate decoder works on one stream with every core.

Windows tar is marked *incomplete* on the source-code set: one file in it, a test archive whose name
contains an emoji, was skipped every time ("Archive entry has empty or unreadable filename") and tar
exited with an error. Its time is shown, but it did not finish the job.

### Testing a zip

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="bench/test-time-dark.svg">
  <img alt="Bar chart of seconds to test each zip. VaultZip is 6.9 to 13 times faster than WinRAR: source code 0.14 s against 1.87 s, toolchain with docs 0.46 s against 5.72 s, large binaries 0.41 s against 2.88 s, one big file 0.43 s against 3.21 s." src="bench/test-time.svg">
</picture>

| Data | VaultZip | WinRAR | Windows tar | VaultZip vs WinRAR |
|---|---:|---:|---:|---|
| Source code | 0.14 s | 1.87 s | n/a | 13.2x faster than WinRAR |
| Toolchain with docs | 0.46 s | 5.72 s | n/a | 12.4x faster than WinRAR |
| Large binaries | 0.41 s | 2.88 s | n/a | 6.9x faster than WinRAR |
| One big file | 0.43 s | 3.21 s | n/a | 7.5x faster than WinRAR |

Testing reads and decompresses every file and checks its CRC without writing anything, so it shows
the decoding speed alone: 6.9 to 13 times faster than WinRAR.

### Creating a zip

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="bench/create-time-dark.svg">
  <img alt="Bar chart of seconds to create each zip. VaultZip is 9.7 times faster than WinRAR on source code (1.44 s against 13.9 s) and 8.8 times on the toolchain with docs (6.12 s against 53.8 s), about even on large binaries (6.19 s against 6.57 s), and 1.5 times slower on one big file (10.7 s against 7.20 s)." src="bench/create-time.svg">
</picture>

| Data | VaultZip | WinRAR | Windows tar | VaultZip vs WinRAR |
|---|---:|---:|---:|---|
| Source code | 1.44 s | 13.9 s | 4.89 s, failed | 9.7x faster than WinRAR |
| Toolchain with docs | 6.12 s | 53.8 s | 29.4 s | 8.8x faster than WinRAR |
| Large binaries | 6.19 s | 6.57 s | 19.2 s | 1.1x faster than WinRAR |
| One big file | 10.7 s | 7.20 s | 22.6 s | 1.5x slower than WinRAR |

With many files VaultZip compresses them on all cores at once and is 8.8 to 9.7 times faster. The
large-binaries set is a handful of very big files, so there is less to spread out and the two are
about even. **WinRAR wins the one-big-file case**: it compresses that one file on several cores at once
(it used 23 to 28 seconds of CPU time in 7.2 seconds), while VaultZip compresses each file on a single core
(10.6 seconds of CPU time in 10.7). VaultZip also writes a file this big twice, first to a temporary zip
beside the archive and then into the archive, which keeps its memory flat at the cost of extra disk writes.

The archives each program made, at the normal level:

| Data | VaultZip | WinRAR | Windows tar |
|---|---:|---:|---:|
| Source code | 95 MB | 94 MB | failed |
| Toolchain with docs | 370 MB | 358 MB | 364 MB |
| Large binaries | 246 MB | 237 MB | 239 MB |
| One big file | 277 MB | 268 MB | 270 MB |

VaultZip's zips are 1 to 4% larger than WinRAR's at the same level, because its Deflate
implementation (zlib-rs, level 6) trades a little size for speed. Windows tar *failed* on the
source-code set: the emoji file name stopped it and it wrote no archive.

### CPU time

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="bench/cpu-time-dark.svg">
  <img alt="Bar chart of CPU seconds used while extracting. VaultZip uses 1.6 times less CPU time than WinRAR on source code (9.03 s against 14.1 s), 1.2 times less on the toolchain with docs (23.8 s against 29.3 s), and about the same on large binaries and one big file." src="bench/cpu-time.svg">
</picture>

| Data | VaultZip | WinRAR | Windows tar | VaultZip vs WinRAR |
|---|---:|---:|---:|---|
| Source code | 9.03 s | 14.1 s | 9.08 s, incomplete | 1.6x less CPU time than WinRAR |
| Toolchain with docs | 23.8 s | 29.3 s | 18.5 s | 1.2x less CPU time than WinRAR |
| Large binaries | 3.27 s | 3.22 s | 1.52 s | about the same as WinRAR |
| One big file | 3.44 s | 3.47 s | 1.61 s | about the same as WinRAR |

CPU time is the work done, summed over all cores. On the sets with many files VaultZip does 1.2 to
1.6 times less work than WinRAR; on big files it does the same amount. So the speed comes from
spreading the work over more cores at once, not from burning more of it. Windows tar does the least
work of all, on one core, and takes 2 to 3 times longer than VaultZip.

### Memory while extracting

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="bench/peak-private-dark.svg">
  <img alt="Bar chart of peak private memory while extracting. VaultZip uses more than WinRAR: 46 MB against 8.5 MB on source code, and 239 to 302 MB against 8.5 MB on the larger sets." src="bench/peak-private.svg">
</picture>

| Data | VaultZip | WinRAR | Windows tar | VaultZip vs WinRAR |
|---|---:|---:|---:|---|
| Source code | 46 MB | 8.5 MB | 8.1 MB, incomplete | 5.4x more memory than WinRAR |
| Toolchain with docs | 239 MB | 8.6 MB | 12 MB | 27.8x more memory than WinRAR |
| Large binaries | 287 MB | 8.5 MB | 1.4 MB | 33.7x more memory than WinRAR |
| One big file | 302 MB | 8.5 MB | 1.4 MB | 35.5x more memory than WinRAR |

**VaultZip uses more memory than WinRAR while it works.** Private bytes are memory the program
allocated for itself. VaultZip runs up to one file per core, each with its own 1 MiB buffer, and the
all-cores Deflate decoder keeps a few chunks of output in flight per core so that no core waits.
For this release the decoder's limits were measured and lowered: on the one-big-file set its peak
dropped from 737 MB to 302 MB with no loss of extraction speed. The memory is given back as soon as
the job ends.

The working set, which is what Task Manager shows by default, is higher still, because it also
counts the memory-mapped archive. Those pages are file cache that Windows can drop at any time:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="bench/peak-memory-dark.svg">
  <img alt="Bar chart of peak working set while extracting. VaultZip 146 to 557 MB, WinRAR 25 MB, Windows tar 6 to 17 MB. VaultZip's figure includes the memory-mapped archive, which is file cache." src="bench/peak-memory.svg">
</picture>

| Data | VaultZip | WinRAR | Windows tar | VaultZip vs WinRAR |
|---|---:|---:|---:|---|
| Source code | 146 MB | 25 MB | 13 MB, incomplete | 5.9x more memory than WinRAR |
| Toolchain with docs | 501 MB | 25 MB | 17 MB | 20.2x more memory than WinRAR |
| Large binaries | 462 MB | 25 MB | 6.2 MB | 18.7x more memory than WinRAR |
| One big file | 557 MB | 25 MB | 6.1 MB | 22.6x more memory than WinRAR |

## Footprint

| | VaultZip | WinRAR |
|---|---:|---:|
| Installed size | 12.0 MB | 9.6 MB |
| Window open and idle, private bytes | 146 MB | 8.2 MB |
| Window open and idle, working set | 347 MB | 37 MB |
| Processes while the window is open | 5 | 1 |
| Network connections | none | none |
| Runs at startup or in the background | nothing | nothing |

The idle figures are medians of 3 runs, measured 10 seconds after the window opened, summed over the
program and every process it started (`vaultzip-bench idle`).

**The open window is VaultZip's heaviest part.** Its interface is HTML drawn by Microsoft Edge
WebView2, which runs its own browser, renderer and utility processes; WinRAR's window is a single
classic Win32 process. VaultZip starts WebView2 with its GPU and network services inside the browser
process and with features it doesn't use turned off, which cut its idle memory by a third (from
221 MB and 7 processes to 146 MB and 5). The WebView2 runtime itself is part of Windows 11 and shared
with other apps, so it is not counted in the installed size.

Nothing of VaultZip runs when its window is closed: the File Explorer menu entries only start
`vaultzip.exe` when you pick one, and the command line (`vaultzip x`, `t`, `a`) never opens a window
or starts WebView2 at all.

## What these numbers don't show

- One machine. A desktop with more cores widens VaultZip's lead on large archives; a machine with
  2 cores narrows it. A hard disk instead of an SSD makes everything slower and favors no one.
- Warm cache only. With a cold cache the first read of the archive comes from the disk for every
  program.
- Zip only. `.vzip`, 7z and tar archives go through other code paths in VaultZip and are not
  compared here.

## Run it yourself

The harness is Windows-only. It needs a build of VaultZip and WinRAR installed.

```sh
cd bench
cargo build --release
target/release/vaultzip-bench run --vaultzip <path>\vaultzip.exe --winrar "C:\Program Files\WinRAR\WinRAR.exe" \
  --work <scratch folder> --out results.csv --reps 5 --ops extract,test \
  --dataset source dir <folder> --dataset docs dir <folder> \
  --dataset binaries dir <folder> --dataset onefile tar <folder>
target/release/vaultzip-bench run ... --reps 3 --ops create ...
target/release/vaultzip-bench idle --vaultzip <path>\vaultzip.exe --winrar "C:\Program Files\WinRAR\WinRAR.exe" \
  --work <scratch folder> --out results.csv
target/release/vaultzip-bench chart --results results.csv --datasets ../docs/bench/datasets.tsv --outdir ../docs/bench
```

`--dataset <name> tar <folder>` packs the folder into one `.tar` first. The scratch folder needs
free space for the archives plus one extracted copy of the largest dataset.
