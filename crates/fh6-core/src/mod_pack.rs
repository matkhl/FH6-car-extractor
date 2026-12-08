//! Portable stock car assets with pack-relative references and shared audio.

use crate::audio_decode::{decode_source, DecodedAudio};
use crate::car_audio::{self, AudioSourceKind};
use crate::engine_profile::{self, Decoded, EngineProfile};
use crate::export::{export_editable, export_glb, stock_lods, ExportOptions};
use crate::{list_cars, Error, GameInstall, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Package layout version. 2 added engine.json, structured warnings, the
/// exporter stamp and preflight results.
pub const PACK_VERSION: u32 = 2;

/// What goes into a pack besides the editable models, audio and manifests.
#[derive(Clone, Debug, Default)]
pub struct PackOptions {
    /// Copy each car's original game archive as `source.zip`.
    pub source_zip: bool,
    /// Also write one self-contained GLB per car at its best stock detail level.
    pub glb: bool,
}

#[derive(Debug)]
pub struct PackSummary {
    pub path: PathBuf,
    pub cars: usize,
    pub wavs: usize,
    pub unavailable_clips: usize,
    pub warnings: usize,
    /// Cars whose engine profile has no playable loops.
    pub incomplete_audio: Vec<String>,
    pub reader_installed: bool,
}

impl std::fmt::Display for PackSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let unit = if self.cars == 1 { "car" } else { "cars" };
        write!(
            f,
            "Exported {} {unit} to {}. {} playable WAVs, {} clips awaiting decode, {} warnings.",
            self.cars,
            self.path.display(),
            self.wavs,
            self.unavailable_clips,
            self.warnings
        )?;
        if !self.incomplete_audio.is_empty() {
            write!(f, " Driving audio incomplete: {}.", self.incomplete_audio.join(", "))?;
            if !self.reader_installed {
                write!(f, " The audio reader is not installed.")?;
            }
        }
        Ok(())
    }
}

/// A warning with a stable code for tools and a severity for display.
pub fn structured_warning(message: &str) -> Value {
    let lower = message.to_ascii_lowercase();
    let (code, severity) = if lower.contains("no playable engine") {
        ("audio.engine_missing", "error")
    } else if lower.contains("not decoded") || lower.contains("decode") || lower.contains("unavailable") || lower.contains("extractor") {
        ("audio.decode", "warning")
    } else if lower.contains("audio")
        || lower.contains("bank")
        || lower.contains("enginesynth")
        || lower.contains("modularcar")
        || lower.contains("synth parameters")
    {
        ("audio.reference", "warning")
    } else if lower.starts_with("missing shared") {
        ("visual.shared_missing", "warning")
    } else if lower.contains("texture") || lower.contains(".swatchbin") || lower.contains("png") {
        ("visual.texture", "warning")
    } else if lower.contains("beam") || lower.contains("projector") || lower.contains("lamp") {
        ("visual.lights", "info")
    } else if lower.contains("wheel") || lower.contains("tire") || lower.contains("brake") {
        ("visual.wheels", "warning")
    } else if lower.contains(" mesh ") || lower.contains(" material ") {
        ("visual.mesh", "warning")
    } else if lower.contains("locators") || lower.contains("panel") {
        ("visual.rig", "warning")
    } else {
        ("general", "warning")
    };
    json!({"code":code, "severity":severity, "message":message})
}

/// JSON schemas for the files in a pack, written beside them.
pub const SCHEMAS: [(&str, &str); 3] = [
    ("manifest.schema.json", include_str!("../../../docs/schema/manifest.schema.json")),
    ("car.schema.json", include_str!("../../../docs/schema/car.schema.json")),
    ("engine.schema.json", include_str!("../../../docs/schema/engine.schema.json")),
];

fn write_json(path: &Path, value: &Value) -> Result<()> {
    fs::write(path, serde_json::to_vec_pretty(value)?)?;
    Ok(())
}

fn safe_relative(path: &str) -> Result<&str> {
    if path.is_empty()
        || path.contains(['\\', ':'])
        || path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(Error::UnsafeEntry(path.into()));
    }
    Ok(path)
}

