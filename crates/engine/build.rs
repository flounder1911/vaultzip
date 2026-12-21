// unrar_sys asks for -lpthread; MinGW would pick the DLL import library and the link then sees
// pthread symbols twice. The workspace `link/` folder holds the static libpthread.a, found first.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return; // only the Windows GNU toolchain needs this
    }
    // A plain path: MinGW ld cannot read canonicalize()'s \\?\ form.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(|p| p.parent()).expect("workspace root").join("link");
    println!("cargo:rustc-link-search=native={}", dir.display());
}
