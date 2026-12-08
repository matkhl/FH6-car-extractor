//! Extracting a car archive into the private workspace.

use crate::{GameInstall, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What was extracted from one car archive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractManifest {
    pub car: String,
    pub source_zip: PathBuf,
    pub source_size: u64,
    pub entries: Vec<ExtractedEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedEntry {
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
    pub crc32: u32,
    pub compression: String,
}

impl ExtractManifest {
    pub fn total_size(&self) -> u64 {
        self.entries.iter().map(|e| e.size).sum()
    }
}

/// Directory a car is extracted into: `<workspace>/cars/<car>`.
pub fn car_dir(workspace: &Path, car: &str) -> PathBuf {
    workspace.join("cars").join(car)
}

pub fn manifest_path(workspace: &Path, car: &str) -> PathBuf {
    car_dir(workspace, car).join("_extract.json")
}

/// Extract `car` from the installation into `workspace`.
///
/// Reuses a previous extraction when its manifest is present, unless `force`.
pub fn extract_car(
    install: &GameInstall,
    car: &str,
    workspace: &Path,
    force: bool,
) -> Result<ExtractManifest> {
    let zip_path = install.cars_dir().join(format!("{car}.zip"));
    if !zip_path.is_file() {
        return Err(crate::Error::CarNotFound(car.to_string()));
    }

    let out_dir = car_dir(workspace, car);
    let manifest_file = manifest_path(workspace, car);
    if !force && manifest_file.is_file() {
        let text = std::fs::read_to_string(&manifest_file)?;
        if let Ok(m) = serde_json::from_str::<ExtractManifest>(&text) {
            return Ok(m);
        }
    }
    if force && out_dir.exists() {
        std::fs::remove_dir_all(&out_dir)?;
    }
    let manifest = unpack_archive(&zip_path, car, &out_dir)?;
    std::fs::write(&manifest_file, serde_json::to_string_pretty(&manifest)?)?;
    Ok(manifest)
}

pub(crate) fn unpack_archive(zip_path: &Path, car: &str, out_dir: &Path) -> Result<ExtractManifest> {
    std::fs::create_dir_all(out_dir)?;
    let file = std::fs::File::open(zip_path)?;
    let source_size = file.metadata()?.len();
    let mut archive = zip::ZipArchive::new(file)?;
    let mut entries = Vec::with_capacity(archive.len());

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name()?.to_string();

        // Zip-slip protection: refuse absolute / parent-traversing names.
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| crate::Error::UnsafeEntry(name.clone()))?;
        let target = out_dir.join(&rel);

        let info = ExtractedEntry {
            name: name.clone(),
            size: entry.size(),
            compressed_size: entry.compressed_size(),
            crc32: entry.crc32(),
            compression: format!("{:?}", entry.compression()),
        };

        if name.ends_with('/') {
            std::fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = std::fs::File::create(&target)?;
            // Copying to the end makes the zip reader verify the CRC-32.
            std::io::copy(&mut entry, &mut out)?;
        }
        entries.push(info);
    }

    Ok(ExtractManifest {
        car: car.to_string(),
        source_zip: zip_path.to_owned(),
        source_size,
        entries,
    })
}
