//! Resolve the audio files named by the car's stock engine and model XML.
//! Paths are relative to media/Audio. Template and part-level banks can be
//! shared by many cars, and accessory/boost profiles can be equipment-dependent.

use crate::{Error, GameInstall, Result};
use quick_xml::{events::Event, Reader, XmlVersion};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSourceKind {
    Config,
    EngineSynth,
    Bank,
    BankSamples,
}

#[derive(Debug, Serialize)]
pub struct AudioSource {
    pub path: String,
    pub roles: Vec<String>,
    pub kind: AudioSourceKind,
    pub assignments: Vec<AudioAssignment>,
}

/// One path from this car's XML to the bank. File paths in an assignment
/// refer to the packaged copy. A clip member is inside the car's source.zip.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct AudioAssignment {
    pub config: String,
    pub selector: &'static str,
    pub slot: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock_table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animation_member: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock_aspiration: Option<String>,
}

impl AudioAssignment {
    fn new(path: &str, selector: &'static str, slot: &str, value: &str) -> Self {
        Self {
            config: format!("audio/source/{path}"),
            selector,
            slot: slot.into(),
            value: value.into(),
            template: None,
            stock_table: None,
            animation_member: None,
            stock_aspiration: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StockGearing {
    pub final_drive: f32,
    pub reverse: f32,
    pub forward: Vec<f32>,
    pub shift_seconds: f32,
}

#[derive(Clone, Default, Debug, Deserialize, Serialize)]
pub struct StockAudioEquipment {
    pub aspiration: Option<String>,
    pub redline_rpm: Option<f32>,
    pub gearing: Option<StockGearing>,
}

pub fn read_equipment(workspace: &Path, car: &str) -> Result<Option<StockAudioEquipment>> {
    let bytes = match fs::read(workspace.join("stock-audio-equipment.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut records: BTreeMap<String, StockAudioEquipment> = serde_json::from_slice(&bytes)?;
    Ok(records.remove(&car.to_ascii_lowercase()))
}

#[derive(Debug, Default, Serialize)]
pub struct CarAudio {
    pub sources: Vec<AudioSource>,
    pub warnings: Vec<String>,
    pub omitted: BTreeMap<String, String>,
    pub equipment: Option<StockAudioEquipment>,
}

type Attributes = BTreeMap<String, String>;

/// Read element attributes from these attribute-only configuration formats.
pub(crate) fn visit_xml(path: &Path, root: &str, mut visit: impl FnMut(&str, Attributes)) -> Result<()> {
    let xml = fs::read_to_string(path)?;
    let mut reader = Reader::from_str(&xml);
    let mut depth = 0usize;
    let mut seen_root = false;
    let invalid = |why: String| Error::Other(format!("{}: {why}", path.display()));
    loop {
        let event = reader.read_event().map_err(|e| invalid(e.to_string()))?;
        let open = matches!(event, Event::Start(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                let name = tag.name();
                let name = name.as_ref();
                if depth == 0 {
                    if seen_root || name != root {
                        return Err(invalid(format!("expected {root} root")));
                    }
                    seen_root = true;
                }
                let mut attrs = Attributes::new();
                for attr in tag.attributes() {
                    let attr = attr.map_err(|e| invalid(e.to_string()))?;
                    let key = attr.key.as_ref();
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|e| invalid(e.to_string()))?;
                    attrs.insert(key.to_owned(), value.into_owned());
                }
                visit(name, attrs);
                depth += usize::from(open);
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Eof if seen_root && depth == 0 => return Ok(()),
            Event::Eof => return Err(invalid("incomplete document".into())),
            _ => {}
        }
    }
}

#[derive(Default)]
struct Rules {
    templates: BTreeMap<String, Attributes>,
    instruments: BTreeMap<String, Vec<String>>,
    // Part-level table -> profile -> stock choice. An empty choice means off.
    levels: BTreeMap<String, Attributes>,
}

impl Rules {
    fn read(path: &Path) -> Result<Self> {
        let mut rules = Self::default();
        let mut table = String::new();
        visit_xml(path, "ModularCarConfig", |tag, mut attrs| {
            let Some(name) = attrs.remove("Name") else {
                return;
            };
            match tag {
                "PropertyTemplate" => {
                    rules.templates.insert(name, attrs);
                }
                "PartType" => {
                    if let Some(target) = attrs.remove("TargetInstrument") {
                        rules.instruments.entry(name).or_default().push(target);
                    }
                }
                "PartLevelTable" => {
                    table = name;
                }
                "PartLevelProfile" => {
                    if let Some(stock) = attrs.remove("Stock") {
                        rules
                            .levels
                            .entry(table.clone())
                            .or_default()
                            .insert(name.to_ascii_lowercase(), stock);
                    }
                }
                _ => {}
            }
        })?;
        Ok(rules)
    }
}

/// Only paths inventoried as direct children of these game asset folders can
/// become output paths. Lookups follow the game's case-insensitive naming.
fn inventory(root: &Path, dir: &str) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    let entries = match fs::read_dir(root.join(dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            if let Some(name) = entry.file_name().to_str() {
                files.insert(name.to_ascii_lowercase(), format!("{dir}/{name}"));
            }
        }
    }
    Ok(files)
}

#[derive(Default)]
struct Selection {
    files: BTreeMap<String, (AudioSourceKind, BTreeSet<String>)>,
    assignments: BTreeMap<String, BTreeSet<AudioAssignment>>,
    warnings: BTreeSet<String>,
    omitted: BTreeMap<String, String>,
}

impl Selection {
    fn add(&mut self, path: &str, kind: AudioSourceKind, role: &str) {
        self.files
            .entry(path.to_owned())
            .or_insert_with(|| (kind, BTreeSet::new()))
            .1
            .insert(role.into());
    }

    fn family(
        &mut self,
        role: &str,
        base: &str,
        directory: &BTreeMap<String, String>,
        members: &[(&str, AudioSourceKind)],
        assignment: &AudioAssignment,
    ) {
        if base.is_empty() || base.eq_ignore_ascii_case("None") {
            return;
        }
        let is_bank = members
            .first()
            .is_some_and(|(_, k)| *k == AudioSourceKind::Bank);
        let mut missing = Vec::new();
        for &(ext, kind) in members {
            let name = format!("{}{ext}", base.to_ascii_lowercase());
            if let Some(path) = directory.get(&name) {
                self.add(path, kind, role);
                self.assignments
                    .entry(path.clone())
                    .or_default()
                    .insert(assignment.clone());
            } else {
                missing.push(ext);
            }
        }
        if is_bank && missing.len() == members.len() {
            self.warnings
                .insert(format!("{role}: no separate FMOD bank found for {base}"));
        } else {
            let folder = if is_bank { "FMODBanks" } else { "EngineSynth" };
            for ext in missing {
                self.warnings
                    .insert(format!("{role}: missing {folder}/{base}{ext}"));
            }
        }
    }
}

#[derive(Default)]
struct CarConfig {
    templates: Vec<String>,
    properties: Attributes,
    stock_channels: Attributes,
    channel_profiles: Attributes,
}

impl CarConfig {
    fn read(path: &Path) -> Result<Self> {
        let mut c = Self::default();
        visit_xml(path, "ModularCar", |tag, mut a| match tag {
            "PropertyTemplate" => {
                if let Some(name) = a.remove("Source") {
                    c.templates.push(name);
                }
            }
            "Property" => {
                if let (Some(key), Some(value)) = (a.remove("Name"), a.remove("Value")) {
                    c.properties.insert(key, value);
                }
            }
            "Channel" => {
                if let Some(name) = a.remove("Name") {
                    if let Some(stock) = a.remove("Stock") {
                        c.stock_channels.insert(name.clone(), stock);
                    }
                    if let Some(profile) = a.remove("Profile") {
                        c.channel_profiles.insert(name, profile);
                    }
                }
            }
            _ => {}
        })?;
        Ok(c)
    }
}

/// A generic Forzavista template binds many optional accessories. Car-local
/// Mojo clips link just the events actually authored for this vehicle.
fn clip_events(install: &GameInstall, car: &str) -> Result<BTreeMap<String, String>> {
    if car.is_empty() || car.contains(['/', '\\', ':']) || car == "." || car == ".." {
        return Err(Error::CarNotFound(car.to_owned()));
    }
    let file = match fs::File::open(install.cars_dir().join(format!("{car}.zip"))) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e.into()),
    };
    let mut archive = zip::ZipArchive::new(file)?;
    let mut events = BTreeMap::new();
    for i in 0..archive.len() {
        let name = archive.by_index_raw(i)?.name()?.into_owned();
        if !name.to_ascii_lowercase().ends_with(".clipd") {
            continue;
        }
        let mut bytes = Vec::new();
        archive.by_index(i)?.read_to_end(&mut bytes)?;
        if !crate::animation::parse_header(&bytes).is_some_and(|h| h.magic_ok) {
            continue;
        }
        for event in crate::animation::scan(&bytes).audio_events {
            if let Some(role) = event.strip_prefix("AudioEvent:/Master/Cars/Autovista/") {
                events
                    .entry(role.to_owned())
                    .or_insert_with(|| name.clone());
            }
        }
    }
    Ok(events)
}

fn boost_channel(role: &str) -> bool {
    matches!(role, "Turbo" | "SuperCSC" | "SuperDSC")
}

fn has_stock_boost(role: &str, aspiration: Option<&str>) -> bool {
    match role {
        "Turbo" => matches!(
            aspiration,
            Some("Turbo" | "Twin Turbo" | "Quad Turbo" | "Both Turbo/SC")
        ),
        "SuperCSC" => aspiration == Some("CSC"),
        "SuperDSC" => aspiration == Some("DSC"),
        _ => false,
    }
}

/// Resolve stock mappings conservatively when there is no equipment catalog.
pub fn resolve(install: &GameInstall, car: &str) -> Result<CarAudio> {
    resolve_car(install, car, None)
}

pub fn resolve_with_workspace(
    install: &GameInstall,
    car: &str,
    workspace: &Path,
) -> Result<CarAudio> {
    match read_equipment(workspace, car) {
        Ok(equipment) => resolve_car(install, car, equipment),
        Err(e) => {
            let mut audio = resolve_car(install, car, None)?;
            audio
                .warnings
                .push(format!("Could not read stock-audio-equipment.json: {e}"));
            Ok(audio)
        }
    }
}

fn resolve_car(
    install: &GameInstall,
    car: &str,
    equipment: Option<StockAudioEquipment>,
) -> Result<CarAudio> {
    let root = install.audio_dir();
    let mut selection = Selection::default();
    let rule_file = "Cars/ModularCarConfig.xml";
    let rules = if root.join(rule_file).is_file() {
        selection.add(rule_file, AudioSourceKind::Config, "ModularCarConfig");
        Rules::read(&root.join(rule_file)).unwrap_or_else(|e| {
            selection
                .warnings
                .insert(format!("Could not read modular audio mappings: {e}"));
            Rules::default()
        })
    } else {
        selection.warnings.insert(format!("Missing {rule_file}"));
        Rules::default()
    };
    let events = clip_events(install, car).unwrap_or_else(|e| {
        selection
            .warnings
            .insert(format!("Could not read car animation sound events: {e}"));
        BTreeMap::new()
    });
    let aspiration = equipment.as_ref().and_then(|e| e.aspiration.as_deref());
    let configs = inventory(&root, "ModularCars")?;
    let synth = inventory(&root, "EngineSynth")?;
    let banks = inventory(&root, "FMODBanks")?;
    let synth_files = [
        (".zip", AudioSourceKind::EngineSynth),
        (".xml", AudioSourceKind::Config),
    ];
    let bank_files = [
        (".bank", AudioSourceKind::Bank),
        (".assets.bank", AudioSourceKind::BankSamples),
    ];
    let mut defaults = BTreeMap::new();
    let mut properties = BTreeMap::new();
    for group in ["Engine", "Model"] {
        let filename = format!("{car}-{group}.xml");
        let Some(path) = configs.get(&filename.to_ascii_lowercase()) else {
            selection
                .warnings
                .insert(format!("Missing ModularCars/{filename}"));
            continue;
        };
        selection.add(path, AudioSourceKind::Config, group);
        let cfg = match CarConfig::read(&root.join(path)) {
            Ok(cfg) => cfg,
            Err(e) => {
                selection
                    .warnings
                    .insert(format!("Could not read car audio configuration: {e}"));
                continue;
            }
        };
        if group == "Engine"
            && !cfg.stock_channels.contains_key("Engine")
            && !cfg.channel_profiles.contains_key("Engine")
        {
            selection
                .warnings
                .insert(format!("{filename} has no stock engine sound assignment"));
        }
        let mut channel_roles: BTreeSet<_> = cfg.stock_channels.keys().collect();
        channel_roles.extend(cfg.channel_profiles.keys());
        for role in channel_roles {
            let (mut assignment, stock) = if let Some(stock) = cfg.stock_channels.get(role) {
                (
                    AudioAssignment::new(path, "Channel.Stock", role, stock),
                    stock,
                )
            } else {
                let profile = &cfg.channel_profiles[role];
                if profile.is_empty() || profile.eq_ignore_ascii_case("None") {
                    continue;
                }
                let table = format!("EngineSynth{role}");
                let Some(stock) = rules
                    .levels
                    .get(&table)
                    .and_then(|levels| levels.get(&profile.to_ascii_lowercase()))
                else {
                    selection.warnings.insert(format!(
                        "{role}: no stock synth mapping for profile {profile}"
                    ));
                    continue;
                };
                let mut assignment = AudioAssignment::new(path, "Channel.Profile", role, profile);
                assignment.stock_table = Some(table);
                (assignment, stock)
            };
            if stock.is_empty() || stock.eq_ignore_ascii_case("None") {
                continue;
            }
            if boost_channel(role) {
                if !has_stock_boost(role, aspiration) {
                    let why = match aspiration {
                        Some(a) => {
                            format!("Stock aspiration {a} does not establish a {role} installation")
                        }
                        None => "Stock aspiration is unknown".into(),
                    };
                    selection.omitted.insert(role.clone(), why);
                    continue;
                }
                assignment.stock_aspiration = aspiration.map(str::to_owned);
            }
            selection.family(role, stock, &synth, &synth_files, &assignment);
        }
        for name in cfg.templates {
            if let Some(template) = rules.templates.get(&name) {
                for (role, value) in template {
                    let mut assignment =
                        AudioAssignment::new(path, "PropertyTemplate", role, value);
                    assignment.template = Some(name.clone());
                    defaults.insert(role.clone(), assignment);
                }
            } else {
                selection
                    .warnings
                    .insert(format!("Missing audio property template {name}"));
            }
        }
        for (role, value) in cfg.properties {
            let assignment = AudioAssignment::new(path, "Property.Value", &role, &value);
            properties.insert(role, assignment);
        }
    }
    // Explicit overrides also disable inherited defaults (e.g. EV starter).
    defaults.extend(properties);
    for (path, role, applicable) in [
        ("Cars/CarTireMapping.xml", "CarTireMapping", true),
        (
            "Cars/GlobalCarSettings.xml",
            "DrivelineModulation",
            !defaults.is_empty(),
        ),
        ("Cars/CarLODs.xml", "AudioLOD", !defaults.is_empty()),
        (
            "IRMappings.xml",
            "CockpitIR",
            defaults.contains_key("CockpitIR"),
        ),
        (
            "AudioPassbyInfo.xml",
            "PassbyProfile",
            defaults.contains_key("PassbyProfile"),
        ),
    ] {
        if applicable && root.join(path).is_file() {
            selection.add(path, AudioSourceKind::Config, role);
        }
    }
    for (role, mut assignment) in defaults {
        if assignment.value.is_empty() || assignment.value.eq_ignore_ascii_case("None") {
            continue;
        }
        if role == "EngineBank" {
            selection.family(&role, &assignment.value, &banks, &bank_files, &assignment);
            continue;
        }
        let Some(instruments) = rules.instruments.get(&role) else {
            continue;
        };
        if role.starts_with("AV_") && role != "AV_STARTUP" {
            if let Some(member) = events.get(&role) {
                assignment.animation_member = Some(member.clone());
            } else if assignment.template.is_some() {
                selection.omitted.insert(
                    role,
                    "No matching sound event in this car's animation clips".into(),
                );
                continue;
            }
        }
        if role == "AntiLag" || matches!(role.as_str(), "TurboBOV" | "CentrifugalBOV") {
            // All BOV sizes and AntiLag profiles are named even on cars equipped
            // with neither. XML and stock aspiration alone do not select a size
            // or establish a fitted anti-lag upgrade.
            selection.omitted.insert(
                role,
                "Configuration lists effect options without a confirmed stock variant".into(),
            );
            continue;
        }
        for target in instruments {
            let mut binding = assignment.clone();
            let bank = if let Some(levels) = rules.levels.get(target) {
                let Some(stock) = levels.get(&binding.value.to_ascii_lowercase()) else {
                    selection.warnings.insert(format!(
                        "{target}: no stock bank mapping for profile {}",
                        binding.value
                    ));
                    continue;
                };
                binding.stock_table = Some(target.clone());
                stock
            } else {
                &binding.value
            };
            selection.family(target, bank, &banks, &bank_files, &binding);
        }
    }
    Ok(CarAudio {
        sources: selection
            .files
            .into_iter()
            .map(|(path, (kind, roles))| {
                let assignments = selection
                    .assignments
                    .remove(&path)
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                AudioSource {
                    path,
                    kind,
                    roles: roles.into_iter().collect(),
                    assignments,
                }
            })
            .collect(),
        warnings: selection.warnings.into_iter().collect(),
        omitted: selection.omitted,
        equipment,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_stock_profiles_templates_and_overrides_only() {
        let fixture =
            std::env::temp_dir().join(format!("fh6-audio-resolver-{}", std::process::id()));
        fs::create_dir(&fixture).unwrap();
        let audio = fixture.join("media/Audio");
        for dir in ["Cars", "EngineSynth", "ModularCars", "FMODBanks"] {
            fs::create_dir_all(audio.join(dir)).unwrap();
        }
        fs::write(fixture.join(GameInstall::EXE), []).unwrap();
        fs::write(
            audio.join("Cars/ModularCarConfig.xml"),
            r#"<ModularCarConfig>
            <PropertyTemplate Name="Shared" AV_STARTUP="StarterCommon" Door="StarterCommon"/>
            <PartType Name="AV_STARTUP" TargetInstrument="AV_STARTUP"/>
            <PartType Name="Door" TargetInstrument="Door"/>
            <PartLevelTable Name="EngineSynthTransmission"><Profiles>
                <PartLevelProfile Name="Track" Stock="StockGear" Race="RaceGear"/>
            </Profiles></PartLevelTable>
        </ModularCarConfig>"#,
        )
        .unwrap();
        fs::write(
            audio.join("ModularCars/Car-Engine.xml"),
            r#"<ModularCar><GranularEngine>
            <Channel Name="Engine" Stock="ENGINE" Race="RaceEngine"/>
            <Channel Name="Exhaust" Stock="engine"/>
            <Channel Name="Transmission" Profile="track"/>
            <Channel Name="Intake" Stock="../secret"/>
        </GranularEngine><Properties>
            <Property Name="Door" Value="None"/>
        </Properties></ModularCar>"#,
        )
        .unwrap();
        fs::write(
            audio.join("ModularCars/Car-Model.xml"),
            r#"<ModularCar><Properties>
            <PropertyTemplate Source="Shared"/>
            <Property Name="AV_STARTUP" Value="StarterOverride"/>
        </Properties></ModularCar>"#,
        )
        .unwrap();
        for name in [
            "EngineSynth/Engine.zip",
            "EngineSynth/Engine.xml",
            "EngineSynth/StockGear.zip",
            "EngineSynth/StockGear.xml",
            "EngineSynth/RaceEngine.zip",
            "EngineSynth/RaceGear.zip",
            "FMODBanks/StarterCommon.bank",
            "FMODBanks/StarterOverride.bank",
            "FMODBanks/StarterOverride.assets.bank",
            "secret.zip",
        ] {
            fs::write(audio.join(name), []).unwrap();
        }
        let install = GameInstall::from_path(&fixture).unwrap();
        let result = resolve(&install, "CAR").unwrap();
        fs::remove_dir_all(fixture).unwrap();
        let paths: BTreeMap<_, _> = result
            .sources
            .iter()
            .map(|s| (s.path.as_str(), s))
            .collect();
        assert_eq!(paths.len(), 9);
        assert_eq!(paths["EngineSynth/Engine.zip"].roles, ["Engine", "Exhaust"]);
        assert_eq!(paths["EngineSynth/StockGear.zip"].roles, ["Transmission"]);
        assert_eq!(
            paths["FMODBanks/StarterOverride.assets.bank"].kind,
            AudioSourceKind::BankSamples
        );
        assert_eq!(
            paths["FMODBanks/StarterOverride.bank"].roles,
            ["AV_STARTUP"]
        );
        assert_eq!(result.warnings.len(), 2);
        assert!(result
            .warnings
            .iter()
            .all(|w| w.starts_with("Intake: missing EngineSynth/")));
    }
}
