//! FH6 Car Extractor & Preview - Bevy application.

mod lights;
mod engine;
mod mod_pack;
mod paint;

use bevy::gltf::GltfExtras;
use bevy::input::mouse::{MouseMotion, MouseWheel};
use bevy::light::{atmosphere::ScatteringMedium, Atmosphere, AtmosphereEnvironmentMapLight, SunDisk};
use bevy::pbr::AtmosphereSettings;
use bevy::prelude::*;
use bevy::window::WindowResolution;
use bevy::world_serialization::WorldInstanceReady;
use bevy_egui::{egui, EguiContexts, EguiPlugin, EguiPrimaryContextPass};
use fh6_core::assets::parse_car_dir_with_library;
use fh6_core::export::{export_glb, ExportOptions};
use fh6_core::{extract_car, list_cars, CarEntry, Config, GameInstall};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const ROAD_HEIGHT: f32 = 0.01;
const DAY_SUN: Vec3 = Vec3::new(120.0, 160.0, 90.0);
const DAY_ILLUMINANCE: f32 = 12_000.0;
const DAY_AMBIENT: f32 = 900.0;
const DAY_FOG: Color = Color::srgb(0.55, 0.72, 0.9);

// ---------------------------------------------------------------------------
// Resources / components
// ---------------------------------------------------------------------------

#[derive(Resource)]
struct AppState {
    config: Config,
    config_path: PathBuf,
    install: Option<GameInstall>,
    cars: Vec<CarEntry>,
    filter: String,
    status: String,
    preview_loaded: Option<String>,
    preview_wheel_radius: Option<f32>,
    preview_warnings: Vec<String>,
    preview_request: Option<String>,
    extract_request: Vec<String>,
    lod: u8,
    /// Cars already unpacked in the workspace.
    extracted: BTreeSet<String>,
    only_extracted: bool,
}

impl AppState {
    fn persist(&self) {
        if let Err(e) = self.config.save(&self.config_path) {
            eprintln!("failed to save config: {e}");
        }
    }

    fn rescan(&mut self) {
        self.cars = match &self.install {
            Some(i) => list_cars(i).unwrap_or_default(),
            None => Vec::new(),
        };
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

#[derive(Resource, Default)]
struct CarMotion {
    speed: f32,
    braking: bool,
    yaw: f32,
    steer: f32,
}

#[derive(Resource, Default)]
struct LoadedCar {
    root: Option<Entity>,
    focus_height: f32,
}

/// Orbit/chase camera state.
#[derive(Resource)]
struct CameraRig {
    yaw: f32,
    pitch: f32,
    distance: f32,
    panel_width_over_height: f32,
    /// Seconds left before the chase camera takes over again after user input.
    user_hold: f32,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            yaw: 0.75,
            pitch: 0.25,
            distance: 6.8,
            panel_width_over_height: 0.0,
            user_hold: 0.0,
        }
    }
}

/// A rim, tire, rotor or caliper attached to a stock wheel pivot.
#[derive(Component)]
struct WheelVisual {
    front: bool,
    rotates: bool,
    pivot: Vec3,
    radius: f32,
    spin: f32,
    base: Transform,
}

#[derive(Component)]
struct CarRoot;

#[derive(Component)]
struct ModelPivot;

/// A car mesh that can move with its skeleton bone (doors, hood, trunk).
#[derive(Component, Clone)]
struct CarPart {
    bone: String,
    pivot: Vec3,
    panel: Option<fh6_core::panels::Hinge>,
    base: Transform,
}


/// Current and target opening state (0 closed .. 1 open) for animatable parts.
#[derive(Resource)]
struct PartAnim {
    door_l: f32,
    door_r: f32,
    hood: f32,
    trunk: f32,
    target_door_l: bool,
    target_door_r: bool,
    target_hood: bool,
    target_trunk: bool,
}

