//! Assemble wheel-local rim, tire and brake draws on their stock spindles.

use crate::assets::{parse_model_with, transform_dir, transform_point, CarAssets, MeshAsset};
use crate::{Error, Result};
use forzatech_formats::modelbin::MeshData;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

// Keep the rim lip inside the tire sidewall on both faces.
const RIM_INSET: f32 = 0.01;
const CORNERS: [&str; 6] = ["LF", "RF", "LR", "RR", "LM", "RM"];
const IDENTITY: [f32; 16] = [
    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
];

#[derive(Deserialize)]
pub(crate) struct Fitment {
    pub(crate) front: [f32; 3],
    pub(crate) rear: [f32; 3],
    pub(crate) track_outer: [Option<f32>; 2],
    pub(crate) compound: Option<String>,
}

pub(crate) fn read_fitment(car_dir: &Path, car: &str) -> Result<Option<Fitment>> {
    let path = std::env::var_os("FH6_WHEEL_FITMENTS")
        .map(PathBuf::from)
        .or_else(|| {
            let workspace = car_dir.parent()?.parent()?;
            Some(workspace.join("wheel-fitments.json")).filter(|p| p.is_file())
        });
    let Some(path) = path else { return Ok(None) };
    let mut catalog: BTreeMap<String, Fitment> = serde_json::from_slice(&std::fs::read(path)?)?;
    Ok(catalog.remove(&car.to_ascii_lowercase()))
}

#[derive(Clone, Copy)]
struct Size {
    width: f32,
    bead: f32,
    radius: f32,
}

impl Size {
    fn from_metric([mm, aspect, inches]: [f32; 3]) -> Option<Self> {
        let width = mm * 0.001;
        let bead = inches * 0.0127;
        let radius = bead + width * aspect * 0.01;
        (width > 0. && bead > 0. && radius > bead && radius.is_finite()).then_some(Self {
            width,
            bead,
            radius,
        })
    }
}

pub(crate) fn is_gear_source(source: &str) -> bool {
    source.split('/').any(|s| {
        ["wheels", "tires", "brakes"]
            .iter()
            .any(|v| s.eq_ignore_ascii_case(v))
    })
}

pub(crate) fn is_running_gear(mesh: &MeshAsset) -> bool {
    is_gear_source(&mesh.source)
}

fn is_rim(source: &str) -> bool {
    source.split('/').any(|s| s.eq_ignore_ascii_case("wheels"))
}

struct Wheel {
    corner: &'static str,
    size: Size,
    transform: [f32; 16],
    pivot: [f32; 3],
    track_shift: f32,
    rims: Vec<String>,
    has_rim: bool,
    has_tire: bool,
}

pub(crate) struct WheelAssembly {
    wheels: Vec<Wheel>,
    compound: String,
}

