//! Engine audio in the preview. One synth runs on the audio thread as a single
//! stereo stream; the game loop only sends it controls and events.

pub mod cues;
pub mod render;
pub mod synth;

use crate::camera::CameraRig;
use crate::vehicle::{Car, PanelSounds};
use crate::{AppState, CarRoot, LoadedCar};
use bevy::audio::{AddAudioSource, ChannelCount, Decodable, Sample, SampleRate, Source};
use bevy::prelude::*;
use bevy::tasks::{block_on, poll_once, AsyncComputeTaskPool, Task};
use cues::Cues;
use fh6_core::engine_profile::EngineProfile;
use std::num::NonZero;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use synth::{Emitter, EngineSynth, Event as SynthEvent, Meters, SynthHandle, RATE};

pub fn install(app: &mut App) {
    app.add_audio_source::<EngineStream>()
        .init_resource::<EngineAudio>()
        .add_systems(Update, (start_load, finish_load, drive_synth, finish_render).chain().in_set(crate::Stage::Present));
}

/// The synth as a Bevy audio asset. Playing it hands the synth to the audio thread.
#[derive(Asset, TypePath)]
pub struct EngineStream {
    synth: Arc<Mutex<Option<EngineSynth>>>,
}

impl Decodable for EngineStream {
    type Decoder = SynthSource;

    fn decoder(&self) -> SynthSource {
        SynthSource { synth: self.synth.lock().unwrap().take(), buffer: vec![0.0; 128], position: 128 }
    }
}

/// Renders the synth in small blocks as rodio pulls samples.
pub struct SynthSource {
    synth: Option<EngineSynth>,
    buffer: Vec<f32>,
    position: usize,
}

impl Iterator for SynthSource {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        let synth = self.synth.as_mut()?;
        if self.position == self.buffer.len() {
            synth.render(&mut self.buffer);
            self.position = 0;
        }
        self.position += 1;
        Some(self.buffer[self.position - 1])
    }
}

impl Source for SynthSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        NonZero::new(2).unwrap()
    }

    fn sample_rate(&self) -> SampleRate {
        NonZero::new(RATE).unwrap()
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

struct Loaded {
    car: String,
    profile: EngineProfile,
    root: PathBuf,
    synth: EngineSynth,
    handle: SynthHandle,
    seconds: f32,
}

#[derive(Resource)]
pub struct EngineAudio {
    pub status: String,
    /// Longer explanation, shown on hover.
    pub detail: String,
    pub enabled: bool,
    pub master: f32,
    pub muted: u32,
    pub solo: Option<usize>,
    pub meters: Meters,
    pub profile: Option<EngineProfile>,
    pub handle: Option<SynthHandle>,
    /// The last offline check, one line per finding.
    pub report: Vec<String>,
    pub rendering: bool,
    pub render_requested: bool,
    root: PathBuf,
    cues: Option<Cues>,
    player: Option<Entity>,
    task: Option<Task<Result<Loaded, String>>>,
    render_task: Option<Task<Result<render::Report, String>>>,
}

impl Default for EngineAudio {
    fn default() -> Self {
        Self {
            status: "No car loaded".into(),
            detail: String::new(),
            enabled: true,
            master: 0.8,
            muted: 0,
            solo: None,
            meters: Meters::default(),
            profile: None,
            handle: None,
            report: Vec::new(),
            rendering: false,
            render_requested: false,
            root: PathBuf::new(),
            cues: None,
            player: None,
            task: None,
            render_task: None,
        }
    }
}

impl EngineAudio {
    /// True when the car has its running engine loops; one-shots alone do not count.
    pub fn complete(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| p.layers.iter().any(|l| !l.loops.is_empty()))
    }

    fn stop(&mut self, commands: &mut Commands) {
        if let Some(player) = self.player.take() {
            commands.entity(player).despawn();
        }
        self.handle = None;
        self.cues = None;
        self.profile = None;
        self.meters = Meters::default();
    }
}

