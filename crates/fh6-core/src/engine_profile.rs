//! A ready-to-play description of a car's stock engine sound.
//!
//! The mod pack writes one `engine.json` per car and the preview plays the same
//! description, so what you hear in the preview is what the pack contains.
//! Every EngineSynth loop holds a whole number of four-stroke cycles, which lets
//! a player lock all loops of a layer to one shared engine phase.

use crate::audio_decode::{decode_source, AudioClip, DecodedAudio};
use crate::car_audio::{self, AudioSource, AudioSourceKind, CarAudio, StockGearing};
use crate::{GameInstall, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const FORMAT: &str = "fh6-engine-profile";
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineProfile {
    pub format: String,
    pub version: u32,
    /// Exporter build that wrote this profile.
    pub build: String,
    pub car: String,
    /// Directory that every `file` in this profile is relative to.
    pub paths_relative_to: String,
    pub idle_rpm: Option<f32>,
    pub redline_rpm: Option<f32>,
    /// The car XML's `RPMScalar`: engine RPM is multiplied by it before choosing recordings.
    pub rpm_scalar: f32,
    pub aspiration: Option<String>,
    pub gearing: Option<StockGearing>,
    /// Continuous layers, each driven by one control value.
    pub layers: Vec<SynthLayer>,
    /// Event sounds by the role that triggers them, such as `AV_STARTUP`, `Limiter`,
    /// `GearCrack`, `Backfire` or `AV_DOOROPEN_L`. Choose one clip at random per event.
    pub one_shots: BTreeMap<String, Vec<OneShot>>,
    /// Properties from the car's ModularCar XML, such as the `Burbles` or `GearCrack` profile.
    pub properties: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SynthLayer {
    /// Engine, Exhaust, Intake, Transmission, Turbo, …
    pub channel: String,
    /// The original EngineSynth archive, relative to the game's Audio folder.
    pub source: String,
    /// `EngineRPM`, `TransmissionRPM` or `TurboRPM`.
    pub control: String,
    pub control_factor: f32,
    pub master_volume: f32,
    pub min_rpm: f32,
    pub max_rpm: f32,
    pub rpm_smoothing: Option<f32>,
    /// Volume curves by input type, as `[key, linear gain]` points. Normalised inputs
    /// (`NormEngineRPM`, `NormTransmissionRPM`) divide the control value by `max_rpm`.
    pub curves: BTreeMap<String, Vec<[f32; 2]>>,
    pub gear_crack: Option<GearCrack>,
    pub loops: Vec<LoopClip>,
    /// Granular sweeps. Their grain analysis data is not decoded yet.
    pub sweeps: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoopClip {
    pub file: String,
    /// `idle`, `acceleration` (on load) or `deceleration` (off load).
    pub band: String,
    pub rpm: f32,
    /// Whole four-stroke cycles in the seamless loop. Playback rate is
    /// `control / rpm`, and one cycle lasts `frames / cycles` frames.
    pub cycles: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
    pub peak: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OneShot {
    pub file: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
    pub peak: f32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GearCrack {
    pub min_rpm: f32,
    pub volume: f32,
    pub on_downshift: bool,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub decay_ms: f32,
    pub sustain: f32,
    pub release_ms: f32,
}

/// Decoded clips of one source. `dir` is relative to the profile's root and uses `/`.
pub struct Decoded {
    pub dir: String,
    pub audio: DecodedAudio,
}

/// Whole cycles in a loop. The table's count is kept when the file length agrees with it.
pub fn loop_cycles(clip: &AudioClip, rpm: f32) -> u32 {
    let seconds = clip.frames as f64 / f64::from(clip.sample_rate.max(1));
    let measured = seconds * f64::from(rpm) / 120.0;
    match clip.cycles {
        Some(n) if (f64::from(n) - measured).abs() < 0.5 => n,
        _ => measured.round().max(1.0) as u32,
    }
}

fn peak(clip: &AudioClip) -> f32 {
    clip.peak_pcm16.map_or(1.0, |p| f32::from(p) / 32768.0)
}

fn attr(attrs: &BTreeMap<String, String>, key: &str) -> Option<f32> {
    attrs
        .get(key)
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
}

struct SynthXml {
    channel: BTreeMap<String, String>,
    curves: BTreeMap<String, Vec<[f32; 2]>>,
    gear_crack: Option<GearCrack>,
}

fn read_synth_xml(path: &Path) -> Result<SynthXml> {
    let mut xml = SynthXml {
        channel: BTreeMap::new(),
        curves: BTreeMap::new(),
        gear_crack: None,
    };
    // Points follow the curve element that contains them. Only VolumeCurve
    // points are volume curves; the other curve containers are skipped.
    let mut current: Option<String> = None;
    car_audio::visit_xml(path, "EngineSynthParameters", |name, attrs| match name {
        "Channel" => xml.channel = attrs,
        "VolumeCurve" => current = attrs.get("InputType").cloned(),
        "GearShiftCompleteVolumeCurve" | "GranularBalanceMinCurve" | "GranularBalanceMaxCurve" => {
            current = None
        }
        "Point" => {
            if let (Some(curve), Some(key), Some(value)) =
                (&current, attr(&attrs, "Key"), attr(&attrs, "Value"))
            {
                if value >= 0.0 {
                    xml.curves.entry(curve.clone()).or_default().push([key, value]);
                }
            }
        }
        "GearCrack" => {
            xml.gear_crack = Some(GearCrack {
                min_rpm: attr(&attrs, "MinRPM").unwrap_or(0.0),
                volume: attr(&attrs, "Volume").unwrap_or(1.0),
                on_downshift: attrs
                    .get("OnGearDownToo")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true")),
                attack_ms: attr(&attrs, "AttackLength").unwrap_or(0.0),
                hold_ms: attr(&attrs, "HoldLength").unwrap_or(0.0),
                decay_ms: attr(&attrs, "DecayLength").unwrap_or(0.0),
                sustain: attr(&attrs, "SustainAmplitude").unwrap_or(1.0),
                release_ms: attr(&attrs, "ReleaseLength").unwrap_or(0.0),
            });
            current = None;
        }
        _ => {}
    })?;
    for points in xml.curves.values_mut() {
        points.sort_by(|a, b| a[0].total_cmp(&b[0]));
    }
    Ok(xml)
}

fn read_modular(path: &Path) -> Result<(Option<f32>, BTreeMap<String, String>)> {
    let mut scalar = None;
    let mut properties = BTreeMap::new();
    car_audio::visit_xml(path, "ModularCar", |name, attrs| match name {
        "Parameter" if attrs.get("Name").map(String::as_str) == Some("RPMScalar") => {
            scalar = attr(&attrs, "Stock");
        }
        "Property" => {
            if let (Some(key), Some(value)) = (attrs.get("Name"), attrs.get("Value")) {
                properties.insert(key.clone(), value.clone());
            }
        }
        _ => {}
    })?;
    Ok((scalar, properties))
}

fn layer(source: &AudioSource, decoded: &Decoded, audio_dir: &Path, warnings: &mut Vec<String>) -> Option<SynthLayer> {
    let channel = source.roles.first()?.clone();
    let file = |clip: &AudioClip| format!("{}/{}", decoded.dir, clip.file);
    let mut loops = Vec::new();
    let mut sweeps = Vec::new();
    for clip in &decoded.audio.clips {
        match clip.role.as_str() {
            "idle" | "acceleration" | "deceleration" => {
                let Some(rpm) = clip.rpm.filter(|&r| r > 0).map(|r| r as f32) else {
                    continue;
                };
                loops.push(LoopClip {
                    file: file(clip),
                    band: clip.role.clone(),
                    rpm,
                    cycles: loop_cycles(clip, rpm),
                    sample_rate: clip.sample_rate,
                    channels: clip.channels,
                    frames: clip.frames,
                    peak: peak(clip),
                });
            }
            "acceleration_sweep" | "deceleration_sweep" => sweeps.push(file(clip)),
            _ => {}
        }
    }
    if loops.is_empty() {
        let missing = decoded.audio.unavailable.len();
        warnings.push(if missing > 0 {
            format!("{channel}: {missing} recordings could not be decoded; the layer is silent")
        } else {
            format!("{channel}: the source has no RPM loops")
        });
        return None;
    }
    loops.sort_by(|a, b| a.band.cmp(&b.band).then(a.rpm.total_cmp(&b.rpm)));
    let xml_path = audio_dir.join(&source.path).with_extension("xml");
    let xml = match read_synth_xml(&xml_path) {
        Ok(xml) => Some(xml),
        Err(e) => {
            warnings.push(format!("{channel}: synth parameters unavailable ({e}); using unity gain"));
            None
        }
    };
    let channel_attr = |key: &str| xml.as_ref().and_then(|x| attr(&x.channel, key));
    let control = xml
        .as_ref()
        .and_then(|x| x.channel.get("ControlParameter").cloned())
        .unwrap_or_else(|| "EngineRPM".into());
    let max_loop = loops.iter().map(|l| l.rpm).fold(0.0, f32::max);
    Some(SynthLayer {
        channel,
        source: source.path.clone(),
        control,
        control_factor: channel_attr("ControlValueFactor").unwrap_or(1.0),
        master_volume: channel_attr("MasterVolume").filter(|v| *v >= 0.0).unwrap_or(1.0),
        min_rpm: channel_attr("MinRPM").unwrap_or(0.0),
        max_rpm: channel_attr("MaxRPM").filter(|v| *v > 0.0).unwrap_or(max_loop),
        rpm_smoothing: channel_attr("RPMSmoothing"),
        curves: xml.as_ref().map(|x| x.curves.clone()).unwrap_or_default(),
        gear_crack: xml.and_then(|x| x.gear_crack),
        loops,
        sweeps,
    })
}

/// Build the profile from decoded sources keyed by their game-relative source path.
pub fn build(
    car: &str,
    audio: &CarAudio,
    decoded: &BTreeMap<String, Decoded>,
    audio_dir: &Path,
    paths_relative_to: &str,
) -> EngineProfile {
    let mut warnings = Vec::new();
    let mut layers = Vec::new();
    let mut one_shots: BTreeMap<String, Vec<OneShot>> = BTreeMap::new();
    let mut rpm_scalar = None;
    let mut properties = BTreeMap::new();
    for source in &audio.sources {
        match source.kind {
            AudioSourceKind::EngineSynth => match decoded.get(&source.path) {
                Some(d) => layers.extend(layer(source, d, audio_dir, &mut warnings)),
                None => warnings.push(format!("{}: not decoded", source.path)),
            },
            AudioSourceKind::BankSamples => {
                let Some(d) = decoded.get(&source.path) else { continue };
                for role in &source.roles {
                    let clips = one_shots.entry(role.clone()).or_default();
                    for clip in &d.audio.clips {
                        clips.push(OneShot {
                            file: format!("{}/{}", d.dir, clip.file),
                            sample_rate: clip.sample_rate,
                            channels: clip.channels,
                            frames: clip.frames,
                            peak: peak(clip),
                        });
                    }
                }
            }
            AudioSourceKind::Config
                if source.path.starts_with("ModularCars/") && source.path.ends_with("-Engine.xml") =>
            {
                match read_modular(&audio_dir.join(&source.path)) {
                    Ok((scalar, props)) => {
                        rpm_scalar = scalar;
                        properties = props;
                    }
                    Err(e) => warnings.push(format!("{}: {e}", source.path)),
                }
            }
            _ => {}
        }
    }
    one_shots.retain(|_, clips| !clips.is_empty());
    let engine_layers = || layers.iter().filter(|l: &&SynthLayer| l.control == "EngineRPM");
    let idle_rpm = engine_layers()
        .flat_map(|l| l.loops.iter().filter(|c| c.band == "idle").map(|c| c.rpm))
        .reduce(f32::min)
        .or_else(|| engine_layers().map(|l| l.min_rpm).filter(|r| *r > 0.0).reduce(f32::min));
    let equipment = audio.equipment.clone().unwrap_or_default();
    let redline_rpm = equipment
        .redline_rpm
        .filter(|r| r.is_finite() && *r > 0.0)
        .or_else(|| {
            engine_layers()
                .flat_map(|l| l.loops.iter().map(|c| c.rpm))
                .reduce(f32::max)
                .map(|r| r * 0.97)
        });
    if engine_layers().next().is_none() {
        warnings.push("No playable engine RPM layer".into());
    }
    EngineProfile {
        format: FORMAT.into(),
        version: VERSION,
        build: crate::BUILD_ID.into(),
        car: car.into(),
        paths_relative_to: paths_relative_to.into(),
        idle_rpm,
        redline_rpm,
        rpm_scalar: rpm_scalar.filter(|s| *s > 0.0).unwrap_or(1.0),
        aspiration: equipment.aspiration,
        gearing: equipment.gearing,
        layers,
        one_shots,
        properties,
        warnings,
    }
}

/// Decode or reuse one source under `root/audio/decoded/<source>`. An index with
/// missing recordings is decoded again, because a reader may have been installed since.
pub fn decode_cached(
    install: &GameInstall,
    source: &str,
    root: &Path,
    loose: Option<&Path>,
) -> Result<Decoded> {
    let dir_rel = format!("audio/decoded/{source}");
    let dir = root.join(&dir_rel);
    let index = dir.join("index.json");
    if let Ok(bytes) = fs::read(&index) {
        if let Ok(audio) = serde_json::from_slice::<DecodedAudio>(&bytes) {
            if audio.unavailable.is_empty() {
                return Ok(Decoded { dir: dir_rel, audio });
            }
        }
    }
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    let audio = decode_source(&install.audio_dir().join(source), &dir, loose)?;
    fs::write(&index, serde_json::to_vec_pretty(&audio)?)?;
    Ok(Decoded { dir: dir_rel, audio })
}

/// Where the preview keeps decoded audio for this decoder build.
pub fn preview_cache(workspace: &Path) -> PathBuf {
    workspace.join("cache").join("audio").join(crate::AUDIO_DECODER_ID)
}

/// Resolve, decode (cached) and describe one car's stock audio for the preview.
/// Returns the profile and the directory its paths are relative to.
pub fn preview_profile(install: &GameInstall, workspace: &Path, car: &str) -> Result<(EngineProfile, PathBuf)> {
    let root = preview_cache(workspace);
    let loose = std::env::var_os("FH6_ENGINE_AUDIO_DIR").map(PathBuf::from);
    let audio = car_audio::resolve_with_workspace(install, car, workspace)?;
    let mut decoded = BTreeMap::new();
    let mut warnings = audio.warnings.clone();
    for source in &audio.sources {
        if !matches!(source.kind, AudioSourceKind::EngineSynth | AudioSourceKind::BankSamples) {
            continue;
        }
        match decode_cached(install, &source.path, &root, loose.as_deref()) {
            Ok(d) => {
                warnings.extend(d.audio.warnings.iter().map(|w| format!("{}: {w}", source.path)));
                decoded.insert(source.path.clone(), d);
            }
            Err(e) => warnings.push(format!("{}: {e}", source.path)),
        }
    }
    let mut profile = build(car, &audio, &decoded, &install.audio_dir(), "preview audio cache");
    warnings.append(&mut profile.warnings);
    warnings.sort();
    warnings.dedup();
    profile.warnings = warnings;
    let profiles = root.join("profiles");
    fs::create_dir_all(&profiles)?;
    fs::write(profiles.join(format!("{car}.json")), serde_json::to_vec_pretty(&profile)?)?;
    Ok((profile, root))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(frames: u64, cycles: Option<u32>) -> AudioClip {
        AudioClip {
            file: "a.wav".into(),
            source_member: "a".into(),
            role: "acceleration".into(),
            rpm: Some(1025),
            sample_rate: 48000,
            channels: 1,
            frames,
            peak_pcm16: None,
            source_crc32: None,
            track_lists: vec![],
            cycles,
        }
    }

    #[test]
    fn loop_cycles_match_the_recorded_length() {
        // The GT3 RS exhaust's 1025 RPM loop: 2.808 s holds 24 cycles (48 revolutions).
        assert_eq!(loop_cycles(&clip(134_784, Some(24)), 1025.0), 24);
        // A table count that disagrees with the file length is replaced by the length.
        assert_eq!(loop_cycles(&clip(134_784, Some(30)), 1025.0), 24);
        assert_eq!(loop_cycles(&clip(134_784, None), 1025.0), 24);
    }

    #[test]
    fn synth_xml_keeps_volume_curves_and_skips_other_point_lists() {
        let dir = std::env::temp_dir().join(format!("fh6-synth-xml-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.xml");
        fs::write(
            &path,
            r#"<EngineSynthParameters>
  <Channel MasterVolume="0.79" ControlParameter="TransmissionRPM" MinRPM="1000" MaxRPM="50000" ControlValueFactor="2" />
  <VolumeCurves>
    <VolumeCurve InputType="NormTransmissionRPM"><Point Key="0.1" Value="0.6" /><Point Key="0.02" Value="0.06" /></VolumeCurve>
  </VolumeCurves>
  <GearShiftCompleteVolumeCurve><Point Key="0" Value="1" /></GearShiftCompleteVolumeCurve>
  <GearCrack MinRPM="4000" Volume="1" OnGearDownToo="False" AttackLength="200" HoldLength="100" DecayLength="33" SustainAmplitude="1" ReleaseLength="200" />
</EngineSynthParameters>"#,
        )
        .unwrap();
        let xml = read_synth_xml(&path).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(xml.curves.len(), 1);
        assert_eq!(xml.curves["NormTransmissionRPM"], vec![[0.02, 0.06], [0.1, 0.6]]);
        assert_eq!(attr(&xml.channel, "ControlValueFactor"), Some(2.0));
        let crack = xml.gear_crack.unwrap();
        assert_eq!((crack.min_rpm, crack.on_downshift), (4000.0, false));
    }
}
