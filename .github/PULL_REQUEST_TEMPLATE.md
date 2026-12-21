## Summary

<!-- What changes and why. Link the issue if there is one. -->

## How it was tested

<!-- What you ran, and on which system. -->

Run the checks one crate at a time, with its package name, such as `vaultzip-engine` or `vaultzip-io-pipeline`:

```sh
cargo test -p <package>
cargo clippy -p <package>
```

- System:
- Commands and results:

<!-- For a change that is about speed: how you measured it, with the command, the archive, the machine and the numbers before and after. -->

## Checklist

- [ ] This pull request is one focused change. Reformatting, renaming and fixes for other bugs are each in a pull request of their own.
- [ ] `cargo test -p <package>` passes for every crate this change touches, and a test covers the new behaviour or the fixed bug where that is possible.
- [ ] `cargo clippy -p <package>` reports no errors for every crate this change touches.
- [ ] The diff contains only this change, with the line endings of each file intact.
- [ ] There is no personal data and no local path in the change: no names, e-mail addresses, home folders such as `C:\Users\...` or `/home/...`, user names or machine names.
- [ ] `CHANGELOG.md` has a line under **Unreleased** when people will notice the change.
- [ ] Whatever described the old behaviour is updated: `crates/ui/CONTRACT.md`, `crates/format/SPEC.md` or a page in `docs/`.

The rules behind this list are in `CONTRIBUTING.md`.
