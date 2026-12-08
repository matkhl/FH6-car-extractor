//! Stock forward road projectors in the car's Lights.bin and LightPresets.bin.

use crate::carbin::SceneModel;
use crate::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct HeadlightProjector {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub color: [f32; 3],
    pub range: f32,
    pub intensity: f32,
    pub inner_degrees: f32,
    pub outer_degrees: f32,
    pub pattern: Option<String>,
}

// CRC32 of the lowercase Projection_{Halogen,Xenon,Yellow}_{Left,Right} names.
fn is_headlight(key: u32) -> bool {
    matches!(
        key,
        0x155ad9a2 | 0xcf146384 | 0x133cc65f | 0x0c1e8b3a | 0xb3e91517 | 0x74b9974b
    )
}

fn invalid() -> Error {
    Error::Other("invalid car light table".into())
}

fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (value, rest) = bytes.split_at_checked(len).ok_or_else(invalid)?;
    *bytes = rest;
    Ok(value)
}

fn u32le(bytes: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(take(bytes, 4)?.try_into().unwrap()))
}

fn floats<const N: usize>(mut bytes: &[u8]) -> Result<[f32; N]> {
    let mut values = [0.; N];
    for v in &mut values {
        *v = f32::from_bits(u32le(&mut bytes)?);
        if !v.is_finite() {
            return Err(invalid());
        }
    }
    Ok(values)
}

#[derive(Default)]
struct Preset {
    color: [f32; 3],
    range: f32,
    intensity: f32,
    inner: f32,
    outer: f32,
    pattern: Option<String>,
}

fn presets(mut data: &[u8]) -> Result<BTreeMap<u32, Preset>> {
    let file_size = data.len();
    if take(&mut data, 4)? != b"LDFB"
        || u32le(&mut data)? as usize != file_size
        || u32le(&mut data)? != 3
    {
        return Err(invalid());
    }
    let count = u32le(&mut data)? as usize;
    let mut keys = take(&mut data, count.checked_mul(4).ok_or_else(invalid)?)?;
    let mut presets = BTreeMap::new();
    while !keys.is_empty() {
        let key = u32le(&mut keys)?;
        let size = u32le(&mut data)? as usize;
        let mut record = take(&mut data, size.checked_sub(4).ok_or_else(invalid)?)?;
        if !is_headlight(key) {
            continue;
        }
        let mut preset = Preset::default();
        for _ in 0..u32le(&mut record)? {
            let header = take(&mut record, 2)?;
            let value = take(&mut record, header[1] as usize)?;
            match header[0] {
                2 => preset.color = floats(value)?,
                3 => [preset.range] = floats(value)?,
                4 => [preset.intensity] = floats(value)?,
                5 => [preset.inner] = floats(value)?,
                6 => [preset.outer] = floats(value)?,
                11 => {
                    let path = std::str::from_utf8(value)
                        .map_err(|_| invalid())?
                        .trim_end_matches('\0');
                    preset.pattern = path
                        .strip_prefix("/cars/_library/textures/")
                        .and_then(|p| p.strip_suffix(".swatchpre"))
                        .map(|p| format!("{p}.swatchbin"));
                }
                _ => {}
            }
        }
        if preset.range > 0.
            && preset.intensity > 0.
            && preset.inner >= 0.
            && preset.outer > preset.inner
            && preset.outer < 180.
        {
            presets.insert(key, preset);
        }
    }
    Ok(presets)
}

