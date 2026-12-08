//! Material instance, parent material and shader default resolution for car surfaces.

use crate::assets::CarAssets;
use crate::texture::{TextureAsset, decode_swatch};
use forzatech_formats::material::{Instance, Material, Parameters, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zip::ZipArchive;

const MATERIALS: &str = "game:/media/cars/_library/materials/";
const TEXTURES: &str = "game:/media/cars/_library/textures/";
const MEDIA_TEXTURES: &str = "game:/media/_library/textures/";

fn game_path(s: &str) -> String {
    s.replace('\\', "/").to_ascii_lowercase()
}

// Shader PARM identifiers (distinct from the CRC of the display name).
const BASE_COLOR_ALPHA: u32 = 0x85e937a9;
const TINT: u32 = 0x53a946b6;
const TINT_MULTIPLIER: u32 = 0x6b242133;
const CHOICE_CH1: u32 = 0x402b8ed0;
const U_TILING: u32 = 0x19a7d8f1;
const V_TILING: u32 = 0x4a3d8375;
const UV_ORIENTATION: u32 = 0x8b7343ab;
const OVERRIDE_TILING: u32 = 0xb8e61e16;
const BASE_TILING: u32 = 0xb99646e7;
const COATED_BASE_TILING: u32 = 0x1144d400;
const PAINT_COLOR: u32 = 0xc0cb2820;
const GLASS_COLOR: u32 = 0x1925d9bf;
const OPACITY: u32 = 0x07c3f168;
const REFLECTOR_COLOR: u32 = 0x1f0bba20;
const LENS_BASE: u32 = 0x2b52092f;
const BACK_NORMAL: u32 = 0x8811ecc1;
const BACK_NORMAL_INTENSITY: u32 = 0x84949bfa;
const ALPHA: u32 = 0x698ca64f;
const ALPHA_TRANSPARENCY: u32 = 0x5d3e6f2d;
const ALPHA_TILING: u32 = 0x4ccd7f85;
const OVERRIDE_ALPHA_TILING: u32 = 0x090abf6b;
const LABEL_COLOR: u32 = 0x44b87fb1;
const OVERRIDE_LABEL_COLOR: u32 = 0x71134963;
const TYRE_COLOR: u32 = 0xe795999c;
const LEGACY_TYRE: u32 = 0xda0d7dc4;
const LEGACY_NORMAL: u32 = 0x18ea8ff0;
const UNIQUE_NORMAL: u32 = 0x1585b73b;
const TYRE_TILING: u32 = 0x25f1cd0c;
const INTERIOR_DIFFUSE_METALNESS: u32 = 0x8b177d88;
const ROUGH_METAL_AO: u32 = 0x8d9c56ef;
const ROUGHNESS_SHIFT: u32 = 0x4e282123;
const NORMAL: u32 = 0xf9e8078d;
const NORMAL_INTENSITY: u32 = 0xcd6b029b;
const OVERRIDE_NORMAL_TILING: u32 = 0x1b003865;
const NORMAL_TILING: u32 = 0xf383eb56;
const OVERRIDE_RMAO_TILING: u32 = 0xecceb8f9;
const RMAO_TILING: u32 = 0x8bab96b3;
const FLAKE_COVERAGE: u32 = 0x604ba06b;
const FLAKE_ROUGHNESS: u32 = 0x4e547d2c;
const FLAKE_COLOR: u32 = 0x38b56360;
const COAT_COVERAGE: u32 = 0x22cb725e;
const COAT_ROUGHNESS: u32 = 0x18a539dd;
const COAT_MASK: u32 = 0xd3860355;
const ROUGHNESS: u32 = 0xa05f6e3f;
const METALNESS: u32 = 0xdf91836e;
const WEAVE_COLOR_A: u32 = 0xb0338a61;
const WEAVE_COLOR_B: u32 = 0x29d1ec60;
const WEAVE_NORMAL: u32 = 0xec13ff23;
const WEAVE_INTENSITY: u32 = 0x4d033db0;
const WEAVE_MASK: u32 = 0xbaa9faa5;

#[derive(Clone, Debug)]
pub(crate) enum Param {
    Number(f32),
    Color([f32; 4]),
    Pair([f32; 2]),
    Texture(String),
}
pub(crate) type Params = BTreeMap<u32, Param>;

fn params(raw: &Parameters) -> Params {
    raw.list
        .iter()
        .filter_map(|p| {
            let value = match (p.hash, p.value) {
                (
                    BASE_COLOR_ALPHA | LENS_BASE | BACK_NORMAL
                    | ALPHA
                    | LEGACY_NORMAL
                    | UNIQUE_NORMAL
                    | INTERIOR_DIFFUSE_METALNESS | ROUGH_METAL_AO | NORMAL | WEAVE_NORMAL | WEAVE_MASK,
                    Value::Texture { path, .. },
                ) => Param::Texture(game_path(path)),
                (
                    TINT | PAINT_COLOR | GLASS_COLOR | REFLECTOR_COLOR | LABEL_COLOR | TYRE_COLOR
                    | WEAVE_COLOR_A | WEAVE_COLOR_B | FLAKE_COLOR,
                    Value::Colour(c),
                ) if c.iter().all(|v| v.is_finite()) => Param::Color(c),
                (
                    TINT_MULTIPLIER | U_TILING | V_TILING | UV_ORIENTATION | OPACITY | BACK_NORMAL_INTENSITY
                    | ROUGHNESS_SHIFT | NORMAL_INTENSITY | FLAKE_COVERAGE | FLAKE_ROUGHNESS | COAT_COVERAGE
                    | COAT_ROUGHNESS | COAT_MASK | ROUGHNESS | METALNESS | WEAVE_INTENSITY,
                    Value::Float(x),
                ) if x.is_finite() => Param::Number(x),
                (
                    CHOICE_CH1
                    | OVERRIDE_TILING
                    | ALPHA_TRANSPARENCY
                    | OVERRIDE_ALPHA_TILING
                    | OVERRIDE_LABEL_COLOR
                    | LEGACY_TYRE | OVERRIDE_RMAO_TILING | OVERRIDE_NORMAL_TILING,
                    Value::Bool(x),
                ) => Param::Number(x as f32),
                (
                    BASE_TILING | COATED_BASE_TILING | ALPHA_TILING | TYRE_TILING | NORMAL_TILING | RMAO_TILING,
                    Value::Vector2(uv),
                ) if uv.iter().all(|x| x.is_finite()) => Param::Pair(uv),
                _ => crate::lamp::parameter(p.hash, p.value)?,
            };
            Some((p.hash, value))
        })
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Surfaces {
    instances: BTreeMap<String, BTreeMap<String, (String, Params)>>,
    pub(crate) palette: BTreeMap<u64, String>,
    pub(crate) local_materials: BTreeMap<String, std::path::PathBuf>,
}

impl Surfaces {
    pub(crate) fn record(
        &mut self,
        source: &str,
        model: &forzatech_formats::modelbin::Model,
        warnings: &mut Vec<String>,
    ) {
        let materials = self.instances.entry(source.to_owned()).or_default();
        for material in &model.materials {
            let Some(bundle) = &material.instance else {
                continue;
            };
            match Instance::from_bundle(bundle) {
                Ok(i) => {
                    materials.insert(
                        material.name.clone(),
                        (game_path(i.parent), params(&i.parameters)),
                    );
                }
                Err(e) => warnings.push(format!("{source} material {}: {e}", material.name)),
            }
        }
    }
}

/// Material assignments in the first manufacturer color preset.
pub(crate) fn first_palette(car_dir: &Path) -> Option<BTreeMap<u64, String>> {
    let bytes = std::fs::read(car_dir.join("ManufacturerColors.bin")).ok()?;
    let bundle = forzatech_formats::bundle::Bundle::parse(&bytes).ok()?;
    let record = bundle
        .tagged(forzatech_formats::bundle::Tag::new(b"MNCL"))
        .next()?;
    if (record.version.major, record.version.minor) != (2, 0) {
        return None;
    }
    palette_entries(record.data)
}

fn palette_entries(b: &[u8]) -> Option<BTreeMap<u64, String>> {
    if *b.first()? == 0 {
        return None;
    }
    let mut rest = b.get(2..)?;
    let mut palette = BTreeMap::new();
    for _ in 0..*b.get(1)? {
        let (size, records) = rest.split_at_checked(4)?;
        rest = records;
        let mut zones = Vec::new();
        for _ in 0..u32::from_le_bytes(size.try_into().ok()?) {
            zones.push(zone_id(read_string(&mut rest)?));
        }
        rest = rest.get(12..)?; // RGB palette chip preceding the material
        let material = game_path(read_string(&mut rest)?);
        for zone in zones { palette.insert(zone, material.clone()); }
    }
    Some(palette)
}

fn zone_id(name: &str) -> u64 {
    name.bytes().fold(0xcbf29ce484222325, |hash, c| (hash ^ u64::from(c)).wrapping_mul(0x100000001b3))
}

fn read_string<'a>(rest: &mut &'a [u8]) -> Option<&'a str> {
    let mut len = 0u32;
    for shift in (0..32).step_by(7) {
        let (&b, tail) = rest.split_first()?;
        *rest = tail;
        if shift == 28 && b > 15 {
            return None;
        }
        len |= u32::from(b & 0x7f) << shift;
        if b < 128 {
            let (s, tail) = rest.split_at_checked(len as usize)?;
            *rest = tail;
            return std::str::from_utf8(s).ok();
        }
    }
    None
}

