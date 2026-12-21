// VaultZip build script (MinGW / windows-gnu toolchain).

const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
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
      <longPathAware>true</longPathAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>
"#;

fn main() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());

    // The icon starts as one large PNG; render every size Windows wants.
    let png = manifest_dir.join("icons/vaultzip.png");
    println!("cargo:rerun-if-changed={}", png.display());
    let frames = vaultzip_build_support::icon_frames(&png);
    // icons/icon.ico is what tauri's window icon and tauri-build's resource (ID 32512) use.
    let ico = manifest_dir.join("icons/icon.ico");
    vaultzip_build_support::write_ico(&frames, &ico);

    // One manifest only: ours (Common Controls v6 for dialogs, long paths, per-monitor DPI).
    // MinGW links its own default-manifest.o into every exe, and two manifests make the
    // linker fail, so link/ holds an empty stand-in that gcc finds first (-B).
    let attrs = tauri_build::Attributes::new()
        .windows_attributes(tauri_build::WindowsAttributes::new().app_manifest(MANIFEST).window_icon_path(&ico));
    tauri_build::try_build(attrs).expect("tauri build step failed");

    // Everything below is for Windows (MinGW) only: icon resource ID 1 and the manifest trick.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }

    // Icon resource group ID 1, so Explorer can use `vaultzip.exe,-1` as well as
    // `vaultzip.exe,0`. Its images use IDs 101.. so they don't collide with tauri's 1..=6.
    let obj = vaultzip_build_support::icon_resource_object(&frames, 1, 101, &out_dir, "vaultzip-icon");
    println!("cargo:rustc-link-arg-bins={}", obj.display());

    // A plain path: MinGW ld cannot read canonicalize()'s \\?\ form.
    let dir = manifest_dir.parent().and_then(|p| p.parent()).expect("workspace root").join("link");
    // gcc's -B adds a startfile search dir, so our empty default-manifest.o wins.
    println!("cargo:rustc-link-arg=-B{}/", dir.display());
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rerun-if-changed=../../link");
    println!("cargo:rerun-if-changed=build.rs");
}
