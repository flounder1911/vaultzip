# How VaultZip gets its speed

VaultZip is built to keep every core busy while keeping its memory bounded. This page is for developers who want to
know where that comes from: each technique, the file and function it lives in, why it helps, and where it
stops helping. The crate map and the path a job takes are in [ARCHITECTURE.md](ARCHITECTURE.md), and the
`.vzip` byte layout is in [`crates/format/SPEC.md`](../crates/format/SPEC.md). Measured numbers are in
[BENCHMARKS.md](BENCHMARKS.md).

On an 8-core laptop, against WinRAR 7.30 on the same zips, this adds up to extraction 3.7 to 6.3 times
faster, testing 6.9 to 13 times faster, and creation 8.8 to 9.7 times faster when an archive holds many
files. VaultZip pays for it with more memory while a job runs. [BENCHMARKS.md](BENCHMARKS.md) has every
number and the cases where it doesn't win.

Two rules explain almost everything below.

- **Spread the work.** Formats differ in what can be decoded at the same time: a zip entry, a 7z block, a
  `.vzip` frame, or one Deflate stream cut into pieces. VaultZip takes the largest unit a format allows and
  gives one to each core.
- **Spend fewer system calls per file.** For archives of many small files, creating the files costs more
  than decoding them.

## The short version

| Technique | Where | What it removes |
|---|---|---|
| Memory-mapped archive reads | `map` in `crates/engine/src/zipf.rs` | Read calls and buffers between the archive and the decoder |
| Largest-first queue | `par_lpt`, `par_lpt_map` in `crates/engine/src/lib.rs` | Threads waiting behind one chain of big files |
| One core per zip entry, one per 7z block | `zipf.rs`, `sevenz.rs` | Decoding files one after another when they don't depend on each other |
| Parallel Deflate for a huge zip entry | `choose_parallel`, `decode_parallel` in `zipf.rs`; `crates/pinflate` | The single stream that leaves every other core idle |
| zlib-rs behind Deflate | `crates/engine/Cargo.toml` | The scalar default codec, miniz_oxide |
| Direct file creation | `write_with` in `crates/engine/src/lib.rs`; `write_whole` in `crates/format/src/reader.rs` | Existence checks, temporary names and renames for new files |
| Parallel zip creation | `add_to_zip`, `add_big_files` in `crates/engine/src/create.rs` | Compressing files one after another |
| Independent `.vzip` frames in an ordered pipeline | `crates/format/src/writer.rs`, `crates/format/src/reader.rs`, `crates/io-pipeline/src/lib.rs` | Packing and unpacking one file on one core |
| BLAKE3 per frame | `crates/crypto/src/lib.rs` | A separate pass to verify data |

## Memory-mapped zip reads

`map()` in [`crates/engine/src/zipf.rs`](../crates/engine/src/zipf.rs) opens the archive and maps it
read-only with `memmap2::Mmap`. The engine library has two `unsafe` blocks, and both are read-only maps like
this one (the other is in `inspect.rs`). The `SAFETY` comment states the worst case: a program that writes
to the archive during the job can cause CRC errors and nothing more. `open()` wraps the map in a `Cursor`
and hands it to `zip::ZipArchive`. Listing, extraction, testing and rewriting all start with these two
calls, and the whole job shares that one map: every worker reads a slice over the same pages.

**Why it helps.** The archive's bytes stay where the operating system's file cache put them. Reading an
entry is a memory reference, not a `read` call, so:

- There is one copy of the archive in memory, however many threads read it.
- Compressed data needs no buffer of its own. The inflater takes it straight from the map.
- Entries sit at arbitrary offsets, with the central directory at the end of the file. A map makes those
  jumps free, where a file handle would need a seek for each one.

Each worker's only buffer is the 1 MiB `BUF` that carries decompressed bytes to the output file.
`copy_into` in `lib.rs` fills it before each `write_all`.

