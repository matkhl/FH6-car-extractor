//! Exporting parsed car assets to glTF 2.0 binary (`.glb`).
//!
//! Writes one primitive per source mesh, one material per unique material name,
//! and stores Forza-specific data (bone, LOD, bucket flags, source path) in
//! node/material `extras` so nothing is lost in the conversion.

use crate::assets::CarAssets;
use crate::Result;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ExportOptions {
    /// Numbered road LOD. None selects the showroom detail level.
    pub lod: Option<u8>,
    /// Keep shadow hull meshes.
    pub include_shadow: bool,
    /// If set, write every decoded texture as PNG under this directory.
    pub textures_dir: Option<std::path::PathBuf>,
    /// Embed matching AO textures into the GLB as occlusion textures.
    pub embed_ao: bool,
    /// Omit the assembled wheels and brakes for a body-only export.
    pub skip_wheels: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            lod: None,
            include_shadow: false,
            textures_dir: None,
            embed_ao: true,
            skip_wheels: false,
        }
    }
}

fn is_shadow(m: &crate::assets::MeshAsset) -> bool {
    m.name.to_ascii_lowercase().contains("shadow")
}

fn nearest_lod(mask: u16, level: u32) -> Option<u32> {
    (0..16u32)
        .filter(|n| mask & (1u16 << n) != 0)
        .min_by_key(|n| n.abs_diff(level))
}

/// Each modelbin contains multiple material draws at a given LOD. Names can
/// repeat even within one material, so select a level, then retain every draw.
fn select<'a>(assets: &'a CarAssets, opts: &ExportOptions) -> (Vec<&'a crate::assets::MeshAsset>, u16) {
    let level = opts.lod.map_or(0, |lod| u32::from(lod.min(14)) + 1);
    let mut scene_masks: BTreeMap<&str, u16> = BTreeMap::new();
    let groups = if opts.include_shadow { 1 | 4 } else { 1 };
    for model in &assets.scene_models {
        if model.draw_groups & groups != 0 {
            *scene_masks.entry(&model.source).or_default() |= model.lod_mask;
        }
    }

    // Some packages ship two files for the same part, e.g. wheelLF and
    // wheelLF__SLOD. Their ranges occasionally overlap or are identical.
    let mut families = BTreeMap::new();
    let mut body_levels = 0;
    for mesh in &assets.meshes {
        if mesh.positions.is_empty()
            || mesh.indices.is_empty()
            || (!opts.include_shadow && is_shadow(mesh))
        {
            continue;
        }
        let gear = crate::wheels::is_running_gear(mesh);
        if gear && opts.skip_wheels {
            continue;
        }
        let source = mesh.source.to_ascii_lowercase();
        if source.rsplit('/').next() == Some("proxylod.modelbin") {
            continue;
        }
        let mut mask = mesh.lod_mask;
        if mask == 0 {
            // Generated gear spans every level. Older serialized body draws
            // only carry the numeric LOD (255 denotes showroom).
            mask = if gear {
                u16::MAX
            } else if mesh.lod == 255 {
                1
            } else {
                1u16.checked_shl(u32::from(mesh.lod) + 1).unwrap_or(0)
            };
        }
        if !assets.scene_models.is_empty() && !gear {
            mask &= scene_masks.get(source.as_str()).copied().unwrap_or(0);
        }
        if mask == 0 {
            continue;
        }
        if !gear {
            body_levels |= mask;
        }
        let stem = source.strip_suffix(".modelbin").unwrap_or(&source);
        let (family, showroom) = match stem.strip_suffix("__slod") {
            Some(base) => (base, true),
            None => (stem, false),
        };
        let corner = if gear { mesh.bone.as_deref() } else { None };
        families
            .entry((family.to_owned(), corner, gear))
            .or_insert_with(Vec::new)
            .push((mesh, mask, showroom));
    }

    // Out-of-range CLI requests fall back to the nearest detail level of the
    // complete car. Detail parts can still disappear at the intended distance.
    let level = nearest_lod(body_levels, level).unwrap_or(level);
    let mut selected = Vec::new();
    for ((_, _, gear), draws) in families {
        let available = draws.iter().fold(0, |mask, (_, lods, _)| mask | lods);
        let mut bit = 1u16 << level;
        if available & bit == 0 {
            // Tires and rims remain present when a shared model lacks a desired
            // level. Also support loose SLOD-only models without a manifest.
            if gear || (assets.scene_models.is_empty() && available == 1) {
                let nearest = nearest_lod(available, level).expect("nonempty model LOD mask");
                bit = 1u16 << nearest;
            } else {
                continue;
            }
        }
        let prefer_showroom = bit == 1;
        let has_preferred = draws
            .iter()
            .any(|(_, mask, showroom)| mask & bit != 0 && *showroom == prefer_showroom);
        for (mesh, mask, showroom) in draws {
            if mask & bit != 0 && (!has_preferred || showroom == prefer_showroom) {
                selected.push(mesh);
            }
        }
    }
    (selected, body_levels)
}

/// Stock body detail levels actually present, without the preview's nearest-LOD fallback.
pub(crate) fn stock_lods(assets: &CarAssets) -> Vec<Option<u8>> {
    let (_, mask) = select(assets, &ExportOptions::default());
    (0u8..16).filter(|level| mask & (1u16 << level) != 0)
        .map(|level| level.checked_sub(1)).collect()
}

#[cfg(test)]
mod lod_tests {
    use super::*;
    use crate::{assets::MeshAsset, carbin::SceneModel};

