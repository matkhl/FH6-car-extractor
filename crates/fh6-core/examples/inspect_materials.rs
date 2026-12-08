//! Print unique material names and swatchbin paths of an extracted car.
//!
//! `cargo run -p fh6-core --example inspect_materials -- <car-dir>`

use std::collections::BTreeSet;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).ok_or("usage: inspect_materials <car-dir>")?;
    let dir = Path::new(&dir);

    let mut textures = BTreeSet::new();
    let mut materials = BTreeSet::new();
    let mut files = Vec::new();
    walk(dir, &mut files)?;
    files.sort();
    for f in &files {
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let rel = f.strip_prefix(dir).unwrap_or(f).to_string_lossy().replace('\\', "/");
        if ext == "swatchbin" {
            textures.insert(rel.clone());
        }
        if ext == "modelbin" {
            let bytes = std::fs::read(f)?;
            if let Ok(model) = forzatech_formats::modelbin::Model::parse(&bytes) {
                for m in &model.materials {
                    materials.insert(m.name.clone());
                }
            }
        }
    }

    println!("== {} materials ==", materials.len());
    for m in &materials {
        println!("  {m}");
    }
    println!("== {} textures ==", textures.len());
    for t in &textures {
        println!("  {t}");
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
use std::path::PathBuf;
