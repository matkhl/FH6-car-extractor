//! Parsing a car's modelbin files into an owned intermediate representation.
//!
//! The heavy format decoding is delegated to `forzatech-formats` (GPL-3.0-or-later,
//! private use only); this module converts its borrowed views into durable owned data
//! with car-space vertex positions.

use crate::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Everything parsed from one car directory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WheelLocator {
    /// e.g. `carLocator_wheelLF`.
    pub name: String,
    /// Hub position in car space.
    pub position: [f32; 3],
}

#[derive(Debug, Default, Clone)]
pub struct CarAssets {
    pub car: String,
    pub panel_rig: crate::panels::PanelRig,
    pub surfaces: crate::surface::Surfaces,
    pub library_dir: Option<std::path::PathBuf>,
    /// Shared source archive for the fitted tires, when resolved.
    pub tire_archive: Option<std::path::PathBuf>,
    pub meshes: Vec<MeshAsset>,
    /// Stock model instances referenced by the carbin, including repeated placements.
    pub scene_models: Vec<crate::carbin::SceneModel>,
    pub headlight_projectors: Vec<crate::projectors::HeadlightProjector>,
    pub textures: Vec<crate::texture::TextureAsset>,
    pub wheel_offsets: std::collections::BTreeMap<String, f32>,
    pub wheel_radii: std::collections::BTreeMap<String, f32>,
    /// Outer control-arm attachment on each placed stock brake rotor.
    pub suspension_mounts: std::collections::BTreeMap<String, [f32; 3]>,
    pub wheel_locators: Vec<WheelLocator>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeshAsset {
    /// Modelbin path relative to the car directory.
    pub source: String,
    pub name: String,
    pub material: Option<String>,
    pub bone: Option<String>,
    /// Global (car-space) position of the mesh's bone, the hinge pivot for part animation.
    pub bone_pivot: Option<[f32; 3]>,
    pub lod: u8,
    /// Bit 0 is showroom detail, bit 1 is LOD0, bit 2 is LOD1, etc.
    #[serde(default)]
    pub lod_mask: u16,
    pub bucket_flags: u16,
    pub bucket_order: u8,
    /// Triangulated positions in car space (one per vertex).
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    #[serde(default)]
    pub uvs1: Vec<[f32; 2]>,
    #[serde(default)]
    pub ao_uvs: Vec<[f32; 2]>,
    /// The game's own tangents for UV set 0 and 1 in car space: unit xyz along +u,
    /// and w = ±1 with `dP/dv ≈ w · (normal × tangent)`. Empty when the mesh has none.
    #[serde(default)]
    pub tangents: [Vec<[f32; 4]>; 2],
    pub indices: Vec<u32>,
}

impl MeshAsset {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    // The source decoder returns the entire min..max index span. Other draws
    // can own vertices within that span, which otherwise inflate bounds and GLBs.
    fn compact_vertices(&mut self) {
        let mut remap = vec![u32::MAX; self.positions.len()];
        for &index in &self.indices {
            remap[index as usize] = 0;
        }
        let mut count = 0;
        for index in &mut remap {
            if *index != u32::MAX {
                *index = count;
                count += 1;
            }
        }
        if count as usize == remap.len() { return }
        fn compact<T>(values: &mut Vec<T>, remap: &[u32]) {
            let mut used = remap.iter();
            values.retain(|_| used.next().is_some_and(|&dst| dst != u32::MAX));
        }
        compact(&mut self.positions, &remap);
        compact(&mut self.normals, &remap);
        compact(&mut self.uvs, &remap);
        compact(&mut self.uvs1, &remap);
        compact(&mut self.ao_uvs, &remap);
        for set in &mut self.tangents {
            compact(set, &remap);
        }
        for index in &mut self.indices {
            *index = remap[*index as usize];
        }
    }

