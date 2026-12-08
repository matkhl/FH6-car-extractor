//! Texture (`swatchbin`) parsing and decoding.
//!
//! A `swatchbin` is a Grub bundle holding one `TXCB` blob (texture header + mip
//! payload). Headers and mips are read via `forzatech-formats`; this module decodes
//! the payload to RGBA8 and can write PNGs.

use crate::Result;
use serde::{Deserialize, Serialize};

/// One decoded texture.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextureAsset {
    /// Path relative to the car directory.
    pub source: String,
    pub width: u32,
    pub height: u32,
    /// Encoding name as reported by the format reader, e.g. `Bc7`.
    pub encoding: String,
    /// DXGI format number.
    pub dxgi: u32,
    pub srgb: bool,
    pub mip_count: u8,
    /// Mip 0 decoded to RGBA8 (row-major, `width * height * 4`).
    #[serde(skip)]
    pub rgba: Vec<u8>,
}

impl TextureAsset {
    pub fn file_stem(&self) -> String {
        let name = self.source.rsplit('/').next().unwrap_or(&self.source);
        name.strip_suffix(".swatchbin")
            .or_else(|| name.rsplit_once('.').map(|(s, _)| s))
            .unwrap_or(name)
            .to_string()
    }
}

/// Decode `data` (one compressed/uncompressed mip) to RGBA8.
pub fn decode_to_rgba(
    encoding: &str,
    data: &[u8],
    width: u32,
    height: u32,
    srgb: bool,
) -> Option<Vec<u8>> {
    use forzatech_formats::texture::Encoding;
    let enc = match encoding {
        "Bc1" => Encoding::Bc1,
        "Bc2" => Encoding::Bc2,
        "Bc3" => Encoding::Bc3,
        "Bc4Unorm" => Encoding::Bc4Unorm,
        "Bc4Snorm" => Encoding::Bc4Snorm,
        "Bc5Unorm" => Encoding::Bc5Unorm,
        "Bc5Snorm" => Encoding::Bc5Snorm,
        "Bc7" => Encoding::Bc7,
        "R8G8B8A8Unorm" => Encoding::R8G8B8A8Unorm,
        "R8Unorm" => Encoding::R8Unorm,
        "A8Unorm" => Encoding::A8Unorm,
        "R16G16B16A16Unorm" => Encoding::R16G16B16A16Unorm,
        "B5G6R5Unorm" => Encoding::B5G6R5Unorm,
        "B5G5R5A1Unorm" => Encoding::B5G5R5A1Unorm,
        _ => return None,
    };
    let _ = srgb;
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    let mut out = vec![0u8; w * h * 4];

    match enc.block_bytes() {
        Some(block_bytes) => {
            let bw = w.div_ceil(4);
            let bh = h.div_ceil(4);
            let needed = bw * bh * block_bytes as usize;
            if data.len() < needed {
                return None;
            }
            for by in 0..bh {
                for bx in 0..bw {
                    let bi = (by * bw + bx) * block_bytes as usize;
                    let block = &data[bi..bi + block_bytes as usize];
                    let mut rgba = [0u8; 64];
                    match enc {
                        Encoding::Bc1 => bcdec_rs::bc1(block, &mut rgba, 16),
                        Encoding::Bc2 => bcdec_rs::bc2(block, &mut rgba, 16),
                        Encoding::Bc3 => bcdec_rs::bc3(block, &mut rgba, 16),
                        Encoding::Bc7 => bcdec_rs::bc7(block, &mut rgba, 16),
                        Encoding::Bc4Unorm | Encoding::Bc4Snorm => {
                            let mut r = [0u8; 16];
                            bcdec_rs::bc4(
                                block,
                                &mut r,
                                4,
                                matches!(enc, Encoding::Bc4Snorm),
                            );
                            for i in 0..16 {
                                rgba[i * 4] = r[i];
                                rgba[i * 4 + 1] = r[i];
                                rgba[i * 4 + 2] = r[i];
                                rgba[i * 4 + 3] = 255;
                            }
                        }
                        Encoding::Bc5Unorm | Encoding::Bc5Snorm => {
                            let mut rg = [0u8; 32];
                            bcdec_rs::bc5(
                                block,
                                &mut rg,
                                8,
                                matches!(enc, Encoding::Bc5Snorm),
                            );
                            for i in 0..16 {
                                rgba[i * 4] = rg[i * 2];
                                rgba[i * 4 + 1] = rg[i * 2 + 1];
                                rgba[i * 4 + 2] = 0;
                                rgba[i * 4 + 3] = 255;
                            }
                        }
                        _ => return None,
                    }
                    // Blit the 4x4 block, clamping at the edges.
                    for py in 0..4 {
                        let y = by * 4 + py;
                        if y >= h {
                            break;
                        }
                        for px in 0..4 {
                            let x = bx * 4 + px;
                            if x >= w {
                                break;
                            }
                            let si = (py * 4 + px) * 4;
                            let di = (y * w + x) * 4;
                            out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
                        }
                    }
                }
            }
        }
        None => {
            // Uncompressed formats.
            let mut write = |x: usize, y: usize, c: [u8; 4]| {
                let di = (y * w + x) * 4;
                out[di..di + 4].copy_from_slice(&c);
            };
            match enc {
                Encoding::R8G8B8A8Unorm => {
                    if data.len() < w * h * 4 {
                        return None;
                    }
                    out.copy_from_slice(&data[..w * h * 4]);
                }
                Encoding::R8Unorm => {
                    if data.len() < w * h {
                        return None;
                    }
                    for y in 0..h {
                        for x in 0..w {
                            let v = data[y * w + x];
                            write(x, y, [v, v, v, 255]);
                        }
                    }
                }
                Encoding::A8Unorm => {
                    if data.len() < w * h {
                        return None;
                    }
                    for y in 0..h {
                        for x in 0..w {
                            write(x, y, [255, 255, 255, data[y * w + x]]);
                        }
                    }
                }
                Encoding::R16G16B16A16Unorm => {
                    if data.len() < w * h * 8 {
                        return None;
                    }
                    for y in 0..h {
                        for x in 0..w {
                            let o = (y * w + x) * 8;
                            let ch = |i: usize| (u16::from_le_bytes([data[o + i], data[o + i + 1]]) >> 8) as u8;
                            write(x, y, [ch(0), ch(2), ch(4), ch(6)]);
                        }
                    }
                }
                Encoding::B5G6R5Unorm => {
                    if data.len() < w * h * 2 {
                        return None;
                    }
                    for y in 0..h {
                        for x in 0..w {
                            let o = (y * w + x) * 2;
                            let v = u16::from_le_bytes([data[o], data[o + 1]]);
                            let r = ((v >> 11) & 0x1F) * 255 / 31;
                            let g = ((v >> 5) & 0x3F) * 255 / 63;
                            let b = (v & 0x1F) * 255 / 31;
                            write(x, y, [r as u8, g as u8, b as u8, 255]);
                        }
                    }
                }
                Encoding::B5G5R5A1Unorm => {
                    if data.len() < w * h * 2 {
                        return None;
                    }
                    for y in 0..h {
                        for x in 0..w {
                            let o = (y * w + x) * 2;
                            let v = u16::from_le_bytes([data[o], data[o + 1]]);
                            let r = ((v >> 10) & 0x1F) * 255 / 31;
                            let g = ((v >> 5) & 0x1F) * 255 / 31;
                            let b = (v & 0x1F) * 255 / 31;
                            let a = if v & 0x8000 != 0 { 255 } else { 0 };
                            write(x, y, [r as u8, g as u8, b as u8, a]);
                        }
                    }
                }
                _ => return None,
            }
        }
    }
    Some(out)
}

