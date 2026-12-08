//! Prepare a car for the preview off the main thread, and cache the result.
//!
//! Extraction, parsing and GLB export used to run inside a single frame. They
//! now run on the compute pool, and each GLB is kept under
//! `assets/cars/<car>/lod<N>-<build>.glb` with a small JSON sidecar, so loading
//! the same car again with the same exporter build skips both steps.

use crate::{AppState, CarRoot, LoadedCar, ModelPivot, PartAnim, ROAD_HEIGHT};
use bevy::prelude::*;
use bevy::tasks::{block_on, poll_once, AsyncComputeTaskPool, Task};
use bevy::world_serialization::WorldInstanceReady;
use fh6_core::assets::parse_car_dir_with_library;
use fh6_core::export::{export_glb, ExportOptions};
use fh6_core::projectors::{BeamPattern, HeadlightProjector};
use fh6_core::{extract_car, GameInstall};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub fn install(app: &mut App) {
    app.init_resource::<PreviewJob>()
        .add_systems(Update, (start_jobs, finish_jobs).chain());
}

/// What the preview needs from a parsed car, cached beside its GLB.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PreviewMeta {
    pub build: String,
    pub meshes: usize,
    pub triangles: usize,
    pub materials: usize,
    pub tire_contact_y: Option<f32>,
    pub bbox: Option<([f32; 3], [f32; 3])>,
    pub wheel_radius: Option<f32>,
    pub projectors: Vec<HeadlightProjector>,
    pub warnings: Vec<String>,
}

pub struct Prepared {
    pub car: String,
    pub lod: u8,
    /// Asset path relative to the asset folder.
    pub glb: String,
    pub meta: PreviewMeta,
    pub patterns: BTreeMap<String, BeamPattern>,
    pub timings: String,
}

#[derive(Resource, Default)]
pub struct PreviewJob {
    task: Option<(String, Task<Result<Prepared, String>>)>,
    pub loading: Option<String>,
    pub timings: String,
}

fn cache_paths(assets_dir: &Path, car: &str, lod: u8) -> (PathBuf, String) {
    let relative = format!("cars/{car}/lod{lod}-{}.glb", fh6_core::BUILD_ID);
    (assets_dir.join(&relative), relative)
}

/// Remove this car's GLBs from other exporter builds.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.contains(fh6_core::BUILD_ID) && (name.ends_with(".glb") || name.ends_with(".json")) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn prepare(install: &GameInstall, workspace: &Path, car: &str, lod: u8) -> Result<Prepared, String> {
    let assets_dir = workspace.join("assets");
    let (glb, relative) = cache_paths(&assets_dir, car, lod);
    let sidecar = glb.with_extension("json");
    let library_dir = install.cars_dir().join("_library");
    let start = Instant::now();
    let cached = std::fs::read(&sidecar)
        .ok()
        .and_then(|b| serde_json::from_slice::<PreviewMeta>(&b).ok())
        .filter(|m| m.build == fh6_core::BUILD_ID && glb.is_file());
    let (mut meta, timings) = match cached {
        Some(meta) => (meta, "cached".to_string()),
        None => {
            extract_car(install, car, workspace, false).map_err(|e| format!("Extract failed: {e}"))?;
            let extracted = start.elapsed();
            let car_dir = fh6_core::extract::car_dir(workspace, car);
            let assets = parse_car_dir_with_library(car, &car_dir, Some(&library_dir))
                .map_err(|e| format!("Parse failed: {e}"))?;
            let parsed = start.elapsed();
            std::fs::create_dir_all(glb.parent().unwrap()).map_err(|e| e.to_string())?;
            prune(glb.parent().unwrap());
            // Export beside the cache entry, then move it in place: a crash never leaves half a GLB.
            let partial = glb.with_extension("partial");
            let stats = export_glb(
                &assets,
                &ExportOptions {
                    lod: Some(lod),
                    include_shadow: false,
                    textures_dir: None,
                    embed_ao: true,
                    skip_wheels: false,
                },
                &partial,
            )
            .map_err(|e| format!("Export failed: {e}"))?;
            std::fs::rename(&partial, &glb).map_err(|e| e.to_string())?;
            let meta = PreviewMeta {
                build: fh6_core::BUILD_ID.into(),
                meshes: stats.meshes,
                triangles: stats.triangles,
                materials: stats.materials,
                tire_contact_y: stats.tire_contact_y,
                bbox: stats.bbox,
                wheel_radius: assets
                    .wheel_radii
                    .get("LR")
                    .or_else(|| assets.wheel_radii.values().next())
                    .copied()
                    .filter(|r| r.is_finite() && *r > 0.0),
                projectors: assets.headlight_projectors.clone(),
                warnings: assets.warnings.clone(),
            };
            let _ = std::fs::write(&sidecar, serde_json::to_vec_pretty(&meta).unwrap_or_default());
            let total = start.elapsed();
            (
                meta,
                format!(
                    "extract {:.2}s, parse {:.2}s, export {:.2}s",
                    extracted.as_secs_f32(),
                    (parsed - extracted).as_secs_f32(),
                    (total - parsed).as_secs_f32()
                ),
            )
        }
    };
    let patterns = fh6_core::projectors::load_patterns(&library_dir, &meta.projectors, &mut meta.warnings)
        .unwrap_or_else(|e| {
            meta.warnings.push(format!("headlight beam patterns: {e}"));
            Default::default()
        });
    Ok(Prepared {
        car: car.into(),
        lod,
        glb: relative,
        meta,
        patterns,
        timings: format!("{timings}; total {:.2}s", start.elapsed().as_secs_f32()),
    })
}

