//! FH6 Car Extractor & Preview - Bevy application.
//!
//! Modules:
//! - `loading`: prepares cars off the main thread and caches their GLBs.
//! - `vehicle`: the driving model, wheels, body motion and panels.
//! - `audio`: the engine synth, its event cues and the offline check render.
//! - `camera`, `scene`, `lights`, `paint`: how the car is shown.
//! - `ui`, `mod_pack`, `names`: the window around the 3D view.

mod audio;
mod camera;
mod lights;
mod loading;
mod mod_pack;
mod names;
mod paint;
mod scene;
mod ui;
mod vehicle;

use bevy::prelude::*;
use bevy::render::view::screenshot::{save_to_disk, Screenshot};
use bevy::tasks::{block_on, poll_once, AsyncComputeTaskPool, Task};
use bevy::window::WindowResolution;
use bevy::camera::ClearColorConfig;
use bevy::render::view::{Msaa, Tonemapping};
use bevy_egui::{EguiGlobalSettings, EguiPlugin, PrimaryEguiContext};
use fh6_core::{extract_car, list_cars, CarEntry, Config, GameInstall};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub use scene::ROAD_HEIGHT;

/// Simulation runs before anything that reads its result (camera, lamps, audio).
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    Simulate,
    Present,
}

/// Whether the UI is using the keyboard or the pointer this frame.
#[derive(Resource, Default)]
pub struct UiFocus {
    pub keyboard: bool,
    pub pointer: bool,
}

#[derive(Resource, Default)]
pub struct LoadedCar {
    pub root: Option<Entity>,
    pub focus_height: f32,
    /// Bounding box in car space (+Z forward, +X left).
    pub bounds: Option<(Vec3, Vec3)>,
    /// Height of the car root above the ground plane.
    pub ride_height: f32,
}

/// Target (open or closed) and current opening for the left door, right door, hood and trunk.
#[derive(Resource, Default)]
pub struct PartAnim {
    pub targets: [bool; 4],
    pub open: [f32; 4],
}

#[derive(Component)]
pub struct CarRoot;

#[derive(Component)]
pub struct ModelPivot;

#[derive(Resource)]
pub struct AppState {
    pub config: Config,
    config_path: PathBuf,
    pub install: Option<GameInstall>,
    pub cars: Vec<CarEntry>,
    pub filter: String,
    pub status: String,
    pub preview_loaded: Option<String>,
    pub preview_lod: Option<u8>,
    pub preview_stats: Option<(usize, usize, usize)>,
    pub preview_wheel_radius: Option<f32>,
    pub preview_warnings: Vec<String>,
    pub preview_request: Option<String>,
    pub extract_request: Vec<String>,
    pub lod: u8,
    /// Cars already unpacked in the workspace.
    pub extracted: BTreeSet<String>,
    pub settings_prompted: bool,
}

impl AppState {
    pub fn persist(&self) {
        if let Err(e) = self.config.save(&self.config_path) {
            eprintln!("failed to save config: {e}");
        }
    }

    pub fn rescan(&mut self) {
        self.cars = match &self.install {
            Some(i) => list_cars(i).unwrap_or_default(),
            None => Vec::new(),
        };
        self.extracted = scan_extracted(&self.config.workspace());
        self.status = format!("{} cars found", self.cars.len());
    }
}

/// Cars that already have an extraction manifest in the workspace.
fn scan_extracted(workspace: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(workspace.join("cars")) {
        for entry in entries.flatten() {
            if entry.path().join("_extract.json").is_file() {
                if let Some(name) = entry.file_name().to_str() {
                    out.insert(name.to_string());
                }
            }
        }
    }
    out
}

fn arg(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

/// Started from Explorer, the app owns a console window of its own: close it.
/// Started from a terminal, keep printing there (`--render-audio` reports to it).
#[cfg(windows)]
fn hide_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut ids = [0u32; 2];
    // SAFETY: the buffer holds `ids.len()` process ids.
    if unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) } == 1 {
        // SAFETY: detaching from a console only affects this process.
        unsafe { FreeConsole() };
    }
}

