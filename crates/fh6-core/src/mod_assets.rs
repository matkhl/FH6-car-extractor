//! Portable attachment, wheel and light data accompanying the exported stock models.

use crate::assets::CarAssets;
use crate::export::gltf_car_space;
use crate::projectors::{self, BeamPattern, HeadlightProjector};
use crate::{wheels, Error, Result};
use quick_xml::{events::BytesStart, events::Event, Reader, XmlVersion};
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Locator {
    name: String,
    guid: Option<String>,
    source_guid: Option<String>,
    attached_to_bone: Option<String>,
    upgrade_info: BTreeMap<String, String>,
    position: [f32; 3],
    matrix: [f32; 16],
}

fn locator_error(error: impl std::fmt::Display) -> Error {
    Error::Other(format!("Locators.xml: {error}"))
}

fn attribute(tag: &BytesStart<'_>, key: &str) -> Result<String> {
    tag.try_get_attribute(key)
        .map_err(locator_error)?
        .ok_or_else(|| locator_error(format!("missing {key} on {}", tag.name().as_ref())))?
        .normalized_value(XmlVersion::Implicit1_0)
        .map(|s| s.into_owned())
        .map_err(locator_error)
}

fn locator(block: &str) -> Result<Locator> {
    let mut reader = Reader::from_str(block);
    let (mut name, mut matrix, mut bone, mut source_guid) = (None, None, None, None);
    let mut guid = None;
    let mut upgrade_info = BTreeMap::new();
    loop {
        match reader.read_event().map_err(locator_error)? {
            Event::Start(tag) | Event::Empty(tag) => match tag.name().as_ref() {
                "Name" => name = Some(attribute(&tag, "value")?),
                "GUID" => guid = Some(attribute(&tag, "value")?),
                "SrcGUID" => source_guid = Some(attribute(&tag, "value")?),
                "AttachToBone" => bone = Some(attribute(&tag, "BoneName")?),
                // Exhaust and other attachments can share a name across upgrades.
                "UpgradeInfo" => {
                    for attr in tag.attributes() {
                        let attr = attr.map_err(locator_error)?;
                        let value = attr
                            .normalized_value(XmlVersion::Implicit1_0)
                            .map_err(locator_error)?;
                        upgrade_info.insert(attr.key.as_ref().to_owned(), value.into_owned());
                    }
                }
                "SceneTransform" => {
                    // The source uses row vectors. Its row-major array is already
                    // the transpose in glTF column-major storage. Reflect both bases.
                    let mut converted = [0.; 16];
                    for (i, dst) in converted.iter_mut().enumerate() {
                        let (row, col) = (i / 4, i % 4);
                        let key = format!("value._{}{}", row + 1, col + 1);
                        let value = attribute(&tag, &key)?
                            .parse::<f32>()
                            .map_err(locator_error)?;
                        if !value.is_finite() {
                            return Err(locator_error(format!("non-finite {key}")));
                        }
                        *dst = if (row == 0) != (col == 0) {
                            -value
                        } else {
                            value
                        };
                    }
                    matrix = Some(converted);
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    let matrix = matrix.ok_or_else(|| locator_error("locator missing SceneTransform"))?;
    Ok(Locator {
        name: name.ok_or_else(|| locator_error("locator missing Name"))?,
        position: [matrix[12], matrix[13], matrix[14]],
        matrix,
        attached_to_bone: bone,
        guid,
        source_guid,
        upgrade_info,
    })
}

fn read_locators(xml: &str, warnings: &mut Vec<String>) -> Result<Vec<Locator>> {
    let mut reader = Reader::from_str(xml);
    let mut locators = Vec::new();
    loop {
        match reader.read_event().map_err(locator_error)? {
            Event::Start(tag) if tag.name().as_ref() == "Locator" => {
                let block = reader.read_text(tag.name()).map_err(locator_error)?;
                match locator(&block) {
                    Ok(record) => locators.push(record),
                    Err(e) => warnings.push(e.to_string()),
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if locators.is_empty() {
        warnings.push("Locators.xml contains no usable transforms".into());
    }
    Ok(locators)
}

fn wheel_data(assets: &CarAssets) -> Vec<Value> {
    assets.wheel_radii.iter().map(|(corner, radius)| {
        let bone = format!("wheel{corner}");
        let hub = assets.meshes.iter().find(|m| m.bone.as_deref() == Some(&bone))
            .and_then(|m| m.bone_pivot).map(gltf_car_space);
        json!({
            "corner":corner, "rotationBone":bone, "hubPosition":hub, "rollingRadiusM":radius,
            "outerControlArmMount": assets.suspension_mounts.get(corner).copied().map(gltf_car_space),
        })
    }).collect()
}

fn fitment_data(fitment: wheels::Fitment) -> Value {
    let axle = |[width, aspect, rim]: [f32; 3], track: Option<f32>| {
        json!({
            "tireWidthMm":width, "aspectPercent":aspect, "rimDiameterInches":rim, "outerTrackWidthM":track
        })
    };
    json!({
        "front": axle(fitment.front, fitment.track_outer[0]),
        "rear": axle(fitment.rear, fitment.track_outer[1]),
        "tireCompound":fitment.compound
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PatternFile {
    path: String,
    linear_peak: f32,
}

fn write_mask(car_output: &Path, file: &str, pattern: BeamPattern) -> Result<()> {
    // Grayscale PNG16 with a separate peak preserves linear HDR range and the
    // relative energy of different lamps. A black pattern remains black.
    let mut samples = Vec::with_capacity(pattern.red_f16.len() / 2);
    for pair in pattern.red_f16.chunks_exact(2) {
        let bits = u16::from_le_bytes([pair[0], pair[1]]);
        let v = half::f16::from_bits(bits).to_f32();
        let unit = if pattern.peak > 0. {
            v / pattern.peak
        } else {
            0.
        };
        samples.push((unit.clamp(0., 1.) * 65535.).round() as u16);
    }
    let image = image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(
        pattern.width,
        pattern.height,
        samples,
    )
    .ok_or_else(|| Error::Other("invalid projector pattern dimensions".into()))?;
    image
        .save_with_format(car_output.join(file), image::ImageFormat::Png)
        .map_err(|e| Error::Other(format!("write {file}: {e}")))
}

fn projector_data(beam: &HeadlightProjector, patterns: &BTreeMap<String, PatternFile>) -> Value {
    // Reflect the source quaternion across X, then turn the local +Z emitter
    // into the -Z emitter used by glTF spotlights.
    let [x, y, z, w] = beam.rotation;
    let norm = (x * x + y * y + z * z + w * w).sqrt();
    let rotation = [z / norm, w / norm, x / norm, y / norm];
    let [x, y, z, w] = rotation;
    let direction = [
        -2. * (x * z + w * y),
        2. * (w * x - y * z),
        2. * (x * x + y * y) - 1.,
    ];
    json!({
        "position":gltf_car_space(beam.position), "rotationXyzw":rotation, "direction":direction,
        "linearRgb":beam.color, "rangeM":beam.range, "presetIntensity":beam.intensity,
        "innerFullAngleDegrees":beam.inner_degrees, "outerFullAngleDegrees":beam.outer_degrees,
        "sourcePattern":beam.pattern, "pattern":beam.pattern.as_ref().and_then(|name| patterns.get(name))
    })
}

/// Write assembly.json and linear projector masks into an unpublished car package.
/// Optional source data that cannot be read is reported in the return value.
pub fn write_assembly(
    assets: &CarAssets,
    car_dir: &Path,
    car_output: &Path,
) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    let xml = fs::read_to_string(car_dir.join("Locators.xml")).map_err(locator_error);
    let locators = xml
        .and_then(|s| read_locators(&s, &mut warnings))
        .unwrap_or_else(|e| {
            warnings.push(e.to_string());
            Vec::new()
        });
    let fitment = match wheels::read_fitment(car_dir, &assets.car) {
        Ok(record) => record.map(fitment_data),
        Err(e) => {
            warnings.push(format!("Wheel fitment metadata unavailable: {e}"));
            None
        }
    };
    let mut pattern_files = BTreeMap::new();
    if let Some(library) = &assets.library_dir {
        match projectors::load_patterns(library, &assets.headlight_projectors, &mut warnings) {
            Ok(patterns) => {
                if !patterns.is_empty() {
                    fs::create_dir_all(car_output.join("lights"))?;
                }
                for (i, (source, pattern)) in patterns.into_iter().enumerate() {
                    let path = format!("lights/beam-{:02}.png", i + 1);
                    let linear_peak = pattern.peak;
                    write_mask(car_output, &path, pattern)?;
                    pattern_files.insert(source, PatternFile { path, linear_peak });
                }
            }
            Err(e) => warnings.push(format!("Headlight beam masks: {e}")),
        }
    } else if assets
        .headlight_projectors
        .iter()
        .any(|beam| beam.pattern.is_some())
    {
        warnings.push("Headlight beam masks require the shared car texture library".into());
    }
    let projectors: Vec<_> = assets
        .headlight_projectors
        .iter()
        .map(|p| projector_data(p, &pattern_files))
        .collect();
    let data = json!({
        "schemaVersion":1, "car":assets.car,
        "coordinateSystem":{
            "space":"glTF car-local", "lengthUnit":"metre", "handedness":"right",
            "up":"+Y", "forward":"+Z", "vehicleLeft":"+X", "matrixLayout":"column-major"
        },
        "locators":locators, "wheels":wheel_data(assets), "stockFitment":fitment,
        "headlightProjectors":projectors,
        "assemblyNotes":[
            "glTF mesh positions are already assembled. Locator matrices describe attachment frames.",
            "Source locators include upgrade variants. Match duplicate names with guid and upgradeInfo.",
            "Use wheel hubPosition and rollingRadiusM for rotating wheels. Source wheel locators can be offset from the rolling center.",
            "glTF node extras.bone and extras.bonePivot describe each draw's car-local attachment. For a movable lid, extras.panelHinge gives its shared skeleton pivot, unit axis, panel name and signed procedural opening angle in radians. Synthetic meshDoorLF and meshDoorRF pivots use the draw center.",
            "glTF material extras.lampChannels gives linear RGB and headlight, running and brake weights. Multiply the color by the largest enabled weight and any emissive texture. Lamps start off.",
            "Projector rotations aim local -Z along direction. Pattern PNGs are linear grayscale. Multiply the normalized sample by linearPeak to recover source mask intensity. The preview scales this intensity by presetIntensity divided by the largest pattern peak on the car."
        ],
        "warnings":warnings
    });
    fs::create_dir_all(car_output)?;
    fs::write(
        car_output.join("assembly.json"),
        serde_json::to_vec_pretty(&data)?,
    )?;
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_all_locator_axes_and_preserves_a_valid_sibling() {
        let src = [
            0., 0., 1., 0., 0., 1., 0., 0., -1., 0., 0., 0., -0.5, 0.3, 1.2, 1.,
        ];
        let attributes: String = src
            .iter()
            .enumerate()
            .map(|(i, v)| format!(" value._{}{}=\"{v}\"", i / 4 + 1, i % 4 + 1))
            .collect();
        let xml = format!("<CarLocators><Locator><Name value=\"broken\"/></Locator>\
            <Locator><Name value=\"seatCamLF\"/><SceneTransform{attributes}/>\
            <AttachToBone BoneName=\"<root>\"/><UpgradeInfo PartType=\"CarBody\"/></Locator></CarLocators>");
        let mut warnings = Vec::new();
        let locators = read_locators(&xml, &mut warnings).unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(locators.len(), 1);
        let l = &locators[0];
        assert_eq!(l.name, "seatCamLF");
        assert_eq!(l.position, [0.5, 0.3, 1.2]);
        assert_eq!((l.matrix[2], l.matrix[8]), (-1., 1.));
        assert_eq!(l.attached_to_bone.as_deref(), Some("<root>"));
        assert_eq!(l.upgrade_info["PartType"], "CarBody");
    }

    #[test]
    fn zero_rotation_source_projector_faces_car_forward() {
        let beam = HeadlightProjector {
            position: [-0.75, 0.6, 2.],
            rotation: [0., 0., 0., 1.],
            color: [1.; 3],
            range: 45.,
            intensity: 1.,
            inner_degrees: 40.,
            outer_degrees: 85.,
            pattern: None,
        };
        let p = projector_data(&beam, &BTreeMap::new());
        assert_eq!(p["position"], json!([0.75f32, 0.6f32, 2.]));
        assert_eq!(p["direction"], json!([0., 0., 1.]));
        assert_eq!(p["rotationXyzw"], json!([0., 1., 0., 0.]));
    }
}
