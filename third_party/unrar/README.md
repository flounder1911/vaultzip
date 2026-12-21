# unrar 0.5.8, patched

A copy of the [`unrar`](https://crates.io/crates/unrar) crate, version 0.5.8 (MIT OR Apache-2.0,
see the two license files), used through `[patch.crates-io]` in the workspace `Cargo.toml`.

Two fields are added to `FileHeader`: `redir_type`, copied from the `RedirType` that unrar
already reports for every entry, and `redir_name`, the name a link or file copy points at (the
header read now gives unrar a buffer for it). VaultZip uses them to skip symbolic links and
junctions, and to rebuild hard links and file copies itself from files it already extracted, which
the original crate gives no way to tell apart from ordinary files. Everything else is unchanged.
