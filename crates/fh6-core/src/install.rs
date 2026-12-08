//! Locating and validating the Forza Horizon 6 installation.

use crate::{Error, Result};
use std::path::{Path, PathBuf};

/// A validated FH6 installation root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameInstall {
    root: PathBuf,
}

impl GameInstall {
    pub const EXE: &str = "forzahorizon6.exe";

    /// Wrap an explicit path, validating that it looks like an FH6 install.
    pub fn from_path(path: impl Into<PathBuf>) -> Result<Self> {
        let root = path.into();
        if !Self::is_install(&root) {
            return Err(Error::NotAnInstall(root.display().to_string()));
        }
        Ok(Self { root })
    }

    pub fn is_install(dir: &Path) -> bool {
        dir.join(Self::EXE).is_file() && dir.join("media").is_dir()
    }

    /// Well-known install locations to probe, in order.
    pub fn candidate_paths() -> Vec<PathBuf> {
        let mut out = Vec::new();
        for drive in ["C:", "D:", "E:", "F:", "G:"] {
            for tail in [
                r"Programs\Steam\steamapps\common\ForzaHorizon6",
                r"Program Files (x86)\Steam\steamapps\common\ForzaHorizon6",
                r"SteamLibrary\steamapps\common\ForzaHorizon6",
                r"Games\Forza Horizon 6",
                r"XboxGames\Forza Horizon 6\Content",
            ] {
                out.push(PathBuf::from(format!(r"{drive}\{tail}")));
            }
        }
        out
    }

    /// Probe candidates and return the first valid install.
    pub fn locate() -> Option<Self> {
        Self::candidate_paths()
            .into_iter()
            .find(|p| Self::is_install(p))
            .map(|root| Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn media_dir(&self) -> PathBuf {
        self.root.join("media")
    }

    pub fn cars_dir(&self) -> PathBuf {
        self.media_dir().join("Cars")
    }

    pub fn audio_dir(&self) -> PathBuf {
        self.media_dir().join("Audio")
    }

    pub fn library_dir(&self) -> PathBuf {
        self.media_dir().join("_library")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_install() {
        assert!(GameInstall::from_path(std::env::temp_dir()).is_err());
    }

    #[test]
    fn candidates_are_nonempty() {
        assert!(!GameInstall::candidate_paths().is_empty());
    }
}