impl Default for PartAnim {
    fn default() -> Self {
        Self {
            door_l: 0.0,
            door_r: 0.0,
            hood: 0.0,
            trunk: 0.0,
            target_door_l: false,
            target_door_r: false,
            target_hood: false,
            target_trunk: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn main() {
    let config_path = Config::default_path();
    let mut config = Config::load(&config_path).unwrap_or_default();

    // Resolve the game install (saved path first, then auto-detect).
    let install = config
        .game_dir
        .as_ref()
        .and_then(|p| GameInstall::from_path(p).ok())
        .or_else(GameInstall::locate);
    if let Some(i) = &install {
        config.game_dir = Some(i.root().to_path_buf());
    }

    let workspace = config.workspace();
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
        preview_wheel_radius: None,
        preview_warnings: Vec::new(),
        preview_request: None,
        extract_request: Vec::new(),
        lod: 0,
        extracted: BTreeSet::new(),
        only_extracted: false,
    };
    state.extracted = scan_extracted(&state.config.workspace());
    state.rescan();

    // CLI overrides useful for automated testing:
    //   fh6-app --preview <CAR> --lod <N>
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--preview") {
        if let Some(car) = args.get(pos + 1) {
            state.preview_request = Some(car.clone());
        }
    }
    if let Some(pos) = args.iter().position(|a| a == "--lod") {
        if let Some(lod) = args.get(pos + 1).and_then(|s| s.parse().ok()) {
            state.lod = lod;
        }
    }

    App::new()
        .add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets_dir.to_string_lossy().to_string(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "FH6 Car Extractor".into(),
                        resolution: WindowResolution::new(1440, 900),
                        ..default()
                    }),
                    ..default()
                }),
        )
        .add_plugins(EguiPlugin::default())
        .add_plugins(lights::install)
        .add_plugins(engine::install)
        .add_systems(Update, paint::bind)
        .insert_resource(ClearColor(Color::srgb(0.42, 0.62, 0.86)))
        .insert_resource(state)
        .init_resource::<mod_pack::PackExport>()
        .init_resource::<CarMotion>()
        .init_resource::<LoadedCar>()
        .init_resource::<PartAnim>()
        .init_resource::<CameraRig>()
        .insert_resource(GlobalAmbientLight {
            color: Color::WHITE,
            brightness: DAY_AMBIENT,
            ..default()
        })
        .add_systems(Startup, setup_scene)
        .add_systems(
            Update,
            (
                process_requests,
                drive_car,
                animate_wheels,
                follow_camera,
                flip_model,
                tag_car_parts,
                animate_parts,
                draw_grid,
            ),
        )
        .add_systems(EguiPrimaryContextPass, ui_system)
        .run();
}

// ---------------------------------------------------------------------------
// Scene
// ---------------------------------------------------------------------------