impl WheelAssembly {
    pub(crate) fn new(assets: &mut CarAssets, dir: &Path, files: &[PathBuf]) -> Self {
        let fitment = read_fitment(dir, &assets.car).unwrap_or_else(|e| {
            assets.warnings.push(format!("wheel fitment catalog: {e}"));
            None
        });
        let compound = fitment
            .as_ref()
            .and_then(|f| f.compound.clone())
            .unwrap_or_else(|| "road".into());
        let mut wheels = Vec::new();
        let mut estimated = false;
        let attachments: Vec<_> = assets
            .scene_models
            .iter()
            .filter(|m| is_rim(&m.source))
            .collect();
        for corner in CORNERS {
            let at_corner = |bone: &str| {
                ["spindle", "hub"]
                    .iter()
                    .any(|role| bone.eq_ignore_ascii_case(&format!("{role}{corner}")))
            };
            let rims: Vec<_> = attachments
                .iter()
                .copied()
                .filter(|m| at_corner(&m.bone))
                .collect();
            if !attachments.is_empty() && rims.is_empty() {
                continue;
            }
            let mut transform = if let Some(model) = rims.first() {
                model.transform
            } else if let Some(loc) = assets.wheel_locators.iter().find(|l| {
                l.name
                    .eq_ignore_ascii_case(&format!("carLocator_wheel{corner}"))
            }) {
                let mut m = IDENTITY;
                if corner.starts_with('R') {
                    m[0] = -1.;
                    m[10] = -1.;
                }
                m[12..15].copy_from_slice(&loc.position);
                m
            } else {
                continue;
            };
            let rear = !corner.ends_with('F');
            let size = fitment
                .as_ref()
                .and_then(|f| Size::from_metric(if rear { f.rear } else { f.front }))
                .unwrap_or_else(|| {
                    estimated = true;
                    Size {
                        width: 0.235,
                        bead: 0.2286,
                        radius: 0.34,
                    }
                });
            let original_x = transform[12];
            let axle = corner.as_bytes()[1];
            let paired = attachments.is_empty()
                || attachments.iter().any(|m| {
                    let b = m.bone.as_bytes();
                    b.len() >= 2
                        && b[b.len() - 1].to_ascii_uppercase() == axle
                        && b[b.len() - 2].to_ascii_uppercase() != corner.as_bytes()[0]
                });
            if !paired {
                // Three-wheelers still ship four wheel locators. The lone
                // stock wheel is on the car centerline, on either axle.
                transform[12] = -transform[0] * size.width / 2.;
            } else if let Some(track) = fitment
                .as_ref()
                .and_then(|f| f.track_outer[usize::from(rear)])
            {
                if track.is_finite() && track > size.width {
                    transform[12] = (track / 2.).copysign(original_x);
                }
            }
            let track_shift = transform[12] - original_x;
            let pivot = transform_point(&transform, [size.width / 2., 0., 0.]);
            assets.wheel_offsets.insert(corner.into(), track_shift);
            assets.wheel_radii.insert(corner.into(), size.radius);
            let mut sources: Vec<_> = rims.iter().map(|m| m.source.clone()).collect();
            // Older loose exports can lack a readable assembly. Reuse a single
            // available rim, preferring the correct axle, and keep each corner distinct.
            if sources.is_empty() && assets.scene_models.is_empty() {
                if let Some(path) = files
                    .iter()
                    .filter_map(|p| {
                        let s = p
                            .strip_prefix(dir)
                            .ok()?
                            .to_string_lossy()
                            .replace('\\', "/")
                            .to_ascii_lowercase();
                        (is_rim(&s) && s.ends_with(".modelbin")).then_some(s)
                    })
                    .min_by_key(|s| {
                        (
                            s.contains("__slod"),
                            !s.contains(&format!("wheel{}", corner.to_ascii_lowercase())),
                            !s.contains(if rear { "wheellr" } else { "wheellf" }),
                        )
                    })
                {
                    sources.push(path);
                }
            }
            wheels.push(Wheel {
                corner,
                size,
                transform,
                pivot,
                track_shift,
                rims: sources,
                has_rim: false,
                has_tire: false,
            });
        }
        if estimated {
            assets
                .warnings
                .push("Stock tire dimensions unavailable; using a 0.34 m preview radius".into());
        }
        Self { wheels, compound }
    }

