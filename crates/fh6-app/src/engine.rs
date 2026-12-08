//! Exterior engine preview from the same assigned recordings used in a mod pack.
mod levels;
use super::{AppState, CarMotion};
use bevy::audio::{AudioSinkPlayback, Volume};
use bevy::prelude::*;
use bevy::tasks::{block_on, poll_once, IoTaskPool, Task};
use fh6_core::audio_decode::decode_source;
use fh6_core::car_audio::{self, AudioSourceKind};
use fh6_core::GameInstall;
use levels::Levels;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub fn install(app: &mut App) {
    app.init_resource::<PreviewAudio>().add_systems(
        Update,
        (load, mix)
            .chain()
            .after(super::drive_car)
            .after(super::process_requests),
    );
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Band {
    Idle,
    Acceleration,
    Deceleration,
}

struct Recording {
    wav: AudioSource,
    band: Band,
    rpm: f32,
    region: Option<(Duration, Duration)>,
}

struct Layer {
    name: String,
    levels: Arc<Levels>,
    peak: f32,
    clips: Vec<Recording>,
}

#[derive(Default)]
struct Recordings {
    layers: Vec<Layer>,
    startup: Option<(AudioSource, f32)>,
    tuning: Tuning,
    warnings: Vec<String>,
}

#[derive(Default)]
struct Tuning {
    forward: Vec<f32>,
    reverse: Option<f32>,
    redline: Option<f32>,
    shift_seconds: f32,
}

/// Read a forward sampler loop from a PCM WAV. RIFF loop ends are inclusive.
fn loop_region(wav: &[u8], rate: u32, frames: u64) -> Option<(Duration, Duration)> {
    if rate == 0 || wav.get(0..4)? != b"RIFF" || wav.get(8..12)? != b"WAVE" {
        return None;
    }
    let word = |v: &[u8], i: usize| u32::from_le_bytes(v[i..i + 4].try_into().unwrap());
    let mut chunks = &wav[12..];
    while chunks.len() >= 8 {
        let size = word(chunks, 4) as usize;
        let data = chunks.get(8..8 + size)?;
        if &chunks[..4] == b"smpl" && size >= 36 {
            for record in data[36..].chunks_exact(24).take(word(data, 28) as usize) {
                let (start, end) = (u64::from(word(record, 8)), u64::from(word(record, 12)) + 1);
                if word(record, 4) == 0 && start < end && end <= frames {
                    let seconds = |n: u64| Duration::from_secs_f64(n as f64 / rate as f64);
                    return Some((seconds(start), seconds(end - start)));
                }
            }
        }
        chunks = chunks.get(8 + size + (size & 1)..)?;
    }
    None
}

fn recordings(install: &GameInstall, workspace: &Path, car: &str) -> fh6_core::Result<Recordings> {
    let mut data = Recordings::default();
    let scratch = tempfile::tempdir()?;
    let loose = std::env::var_os("FH6_ENGINE_AUDIO_DIR").map(std::path::PathBuf::from);
    let resolved = car_audio::resolve_with_workspace(install, car, workspace)?;
    if let Some(eq) = resolved.equipment {
        data.tuning.redline = eq.redline_rpm.filter(|n| n.is_finite() && *n > 0.0);
        if let Some(gears) = eq.gearing {
            let ratio = |r: f32| (r * gears.final_drive).abs();
            let valid = |r: &f32| r.is_finite() && *r > 0.0;
            let forward: Vec<_> = gears.forward.into_iter().map(ratio).collect();
            if !forward.is_empty() && forward.iter().all(valid) {
                data.tuning.forward = forward;
                data.tuning.reverse = Some(ratio(gears.reverse)).filter(valid);
                data.tuning.shift_seconds = gears.shift_seconds.clamp(0.0, 1.5);
            }
        }
    }
    for (i, source) in resolved.sources.iter().enumerate() {
        let has_role = |s: &str| source.roles.iter().any(|r| r == s);
        let startup = source.kind == AudioSourceKind::BankSamples && has_role("AV_STARTUP");
        // The driver camera is outside the car. Cabin-only microphones, sweeps
        // and shift transients are not steady exterior engine loops.
        let channel = ["Exhaust", "Engine", "Intake"]
            .into_iter()
            .find(|role| has_role(role));
        if !startup && !(source.kind == AudioSourceKind::EngineSynth && channel.is_some()) {
            continue;
        }
        let dir = scratch.path().join(i.to_string());
        let decoded = match decode_source(
            &install.audio_dir().join(&source.path),
            &dir,
            loose.as_deref(),
        ) {
            Ok(d) => d,
            Err(e) => {
                data.warnings.push(format!("{}: {e}", source.path));
                continue;
            }
        };
        data.warnings.extend(
            decoded
                .warnings
                .into_iter()
                .map(|w| format!("{}: {w}", source.path)),
        );
        let mut clips = Vec::new();
        let mut peak = 0.0f32;
        for clip in decoded.clips {
            if startup && clip.role == "startup" && data.startup.is_none() {
                let bytes = std::fs::read(dir.join(clip.file))?;
                data.startup = Some((
                    AudioSource {
                        bytes: bytes.into(),
                    },
                    clip.frames as f32 / clip.sample_rate as f32,
                ));
                continue;
            }
            let band = match clip.role.as_str() {
                "idle" => Band::Idle,
                "acceleration" => Band::Acceleration,
                "deceleration" => Band::Deceleration,
                _ => continue,
            };
            let Some(rpm) = clip.rpm.filter(|&rpm| rpm > 0) else {
                continue;
            };
            let bytes = std::fs::read(dir.join(clip.file))?;
            let region = loop_region(&bytes, clip.sample_rate, clip.frames);
            peak = peak.max(f32::from(clip.peak_pcm16.unwrap_or(32768)) / 32768.0);
            clips.push(Recording {
                wav: AudioSource {
                    bytes: bytes.into(),
                },
                band,
                rpm: rpm as f32,
                region,
            });
        }
        if let Some(name) = channel.filter(|_| !clips.is_empty()) {
            let xml = install.audio_dir().join(&source.path).with_extension("xml");
            let levels = Levels::read(&xml).unwrap_or_else(|| {
                data.warnings.push(format!(
                    "{name} volume curves unavailable; using unity gain"
                ));
                Levels::default()
            });
            data.layers.push(Layer {
                name: name.into(),
                levels: Arc::new(levels),
                peak,
                clips,
            });
        }
    }
    Ok(data)
}

#[derive(Resource, Default)]
pub struct PreviewAudio {
    current: Option<String>,
    pending: Option<Task<fh6_core::Result<Recordings>>>,
    root: Option<Entity>,
    driver: Driver,
    pub status: String,
    pub detail: String,
}

#[derive(Default)]
struct Driver {
    tuning: Tuning,
    radius: f32,
    idle: f32,
    redline: f32,
    rpm: f32,
    load: f32,
    speed: f32,
    gear: usize,
    starter_remaining: f32,
    shift_remaining: f32,
}

impl Driver {
    fn advance(&mut self, dt: f32, speed: f32, power: bool) {
        self.speed = speed;
        self.starter_remaining = (self.starter_remaining - dt).max(0.0);
        let wheel_rpm = speed.abs() * 60.0 / (std::f32::consts::TAU * self.radius);
        let ratios = &self.tuning.forward;
        self.shift_remaining = (self.shift_remaining - dt).max(0.0);
        let previous_gear = self.gear;
        let ratio = if speed < -0.05 {
            self.gear = 0;
            self.tuning.reverse.unwrap_or(ratios[0])
        } else {
            if self.shift_remaining == 0.0
                && self.gear + 1 < ratios.len()
                && wheel_rpm * ratios[self.gear] > self.redline * 0.91
            {
                self.gear += 1;
            } else if self.shift_remaining == 0.0
                && self.gear > 0
                && wheel_rpm * ratios[self.gear - 1] < self.redline * 0.65
            {
                self.gear -= 1;
            }
            ratios[self.gear]
        };
        if self.gear != previous_gear {
            self.shift_remaining = self.tuning.shift_seconds;
        }
        let target = (wheel_rpm * ratio).clamp(self.idle, self.redline);
        self.rpm += (target - self.rpm) * (1.0 - (-dt * 10.0).exp());
        let target_load = if power && self.shift_remaining == 0.0 {
            1.0
        } else {
            0.0
        };
        self.load += (target_load - self.load) * (1.0 - (-dt * 14.0).exp());
    }
}

#[derive(Component)]
struct Voice {
    band: Band,
    rpm: f32,
    previous: Option<f32>,
    next: Option<f32>,
    idle_end: Option<f32>,
    gain: f32,
    levels: Arc<Levels>,
    level: f32,
}

impl Voice {
    fn weight(&self, driver: &Driver) -> f32 {
        let rpm = driver.rpm;
        let moving = match self.idle_end {
            Some(end) => ((rpm - driver.idle) / (end - driver.idle).max(1.0)).clamp(0.0, 1.0),
            None => (driver.speed.abs() / 1.2).min(1.0),
        };
        let band_weight = match self.band {
            Band::Idle => 1.0 - moving,
            Band::Acceleration => moving * driver.load,
            Band::Deceleration => moving * (1.0 - driver.load),
        };
        let band_position = if rpm < self.rpm {
            self.previous
                .map_or(1.0, |prev| (rpm - prev) / (self.rpm - prev))
        } else {
            self.next
                .map_or(1.0, |next| (next - rpm) / (next - self.rpm))
        };
        self.gain
            * band_weight
            * band_position.clamp(0.0, 1.0)
            * self.levels.modulation(driver.load, rpm / driver.redline)
    }
}

fn load(
    mut commands: Commands,
    state: Res<AppState>,
    mut playback: ResMut<PreviewAudio>,
    mut sounds: ResMut<Assets<AudioSource>>,
) {
    if state.preview_loaded != playback.current {
        if let Some(root) = playback.root.take() {
            commands.entity(root).despawn();
        }
        playback.pending = None;
        playback.current.clone_from(&state.preview_loaded);
        playback.detail.clear();
        if let (Some(car), Some(install)) = (playback.current.clone(), state.install.clone()) {
            let workspace = state.config.workspace();
            playback.status = "Loading car recordings…".into();
            playback.pending = Some(
                IoTaskPool::get().spawn(async move { recordings(&install, &workspace, &car) }),
            );
        }
    }
    let Some(task) = &mut playback.pending else {
        return;
    };
    let Some(result) = block_on(poll_once(task)) else {
        return;
    };
    playback.pending = None;
    let data = match result {
        Ok(d) => d,
        Err(e) => {
            playback.status = format!("Car audio unavailable: {e}");
            return;
        }
    };
    let root = commands.spawn_empty().id();
    playback.root = Some(root);
    let startup_seconds = data.startup.as_ref().map_or(0.0, |(_, n)| *n);
    if let Some((wav, _)) = data.startup {
        commands.spawn((
            ChildOf(root),
            AudioPlayer::new(sounds.add(wav)),
            PlaybackSettings::DESPAWN.with_volume(Volume::Linear(0.65)),
        ));
    }
    let channels = data
        .layers
        .iter()
        .map(|l| l.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut tuning = data.tuning;
    if tuning.forward.is_empty() {
        tuning.forward = vec![13., 8.4, 6.1, 4.7, 3.8, 3.1];
        tuning.shift_seconds = 0.18;
    }
    let clips = || data.layers.iter().flat_map(|l| &l.clips);
    let idle = clips()
        .filter(|c| c.band == Band::Idle)
        .map(|c| c.rpm)
        .reduce(f32::min)
        .unwrap_or(0.0);
    let redline = tuning
        .redline
        .or_else(|| clips().map(|c| c.rpm).reduce(f32::max))
        .unwrap_or(idle)
        .max(idle + 1.);
    playback.driver = Driver {
        idle,
        redline,
        rpm: idle,
        radius: state.preview_wheel_radius.unwrap_or(0.34),
        tuning,
        starter_remaining: startup_seconds,
        ..default()
    };
    // Reserve headroom when the microphones' combined peaks could clip.
    let combined_peak: f32 = data
        .layers
        .iter()
        .map(|l| l.peak * l.levels.max_gain())
        .sum();
    let headroom = 0.9 / combined_peak.max(0.9);
    for layer in data.layers {
        let mut clips = layer.clips;
        clips.sort_by_key(|c| (c.band as u8, c.rpm as u32));
        clips.dedup_by_key(|c| (c.band as u8, c.rpm as u32));
        let first = clips
            .iter()
            .filter(|c| c.band != Band::Idle && c.rpm > idle)
            .map(|c| c.rpm)
            .reduce(f32::min);
        let idle_end = clips
            .iter()
            .any(|c| c.band == Band::Idle)
            .then(|| first.unwrap_or(idle * 1.35));
        let bands: Vec<_> = clips.iter().map(|c| (c.band, c.rpm)).collect();
        for (i, c) in clips.into_iter().enumerate() {
            let neighbor = |idx: Option<usize>| {
                idx.and_then(|j| bands.get(j))
                    .filter(|&&(band, _)| band == c.band)
                    .map(|&(_, rpm)| rpm)
            };
            let voice = Voice {
                band: c.band,
                rpm: c.rpm,
                previous: neighbor(i.checked_sub(1)),
                next: neighbor(Some(i + 1)),
                idle_end,
                gain: headroom * layer.levels.master,
                levels: layer.levels.clone(),
                level: 0.0,
            };
            let mut settings = PlaybackSettings::LOOP
                .paused()
                .with_volume(Volume::Linear(0.0));
            if let Some((start, duration)) = c.region {
                settings = settings.with_start_position(start).with_duration(duration);
            }
            commands.spawn((
                ChildOf(root),
                voice,
                AudioPlayer::new(sounds.add(c.wav)),
                settings,
            ));
        }
    }
    playback.detail = data.warnings.join("\n");
    playback.status = if !channels.is_empty() {
        format!("Recorded driving audio · {channels}")
    } else if startup_seconds > 0.0 {
        "Recorded startup available · driving audio unavailable".into()
    } else {
        "No playable car recordings available".into()
    };
    info!(
        "{}: {}",
        playback.current.as_deref().unwrap_or_default(),
        playback.status
    );
}

fn mix(
    time: Res<Time>,
    motion: Res<CarMotion>,
    keys: Res<ButtonInput<KeyCode>>,
    mut playback: ResMut<PreviewAudio>,
    mut voices: Query<(&mut Voice, &mut AudioSink)>,
) {
    if playback.root.is_none() || playback.driver.tuning.forward.is_empty() {
        return;
    }
    let dt = time.delta_secs().min(0.1);
    let power = !motion.braking
        && (keys.pressed(KeyCode::KeyW) && motion.speed >= 0.0
            || keys.pressed(KeyCode::KeyS) && motion.speed <= 0.0);
    playback.driver.advance(dt, motion.speed, power);
    for (mut voice, mut sink) in &mut voices {
        let driver = &playback.driver;
        let target = if driver.starter_remaining > 0.0 {
            0.0
        } else {
            voice.weight(driver)
        };
        voice.level += (target - voice.level) * (1.0 - (-dt * 26.0).exp());
        if voice.level < 0.0005 && target < 0.0005 {
            if !sink.is_paused() {
                sink.pause();
            }
        } else {
            sink.set_speed((driver.rpm / voice.rpm).clamp(0.65, 1.6));
            sink.set_volume(Volume::Linear(voice.level));
            if sink.is_paused() {
                sink.play();
            }
        }
    }
}

#[cfg(test)]
mod tests;