fn load(install: fh6_core::GameInstall, workspace: PathBuf, car: String) -> Result<Loaded, String> {
    let start = std::time::Instant::now();
    let (profile, root) =
        fh6_core::engine_profile::preview_profile(&install, &workspace, &car).map_err(|e| e.to_string())?;
    if !profile.layers.iter().any(|l| !l.loops.is_empty()) {
        return Err(if profile.warnings.is_empty() {
            "no engine loops found".into()
        } else {
            profile.warnings.join("; ")
        });
    }
    let (synth, handle) = EngineSynth::load(&profile, &root)?;
    Ok(Loaded { car, profile, root, synth, handle, seconds: start.elapsed().as_secs_f32() })
}

/// Load the engine for each newly previewed car.
fn start_load(
    mut commands: Commands,
    state: Res<AppState>,
    mut audio: ResMut<EngineAudio>,
    mut last: Local<Option<String>>,
) {
    if state.preview_loaded == *last {
        return;
    }
    *last = state.preview_loaded.clone();
    audio.stop(&mut commands);
    audio.report.clear();
    let (Some(car), Some(install)) = (state.preview_loaded.clone(), state.install.clone()) else { return };
    let workspace = state.config.workspace();
    audio.status = format!("Loading engine audio for {car}…");
    audio.detail.clear();
    audio.task = Some(AsyncComputeTaskPool::get().spawn(async move { load(install, workspace, car) }));
}

fn finish_load(
    mut commands: Commands,
    state: Res<AppState>,
    mut audio: ResMut<EngineAudio>,
    mut streams: ResMut<Assets<EngineStream>>,
    mut car: ResMut<Car>,
) {
    let Some(task) = &mut audio.task else { return };
    let Some(result) = block_on(poll_once(task)) else { return };
    audio.task = None;
    let loaded = match result {
        Ok(l) if state.preview_loaded.as_deref() == Some(l.car.as_str()) => l,
        Ok(_) => return,
        Err(e) => {
            audio.status = "Engine audio unavailable".into();
            audio.detail = e;
            return;
        }
    };
    let Loaded { profile, root, synth, handle, seconds, .. } = loaded;
    car.set_drivetrain(render::spec_from_profile(&profile, state.preview_wheel_radius));
    car.sim.starting = handle.startup_seconds;
    let _ = handle.events.send(SynthEvent::Start);
    let stream = streams.add(EngineStream { synth: Arc::new(Mutex::new(Some(synth))) });
    audio.player = Some(commands.spawn((AudioPlayer(stream), PlaybackSettings::ONCE)).id());
    audio.cues = Some(Cues::new(&profile, handle.one_shot_roles.clone()));
    audio.status = format!("Engine audio: {} layers", handle.layer_names.len());
    audio.detail = format!(
        "Loaded in {seconds:.1}s. Layers: {}. One-shots: {}.{}",
        handle.layer_names.join(", "),
        handle.one_shot_roles.join(", "),
        if profile.warnings.is_empty() { String::new() } else { format!("\nWarnings:\n{}", profile.warnings.join("\n")) }
    );
    audio.meters = Meters::default();
    audio.meters.layers = vec![0.0; handle.layer_names.len()];
    audio.handle = Some(handle);
    audio.profile = Some(profile);
    audio.root = root;
}

/// Pan from -1 (left) to 1 (right) for a point in car space, as seen by the camera.
fn pan(camera: &GlobalTransform, car: &Transform, point: Vec3) -> f32 {
    let world = car.transform_point(point);
    let local = camera.affine().inverse().transform_point3(world);
    (local.x / local.length().max(0.1)).clamp(-1.0, 1.0) * 0.8
}

