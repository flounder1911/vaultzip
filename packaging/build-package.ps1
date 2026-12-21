<#
 Builds the sparse MSIX and stages it next to vaultzip.exe.
   .\build-package.ps1 [-DllPath <vaultzip_shell.dll>] [-OutDir <folder next to vaultzip.exe>] [-ForceCert]
 Defaults: DLL = <repo>\target\release\vaultzip_shell.dll, OutDir = <repo>\target\release.
 Produces in OutDir: VaultZip.msix, VaultZip.cer, vaultzip-shell.dll.
#>
param(
    [string]$DllPath,
    [string]$OutDir,
    [switch]$ForceCert
)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$repo = Split-Path $here -Parent
if (-not $DllPath) { $DllPath = Join-Path $repo 'target\release\vaultzip_shell.dll' }
if (-not $OutDir)  { $OutDir  = Join-Path $repo 'target\release' }
if (-not (Test-Path $DllPath)) { throw "DLL not found: $DllPath (build it with: cargo build --release -p vaultzip-shell)" }

# Newest Windows SDK that has both tools.
$bin = 'C:\Program Files (x86)\Windows Kits\10\bin'
$sdk = Get-ChildItem $bin -Directory -ErrorAction Stop |
    Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' -and
                   (Test-Path (Join-Path $_.FullName 'x64\makeappx.exe')) -and
                   (Test-Path (Join-Path $_.FullName 'x64\signtool.exe')) } |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
if (-not $sdk) { throw "makeappx.exe / signtool.exe not found under $bin. Install the Windows SDK." }
$makeappx = Join-Path $sdk.FullName 'x64\makeappx.exe'
$signtool = Join-Path $sdk.FullName 'x64\signtool.exe'
Write-Host "Using Windows SDK $($sdk.Name)"

# Certificate (reused if present).
if ($ForceCert) { & (Join-Path $here 'make-cert.ps1') -Force } else { & (Join-Path $here 'make-cert.ps1') }
$pfx = Join-Path $here 'VaultZip.pfx'
$password = (Get-Content (Join-Path $here 'cert-password.txt') -Raw).Trim()

# Stage manifest + assets.
$out   = Join-Path $here 'out'
$stage = Join-Path $out 'stage'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item (Join-Path $here 'AppxManifest.xml') $stage
Copy-Item (Join-Path $here 'Assets') (Join-Path $stage 'Assets') -Recurse

$msix = Join-Path $out 'VaultZip.msix'
& $makeappx pack /d $stage /p $msix /nv /o
if ($LASTEXITCODE -ne 0) { throw "makeappx failed ($LASTEXITCODE)" }
& $signtool sign /fd SHA256 /f $pfx /p $password $msix
if ($LASTEXITCODE -ne 0) { throw "signtool failed ($LASTEXITCODE)" }

# Publish next to vaultzip.exe.
New-Item -ItemType Directory -Force $OutDir | Out-Null
Copy-Item $msix (Join-Path $OutDir 'VaultZip.msix') -Force
Copy-Item (Join-Path $out 'VaultZip.cer') (Join-Path $OutDir 'VaultZip.cer') -Force
Copy-Item $DllPath (Join-Path $OutDir 'vaultzip-shell.dll') -Force
Write-Host "Done. Wrote VaultZip.msix, VaultZip.cer and vaultzip-shell.dll to $OutDir"