    pub fn bbox(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut it = self.positions.iter();
        let first = *it.next()?;
        let mut min = first;
        let mut max = first;
        for p in it {
            for a in 0..3 {
                min[a] = min[a].min(p[a]);
                max[a] = max[a].max(p[a]);
            }
        }
        Some((min, max))
    }
}

fn rel_path(base: &Path, p: &Path) -> String {
    p.strip_prefix(base)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

pub fn walk_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            walk_files(&p, out)?;
        } else {
            out.push(p);
        }
    }
    Ok(())
}

/// Multiply two row-major 4x4 matrices (`c = a * b`).
fn mat_mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut c = [0f32; 16];
    for row in 0..4 {
        for col in 0..4 {
            let mut sum = 0f32;
            for k in 0..4 {
                sum += a[row * 4 + k] * b[k * 4 + col];
            }
            c[row * 4 + col] = sum;
        }
    }
    c
}

/// Transform a point by a row-vector matrix.
pub(crate) fn transform_point(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    let v = [p[0], p[1], p[2], 1.0];
    let mut out = [0f32; 3];
    for col in 0..3 {
        out[col] = (0..4).map(|k| v[k] * m[k * 4 + col]).sum();
    }
    out
}

/// Transform a direction by the upper 3x3 of a row-vector matrix.
pub(crate) fn transform_dir(m: &[f32; 16], d: [f32; 3]) -> [f32; 3] {
    let v = [d[0], d[1], d[2], 0.0];
    let mut out = [0f32; 3];
    for col in 0..3 {
        out[col] = (0..4).map(|k| v[k] * m[k * 4 + col]).sum();
    }
    out
}

/// Compute each bone's global (car-space) matrix from its stored local one.
fn bone_globals(skel: &forzatech_formats::modelbin::Skeleton) -> Vec<[f32; 16]> {
    let n = skel.bones.len();
    let mut globals = vec![[0f32; 16]; n];
    // Iterative resolution with memoisation (handles any parent ordering).
    fn resolve(
        i: usize,
        bones: &[forzatech_formats::modelbin::Bone],
        out: &mut [[f32; 16]],
        state: &mut [u8],
    ) -> [f32; 16] {
        if state[i] == 2 {
            return out[i];
        }
        let local = &bones[i].matrix;
        let parent = bones[i].parent;
        let g = if parent >= 0 {
            state[i] = 1;
            let pg = resolve(parent as usize, bones, out, state);
            mat_mul(local, &pg)
        } else {
            *local
        };
        out[i] = g;
        state[i] = 2;
        g
    }
    let mut state = vec![0u8; n];
    for i in 0..n {
        resolve(i, &skel.bones, &mut globals, &mut state);
    }
    globals
}

/// Parse every modelbin under `car_dir`.
pub fn parse_car_dir(car: &str, car_dir: &Path) -> Result<CarAssets> {
    parse_car_dir_with_library(car, car_dir, None)
}