fn setup_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut scattering_media: ResMut<Assets<ScatteringMedium>>,
) {
    // The sky supplies the environment that chrome, wheels and paint reflect.
    commands.spawn(Atmosphere::earth(
        scattering_media.add(ScatteringMedium::earth(128, 128)),
    ));
    commands.spawn((
        Camera3d::default(),
        bevy::camera::Exposure::default(),
        // Front and rear glass can overlap across the cabin.
        bevy::pbr::ScreenSpaceTransmission { steps: 2, ..default() },
        AtmosphereSettings::default(),
        AtmosphereEnvironmentMapLight::default(),
        DistanceFog {
            color: DAY_FOG,
            falloff: FogFalloff::Linear {
                start: 60.0,
                end: 260.0,
            },
            ..default()
        },
        Transform::from_xyz(0.0, 4.0, 12.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
    ));

    // A single sun lights the car and appears in the sky.
    commands.spawn((
        SunDisk::EARTH,
        DirectionalLight {
            illuminance: DAY_ILLUMINANCE,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_translation(DAY_SUN).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // Ground plate and road strip.
    let ground = meshes.add(Plane3d::default().mesh().size(600.0, 600.0));
    let dark = materials.add(StandardMaterial {
        base_color: Color::srgb(0.055, 0.06, 0.07),
        perceptual_roughness: 0.95,
        ..default()
    });
    commands.spawn((Mesh3d(ground), MeshMaterial3d(dark), Transform::default()));

    let road = meshes.add(Plane3d::default().mesh().size(10.0, 500.0));
    let road_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.11, 0.115, 0.13),
        perceptual_roughness: 0.9,
        ..default()
    });
    commands.spawn((
        Mesh3d(road),
        MeshMaterial3d(road_mat),
        Transform::from_xyz(0.0, ROAD_HEIGHT, 0.0),
    ));

}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

fn ui_system(
    mut contexts: EguiContexts,
    mut state: ResMut<AppState>,
    mut rig: ResMut<CameraRig>,
    mut lights: ResMut<lights::CarLights>,
    mut pack: ResMut<mod_pack::PackExport>,
    engine: Res<engine::PreviewAudio>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let mut root = egui::Ui::new(
        ctx.clone(),
        "root_ui".into(),
        egui::UiBuilder::new().max_rect(ctx.viewport_rect()),
    );

    let panel = egui::Panel::left("cars_panel")
        .resizable(true)
        .show(&mut root, |ui| {
            ui.heading("FH6 Car Extractor");
            ui.add_space(4.0);

            ui.label("Game folder");
            let current = state
                .config
                .game_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(egui::RichText::new(if current.is_empty() {
                    "(not set)".to_string()
                } else {
                    current.clone()
                }))
                .truncate());
                if ui.button("Browse…").clicked() {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_title("Select the Forza Horizon 6 folder")
                        .pick_folder()
                    {
                        match GameInstall::from_path(&folder) {
                            Ok(inst) => {
                                state.config.game_dir = Some(inst.root().to_path_buf());
                                state.install = Some(inst);
                                state.persist();
                                state.rescan();
                            }
                            Err(e) => state.status = format!("Invalid folder: {e}"),
                        }
                    }
                }
            });
            if state.install.is_none() {
                ui.colored_label(egui::Color32::from_rgb(230, 120, 120), "Game folder not set");
            }

            ui.separator();
            ui.label("Filter cars");
            lights.editing_filter = ui.text_edit_singleline(&mut state.filter).has_focus();
            ui.checkbox(&mut state.only_extracted, "Only extracted");
            if state.preview_loaded.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut lights.headlights, "Headlights");
                    ui.checkbox(&mut lights.running, "Running lights");
                    ui.checkbox(&mut lights.inspect_brakes, "Brake lights");
                    ui.checkbox(&mut lights.dusk, "Dusk");
                });
            }
            ui.label(format!("{} cars", state.cars.len()));

            let mut selected: BTreeSet<String> =
                state.config.selected_cars.iter().cloned().collect();
            let filter = state.filter.to_ascii_lowercase();
            let only = state.only_extracted;
            let visible: Vec<(String, u64, bool)> = state
                .cars
                .iter()
                .filter(|c| filter.is_empty() || c.name.to_ascii_lowercase().contains(&filter))
                .filter(|c| !only || state.extracted.contains(&c.name))
                .map(|c| {
                    (
                        c.name.clone(),
                        c.size_bytes,
                        state.extracted.contains(&c.name),
                    )
                })
                .collect();

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(420.0)
                .show(ui, |ui| {
                    for (name, size, extracted) in &visible {
                        let mut checked = selected.contains(name);
                        let mark = if *extracted { "✓" } else { " " };
                        let label =
                            format!("{mark} {name}   ({:.0} MB)", *size as f64 / 1_048_576.0);
                        if ui.checkbox(&mut checked, label).changed() {
                            if checked {
                                selected.insert(name.clone());
                            } else {
                                selected.remove(name);
                            }
                        }
                    }
                });

            let new_selected: Vec<String> = selected.iter().cloned().collect();
            if new_selected != state.config.selected_cars {
                state.config.selected_cars = new_selected;
                state.persist();
            }

            let extracted: Vec<String> = state.extracted.iter().cloned().collect();
            if !extracted.is_empty() {
                ui.separator();
                ui.collapsing(format!("Extracted cars ({})", extracted.len()), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .show(ui, |ui| {
                            for name in &extracted {
                                if ui.button(name).clicked() {
                                    state.preview_request = Some(name.clone());
                                }
                            }
                        });
                });
            }

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Extract selected").clicked() {
                    state.extract_request = state.config.selected_cars.clone();
                }
                if ui.button("Preview selected").clicked() {
                    if let Some(c) = state.config.selected_cars.first() {
                        state.preview_request = Some(c.clone());
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Preview first car").clicked() {
                    if let Some(c) = state.cars.first() {
                        state.preview_request = Some(c.name.clone());
                    }
                }
                if ui.button("Clear selection").clicked() {
                    state.config.selected_cars.clear();
                    state.persist();
                }
            });
            pack.show(ui, state.install.as_ref(), &state.config);
            let lod = ui.add(egui::Slider::new(&mut state.lod, 0..=2).text("Preview LOD"));
            if (lod.drag_stopped() || (lod.changed() && !lod.dragged())) && state.preview_request.is_none() {
                state.preview_request = state.preview_loaded.clone();
            }

            if let Some(car) = &state.preview_loaded {
                ui.separator();
                ui.label(format!("Previewing: {car}"));
                ui.label(&engine.status).on_hover_text(&engine.detail);
            }
        });

    rig.panel_width_over_height = panel.response.rect.width() / ctx.viewport_rect().height().max(1.0);

    egui::Panel::bottom("status").show(&mut root, |ui| {
        ui.horizontal(|ui| {
            ui.label(&state.status);
            if !state.preview_warnings.is_empty() {
                ui.label(format!("{} asset warnings", state.preview_warnings.len()))
                    .on_hover_text(state.preview_warnings.join("\n"));
            }
        });
    });

    egui::Window::new("Controls")
        .default_pos([panel.response.rect.right() + 16.0, 40.0])
        .show(ctx, |ui| {
            ui.label("W / S  – accelerate / brake & reverse");
            ui.label("A / D  – steer");
            ui.label("Space  – handbrake");
            ui.label("L      – headlights and running lights");
            ui.label("R      – flip model 180°");
            ui.label("1 / 2  – left / right doors");
            ui.label("3 / 4  – hood / trunk");
            ui.label("Chase camera follows the car automatically.");
        });

    Ok(())
}