fn main() {
    #[cfg(windows)]
    if !std::env::args().any(|a| a == "--render-audio") {
        hide_own_console();
    }
    let config_path = Config::default_path();
    let mut config = Config::load(&config_path).unwrap_or_default();
    let install = config
        .game_dir
        .as_ref()
        .and_then(|p| GameInstall::from_path(p).ok())
        .or_else(GameInstall::locate);
    if let Some(i) = &install {
        config.game_dir = Some(i.root().to_path_buf());
    }
    let workspace = config.workspace();
    let args: Vec<String> = std::env::args().collect();

    // fh6-app --render-audio <CAR> [out.wav]: the offline engine check, without a window.
    if let Some(car) = arg(&args, "--render-audio") {
        std::process::exit(render_audio(install.as_ref(), &workspace, &car, &args));
    }

    let assets_dir = workspace.join("assets");
    std::fs::create_dir_all(assets_dir.join("cars")).ok();
    let mut state = AppState {
        config,
        config_path,
        install,
        cars: Vec::new(),
        filter: String::new(),
        status: "Ready".to_string(),
        preview_loaded: None,
        preview_lod: None,
        preview_stats: None,
        preview_wheel_radius: None,
        preview_warnings: Vec::new(),
        preview_request: None,
        extract_request: Vec::new(),
        lod: 0,
        extracted: BTreeSet::new(),
        settings_prompted: false,
    };
    state.rescan();
    // Automation: --preview <CAR> --lod <N> --env <day|dusk|night|studio> --screenshot <png>
    state.preview_request = arg(&args, "--preview");
    if let Some(lod) = arg(&args, "--lod").and_then(|s| s.parse().ok()) {
        state.lod = lod;
    }
    let environment = arg(&args, "--env").and_then(|e| {
        scene::Environment::ALL.into_iter().find(|v| v.label().eq_ignore_ascii_case(&e))
    });
    let screenshot = arg(&args, "--screenshot").map(PathBuf::from);
    // With --screenshot: resize the window part-way through, to check layout after a resize.
    let resize = arg(&args, "--resize").and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
    });

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(AssetPlugin { file_path: assets_dir.to_string_lossy().to_string(), ..default() })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "FH6 Car Extractor".into(),
                    resolution: WindowResolution::new(1600, 960),
                    resize_constraints: bevy::window::WindowResizeConstraints { min_width: 960.0, min_height: 600.0, ..default() },
                    ..default()
                }),
                ..default()
            }),
    )
    .add_plugins(EguiPlugin::default())
    .insert_resource(EguiGlobalSettings { auto_create_primary_context: false, ..default() })
    .add_systems(Startup, spawn_ui_camera)
    .configure_sets(Update, (Stage::Simulate, Stage::Present).chain())
    .insert_resource(state)
    .init_resource::<UiFocus>()
    .init_resource::<LoadedCar>()
    .init_resource::<PartAnim>()
    .init_resource::<mod_pack::PackExport>()
    .init_resource::<Extractions>()
    .add_plugins((scene::install, loading::install, vehicle::install, camera::install, lights::install, audio::install, ui::install))
    .add_systems(Update, (paint::bind, run_extractions));
    if let Some(env) = environment {
        app.world_mut().resource_mut::<scene::SceneSettings>().environment = env;
    }
    if let Some(path) = screenshot {
        // The file is replaced; its appearance is how the run knows the save finished.
        let _ = std::fs::remove_file(&path);
        app.insert_resource(AutoShot { path, frames: 0, resize }).add_systems(Update, auto_screenshot);
    }
    app.run();
}