fn archive(path: &Path) -> Option<ZipArchive<File>> {
    ZipArchive::new(File::open(path).ok()?).ok()
}

fn member(zip: &mut ZipArchive<File>, name: &str) -> Option<Vec<u8>> {
    let mut file = zip.by_name(name).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[derive(Clone, Debug)]
pub(crate) struct Surface {
    pub lamp: Option<crate::lamp::Emitter>,
    pub shader: String,
    pub base: Option<[f32; 4]>,
    pub texture: Option<String>,
    pub normal: Option<String>,
    pub alpha_mask: Option<String>,
    pub mask_enabled: bool,
    pub override_rgb: bool,
    pub uv_set: usize,
    pub scale: [f32; 2],
    pub rotation: f32,
    pub opacity: Option<f32>,
    pub normal_intensity: f32,
    pub normal_scale: Option<[f32; 2]>,
    pub rmao: Option<String>,
    pub rmao_scale: [f32; 2],
    pub roughness_shift: f32,
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
    pub coat: Option<[f32; 2]>,
    pub paint_f0: Option<[f32; 3]>,
    pub weave_colors: Option<[[f32; 4]; 2]>,
}

impl Surface {
    fn from_params(shader: String, p: &Params) -> Self {
        let number = |k, default| match p.get(&k) {
            Some(Param::Number(x)) => *x,
            _ => default,
        };
        let color = |k| match p.get(&k) {
            Some(Param::Color(c)) => Some(*c),
            _ => None,
        };
        let texture = |k| match p.get(&k) {
            Some(Param::Texture(path)) if !path.is_empty() => Some(path.clone()),
            _ => None,
        };
        let tiling = [number(U_TILING, 1.0), number(V_TILING, 1.0)];
        let override_tiling = |switch, key| match p.get(&key) {
            Some(Param::Pair(uv)) if number(switch, 0.) != 0. => *uv,
            _ => tiling,
        };
        let mut result = Self {
            lamp: crate::lamp::Emitter::from_params(p),
            shader,
            base: None,
            texture: None,
            normal: None,
            alpha_mask: None,
            mask_enabled: false,
            override_rgb: false,
            uv_set: 0,
            scale: [1.0; 2],
            rotation: 0.0,
            opacity: None,
            normal_intensity: 1.0,
            normal_scale: None,
            rmao: None,
            rmao_scale: tiling,
            roughness_shift: number(ROUGHNESS_SHIFT, 0.0).clamp(-1.0, 1.0),
            roughness: None,
            metallic: None,
            coat: None,
            paint_f0: None,
            weave_colors: None,
        };
        match result.shader.as_str() {
            "car_interiorlod1" => {
                if let Some(Param::Texture(path)) = p.get(&INTERIOR_DIFFUSE_METALNESS) {
                    result.texture = Some(path.clone());
                    result.base = Some([1.0; 4]);
                }
            }
            "car_tires_pg" => {
                result.base = color(TYRE_COLOR);
                let slot = if number(LEGACY_TYRE, 0.0) != 0.0 {
                    LEGACY_NORMAL
                } else {
                    UNIQUE_NORMAL
                };
                if let Some(Param::Texture(path)) = p.get(&slot) {
                    result.normal = Some(path.clone());
                }
                if let Some(Param::Pair(uv)) = p.get(&TYRE_TILING) {
                    result.scale = *uv;
                }
            }
            "car_automotive_paint" => {
                result.base = color(PAINT_COLOR);
                // In the undamaged, unliveried shader the flakes and paint
                // have independent colors. Its undercoat Fresnel uses
                // F0 = FlakeColor * coverage. Its diffuse uses the remaining paint.
                if let Some(flake) = color(FLAKE_COLOR) {
                    let coverage = number(FLAKE_COVERAGE, 0.0).clamp(0.0, 1.0);
                    result.paint_f0 = Some(std::array::from_fn(|i| (flake[i] * coverage).clamp(0.0, 1.0)));
                    if let Some(base) = &mut result.base {
                        for value in &mut base[..3] { *value *= 1.0 - coverage; }
                    }
                    result.metallic = Some(0.0);
                }
                result.roughness = Some(number(FLAKE_ROUGHNESS, 0.4));
                result.normal = texture(NORMAL);
                result.normal_intensity = number(NORMAL_INTENSITY, 1.0);
                result.coat = Some([number(COAT_COVERAGE, 1.0), number(COAT_ROUGHNESS, 0.0)]);
                // Automotive paint tests BaseColorAlpha.a * Alpha.r on CH1.
                // The factory paint supplies RGB on these cutout livery draws.
                result.mask_enabled = number(ALPHA_TRANSPARENCY, 0.0) != 0.0;
                if result.mask_enabled {
                    result.texture = texture(BASE_COLOR_ALPHA);
                    result.alpha_mask = texture(ALPHA);
                    result.override_rgb = true;
                }
            }
            "car_carbonfiber" => {
                result.base = color(WEAVE_COLOR_A);
                if let (Some(a), Some(b)) = (result.base, color(WEAVE_COLOR_B)) {
                    if a != b {
                        result.weave_colors = Some([a, b]);
                        result.texture = texture(WEAVE_MASK);
                    }
                }
                result.uv_set = 1;
                result.rotation = number(UV_ORIENTATION, 0.0).to_radians();
                result.scale = tiling;
                result.roughness = Some(number(ROUGHNESS, 0.35));
                result.metallic = Some(number(METALNESS, 0.0));
                result.normal = texture(WEAVE_NORMAL);
                result.normal_intensity = number(WEAVE_INTENSITY, 1.0);
                result.coat = Some([number(COAT_COVERAGE, 1.0), number(COAT_ROUGHNESS, 0.0)]);
            }
            "car_reflector" => {
                result.base = color(REFLECTOR_COLOR);
                result.normal = texture(NORMAL);
                result.normal_intensity = number(NORMAL_INTENSITY, 1.);
                result.roughness = Some(number(ROUGHNESS, 0.3));
                result.scale = tiling;
                result.rotation = number(UV_ORIENTATION, 0.).to_radians();
            }
            "car_lens" => {
                // Opaque projector optic. The shader's G-buffer stores
                // 0.332 * BaseColor_A.r in RGB and 0.848 in metalness.
                result.base = Some([0.332, 0.332, 0.332, 1.]);
                result.texture = texture(LENS_BASE);
                result.metallic = Some(0.848);
                result.roughness = Some(0.);
                result.opacity = Some(1.);
            }
            "car_window" | "car_window_limotint" | "car_glass" | "car_glass_detailed" => {
                result.base = color(GLASS_COLOR);
                if result.shader == "car_glass_detailed" {
                    result.normal = texture(BACK_NORMAL);
                    result.normal_intensity = number(BACK_NORMAL_INTENSITY, 1.);
                    result.uv_set = usize::from(number(CHOICE_CH1, 0.) == 0.);
                    result.scale = tiling;
                    if result.uv_set == 1 {
                        result.rotation = number(UV_ORIENTATION, 0.).to_radians();
                    }
                }
                if p.contains_key(&OPACITY) {
                    result.opacity = Some(number(OPACITY, 1.0));
                }
            }
            "car_label"
            | "car_standard"
            | "car_standard_emissive"
            | "car_standard_coated"
            | "car_standard_fabric"
            | "car_metal_colorshift"
            | "" => {
                if result.shader.starts_with("car_standard") || result.shader == "car_metal_colorshift" {
                    result.rmao = texture(ROUGH_METAL_AO);
                    result.normal = texture(NORMAL);
                    result.normal_intensity = number(NORMAL_INTENSITY, 1.0);
                    result.normal_scale = Some(override_tiling(OVERRIDE_NORMAL_TILING, NORMAL_TILING));
                    result.rmao_scale = override_tiling(OVERRIDE_RMAO_TILING, RMAO_TILING);
                    result.uv_set = usize::from(number(CHOICE_CH1, 0.0) == 0.0);
                    result.rotation = number(UV_ORIENTATION, 0.0).to_radians();
                }
                if result.shader == "car_standard_coated" {
                    result.coat = Some([number(COAT_MASK, 1.0), number(COAT_ROUGHNESS, 0.0)]);
                }
                if let Some(Param::Texture(path)) = p.get(&BASE_COLOR_ALPHA) {
                    result.texture = Some(path.clone());
                    let mut tint = color(TINT).unwrap_or([1.0; 4]);
                    for c in &mut tint[..3] {
                        *c *= number(TINT_MULTIPLIER, 1.0);
                    }
                    result.base = Some(tint);
                    if result.shader == "car_label" && number(OVERRIDE_LABEL_COLOR, 0.0) != 0.0 {
                        result.override_rgb = true;
                        result.base = color(LABEL_COLOR);
                    }
                    result.uv_set = usize::from(number(CHOICE_CH1, 0.0) == 0.0);
                    result.scale = [number(U_TILING, 1.0), number(V_TILING, 1.0)];
                    let mut alpha_scale = result.scale;
                    if number(OVERRIDE_ALPHA_TILING, 0.0) != 0.0 {
                        if let Some(Param::Pair(uv)) = p.get(&ALPHA_TILING) {
                            alpha_scale = *uv;
                        }
                    }
                    if number(OVERRIDE_TILING, 0.0) != 0.0 {
                        if let Some(Param::Pair(uv)) =
                            p.get(&BASE_TILING).or_else(|| p.get(&COATED_BASE_TILING))
                        {
                            result.scale = *uv;
                        }
                    }
                    result.rotation = number(UV_ORIENTATION, 0.0).to_radians();
                    result.mask_enabled = number(ALPHA_TRANSPARENCY, 0.0) != 0.0;
                    if result.mask_enabled && result.scale == alpha_scale {
                        if let Some(Param::Texture(path)) = p.get(&ALPHA) {
                            result.alpha_mask = Some(path.clone());
                        }
                    }
                }
            }
            _ => {}
        }
        result
    }
}

pub(crate) struct SurfaceLibrary<'a> {
    assets: &'a CarAssets,
    materials: Option<ZipArchive<File>>,
    textures: Option<ZipArchive<File>>,
    media_textures: Option<ZipArchive<File>>,
    defaults: BTreeMap<String, Params>,
    parents: BTreeMap<String, (String, Params)>,
    local_prefix: String,
    pub dependencies: BTreeSet<(String, String)>,
}

