# VaultZip packaging (Windows 11 top-level menu)

A sparse MSIX gives `vaultzip-shell.dll` package identity so File Explorer shows VaultZip on the
primary right-click menu. The package holds only the manifest and logos. `vaultzip.exe` and
`vaultzip-shell.dll` stay in the install folder (the "external location").

| File | What it is |
|---|---|
| `AppxManifest.xml` | Sparse package manifest: identity `VaultZip.ShellMenu` / `CN=VaultZip`, COM surrogate server for CLSID `B1D858B9-0E02-41F1-836A-A8130ADB3A2D` (`vaultzip-shell.dll`, STA), and `windows.fileExplorerContextMenus` for `*` and `Directory`. |
| `Assets/` | Logos rendered from `crates/ui/icons/vaultzip.svg` (`resvg -w N -h N`). |
| `make-cert.ps1` | Creates the self-signed code-signing cert `CN=VaultZip` (5 years), exports `VaultZip.pfx` + `cert-password.txt` + `out\VaultZip.cer`, then removes it from `Cert:\CurrentUser\My`. Adds nothing to any trusted store. Reuses an existing pfx unless `-Force`. |
| `build-package.ps1` | Finds the newest Windows SDK `makeappx.exe` / `signtool.exe`, packs and SHA256-signs `VaultZip.msix`, and copies `VaultZip.msix`, `VaultZip.cer`, `vaultzip-shell.dll` next to `vaultzip.exe`. |
| `out/`, `VaultZip.pfx`, `cert-password.txt` | Generated, gitignored. Keep the pfx and password private. |

## Rebuild
```powershell
cargo build --release -p vaultzip-shell          # target\release\vaultzip_shell.dll
.\packaging\build-package.ps1                    # outputs into target\release
# or with your own paths:
.\packaging\build-package.ps1 -DllPath <folder>\vaultzip_shell.dll -OutDir <folder next to vaultzip.exe>
```
`-ForceCert` makes a new certificate (the old msix then no longer matches the shipped `.cer`).

## Registering (done by the app, not by these scripts)
Windows only accepts a signed package whose certificate is trusted, so before registering the
sparse package the app needs one of:
- `VaultZip.cer` imported into `LocalMachine\TrustedPeople` (the app asks the person once; this
  needs a UAC prompt), then `Add-AppxPackage -Path VaultZip.msix -ExternalLocation <install dir>`; or
- Developer Mode on, which allows unsigned loose registration (`Add-AppxPackage -Register`).

Uninstall removes the package (`Remove-AppxPackage`) but leaves the certificate in Trusted People; SECURITY.md says how to remove it.
The manifest's `Executable`, `Path` and logos are resolved against the external location, so
`vaultzip.exe`, `vaultzip-shell.dll` and `VaultZip.msix` must live in the same folder.
The signature has no timestamp (no network at build time); it stays valid while the cert is valid.