fn placed(
    car: &str,
    models: &[SceneModel],
    mut data: &[u8],
    presets: &BTreeMap<u32, Preset>,
) -> Result<Vec<HeadlightProjector>> {
    if u32le(&mut data)? != 0xdeadbeef || u32le(&mut data)? != 1 {
        return Err(invalid());
    }
    let prefix = format!("game:/media/cars/{}/", car.to_ascii_lowercase());
    let mut selected = Vec::new();
    for _ in 0..u32le(&mut data)? {
        let size = u32le(&mut data)? as usize;
        let path = std::str::from_utf8(take(&mut data, size)?)
            .map_err(|_| invalid())?
            .replace('\\', "/")
            .to_ascii_lowercase();
        selected.push(
            path.strip_prefix(&prefix)
                .is_some_and(|p| models.iter().any(|m| m.source.eq_ignore_ascii_case(p))),
        );
        take(&mut data, 2)?; // attachment field
    }
    let mut lamps = Vec::new();
    for _ in 0..u32le(&mut data)? {
        let mut record = take(&mut data, 76)?;
        let key = u32le(&mut record)?;
        let trigger = u16::from_le_bytes(take(&mut record, 2)?.try_into().unwrap());
        take(&mut record, 2)?;
        let model = u32le(&mut record)? as usize;
        let Some(preset) = presets.get(&key) else {
            continue;
        };
        if !matches!(trigger, 13 | 71) || selected.get(model) != Some(&true) {
            continue;
        }
        let position = floats(take(&mut record, 16)?)?;
        let rotation: [f32; 4] = floats(record)?;
        if !(0.9..=1.1).contains(&rotation.iter().map(|v| v * v).sum::<f32>()) {
            continue;
        }
        lamps.push(HeadlightProjector {
            position,
            rotation,
            color: preset.color,
            range: preset.range,
            intensity: preset.intensity,
            inner_degrees: preset.inner,
            outer_degrees: preset.outer,
            pattern: preset.pattern.clone(),
        });
    }
    Ok(lamps)
}

pub(crate) fn load(
    car_dir: &Path,
    car: &str,
    models: &[SceneModel],
) -> Result<Vec<HeadlightProjector>> {
    let path = car_dir.join("Lights.bin");
    if !path.is_file() || models.is_empty() {
        return Ok(Vec::new());
    }
    let presets = presets(&std::fs::read(car_dir.join("LightPresets.bin"))?)?;
    placed(car, models, &std::fs::read(path)?, &presets)
}

pub struct BeamPattern {
    pub width: u32,
    pub height: u32,
    pub peak: f32,
    /// Linear intensity sampled by the spotlight, in little-endian float16.
    pub red_f16: Vec<u8>,
}

fn decode_pattern(bytes: &[u8]) -> Option<BeamPattern> {
    use forzatech_formats::texture::{Encoding, Header, Texture};
    let texture = Texture::parse(bytes).ok()?;
    let Header::Pc(header) = &texture.header else {
        return None;
    };
    if header.slices.first()?.encoding != Encoding::Bc6hUf16 {
        return None;
    }
    let (width, height) = (header.width as usize, header.height as usize);
    if width == 0 || height == 0 {
        return None;
    }
    let stride = width.div_ceil(4);
    let bytes = texture
        .mip(0, 0)?
        .get(..stride.checked_mul(height.div_ceil(4))?.checked_mul(16)?)?;
    let mut red_f16 = vec![0; width.checked_mul(height)?.checked_mul(2)?];
    let mut peak = 0u16;
    for (i, block) in bytes.chunks_exact(16).enumerate() {
        let mut pixels = [0u16; 48];
        bcdec_rs::bc6h_half(block, &mut pixels, 12, false);
        let (x0, y0) = (i % stride * 4, i / stride * 4);
        for y in 0..4.min(height - y0) {
            for x in 0..4.min(width - x0) {
                let offset = 2 * ((y0 + y) * width + x0 + x);
                let red = pixels[3 * (4 * y + x)];
                // BC6H unsigned half-floats are ordered by their bit patterns.
                peak = peak.max(red);
                red_f16[offset..offset + 2].copy_from_slice(&red.to_le_bytes());
            }
        }
    }
    Some(BeamPattern {
        width: header.width,
        height: header.height,
        peak: half::f16::from_bits(peak).to_f32(),
        red_f16,
    })
}