// ---------------------------------------------------------------------------
// Requests: extraction and preview loading
// ---------------------------------------------------------------------------

fn process_requests(
    mut state: ResMut<AppState>,
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut loaded: ResMut<LoadedCar>,
    mut motion: ResMut<CarMotion>,
    mut anim: ResMut<PartAnim>,
    mut images: ResMut<Assets<Image>>,
) {
    if !state.extract_request.is_empty() {
        let cars = std::mem::take(&mut state.extract_request);
        if let Some(install) = state.install.clone() {
            let workspace = state.config.workspace();
            let (mut ok, mut errs) = (0usize, Vec::new());
            for car in &cars {
                match extract_car(&install, car, &workspace, false) {
                    Ok(_) => ok += 1,
                    Err(e) => errs.push(format!("{car}: {e}")),
                }
            }
            state.status = if errs.is_empty() {
                format!("Extracted {ok} car(s)")
            } else {
                format!("Extracted {ok}, failed: {}", errs.join("; "))
            };
            for car in &cars {
                state.extracted.insert(car.clone());
            }
        }
    }

    let Some(car) = state.preview_request.take() else {
        return;
    };
    let Some(install) = state.install.clone() else {
        state.status = "Set the game folder first".into();
        return;
    };
    let workspace = state.config.workspace();
    let assets_dir = workspace.join("assets");

    state.status = format!("Extracting {car}…");
    if let Err(e) = extract_car(&install, &car, &workspace, false) {
        state.status = format!("Extract failed: {e}");
        return;
    }

    let car_dir = fh6_core::extract::car_dir(&workspace, &car);
    state.status = format!("Parsing {car}…");
    let library_dir = install.cars_dir().join("_library");
    let mut assets = match parse_car_dir_with_library(&car, &car_dir, Some(&library_dir)) {
        Ok(a) => a,
        Err(e) => {
            state.status = format!("Parse failed: {e}");
            return;
        }
    };

    state.status = format!("Exporting {car}…");
    let preview_path = format!("cars/{car}.lod{}.glb", state.lod);
    let glb = assets_dir.join(&preview_path);
    let stats = match export_glb(
        &assets,
        &ExportOptions {
            lod: Some(state.lod),
            include_shadow: false,
            textures_dir: None,
            embed_ao: true,
            skip_wheels: false,
        },
        &glb,
    ) {
        Ok(s) => s,
        Err(e) => {
            state.status = format!("Export failed: {e}");
            return;
        }
    };

    // Replace the previous car.
    if let Some(root) = loaded.root.take() {
        commands.entity(root).despawn();
    }
    *motion = CarMotion::default();
    *anim = PartAnim::default();

    let y = ROAD_HEIGHT - stats.tire_contact_y.or_else(|| stats.bbox.map(|(min, _)| min[1])).unwrap_or(0.0);
    let scene = asset_server.load(
        GltfAssetLabel::Scene(0).from_asset(preview_path),
    );
    let root = commands
        .spawn((CarRoot, Transform::from_xyz(0.0, y, 0.0), Visibility::default()))
        .id();
    let pivot = commands
        .spawn((ModelPivot, Transform::default(), Visibility::default(), ChildOf(root)))
        .id();
    let patterns = fh6_core::projectors::load_patterns(
        &library_dir,
        &assets.headlight_projectors,
        &mut assets.warnings,
    ).unwrap_or_else(|e| {
        assets.warnings.push(format!("headlight beam patterns: {e}"));
        Default::default()
    });
    lights::spawn_beams(
        &mut commands, pivot, &assets.headlight_projectors, patterns, &mut images,
    );
    commands
        .spawn((
            WorldAssetRoot(scene),
            Transform::default(),
            Visibility::default(),
            ChildOf(pivot),
        ))
        .observe(on_car_ready);

    for warning in &assets.warnings {
        warn!("{car}: {warning}");
    }
    state.preview_warnings = assets.warnings;

    loaded.root = Some(root);
    loaded.focus_height = stats.bbox.map_or(0.65, |(min, max)| 0.5 * (min[1] + max[1]));
    state.preview_loaded = Some(car.clone());
    state.preview_wheel_radius = assets.wheel_radii.get("LR").or_else(|| assets.wheel_radii.values().next())
        .copied().filter(|r| r.is_finite() && *r > 0.0);
    state.status = format!(
        "Previewing {car}: {} meshes, {} tris",
        stats.meshes, stats.triangles
    );
    info!(
        "requested preview of {car}: {} meshes, {} tris, {} materials",
        stats.meshes, stats.triangles, stats.materials
    );
}

