//! Bind opening panels to stock skeleton hinges in exported car space.
use crate::{assets::MeshAsset, export::gltf_car_space, Error, Result};
use forzatech_formats::modelbin::Skeleton;
use quick_xml::{events::Event, Reader};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const PANELS: [&str; 2] = ["hood", "trunk"];

fn main_bone(name: &str) -> Option<usize> {
    ["boneHood", "boneTrunk"]
        .iter()
        .position(|b| name.eq_ignore_ascii_case(b))
}

#[derive(Clone, Debug)]
struct Joint {
    pivot: [f32; 3],
    axis: [f32; 3],
}

#[derive(Clone, Default, Debug)]
pub struct PanelRig {
    events: Option<BTreeSet<String>>,
    joints: [Option<Joint>; 2],
    descendants: BTreeMap<String, usize>,
}

impl PanelRig {
    pub(crate) fn read_events(&mut self, xml: &str) -> Result<()> {
        let mut reader = Reader::from_str(xml);
        let mut events = BTreeSet::new();
        let mut has_events = false;
        loop {
            match reader
                .read_event()
                .map_err(|e| Error::Other(e.to_string()))?
            {
                Event::Empty(tag) | Event::Start(tag) => match tag.name().as_ref() {
                    "AutovistaEvents" => has_events = true,
                    "AutovistaEvent" => {
                        if let Some(name) = tag
                            .try_get_attribute("Name")
                            .map_err(|e| Error::Other(e.to_string()))?
                        {
                            events.insert(name.value.to_ascii_lowercase());
                        }
                    }
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
        }
        self.events = has_events.then_some(events);
        Ok(())
    }

    pub(crate) fn read_skeleton(&mut self, skel: &Skeleton, globals: &[[f32; 16]]) {
        for (index, bone) in skel.bones.iter().enumerate() {
            if let Some(panel) = main_bone(&bone.name) {
                let m = &globals[index];
                let pivot = gltf_car_space([m[12], m[13], m[14]]);
                let axis = gltf_car_space([m[0], m[1], m[2]]);
                let length = axis.iter().map(|f| f * f).sum::<f32>().sqrt();
                if length > 0.0001 && length.is_finite() {
                    self.joints[panel] = Some(Joint {
                        pivot,
                        axis: axis.map(|f| f / length),
                    });
                }
            }
            // Attached glass and badges follow their panel; lower struts attached
            // to the body keep their own frame even when their name includes "hood".
            let mut parent = bone.parent;
            for _ in 0..skel.bones.len() {
                let Some(b) = skel.bones.get(parent as usize) else {
                    break;
                };
                if let Some(panel) = main_bone(&b.name) {
                    self.descendants.insert(bone.name.to_lowercase(), panel);
                    break;
                }
                parent = b.parent;
            }
        }
    }

    fn panel(&self, mesh: &MeshAsset) -> Option<usize> {
        let bone = mesh.bone.as_deref().unwrap_or("root");
        let panel = main_bone(bone)
            .or_else(|| self.descendants.get(&bone.to_lowercase()).copied())
            .or_else(|| {
                // Some stock skins, liners and liveries bind to root even though
                // the car's shared skeleton holds the actual panel hinge.
                if !matches!(bone.to_ascii_lowercase().as_str(), "root" | "<root>") {
                    return None;
                }
                let source = mesh.source.to_ascii_lowercase();
                let parent = source.rsplit('/').nth(1)?;
                let name = mesh.name.to_ascii_lowercase();
                PANELS.iter().position(|&part| {
                    parent == part && name.contains(part) && !name.contains("bay")
                })
            })?;
        self.events
            .as_ref()
            .is_none_or(|events| events.contains(PANELS[panel]))
            .then_some(panel)
    }

    pub(crate) fn opening(&self, meshes: &[&MeshAsset]) -> PanelOpening {
        let mut joints = self.joints.clone();
        // Loose models may carry a rigid bone and pivot without the car skeleton.
        for mesh in meshes {
            if let (Some(panel), Some(pivot)) =
                (mesh.bone.as_deref().and_then(main_bone), mesh.bone_pivot)
            {
                joints[panel].get_or_insert(Joint {
                    pivot: gltf_car_space(pivot),
                    axis: [1., 0., 0.],
                });
            }
        }
        let mut levers = [0.0f32; 2];
        for mesh in meshes {
            let Some(panel) = self.panel(mesh) else {
                continue;
            };
            let Some(j) = &joints[panel] else { continue };
            for position in &mesh.positions {
                let [x, _, z] = gltf_car_space(*position);
                // Y component of axis × (vertex - hinge): the sign of the
                // initial rise. Use the farthest free edge across every draw.
                let rise = j.axis[2] * (x - j.pivot[0]) - j.axis[0] * (z - j.pivot[2]);
                if rise.abs() > levers[panel].abs() {
                    levers[panel] = rise
                }
            }
        }
        PanelOpening(std::array::from_fn(|i| {
            let j = joints[i].as_ref()?;
            (levers[i].abs() > 0.001).then_some(Hinge {
                part: if i == 0 { Panel::Hood } else { Panel::Trunk },
                pivot: j.pivot,
                axis: j.axis,
                open_angle_radians: levers[i].signum(),
            })
        }))
    }

    pub(crate) fn hinge<'a>(
        &self,
        mesh: &MeshAsset,
        opening: &'a PanelOpening,
    ) -> Option<&'a Hinge> {
        opening.0[self.panel(mesh)?].as_ref()
    }
}

pub(crate) struct PanelOpening([Option<Hinge>; 2]);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
    Hood,
    Trunk,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hinge {
    pub part: Panel,
    pub pivot: [f32; 3],
    pub axis: [f32; 3],
    pub open_angle_radians: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_bound_skins_rise_from_opposite_hinge_edges_and_fixed_lids_stay_put() {
        let mut rig = PanelRig::default();
        let pivot = [0., 0.8, 0.5];
        let skin = |z: f32| MeshAsset {
            source: "scene/hood/hood_a.modelbin".into(),
            name: "hood_a".into(),
            bone: Some("root".into()),
            positions: vec![[0., 0.8, z]],
            material: None,
            bone_pivot: None,
            lod: 0,
            lod_mask: 2,
            bucket_flags: 0,
            bucket_order: 0,
            normals: vec![],
            uvs: vec![],
            uvs1: vec![],
            ao_uvs: vec![], tangents: Default::default(),
            indices: vec![],
        };
        rig.joints[0] = Some(Joint {
            pivot,
            axis: [1., 0., 0.],
        });
        for z in [2., -1.] {
            let mesh = skin(z);
            let opening = rig.opening(&[&mesh]);
            let h = rig.hinge(&mesh, &opening).unwrap();
            assert_eq!(h.pivot, pivot);
            assert!(-(z - pivot[2]) * h.open_angle_radians.sin() > 0.);
        }
        rig.read_events("<AutovistaEvents><AutovistaEvent Name=\"Trunk\"/></AutovistaEvents>")
            .unwrap();
        let mesh = skin(2.);
        assert!(rig.hinge(&mesh, &rig.opening(&[&mesh])).is_none());
    }
}
