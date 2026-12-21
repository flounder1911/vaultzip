// VaultZip-Setup.exe build script.
//
// VAULTZIP_PAYLOAD_DIR names a folder holding the release files (vaultzip.exe and
// WebView2Loader.dll are required; vaultzip-shell.dll, VaultZip.msix and VaultZip.cer add the
// Windows 11 menu). Each one is zstd-compressed into OUT_DIR/payload.bin, which main.rs embeds.
// Without the variable the payload is empty, so `cargo build --workspace` and clippy still work;
// that setup says so when run. packaging/build-setup.sh sets it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const FILES: [&str; 5] = ["vaultzip.exe", "WebView2Loader.dll", "vaultzip-shell.dll", "VaultZip.msix", "VaultZip.cer"];
const REQUIRED: [&str; 2] = ["vaultzip.exe", "WebView2Loader.dll"];

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
  <assemblyIdentity type="win32" name="VaultZip.Setup" version="1.0.0.0" processorArchitecture="amd64"/>
  <description>VaultZip Setup</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v2">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <asmv3:application>
    <asmv3:windowsSettings xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">
      <dpiAwareness>PerMonitorV2</dpiAwareness>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>
"#;

fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    // The payload.
    println!("cargo:rerun-if-env-changed=VAULTZIP_PAYLOAD_DIR");
    let mut blob = Vec::new();
    if let Some(dir) = std::env::var_os("VAULTZIP_PAYLOAD_DIR") {
        let dir = PathBuf::from(dir);
        for name in FILES {
            let p = dir.join(name);
            println!("cargo:rerun-if-changed={}", p.display());
            let Ok(raw) = std::fs::read(&p) else {
                assert!(!REQUIRED.contains(&name), "{} is missing", p.display());
                continue;
            };
            let mut enc = zstd::Encoder::new(Vec::new(), 19).unwrap();
            enc.include_checksum(true).unwrap();
            enc.write_all(&raw).unwrap();
            let packed = enc.finish().unwrap();
            blob.extend_from_slice(&(name.len() as u16).to_le_bytes());
            blob.extend_from_slice(name.as_bytes());
            blob.extend_from_slice(&(raw.len() as u64).to_le_bytes());
            blob.extend_from_slice(&(packed.len() as u64).to_le_bytes());
            blob.extend_from_slice(&packed);
        }
    }
    vaultzip_build_support::write_if_changed(&out.join("payload.bin"), &blob);

    // Icon, manifest and version info, through windres.
    let png = manifest_dir.join("../ui/icons/vaultzip.png");
    println!("cargo:rerun-if-changed={}", png.display());
    let ico = out.join("setup.ico");
    vaultzip_build_support::write_ico(&vaultzip_build_support::icon_frames(&png), &ico);
    let manifest = out.join("setup.manifest");
    vaultzip_build_support::write_if_changed(&manifest, MANIFEST.as_bytes());
    let version = env!("CARGO_PKG_VERSION");
    let commas = format!("{},0", version.replace('.', ","));
    let rc = format!(
        r#"1 ICON "{ico}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {commas}
PRODUCTVERSION {commas}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "VaultZip"
      VALUE "FileDescription", "VaultZip Setup"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "VaultZip-Setup"
      VALUE "LegalCopyright", "MIT License"
      VALUE "OriginalFilename", "VaultZip-Setup.exe"
      VALUE "ProductName", "VaultZip"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = rc_path(&ico),
        manifest = rc_path(&manifest),
    );
    let rc_file = out.join("setup.rc");
    vaultzip_build_support::write_if_changed(&rc_file, rc.as_bytes());
    let obj = out.join("setup-res.o");
    let status = Command::new("windres")
        .args(["-O", "coff", "-i"])
        .arg(&rc_file)
        .arg("-o")
        .arg(&obj)
        .status()
        .unwrap_or_else(|e| panic!("can't run windres (MinGW bin must be on PATH): {e}"));
    assert!(status.success(), "windres failed on {}", rc_file.display());
    println!("cargo:rustc-link-arg-bins={}", obj.display());

    // Same trick as the app: our manifest only, so MinGW's default-manifest.o must not be linked.
    let link = manifest_dir.parent().and_then(|p| p.parent()).expect("workspace root").join("link");
    println!("cargo:rustc-link-arg=-B{}/", link.display());
    println!("cargo:rustc-link-search=native={}", link.display());
}

/// windres reads paths inside quotes: forward slashes, no \\?\ prefix.
fn rc_path(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}