impl<'a> SurfaceLibrary<'a> {
    pub fn new(assets: &'a CarAssets) -> Self {
        let dir = assets.library_dir.as_deref();
        Self {
            assets,
            materials: dir.and_then(|d| archive(&d.join("Materials.zip"))),
            textures: dir.and_then(|d| archive(&d.join("Textures.zip"))),
            media_textures: dir.and_then(|d| d.parent()?.parent()).and_then(|d| archive(&d.join("_library").join("Textures.zip"))),
            defaults: BTreeMap::new(),
            dependencies: BTreeSet::new(),
            parents: BTreeMap::new(),
            local_prefix: format!("game:/media/cars/{}/", assets.car.to_ascii_lowercase()),
        }
    }

    fn parent(&mut self, path: &str) -> Option<(String, Params)> {
        if let Some(p) = self.parents.get(path) {
            return Some(p.clone());
        }
        let bytes = if let Some(name) = path.strip_prefix(MATERIALS) {
            self.dependencies.insert(("Cars/_library/Materials.zip".into(), name.into()));
            member(self.materials.as_mut()?, name)?
        } else {
            std::fs::read(self.assets.surfaces.local_materials.get(path)?).ok()?
        };
        let mat = Material::parse(&bytes).ok()?;
        let shader_path = game_path(mat.shader);
        let family = shader_path.rsplit('/').next()?.strip_suffix(".shaderbin")?;
        // Only a shader basename from the material may select a local shader archive.
        if !family
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return None;
        }
        self.dependencies.insert((format!("Cars/_library/shaders/{family}.zip"), format!("{family}.shaderbin")));
        let defaults = self.defaults.entry(family.to_owned()).or_insert_with(|| {
            let read = || {
                let dir = self.assets.library_dir.as_deref()?;
                let mut zip = archive(&dir.join("shaders").join(format!("{family}.zip")))?;
                let bytes = member(&mut zip, &format!("{family}.shaderbin"))?;
                let shader = forzatech_formats::shader::Shader::parse(&bytes).ok()?;
                let mut defaults = params(&shader.defaults);
                // Zero in the shader declaration is also the brake ID. A
                // passive clear cover only becomes a brake emitter if the
                // parent material or the model actually binds that trigger.
                defaults.remove(&crate::lamp::TRIGGER);
                Some(defaults)
            };
            read().unwrap_or_default()
        });
        let mut values = defaults.clone();
        values.extend(params(&mat.parameters));
        let parent = (family.to_owned(), values);
        self.parents.insert(path.to_owned(), parent.clone());
        Some(parent)
    }

    pub fn resolve(&mut self, source: &str, name: &str, bone: Option<&str>) -> Option<Surface> {
        let (parent, overrides) = self.assets.surfaces.instances.get(source)?.get(name)?;
        let instance = name.to_ascii_lowercase();
        let palette = &self.assets.surfaces.palette;
        let models = self.assets.scene_models.iter().filter(|m| m.source.eq_ignore_ascii_case(source));
        let corner = bone.and_then(|b| b.strip_prefix("wheel").or_else(|| b.strip_prefix("caliper")))
            .filter(|c| matches!(*c, "LF" | "RF" | "LR" | "RR"));
        let placement = models.clone().find(|m| {
            bone.is_some_and(|b| b.eq_ignore_ascii_case(&m.bone))
                || corner.is_some_and(|c| m.bone.ends_with(c))
        });
        let zone = match placement {
            Some(model) => model.paint_zones.get(&instance),
            None => {
                // A model that occurs at several placements may share a zone
                // only when all occurrences agree for this material.
                let mut zones = models.map(|m| m.paint_zones.get(&instance));
                let first = zones.next().flatten();
                first.filter(|z| zones.all(|other| other == Some(*z)))
            }
        };
        let factory = zone.and_then(|zone| palette.get(zone));
        // Older loose exports can lack a readable assembly; retain their body paint.
        let factory = factory.or_else(|| {
            (self.assets.scene_models.is_empty()
                && parent.ends_with("/carpaint_default/carpaint.materialbin")
                && name.eq_ignore_ascii_case("carPaint") && !overrides.contains_key(&PAINT_COLOR))
                .then(|| palette.get(&zone_id("Body"))).flatten()
        });
        let mut values = factory.and_then(|path| self.parent(path)).or_else(|| self.parent(parent)).unwrap_or_default();
        values.1.extend(overrides.clone());
        for value in values.1.values() {
            if let Param::Texture(path) = value {
                if let Some(name) = path.strip_prefix(TEXTURES) {
                    self.dependencies.insert(("Cars/_library/Textures.zip".into(), name.into()));
                } else if let Some(name) = path.strip_prefix(MEDIA_TEXTURES) {
                    self.dependencies.insert(("_library/Textures.zip".into(), name.into()));
                }
            }
        }
        Some(Surface::from_params(values.0, &values.1))
    }

    pub fn texture(&mut self, path: &str) -> Option<std::borrow::Cow<'a, TextureAsset>> {
        if let Some(name) = path.strip_prefix(&self.local_prefix) {
            let t = self
                .assets
                .textures
                .iter()
                .find(|t| t.source.eq_ignore_ascii_case(name))?;
            return Some(std::borrow::Cow::Borrowed(t));
        }
        let bytes = if let Some(name) = path.strip_prefix(TEXTURES) {
            member(self.textures.as_mut()?, name)?
        } else {
            member(self.media_textures.as_mut()?, path.strip_prefix(MEDIA_TEXTURES)?)?
        };
        Some(std::borrow::Cow::Owned(decode_swatch(
            path.to_owned(),
            &bytes,
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_ids_match_the_wheel_and_body_carbin_records() {
        assert_eq!(zone_id("Wheel1"), 0xe20aae21d70536f7);
        assert_eq!(zone_id("Body"), 0xf7dbe8a7c839a675);
        assert_ne!(zone_id("body"), zone_id("Body"));
    }

    #[test]
    fn palette_preserves_separate_colors_for_multiple_zones_in_one_preset() {
        let mut bytes = vec![2, 2]; // two presets, two assignments in the first
        let mut assignment = |zones: &[&str], path: &str| {
            bytes.extend_from_slice(&(zones.len() as u32).to_le_bytes());
            for name in zones {
                bytes.push(name.len() as u8);
                bytes.extend_from_slice(name.as_bytes());
            }
            bytes.extend_from_slice(&[0; 12]); // palette chip
            bytes.push(path.len() as u8);
            bytes.extend_from_slice(path.as_bytes());
        };
        assignment(&["Body", "Hood"], "WHITE");
        assignment(&["Wheel1"], "RED");
        let palette = palette_entries(&bytes).unwrap();
        assert_eq!(palette.get(&zone_id("Hood")).map(String::as_str), Some("white"));
        assert_eq!(palette.get(&zone_id("Wheel1")).map(String::as_str), Some("red"));
        assert_eq!(palette_entries(&bytes[..bytes.len() - 1]), None);
    }

    #[test]
    fn standard_surface_uses_selected_uv_and_independent_alpha_tiling() {
        let mut p = Params::from([
            (BASE_COLOR_ALPHA, Param::Texture("albedo".into())),
            (ALPHA, Param::Texture("grille mask".into())),
            (ALPHA_TRANSPARENCY, Param::Number(1.0)),
            (OVERRIDE_TILING, Param::Number(1.0)),
            (BASE_TILING, Param::Pair([4.0, 3.0])),
            (U_TILING, Param::Number(2.0)),
        ]);
        let a = Surface::from_params("car_standard".into(), &p);
        assert_eq!(a.uv_set, 1);
        assert_eq!(a.scale, [4.0, 3.0]);
        assert!(a.alpha_mask.is_none());
        p.insert(CHOICE_CH1, Param::Number(1.0));
        p.insert(OVERRIDE_ALPHA_TILING, Param::Number(1.0));
        p.insert(ALPHA_TILING, Param::Pair([4.0, 3.0]));
        let b = Surface::from_params("car_standard".into(), &p);
        assert_eq!(b.uv_set, 0);
        assert_eq!(b.alpha_mask.as_deref(), Some("grille mask"));
    }

    #[test]
    fn coated_material_keeps_its_three_texture_transforms() {
        let p = Params::from([
            (BASE_COLOR_ALPHA, Param::Texture("albedo".into())),
            (NORMAL, Param::Texture("stamped normal".into())),
            (ROUGH_METAL_AO, Param::Texture("brushed metal".into())),
            (OVERRIDE_TILING, Param::Number(1.0)),
            (COATED_BASE_TILING, Param::Pair([1.5, 2.0])),
            (OVERRIDE_NORMAL_TILING, Param::Number(1.0)),
            (NORMAL_TILING, Param::Pair([4.0, 3.0])),
            (OVERRIDE_RMAO_TILING, Param::Number(1.0)),
            (RMAO_TILING, Param::Pair([2.0, 1.0])),
            (UV_ORIENTATION, Param::Number(90.0)),
            (COAT_MASK, Param::Number(0.75)),
            (COAT_ROUGHNESS, Param::Number(0.16)),
        ]);
        let s = Surface::from_params("car_standard_coated".into(), &p);
        assert_eq!(s.scale, [1.5, 2.0]);
        assert_eq!(s.normal_scale, Some([4.0, 3.0]));
        assert_eq!(s.rmao_scale, [2.0, 1.0]);
        assert_eq!(s.uv_set, 1);
        assert_eq!(s.rotation, std::f32::consts::FRAC_PI_2);
        assert_eq!(s.coat, Some([0.75, 0.16]));
    }

    #[test]
    fn paint_uses_the_flake_undercoat_and_authored_clearcoat() {
        let p = Params::from([
            (PAINT_COLOR, Param::Color([0.04, 0.2, 0.02, 1.0])),
            (FLAKE_ROUGHNESS, Param::Number(0.76)),
            (FLAKE_COVERAGE, Param::Number(0.005)),
            (FLAKE_COLOR, Param::Color([0.9, 0.6, 0.3, 1.0])),
            (COAT_COVERAGE, Param::Number(1.0)),
            (COAT_ROUGHNESS, Param::Number(0.02)),
        ]);
        let s = Surface::from_params("car_automotive_paint".into(), &p);
        assert_eq!(s.base, Some([0.04 * 0.995, 0.2 * 0.995, 0.02 * 0.995, 1.0]));
        assert_eq!(s.roughness, Some(0.76));
        assert_eq!(s.metallic, Some(0.0));
        assert_eq!(s.paint_f0, Some([0.9 * 0.005, 0.6 * 0.005, 0.3 * 0.005]));
        assert_eq!(s.coat, Some([1.0, 0.02]));
    }

    #[test]
    fn carbon_uses_its_rotated_weave_uv_and_coat() {
        let a = [0.02, 0.02, 0.02, 1.0];
        let b = [0.07, 0.07, 0.07, 1.0];
        let p = Params::from([
            (WEAVE_COLOR_A, Param::Color(a)),
            (WEAVE_COLOR_B, Param::Color(b)),
            (WEAVE_MASK, Param::Texture("weave mask".into())),
            (WEAVE_NORMAL, Param::Texture("weave normal".into())),
            (WEAVE_INTENSITY, Param::Number(0.65)),
            (U_TILING, Param::Number(70.0)),
            (V_TILING, Param::Number(40.0)),
            (UV_ORIENTATION, Param::Number(45.0)),
            (COAT_COVERAGE, Param::Number(1.0)),
            (COAT_ROUGHNESS, Param::Number(0.175)),
        ]);
        let s = Surface::from_params("car_carbonfiber".into(), &p);
        assert_eq!(s.uv_set, 1);
        assert_eq!(s.scale, [70.0, 40.0]);
        assert_eq!(s.rotation, std::f32::consts::FRAC_PI_4);
        assert_eq!(s.weave_colors, Some([a, b]));
        assert_eq!(s.texture.as_deref(), Some("weave mask"));
        assert_eq!(s.normal.as_deref(), Some("weave normal"));
        assert_eq!(s.normal_intensity, 0.65);
        assert_eq!(s.coat, Some([1.0, 0.175]));
    }

    #[test]
    fn tire_selects_the_dry_normal_map_for_its_shader_variant() {
        let mut p = Params::from([
            (LEGACY_NORMAL, Param::Texture("legacy".into())),
            (UNIQUE_NORMAL, Param::Texture("modern".into())),
            (TYRE_TILING, Param::Pair([6.0, 1.0])),
            (TYRE_COLOR, Param::Color([0.007, 0.007, 0.007, 1.0])),
        ]);
        let modern = Surface::from_params("car_tires_pg".into(), &p);
        assert_eq!(modern.normal.as_deref(), Some("modern"));
        assert_eq!(modern.scale, [6.0, 1.0]);
        assert_eq!(modern.base, Some([0.007, 0.007, 0.007, 1.0]));
        p.insert(LEGACY_TYRE, Param::Number(1.0));
        let legacy = Surface::from_params("car_tires_pg".into(), &p);
        assert_eq!(legacy.normal.as_deref(), Some("legacy"));
    }
}
