// Embeds the VaultZip icon as RT_GROUP_ICON id 1 so Explorer can load "vaultzip.exe,-1" style
// references from this DLL too. No manifest is linked into the DLL.
fn main() {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let png = manifest_dir.join("../ui/icons/vaultzip.png");
    println!("cargo:rerun-if-changed={}", png.display());
    println!("cargo:rerun-if-changed=build.rs");
    let frames = vaultzip_build_support::icon_frames(&png);
    let obj = vaultzip_build_support::icon_resource_object(&frames, 1, 101, &out_dir, "shell-icon");
    println!("cargo:rustc-link-arg-cdylib={}", obj.display());
}
