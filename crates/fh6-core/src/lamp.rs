//! Preview channels for material-driven exterior lamp emitters.

use crate::surface::{Param, Params, SurfaceLibrary};
use crate::texture::TextureAsset;
use forzatech_formats::material::Value;
use serde::{Deserialize, Serialize};

/// Linear RGB at the authored intensity. Multiply by the maximum enabled
/// channel weight. This mirrors a dual-filament tail and stop light.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LampChannels {
    pub trigger: u32,
    pub color: [f32; 3],
    pub headlight: f32,
    pub running: f32,
    pub brake: f32,
}

// PARM identifiers shared by car_standard_emissive, car_glass and car_lens.
pub(crate) const TRIGGER: u32 = 0x10b89985;
const TINT: u32 = 0x1d6aa640;
const INTENSITY: u32 = 0xe76c20ed;
const EMISSION: u32 = 0x6161e552;
const MASK: u32 = 0x7f1965bf;
const ROTATION: u32 = 0xe0b0dac0;
const U_SCALE: u32 = 0x91d2f30d;
const V_SCALE: u32 = 0x7b542e6f;
const U_MASK: u32 = 0x9471aba0;
const V_MASK: u32 = 0x7ef776c2;
const DESAT: u32 = 0xa4cf01fe;

pub(crate) fn parameter(hash: u32, value: Value<'_>) -> Option<Param> {
    match (hash, value) {
        (TRIGGER, Value::Int(id)) if (0..80).contains(&id) => Some(Param::Number(id as f32)),
        (TINT, Value::Colour(c)) if c.iter().all(|v| v.is_finite()) => Some(Param::Color(c)),
        (INTENSITY | ROTATION | U_SCALE | V_SCALE | U_MASK | V_MASK | DESAT, Value::Float(x))
            if x.is_finite() =>
        {
            Some(Param::Number(x))
        }
        (EMISSION | MASK, Value::Texture { path, .. }) if !path.is_empty() => {
            Some(Param::Texture(path.replace('\\', "/").to_ascii_lowercase()))
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Emitter {
    pub channels: LampChannels,
    emission: Option<String>,
    mask: Option<String>,
    scale: [f32; 2],
    mask_scale: [f32; 2],
    rotation: f32,
    desaturation: f32,
}

impl Emitter {
    pub fn from_params(p: &Params) -> Option<Self> {
        let value = |key, fallback| match p.get(&key) {
            Some(Param::Number(x)) => *x,
            _ => fallback,
        };
        let path = |key| match p.get(&key) {
            Some(Param::Texture(path)) => Some(path.clone()),
            _ => None,
        };
        let tint = match p.get(&TINT) {
            Some(Param::Color(c)) => *c,
            _ => [1.; 4],
        };
        let Param::Number(trigger) = p.get(&TRIGGER)? else {
            return None;
        };
        Some(Self {
            channels: LampChannels::from_trigger(*trigger as u32, tint, value(INTENSITY, 1.))?,
            emission: path(EMISSION),
            mask: path(MASK),
            scale: [value(U_SCALE, 1.), value(V_SCALE, 1.)],
            mask_scale: [value(U_MASK, 1.), value(V_MASK, 1.)],
            rotation: value(ROTATION, 0.).to_radians(),
            desaturation: value(DESAT, 0.).clamp(0., 1.),
        })
    }

    pub fn coordinates(&self, uv: &[[f32; 2]]) -> Option<(Vec<[f32; 2]>, [f32; 4])> {
        if uv.is_empty() || (self.emission.is_none() && self.mask.is_none()) {
            return None;
        }
        let (s, c) = self.rotation.sin_cos();
        let mut rotated: Vec<_> = uv
            .iter()
            .map(|[u, v]| [u * c - v * s, u * s + v * c])
            .collect();
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for p in &rotated {
            for i in 0..2 {
                if !p[i].is_finite() {
                    return None;
                }
                lo[i] = lo[i].min(p[i].floor());
                hi[i] = hi[i].max(p[i].ceil());
            }
        }
        let span = [(hi[0] - lo[0]).max(1.), (hi[1] - lo[1]).max(1.)];
        for p in &mut rotated {
            for i in 0..2 {
                p[i] = (p[i] - lo[i]) / span[i];
            }
        }
        Some((rotated, [lo[0], lo[1], span[0], span[1]]))
    }

    pub fn image_key(&self, domain: [f32; 4]) -> String {
        format!(
            "emission {:?} {:?} {:?} {:?} {} {:?}",
            self.emission, self.scale, self.mask, self.mask_scale, self.desaturation, domain
        )
    }

    /// Bake the shader's independent CH1 color and mask lookups onto one
    /// emissive map over this draw's UV bounds, including fractional repeats.
    pub fn bake(&self, library: &mut SurfaceLibrary, domain: [f32; 4]) -> Option<Vec<u8>> {
        use image::ImageEncoder;
        let color = self.emission.as_ref().and_then(|p| library.texture(p));
        let mask = self.mask.as_ref().and_then(|p| library.texture(p));
        if color.is_none() && mask.is_none() {
            return None;
        }
        let [u0, v0, su, sv] = domain;
        let mut size = [1u32; 2];
        for (tex, scale) in [
            (color.as_deref(), self.scale),
            (mask.as_deref(), self.mask_scale),
        ] {
            if let Some(t) = tex {
                size[0] = size[0].max((su * scale[0].abs() * t.width as f32).ceil() as u32);
                size[1] = size[1].max((sv * scale[1].abs() * t.height as f32).ceil() as u32);
            }
        }
        let [w, h] = size.map(|n| n.clamp(1, 1024));
        let linear: [f32; 256] = std::array::from_fn(|i| {
            let x = i as f32 / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        });
        let srgb: [u8; 4096] = std::array::from_fn(|i| {
            let x = i as f32 / 4095.;
            let s = if x <= 0.0031308 {
                12.92 * x
            } else {
                1.055 * x.powf(1. / 2.4) - 0.055
            };
            (s * 255.).round() as u8
        });
        let sample = |src: &TextureAsset, u: f32, v: f32, scale: [f32; 2]| -> [f32; 3] {
            let x = (((u * scale[0]).rem_euclid(1.) * src.width as f32) as u32).min(src.width - 1);
            let y =
                (((v * scale[1]).rem_euclid(1.) * src.height as f32) as u32).min(src.height - 1);
            let i = (y as usize * src.width as usize + x as usize) * 4;
            std::array::from_fn(|j| {
                if src.srgb {
                    linear[src.rgba[i + j] as usize]
                } else {
                    f32::from(src.rgba[i + j]) / 255.
                }
            })
        };
        let mut pixels = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            let v = v0 + sv * (y as f32 + 0.5) / h as f32;
            for x in 0..w {
                let u = u0 + su * (x as f32 + 0.5) / w as f32;
                let rgb = color
                    .as_deref()
                    .map_or([1.; 3], |t| sample(t, u, v, self.scale));
                let opacity = mask
                    .as_deref()
                    .map_or(1., |t| sample(t, u, v, self.mask_scale)[0]);
                let gray = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                for c in rgb {
                    let value = ((c + self.desaturation * (gray - c)) * opacity).clamp(0., 1.);
                    pixels.push(srgb[(value * 4095.).round() as usize]);
                }
            }
        }
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(&pixels, w, h, image::ExtendedColorType::Rgb8)
            .ok()?;
        Some(out)
    }
}

impl LampChannels {
    /// FH6 Offset_* identifiers and settled weights from DefaultLightControllers.
    /// Indicators, hazards, reverse and fog have no independent preview input.
    pub(crate) fn from_trigger(trigger: u32, tint: [f32; 4], intensity: f32) -> Option<Self> {
        let (headlight, running, brake) = match trigger {
            0 | 33..=36 | 53..=57 => (0., 0., 1.),
            13 | 17 | 71 => (1., 0., 0.),
            15 | 32 | 38 | 39 | 46 => (0., 1., 0.),
            58..=62 | 65 | 66 => (0., 0.5, 1.),
            63 | 64 | 67 | 68 => (0., 0.5, 0.),
            69 => (0., 0.125, 1.),
            _ => return None,
        };
        let color = [tint[0], tint[1], tint[2]].map(|v| v.max(0.0) * intensity.max(0.0));
        if color.iter().all(|v| *v == 0.0) || color.iter().any(|v| !v.is_finite()) {
            return None;
        }
        Some(Self {
            trigger,
            color,
            headlight,
            running,
            brake,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_brake_uses_two_levels_without_changing_the_tint() {
        let c = LampChannels::from_trigger(69, [0.8, 0.01, 0.01, 1.], 4.).unwrap();
        assert_eq!(c.color, [3.2, 0.04, 0.04]);
        assert_eq!([c.headlight, c.running, c.brake], [0., 0.125, 1.]);
    }

    #[test]
    fn reverse_indicators_and_passive_glass_are_not_brake_lamps() {
        for id in [1, 18, 20, 21, 22, 42, 70] {
            assert!(LampChannels::from_trigger(id, [1.; 4], 20.).is_none());
        }
        let glass = Params::from([(INTENSITY, Param::Number(32768.))]);
        assert!(Emitter::from_params(&glass).is_none());
    }
}