fn on_car_ready(_: On<WorldInstanceReady>, mut state: ResMut<AppState>) {
    state.status = "Preview ready".to_string();
    info!("car scene instance ready");
}

/// `R` flips the displayed model 180° (does not change the driving direction).
fn flip_model(keys: Res<ButtonInput<KeyCode>>, mut pivots: Query<&mut Transform, With<ModelPivot>>) {
    if keys.just_pressed(KeyCode::KeyR) {
        for mut tf in &mut pivots {
            tf.rotation *= Quat::from_rotation_y(std::f32::consts::PI);
        }
    }
}

/// Attach a `CarPart` to each loaded mesh node that carries Forza bone metadata.
fn tag_car_parts(
    mut commands: Commands,
    q: Query<(Entity, &GltfExtras, &Transform), Added<GltfExtras>>,
) {
    let mut tagged = 0usize;
    for (entity, extras, tf) in &q {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&extras.value) else {
            continue;
        };
        let Some(bone) = value.get("bone").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(p) = value.get("bonePivot").and_then(|v| v.as_array()) else {
            continue;
        };
        if p.len() != 3 {
            continue;
        }
        let f = |i: usize| p[i].as_f64().unwrap_or(0.0) as f32;
        let pivot = Vec3::new(f(0), f(1), f(2));
        let bone_lower = bone.to_ascii_lowercase();
        if let Some(radius) = value.get("wheelRadius").and_then(|v| v.as_f64()) {
            commands.entity(entity).insert(WheelVisual {
                front: bone_lower.ends_with('f'),
                rotates: bone_lower.starts_with("wheel"),
                pivot,
                radius: radius as f32,
                spin: 0.0,
                base: *tf,
            });
        } else {
            let panel = value.get("panelHinge").and_then(|v| serde_json::from_value(v.clone()).ok());
            commands.entity(entity).insert(CarPart {
                bone: bone.to_string(),
                pivot,
                panel,
                base: *tf,
            });
        }
        tagged += 1;
    }
    if tagged > 0 {
        info!("tagged {tagged} animatable car part node(s)");
    }
}