fn start_jobs(mut state: ResMut<AppState>, mut job: ResMut<PreviewJob>) {
    let Some(car) = state.preview_request.take() else { return };
    let Some(install) = state.install.clone() else {
        state.status = "Set the game folder first".into();
        return;
    };
    let workspace = state.config.workspace();
    let lod = state.lod;
    state.status = format!("Loading {car}…");
    let name = car.clone();
    // A newer request replaces an older one; the old result is discarded.
    job.task = Some((
        car.clone(),
        AsyncComputeTaskPool::get().spawn(async move { prepare(&install, &workspace, &name, lod) }),
    ));
    job.loading = Some(car);
}

#[allow(clippy::too_many_arguments)]
fn finish_jobs(
    mut commands: Commands,
    mut state: ResMut<AppState>,
    mut job: ResMut<PreviewJob>,
    asset_server: Res<AssetServer>,
    mut loaded: ResMut<LoadedCar>,
    mut car: ResMut<crate::vehicle::Car>,
    mut anim: ResMut<PartAnim>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some((_, task)) = &mut job.task else { return };
    let Some(result) = block_on(poll_once(task)) else { return };
    let (name, _) = job.task.take().unwrap();
    job.loading = None;
    let prepared = match result {
        Ok(p) => p,
        Err(e) => {
            state.status = format!("{name}: {e}");
            return;
        }
    };
    if let Some(root) = loaded.root.take() {
        commands.entity(root).despawn();
    }
    car.reset();
    *anim = PartAnim::default();
    let meta = &prepared.meta;
    let y = ROAD_HEIGHT - meta.tire_contact_y.or_else(|| meta.bbox.map(|(min, _)| min[1])).unwrap_or(0.0);
    let scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(prepared.glb.clone()));
    let root = commands
        .spawn((CarRoot, Transform::from_xyz(0.0, y, 0.0), Visibility::default()))
        .id();
    let pivot = commands
        .spawn((ModelPivot, Transform::default(), Visibility::default(), ChildOf(root)))
        .id();
    crate::lights::spawn_beams(&mut commands, pivot, &meta.projectors, prepared.patterns, &mut images);
    commands
        .spawn((WorldAssetRoot(scene), Transform::default(), Visibility::default(), ChildOf(pivot)))
        .observe(on_car_ready);
    for warning in &meta.warnings {
        warn!("{}: {warning}", prepared.car);
    }
    loaded.root = Some(root);
    loaded.bounds = meta.bbox.map(|(min, max)| (Vec3::from_array(min), Vec3::from_array(max)));
    loaded.focus_height = meta.bbox.map_or(0.65, |(min, max)| 0.5 * (min[1] + max[1]));
    loaded.ride_height = y;
    state.preview_warnings = meta.warnings.clone();
    state.preview_wheel_radius = meta.wheel_radius;
    state.preview_loaded = Some(prepared.car.clone());
    state.preview_lod = Some(prepared.lod);
    state.preview_stats = Some((meta.meshes, meta.triangles, meta.materials));
    state.extracted.insert(prepared.car.clone());
    job.timings = prepared.timings.clone();
    state.status = format!("Loading {} into the scene…", prepared.car);
    info!("prepared {} LOD{}: {}", prepared.car, prepared.lod, prepared.timings);
}

fn on_car_ready(_: On<WorldInstanceReady>, mut state: ResMut<AppState>) {
    if let Some(car) = &state.preview_loaded {
        state.status = format!("{car} ready");
    }
}