`inspect_archive` in `crates/engine/src/inspect.rs` maps the file for every format it inspects itself
(`.vzip` goes to the format crate), and `hash_archive` in `crates/ui/src/main.rs` hashes a mapped file
with SHA-256.

**Limits.** Only zip is mapped for extraction and testing. The other formats are read with ordinary file
reads:

- 7z: each block worker opens the archive itself in `run` (`sevenz.rs`), because a `BlockDecoder` in
  `sevenz-rust2` needs exclusive use of its reader.
- tar, gz, xz, bz2 and zst: one stream read from start to end (`reader` in `tarf.rs`). gz, bz2 and zst have
  to be, since each byte depends on the one before it. xz is read the same way but decoded on several
  threads.
- RAR: the `unrar` library reads the archive itself, one entry after another (`rar.rs`).
- `.vzip`: frames are read by offset with `read_exact_at` (`crates/format/src/util.rs`) through one `File`
  handle shared by all workers. A positional read needs no seek, so the handle can be shared.

A map also needs a file the operating system can map. When it can't, `map` fails with
`Can't read the archive: <detail>` and the job stops.

## A largest-first queue across all cores

`par_lpt` and `par_lpt_map` sit at the end of
[`crates/engine/src/lib.rs`](../crates/engine/src/lib.rs). The name comes from longest processing time
first, a standard way to spread a list of unequal jobs over identical workers.

`par_lpt(jobs, init, f)` works like this:

1. Callers hand it a list sorted biggest first.
2. It starts one Rayon task per pool thread, never more than there are jobs. Each task builds its own state
   with `init()`.
3. Each task loops: take the next index from one shared `AtomicUsize`, run `f` on that job, and repeat
   until the list is empty.

There is no per-thread queue and no partitioning of the list. Whichever task asks next gets the biggest
job left.

**Why it helps.** Decoding time grows with the number of bytes, so size is a good estimate of time. With
the list sorted and one shared counter, the ten biggest files start at once on ten threads. The job then
ends close to the time of its single biggest file, which is the best any schedule can do.

The plain alternative gives each thread a contiguous part of the list. Rayon's `par_iter` over a slice
splits the list at an index, again and again, so after sorting the biggest files land in the first part
and the threads that take the later parts run out of work first. The `timed` mode of `xbench` (last
section) still runs that schedule beside the queue, so the difference can be measured.

`par_lpt_map` adds ordering to this. It sorts the indices by a `size` function, runs `par_lpt`, stores each
result in its own slot, and returns the results in the order the jobs were given.

Where it is used:

| Job | Sorted by | Call |
|---|---|---|
| zip extract and test | uncompressed size | `par_lpt` in `zipf.rs` |
| 7z extract and test | block unpacked size | `par_lpt` in `run`, `sevenz.rs` |
| zip create, files over 256 MiB | file size | `par_lpt` in `add_big_files`, `create.rs` |
| zip create, batches of smaller files | file size | `par_lpt_map` in `add_to_zip`, `create.rs` |

**Limits.** The queue spreads files. It can't split one, so a job's single biggest file is its floor unless
the format lets it be cut up (next two sections). Size also stands in for time, which misjudges entries that
were stored without compression: they decode far faster per byte than deflated ones. With fewer files than
threads, the extra threads have nothing to take.

## One core per zip entry, one per 7z block

### zip

In a zip archive every file is its own compressed stream. Decoding one needs nothing from any other, so
`extract` and `test` in `zipf.rs` make each file a job and run the jobs through `par_lpt`.

Each worker's state is a clone of the `ZipArchive` and a private 1 MiB buffer. The clone is cheap: the
central directory is behind an `Arc`, and the reader is a `Cursor` over the shared map. A worker decodes
its entry into that buffer and writes the file itself through `write_with`. Nothing passes between
threads: no channel, no shared output buffer, no lock. Password-protected entries take the same path,
through `by_index_decrypt`.