    #[test]
    fn exports_positions_pivots_and_triangle_winding_in_right_handed_space() {
        let assets = CarAssets {
            meshes: vec![MeshAsset {
                source: "scene/exterior/body_a.modelbin".into(),
                name: "body_a".into(), material: None, bone: Some("wheelLF".into()),
                bone_pivot: Some([-2., 0., 0.]), lod: 1, lod_mask: 4, bucket_flags: 17,
                bucket_order: 0, positions: vec![[-2., 0., 0.], [-1., 0., 0.], [-2., 1., 0.]],
                normals: vec![[0., 0., 1.]; 3], uvs: vec![[0., 0.]; 3],
                uvs1: vec![], ao_uvs: vec![], tangents: Default::default(), indices: vec![0, 1, 2],
            }],
            ..Default::default()
        };
        let path = std::env::temp_dir().join(format!("fh6-handedness-{}.glb", std::process::id()));
        let stats = export_glb(&assets, &ExportOptions { lod: Some(1), ..Default::default() }, &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let doc: Value = serde_json::from_slice(&bytes[20..20 + json_len]).unwrap();
        let bin = &bytes[28 + json_len..];
        let primitive = &doc["meshes"][0]["primitives"][0];
        let accessor_offset = |accessor: &Value| {
            let view = doc["accessors"][accessor.as_u64().unwrap() as usize]["bufferView"].as_u64().unwrap();
            doc["bufferViews"][view as usize]["byteOffset"].as_u64().unwrap() as usize
        };
        let pos = accessor_offset(&primitive["attributes"]["POSITION"]);
        let idx = accessor_offset(&primitive["indices"]);
        assert_eq!(f32::from_le_bytes(bin[pos..pos + 4].try_into().unwrap()), 2.0);
        assert_eq!(&bin[idx..idx + 12], &[0,0,0,0, 2,0,0,0, 1,0,0,0]);
        assert_eq!(doc["nodes"][0]["extras"]["bonePivot"], json!([2.0, 0.0, 0.0]));
        assert_eq!(stats.bbox, Some(([1., 0., 0.], [2., 1., 0.])));
    }

    #[test]
    fn stock_lod_keeps_repeated_draws_and_excludes_other_models() {
        let body = "scene/exterior/body_a.modelbin";
        let make_draw = |source: &str, mask| MeshAsset {
            source: source.into(),
            name: "body_a".into(),
            material: Some("paint".into()),
            bone: None,
            bone_pivot: None,
            lod: 2,
            lod_mask: mask,
            bucket_flags: 17,
            bucket_order: 0,
            positions: vec![[0.; 3]; 3],
            normals: vec![],
            uvs: vec![],
            uvs1: vec![],
            ao_uvs: vec![], tangents: Default::default(),
            indices: vec![0, 1, 2],
        };
        let assets = CarAssets {
            scene_models: vec![SceneModel {
                source: body.into(),
                transform: [0.; 16],
                bone: "<root>".into(),
                lod_mask: 0x7f,
                draw_groups: 1,
                ao_maps: vec![],
                paint_zones: Default::default(),
            }],
            meshes: vec![
                make_draw(body, 0x3),
                make_draw(body, 0x4),
                make_draw(body, 0xc), // shared by LOD1 and LOD2
                make_draw("scene/exterior/body_b.modelbin", 0x4),
                make_draw("scene/ProxyLOD.modelbin", u16::MAX),
            ],
            ..Default::default()
        };
        let opts = ExportOptions {
            lod: Some(1),
            ..Default::default()
        };
        let (selected, _) = select(&assets, &opts);
        assert_eq!(selected, [&assets.meshes[1], &assets.meshes[2]]);
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExportStats {
    /// Media-relative archive and member paths referenced by the exported surfaces.
    pub dependencies: std::collections::BTreeSet<(String, String)>,
    pub meshes: usize,
    pub triangles: usize,
    pub vertices: usize,
    pub materials: usize,
    pub bytes: usize,
    /// Lowest point on a tire in the exported LOD, in car space.
    pub tire_contact_y: Option<f32>,
    /// Overall bounds of the exported geometry, in car space.
    pub bbox: Option<([f32; 3], [f32; 3])>,
}

fn align4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// Keep +Y up and +Z forward when converting the car's left-handed frame
/// to glTF. The exported car's physical left is then +X.
pub fn gltf_car_space([x, y, z]: [f32; 3]) -> [f32; 3] {
    [-x, y, z]
}

#[derive(Clone, Copy)]
struct MaterialLook {
    base: [f32; 4],
    metallic: f32,
    roughness: f32,
    emissive: Option<[f32; 3]>,
}

/// Classify a Forza material name into plausible PBR values.
fn material_look(name: &str) -> MaterialLook {
    let l = name.to_ascii_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| l.contains(k));
    if has(&["glass", "gls", "window", "windscreen", "windshield", "screen", "transparent"]) {
        MaterialLook { base: [0.35, 0.42, 0.48, 0.28], metallic: 0.0, roughness: 0.06, emissive: None }
    } else if has(&["chrome", "polished", "mirror"]) {
        MaterialLook { base: [0.78, 0.79, 0.82, 1.0], metallic: 1.0, roughness: 0.12, emissive: None }
    } else if has(&["carbon", "_cf", "cfoutline"]) {
        MaterialLook { base: [0.045, 0.045, 0.05, 1.0], metallic: 0.2, roughness: 0.35, emissive: None }
    } else if has(&["tire", "rubber", "plastic", "black", "blk"]) {
        MaterialLook { base: [0.015, 0.015, 0.018, 1.0], metallic: 0.0, roughness: 0.8, emissive: None }
    } else if has(&["leather", "alcantara", "suede", "fabric", "seat", "carpet"]) {
        MaterialLook { base: [0.09, 0.075, 0.065, 1.0], metallic: 0.0, roughness: 0.85, emissive: None }
    } else if has(&["light", "lamp", "headlight", "taillight", "emissive", "indicator"]) {
        MaterialLook { base: [1.0, 0.95, 0.85, 1.0], metallic: 0.0, roughness: 0.3, emissive: Some([1.0, 0.85, 0.5]) }
    } else if has(&["brake", "caliper", "rotor", "disc"]) {
        MaterialLook { base: [0.25, 0.25, 0.27, 1.0], metallic: 0.9, roughness: 0.4, emissive: None }
    } else if has(&["aluminum", "aluminium", "steel", "metal", "rim", "spoke", "hub", "lug"]) {
        MaterialLook { base: [0.45, 0.45, 0.45, 1.0], metallic: 0.85, roughness: 0.35, emissive: None }
    } else if has(&["paint", "body", "carcolor", "metalpainted", "red", "blue", "green", "yellow"]) {
        MaterialLook { base: [0.10, 0.22, 0.48, 1.0], metallic: 0.55, roughness: 0.30, emissive: None }
    } else {
        MaterialLook { base: [0.26, 0.26, 0.26, 1.0], metallic: 0.15, roughness: 0.55, emissive: None }
    }
}

fn material_json(name: &str, look: &MaterialLook, ao: Option<usize>) -> Value {
    let mut m = json!({
        "name": if ao.is_some() { format!("{name} (AO)") } else { name.to_string() },
        "pbrMetallicRoughness": {
            "baseColorFactor": look.base,
            "metallicFactor": look.metallic,
            "roughnessFactor": look.roughness
        },
        "extras": { "forzaMaterial": name }
    });
    if let Some(tex) = ao {
        m["occlusionTexture"] = json!({ "index": tex, "texCoord": 1 });
    }
    if let Some(e) = look.emissive {
        m["emissiveFactor"] = json!(e);
    }
    if look.base[3] < 0.99 {
        m["alphaMode"] = json!("BLEND");
    }
    m
}

/// Encode a decoded texture as PNG bytes.
fn encode_png(tex: &crate::texture::TextureAsset, color: bool) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    let mut rgba = std::borrow::Cow::Borrowed(tex.rgba.as_slice());
    if color && !tex.srgb {
        // glTF always decodes base-color RGB as sRGB. Preserve linear source colors.
        let lut: [u8; 256] = std::array::from_fn(|i| {
            let v = i as f32 / 255.0;
            let s = if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            (255.0 * s).round() as u8
        });
        for px in rgba.to_mut().chunks_exact_mut(4) {
            for c in &mut px[..3] { *c = lut[*c as usize]; }
        }
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&rgba, tex.width, tex.height, image::ExtendedColorType::Rgba8).ok()?;
    Some(out)
}

/// glTF keeps opacity in base-color alpha. The standard car shader multiplies
/// that channel by a separate mask's red channel when alpha testing is enabled.
fn surface_png(library: &mut crate::surface::SurfaceLibrary, path: &str, surface: &crate::surface::Surface) -> Option<Vec<u8>> {
    let base = library.texture(path)?;
    if surface.shader == "car_lens" {
        let mut lens = base.into_owned();
        for pixel in lens.rgba.chunks_exact_mut(4) {
            let red = pixel[0];
            pixel.copy_from_slice(&[red, red, red, 255]);
        }
        return encode_png(&lens, true);
    }
    if let Some([a, b]) = surface.weave_colors {
        let mut weave = base.into_owned();
        for pixel in weave.rgba.chunks_exact_mut(4) {
            let mask = f32::from(pixel[0]) / 255.0;
            for i in 0..3 {
                let linear = (a[i] + mask * (b[i] - a[i])).clamp(0.0, 1.0);
                let srgb = if linear <= 0.0031308 { 12.92 * linear } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };
                pixel[i] = (255.0 * srgb).round() as u8;
            }
            pixel[3] = 255;
        }
        weave.srgb = true;
        return encode_png(&weave, true);
    }
    let mask = surface.alpha_mask.as_deref().and_then(|path| library.texture(path));
    if mask.is_none() && !surface.override_rgb {
        return encode_png(&base, true);
    }
    let mut base = base.into_owned();
    if let Some(mask) = mask {
        let w = base.width.max(mask.width);
        let h = base.height.max(mask.height);
        let resize = |rgba, width, height| {
            let image = image::RgbaImage::from_raw(width, height, rgba)?;
            Some(if (width, height) == (w, h) { image } else {
                image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle)
            })
        };
        let mut pixels = resize(base.rgba, base.width, base.height)?;
        let mask_pixels = resize(mask.rgba.clone(), mask.width, mask.height)?;
        for (color, opacity) in pixels.pixels_mut().zip(mask_pixels.pixels()) {
            color[3] = ((u16::from(color[3]) * u16::from(opacity[0]) + 127) / 255) as u8;
        }
        base.rgba = pixels.into_raw();
        base.width = w;
        base.height = h;
    }
    if surface.override_rgb {
        for px in base.rgba.chunks_exact_mut(4) { px[..3].fill(255); }
    }
    encode_png(&base, true)
}