/// Keys 1..4 toggle doors (L/R), hood and trunk; parts swing about their real bone pivot.
fn animate_parts(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut anim: ResMut<PartAnim>,
    mut parts: Query<(&CarPart, &mut Transform)>,
) {
    use KeyCode::*;
    if keys.just_pressed(Digit1) {
        anim.target_door_l = !anim.target_door_l;
    }
    if keys.just_pressed(Digit2) {
        anim.target_door_r = !anim.target_door_r;
    }
    if keys.just_pressed(Digit3) {
        anim.target_hood = !anim.target_hood;
    }
    if keys.just_pressed(Digit4) {
        anim.target_trunk = !anim.target_trunk;
    }

    let step = (time.delta_secs() * 2.5).min(1.0);
    let targets = [
        (anim.target_door_l, 0),
        (anim.target_door_r, 1),
        (anim.target_hood, 2),
        (anim.target_trunk, 3),
    ];
    for (target, which) in targets {
        let slot = match which {
            0 => &mut anim.door_l,
            1 => &mut anim.door_r,
            2 => &mut anim.hood,
            _ => &mut anim.trunk,
        };
        let goal = if target { 1.0 } else { 0.0 };
        *slot += (goal - *slot) * step;
    }
    let (dl, dr, hd, tk) = (anim.door_l, anim.door_r, anim.hood, anim.trunk);

    for (part, mut tf) in &mut parts {
        let b = part.bone.to_ascii_lowercase();
        let (t, pivot, axis, angle) = if let Some(hinge) = &part.panel {
            (if hinge.part == fh6_core::panels::Panel::Hood { hd } else { tk },
                Vec3::from_array(hinge.pivot), Vec3::from_array(hinge.axis), hinge.open_angle_radians)
        } else if b.contains("doorlf") {
            (dl, part.pivot, Vec3::Y, -1.15)
        } else if b.contains("doorrf") {
            (dr, part.pivot, Vec3::Y, 1.15)
        } else {
            continue;
        };
        let r = Quat::from_axis_angle(axis, angle * t);
        let m = Mat4::from_translation(pivot)
            * Mat4::from_quat(r)
            * Mat4::from_translation(-pivot)
            * part.base.to_matrix();
        *tf = Transform::from_matrix(m);
    }
}

// ---------------------------------------------------------------------------
// Driving
// ---------------------------------------------------------------------------

fn drive_car(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut motion: ResMut<CarMotion>,
    mut cars: Query<&mut Transform, With<CarRoot>>,
) {
    let Ok(mut tf) = cars.single_mut() else {
        return;
    };
    let dt = time.delta_secs().min(0.05);

    let throttle = if keys.pressed(KeyCode::KeyW) {
        1.0
    } else if keys.pressed(KeyCode::KeyS) {
        -1.0
    } else {
        0.0
    };
    let steer_input = if keys.pressed(KeyCode::KeyA) {
        1.0
    } else if keys.pressed(KeyCode::KeyD) {
        -1.0
    } else {
        0.0
    };
    let handbrake = keys.pressed(KeyCode::Space);
    motion.braking = handbrake || motion.speed * throttle < -0.1;

    // Longitudinal dynamics.
    let max_speed = 45.0_f32;
    let accel = if throttle > 0.0 { 14.0 } else { 10.0 };
    motion.speed += throttle * accel * dt;
    // Drag + rolling resistance.
    motion.speed -= motion.speed * 0.55 * dt;
    if throttle == 0.0 {
        let decel = 2.0 * dt;
        if motion.speed.abs() <= decel {
            motion.speed = 0.0;
        } else {
            motion.speed -= decel * motion.speed.signum();
        }
    }
    if handbrake {
        motion.speed *= 1.0 - 3.0 * dt;
    }
    motion.speed = motion.speed.clamp(-12.0, max_speed);

    // Steering (bicycle model), reduced at low speed.
    let steer_target = steer_input * 0.35;
    motion.steer += (steer_target - motion.steer) * (4.0 * dt).min(1.0);
    let wheelbase = 2.6;
    if motion.speed.abs() > 0.05 {
        motion.yaw += (motion.speed / wheelbase) * motion.steer.tan() * dt;
    }

    let forward = Vec3::new(motion.yaw.sin(), 0.0, motion.yaw.cos());
    tf.translation += forward * motion.speed * dt;
    tf.rotation = Quat::from_rotation_y(motion.yaw);
}

