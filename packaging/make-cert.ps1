<#
 Creates the self-signed code-signing certificate used to sign VaultZip.msix.
 Outputs: packaging\VaultZip.pfx, packaging\cert-password.txt, packaging\out\VaultZip.cer.
 The certificate is created in Cert:\CurrentUser\My only long enough to export it, then removed.
 Nothing is added to any trusted store (the app does that, with the person's OK, at install time).
 Re-running reuses an existing pfx unless -Force.
#>
param([switch]$Force)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$pfx  = Join-Path $here 'VaultZip.pfx'
$pwf  = Join-Path $here 'cert-password.txt'
$out  = Join-Path $here 'out'
$cer  = Join-Path $out 'VaultZip.cer'

if (-not $Force -and (Test-Path $pfx) -and (Test-Path $pwf) -and (Test-Path $cer)) {
    Write-Host "Certificate already exists, reusing it (use -Force to recreate)."
    return
}
New-Item -ItemType Directory -Force $out | Out-Null

# 24 random characters from an unambiguous alphabet.
$alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789'
$bytes = New-Object byte[] 24
[System.Security.Cryptography.RandomNumberGenerator]::Fill($bytes)
$password = -join ($bytes | ForEach-Object { $alphabet[$_ % $alphabet.Length] })
$secure = ConvertTo-SecureString -String $password -AsPlainText -Force

$cert = New-SelfSignedCertificate -Type Custom -Subject 'CN=VaultZip' -FriendlyName 'VaultZip signing' `
    -KeyUsage DigitalSignature -KeyAlgorithm RSA -KeyLength 2048 -HashAlgorithm SHA256 `
    -CertStoreLocation 'Cert:\CurrentUser\My' -NotAfter (Get-Date).AddYears(5) `
    -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
try {
    Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $secure | Out-Null
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    Set-Content -Path $pwf -Value $password -NoNewline -Encoding ascii
}
finally {
    # Remove the certificate (and its private key) from the personal store again.
    Remove-Item -Path ("Cert:\CurrentUser\My\" + $cert.Thumbprint) -DeleteKey -Force
}
Write-Host "Created $pfx, $cer and $pwf (certificate removed from Cert:\CurrentUser\My)."