fn normal_png(library: &mut crate::surface::SurfaceLibrary, path: &str, intensity: f32) -> Option<Vec<u8>> {
    let mut normal = library.texture(path)?.into_owned();
    if !matches!(normal.encoding.as_str(), "Bc5Unorm" | "Bc7" | "Bc3" | "R8G8B8A8Unorm") { return None }
    // Both the tire and standard shaders unpack RG as XY, invert Y, and
    // reconstruct positive Z. Bake intensity so Bevy and glTF readers agree.
    if normal.rgba.chunks_exact(4).all(|p| (127..=128).contains(&p[0]) && (127..=128).contains(&p[1])) {
        return None;
    }
    for p in normal.rgba.chunks_exact_mut(4) {
        p.copy_from_slice(&unpack_normal(p[0], p[1], intensity));
    }
    encode_png(&normal, false)
}

fn unpack_normal(red: u8, green: u8, intensity: f32) -> [u8; 4] {
    let x = f32::from(red) / 127.5 - 1.0;
    let y = 1.0 - f32::from(green) / 127.5;
    let z = (1.0 - x * x - y * y).max(0.0).sqrt();
    let (x, y) = (intensity * x, intensity * y);
    let inv_len = 1.0 / (x * x + y * y + z * z).sqrt().max(f32::EPSILON);
    let [r, g, b] = [x, y, z].map(|v| ((v * inv_len + 1.0) * 127.5).round() as u8);
    [r, g, b, 255]
}

/// Forza roughness shifts interpolate toward rough (positive) or smooth
/// (negative). glTF stores occlusion/roughness/metalness in R/G/B.
fn repack_rmao(pixel: &mut [u8], shift: f32) {
    let r = f32::from(pixel[0]);
    let roughness = if shift < 0.0 { r * (1.0 + shift) } else { r + (255.0 - r) * shift };
    let [metallic, occlusion] = [pixel[1], pixel[2]];
    pixel.copy_from_slice(&[occlusion, roughness.round() as u8, metallic, 255]);
}