pub fn load_patterns(
    library: &Path,
    lamps: &[HeadlightProjector],
    warnings: &mut Vec<String>,
) -> Result<BTreeMap<String, BeamPattern>> {
    let names: BTreeSet<_> = lamps
        .iter()
        .filter_map(|lamp| lamp.pattern.as_ref())
        .collect();
    let mut patterns = BTreeMap::new();
    if names.is_empty() {
        return Ok(patterns);
    }
    let mut archive = zip::ZipArchive::new(std::fs::File::open(library.join("Textures.zip"))?)?;
    for name in names {
        let mut bytes = Vec::new();
        let mask = archive
            .by_name(name)
            .ok()
            .and_then(|mut file| file.read_to_end(&mut bytes).ok())
            .and_then(|_| decode_pattern(&bytes));
        if let Some(mask) = mask {
            patterns.insert(name.clone(), mask);
        } else {
            warnings.push(format!("headlight beam pattern unavailable: {name}"));
        }
    }
    Ok(patterns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_named_preset_and_only_places_its_stock_model() {
        let key = 0x155ad9a2u32;
        let mut fields = Vec::new();
        for (tag, values) in [
            (2, &[1., 0.7, 0.4][..]),
            (3, &[45.]),
            (4, &[10000.]),
            (5, &[40.]),
            (6, &[85.]),
        ] {
            fields.extend([tag, (values.len() * 4) as u8]);
            for value in values {
                fields.extend(f32::to_le_bytes(*value));
            }
        }
        let pattern = b"/cars/_library/textures/headlight_projections/left.swatchpre\0";
        fields.extend([11, pattern.len() as u8]);
        fields.extend(pattern);
        let size = (8 + fields.len()).next_multiple_of(4);
        let mut table = b"LDFB".to_vec();
        for v in [20 + size as u32, 3, 1, key, size as u32, 6] {
            table.extend(v.to_le_bytes());
        }
        table.extend(fields);
        table.resize(20 + size, 0);
        let catalog = presets(&table).unwrap();
        assert!(presets(&table[..table.len() - 3]).is_err());

        let mut scene = Vec::new();
        for v in [0xdeadbeefu32, 1, 2] {
            scene.extend(v.to_le_bytes());
        }
        for path in [
            "game:\\media\\cars\\demo\\stock.modelbin",
            "game:\\media\\cars\\demo\\optional.modelbin",
        ] {
            scene.extend((path.len() as u32).to_le_bytes());
            scene.extend(path.bytes());
            scene.extend([0; 2]);
        }
        scene.extend(3u32.to_le_bytes());
        for (model, trigger) in [(1u32, 13u16), (0, 0), (0, 13)] {
            scene.extend(key.to_le_bytes());
            scene.extend(trigger.to_le_bytes());
            scene.extend(2u16.to_le_bytes());
            scene.extend(model.to_le_bytes());
            for v in [-0.71f32, 0.4, 2.18, 0., 0., 0., 0., 1.] {
                scene.extend(v.to_le_bytes());
            }
            scene.extend([0; 32]);
        }
        let stock = [SceneModel {
            source: "stock.modelbin".into(),
            bone: String::new(),
            transform: [0.; 16],
            lod_mask: 0xffff,
            draw_groups: 0,
            ao_maps: vec![],
            paint_zones: Default::default(),
        }];
        let lights = placed("DEMO", &stock, &scene, &catalog).unwrap();
        assert_eq!(lights.len(), 1);
        assert_eq!(lights[0].position, [-0.71, 0.4, 2.18]);
        assert_eq!(lights[0].intensity, 10000.);
        assert_eq!(lights[0].color, [1., 0.7, 0.4]);
        assert_eq!(
            lights[0].pattern.as_deref(),
            Some("headlight_projections/left.swatchbin")
        );
        assert!(placed("DEMO", &stock, &scene[..scene.len() - 1], &catalog).is_err());
    }
}
