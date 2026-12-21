# Link helpers (Windows GNU toolchain only)

Two prebuilt files that the Windows build passes to the linker (`crates/engine/build.rs`,
`crates/ui/build.rs`, `crates/setup/build.rs`). They are not used on macOS or Linux.

| File | What it is | Why it is here |
|---|---|---|
| `libpthread.a` | An unchanged copy of `libwinpthread.a`, the static winpthreads library from MinGW-w64 (taken from the WinLibs GCC 16.2.0 UCRT POSIX build). | The bundled `unrar` C++ code links with `-lpthread`. Without this file the linker picks MinGW's DLL import library, and `vaultzip.exe` would then need `libwinpthread-1.dll` beside it. With it, the thread library is linked in statically. |
| `default-manifest.o` | An empty object file. | MinGW links its own default application manifest from a file with this name. Ours is found first, so the program ends up with exactly one manifest (VaultZip's own, which turns on Common Controls 6). Two manifests make the program fail to start with error 0xc0000139. |

winpthreads is part of the mingw-w64 project and is distributed under an MIT-style license: see
<https://github.com/mingw-w64/mingw-w64/blob/master/mingw-w64-libraries/winpthreads/COPYING>.
