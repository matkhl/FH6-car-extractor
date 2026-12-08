//! Parse every modelbin/swatchbin in an extracted car and report bundle structure.
//!
//! `cargo run -p fh6-core --example inspect_grub -- <extracted-car-dir>`

use fh6_core::grub::Bundle;
use std::collections::BTreeMap;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args()
        .nth(1)
        .ok_or("usage: inspect_grub <extracted-car-dir>")?;
    let dir = Path::new(&dir);

    let mut files = 0usize;
    let mut errors = 0usize;
    let mut tags: BTreeMap<String, usize> = BTreeMap::new();
    let mut versions: BTreeMap<String, (u8, u8)> = BTreeMap::new();

    for entry in walk(dir)? {
        let ext = entry
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ext != "modelbin" && ext != "swatchbin" && ext != "materialbin" {
            continue;
        }
        files += 1;
        let bytes = std::fs::read(&entry)?;
        match Bundle::parse(&bytes) {
            Ok(b) => {
                for blob in &b.blobs {
                    *tags.entry(blob.tag()).or_default() += 1;
                    versions.insert(blob.tag(), (blob.major, blob.minor));
                }
            }
            Err(e) => {
                errors += 1;
                if errors <= 10 {
                    eprintln!("FAIL {}: {e}", entry.display());
                }
            }
        }
    }

    println!("parsed {files} bundles, {errors} errors");
    println!("blob tags:");
    for (tag, count) in &tags {
        let v = versions.get(tag).copied().unwrap_or((0, 0));
        println!("  {tag:12} x{count:<6} v{}.{}", v.0, v.1);
    }
    Ok(())
}

fn walk(dir: &Path) -> Result<Vec<std::path::PathBuf>, std::io::Error> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            out.extend(walk(&p)?);
        } else {
            out.push(p);
        }
    }
    Ok(out)
}