#[cfg(test)]
mod material_tests {
    use super::*;

    /// The game's stored frame and one derived from UV gradients must agree once
    /// both are carried into glTF space, through a mirrored X and a rotated,
    /// flipped material UV transform.
    #[test]
    fn game_tangents_match_uv_gradients_in_gltf_space() {
        // A quad in the game's XY plane facing +Z, u along +X and v along +Y:
        // dP/dv = N × T, so the stored handedness is +1.
        let mesh = crate::assets::MeshAsset {
            source: String::new(), name: String::new(), material: None, bone: None, bone_pivot: None,
            lod: 0, lod_mask: 0, bucket_flags: 0, bucket_order: 0,
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
            normals: vec![[0., 0., 1.]; 4],
            uvs: vec![[0., 0.], [1., 0.], [0., 1.], [1., 1.]],
            uvs1: vec![], ao_uvs: vec![],
            tangents: [vec![[1., 0., 0., 1.]; 4], vec![]],
            indices: vec![0, 1, 2, 2, 1, 3],
        };
        for (angle, scale) in [(0.0f32, [1.0f32, 1.0f32]), (0.7, [2.0, 1.0]), (std::f32::consts::FRAC_PI_2, [-1.0, 3.0])] {
            let (sin, cos) = angle.sin_cos();
            let uvs: Vec<[f32; 2]> = mesh.uvs.iter().map(|[u, v]| [(u * cos - v * sin) * scale[0], (u * sin + v * cos) * scale[1]]).collect();
            let stored = gltf_tangents(&mesh, &mesh.tangents[0], &uvs, angle, scale);
            let derived = gltf_tangents(&mesh, &[], &uvs, angle, scale);
            if angle == 0.0 {
                // Mirrored into glTF space, +u runs along −X. With the bitangent toward
                // −v, Bevy's MikkTSpace gives w = +1 for this layout.
                assert_eq!(stored[0], [-1.0, 0.0, 0.0, 1.0]);
            }
            for (s, d) in stored.iter().zip(&derived) {
                let along = s[0] * d[0] + s[1] * d[1] + s[2] * d[2];
                // Anisotropic scale tilts the exact gradient; the direction must still agree.
                assert!(along > 0.7, "angle {angle} scale {scale:?}: {s:?} vs {d:?}");
                assert_eq!(s[3], d[3], "angle {angle} scale {scale:?}: handedness");
                assert!(((s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt() - 1.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn normal_map_reconstructs_z_and_applies_tangent_strength() {
        assert_eq!(unpack_normal(191, 191, 0.0), [128, 128, 255, 255]);
        assert_eq!(unpack_normal(191, 191, 1.0), [191, 64, 218, 255]);
    }

    #[test]
    fn packs_orm_and_interpolates_roughness_toward_the_selected_endpoint() {
        for (shift, roughness) in [(-1.0, 0), (-0.5, 50), (0.0, 100), (0.5, 178), (1.0, 255)] {
            let mut pixel = [100, 190, 75, 9];
            repack_rmao(&mut pixel, shift);
            assert_eq!(pixel, [75, roughness, 190, 255]);
        }
    }
}

#[derive(Default)]
struct MaterialImages<'a> {
    external_dir: Option<&'a Path>,
    by_path: BTreeMap<String, Option<usize>>,
    images: Vec<Value>,
    textures: Vec<Value>,
}

impl MaterialImages<'_> {
    fn add(&mut self, path: &str, png: impl FnOnce() -> Option<Vec<u8>>, bin: &mut Vec<u8>, views: &mut Vec<Value>) -> Result<Option<usize>> {
        if let Some(index) = self.by_path.get(path) { return Ok(*index) }
        let Some(bytes) = png() else {
            self.by_path.insert(path.to_owned(), None);
            return Ok(None);
        };
        let image = if let Some(dir) = self.external_dir {
            // Asset names are game paths, often with shader parameters appended. Use
            // a short readable filename plus a content hash for material variants.
            let source = path.split_whitespace().next().unwrap_or(path).rsplit('/').next().unwrap_or(path);
            let label: String = source.split('.').next().unwrap_or(source).chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).take(44).collect();
            let name = format!("{}-{}.png", label, &blake3::hash(&bytes).to_hex()[..24]);
            let file = dir.join(&name);
            if !file.exists() { std::fs::write(file, bytes)? }
            json!({"uri":format!("textures/{name}"), "mimeType":"image/png", "name":path})
        } else {
            align4(bin);
            let start = bin.len();
            bin.extend_from_slice(&bytes);
            let view = views.len();
            views.push(json!({"buffer":0, "byteOffset":start, "byteLength":bytes.len()}));
            json!({"bufferView":view, "mimeType":"image/png", "name":path})
        };
        let index = self.images.len();
        self.images.push(image);
        self.textures.push(json!({"source":index, "sampler":0}));
        self.by_path.insert(path.to_owned(), Some(index));
        Ok(Some(index))
    }
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `t` without its component along unit `n`, normalised; any perpendicular if degenerate.
fn orthonormal(t: [f32; 3], n: [f32; 3]) -> [f32; 3] {
    let d = dot3(t, n);
    let v = [t[0] - n[0] * d, t[1] - n[1] * d, t[2] - n[2] * d];
    let l = dot3(v, v).sqrt();
    if l > 1e-6 {
        return v.map(|c| c / l);
    }
    let axis = if n[0].abs() < 0.9 { [1., 0., 0.] } else { [0., 1., 0.] };
    let v = cross3(n, axis);
    let l = dot3(v, v).sqrt().max(1e-12);
    v.map(|c| c / l)
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let l = dot3(v, v).sqrt();
    if l > 1e-12 { v.map(|c| c / l) } else { [0., 1., 0.] }
}

/// glTF tangents (unit xyz, w = ±1, bitangent = w · normal × tangent) for the
/// final UVs. glTF normal maps store +Y as image up, toward decreasing v, so the
/// bitangent runs along −dP/dv: the same frame Bevy's and Blender's MikkTSpace give. Uses the game's stored frame when the mesh has one for this UV
/// set, otherwise derives one from the UV gradients.
fn gltf_tangents(mesh: &crate::assets::MeshAsset, game: &[[f32; 4]], final_uvs: &[[f32; 2]], angle: f32, scale: [f32; 2]) -> Vec<[f32; 4]> {
    let count = mesh.positions.len();
    let normals: Vec<[f32; 3]> = (0..count)
        .map(|i| unit(gltf_car_space(mesh.normals.get(i).copied().unwrap_or([0., 1., 0.]))))
        .collect();
    if game.len() == count {
        let (sin, cos) = angle.sin_cos();
        let su = if scale[0] < 0.0 { -1.0 } else { 1.0 };
        let sw = su * if scale[1] < 0.0 { -1.0 } else { 1.0 };
        return game
            .iter()
            .zip(&mesh.normals)
            .zip(&normals)
            .map(|((&[x, y, z, w], &n), &gn)| {
                // Game space: dP/du' = (cos · T − sin · B) / scale_u, with B = w · N × T.
                let t = unit([x, y, z]);
                let b = cross3(unit(n), t).map(|c| c * w);
                let t = [0, 1, 2].map(|k| (cos * t[k] - sin * b[k]) * su);
                // Reflecting X into glTF space reverses the frame's handedness, and
                // the bitangent points to −v: the two sign changes cancel.
                let [tx, ty, tz] = orthonormal(gltf_car_space(t), gn);
                [tx, ty, tz, w * sw]
            })
            .collect();
    }
    // No stored frame: accumulate UV gradients per vertex in glTF space.
    let positions: Vec<[f32; 3]> = mesh.positions.iter().map(|&p| gltf_car_space(p)).collect();
    let mut du = vec![[0f32; 3]; count];
    let mut dv = vec![[0f32; 3]; count];
    for tri in mesh.indices.chunks_exact(3) {
        let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        if a.max(b).max(c) >= count || a.max(b).max(c) >= final_uvs.len() {
            continue;
        }
        let e1 = [0, 1, 2].map(|k| positions[b][k] - positions[a][k]);
        let e2 = [0, 1, 2].map(|k| positions[c][k] - positions[a][k]);
        let (du1, dv1) = (final_uvs[b][0] - final_uvs[a][0], final_uvs[b][1] - final_uvs[a][1]);
        let (du2, dv2) = (final_uvs[c][0] - final_uvs[a][0], final_uvs[c][1] - final_uvs[a][1]);
        let det = du1 * dv2 - du2 * dv1;
        if det.abs() < 1e-12 {
            continue;
        }
        let r = 1.0 / det;
        for v in [a, b, c] {
            for k in 0..3 {
                du[v][k] += (e1[k] * dv2 - e2[k] * dv1) * r;
                dv[v][k] += (e2[k] * du1 - e1[k] * du2) * r;
            }
        }
    }
    (0..count)
        .map(|i| {
            let [tx, ty, tz] = orthonormal(du[i], normals[i]);
            let w = if dot3(cross3(normals[i], [tx, ty, tz]), dv[i]) < 0.0 { 1.0 } else { -1.0 };
            [tx, ty, tz, w]
        })
        .collect()
}

fn write_uvs(uvs: impl Iterator<Item = [f32; 2]>, bin: &mut Vec<u8>, views: &mut Vec<Value>, accessors: &mut Vec<Value>) -> usize {
    align4(bin);
    let start = bin.len();
    for [u, v] in uvs {
        bin.extend_from_slice(&u.to_le_bytes());
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let length = bin.len() - start;
    let view = views.len();
    views.push(json!({"buffer":0, "byteOffset":start, "byteLength":length, "target":34962}));
    let acc = accessors.len();
    accessors.push(json!({"bufferView":view, "componentType":5126, "count":length / 8, "type":"VEC2"}));
    acc
}

/// Find the AO texture belonging to a mesh (e.g. `bumperF_a_LOD0` -> `bumperF_a_AO...`).
fn find_ao<'a>(
    assets: &'a CarAssets,
    mesh: &crate::assets::MeshAsset,
) -> Option<&'a crate::texture::TextureAsset> {
    let textures = &assets.textures;
    if let Some(model) = assets.scene_models.iter().find(|m| m.source.eq_ignore_ascii_case(&mesh.source)) {
        let [path] = model.ao_maps.as_slice() else { return None };
        return textures.iter().find(|t| t.source.eq_ignore_ascii_case(path));
    }
    let mesh_name = mesh.name.as_str();
    // Mesh names end in a LOD suffix such as `_LOD0` / `_LODS0`.
    let lower = mesh_name.to_ascii_lowercase();
    let base = match lower.rfind("_lod") {
        Some(pos) => &mesh_name[..pos],
        None => mesh_name,
    };
    let prefix = format!("{base}_AO");
    textures
        .iter()
        .filter(|t| t.file_stem().starts_with(&prefix))
        .min_by_key(|t| t.file_stem().len())
}

/// Export the car to a GLB file.
pub fn export_glb(assets: &CarAssets, opts: &ExportOptions, out: &Path) -> Result<ExportStats> {
    export_model(assets, opts, out, None)
}

/// Write a model with a sibling binary buffer and editable PNGs shared by its LODs.
pub(crate) fn export_editable(assets: &CarAssets, opts: &ExportOptions, dir: &Path, name: &str) -> Result<ExportStats> {
    let textures = dir.join("textures");
    std::fs::create_dir_all(&textures)?;
    export_model(assets, opts, &dir.join(format!("{name}.gltf")), Some(&textures))
}

fn export_model(assets: &CarAssets, opts: &ExportOptions, out: &Path, external_dir: Option<&Path>) -> Result<ExportStats> {
    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views: Vec<Value> = Vec::new();
    let mut accessors: Vec<Value> = Vec::new();
    let mut meshes_json: Vec<Value> = Vec::new();
    let mut nodes: Vec<Value> = Vec::new();
    let mut materials: Vec<Value> = Vec::new();
    let mut material_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut images = MaterialImages { external_dir, ..Default::default() };
    let mut library = crate::surface::SurfaceLibrary::new(assets);
    let mut extensions = std::collections::BTreeSet::new();
    let mut stats = ExportStats::default();

    // Optionally write every decoded texture as PNG.
    if let Some(dir) = &opts.textures_dir {
        for t in &assets.textures {
            let rel = t.source.trim_end_matches(".swatchbin");
            crate::texture::write_png(t, &dir.join(format!("{rel}.png")))?;
        }
    }

    let mut gmin = [f32::INFINITY; 3];
    let mut gmax = [f32::NEG_INFINITY; 3];
    let mut gany = false;

    let selected = select(assets, opts).0;
    let opening = assets.panel_rig.opening(&selected);
    for mesh in selected {
        if mesh.positions.is_empty() || mesh.indices.is_empty() {
            continue;
        }

        // POSITION and bounds in the same right-handed frame.
        let pos_start = bin.len();
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for &source_position in &mesh.positions {
            let p = gltf_car_space(source_position);
            for a in 0..3 {
                bin.extend_from_slice(&p[a].to_le_bytes());
                min[a] = min[a].min(p[a]);
                max[a] = max[a].max(p[a]);
                gmin[a] = gmin[a].min(p[a]);
                gmax[a] = gmax[a].max(p[a]);
            }
            gany = true;
        }
        let pos_len = bin.len() - pos_start;
        if mesh.source.split('/').any(|s| s.eq_ignore_ascii_case("tires")) {
            stats.tire_contact_y = Some(stats.tire_contact_y.map_or(min[1], |y| y.min(min[1])));
        }
        let pos_view = buffer_views.len();
        buffer_views.push(json!({"buffer":0,"byteOffset":pos_start,"byteLength":pos_len,"target":34962}));
        let pos_acc = accessors.len();
        accessors.push(json!({
            "bufferView":pos_view,"componentType":5126,"count":mesh.positions.len(),
            "type":"VEC3","min":min,"max":max
        }));

        // NORMAL
        align4(&mut bin);
        let n_start = bin.len();
        for &n in &mesh.normals {
            for c in gltf_car_space(n) {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let n_view = buffer_views.len();
        buffer_views.push(json!({"buffer":0,"byteOffset":n_start,"byteLength":bin.len()-n_start,"target":34962}));
        let n_acc = accessors.len();
        accessors.push(json!({"bufferView":n_view,"componentType":5126,"count":mesh.normals.len(),"type":"VEC3"}));

        let mat_name = mesh.material.as_deref().unwrap_or("default");
        let surface = library.resolve(&mesh.source, mat_name, mesh.bone.as_deref());
        let set = if surface.as_ref().is_some_and(|s| s.uv_set == 1) { &mesh.uvs1 } else { &mesh.uvs };
        let mut uvs = mesh.uvs.as_slice();
        let mut scale = [1.0, 1.0];
        let mut angle = 0.0;
        let mut base_texture = None;
        let mut normal_texture = None;
        let mut rmao_texture = None;
        if let Some(surface) = &surface {
            if set.len() == mesh.positions.len() {
                if let Some(path) = &surface.normal {
                    if surface.normal_intensity > 0.0 {
                        let key = format!("{path} (normal x{})", surface.normal_intensity);
                        normal_texture = images.add(&key, || normal_png(&mut library, path, surface.normal_intensity),
                            &mut bin, &mut buffer_views)?;
                    }
                }
                if let Some(path) = &surface.rmao {
                    let key = format!("{path} (ORM shift {})", surface.roughness_shift);
                    rmao_texture = images.add(&key, || {
                        let mut orm = library.texture(path)?.into_owned();
                        for p in orm.rgba.chunks_exact_mut(4) {
                            repack_rmao(p, surface.roughness_shift);
                        }
                        encode_png(&orm, false)
                    }, &mut bin, &mut buffer_views)?;
                }
                if let Some(path) = &surface.texture {
                    let mut key = path.clone();
                    if surface.shader == "car_lens" { key.push_str(" (lens red channel)"); }
                    if let Some(mask) = &surface.alpha_mask { key.push_str(&format!(" + {mask}")); }
                    if surface.override_rgb { key.push_str(" (alpha only)"); }
                    if let Some(colors) = surface.weave_colors { key.push_str(&format!(" (weave {colors:?})")); }
                    base_texture = images.add(&key, || surface_png(&mut library, path, surface), &mut bin, &mut buffer_views)?;
                }
                if base_texture.is_some() || normal_texture.is_some() || rmao_texture.is_some() {
                    uvs = set;
                    angle = surface.rotation;
                    scale = if base_texture.is_some() {
                        surface.scale
                    } else if normal_texture.is_some() {
                        surface.normal_scale.unwrap_or(surface.scale)
                    } else {
                        surface.rmao_scale
                    };
                }
            }
        }
        let (sin, cos) = angle.sin_cos();
        let transformed_uvs = |scale: [f32;2]| uvs.iter().map(move |[u,v]| [(u*cos-v*sin)*scale[0], (u*sin+v*cos)*scale[1]]);
        let u_acc = write_uvs(transformed_uvs(scale), &mut bin, &mut buffer_views, &mut accessors);
        let mut attrs = json!({"POSITION":pos_acc, "NORMAL":n_acc, "TEXCOORD_0":u_acc});
        let exterior = mesh.source.split('/').any(|p| p.eq_ignore_ascii_case("exterior"));
        let lamp = surface.as_ref().and_then(|s| s.lamp.as_ref()).filter(|_| exterior);
        let mut emissive_texture = None;
        if let Some(emitter) = lamp {
            if let Some((coords, domain)) = emitter.coordinates(&mesh.uvs) {
                let key = emitter.image_key(domain);
                emissive_texture = images.add(&key, || emitter.bake(&mut library, domain), &mut bin, &mut buffer_views)?;
                if emissive_texture.is_some() {
                    attrs["TEXCOORD_1"] = json!(write_uvs(coords.into_iter(), &mut bin, &mut buffer_views, &mut accessors));
                }
            }
        }
        let mut ao_texture = None;
        if opts.embed_ao && emissive_texture.is_none() && mesh.ao_uvs.len() == mesh.positions.len() {
            if let Some(t) = find_ao(assets, mesh) {
                ao_texture = images.add(&t.source, || encode_png(t, false), &mut bin, &mut buffer_views)?;
                if ao_texture.is_some() {
                    attrs["TEXCOORD_1"] = json!(write_uvs(mesh.ao_uvs.iter().copied(), &mut bin, &mut buffer_views, &mut accessors));
                }
            }
        }

        // Per-texture UVs. Reuse coordinates when the shader slots share a
        // transform; retain slot overrides on draws where their scales differ.
        let mut uv_scales = vec![(scale, 0usize)];
        let mut channel = |map_scale: [f32; 2]| {
            if let Some((_, n)) = uv_scales.iter().find(|(s, _)| *s == map_scale) { return *n }
            let n = (1..).find(|n| attrs.get(format!("TEXCOORD_{n}")).is_none()).unwrap();
            let acc = write_uvs(transformed_uvs(map_scale), &mut bin, &mut buffer_views, &mut accessors);
            attrs[format!("TEXCOORD_{n}")] = json!(acc);
            uv_scales.push((map_scale, n));
            n
        };
        let normal_info = normal_texture.zip(surface.as_ref()).map(|(index, s)| {
            json!({"index":index, "texCoord":channel(s.normal_scale.unwrap_or(s.scale))})
        });
        let orm_info = rmao_texture.zip(surface.as_ref()).map(|(index, s)| {
            json!({"index":index, "texCoord":channel(s.rmao_scale)})
        });
        // TANGENT for normal-mapped draws: the game's own frame for the normal
        // map's UV set, carried through the material's UV rotation and scale.
        if let (Some(_), Some(s)) = (normal_texture, surface.as_ref()) {
            let map_scale = s.normal_scale.unwrap_or(s.scale);
            let final_uvs: Vec<[f32; 2]> = transformed_uvs(map_scale).collect();
            let game = &mesh.tangents[usize::from(s.uv_set == 1)];
            let tangents = gltf_tangents(mesh, game, &final_uvs, angle, map_scale);
            align4(&mut bin);
            let t_start = bin.len();
            for t in &tangents {
                for c in t {
                    bin.extend_from_slice(&c.to_le_bytes());
                }
            }
            let t_view = buffer_views.len();
            buffer_views.push(json!({"buffer":0,"byteOffset":t_start,"byteLength":bin.len()-t_start,"target":34962}));
            attrs["TANGENT"] = json!(accessors.len());
            accessors.push(json!({"bufferView":t_view,"componentType":5126,"count":tangents.len(),"type":"VEC4"}));
        }

        // INDICES
        align4(&mut bin);
        let i_start = bin.len();
        let triangles = mesh.indices.chunks_exact(3);
        if !triangles.remainder().is_empty() {
            return Err(crate::Error::Other(format!("incomplete triangle in {}: {}", mesh.source, mesh.name)));
        }
        for tri in triangles {
            // Reflecting X reverses geometric winding. The source triangles
            // agree with their authored normals, so restore that relationship.
            for i in [tri[0], tri[2], tri[1]] {
                bin.extend_from_slice(&i.to_le_bytes());
            }
        }
        let i_view = buffer_views.len();
        buffer_views.push(json!({"buffer":0,"byteOffset":i_start,"byteLength":bin.len()-i_start,"target":34963}));
        let i_acc = accessors.len();
        accessors.push(json!({"bufferView":i_view,"componentType":5125,"count":mesh.indices.len(),"type":"SCALAR"}));

        let source_lower = mesh.source.to_ascii_lowercase();
        let lamp_optic = source_lower.split('/').any(|p| matches!(p, "primarylights" | "secondarylights"))
            && surface.as_ref().is_some_and(|s| matches!(s.shader.as_str(), "car_glass" | "car_glass_detailed"));
        let mut look = if source_lower.contains("/tires/") && !source_lower.starts_with("generated/") {
            material_look("rubber")
        } else if source_lower.contains("/wheels/") && !mat_name.to_ascii_lowercase().contains("rubber") {
            material_look("rim")
        } else {
            material_look(mat_name)
        };
        // A placeholder lamp name cannot establish a trigger (including a
        // reverse or indicator bulb). Exterior emission is bound below.
        if exterior { look.emissive = None; }
        if let Some(surface) = &surface {
            // Running lights and gauge emission depend on game-side triggers.
            if !surface.shader.is_empty() { look.emissive = None; }
            if surface.shader == "car_blackhole" { look = material_look("black"); }
            if surface.shader == "car_mirror" { look = material_look("mirror"); }
            if lamp_optic || surface.shader.starts_with("car_glass") || surface.shader.starts_with("car_window") {
                look = material_look("glass");
            }
            if let Some(color) = surface.base {
                if surface.texture.is_none() || base_texture.is_some() {
                    for (dst, src) in look.base[..3].iter_mut().zip(color) { *dst = src.clamp(0.0, 1.0); }
                }
            }
            if surface.weave_colors.is_some() && base_texture.is_some() { look.base = [1.0; 4]; }
            if let Some(value) = surface.metallic { look.metallic = value.clamp(0.0, 1.0); }
            if let Some(value) = surface.roughness { look.roughness = value.clamp(0.0, 1.0); }
            if orm_info.is_some() {
                look.metallic = 1.0;
                look.roughness = 1.0;
            }
            if let Some(a) = surface.opacity { look.base[3] = a.clamp(0.0, 1.0); }
            if surface.shader == "car_window" || lamp_optic {
                // GlassColor filters the light behind a continuous pane. A
                // diffuse alpha-blended layer scatters light over the cabin.
                look.base[3] = 1.0;
            }
        }
        let mut material = material_json(mat_name, &look, ao_texture);
        if let Some(emitter) = lamp {
            material["extras"]["lampChannels"] = json!(emitter.channels);
            material["emissiveFactor"] = json!([0.0, 0.0, 0.0]);
            if let Some(index) = emissive_texture {
                material["emissiveTexture"] = json!({"index":index, "texCoord":1});
            }
        }
        if let Some(index) = base_texture {
            material["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index":index});
        }
        if let Some(info) = normal_info { material["normalTexture"] = info; }
        if let Some(info) = orm_info {
            if opts.embed_ao && ao_texture.is_none() { material["occlusionTexture"] = info.clone(); }
            material["pbrMetallicRoughness"]["metallicRoughnessTexture"] = info;
        }
        if let Some(surface) = &surface {
            if let Some(f0) = surface.paint_f0 {
                // glTF's default IOR of 1.5 gives a 0.04 dielectric F0.
                // KHR_materials_specular's unbounded color factor scales that F0.
                material["extensions"]["KHR_materials_specular"] = json!({
                    "specularColorFactor": f0.map(|value| value / 0.04)
                });
                material["extras"]["paintF0"] = json!(f0);
                extensions.insert("KHR_materials_specular");
            }
            if let Some([coverage, roughness]) = surface.coat {
                if coverage > 0.0 {
                    material["extensions"]["KHR_materials_clearcoat"] = json!({
                        "clearcoatFactor":coverage.clamp(0.0,1.0),
                        "clearcoatRoughnessFactor":roughness.clamp(0.0,1.0)
                    });
                    extensions.insert("KHR_materials_clearcoat");
                }
            }
            if !surface.shader.is_empty() { material["extras"]["forzaShader"] = json!(surface.shader); }
            if surface.shader == "car_window" || lamp_optic {
                let transmission = if lamp_optic { 1.0 - surface.opacity.unwrap_or(0.0).clamp(0.0,1.0) } else { 1.0 };
                material["extensions"]["KHR_materials_transmission"] = json!({"transmissionFactor": transmission});
                extensions.insert("KHR_materials_transmission");
            }
            if surface.mask_enabled && base_texture.is_some() {
                material["alphaMode"] = json!("MASK");
            }
        }
        // Identically named MatI records in different models may have different overrides.
        let mat_idx = *material_index.entry(material.to_string()).or_insert_with(|| {
            let idx = materials.len();
            materials.push(material);
            idx
        });

        let mesh_idx = meshes_json.len();
        meshes_json.push(json!({
            "name": mesh.name,
            "primitives": [{
                "attributes": attrs,
                "indices": i_acc,
                "material": mat_idx,
                "mode": 4
            }]
        }));
        // Bone pivots and panel hinges are both expressed in glTF car space.
        let panel_hinge = assets.panel_rig.hinge(mesh, &opening);
        let mut part_bone = mesh.bone.clone();
        let mut part_pivot = mesh.bone_pivot.map(gltf_car_space);
        let on_root = part_bone.as_deref().map(|b| b == "<root>").unwrap_or(true);
        if let Some(hinge) = panel_hinge.filter(|_| on_root || part_bone.as_deref().is_some_and(|b| b.eq_ignore_ascii_case("root"))) {
            part_bone = Some(if hinge.part == crate::panels::Panel::Hood { "boneHood" } else { "boneTrunk" }.into());
            part_pivot = Some(hinge.pivot);
        } else if on_root {
            let l = mesh.name.to_ascii_lowercase();
            let cat = if l.contains("door") && l.contains("lf") {
                Some("meshDoorLF")
            } else if l.contains("door") && l.contains("rf") {
                Some("meshDoorRF")
            } else {
                None
            };
            if let Some(cat) = cat {
                part_bone = Some(cat.to_string());
                part_pivot = Some([
                    (min[0] + max[0]) * 0.5,
                    (min[1] + max[1]) * 0.5,
                    (min[2] + max[2]) * 0.5,
                ]);
            }
        }

        let wheel_radius = part_bone.as_deref()
            .and_then(|bone| bone.strip_prefix("wheel").or_else(|| bone.strip_prefix("caliper")))
            .and_then(|corner| assets.wheel_radii.get(corner));

        nodes.push(json!({
            "name": mesh.name,
            "mesh": mesh_idx,
            "extras": {
                "source": mesh.source,
                "bone": part_bone,
                "bonePivot": part_pivot,
                "wheelRadius": wheel_radius,
                "lod": mesh.lod,
                "lodMask": mesh.lod_mask,
                "bucketFlags": mesh.bucket_flags,
                "bucketOrder": mesh.bucket_order
            }
        }));
        if let Some(hinge) = panel_hinge {
            nodes.last_mut().unwrap()["extras"]["panelHinge"] = json!(hinge);
        }

        stats.meshes += 1;
        stats.triangles += mesh.triangle_count();
        stats.vertices += mesh.positions.len();
    }

    align4(&mut bin);
    let root = nodes.len();
    nodes.push(json!({
        "name": assets.car,
        "children": (0..root).collect::<Vec<_>>()
    }));

    stats.materials = materials.len();
    stats.bytes = bin.len();
    stats.bbox = gany.then_some((gmin, gmax));

    let mut gltf = json!({
        "asset": { "version": "2.0", "generator": "fh6-car-extractor" },
        "scene": 0,
        "scenes": [{ "nodes": [root] }],
        "nodes": nodes,
        "meshes": meshes_json,
        "materials": materials,
        "images": images.images,
        "textures": images.textures,
        "samplers": [{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }],
        "accessors": accessors,
        "bufferViews": buffer_views,
        "buffers": [{ "byteLength": bin.len() }]
    });

    if !extensions.is_empty() {
        gltf["extensionsUsed"] = json!(extensions);
    }
    if external_dir.is_some() {
        let buffer = out.with_extension("bin");
        gltf["buffers"][0]["uri"] = json!(buffer.file_name().unwrap().to_string_lossy());
        std::fs::write(buffer, bin)?;
        std::fs::write(out, serde_json::to_vec(&gltf)?)?;
    } else {
        write_glb(out, &gltf, &bin)?;
    }
    stats.dependencies = library.dependencies;
    Ok(stats)
}

/// Write a GLB container (12-byte header + JSON chunk + BIN chunk).
fn write_glb(path: &Path, gltf: &Value, bin: &[u8]) -> Result<()> {
    let mut json_bytes = serde_json::to_vec(gltf)?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let mut bin_bytes = bin.to_vec();
    while bin_bytes.len() % 4 != 0 {
        bin_bytes.push(0);
    }

    let total = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&0x4654_6C67u32.to_le_bytes()); // "glTF"
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes()); // "JSON"
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes()); // "BIN\0"
    out.extend_from_slice(&bin_bytes);

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, out)?;
    Ok(())
}
