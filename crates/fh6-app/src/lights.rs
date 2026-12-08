use bevy::asset::RenderAssetUsages;
use bevy::camera::Exposure;
use bevy::gltf::GltfMaterialExtras;
use bevy::light::SpotLightTexture;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use fh6_core::lamp::LampChannels;
use fh6_core::projectors::{BeamPattern, HeadlightProjector};
use std::collections::BTreeMap;

use crate::CarMotion;

// TimeOfDay_Brio.ppr's EmissiveScales.CarEmissiveEV curves are
// constant for PG_CarPark_Sunny and Forte_Night_01_Summer, respectively.
const DAY_LAMP_SCALE: f32 = 3_200.;
const DUSK_LAMP_SCALE: f32 = 155.;

#[derive(Resource, Default)]
pub(crate) struct CarLights {
    pub headlights: bool,
    pub running: bool,
    pub inspect_brakes: bool,
    pub dusk: bool,
    pub editing_filter: bool,
}

impl CarLights {
    fn factor(&self, channels: LampChannels, braking: bool) -> f32 {
        let head = if self.headlights {
            channels.headlight
        } else {
            0.0
        };
        let tail = if self.running { channels.running } else { 0.0 };
        let stop = if braking || self.inspect_brakes {
            channels.brake
        } else {
            0.0
        };
        head.max(tail).max(stop)
    }
}

#[derive(Component)]
struct LampMaterial {
    channels: LampChannels,
    last_factor: Option<f32>,
}

#[derive(Component)]
struct RoadProjector;

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CarLights>()
        .add_systems(
            Update,
            (toggle_lights, bind_materials, update_lamps, update_beams)
                .chain()
                .after(crate::drive_car),
        )
        .add_systems(Update, update_daylight);
}

fn toggle_lights(keys: Res<ButtonInput<KeyCode>>, mut lights: ResMut<CarLights>) {
    if keys.just_pressed(KeyCode::KeyL) && !lights.editing_filter {
        lights.headlights = !lights.headlights;
        lights.running = lights.headlights;
    }
}

fn bind_materials(
    mut commands: Commands,
    sources: Query<(Entity, &GltfMaterialExtras), Added<GltfMaterialExtras>>,
) {
    for (entity, extras) in &sources {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&extras.value) else {
            continue;
        };
        let Some(channels) = value.get("lampChannels") else {
            continue;
        };
        if let Ok(channels) = serde_json::from_value(channels.clone()) {
            commands.entity(entity).insert(LampMaterial {
                channels,
                last_factor: None,
            });
        }
    }
}

fn update_lamps(
    lights: Res<CarLights>,
    motion: Res<CarMotion>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut lamps: Query<(&MeshMaterial3d<StandardMaterial>, &mut LampMaterial)>,
) {
    let scale = if lights.dusk { DUSK_LAMP_SCALE } else { DAY_LAMP_SCALE };
    for (handle, mut lamp) in &mut lamps {
        let factor = lights.factor(lamp.channels, motion.braking) * scale;
        if lamp.last_factor == Some(factor) {
            continue;
        }
        let [r, g, b] = lamp.channels.color.map(|c| c * factor);
        let emissive = LinearRgba::rgb(r, g, b);
        let Some(mut material) = materials.get_mut(&handle.0) else {
            continue;
        };
        material.emissive = emissive;
        material.emissive_exposure_weight = 1.;
        lamp.last_factor = Some(factor);
    }
}

fn projector_transform(beam: &HeadlightProjector) -> Transform {
    // FH places the vehicle's left at -X. The +Z-forward glTF puts it at +X.
    // Conjugating the source rotation by this reflection negates its Y/Z terms.
    let [qx, qy, qz, qw] = beam.rotation;
    let rotation =
        Quat::from_xyzw(qx, -qy, -qz, qw).normalize() * Quat::from_rotation_y(std::f32::consts::PI); // Bevy spots emit along -Z
    Transform::from_translation(fh6_core::export::gltf_car_space(beam.position).into())
        .with_rotation(rotation)
}

