//! Persistent user configuration: game folder, workspace, selected cars.

use crate::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Saved across runs (JSON). All paths optional so a fresh install starts empty.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Config {
    /// Root of the Forza Horizon 6 installation (the folder holding `media/`).
    pub game_dir: Option<PathBuf>,
    /// Where extracted cars and converted assets are written.
    pub workspace_dir: Option<PathBuf>,
    /// Car archive stems the user has selected for extraction, e.g. `SUB_WRXSTi_04`.
    #[serde(default)]
    pub selected_cars: Vec<String>,
    /// Car currently chosen for preview.
    pub preview_car: Option<String>,
}

impl Config {
    /// Default location: `%APPDATA%\fh6-car-extractor\config.json` on Windows,
    /// `$XDG_CONFIG_HOME` or `~/.config` elsewhere.
    pub fn default_path() -> PathBuf {
        let base = if let Some(appdata) = std::env::var_os("APPDATA") {
            PathBuf::from(appdata)
        } else if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            PathBuf::from(xdg)
        } else if let Some(home) = std::env::var_os("HOME") {
            PathBuf::from(home).join(".config")
        } else {
            PathBuf::from(".")
        };
        base.join("fh6-car-extractor").join("config.json")
    }

    pub fn load(path: &Path) -> Result<Self> {
        if !path.is_file() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }

    pub fn load_default() -> Result<Self> {
        Self::load(&Self::default_path())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn save_default(&self) -> Result<()> {
        self.save(&Self::default_path())
    }

    /// Workspace directory, falling back to `<game>/../fh6-workspace` or the temp dir.
    pub fn workspace(&self) -> PathBuf {
        if let Some(w) = &self.workspace_dir {
            return w.clone();
        }
        if let Some(g) = &self.game_dir {
            if let Some(parent) = g.parent() {
                return parent.join("fh6-car-extractor-workspace");
            }
        }
        std::env::temp_dir().join("fh6-car-extractor-workspace")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("fh6cfg-{}", std::process::id()));
        let path = dir.join("config.json");
        let cfg = Config {
            game_dir: Some(PathBuf::from(r"D:\Games\FH6")),
            workspace_dir: Some(PathBuf::from(r"D:\ws")),
            selected_cars: vec!["SUB_WRXSTi_04".into(), "POR_Raymond_17".into()],
            preview_car: Some("SUB_WRXSTi_04".into()),
        };
        cfg.save(&path).unwrap();
        let back = Config::load(&path).unwrap();
        assert_eq!(cfg, back);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_is_default() {
        let p = std::env::temp_dir().join("definitely-does-not-exist-fh6.json");
        assert_eq!(Config::load(&p).unwrap(), Config::default());
    }
}
