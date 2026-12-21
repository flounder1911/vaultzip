#!/usr/bin/env bash
# Builds dist/VaultZip-Setup.exe from the committed code (Git Bash).
#   packaging/build-setup.sh [git-ref]      default ref: HEAD
# Uses a git worktree of that commit (target/setup-src, kept between runs so builds stay
# incremental) so half-finished edits in this folder never ship, and the shared target/ folder.
# Needs: MinGW on PATH (see CLAUDE.md) and target/release/VaultZip.msix + VaultZip.cer from
# packaging/build-package.ps1 (only rebuilt when AppxManifest.xml or the certificate changes).
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
# Resolve the ref here: inside the worktree "HEAD" would mean the worktree's own commit.
ref="$(git -C "$repo" rev-parse --verify "${1:-HEAD}^{commit}")"
src="$repo/target/setup-src"
export CARGO_TARGET_DIR="$repo/target"

# Rust writes the full path of every source file into the program for its panic messages. Rewrite
# those paths so the installer doesn't carry the builder's home folder or user name. When several
# prefixes match, rustc uses the last one, so the broad home-folder rule comes first.
winpath() { cygpath -w "$1"; }
remap=(
  "--remap-path-prefix=$(winpath "$HOME")=/home"
  "--remap-path-prefix=$(winpath "${CARGO_HOME:-$HOME/.cargo}")=/cargo"
  "--remap-path-prefix=$(winpath "$repo/target")=/target"
  "--remap-path-prefix=$(winpath "$src")=/vaultzip"
)
CARGO_ENCODED_RUSTFLAGS="$(IFS=$'\x1f'; echo "${remap[*]}")"
export CARGO_ENCODED_RUSTFLAGS

# Only a real worktree has a .git *file*; never run git inside a plain folder (it would act on this repo).
if [ -f "$src/.git" ]; then
  git -C "$src" checkout --quiet --force --detach "$ref"
else
  rm -rf "$src"
  git -C "$repo" worktree add --detach "$src" "$ref" >/dev/null
fi

( cd "$src" && cargo build --release -p vaultzip && cargo build --release -p vaultzip-shell )

payload="$repo/target/setup-payload"
rm -rf "$payload" && mkdir -p "$payload"
cp "$repo/target/release/vaultzip.exe" "$repo/target/release/WebView2Loader.dll" "$payload/"
cp "$repo/target/release/vaultzip_shell.dll" "$payload/vaultzip-shell.dll"
for f in VaultZip.msix VaultZip.cer; do
  if [ -f "$repo/target/release/$f" ]; then cp "$repo/target/release/$f" "$payload/"; else echo "warning: no $f, setup will have no Windows 11 menu"; fi
done

( cd "$src" && VAULTZIP_PAYLOAD_DIR="$payload" cargo build --release -p vaultzip-setup )
mkdir -p "$repo/dist"
cp "$repo/target/release/VaultZip-Setup.exe" "$repo/dist/VaultZip-Setup.exe"
ls -l "$repo/dist/VaultZip-Setup.exe"
