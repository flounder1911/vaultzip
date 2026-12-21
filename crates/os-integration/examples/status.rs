//! Print the live integration status as JSON (read-only: registry, default-app and package lookups).
fn main() {
    let t = std::time::Instant::now();
    let s = vaultzip_os_integration::status();
    println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
    eprintln!("status() took {} ms", t.elapsed().as_millis());
}
