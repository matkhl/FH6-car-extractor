use fh6_core::{mod_pack::export_mod_pack, Config, Error, GameInstall, Result};
use std::path::PathBuf;

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let usage = "Usage: export_mod_pack <new-folder> [CAR_ID ...]\nOmit car IDs to export the selection saved in the preview.";
    let Some(destination) = args.next() else {
        return Err(Error::Other(usage.into()));
    };
    if destination == "--help" || destination == "-h" {
        println!("{usage}");
        return Ok(());
    }
    let mut cfg = Config::load_default()?;
    let install = match &cfg.game_dir {
        Some(path) => GameInstall::from_path(path)?,
        None => GameInstall::locate().ok_or_else(|| {
            Error::Other("Select the game installation in the preview first".into())
        })?,
    };
    cfg.game_dir = Some(install.root().to_owned());
    let mut cars = args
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
