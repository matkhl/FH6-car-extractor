//! Viewing environments: an outdoor road at day, dusk or night under a physical
//! sky, and a studio with softbox reflections and a turntable floor.

use bevy::anti_alias::smaa::{Smaa, SmaaPreset};
use bevy::asset::RenderAssetUsages;
use bevy::camera::Exposure;
use bevy::image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::{
    atmosphere::ScatteringMedium, Atmosphere, AtmosphereEnvironmentMapLight, CascadeShadowConfigBuilder,
    GeneratedEnvironmentMapLight, Skybox, SunDisk,
};
use bevy::math::Affine2;
use bevy::pbr::{AtmosphereSettings, ScreenSpaceAmbientOcclusion};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension};
use bevy::render::view::Msaa;

pub const ROAD_HEIGHT: f32 = 0.01;
const DAY_SUN: Vec3 = Vec3::new(120.0, 160.0, 90.0);
const DAY_ILLUMINANCE: f32 = 12_000.0;
// The sky's environment light already fills the shadows; this only lifts them a little.
const DAY_AMBIENT: f32 = 250.0;
/// Bevy's default exposure suits interiors; direct sun needs about 1.3 stops less.
const DAY_EV100: f32 = 11.0;
const DAY_FOG: Color = Color::srgb(0.55, 0.72, 0.9);

pub fn install(app: &mut App) {
    app.init_resource::<SceneSettings>()
        .insert_resource(ClearColor(Color::srgb(0.42, 0.62, 0.86)))
        .insert_resource(GlobalAmbientLight { color: Color::WHITE, brightness: DAY_AMBIENT, ..default() })
        .add_systems(Startup, setup)
        .add_systems(Update, (apply_environment, apply_effects));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Environment {
    #[default]
    Day,
    Dusk,
    Night,
    Studio,
}

impl Environment {
    pub const ALL: [Environment; 4] = [Environment::Day, Environment::Dusk, Environment::Night, Environment::Studio];

    pub fn label(self) -> &'static str {
        match self {
            Environment::Day => "Day",
            Environment::Dusk => "Dusk",
            Environment::Night => "Night",
            Environment::Studio => "Studio",
        }
    }

    /// Low-light scenes use the game's night lamp exposure.
    pub fn low_light(self) -> bool {
        matches!(self, Environment::Dusk | Environment::Night)
    }
}

#[derive(Resource)]
pub struct SceneSettings {
    pub environment: Environment,
    pub bloom: bool,
    pub ambient_occlusion: bool,
}

impl Default for SceneSettings {
    fn default() -> Self {
        Self { environment: Environment::Day, bloom: true, ambient_occlusion: true }
    }
}

#[derive(Component)]
struct OutdoorOnly;

#[derive(Component)]
struct StudioOnly;

#[derive(Component)]
struct Sky;

#[derive(Resource)]
struct StudioMap(Handle<Image>);

fn repeat(mut image: Image) -> Image {
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        ..ImageSamplerDescriptor::linear()
    });
    image
}

fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    (h ^ (h >> 16)) as f32 / u32::MAX as f32
}

/// Fine asphalt grain with a few larger patches.
/// Thin flat strips along X and Z every `spacing` metres, within ±`extent`.
fn grid_mesh(extent: f32, spacing: f32, width: f32, y: f32) -> Mesh {
    let (mut positions, mut indices) = (Vec::new(), Vec::new());
    let count = (extent / spacing) as i32;
    let mut quad = |a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]| {
        let base = positions.len() as u32;
        positions.extend([a, b, c, d].map(|[x, z]| [x, y, z]));
        indices.extend([base, base + 2, base + 1, base, base + 3, base + 2]);
    };
    let h = width * 0.5;
    for i in -count..=count {
        let p = i as f32 * spacing;
        quad([-extent, p - h], [extent, p - h], [extent, p + h], [-extent, p + h]);
        quad([p - h, -extent], [p + h, -extent], [p + h, extent], [p - h, extent]);
    }
    let n = positions.len();
    Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; n])
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32, 0.0]; n])
        .with_inserted_indices(bevy::mesh::Indices::U32(indices))
}