/// Parse every `swatchbin` under `car_dir` into decoded textures.
pub fn parse_textures(car_dir: &std::path::Path) -> Result<Vec<TextureAsset>> {
    let mut files = Vec::new();
    crate::assets::walk_files(car_dir, &mut files)?;
    files.sort();

    let mut out = Vec::new();
    for path in files {
        if !path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("swatchbin"))
            .unwrap_or(false)
        {
            continue;
        }
        let rel = path
            .strip_prefix(car_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = std::fs::read(&path)?;
        if let Some(texture) = decode_swatch(rel, &bytes) {
            out.push(texture);
        }
    }
    Ok(out)
}

pub(crate) fn decode_swatch(source: String, bytes: &[u8]) -> Option<TextureAsset> {
    use forzatech_formats::texture::{Header, Texture};
    let tex = Texture::parse(bytes).ok()?;
    let Header::Pc(h) = &tex.header else {
        return None;
    };
    let Some(slice) = h.slices.first() else {
        return None;
    };
    let Some(mip0) = tex.mip(0, 0) else {
        return None;
    };
    let encoding = format!("{:?}", slice.encoding);
    let dxgi = if h.srgb() {
        slice.encoding.dxgi().1.unwrap_or(slice.encoding.dxgi().0)
    } else {
        slice.encoding.dxgi().0
    };
    let Some(rgba) = decode_to_rgba(&encoding, mip0, h.width, h.height, h.srgb()) else {
        return None;
    };
    Some(TextureAsset {
        source,
        width: h.width,
        height: h.height,
        encoding,
        dxgi,
        srgb: h.srgb(),
        mip_count: h.mip_count,
        rgba,
    })
}

/// Write a decoded texture as PNG.
pub fn write_png(tex: &TextureAsset, path: &std::path::Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let img: image::RgbaImage =
        image::ImageBuffer::from_raw(tex.width, tex.height, tex.rgba.clone())
            .ok_or_else(|| crate::Error::Other("texture buffer size mismatch".into()))?;
    img.save_with_format(path, image::ImageFormat::Png)
        .map_err(|e| crate::Error::Other(format!("png write: {e}")))?;
    Ok(())
}