    pub(crate) fn add_model(&mut self, assets: &mut CarAssets, source: &str, bytes: &[u8]) {
        let path = source.to_ascii_lowercase();
        if is_rim(source) {
            if !self.wheels.iter().any(|w| w.rims.contains(&path)) {
                return;
            }
            let spindle = parse_model_with(assets, source, bytes, |out, mesh, raw| {
                if mesh.name.to_ascii_lowercase().contains("blur") {
                    return;
                }
                for wheel in self.wheels.iter_mut().filter(|w| w.rims.contains(&path)) {
                    let mut m = mesh.clone();
                    fit_shape(&mut m, raw, wheel.size, false);
                    place(&mut m, &wheel.transform, wheel, true);
                    wheel.has_rim |= !m.name.to_ascii_lowercase().contains("shadow");
                    out.push(m);
                }
            });
            // The spindle socket is the wheel's mounting face. Brake transforms
            // already contain an authored offset relative to the rim template.
            if let Some(mut pad) = spindle {
                pad[0] += RIM_INSET;
                for wheel in self.wheels.iter_mut().filter(|w| w.rims.contains(&path)) {
                    let bone = format!("spindle{}", wheel.corner);
                    if let Some(rotor) = assets.scene_models.iter().find(|m| {
                        m.bone.eq_ignore_ascii_case(&bone) && m.source.contains("/rotors/")
                    }) {
                        wheel.track_shift =
                            transform_point(&wheel.transform, pad)[0] - rotor.transform[12];
                        assets
                            .wheel_offsets
                            .insert(wheel.corner.into(), wheel.track_shift);
                    }
                }
            }
        } else {
            let instances: Vec<_> = assets
                .scene_models
                .iter()
                .filter(|m| m.source == path)
                .cloned()
                .collect();
            if instances.is_empty() {
                return;
            }
            parse_model_with(assets, source, bytes, |out, mesh, _| {
                for model in &instances {
                    if let Some(wheel) = self
                        .wheels
                        .iter()
                        .find(|w| model.bone.to_ascii_uppercase().ends_with(w.corner))
                    {
                        let mut m = mesh.clone();
                        let mut transform = model.transform;
                        if !model.bone.starts_with("inboard") {
                            transform[12] += wheel.track_shift;
                        }
                        let rotates = !path.contains("caliper");
                        place(&mut m, &transform, wheel, rotates);
                        out.push(m);
                    }
                }
            });
        }
    }

    pub(crate) fn finish(&mut self, assets: &mut CarAssets, library: Option<&Path>) {
        if self.wheels.is_empty() {
            return;
        }
        if let Some(dir) = library {
            if let Err(e) = self.load_tires(assets, dir) {
                assets.warnings.push(format!("{} tire: {e}", self.compound));
            }
        }
        let fallback_corners: Vec<_> = self
            .wheels
            .iter()
            .filter(|w| !w.has_tire || !w.has_rim)
            .map(|w| w.corner)
            .collect();
        if !fallback_corners.is_empty() {
            assets.warnings.push(format!(
                "Using generated geometry for missing tire or rim models at {}",
                fallback_corners.join(", ")
            ));
        }
        for wheel in &self.wheels {
            if !wheel.has_tire {
                let size = wheel.size;
                let wall = size.radius - size.bead;
                let profile = [
                    (0.03, size.bead),
                    (0., size.bead + 0.45 * wall),
                    (0.06, size.radius - 0.10 * wall),
                    (0.15, size.radius),
                    (0.85, size.radius),
                    (0.94, size.radius - 0.10 * wall),
                    (1., size.bead + 0.45 * wall),
                    (0.97, size.bead),
                ];
                fallback(
                    assets,
                    wheel,
                    "generated/tires/tire",
                    "tire rubber",
                    &profile,
                );
            }
            if !wheel.has_rim {
                let r = wheel.size.bead;
                fallback(
                    assets,
                    wheel,
                    "generated/wheels/rim",
                    "brushed metal rim",
                    &[(0.10, 0.), (0.12, 0.7 * r), (0.03, r), (0.97, r), (0.9, 0.)],
                );
            }
        }
    }

    fn load_tires(&mut self, assets: &mut CarAssets, library: &Path) -> Result<()> {
        if !self
            .compound
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(Error::Other("invalid tire model name".into()));
        }
        let dir = library.join("scene/tires");
        let name = format!("tire_{}.zip", self.compound);
        let archive = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(&name))
            .ok_or_else(|| Error::Other(format!("{name} unavailable")))?;
        let mut zip = zip::ZipArchive::new(std::fs::File::open(archive.path())?)?;
        assets.tire_archive = Some(archive.path());
        let mut models = [None, None];
        for i in 0..zip.len() {
            let mut member = zip.by_index(i)?;
            let path = member.name()?.replace('\\', "/");
            let stem = path
                .rsplit('/')
                .next()
                .unwrap_or(&path)
                .to_ascii_lowercase();
            if !stem.ends_with(".modelbin") {
                continue;
            }
            let side = if stem.starts_with("tirel") {
                0
            } else if stem.starts_with("tirer") {
                1
            } else {
                continue;
            };
            let mut bytes = Vec::new();
            member.read_to_end(&mut bytes)?;
            models[side] = Some((format!("_library/scene/tires/{path}"), bytes));
        }
        if models.iter().all(Option::is_none) {
            return Err(Error::Other(format!("no tire models in {name}")));
        }
        for (i, model) in models.iter().enumerate() {
            let Some((source, bytes)) = model else {
                continue;
            };
            let both = models[1 - i].is_none();
            parse_model_with(assets, source, bytes, |out, mesh, raw| {
                for wheel in self
                    .wheels
                    .iter_mut()
                    .filter(|w| both || w.corner.starts_with('R') == (i == 1))
                {
                    let mut m = mesh.clone();
                    fit_shape(&mut m, raw, wheel.size, true);
                    place(&mut m, &wheel.transform, wheel, true);
                    wheel.has_tire |= !m.name.to_ascii_lowercase().contains("shadow");
                    out.push(m);
                }
            });
        }
        Ok(())
    }
}