#[allow(clippy::too_many_arguments)]
fn drive_synth(
    time: Res<Time>,
    mut audio: ResMut<EngineAudio>,
    mut car: ResMut<Car>,
    mut panels: ResMut<PanelSounds>,
    loaded: Res<LoadedCar>,
    rig: Res<CameraRig>,
    cars: Query<&Transform, With<CarRoot>>,
    cameras: Query<&GlobalTransform, With<Camera3d>>,
) {
    // Always drain, so events never pile up while audio is loading.
    let events = car.sim.take_events();
    let sounds = std::mem::take(&mut panels.0);
    let audio = audio.as_mut();
    let Some(handle) = audio.handle.clone() else { return };
    let spec = car.sim.spec.clone();
    if let Some(cues) = &mut audio.cues {
        cues.handle(&events, &spec);
        for e in cues.advance(time.delta_secs()) {
            let _ = handle.events.send(e);
        }
    }
    for role in sounds {
        if handle.one_shot_roles.iter().any(|r| r == role) {
            let _ = handle.events.send(SynthEvent::OneShot { role: role.into(), gain: 0.8, emitter: Emitter::Center });
        }
    }
    let (min, max) = loaded.bounds.unwrap_or((Vec3::new(-1.0, 0.0, -2.2), Vec3::new(1.0, 1.3, 2.2)));
    let mut pans = [0.0; 3];
    let mut distance_gain = 1.0;
    if let (Ok(car_tf), Ok(camera)) = (cars.single(), cameras.single()) {
        let mid = 0.5 * (min.y + max.y);
        for (slot, z) in pans.iter_mut().zip([max.z * 0.75, 0.5 * (min.z + max.z), min.z * 0.85]) {
            *slot = pan(camera, car_tf, Vec3::new(0.0, mid, z));
        }
        // Full level inside the framing distance, falling off gently beyond it.
        let d = camera.translation().distance(car_tf.translation);
        let reference = rig.framing.max(3.0);
        distance_gain = (reference / d.max(reference)).powf(0.8).max(0.15);
    }
    if let Ok(mut c) = handle.controls.lock() {
        c.engine_rpm = car.sim.rpm;
        c.load = car.sim.load;
        c.driveshaft_rpm = car.sim.driveshaft_rpm();
        c.boost = car.sim.boost;
        c.speed = car.sim.speed;
        c.master = if audio.enabled { audio.master } else { 0.0 };
        c.pan = pans;
        c.distance_gain = distance_gain;
        c.muted = audio.muted;
        c.solo = audio.solo;
    }
    if let Ok(m) = handle.meters.try_lock() {
        audio.meters = m.clone();
    }
    if audio.render_requested && audio.render_task.is_none() {
        audio.render_requested = false;
        if let Some(profile) = audio.profile.clone() {
            let root = audio.root.clone();
            let wheel_radius = Some(spec.wheel_radius);
            let out = audio_check_path(&profile.car);
            audio.rendering = true;
            audio.render_task = Some(AsyncComputeTaskPool::get().spawn(async move {
                render::render(&profile, &root, wheel_radius, &out)
            }));
        }
    }
}

/// `exports/audio-checks/<car>.wav` in the workspace.
pub fn audio_check_path(car: &str) -> PathBuf {
    fh6_core::Config::load(&fh6_core::Config::default_path())
        .unwrap_or_default()
        .workspace()
        .join("exports")
        .join("audio-checks")
        .join(format!("{car}.wav"))
}

fn finish_render(mut audio: ResMut<EngineAudio>) {
    let Some(task) = &mut audio.render_task else { return };
    let Some(result) = block_on(poll_once(task)) else { return };
    audio.render_task = None;
    audio.rendering = false;
    audio.report = match result {
        Ok(report) => {
            let mut lines = report.lines;
            if let Some(car) = audio.profile.as_ref().map(|p| p.car.clone()) {
                lines.push(format!("Written to {}", audio_check_path(&car).display()));
            }
            lines
        }
        Err(e) => vec![format!("Render failed: {e}")],
    };
}
