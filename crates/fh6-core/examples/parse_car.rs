//! Parse an extracted car directory and report the parsed mesh summary.
//!
//! `cargo run -p fh6-core --example parse_car -- <extracted-car-dir>`

use fh6_core::assets::{car_bbox, parse_car_dir};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args()
        .nth(1)
        .ok_or("usage: parse_car <extracted-car-dir>")?;
    let dir = Path::new(&dir);
    let car = dir.file_name().unwrap_or_default().to_string_lossy().to_string();

    let assets = parse_car_dir(&car, dir)?;
    println!("meshes   : {}", assets.meshes.len());
    println!("warnings : {}", assets.warnings.len());
    for w in assets.warnings.iter().take(10) {
        println!("  ! {w}");
    }
    let tris: usize = assets.meshes.iter().map(|m| m.triangle_count()).sum();
    let verts: usize = assets.meshes.iter().map(|m| m.positions.len()).sum();
    println!("vertices : {verts}");
    println!("triangles: {tris}");
    let mut by_lod: std::collections::BTreeMap<u8, (usize, usize)> = Default::default();
    for m in &assets.meshes {
        let e = by_lod.entry(m.lod).or_default();
        e.0 += 1;
        e.1 += m.triangle_count();
    }
    for (lod, (n, t)) in by_lod {
        println!("lod {lod:3}: {n:5} meshes, {t:8} tris");
    }
    if let Some((min, max)) = car_bbox(&assets) {
        println!(
            "bbox min : [{:.2}, {:.2}, {:.2}]",
            min[0], min[1], min[2]
        );
        println!(
            "bbox max : [{:.2}, {:.2}, {:.2}]",
            max[0], max[1], max[2]
        );
        println!(
            "size     : [{:.2}, {:.2}, {:.2}]",
            max[0] - min[0],
            max[1] - min[1],
            max[2] - min[2]
        );
    }
    Ok(())
}