pub(crate) fn spawn_beams(
    commands: &mut Commands,
    parent: Entity,
    beams: &[HeadlightProjector],
    patterns: BTreeMap<String, BeamPattern>,
    images: &mut Assets<Image>,
) {
    // Interpret the fixture preset as peak candela. The paired HDR textures
    // encode the beam shape and their relative brightness on the two sides.
    let peak = patterns.values().map(|p| p.peak).fold(0., f32::max);
    let textures: BTreeMap<_, _> = patterns
        .into_iter()
        .map(|(name, p)| {
            let extent = Extent3d {
                width: p.width,
                height: p.height,
                depth_or_array_layers: 1,
            };
            let image = Image::new(
                extent,
                TextureDimension::D2,
                p.red_f16,
                TextureFormat::R16Float,
                RenderAssetUsages::RENDER_WORLD,
            );
            (name, images.add(image))
        })
        .collect();
    for beam in beams {
        let [r, g, b] = beam.color;
        let pattern = beam.pattern.as_ref().and_then(|name| textures.get(name));
        let candela = if pattern.is_some() && peak > 0.0 {
            beam.intensity / peak
        } else {
            beam.intensity
        };
        let mut entity = commands.spawn((
            RoadProjector,
            SpotLight {
                color: Color::linear_rgb(r, g, b),
                // Bevy accepts lumens and divides by 4π in its light extraction.
                intensity: candela * (4.0 * std::f32::consts::PI),
                range: beam.range,
                inner_angle: beam.inner_degrees.to_radians() * 0.5,
                outer_angle: beam.outer_degrees.to_radians() * 0.5,
                ..default()
            },
            projector_transform(beam),
            Visibility::Hidden,
            ChildOf(parent),
        ));
        if let Some(texture) = pattern {
            entity.insert(SpotLightTexture {
                image: texture.clone(),
            });
        }
    }
}

fn update_beams(lights: Res<CarLights>, mut beams: Query<&mut Visibility, With<RoadProjector>>) {
    let visibility = if lights.headlights {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for mut beam in &mut beams {
        beam.set_if_neq(visibility);
    }
}

fn update_daylight(
    lights: Res<CarLights>,
    mut last: Local<Option<bool>>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut sun: Query<(&mut DirectionalLight, &mut Transform), With<bevy::light::SunDisk>>,
    mut camera: Query<(&mut Exposure, &mut DistanceFog), With<Camera3d>>,
) {
    if *last == Some(lights.dusk) {
        return;
    }
    let Ok((mut sun, mut transform)) = sun.single_mut() else {
        return;
    };
    let (position, illuminance, fill) = if lights.dusk {
        (Vec3::new(120., -3., 90.), 1600., 8.)
    } else {
        (crate::DAY_SUN, crate::DAY_ILLUMINANCE, crate::DAY_AMBIENT)
    };
    *transform = Transform::from_translation(position).looking_at(Vec3::ZERO, Vec3::Y);
    sun.illuminance = illuminance;
    ambient.brightness = fill;
    if let Ok((mut exposure, mut fog)) = camera.single_mut() {
        *exposure = if lights.dusk {
            Exposure { ev100: 5.0 }
        } else {
            Exposure::default()
        };
        fog.color = if lights.dusk {
            Color::srgb(0.13, 0.14, 0.19)
        } else {
            crate::DAY_FOG
        };
    }
    *last = Some(lights.dusk);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_projector_keeps_its_side_and_downward_aim_in_gltf_space() {
        let aim = Quat::from_rotation_y(0.1) * Quat::from_rotation_x(0.2);
        let beam = HeadlightProjector {
            position: [-0.71, 0.4, 2.18],
            rotation: aim.to_array(),
            color: [1.; 3],
            range: 45.,
            intensity: 10000.,
            inner_degrees: 40.,
            outer_degrees: 85.,
            pattern: None,
        };
        let tf = projector_transform(&beam);
        assert_eq!(tf.translation, Vec3::new(0.71, 0.4, 2.18));
        let source = aim * Vec3::Z;
        assert!(tf
            .forward()
            .as_vec3()
            .abs_diff_eq(Vec3::new(-source.x, source.y, source.z), 1e-6));
    }

    #[test]
    fn releasing_brakes_restores_the_running_filament() {
        let channels = LampChannels {
            trigger: 69,
            color: [1., 0., 0.],
            headlight: 0.,
            running: 0.125,
            brake: 1.,
        };
        let mut lights = CarLights::default();
        assert_eq!(lights.factor(channels, false), 0.);
        lights.running = true;
        assert_eq!(lights.factor(channels, true), 1.);
        assert_eq!(lights.factor(channels, false), 0.125);
        lights.running = false;
        lights.inspect_brakes = true;
        assert_eq!(lights.factor(channels, false), 1.);
    }
}