fn copy_new(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir_all(target.parent().unwrap())?;
    fs::copy(source, target)?;
    Ok(())
}

struct Staging(PathBuf);

impl Staging {
    fn new(parent: &Path) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".fh6-export-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // This directory was created exclusively by Staging::new.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn destination_parent(install: &GameInstall, destination: &Path) -> Result<PathBuf> {
    if destination.components().any(|c| c == Component::ParentDir)
        || destination.file_name().is_none()
    {
        return Err(Error::Other(
            "Choose a new package folder without parent traversal".into(),
        ));
    }
    let dest = std::path::absolute(destination)?;
    if dest.try_exists()? {
        return Err(Error::Other(format!(
            "Destination already exists: {}",
            dest.display()
        )));
    }
    let parent = dest.parent().unwrap();
    let existing = parent
        .ancestors()
        .find(|p| p.exists())
        .ok_or_else(|| Error::Other("Missing destination volume".into()))?;
    if existing
        .canonicalize()?
        .starts_with(install.root().canonicalize()?)
    {
        return Err(Error::Other(
            "Choose an export folder outside the game installation".into(),
        ));
    }
    fs::create_dir_all(parent)?;
    Ok(parent.to_owned())
}

#[derive(Default)]
struct SharedVisuals {
    archives: BTreeMap<String, Option<zip::ZipArchive<File>>>,
    exported: BTreeSet<String>,
}