Work that needs no thread happens once, before the queue starts. Every distinct folder goes into a
`HashSet` and is created one time, and files that exist and won't be overwritten are removed from the list.

Testing runs the same loop with the output discarded.

**Limits.** With many small files, decoding finishes quickly and file creation becomes the cost (see
[Where it stops helping](#where-it-stops-helping)). One huge entry is still one stream, and that is the
next section.

### 7z

A 7z archive stores files in compression blocks. In a solid archive most files share one block and one
LZMA stream, so they have to be decoded in order. Blocks are independent of each other. `run` in
[`crates/engine/src/sevenz.rs`](../crates/engine/src/sevenz.rs), which `extract` and `test` share, makes the
block the unit of work:

1. Collect the blocks that hold wanted files and sort them by unpacked size, largest first.
2. Build a Rayon pool with at most `MEMORY_BUDGET / biggest` threads, where `biggest` is the largest memory
   need among those blocks.
3. Hand the blocks to `par_lpt`. Each worker opens the archive itself, allocates its own 1 MiB buffer and
   decodes its block with a `BlockDecoder`. `for_each_entries` gives it the files of that block one after
   another, and the worker writes each one or, when testing, counts its bytes.

**Why the memory budget.** Each block decoder allocates its own LZMA or LZMA2 dictionary, and
`block_memory` works out how big that is from the coder properties in the archive. Ten decoders that hold a
1 GiB dictionary each need 10 GiB, so the pool shrinks to fit in `MEMORY_BUDGET` (6 GiB). One decoder never
gets more than `MEMORY_LIMIT_KB` (2 GiB; the code comment notes that 7-Zip's own maximum is 1.5 GiB), and an
archive that asks for more is refused with an explanation.

**Why it helps.** Solid 7z is the common case, and there the file count doesn't matter: all files in a block
are one stream. Splitting by block is the most this format allows.

**Limits.**

- A solid archive usually has one block. Then all of it decodes on one core, whatever the machine has.
- Each block decodes on one thread. `run` passes `per_block` threads to the decoder, but `sevenz-rust2`
  uses several threads inside an LZMA2 block only when no memory limit is set, and VaultZip always sets one.
- Empty files belong to no block. They are written one by one after the parallel pass.

## Parallel Deflate for one huge zip entry

A Deflate stream can't simply be cut in two. Each match refers back up to 32 KiB into data that has to be
decoded already, so one entry decodes on one core. A single multi-gigabyte entry in a zip is the classic
long pole: every other thread finishes, and the job waits for one core.

### Which entries take it

`choose_parallel` in `zipf.rs` sends an entry to the all-cores decoder only when all three of these hold:

- Its method is Deflate and it isn't encrypted (`BigEntry::of`).
- It is at least `PARALLEL_MIN` packed: 64 MiB, or 1 MiB in test builds.
- It holds at least a fair share of the job's compressed data: the packed size of all entries divided by
  the thread count.

The last rule keeps the overhead away from archives that don't need it. An entry that isn't the long pole
decodes fine beside the others. Extraction and testing both use it.

### What the engine does

`decode_parallel` finds the entry's raw compressed bytes through its local file header (`entry_bytes`) and
hands them to `vaultzip_pinflate::inflate` with the expected output size, the cancel flag and a sink that
receives the decoded output in order. `extract_parallel` routes that sink into `write_with`, so the entry
takes the same safe write path as every other file. Testing discards the output.

The decoder in [`crates/pinflate`](../crates/pinflate) works like this:

1. Split the compressed stream into chunks, sized so that each holds about 1 MiB of output, and give the
   chunks to a thread pool of its own.
2. In each chunk, a finder (`finder.rs`) looks for the likely start of a Deflate block: a dynamic-Huffman
   header that validates completely, or a stored block whose length check adds up.
3. Each worker decodes speculatively from that start. A match that reaches back into the previous 32 KiB,
   which that thread hasn't seen, is written as a two-byte marker instead of being copied.
4. A stitcher on the calling thread (`parallel.rs`) takes the chunks in order. Once the real 32 KiB before
   a chunk is known, the markers are replaced with window bytes and the output goes to the sink in order.
5. A speculative chunk is used only if it starts exactly where the previous chunk really ended. Otherwise
   that part is decoded serially from the true position.

Memory stays bounded: about two chunks per worker are decoded ahead of the output, and the output that may
pile up before workers pause has a cap.

The idea is published. [rapidgzip](https://github.com/mxmlnkn/rapidgzip) uses the same scheme for gzip
files, and its [paper](https://doi.org/10.1145/3588195.3592992) generalizes the one in the pugz paper.
`vaultzip-pinflate` applies it to the raw Deflate stream of a zip entry.

### The safety net

Speculative decoding can produce wrong bytes, so the engine never trusts it. `decode_parallel` accepts a
result only when its length equals the size in the zip headers and its CRC-32 equals theirs. Anything else
means "do it the ordinary way":

- The bytes already counted as progress are subtracted again.
- The file the fast path started is removed by `write_with`.
- The ordinary single-threaded decoder decodes the entry a second time, and it alone decides whether the
  data is damaged.

The fast path can make a job faster and can never change its result. Cancel and write errors pass through
unchanged.

The test `big_entry_parallel_decode_and_bad_crc` in `crates/engine/src/tests.rs` checks this. It flips the
stored CRC of a big entry in both headers, then expects testing to report the entry as damaged and
extraction to leave no file behind.

**Limits.**

- Only plain Deflate entries qualify. An encrypted huge entry, or one stored with another method, decodes
  on one core.
- An entry below the thresholds is left alone, even when it is the last one running.
- A wrong guess costs time. That part of the entry is decoded again from the true position.
- A stream made only of fixed-Huffman blocks has no block start the finder can check, so it decodes on one
  thread, like a stream that fits in one chunk.

On the benchmark's one-big-file zip, a single 978 MB Deflate entry, the test finishes in 0.43 s on 8 cores
and 16 threads, about 2.3 GB of output a second. WinRAR, decoding the same stream on one core, takes 3.21 s.

## Fast codecs where the time goes

### zlib-rs for Deflate

Outside the all-cores decoder, every Deflate byte VaultZip reads or writes goes through zlib-rs. The choice
is one line in [`crates/engine/Cargo.toml`](../crates/engine/Cargo.toml): the `zip` crate is built with the
feature `deflate-flate2-zlib-rs`, which turns on `flate2`'s `zlib-rs` backend. zlib-rs is a Rust port of
the zlib-ng code and keeps its SIMD paths, among them Adler-32 in AVX2 and CRC-32 with `PCLMULQDQ` on
x86-64.

Cargo unifies the features of a crate for everything that uses it in a build, so the engine's own `flate2`
dependency gets the same backend. That covers reading gzip and tar.gz files (`tarf.rs`), creating tar.gz
files (`create_tar` in `create.rs`) and every Deflate entry in a zip.

One thing to know before changing that line. miniz_oxide, flate2's default backend, stays listed in
`Cargo.lock`, because the engine's own `flate2` dependency turns on its feature. flate2 compiles that
backend only when no zlib-style backend is enabled, so zlib-rs is the one that runs. Change the `zip`
feature to another Deflate backend and every Deflate path in the engine changes with it.

### zstd, LZ4 and store for .vzip

[`crates/codec/src/lib.rs`](../crates/codec/src/lib.rs) compresses one frame per call. Three codecs exist:
zstd at level 3 by default, LZ4 for when speed matters more than size, and store.

`compress_auto` saves time on data that won't shrink:

- `looks_compressible` measures the byte entropy of up to 16 slices of 4 KiB spread through the frame (of
  the whole frame when it is 64 KiB or smaller). Above about 7.6 bits per byte, the frame is stored without
  a compression attempt.
- When compression doesn't make the frame smaller, the frame is stored anyway.
- With smart store on (the default), the `.vzip` writer stores media and archive file types up front, by
  file name (`is_media_name` in `crates/format/src/util.rs`), and zip creation does the same with its own
  list (`is_precompressed` in `create.rs`).

A zstd dictionary helps small files without a shared stream. With the zstd codec and the dictionary option
on (the default), when at least 32 files that are neither empty nor media are smaller than 64 KiB, the
writer trains a dictionary of at most 112 KiB (`train_dictionary`), and every frame of such a file
compresses against it. The frames stay independent, so small, similar files compress better than they would
alone, and still decode one per core.

## Creating files quickly

For an archive of many small files, the file system costs more than the decoder. Creating a file is a
kernel call, and the usual safe recipe (check that the target exists, write to a temporary name, rename
over the target) turns one file into several operations. `write_with` in
[`crates/engine/src/lib.rs`](../crates/engine/src/lib.rs) cuts that down for the common case, where nothing
is in the way:

1. **Create the file under its real name with `create_new`.** That is one call, and for a new file it is the
   whole job: no temporary name, no existence check, no rename.
2. **Make the folder only when it's missing.** If the create fails with `NotFound`, `create_dir_all` makes
   the parent folder and the create is retried. The folder is never checked for files that go well; the code
   comment says that checking it for every file cost about a tenth of the extraction time.
3. **Use a temporary name only to replace something.** If the file exists (`AlreadyExists`), the data goes
   to `<name>.vaultzip-part` (`part_path`) and is renamed over the target once it is complete. A failed or
   cancelled job never damages the file that was there.
4. **Reserve big files up front.** For files over the 1 MiB buffer, `set_len` reserves the size before the
   first write, which keeps the file in few fragments. The reservation is capped at 1 GiB (`PREALLOC_MAX`)
   because the size comes from the archive, and it is trimmed afterwards if less was written.
5. **Set the time on the open handle, then close.** `set_modified` runs before the handle is dropped, so no
   file is opened a second time.

On any error, whatever the call created is removed again.

`copy_into` fills the worker's 1 MiB buffer before each write, so a file of 50 MiB takes about fifty
writes, and it checks the cancel flag between buffers.

The `.vzip` reader makes the same trade in `write_whole` and `create_new_file`
([`crates/format/src/reader.rs`](../crates/format/src/reader.rs)). A file that fits in one frame (up to the
chunk size, 4 MiB by default) is decoded, hashed and written by the worker itself, straight to its real
name. A file spread over several frames is written in order by the sink thread, through a `PartFile` named
`<name>.vzip-part`, and renamed into place at the end. RAR is the exception: `unrar` writes the file itself,
so `rar.rs` always unpacks to a part file first.

## Creating archives on all cores

### zip

Deflate compresses one stream on one core, and each zip file is one stream. So the way to use every core
is to compress several files at once. `add_to_zip` in
[`crates/engine/src/create.rs`](../crates/engine/src/create.rs) picks one of three routes for each file:

| File | Route | Memory |
|---|---|---|
| Up to 256 MiB (`LARGE`; 1 MiB in test builds) | Batches of up to 512 MiB of input (`BATCH`). `par_lpt_map` compresses each file on its own thread. | The compressed output of one batch, until it is appended |
| Over 256 MiB | `add_big_files`: one thread per file, largest first, into a temporary one-file zip | One 1 MiB buffer per thread |
| Any size, with a password | One file at a time with `stream_file` | One buffer |

For the batches, a worker builds the entry with `zip::ZipFileBuilder`, which keeps the compressed bytes in
memory. The calling thread then appends the entries of the batch in their original order with
`add_prepared_file`. That method copies the bytes as they are, so nothing is compressed twice.

`add_big_files` keeps memory flat. `stream_file` compresses each big file into a temporary zip under
`VaultZip` in the system temp folder (`%TEMP%\VaultZip` on Windows), and `raw_copy_file` then copies the
compressed entry into the output with no second compression. The temporary zip is deleted as soon as it is
copied, the folder is removed when the function returns, and only the files in flight take temporary space.

A password leaves no parallel route. The `zip` crate encrypts only while it writes an entry into the
archive, and `ZipFileBuilder`, the type behind the batch route, refuses options that ask for encryption.

**Limits.**

- A zip that holds one file far larger than the rest compresses on one core for as long as that file takes.
- An encrypted zip is written one file at a time.
- The batch route holds the compressed output of a batch in memory until it is appended.

### 7z, tar.zst and tar.gz

Creating a 7z uses LZMA2 with a thread per core (`Lzma2Options::from_level_mt` in `create_7z`). The input
is cut into independent chunks of 16 MiB (or the dictionary size when that is larger), which is what lets
LZMA2 use several threads. tar.zst and tar.gz are single streams, and `create_tar` writes their files one
after another.

## The .vzip format: independent frames

The other formats bound what can run at once: zip by the file, 7z by the block, gzip to one stream. `.vzip`
is built so that nothing does ([`crates/format/SPEC.md`](../crates/format/SPEC.md)).

A frame is one chunk of a file, up to the chunk size (4 MiB by default). Each frame is compressed on its
own and has its own 64-byte header with its codec and level. Its BLAKE3 hash is in the index and, in an
unencrypted archive, repeated in the frame header. In an encrypted archive each frame is sealed with its
own nonce, derived from a base nonce in the archive header and the frame's number. No frame refers to any
other, so any number of them can be compressed or decoded at the same time, in any order. One huge file
spreads over every core as easily as many small ones.

### Unpacking and testing

`Archive::extract_to` in `reader.rs` runs `map_ordered` over a `Walker` that yields one job per frame, in
index order. For each job a worker runs `decode_frame`, which:

1. reads the frame at its offset and checks its header against its checksum and against the index;
2. opens the AEAD seal, when the archive is encrypted;
3. decompresses the frame (`vaultzip_codec::decompress`);
4. hashes the raw bytes with BLAKE3 and compares them with the frame's hash.

A frame that is a whole file is written by the same worker (`write_whole`). The frames of a larger file are
written in order by the sink thread, which hashes the file as it goes and checks the whole-file hash at the
end. `Archive::test` runs the same pipeline with the output discarded.

### Packing

`write_archive` in [`crates/format/src/writer.rs`](../crates/format/src/writer.rs) runs the same pipeline
the other way round:

- The feeder (`Source`) reads each file in chunks and hashes the whole file as it reads.
- A worker hashes each chunk, compresses it or stores it, seals it when a password is set, and puts the
  64-byte frame header in front.
- The sink writes the frames in order through a 1 MiB `BufWriter` and records each frame's offset for the
  index.

The index, an optional name listing and the trailer follow, each written in one piece.

### The ordered pipeline

`map_ordered` and `run_ordered` in
[`crates/io-pipeline/src/lib.rs`](../crates/io-pipeline/src/lib.rs) share one core (`core`) made of three
parts:

- A feeder thread reads the input and hands out items.
- One worker thread per logical core runs `work` on each item.
- The sink runs on the calling thread.

At most `queue_depth` items are in flight (read but not yet handed to the sink), so memory stays near
`chunk_size × queue_depth × 2` however large the archive is. For `.vzip`, `pipe_cfg` and `queue_depth` set
that to two chunks per thread, lowered to fit about 384 MiB of input when the chunk size is large, but
never below one chunk per thread. Workers finish out of order. The sink keeps the results that are ahead
of their turn in a map and releases them strictly in input order.

The order is what keeps the format simple. Frames land in the file in index order in one pass, nothing
seeks back, and every offset is known as it is written, so the index is complete when the data ends.

A panic inside `work` is caught and reported as that item's error, and the sink notices the cancel flag
within 20 ms. Release builds abort on a panic, so the first part only shows up in debug and test builds.

**Limits.** Independent frames give up the shared compression window. A frame can't use the content of the
frame before it, so files much larger than the chunk size may compress less tightly than in a solid archive.

### BLAKE3

BLAKE3 ([`crates/crypto/src/lib.rs`](../crates/crypto/src/lib.rs)) is a fast hash built to be split: it
processes input in chunks that are combined in a tree, which suits both SIMD and threads. VaultZip uses the
plain single-threaded hasher, and takes its parallelism from the frames:

- Each frame is hashed inside the worker that decoded or compressed it, from bytes already in memory. The
  hashing of one frame overlaps with the work on the next.
- Verification needs no pass of its own. Testing a `.vzip` is the same decode-and-hash pipeline with the
  output discarded.
- A damaged frame fails its own hash check as soon as it is decoded, so damage is found while decoding,
  not after the whole file is written.

## Where it stops helping

- **Creating files on Windows.** Each new file is a kernel call, and the file system can only create them
  so fast. An archive of tens of thousands of small files therefore takes time that no decoder can give
  back. Direct file creation is what VaultZip does about it. The attempts that didn't work are in the next
  section.
- **One stream that wasn't split.** A Deflate entry below the thresholds above, an encrypted huge entry, a
  solid 7z, a RAR file and a tar.gz each decode as one stream on one core. xz is the only compressed tar
  that VaultZip decodes on several threads (`XzReaderMt` in `tarf.rs`).
- **Formats read in order.** tar, gz, bz2 and zst are decoded in sequence, because each byte depends on
  the one before. RAR is decoded one entry per `unrar` call, one after another (`rar.rs`).
- **Compressing a single stream.** A zip or a tar.gz that holds one huge file is one core's work for as long
  as that file takes.

## Things that did not help

Each of these was tried and measured. None made a job measurably faster, so none of it is in the source.

| Tried | What it was meant to remove |
|---|---|
| The mimalloc allocator | Allocation cost. VaultZip uses Rust's default allocator: the workspace declares no `#[global_allocator]`. |
| More threads for file creation | The wait for the file system. It only helps while the CPU, not the file system, sets the pace (see the first limit above). |
| Closing files on a background thread | The close call at the end of each file, so the worker could start the next one sooner |
| Opening files relative to a folder handle (`NtCreateFile`) | Walking the full path for every file |
| Setting the timestamp before writing the data | A separate update of the file's time after the last write |

## Measuring it yourself

Three tools in the repository measure this. None of them ships with the app.

- `xbench` (`crates/engine/examples`) runs jobs through the engine and prints timings. The comment at the
  top of `common/xbench_core.rs` lists the modes. `w` measures the floor for file creation by writing a
  zip's files as zeros: `empty` creates them only, `plain` writes the data, and `mtime` also sets the
  time. `timed <zip> <seconds> old|new` decodes for a fixed time and prints how many bytes came out, with
  the old chunked Rayon schedule (`old`) or the largest-first queue (`new`).
- `bench` (`crates/io-pipeline/examples`) measures the pipeline's own overhead: it feeds `run_ordered` a
  generated stream of constant bytes and prints the throughput.
- `vaultzip-bench` (`bench/`, a separate Cargo project that runs on Windows) times `vaultzip.exe` against
  WinRAR and Windows tar on the same archives and draws the charts in `docs/bench/`.
  [BENCHMARKS.md](BENCHMARKS.md) has the method and the commands.

```sh
cargo run --release -p vaultzip-engine --example xbench -- timed archive.zip 5 old
cargo run --release -p vaultzip-io-pipeline --example bench
```

Every job also records per-chunk and per-file timings, which stay on the machine. See
[Telemetry](ARCHITECTURE.md#telemetry).
