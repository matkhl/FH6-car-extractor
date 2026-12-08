//! Fingerprint the exporter sources. Cached previews and export packs record it,
//! so output from an older build is never mistaken for current output.

use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let mut files = vec![root.join("Cargo.toml")];
    collect(&root.join("src"), &mut files);
    files.sort();
    let mut hasher = blake3::Hasher::new();
    for file in &files {
        let relative = file.strip_prefix(&root).unwrap_or(file);
        hasher.update(relative.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/").as_bytes());
        // Line endings depend on the checkout, not on the source.
        let bytes = std::fs::read(file).unwrap_or_default();
        let normalized: Vec<u8> = bytes.into_iter().filter(|&b| b != b'\r').collect();
        hasher.update(&normalized);
    }
    let id = hasher.finalize().to_hex();
    println!("cargo:rustc-env=FH6_BUILD_ID={}", &id[..12]);
    let mut decoder = blake3::Hasher::new();
    for file in files.iter().filter(|f| {
        f.strip_prefix(root.join("src"))
            .is_ok_and(|r| r.starts_with("audio_decode") || r.starts_with("audio_decode.rs"))
    }) {
        let bytes = std::fs::read(file).unwrap_or_default();
        decoder.update(&bytes.into_iter().filter(|&b| b != 13).collect::<Vec<u8>>());
    }
    println!("cargo:rustc-env=FH6_AUDIO_DECODER_ID={}", &decoder.finalize().to_hex()[..12]);
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
}