/// Parse a car with its shared assets in the installation's media/Cars/_library.
pub fn parse_car_dir_with_library(car: &str, car_dir: &Path, library_dir: Option<&Path>) -> Result<CarAssets> {
    let mut assets = CarAssets {
        car: car.to_string(),
        library_dir: library_dir.map(Path::to_owned),
        ..Default::default()
    };
    let mut files = Vec::new();
    walk_files(car_dir, &mut files)?;
    files.sort();
    if let Some(path) = files.iter().find(|p| p.file_name().is_some_and(|s| s.eq_ignore_ascii_case("MojoConfig.xml"))) {
        if let Err(e) = std::fs::read_to_string(path).map_err(crate::Error::from)
            .and_then(|xml| assets.panel_rig.read_events(&xml)) {
            assets.warnings.push(format!("panel events: {e}"));
        }
    }

    if let Some(path) = files.iter().find(|p| {
        p.extension().is_some_and(|e| e.eq_ignore_ascii_case("carbin"))
    }) {
        match std::fs::read(path)
            .map_err(crate::Error::from)
            .and_then(|bytes| crate::carbin::stock_models(&bytes))
        {
            Ok(models) => assets.scene_models = models,
            Err(e) => assets.warnings.push(format!("{}: {e}", path.display())),
        }
    }
    match crate::projectors::load(car_dir, car, &assets.scene_models) {
        Ok(lights) => assets.headlight_projectors = lights,
        Err(e) => assets.warnings.push(format!("headlight projectors: {e}")),
    }
    assets.surfaces.palette = crate::surface::first_palette(car_dir).unwrap_or_default();
    for path in &files {
        if path.extension().is_some_and(|s| s.eq_ignore_ascii_case("materialbin")) {
            let key = format!("game:/media/cars/{car}/{}", rel_path(car_dir, path)).to_ascii_lowercase();
            assets.surfaces.local_materials.insert(key, path.clone());
        }
    }

    assets.wheel_locators = parse_wheel_locators(car_dir);
    let mut wheels = crate::wheels::WheelAssembly::new(&mut assets, car_dir, &files);

    // Decode rim spindle sockets before positioning the brakes and control arms.
    files.sort_by_key(|path| !path.components().any(|c| c.as_os_str().eq_ignore_ascii_case("wheels")));
    for path in files {
        let is_model = path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("modelbin"))
            .unwrap_or(false);
        if !is_model {
            continue;
        }
        let source = rel_path(car_dir, &path);
        let bytes = std::fs::read(&path)?;
        if crate::wheels::is_gear_source(&source) {
            wheels.add_model(&mut assets, &source, &bytes);
        } else {
            parse_model(&mut assets, &source, &bytes);
        }
    }
    match crate::texture::parse_textures(car_dir) {
        Ok(textures) => assets.textures = textures,
        Err(e) => assets.warnings.push(format!("textures: {e}")),
    }
    wheels.finish(&mut assets, library_dir);
    place_control_arms(&mut assets);
    for mesh in &mut assets.meshes {
        mesh.compact_vertices();
    }
    Ok(assets)
}

fn place_control_arms(assets: &mut CarAssets) {
    let mut placements = std::collections::BTreeMap::new();
    for arm in &assets.scene_models {
        let Some(corner) = arm.bone.strip_prefix("controlArm_") else {
            continue;
        };
        let anchor = assets.suspension_mounts.get(corner).copied().or_else(|| {
            // Some rotor models omit the outer attachment bone. Use the
            // authored spindle translation for that corner in its place.
            let spindle = format!("spindle{corner}");
            assets
                .scene_models
                .iter()
                .find(|m| m.bone == spindle)
                .map(|m| {
                    let offset = assets
                        .wheel_offsets
                        .get(corner)
                        .copied()
                        .unwrap_or_default();
                    [m.transform[12] + offset, m.transform[13], m.transform[14]]
                })
        });
        let Some(anchor) = anchor else {
            assets.warnings.push(format!(
                "{}: missing control arm mount for {corner}",
                arm.source
            ));
            continue;
        };
        placements
            .entry(arm.source.as_str())
            .or_insert_with(Vec::new)
            .push((&arm.bone, anchor));
    }
    if placements.is_empty() {
        return;
    }
    // The Racing Puma reuses an arm file on both axles. Instantiate each
    // placement from the original mesh. Handedness is baked into the geometry.
    for template in std::mem::take(&mut assets.meshes) {
        let source = template.source.to_ascii_lowercase();
        let Some(instances) = placements.get(source.as_str()) else {
            assets.meshes.push(template);
            continue;
        };
        for &(bone, anchor) in instances {
            let mut placed = template.clone();
            for position in &mut placed.positions {
                for axis in 0..3 {
                    position[axis] += anchor[axis];
                }
            }
            placed.bone = Some(bone.clone());
            placed.bone_pivot = Some(anchor);
            assets.meshes.push(placed);
        }
    }
}

