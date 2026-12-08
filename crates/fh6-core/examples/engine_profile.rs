//! Build (and cache) the preview's engine profile for one car and summarise it.
//!
//! `cargo run -p fh6-core --example engine_profile -- <car>`

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let car = std::env::args().nth(1).ok_or("usage: engine_profile <car>")?;
    let config = fh6_core::Config::load_default()?;
    let install = config
        .game_dir
        .as_ref()
        .and_then(|p| fh6_core::GameInstall::from_path(p).ok())
        .or_else(fh6_core::GameInstall::locate)
        .ok_or("game folder not found")?;
    let t = std::time::Instant::now();
    let (profile, root) = fh6_core::engine_profile::preview_profile(&install, &config.workspace(), &car)?;
    println!("{car}: built in {:.2?} under {}", t.elapsed(), root.display());
    println!(
        "idle {:?} redline {:?} scalar {} aspiration {:?}",
        profile.idle_rpm, profile.redline_rpm, profile.rpm_scalar, profile.aspiration
    );
    for layer in &profile.layers {
        println!(
            "  {:13} {:16} master {:.2} loops {:2} curves {:?}",
            layer.channel,
            layer.control,
            layer.master_volume,
            layer.loops.len(),
            layer.curves.keys().collect::<Vec<_>>()
        );
    }
    for (role, clips) in &profile.one_shots {
        println!("  one-shot {role}: {}", clips.len());
    }
    for w in &profile.warnings {
        println!("  warning: {w}");
    }
    Ok(())
}