/// Spin tires, rims and rotors together. Front calipers only steer.
fn animate_wheels(
    time: Res<Time>,
    motion: Res<CarMotion>,
    mut wheels: Query<(&mut WheelVisual, &mut Transform)>,
) {
    let dt = time.delta_secs().min(0.05);
    for (mut wheel, mut tf) in &mut wheels {
        if wheel.rotates {
            wheel.spin = (wheel.spin + motion.speed * dt / wheel.radius).rem_euclid(std::f32::consts::TAU);
        }
        let steer = if wheel.front { motion.steer } else { 0.0 };
        let r = Quat::from_rotation_y(steer) * Quat::from_rotation_x(wheel.spin);
        let m = Mat4::from_translation(wheel.pivot)
            * Mat4::from_quat(r)
            * Mat4::from_translation(-wheel.pivot)
            * wheel.base.to_matrix();
        *tf = Transform::from_matrix(m);
    }
}

/// Draw a reference grid on the ground.
fn draw_grid(mut gizmos: Gizmos) {
    let n = 40i32;
    let step = 5.0f32;
    let extent = n as f32 * step;
    for i in -n..=n {
        let v = i as f32 * step;
        let color = if i == 0 {
            Color::srgb(0.55, 0.58, 0.65)
        } else if i % 5 == 0 {
            Color::srgb(0.30, 0.33, 0.38)
        } else {
            Color::srgb(0.18, 0.20, 0.24)
        };
        gizmos.line(Vec3::new(v, 0.02, -extent), Vec3::new(v, 0.02, extent), color);
        gizmos.line(Vec3::new(-extent, 0.02, v), Vec3::new(extent, 0.02, v), color);
    }
}

fn follow_camera(
    loaded: Res<LoadedCar>,
    time: Res<Time>,
    motion: Res<CarMotion>,
    mut rig: ResMut<CameraRig>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut mouse_motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    cars: Query<&Transform, (With<CarRoot>, Without<Camera3d>)>,
    mut cameras: Query<(&mut Transform, &Projection), With<Camera3d>>,
) {
    let dt = time.delta_secs().min(0.05);

    // Mouse drag orbits, scroll zooms.
    let (mut dx, mut dy) = (0.0, 0.0);
    for m in mouse_motion.read() {
        dx += m.delta.x;
        dy += m.delta.y;
    }
    if mouse_buttons.pressed(MouseButton::Left) && (dx != 0.0 || dy != 0.0) {
        rig.yaw -= dx * 0.005;
        rig.pitch = (rig.pitch + dy * 0.005).clamp(-0.15, 1.30);
        rig.user_hold = 2.5;
    }
    for w in wheel.read() {
        rig.distance = (rig.distance - w.y * 0.6).clamp(4.0, 30.0);
    }
    rig.user_hold = (rig.user_hold - dt).max(0.0);

    let Ok(car) = cars.single() else {
        return;
    };
    let Ok((mut cam, projection)) = cameras.single_mut() else {
        return;
    };

    // While driving (and the user is not looking around), swing behind the car.
    if motion.speed.abs() > 0.8 && rig.user_hold <= 0.0 {
        let target = motion.yaw + std::f32::consts::PI;
        let mut diff = target - rig.yaw;
        while diff > std::f32::consts::PI {
            diff -= std::f32::consts::TAU;
        }
        while diff < -std::f32::consts::PI {
            diff += std::f32::consts::TAU;
        }
        rig.yaw += diff * (6.0 * dt).min(1.0);
        rig.pitch += (0.32 - rig.pitch) * (4.0 * dt).min(1.0);
    }

    let horiz = rig.distance * rig.pitch.cos();
    let offset = Vec3::new(
        rig.yaw.sin() * horiz,
        rig.distance * rig.pitch.sin(),
        rig.yaw.cos() * horiz,
    );
    // Center the car in the part of the window visible beside the model picker.
    let half_view_height = match projection {
        Projection::Perspective(lens) => rig.distance * (lens.fov * 0.5).tan(),
        _ => 0.0,
    };
    let right = Vec3::new(rig.yaw.cos(), 0.0, -rig.yaw.sin());
    let look = car.translation + Vec3::Y * loaded.focus_height
        - right * half_view_height * rig.panel_width_over_height;
    let desired = look + offset;
    cam.translation = cam.translation.lerp(desired, (7.0 * dt).min(1.0));
    cam.rotation = Transform::from_translation(cam.translation)
        .looking_at(look, Vec3::Y)
        .rotation;
}
