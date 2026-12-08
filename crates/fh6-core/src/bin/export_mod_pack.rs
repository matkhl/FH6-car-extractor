use fh6_core::mod_pack::{export_mod_pack, PackOptions};
use fh6_core::{Config, Error, GameInstall, Result};
use std::path::PathBuf;

const USAGE: &str = "Usage: export_mod_pack [--source-zip] [--glb] <new-folder> [CAR_ID ...]
Omit car IDs to export the selection saved in the preview.
  --source-zip  also copy each car's original game archive
  --glb         also write one self-contained GLB per car";

fn run() -> Result<()> {
    let mut options = PackOptions::default();
    let mut positional = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{USAGE}");
                return Ok(());
            }
            Some("--source-zip") => options.source_zip = true,
            Some("--glb") => options.glb = true,
            _ => positional.push(arg),
        }
    }
    let mut positional = positional.into_iter();
    let Some(destination) = positional.next() else {
        return Err(Error::Other(USAGE.into()));
    };
    let mut cfg = Config::load_default()?;
    let install = match &cfg.game_dir {
        Some(path) => GameInstall::from_path(path)?,
        None => GameInstall::locate().ok_or_else(|| {
            Error::Other("Select the game installation in the preview first".into())
        })?,
    };
    cfg.game_dir = Some(install.root().to_owned());
    let mut cars = positional
        .map(|arg| {
            arg.into_string()
                .map_err(|_| Error::Other("Invalid car ID".into()))
        })
        .collect::<Result<Vec<_>>>()?;
    if cars.is_empty() {
        cars = cfg.selected_cars.clone();
    }
    let result = export_mod_pack(
        &install,
        &cfg.workspace(),
        &cars,
        &PathBuf::from(destination),
        &options,
        |line| eprintln!("{line}"),
    )?;
    println!("{result}");
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
