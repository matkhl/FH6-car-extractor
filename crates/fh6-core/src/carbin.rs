//! Stock model instances in FH6 CarScene v7 manifests. The model path is a
//! reference into the extracted directory, never a path used for filesystem I/O.
//! Field layout reference: [ForzaTech extraction tools](https://github.com/Doliman100/ForzaTech-extraction-tools).

use crate::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct SceneModel {
    pub source: String,
    pub bone: String,
    pub transform: [f32; 16],
    pub lod_mask: u16,
    pub draw_groups: u32,
    pub ao_maps: Vec<String>,
    pub paint_zones: BTreeMap<String, u64>,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (bytes, rest) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| Error::Other("truncated carbin record".into()))?;
        self.0 = rest;
        Ok(bytes)
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("fixed byte count"))
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.bytes()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }

    fn sized(&mut self) -> Result<&'a [u8]> {
        let size = self.u32()? as usize;
        self.take(size)
    }

    fn string(&mut self) -> Result<&'a str> {
        std::str::from_utf8(self.sized()?).map_err(|_| Error::Other("invalid carbin string".into()))
    }

    fn version(&mut self, record: &str, expected: u16) -> Result<()> {
        let actual = self.u16()?;
        if actual != expected {
            return Err(Error::Other(format!(
                "unsupported {record} version {actual}"
            )));
        }
        Ok(())
    }

    fn model(&mut self, car_prefix: &str) -> Result<SceneModel> {
        self.version("CarRenderModel", 21)?;
        let source = relative_path(self.string()?, car_prefix);
        let mut transform = [0.0; 16];
        for value in &mut transform {
            *value = f32::from_le_bytes(self.bytes()?);
            if !value.is_finite() {
                return Err(Error::Other(format!("non-finite placement for {source}")));
            }
        }
        let lod_mask = self.u16()?;
        let bone = self.string()?.to_owned();
        self.take(3)?; // bone index and flags
        let draw_groups = self.u32()?;
        for _ in 0..self.u32()? {
            self.sized()?; // material instance override name and bundle
            self.sized()?;
        }
        let mut paint_zones = BTreeMap::new();
        for _ in 0..self.u32()? {
            let instance = self.string()?;
            let zone = u64::from_le_bytes(self.bytes()?);
            if zone != 0 { paint_zones.insert(instance.to_ascii_lowercase(), zone); }
        }
        if self.bytes::<1>()?[0] != 0 {
            self.take(8)?;
        }
        self.take(4)?;
        let mut ao_maps = Vec::new();
        for _ in 0..self.u32()? {
            let version = self.u16()?;
            ao_maps.push(relative_path(self.string()?, car_prefix));
            let len = match version {
                1 => 12,
                2 => 25,
                3 => 27,
                _ => {
                    return Err(Error::Other(format!(
                        "unsupported AO map version {version}"
                    )))
                }
            };
            self.take(len)?;
        }
        self.take(19)?;
        self.sized()?; // category, e.g. Wheels
        self.take(40)?;
        for _ in 0..self.u32()? {
            self.take(16)?; // GUID
        }
        self.take(9)?;
        self.sized()?;
        Ok(SceneModel {
            source,
            bone,
            transform,
            lod_mask,
            draw_groups,
            ao_maps,
            paint_zones,
        })
    }
}

fn relative_path(path: &str, car_prefix: &str) -> String {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    path.strip_prefix(car_prefix).unwrap_or(&path).to_owned()
}

/// Read fixed parts and models attached to a stock upgrade on the stock body.
/// Different parts can share a model or the same upgrade ID.
pub fn stock_models(bytes: &[u8]) -> Result<Vec<SceneModel>> {
    let mut r = Reader(bytes);
    r.version("CarScene", 7)?;
    r.take(21)?; // GUID, flags and car ordinal
    let prefix = format!("game:/media/cars/{}/", r.string()?.to_ascii_lowercase());
    r.sized()?; // skeleton
    r.take(2)?;
    let mut models = Vec::new();
    for _ in 0..r.u32()? {
        r.take(1)?; // part kind
        r.version("CarPart", 2)?;
        r.take(4)?;
        for _ in 0..r.u32()? {
            models.push(r.model(&prefix)?);
        }
        r.take(32)?;
    }
    for _ in 0..r.u32()? {
        r.version("UpgradablePart", 3)?;
        r.take(4)?;
        let mut stock = BTreeSet::new();
        for _ in 0..r.u32()? {
            r.version("Upgrade", 3)?;
            let [_level, is_stock] = r.bytes()?;
            let id = r.u32()?;
            let body = r.u32()?;
            let [stock_body] = r.bytes()?;
            if is_stock != 0 && (body == u32::MAX || stock_body != 0) {
                stock.insert(id);
            }
            r.take(32)?;
        }
        for _ in 0..r.u32()? {
            let mut active = false;
            for _ in 0..r.u32()? {
                active |= stock.contains(&r.u32()?);
            }
            let model = r.model(&prefix)?;
            if active {
                models.push(model);
            }
        }
    }
    r.take(2)?; // v7 scene flags
    if !r.0.is_empty() {
        return Err(Error::Other("unexpected data after carbin scene".into()));
    }
    Ok(models)
}
