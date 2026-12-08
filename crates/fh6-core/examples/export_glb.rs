//! Parse an extracted car and export it to GLB.
//!
//! `cargo run -p fh6-core --example export_glb -- <extracted-car-dir> <out.glb> [max_lod]`

use fh6_core::assets::parse_car_dir_with_library;
use fh6_core::export::{export_glb, ExportOptions};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let dir = args.next().ok_or("usage: export_glb <car-dir> <out.glb> [lod]")?;
    let out = args.next().ok_or("usage: export_glb <car-dir> <out.glb> [lod]")?;
    let lod: Option<u8> = args.next().map(|s| s.parse()).transpose()?;

    let dir = Path::new(&dir);
    let car = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
    let install = fh6_core::Config::load_default()?.game_dir
        .and_then(|path| fh6_core::GameInstall::from_path(path).ok())
        .or_else(fh6_core::GameInstall::locate);
    let library = install.map(|i| i.cars_dir().join("_library"));
    let assets = parse_car_dir_with_library(&car, dir, library.as_deref())?;
    for warning in &assets.warnings {
        eprintln!("{car}: {warning}");
    }
    let stats = export_glb(
        &assets,
        &ExportOptions {
            lod,
            include_shadow: false,
            textures_dir: Some(Path::new(&out).with_extension("textures")),
            embed_ao: true,
            skip_wheels: false,
        },
        Path::new(&out),
    )?;
    println!(
        "wrote {out}: {} meshes, {} tris, {} verts, {} materials, {:.1} MB",
        stats.meshes,
        stats.triangles,
        stats.vertices,
        stats.materials,
        stats.bytes as f64 / 1_048_576.0
    );
    Ok(())
}