// FH wheel templates use metres radially and a 1 m wide reference barrel.
// Each morph entry stores its target in W; targets can be in a different
// order from vertex to vertex. Tire target 0 grows the tread, target 1 grows
// the bead. Rim target 0 grows the flange, target 1 shortens the barrel.
fn fit_shape(mesh: &mut MeshAsset, raw: &MeshData<'_>, size: Size, tire: bool) {
    let rim_weight = (size.bead - 0.127) / 0.18415;
    let rim_width = (size.width - 2. * RIM_INSET).max(0.05);
    let weights = if tire {
        [(size.radius - 0.225) / 0.275, rim_weight]
    } else {
        [rim_weight, (1.0 - rim_width) / 0.9]
    };
    let target_count = raw.mesh.morph_targets as usize;
    for (i, (p, n)) in mesh.positions.iter_mut().zip(&mut mesh.normals).enumerate() {
        if let Some(morph) = raw.morph.as_ref().filter(|_| target_count >= 2) {
            let start = i * 2 * target_count;
            let deltas = &morph[start..start + 2 * target_count];
            for (values, vector) in [
                (p.as_mut_slice(), &deltas[..target_count]),
                (n.as_mut_slice(), &deltas[target_count..]),
            ] {
                for delta in vector {
                    if delta[3] == 0. || delta[3] == 1. {
                        let weight = weights[delta[3] as usize];
                        for k in 0..3 {
                            values[k] += delta[k] * weight;
                        }
                    }
                }
            }
            if tire {
                p[0] *= size.width;
                n[0] /= size.width;
                for set in &mut mesh.tangents {
                    if let Some(t) = set.get_mut(i) {
                        t[0] *= size.width;
                    }
                }
            } else {
                p[0] += RIM_INSET;
            }
        } else {
            let sx = if tire { size.width } else { rim_width };
            let sr = if tire {
                size.radius / 0.225
            } else {
                (size.bead + 0.0127) / 0.1397
            };
            for (k, scale) in [sx, sr, sr].into_iter().enumerate() {
                p[k] *= scale;
                n[k] /= scale;
                for set in &mut mesh.tangents {
                    if let Some(t) = set.get_mut(i) {
                        t[k] *= scale;
                    }
                }
            }
        }
    }
}

fn place(mesh: &mut MeshAsset, transform: &[f32; 16], wheel: &Wheel, rotates: bool) {
    for p in &mut mesh.positions {
        *p = transform_point(transform, *p);
    }
    for n in &mut mesh.normals {
        let v = transform_dir(transform, *n);
        let length = v[0].hypot(v[1]).hypot(v[2]);
        *n = if length > 0. {
            v.map(|c| c / length)
        } else {
            [0., 1., 0.]
        };
    }
    let det = transform[0] * (transform[5] * transform[10] - transform[6] * transform[9])
        - transform[1] * (transform[4] * transform[10] - transform[6] * transform[8])
        + transform[2] * (transform[4] * transform[9] - transform[5] * transform[8]);
    for t in mesh.tangents.iter_mut().flatten() {
        let v = transform_dir(transform, [t[0], t[1], t[2]]);
        *t = [v[0], v[1], v[2], t[3] * det.signum()];
    }
    mesh.bone = Some(format!(
        "{}{}",
        if rotates { "wheel" } else { "caliper" },
        wheel.corner
    ));
    mesh.bone_pivot = Some(wheel.pivot);
}

