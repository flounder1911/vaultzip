# Third-party notices

VaultZip's own code is under the [MIT License](LICENSE). It is built with libraries made by other
people, and each of them keeps its own license. All of them can be used for free, in commercial
software too. This page lists the ones that ask for something beyond keeping their notice.

## UnRAR

VaultZip opens RAR archives with the UnRAR source code by Alexander Roshal, which comes with the
`unrar_sys` crate. VaultZip doesn't change that code. Its license has one limit, and it applies to
everyone who uses VaultZip's RAR support in their own software:

> UnRAR source code may be used in any software to handle RAR archives without limitations free of
> charge, but cannot be used to develop RAR (WinRAR) compatible archiver and to re-create RAR
> compression algorithm, which is proprietary. Distribution of modified UnRAR source code in separate
> form or as a part of other software is permitted, provided that full text of this paragraph,
> starting from "UnRAR source code" words, is included in license, or in documentation if license is
> not available, and in source code comments of resulting package.

This is why VaultZip opens RAR archives but doesn't create them. The rest of VaultZip doesn't use
UnRAR. If you don't want this limit in your version, take out `crates/engine/src/rar.rs`, the calls to
it and the `unrar` dependency.

`third_party/unrar` is a patched copy of the `unrar` crate, the Rust code that calls UnRAR. It is
under MIT or Apache-2.0, and both license files are in that folder.

## Mozilla Public License 2.0

`cssparser`, `cssparser-macros`, `dtoa-short`, `option-ext` and `selectors` come in through Tauri and
are used unchanged. The MPL-2.0 covers their own files: if you change one of those files and publish
the result, share that file's source. It asks nothing of the rest of your code.

## Files in the installers

- `VaultZip-Setup.exe` carries `WebView2Loader.dll`, from Microsoft's WebView2 SDK.
- The Linux `.AppImage` carries copies of the GTK and WebKitGTK libraries it needs to run, taken from
  Ubuntu. They are mostly under the LGPL. The `.deb` and `.rpm` use the ones on your system.

## Everything else

The other libraries are under MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, bzip2 or similar licenses.
They ask you to keep their copyright notice and license text. To see each library with its license:

```sh
cargo tree --workspace --target all --prefix none --format "{p} {l}"
```