pub(crate) fn parse_model(assets: &mut CarAssets, source: &str, bytes: &[u8]) {
    parse_model_with(assets, source, bytes, |meshes, mesh, _| meshes.push(mesh));
}

pub(crate) fn parse_model_with(
    assets: &mut CarAssets,
    source: &str,
    bytes: &[u8],
    mut emit: impl FnMut(&mut Vec<MeshAsset>, MeshAsset, &forzatech_formats::modelbin::MeshData<'_>),
) -> Option<[f32; 3]> {
    let model = match forzatech_formats::modelbin::Model::parse(bytes) {
        Ok(m) => m,
        Err(e) => {
            assets.warnings.push(format!("{source}: {e}"));
            return None;
        }
    };
    assets.surfaces.record(source, &model, &mut assets.warnings);
    let globals = bone_globals(&model.skeleton);
    if source.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case(&format!("{}_skeleton.modelbin", assets.car))) {
        assets.panel_rig.read_skeleton(&model.skeleton, &globals);
    }
    if let Some(index) = model.skeleton.bones.iter().position(|b| b.name.eq_ignore_ascii_case("controlArm")) {
        let local = &globals[index];
        for part in assets.scene_models.iter().filter(|p| p.source.eq_ignore_ascii_case(source)) {
            if let Some(corner) = part.bone.strip_prefix("spindle") {
                let mut mount = transform_point(&part.transform, [local[12], local[13], local[14]]);
                mount[0] += assets.wheel_offsets.get(corner).copied().unwrap_or_default();
                assets.suspension_mounts.insert(corner.to_owned(), mount);
            }
        }
    }

    for (mi, mesh) in model.meshes.iter().enumerate() {
        let data = match model.mesh_data(mi) {
            Ok(d) => d,
            Err(e) => {
                assets.warnings.push(format!("{source} mesh {mi}: {e}"));
                continue;
            }
        };
        let positions = match data.positions() {
            Some(Ok(p)) => p,
            Some(Err(e)) => {
                assets.warnings.push(format!("{source} mesh {mi}: {e}"));
                continue;
            }
            None => continue,
        };
        if positions.is_empty() || data.indices.is_empty() {
            continue;
        }

        let bone_idx = mesh.rigid_bone;
        let bone_name = if bone_idx >= 0 {
            model
                .skeleton
                .bones
                .get(bone_idx as usize)
                .map(|b| b.name.clone())
        } else {
            None
        };
        let global = if bone_idx >= 0 {
            globals.get(bone_idx as usize).copied()
        } else {
            None
        };
        let bone_pivot = global.map(|m| [m[12], m[13], m[14]]);

        let positions: Vec<[f32; 3]> = match &global {
            Some(m) => positions.iter().map(|p| transform_point(m, *p)).collect(),
            None => positions,
        };
        let normals: Vec<[f32; 3]> = match (&global, data.normals()) {
            (Some(m), Some(ns)) => ns.iter().map(|n| transform_dir(m, *n)).collect(),
            (_, Some(ns)) => ns,
            (_, None) => vec![[0.0, 1.0, 0.0]; positions.len()],
        };
        let tangents = [0, 1].map(|set| game_tangents(&data, set, global.as_ref(), &normals));
        let uvs: Vec<[f32; 2]> = data
            .uvs(0)
            .unwrap_or_else(|| vec![[0.0, 0.0]; positions.len()]);
        let indices = data.local_indices();

        let material = mesh
            .material_groups
            .first()
            .and_then(|g| g.iter().find(|id| **id >= 0).copied())
            .and_then(|id| model.material(id))
            .map(|m| m.name.clone());

        let parsed = MeshAsset {
            source: source.to_string(),
            name: mesh.name.clone(),
            material,
            bone: bone_name,
            bone_pivot,
            lod: mesh.lod_level1,
            lod_mask: mesh.lod_flags,
            bucket_flags: mesh.bucket_flags,
            bucket_order: mesh.bucket_order,
            positions,
            normals,
            uvs,
            uvs1: data.uvs(1).unwrap_or_default(),
            // CarLightScenario's vertex shader forwards TEXCOORD2 to the
            // pixel shader's per-model AO atlas sampler after UV decompression.
            ao_uvs: data.uvs(2).unwrap_or_default(),
            tangents,
            indices,
        };
        emit(&mut assets.meshes, parsed, &data);
    }
    let spindle = model.skeleton.bones.iter().position(|b| b.name.eq_ignore_ascii_case("spindle"))?;
    Some([globals[spindle][12], globals[spindle][13], globals[spindle][14]])
}

