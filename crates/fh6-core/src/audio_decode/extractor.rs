//! Optional local adapter for encrypted EngineSynth archives.

use crate::{Error, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Extraction(PathBuf);

impl Drop for Extraction {
    fn drop(&mut self) {
        // The freshly created private directory belongs to this invocation.
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Extraction {
    pub fn members(&self) -> PathBuf {
        self.0.join("members")
    }
}

pub(super) fn executable() -> Result<Option<PathBuf>> {
    if let Some(value) = std::env::var_os("FH6_AUDIO_EXTRACTOR") {
        let path = PathBuf::from(value);
        if !path.is_absolute() || !path.is_file() {
            return Err(Error::Other(
                "FH6_AUDIO_EXTRACTOR must name an installed executable by its absolute path."
                    .into(),
            ));
        }
        return Ok(Some(path));
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|v| PathBuf::from(v).join(".local/share")));
    Ok(base
        .map(|base| {
            base.join("fh6-car-extractor/tools/audio-extractor/1.3.1.0")
                .join(format!("fh6-audio-extract{}", std::env::consts::EXE_SUFFIX))
        })
        .filter(|p| p.is_file()))
}

pub(super) fn unpack(source: &Path) -> Result<Option<Extraction>> {
    let Some(executable) = executable()? else {
        return Ok(None);
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let private = loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fh6-engine-audio-{}-{sequence}",
            std::process::id()
        ));
        match fs::create_dir(&dir) {
            Ok(()) => break Extraction(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    };
    let mut command = Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW during preview and export.
    }
    let output = command
        .arg(source.canonicalize()?)
        .arg(private.members())
        .output()?;
    if !output.status.success() || !private.members().is_dir() {
        return Err(Error::Other(format!(
            "Local extractor could not unpack this archive (exit {}).",
            output.status
        )));
    }
    Ok(Some(private))
}