fn asphalt() -> Image {
    const N: u32 = 256;
    let mut data = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let fine = hash(x, y);
            let coarse = hash(x / 16, y / 16) * 0.5 + hash(x / 64, y / 64) * 0.5;
            let stone = if hash(x.wrapping_add(7), y.wrapping_mul(3)) > 0.97 { 0.08 } else { 0.0 };
            let v = 0.085 + 0.03 * fine + 0.025 * coarse + stone;
            let c = (v.clamp(0.0, 1.0) * 255.0) as u8;
            data.extend([c, c, (c as f32 * 1.04).min(255.0) as u8, 255]);
        }
    }
    repeat(Image::new(
        Extent3d { width: N, height: N, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    ))
}

/// A studio cubemap: a dark room with a large overhead softbox and two strip lights.
fn studio_cubemap() -> Image {
    const N: usize = 128;
    let mut data: Vec<u8> = Vec::with_capacity(N * N * 6 * 8);
    // Face order: +X, -X, +Y, -Y, +Z, -Z.
    for face in 0..6 {
        for y in 0..N {
            for x in 0..N {
                let (u, v) = ((x as f32 + 0.5) / N as f32 * 2.0 - 1.0, (y as f32 + 0.5) / N as f32 * 2.0 - 1.0);
                let soft = |cu: f32, cv: f32, hu: f32, hv: f32| {
                    let du = ((u - cu).abs() - hu).max(0.0);
                    let dv = ((v - cv).abs() - hv).max(0.0);
                    (-(du * du + dv * dv) * 400.0).exp()
                };
                let value = match face {
                    2 => 0.04 + 7.0 * soft(0.0, 0.0, 0.55, 0.35),
                    3 => 0.03,
                    0 | 1 => 0.035 + 2.6 * soft(0.0, -0.15, 0.12, 0.6) * (1.0 - 0.3 * (v + 1.0) * 0.5),
                    _ => 0.03 + 0.5 * soft(0.0, -0.4, 0.8, 0.12),
                };
                // Neutral, slightly warm key.
                for c in [value * 1.02, value, value * 0.96, 1.0] {
                    data.extend(half::f16::from_f32(c).to_le_bytes());
                }
            }
        }
    }
    let mut image = Image::new(
        Extent3d { width: N as u32, height: N as u32, depth_or_array_layers: 6 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    image
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut media: ResMut<Assets<ScatteringMedium>>,
) {
    commands.spawn((Sky, Atmosphere::earth(media.add(ScatteringMedium::earth(128, 128)))));
    commands.spawn((
        Camera3d::default(),
        Exposure::default(),
        Msaa::Off,
        Smaa { preset: SmaaPreset::High },
        // Front and rear glass can overlap across the cabin.
        bevy::pbr::ScreenSpaceTransmission { steps: 2, ..default() },
        AtmosphereSettings::default(),
        AtmosphereEnvironmentMapLight::default(),
        DistanceFog {
            color: DAY_FOG,
            falloff: FogFalloff::Linear { start: 80.0, end: 320.0 },
            ..default()
        },
        Transform::from_xyz(0.0, 2.0, 8.0).looking_at(Vec3::new(0.0, 0.6, 0.0), Vec3::Y),
    ));
    commands.spawn((
        SunDisk::EARTH,
        DirectionalLight { illuminance: DAY_ILLUMINANCE, shadow_maps_enabled: true, ..default() },
        // Car-sized cascades keep the contact shadow crisp.
        CascadeShadowConfigBuilder { num_cascades: 3, first_cascade_far_bound: 8.0, maximum_distance: 60.0, ..default() }.build(),
        Transform::from_translation(DAY_SUN).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // Outdoor ground: verge, road, and painted lines.
    let ground = materials.add(StandardMaterial {
        base_color: Color::srgb(0.07, 0.075, 0.065),
        perceptual_roughness: 0.95,
        ..default()
    });
    commands.spawn((OutdoorOnly, Mesh3d(meshes.add(Plane3d::default().mesh().size(800.0, 800.0))), MeshMaterial3d(ground)));
    // A grid over road and verge for judging distance and speed: 5 m lines, heavier
    // every 25 m. It lies just above the asphalt and below the painted markings.
    for (spacing, width, shade) in [(5.0, 0.05, 0.15), (25.0, 0.12, 0.22)] {
        let lines = materials.add(StandardMaterial {
            base_color: Color::srgb(shade, shade * 1.03, shade * 0.95),
            perceptual_roughness: 0.95,
            ..default()
        });
        let y = ROAD_HEIGHT + if spacing > 10.0 { 0.0012 } else { 0.0008 };
        commands.spawn((OutdoorOnly, Mesh3d(meshes.add(grid_mesh(250.0, spacing, width, y))), MeshMaterial3d(lines)));
    }
    let road_texture = images.add(asphalt());
    let road = materials.add(StandardMaterial {
        base_color_texture: Some(road_texture),
        perceptual_roughness: 0.82,
        uv_transform: Affine2::from_scale(Vec2::new(4.0, 160.0)),
        ..default()
    });
    commands.spawn((
        OutdoorOnly,
        Mesh3d(meshes.add(Plane3d::default().mesh().size(12.0, 600.0))),
        MeshMaterial3d(road),
        Transform::from_xyz(0.0, ROAD_HEIGHT, 0.0),
    ));
    let paint = materials.add(StandardMaterial {
        base_color: Color::srgb(0.78, 0.78, 0.74),
        perceptual_roughness: 0.6,
        ..default()
    });
    let edge = meshes.add(Plane3d::default().mesh().size(0.15, 600.0));
    for x in [-5.6, 5.6] {
        commands.spawn((OutdoorOnly, Mesh3d(edge.clone()), MeshMaterial3d(paint.clone()), Transform::from_xyz(x, ROAD_HEIGHT + 0.0025, 0.0)));
    }
    let dash = meshes.add(Plane3d::default().mesh().size(0.12, 3.0));
    for i in -50..50 {
        commands.spawn((
            OutdoorOnly,
            Mesh3d(dash.clone()),
            MeshMaterial3d(paint.clone()),
            Transform::from_xyz(0.0, ROAD_HEIGHT + 0.0025, i as f32 * 6.0),
        ));
    }

    // Studio: dark floor with a satin turntable.
    let floor = materials.add(StandardMaterial {
        base_color: Color::srgb(0.035, 0.036, 0.04),
        perceptual_roughness: 0.55,
        ..default()
    });
    commands.spawn((StudioOnly, Visibility::Hidden, Mesh3d(meshes.add(Plane3d::default().mesh().size(200.0, 200.0))), MeshMaterial3d(floor)));
    let table = materials.add(StandardMaterial {
        base_color: Color::srgb(0.09, 0.09, 0.1),
        perceptual_roughness: 0.32,
        metallic: 0.0,
        ..default()
    });
    commands.spawn((
        StudioOnly,
        Visibility::Hidden,
        Mesh3d(meshes.add(Cylinder::new(4.2, 0.02))),
        MeshMaterial3d(table),
        Transform::from_xyz(0.0, 0.0, 0.0),
    ));
    commands.insert_resource(StudioMap(images.add(studio_cubemap())));
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn apply_environment(
    mut commands: Commands,
    settings: Res<SceneSettings>,
    mut last: Local<Option<Environment>>,
    studio_map: Res<StudioMap>,
    mut media: ResMut<Assets<ScatteringMedium>>,
    sky: Query<Entity, With<Sky>>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut clear: ResMut<ClearColor>,
    mut sun: Query<(&mut DirectionalLight, &mut Transform), With<SunDisk>>,
    camera: Query<Entity, With<Camera3d>>,
    mut camera_settings: Query<(&mut Exposure, &mut DistanceFog), With<Camera3d>>,
    mut outdoor: Query<&mut Visibility, (With<OutdoorOnly>, Without<StudioOnly>)>,
    mut studio: Query<&mut Visibility, (With<StudioOnly>, Without<OutdoorOnly>)>,
) {
    let env = settings.environment;
    if *last == Some(env) {
        return;
    }
    let Ok(cam) = camera.single() else { return };
    let Ok((mut sun, mut transform)) = sun.single_mut() else { return };
    let Ok((mut exposure, mut fog)) = camera_settings.single_mut() else { return };
    let is_studio = env == Environment::Studio;
    for mut v in &mut outdoor {
        *v = if is_studio { Visibility::Hidden } else { Visibility::Inherited };
    }
    for mut v in &mut studio {
        *v = if is_studio { Visibility::Inherited } else { Visibility::Hidden };
    }
    if is_studio {
        for e in &sky {
            commands.entity(e).despawn();
        }
        commands
            .entity(cam)
            .remove::<(AtmosphereSettings, AtmosphereEnvironmentMapLight)>()
            .insert((
                GeneratedEnvironmentMapLight { environment_map: studio_map.0.clone(), intensity: 2200.0, ..default() },
                Skybox { image: Some(studio_map.0.clone()), brightness: 700.0, ..default() },
            ));
        // A soft overhead key for the floor shadow.
        *transform = Transform::from_xyz(2.0, 10.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y);
        sun.illuminance = 4000.0;
        ambient.brightness = 60.0;
        *exposure = Exposure { ev100: 9.0 };
        fog.color = Color::srgb(0.02, 0.02, 0.024);
        fog.falloff = FogFalloff::Linear { start: 40.0, end: 140.0 };
        clear.0 = Color::srgb(0.02, 0.02, 0.024);
    } else {
        if sky.is_empty() {
            commands.spawn((Sky, Atmosphere::earth(media.add(ScatteringMedium::earth(128, 128)))));
        }
        commands
            .entity(cam)
            .remove::<(GeneratedEnvironmentMapLight, Skybox)>()
            .insert((AtmosphereSettings::default(), AtmosphereEnvironmentMapLight::default()));
        let (position, illuminance, fill, ev, fog_color) = match env {
            Environment::Dusk => (Vec3::new(120.0, -3.0, 90.0), 1600.0, 12.0, 4.5, Color::srgb(0.13, 0.14, 0.19)),
            Environment::Night => (Vec3::new(120.0, -40.0, 90.0), 0.0, 1.5, 2.8, Color::srgb(0.02, 0.025, 0.04)),
            _ => (DAY_SUN, DAY_ILLUMINANCE, DAY_AMBIENT, DAY_EV100, DAY_FOG),
        };
        *transform = Transform::from_translation(position).looking_at(Vec3::ZERO, Vec3::Y);
        sun.illuminance = illuminance;
        ambient.brightness = fill;
        *exposure = Exposure { ev100: ev };
        fog.color = fog_color;
        fog.falloff = FogFalloff::Linear { start: 80.0, end: 320.0 };
        clear.0 = fog_color;
    }
    *last = Some(env);
}

fn apply_effects(
    mut commands: Commands,
    settings: Res<SceneSettings>,
    camera: Query<(Entity, Has<Bloom>, Has<ScreenSpaceAmbientOcclusion>), With<Camera3d>>,
) {
    let Ok((cam, bloom, ao)) = camera.single() else { return };
    if settings.bloom != bloom {
        if settings.bloom {
            commands.entity(cam).insert(Bloom { intensity: 0.04, ..Bloom::NATURAL });
        } else {
            commands.entity(cam).remove::<Bloom>();
        }
    }
    if settings.ambient_occlusion != ao {
        if settings.ambient_occlusion {
            commands.entity(cam).insert(ScreenSpaceAmbientOcclusion::default());
        } else {
            commands.entity(cam).remove::<ScreenSpaceAmbientOcclusion>();
        }
    }
}