/// Revolve an axial/radial profile around X for a portable fallback.
fn fallback(
    assets: &mut CarAssets,
    wheel: &Wheel,
    source: &str,
    material: &str,
    profile: &[(f32, f32)],
) {
    let mut mesh = MeshAsset {
        source: source.into(),
        name: material.into(),
        material: Some(material.into()),
        bone: None,
        bone_pivot: None,
        lod: 0,
        lod_mask: 0,
        bucket_flags: 0,
        bucket_order: 0,
        positions: vec![],
        normals: vec![],
        uvs: vec![],
        uvs1: vec![],
        ao_uvs: vec![], tangents: Default::default(),
        indices: vec![],
    };
    const SEGMENTS: usize = 64;
    for (j, &(x, r)) in profile.iter().enumerate() {
        let (x0, r0) = profile[j.saturating_sub(1)];
        let (x1, r1) = profile[(j + 1).min(profile.len() - 1)];
        for i in 0..=SEGMENTS {
            let u = i as f32 / SEGMENTS as f32;
            let (s, c) = (u * std::f32::consts::TAU).sin_cos();
            mesh.positions.push([x * wheel.size.width, r * c, r * s]);
            let dx = (x1 - x0) * wheel.size.width;
            mesh.normals.push([r0 - r1, dx * c, dx * s]);
            mesh.uvs.push([u, x]);
            if i < SEGMENTS && j + 1 < profile.len() {
                let a = (j * (SEGMENTS + 1) + i) as u32;
                let b = a + SEGMENTS as u32 + 1;
                mesh.indices.extend([a, a + 1, b, b, a + 1, b + 1]);
            }
        }
    }
    place(&mut mesh, &wheel.transform, wheel, true);
    assets.meshes.push(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::WheelLocator;
    use crate::carbin::SceneModel;

    #[test]
    fn stock_attachments_take_precedence_over_generic_four_corner_locators() {
        let mut assets = CarAssets::default();
        for corner in ["LF", "RF", "LR", "RR"] {
            assets.wheel_locators.push(WheelLocator {
                name: format!("carLocator_wheel{corner}"),
                position: [1., 0., 1.],
            });
        }
        for corner in ["LF", "RF", "LR"] {
            let mut transform = IDENTITY;
            transform[12] = if corner == "RF" { 0.6 } else { -0.6 };
            assets.scene_models.push(SceneModel {
                source: "scene/wheels/rim.modelbin".into(),
                bone: format!("hub{corner}"),
                transform,
                lod_mask: 127,
                draw_groups: 1,
                ao_maps: vec![],
                paint_zones: Default::default(),
            });
        }
        let mut assembly = WheelAssembly::new(&mut assets, Path::new("."), &[]);
        assert_eq!(assembly.wheels.len(), 3);
        assert_eq!(assembly.wheels[2].pivot[0], 0.);
        assembly.finish(&mut assets, None);
        assert_eq!(assets.meshes.len(), 6);
        assert!(assets.meshes.iter().all(is_running_gear));
        for mesh in assets
            .meshes
            .iter()
            .filter(|m| m.source.contains("/tires/"))
        {
            let (min, _) = mesh.bbox().unwrap();
            let hub = mesh.bone_pivot.unwrap();
            assert!((hub[1] - min[1] - assembly.wheels[0].size.radius).abs() < 1e-5);
        }
    }

    #[test]
    fn staggered_metric_tires_have_distinct_rolling_radii() {
        let front = Size::from_metric([275., 35., 19.]).unwrap();
        let rear = Size::from_metric([295., 35., 19.]).unwrap();
        assert!((front.radius - 0.33755).abs() < 1e-6);
        assert!((rear.radius - 0.34455).abs() < 1e-6);
        assert!(Size::from_metric([250., 0., 18.]).is_none());
    }
}
