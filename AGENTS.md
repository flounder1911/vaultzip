# Guide for AI coding agents

This file is for any AI tool that works on VaultZip: Codex, Cursor, Copilot, Gemini, Claude Code or
another one. You may read, change and reuse all of this code under the [MIT License](LICENSE).

Start with [CLAUDE.md](CLAUDE.md). It is the working guide for every agent, not only Claude: the
crate table, the build steps, the working rules and the contracts between the crates. Then read what
the task needs:

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): which crate owns what, and the path a job takes.
- [docs/BUILDING.md](docs/BUILDING.md): prerequisites and builds for Windows, macOS and Linux.
- [crates/ui/CONTRACT.md](crates/ui/CONTRACT.md): the commands, events and helpers of the window.
- [crates/format/SPEC.md](crates/format/SPEC.md): the byte layout of `.vzip`.
- [CONTRIBUTING.md](CONTRIBUTING.md): the coding rules, and what a pull request here needs.

Check a change with these two commands, one crate at a time:

```sh
cargo test -p <package>
cargo clippy -p <package>
```

Keep the line endings each file already has. Some files use CRLF and others LF.
