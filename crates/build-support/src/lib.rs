//! Build-time helpers shared by `vaultzip.exe` and `vaultzip-shell.dll`.
//!
//! The app icon starts as one large PNG (`crates/ui/icons/vaultzip.png`). At build time it is
//! rendered at every size Windows asks for and packed into a `.ico`, and into a Win32 resource
//! object whose icon group has ID 1, so Explorer can use
//! `vaultzip.exe,-1` (by ID) as well as `vaultzip.exe,0` (by index).
#![deny(unsafe_code)]

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Sizes in the .ico, smallest first.
pub const ICON_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

/// One rendered frame: (edge in px, PNG bytes).
pub type Frame = (u32, Vec<u8>);

/// Decode `png` and render it at every size in [`ICON_SIZES`] (Lanczos3), PNG-encoded.
pub fn icon_frames(png: &Path) -> Vec<Frame> {
    let src = image::open(png)
        .unwrap_or_else(|e| panic!("can't read icon source {}: {e}", png.display()))
        .to_rgba8();
    ICON_SIZES
        .iter()
        .map(|&s| {
            let img = image::imageops::resize(&src, s, s, image::imageops::FilterType::Lanczos3);
            let mut out = Vec::new();
            img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).expect("png encode");
            (s, out)
        })
        .collect()
}

/// Write a standard multi-resolution `.ico` (PNG-compressed frames, 32-bit RGBA).
pub fn write_ico(frames: &[Frame], out: &Path) {
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(frames.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * frames.len() as u32;
    for (size, data) in frames {
        let edge = if *size >= 256 { 0u8 } else { *size as u8 };
        ico.extend_from_slice(&[edge, edge, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in frames {
        ico.extend_from_slice(data);
    }
    write_if_changed(out, &ico);
}

/// Build a COFF object holding an RT_GROUP_ICON with id `group_id` whose RT_ICON images use ids
/// `first_image_id..`. Pick image ids that no other resource in the same binary uses (tauri's
/// own icon group uses 1..=6). Returns the object path; link it with `rustc-link-arg`.
pub fn icon_resource_object(frames: &[Frame], group_id: u16, first_image_id: u16, out_dir: &Path, stem: &str) -> PathBuf {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    let mut res = Vec::new();
    // A .res file starts with an empty entry.
    push_res(&mut res, 0, 0, 0, &[]);
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(frames.len() as u16).to_le_bytes());
    for (i, (size, data)) in frames.iter().enumerate() {
        let id = first_image_id + i as u16;
        push_res(&mut res, RT_ICON, id, 0x1010, data);
        let edge = if *size >= 256 { 0u8 } else { *size as u8 };
        group.extend_from_slice(&[edge, edge, 0, 0]);
        group.extend_from_slice(&1u16.to_le_bytes());
        group.extend_from_slice(&32u16.to_le_bytes());
        group.extend_from_slice(&(data.len() as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    push_res(&mut res, RT_GROUP_ICON, group_id, 0x1030, &group);

    let res_path = out_dir.join(format!("{stem}.res"));
    let obj_path = out_dir.join(format!("{stem}.o"));
    std::fs::write(&res_path, &res).expect("write .res");
    let windres = find_windres();
    let status = Command::new(&windres)
        .args(["-J", "res", "-O", "coff", "-i"])
        .arg(&res_path)
        .arg("-o")
        .arg(&obj_path)
        .status()
        .unwrap_or_else(|e| panic!("can't run {windres} (MinGW bin must be on PATH): {e}"));
    assert!(status.success(), "windres failed on {}", res_path.display());
    obj_path
}

fn push_res(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // data version
    out.extend_from_slice(&flags.to_le_bytes());
    let lang: u16 = if kind == 0 { 0 } else { 0x0409 };
    out.extend_from_slice(&lang.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // version
    out.extend_from_slice(&0u32.to_le_bytes()); // characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn find_windres() -> String {
    for name in ["windres", "x86_64-w64-mingw32-windres"] {
        if Command::new(name).arg("--version").output().is_ok() {
            return name.to_string();
        }
    }
    "windres".to_string()
}

/// Write only when the bytes differ, so unchanged builds don't retrigger dependents.
pub fn write_if_changed(path: &Path, bytes: &[u8]) {
    if std::fs::read(path).map(|old| old == bytes).unwrap_or(false) {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}
