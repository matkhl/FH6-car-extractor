//! Enumerating the cars shipped in `media/Cars`.

use crate::{GameInstall, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// One car archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarEntry {
    /// Archive stem, e.g. `SUB_WRXSTi_04`.
    pub name: String,
    pub zip_path: PathBuf,
    pub size_bytes: u64,
}

/// List every `*.zip` under `media/Cars`, sorted by name.
pub fn list_cars(install: &GameInstall) -> Result<Vec<CarEntry>> {
    let dir = install.cars_dir();
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        let is_zip = path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("zip"))
            .unwrap_or(false);
        if !is_zip || !entry.file_type()?.is_file() {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let size_bytes = entry.metadata()?.len();
        out.push(CarEntry {
            name,
            zip_path: path,
            size_bytes,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}