/// The UI draws through its own full-window camera, above the 3D view, so the
/// 3D camera can render only into the space the panels leave free.
fn spawn_ui_camera(mut commands: Commands) {
    commands.spawn((
        Camera2d,
        // Clear to transparent every frame: Bevy alpha-blends this camera over the 3D
        // view, and an uncleared texture would keep old panels after a resize.
        Camera { order: 1, clear_color: ClearColorConfig::Custom(Color::NONE), ..default() },
        Msaa::Off,
        // The 3D view below is already tonemapped.
        Tonemapping::None,
        PrimaryEguiContext,
    ));
}

fn render_audio(install: Option<&GameInstall>, workspace: &Path, car: &str, args: &[String]) -> i32 {
    let Some(install) = install else {
        eprintln!("The game folder is not set.");
        return 2;
    };
    let out = args
        .iter()
        .position(|a| a == "--render-audio")
        .and_then(|i| args.get(i + 2))
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join("exports").join("audio-checks").join(format!("{car}.wav")));
    let (profile, root) = match fh6_core::engine_profile::preview_profile(install, workspace, car) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{car}: {e}");
            return 1;
        }
    };
    let wheel_radius = loading::prepare(install, workspace, car, 2).ok().and_then(|p| p.meta.wheel_radius);
    match audio::render::render(&profile, &root, wheel_radius, &out) {
        Ok(report) => {
            for line in &report.lines {
                println!("{line}");
            }
            println!("Wrote {}", out.display());
            if report.passed {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("{car}: {e}");
            1
        }
    }
}

/// Extraction without preview runs in the background, one batch at a time.
#[derive(Resource, Default)]
struct Extractions {
    task: Option<Task<(Vec<String>, Vec<String>)>>,
}

fn run_extractions(mut state: ResMut<AppState>, mut jobs: ResMut<Extractions>) {
    if let Some(task) = &mut jobs.task {
        if let Some((done, errors)) = block_on(poll_once(task)) {
            jobs.task = None;
            state.status = if errors.is_empty() {
                format!("Extracted {} car(s)", done.len())
            } else {
                format!("Extracted {}, failed: {}", done.len(), errors.join("; "))
            };
            state.extracted.extend(done);
        }
        return;
    }
    if state.extract_request.is_empty() {
        return;
    }
    let cars = std::mem::take(&mut state.extract_request);
    let Some(install) = state.install.clone() else { return };
    let workspace = state.config.workspace();
    state.status = format!("Extracting {} car(s)…", cars.len());
    jobs.task = Some(AsyncComputeTaskPool::get().spawn(async move {
        let (mut done, mut errors) = (Vec::new(), Vec::new());
        for car in cars {
            match extract_car(&install, &car, &workspace, false) {
                Ok(_) => done.push(car),
                Err(e) => errors.push(format!("{car}: {e}")),
            }
        }
        (done, errors)
    }));
}

#[derive(Resource)]
struct AutoShot {
    path: PathBuf,
    frames: u32,
    resize: Option<(u32, u32)>,
}

/// Save one screenshot once the car has settled, then quit.
fn auto_screenshot(
    mut commands: Commands,
    mut shot: ResMut<AutoShot>,
    state: Res<AppState>,
    job: Res<loading::PreviewJob>,
    mut exit: MessageWriter<AppExit>,
    mut windows: Query<&mut Window, With<bevy::window::PrimaryWindow>>,
) {
    if shot.frames == 0 {
        if let (Some((w, h)), Ok(mut window)) = (shot.resize, windows.single_mut()) {
            if window.resolution.physical_width() != w {
                window.resolution.set_physical_resolution(w, h);
            }
        }
    }
    let waiting = state.preview_request.is_some() || job.loading.is_some();
    if waiting || (state.preview_loaded.is_some() && !state.status.ends_with("ready")) {
        return;
    }
    shot.frames += 1;
    if shot.frames == 240 {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(shot.path.clone()));
    }
    // Saving finishes asynchronously; quit once the file is there.
    if shot.frames >= 300 && (shot.path.exists() || shot.frames >= 1200) {
        exit.write(AppExit::Success);
    }
}
