//! Smoke-test: locate the install, list cars, extract one into a temp workspace.
//!
//! `cargo run -p fh6-core --example extract_one -- [CAR_NAME]`

use fh6_core::{extract_car, list_cars, Config, GameInstall};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let car = std::env::args().nth(1).unwrap_or_else(|| "SUB_WRXSTi_04".into());

    let install = GameInstall::locate().ok_or("FH6 installation not found")?;
    println!("install : {}", install.root().display());

    let cars = list_cars(&install)?;
    println!("cars    : {}", cars.len());

    let cfg = Config::default();
    let workspace = cfg.workspace();
    println!("workspace: {}", workspace.display());

    let manifest = extract_car(&install, &car, &workspace, true)?;
    println!(
        "extracted {} -> {} entries, {:.1} MB",
        manifest.car,
        manifest.entries.len(),
        manifest.total_size() as f64 / 1_048_576.0
    );
    Ok(())
}
