//! Report texture encodings/sizes in an extracted car.
//!
//! `cargo run -p fh6-core --example inspect_textures -- <car-dir>`

use forzatech_formats::texture::{Header, Texture};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).ok_or("usage: inspect_textures <car-dir>")?;
    let dir = Path::new(&dir);
    let mut files = Vec::new();
    walk(dir, &mut files)?;
    files.sort();

    let mut encodings: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = 0usize;
    let mut errors = 0usize;
    for f in &files {
        if !f.extension().map(|e| e.eq_ignore_ascii_case("swatchbin")).unwrap_or(false) {
            continue;
        }
        total += 1;
        let bytes = std::fs::read(f)?;
        match Texture::parse(&bytes) {
            Ok(t) => match &t.header {
                Header::Pc(h) => {
                    for s in &h.slices {
                        *encodings.entry(format!("{:?}", s.encoding)).or_default() += 1;
                    }
                    let e = h.slices.first().map(|s| format!("{:?}", s.encoding)).unwrap_or_default();
                    println!(
                        "{:>5}x{:<5} {:?} mips={} slices={} srgb={}  {}",
                        h.width, h.height, e, h.mip_count, h.slice_count, h.srgb(),
                        f.strip_prefix(dir).unwrap_or(f).to_string_lossy()
                    );
                }
                Header::Durango(_) => println!("(durango) {}", f.display()),
            },
            Err(e) => {
                errors += 1;
                eprintln!("FAIL {}: {e}", f.display());
            }
        }
    }
    println!("\n{total} textures, {errors} errors");
    for (enc, n) in encodings {
        println!("  {enc:20} {n}");
    }
    Ok(())
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() { walk(&p, out)?; } else { out.push(p); }
    }
    Ok(())
}