/// A mesh's stored `TANGENT<set>` in car space. The 10-bit components hold the
/// tangent along +u; the upper bit of the 2-bit field is set when the UV layout is
/// right-handed against the normal (`dP/dv` along `normal × tangent`). Measured
/// on two cars, 97–99.9% of stored tangents agree with their UV gradients.
fn game_tangents(
    data: &forzatech_formats::modelbin::MeshData<'_>,
    set: u32,
    global: Option<&[f32; 16]>,
    normals: &[[f32; 3]],
) -> Vec<[f32; 4]> {
    let Some(raw) = data.tangents(set) else { return Vec::new() };
    if raw.len() != normals.len() {
        return Vec::new();
    }
    // A mirrored UV scale or bone flips the frame's handedness.
    let [_, us, _, vs] = data.mesh.uv_transforms.get(set as usize).copied().unwrap_or([0., 1., 0., 1.]);
    let det = global.map_or(1.0, |m| {
        m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8])
    });
    let flip_u = if us < 0.0 { -1.0 } else { 1.0 };
    let flip_w = flip_u * vs.signum() * det.signum();
    raw.iter()
        .map(|&[x, y, z, bits]| {
            let t = global.map_or([x, y, z], |m| transform_dir(m, [x, y, z]));
            let w = if bits >= 2.0 { 1.0 } else { -1.0 };
            [t[0] * flip_u, t[1] * flip_u, t[2] * flip_u, w * flip_w]
        })
        .collect()
}

/// Read `carLocator_wheel*` positions from a car's `Locators.xml`, if present.
fn parse_wheel_locators(car_dir: &Path) -> Vec<WheelLocator> {
    let mut files = Vec::new();
    if walk_files(car_dir, &mut files).is_err() {
        return Vec::new();
    }
    let Some(loc) = files.iter().find(|p| {
        p.file_name()
            .map(|n| n.eq_ignore_ascii_case("Locators.xml"))
            .unwrap_or(false)
    }) else {
        return Vec::new();
    };
    let Ok(xml) = std::fs::read_to_string(loc) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for block in xml.split("<Locator ").skip(1) {
        let marker = "<Name value=\"carLocator_wheel";
        let Some(idx) = block.find(marker) else {
            continue;
        };
        let rest = &block[idx + marker.len()..];
        let Some(end) = rest.find('"') else {
            continue;
        };
        let full = format!("carLocator_wheel{}", &rest[..end]);
        let x = attr_num(block, "value._41=\"");
        let y = attr_num(block, "value._42=\"");
        let z = attr_num(block, "value._43=\"");
        if let (Some(x), Some(y), Some(z)) = (x, y, z) {
            out.push(WheelLocator {
                name: full,
                position: [x, y, z],
            });
        }
    }
    out
}

fn attr_num(block: &str, marker: &str) -> Option<f32> {
    let start = block.find(marker)? + marker.len();
    let rest = &block[start..];
    let end = rest.find('"')?;
    rest[..end].parse().ok()
}
pub fn car_bbox(assets: &CarAssets) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for m in &assets.meshes {
        for p in &m.positions {
            any = true;
            for a in 0..3 {
                min[a] = min[a].min(p[a]);
                max[a] = max[a].max(p[a]);
            }
        }
    }
    any.then_some((min, max))
}