impl SharedVisuals {
    fn export(
        &mut self,
        media: &Path,
        package: &Path,
        dependencies: BTreeSet<(String, String)>,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<String>> {
        let mut files = Vec::new();
        for (archive, member) in dependencies {
            safe_relative(&archive)?;
            safe_relative(&member)?;
            let path = format!("shared/visual/{archive}/{member}");
            if !self.exported.contains(&path) {
                if !self.archives.contains_key(&archive) {
                    let zip = match File::open(media.join(&archive)) {
                        Ok(file) => Some(zip::ZipArchive::new(file)?),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                        Err(e) => return Err(e.into()),
                    };
                    self.archives.insert(archive.clone(), zip);
                }
                let Some(zip) = self.archives.get_mut(&archive).and_then(Option::as_mut) else {
                    warnings.push(format!("Missing shared archive {archive}"));
                    continue;
                };
                let mut entry = match zip.by_name(&member) {
                    Ok(entry) => entry,
                    Err(zip::result::ZipError::FileNotFound) => {
                        warnings.push(format!("Missing shared visual asset {archive}/{member}"));
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                let target = package.join(&path);
                fs::create_dir_all(target.parent().unwrap())?;
                std::io::copy(&mut entry, &mut File::create(target)?)?;
                self.exported.insert(path.clone());
            }
            files.push(path);
        }
        Ok(files)
    }
}

#[derive(Default)]
struct AudioCache {
    sources: BTreeMap<String, Value>,
    index_users: BTreeMap<String, Vec<Value>>,
    startup_files: BTreeMap<String, Vec<String>>,
    driving_files: BTreeMap<String, Vec<Value>>,
    wavs: usize,
    unavailable: usize,
    warnings: usize,
    /// Decoded sources by game path, for engine profiles.
    decoded: BTreeMap<String, Decoded>,
    /// Engine profile of each car, with paths relative to the package root.
    profiles: BTreeMap<String, EngineProfile>,
}

impl AudioCache {
    fn car(
        &mut self,
        install: &GameInstall,
        car: &str,
        pack: &Path,
        workspace: &Path,
        loose: Option<&Path>,
        warnings: &mut Vec<String>,
    ) -> Result<Value> {
        let resolved = car_audio::resolve_with_workspace(install, car, workspace)?;
        warnings.extend(resolved.warnings.iter().cloned());
        let mut refs = Vec::new();
        let mut startup = Vec::new();
        let mut driving = Vec::new();
        let mut driving_wavs = Vec::new();
        for source in &resolved.sources {
            safe_relative(&source.path)?;
            let raw = format!("audio/source/{}", source.path);
            if !self.sources.contains_key(&source.path) {
                let copied = pack.join(&raw);
                copy_new(&install.audio_dir().join(&source.path), &copied)?;
                let mut info = json!({"source":raw, "kind":source.kind});
                if matches!(
                    source.kind,
                    AudioSourceKind::EngineSynth | AudioSourceKind::BankSamples
                ) {
                    let decoded = format!("audio/decoded/{}", source.path);
                    let dir = pack.join(&decoded);
                    fs::create_dir_all(&dir)?;
                    let result = match decode_source(&copied, &dir, loose) {
                        Ok(decoded) => decoded,
                        Err(Error::Other(reason)) => {
                            // A later game build can use a different container. Retain the raw
                            // source and discard any clips written before the parse error.
                            fs::remove_dir_all(&dir)?;
                            fs::create_dir(&dir)?;
                            info["decode_error"] = json!(reason);
                            DecodedAudio {
                                warnings: vec![reason],
                                ..Default::default()
                            }
                        }
                        Err(e) => return Err(e),
                    };
                    info["index"] = json!(format!("{decoded}/index.json"));
                    info["wav_count"] = json!(result.clips.len());
                    info["unavailable_count"] = json!(result.unavailable.len());
                    self.wavs += result.clips.len();
                    self.unavailable += result.unavailable.len();
                    self.warnings += result.warnings.len();
                    let starts: Vec<_> = result
                        .clips
                        .iter()
                        .filter(|clip| clip.role == "startup")
                        .map(|clip| format!("{decoded}/{}", clip.file))
                        .collect();
                    if !starts.is_empty() {
                        self.startup_files.insert(source.path.clone(), starts);
                    }
                    if source.kind == AudioSourceKind::EngineSynth {
                        let files = result.clips.iter().map(|clip| json!({
                            "file":format!("{decoded}/{}", clip.file), "role":clip.role, "rpm":clip.rpm
                        })).collect::<Vec<_>>();
                        if !files.is_empty() {
                            self.driving_files.insert(source.path.clone(), files);
                        }
                    }
                    self.decoded.insert(source.path.clone(), Decoded { dir: decoded.clone(), audio: result.clone() });
                    write_json(
                        &dir.join("index.json"),
                        &json!({
                            "source":raw, "clip_paths_relative_to":"this index",
                            "clips":result.clips, "unavailable":result.unavailable, "track_lists":result.track_lists,
                            "warnings":result.warnings
                        }),
                    )?;
                }
                self.sources.insert(source.path.clone(), info);
            }
            let mut reference = self.sources[&source.path].clone();
            reference["roles"] = json!(source.roles);
            if !source.assignments.is_empty() {
                reference["assignments"] = json!(source.assignments);
            }
            if let Some(index) = reference["index"].as_str() {
                self.index_users
                    .entry(index.to_owned())
                    .or_default()
                    .push(json!({
                        "id":car, "roles":source.roles, "manifest":format!("cars/{car}/car.json")
                    }));
            }
            if source.roles.iter().any(|r| r == "AV_STARTUP") {
                if let Some(files) = self.startup_files.get(&source.path) {
                    startup.extend_from_slice(files);
                }
            }
            if source.kind == AudioSourceKind::EngineSynth {
                driving.push(reference.clone());
                if let Some(clips) = self.driving_files.get(&source.path) {
                    driving_wavs.push(
                        json!({"channels":source.roles, "index":reference["index"], "clips":clips}),
                    );
                }
            }
            refs.push(reference);
        }
        let profile = engine_profile::build(car, &resolved, &self.decoded, &install.audio_dir(), "package root");
        self.profiles.insert(car.to_owned(), profile);
        Ok(
            json!({"startup_wavs":startup, "driving_layers":driving, "driving_wavs":driving_wavs, "sources":refs,
            "stock_equipment":resolved.equipment, "omitted_roles":resolved.omitted,
            "notes":"Each sound source has an assignment from this car's XML. Shared recordings carry the selected car IDs in their clip index. Each bank index identifies the original member or sample stream. Driving layers give roles and RPM where authored."}),
        )
    }

    fn finish_indexes(&self, pack: &Path) -> Result<()> {
        for (index, cars) in &self.index_users {
            let path = pack.join(index);
            let mut data: Value = serde_json::from_slice(&fs::read(&path)?)?;
            data["assigned_cars"] = json!(cars);
            write_json(&path, &data)?;
        }
        Ok(())
    }
}

/// Publish the complete selection to a new directory. Paths in manifest.json
/// and car.json are relative to the package root. glTF uses its own URI rules.
pub fn export_mod_pack(
    install: &GameInstall,
    workspace: &Path,
    selected: &[String],
    destination: &Path,
    options: &PackOptions,
    mut progress: impl FnMut(&str),
) -> Result<PackSummary> {
    if selected.is_empty() {
        return Err(Error::Other("Select at least one car to export".into()));
    }
    // Preflight: without the reader, encrypted engine loops cannot be decoded.
    let reader = crate::audio_decode::audio_reader();
    let reader_installed = matches!(reader, Ok(Some(_)));
    let reader_state = match &reader {
        Ok(Some(_)) => "installed".to_string(),
        Ok(None) => "missing".to_string(),
        Err(e) => format!("invalid: {e}"),
    };
    if !reader_installed {
        progress("The audio reader is not installed: encrypted engine loops will stay undecoded.");
    }
    let catalog: BTreeMap<_, _> = list_cars(install)?
        .into_iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();
    let mut seen = BTreeSet::new();
    let mut cars = Vec::new();
    for id in selected {
        let car = catalog
            .get(&id.to_ascii_lowercase())
            .ok_or_else(|| Error::CarNotFound(id.clone()))?;
        if seen.insert(&car.name) {
            cars.push(car);
        }
    }
    let parent = destination_parent(install, destination)?;
    let stage = Staging::new(&parent)?;
    let pack = stage.0.join("package");
    let work = stage.0.join("work");
    let fitments = workspace.join("wheel-fitments.json");
    if fitments.is_file() {
        copy_new(&fitments, &work.join("wheel-fitments.json"))?;
    }
    let library = install.cars_dir().join("_library");
    let loose = std::env::var_os("FH6_ENGINE_AUDIO_DIR").map(PathBuf::from);
    let mut audio = AudioCache::default();
    let mut visuals = SharedVisuals::default();
    let mut manifests = Vec::new();
    let mut warning_count = 0;
    let mut incomplete_audio = Vec::new();
    for (i, entry) in cars.iter().enumerate() {
        let car = &entry.name;
        let prefix = format!("{}/{}  {car}", i + 1, cars.len());
        progress(&format!("{prefix} — reading stock assets"));
        let base = format!("cars/{car}");
        let dir = pack.join(&base);
        let raw = if options.source_zip {
            let raw = dir.join("source.zip");
            copy_new(&entry.zip_path, &raw)?;
            raw
        } else {
            entry.zip_path.clone()
        };
        let extracted = crate::extract::car_dir(&work, car);
        crate::extract::unpack_archive(&raw, car, &extracted)?;
        let assets = crate::assets::parse_car_dir_with_library(car, &extracted, Some(&library))?;
        let mut warnings = assets.warnings.clone();
        let mut models = Vec::new();
        let mut dependencies = BTreeSet::new();
        for lod in stock_lods(&assets) {
            let name = lod.map_or_else(|| "showroom".into(), |i| format!("lod-{i}"));
            progress(&format!("{prefix} — exporting {name}"));
            let opts = ExportOptions {
                lod,
                ..Default::default()
            };
            let stats = export_editable(&assets, &opts, &dir.join("models"), &name)?;
            dependencies.extend(stats.dependencies);
            models.push(json!({"level":name, "file":format!("{base}/models/{name}.gltf"), "triangles":stats.triangles,
                "meshes":stats.meshes, "materials":stats.materials, "bounds_m":stats.bbox}));
        }
        if models.is_empty() {
            return Err(Error::Other(format!(
                "{car} contains no exportable stock body LODs"
            )));
        }
        let glb = if options.glb {
            progress(&format!("{prefix} — writing GLB"));
            let lod = stock_lods(&assets).into_iter().next().flatten();
            let file = format!("{base}/models/{car}.glb");
            export_glb(&assets, &ExportOptions { lod, embed_ao: true, ..Default::default() }, &pack.join(&file))?;
            Some(file)
        } else {
            None
        };
        let mut shared =
            visuals.export(&install.media_dir(), &pack, dependencies, &mut warnings)?;
        if let Some(tire) = &assets.tire_archive {
            let relative = tire
                .strip_prefix(install.media_dir())
                .map_err(|e| Error::Other(e.to_string()))?;
            let path = format!(
                "shared/visual/{}",
                relative.to_string_lossy().replace('\\', "/")
            );
            if !pack.join(&path).is_file() {
                copy_new(tire, &pack.join(&path))?;
            }
            shared.push(path);
        }
        warnings.extend(crate::mod_assets::write_assembly(
            &assets, &extracted, &dir,
        )?);
        progress(&format!("{prefix} — collecting audio"));
        let sound = audio.car(
            install,
            car,
            &pack,
            workspace,
            loose.as_deref(),
            &mut warnings,
        )?;
        let engine = format!("{base}/engine.json");
        let profile = audio.profiles.get(car.as_str());
        let audio_complete = profile.is_some_and(|p| p.layers.iter().any(|l| !l.loops.is_empty()));
        if let Some(profile) = profile {
            warnings.extend(profile.warnings.iter().map(|w| format!("engine profile: {w}")));
            write_json(&pack.join(&engine), &serde_json::to_value(profile)?)?;
        }
        if !audio_complete {
            incomplete_audio.push(car.clone());
        }
        warnings.sort();
        warnings.dedup();
        warning_count += warnings.len();
        let manifest = format!("{base}/car.json");
        let mut car_json = json!({
            "$schema":"schema/car.schema.json",
            "id":car, "paths_relative_to":"package root", "models":models,
            "assembly":format!("{base}/assembly.json"),
            "engine":profile.map(|_| engine.clone()), "audio_complete":audio_complete,
            "shared_visual_sources":shared, "audio":sound,
            "warnings":warnings.iter().map(|w| structured_warning(w)).collect::<Vec<_>>()
        });
        if options.source_zip {
            car_json["source"] = json!(format!("{base}/source.zip"));
        }
        if let Some(glb) = glb {
            car_json["glb"] = json!(glb);
        }
        write_json(&pack.join(&manifest), &car_json)?;
        manifests.push(json!({"id":car, "manifest":manifest, "warnings":warnings.len(), "audio_complete":audio_complete}));
        fs::remove_dir_all(extracted)?;
    }
    audio.finish_indexes(&pack)?;
    for (name, text) in SCHEMAS {
        let path = pack.join("schema").join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, text)?;
    }
    write_json(
        &pack.join("manifest.json"),
        &json!({
            "$schema":"schema/manifest.schema.json",
            "format":"fh6-car-mod-pack", "version":PACK_VERSION,
            "exporter":{
                "name":"fh6-car-extractor", "version":env!("CARGO_PKG_VERSION"),
                "build":crate::BUILD_ID, "audio_decoder":crate::AUDIO_DECODER_ID
            },
            "preflight":{
                "audio_reader":reader_state, "audio_complete":incomplete_audio.is_empty(),
                "incomplete_audio":incomplete_audio
            },
            "options":{"source_zip":options.source_zip, "glb":options.glb},
            "cars":manifests, "warning_count":warning_count + audio.warnings, "audio":{
                "unique_sources":audio.sources.len(), "wav_count":audio.wavs, "unavailable_clip_count":audio.unavailable
            }
        }),
    )?;
    if destination.try_exists()? {
        return Err(Error::Other(format!(
            "Destination already exists: {}",
            destination.display()
        )));
    }
    fs::rename(&pack, destination)?;
    Ok(PackSummary {
        path: destination.to_owned(),
        cars: cars.len(),
        wavs: audio.wavs,
        unavailable_clips: audio.unavailable,
        warnings: warning_count + audio.warnings,
        incomplete_audio,
        reader_installed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive_entry(path: &Path, name: &str, data: &[u8]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        zip.start_file(
            name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(data).unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn attributes_shared_waves_to_each_selected_car_and_omits_unfitted_equipment() {
        let fixture = Staging::new(&std::env::temp_dir()).unwrap();
        let root = fixture.0.join("game");
        let pack = fixture.0.join("output");
        let audio_dir = root.join("media/Audio");
        for dir in ["Cars", "EngineSynth", "FMODBanks", "ModularCars"] {
            fs::create_dir_all(audio_dir.join(dir)).unwrap();
        }
        fs::create_dir_all(root.join("media/Cars")).unwrap();
        fs::write(root.join(GameInstall::EXE), []).unwrap();
        fs::write(
            fixture.0.join("stock-audio-equipment.json"),
            r#"{"car_a":{"aspiration":"Natural"},"car_b":{"aspiration":"Twin Turbo"}}"#,
        )
        .unwrap();
        fs::write(audio_dir.join("Cars/ModularCarConfig.xml"), r#"<ModularCarConfig>
            <PropertyTemplate Name="Shared" AV_STARTUP="Starter" AV_TOPUP="Roof" AV_HOODOPEN="Hood"/>
            <PartType Name="AV_TOPUP" TargetInstrument="AV_TOPUP"/>
            <PartType Name="AV_STARTUP" TargetInstrument="AV_STARTUP"/>
            <PartType Name="AV_HOODOPEN" TargetInstrument="AV_HOODOPEN"/>
            <PartLevelTable Name="EngineSynthTurbo"><Profiles><PartLevelProfile Name="Track" Stock="Turbo"/></Profiles></PartLevelTable>
            </ModularCarConfig>"#).unwrap();
        for name in ["Starter", "Hood", "Roof"] {
            fs::write(audio_dir.join(format!("FMODBanks/{name}.bank")), []).unwrap();
        }
        let mut clip = vec![0; 64];
        clip[..4].copy_from_slice(&crate::animation::MOJO_MAGIC.to_le_bytes());
        clip.extend_from_slice(b"AudioEvent:/Master/Cars/Autovista/AV_HOODOPEN\0");
        // A short PCM16 mono WAV with four exact PCM sample values.
        let mut wav = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data\x08\0\0\0".to_vec();
        wav.extend([0, 0, 45, 0, 80, 0, 0, 0]);
        for bank in ["Main", "Turbo", "OtherDonor"] {
            archive_entry(
                &audio_dir.join(format!("EngineSynth/{bank}.zip")),
                "Idle_750_ADPCM.wav",
                &wav,
            );
            fs::write(audio_dir.join(format!("EngineSynth/{bank}.xml")), []).unwrap();
        }
        for car in ["Car_A", "Car_B", "Unselected"] {
            let engine = if car == "Unselected" {
                "OtherDonor"
            } else {
                "Main"
            };
            fs::write(audio_dir.join(format!("ModularCars/{car}-Engine.xml")),format!(
                r#"<ModularCar><Channel Name="Engine" Stock="{engine}"/><Channel Name="Turbo" Profile="Track"/></ModularCar>"#)).unwrap();
            fs::write(
                audio_dir.join(format!("ModularCars/{car}-Model.xml")),
                r#"<ModularCar><PropertyTemplate Source="Shared"/></ModularCar>"#,
            )
            .unwrap();
            archive_entry(
                &root.join(format!("media/Cars/{car}.zip")),
                "scene/clip/car.clipd",
                &clip,
            );
        }
        let install = GameInstall::from_path(&root).unwrap();
        let mut cache = AudioCache::default();
        let mut warnings = Vec::new();
        let a = cache
            .car(&install, "Car_A", &pack, &fixture.0, None, &mut warnings)
            .unwrap();
        let b = cache
            .car(&install, "Car_B", &pack, &fixture.0, None, &mut warnings)
            .unwrap();
        cache.finish_indexes(&pack).unwrap();
        assert_eq!(cache.wavs, 2);
        assert_eq!(a["driving_wavs"].as_array().unwrap().len(), 1);
        assert_eq!(b["driving_wavs"].as_array().unwrap().len(), 2);
        let src = a["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["source"] == "audio/source/FMODBanks/Hood.bank")
            .unwrap();
        assert_eq!(src["assignments"][0]["template"], "Shared");
        assert_eq!(
            src["assignments"][0]["animation_member"],
            "scene/clip/car.clipd"
        );
        assert!(!pack.join("audio/source/FMODBanks/Roof.bank").exists());
        assert!(!pack
            .join("audio/source/EngineSynth/OtherDonor.zip")
            .exists());
        for (bank, expected) in [("Main", vec!["Car_A", "Car_B"]), ("Turbo", vec!["Car_B"])] {
            let path = pack.join(format!("audio/decoded/EngineSynth/{bank}.zip/index.json"));
            let index: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            let ids: Vec<_> = index["assigned_cars"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, expected);
            assert_eq!(index["clips"][0]["role"], "idle");
        }
        // Each car gets an engine profile that names every field its schema requires.
        let schema: Value = serde_json::from_str(SCHEMAS[2].1).unwrap();
        for car in ["Car_A", "Car_B"] {
            let profile = serde_json::to_value(&cache.profiles[car]).unwrap();
            for key in schema["required"].as_array().unwrap() {
                assert!(profile.get(key.as_str().unwrap()).is_some(), "{car} engine.json lacks {key}");
            }
            assert_eq!(profile["paths_relative_to"], "package root");
        }
    }

    #[test]
    fn schemas_are_valid_json_with_required_fields() {
        for (name, text) in SCHEMAS {
            let schema: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(schema["required"].as_array().is_some_and(|r| !r.is_empty()), "{name}");
            for key in schema["required"].as_array().unwrap() {
                assert!(schema["properties"].get(key.as_str().unwrap()).is_some(), "{name}: {key} undocumented");
            }
        }
        let manifest: Value = serde_json::from_str(SCHEMAS[0].1).unwrap();
        assert_eq!(manifest["properties"]["version"]["const"], PACK_VERSION);
    }

    #[test]
    fn warnings_carry_a_code_and_severity() {
        let w = structured_warning("No playable engine RPM layer");
        assert_eq!((w["code"].as_str(), w["severity"].as_str()), (Some("audio.engine_missing"), Some("error")));
        assert_eq!(structured_warning("Missing shared archive x.zip")["code"], "visual.shared_missing");
        assert_eq!(structured_warning("EngineSynth/Main.zip: not decoded")["code"], "audio.decode");
        assert_eq!(structured_warning("Burbles: no separate FMOD bank found for X")["code"], "audio.reference");
        assert_eq!(structured_warning("body.modelbin mesh 3: bad index")["code"], "visual.mesh");
        assert_eq!(structured_warning("something odd")["code"], "general");
        assert_eq!(structured_warning("something odd")["message"], "something odd");
    }

    #[test]
    fn selection_and_failure_leave_destination_and_game_untouched() {
        let fixture = Staging::new(&std::env::temp_dir()).unwrap();
        let root = fixture.0.join("game");
        fs::create_dir_all(root.join("media/Cars")).unwrap();
        fs::write(root.join(GameInstall::EXE), []).unwrap();
        fs::write(root.join("media/Cars/Broken.zip"), b"broken zip").unwrap();
        let install = GameInstall::from_path(&root).unwrap();
        let work = fixture.0.join("work");
        let dest = fixture.0.join("out");
        let run = |cars: &[&str], path: &Path| {
            let ids = cars.iter().map(|id| id.to_string()).collect::<Vec<_>>();
            export_mod_pack(&install, &work, &ids, path, &PackOptions::default(), |_| {})
        };
        assert!(run(&[], &dest).is_err());
        assert!(matches!(
            run(&["../Broken"], &dest),
            Err(Error::CarNotFound(_))
        ));
        assert!(matches!(
            run(&["broken", "Broken"], &dest),
            Err(Error::Zip(_))
        ));
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
        assert!(run(&["Broken"], &root.join("media/new/output")).is_err());
        assert!(!root.join("media/new").exists());
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("keep.txt"), b"keep").unwrap();
        assert!(run(&["Broken"], &dest).is_err());
        assert_eq!(fs::read(dest.join("keep.txt")).unwrap(), b"keep");
    }
}
