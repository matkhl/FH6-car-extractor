//! Time the preview's load stages for one extracted car.
//!
//! `cargo run -p fh6-core --example time_load -- <car> [lod]`

use fh6_core::assets::parse_car_dir_with_library;
use fh6_core::export::{export_glb, ExportOptions};
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let car = args.next().ok_or("usage: time_load <car> [lod]")?;
    let lod: u8 = args.next().map(|s| s.parse()).transpose()?.unwrap_or(0);
    let config = fh6_core::Config::load_default()?;
    let install = config
        .game_dir
        .as_ref()
        .and_then(|p| fh6_core::GameInstall::from_path(p).ok())
        .or_else(fh6_core::GameInstall::locate)
        .ok_or("game folder not found")?;
    let workspace = config.workspace();
    let t = Instant::now();
    fh6_core::extract_car(&install, &car, &workspace, false)?;
    let extract = t.elapsed();
    let t = Instant::now();
    let dir = fh6_core::extract::car_dir(&workspace, &car);
    let assets = parse_car_dir_with_library(&car, &dir, Some(&install.cars_dir().join("_library")))?;
    let parse = t.elapsed();
    let out = std::env::temp_dir().join(format!("fh6-time-{car}.glb"));
    let t = Instant::now();
    let stats = export_glb(
        &assets,
        &ExportOptions { lod: Some(lod), include_shadow: false, textures_dir: None, embed_ao: true, skip_wheels: false },
        &out,
    )?;
    let export = t.elapsed();
    std::fs::remove_file(&out).ok();
    println!(
        "{car} lod{lod}: extract {extract:.2?}, parse {parse:.2?}, export {export:.2?} ({} tris, {:.1} MB)",
        stats.triangles,
        stats.bytes as f64 / 1_048_576.0
    );
    Ok(())
}
