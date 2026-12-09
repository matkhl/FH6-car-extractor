//! Driving, wheels, body motion and opening panels in the preview.

pub mod sim;

use crate::{CarRoot, LoadedCar, PartAnim, UiFocus};
use bevy::gltf::GltfExtras;
use bevy::prelude::*;
use sim::{Input, Spec, Vehicle};

pub fn install(app: &mut App) {
    app.insert_resource(Car::new(Spec::default()))
        .init_resource::<BodyPose>()
        .init_resource::<PanelSounds>()
        .add_systems(
            Update,
            (
                tag_nodes,
                measure_chassis,
                drive,
                body_motion,
                animate_wheels,
                animate_body_and_parts,
            )
                .chain()
                .in_set(crate::Stage::Simulate),
        );
}

#[derive(Resource)]
pub struct Car {
    pub sim: Vehicle,
    /// Set when the car's geometry or engine data has changed the spec.
    position: Vec3,
}

impl Car {
    pub fn new(spec: Spec) -> Self {
        Self { sim: Vehicle::new(spec), position: Vec3::ZERO }
    }

    /// Back to rest at the origin, keeping the car's properties.
    pub fn reset(&mut self) {
        let spec = self.sim.spec.clone();
        let starting = self.sim.starting;
        self.sim = Vehicle::new(spec);
        self.sim.starting = starting;
        self.position = Vec3::ZERO;
    }

    /// Replace engine and gearing data, keeping the measured chassis.
    pub fn set_drivetrain(&mut self, mut spec: Spec) {
        spec.wheelbase = self.sim.spec.wheelbase;
        spec.track = self.sim.spec.track;
        let (speed, yaw) = (self.sim.speed, self.sim.yaw);
        self.sim = Vehicle::new(spec);
        self.sim.speed = speed;
        self.sim.yaw = yaw;
    }
}

/// Sounds for panels that started to open or close this frame (`AV_DOOROPEN_L`, …).
#[derive(Resource, Default)]
pub struct PanelSounds(pub Vec<&'static str>);

/// A rim, tire, rotor or caliper attached to a stock wheel pivot.
#[derive(Component)]
pub struct WheelVisual {
    pub front: bool,
    pub rotates: bool,
    pub pivot: Vec3,
    pub radius: f32,
    pub spin: f32,
    pub base: Transform,
}

/// A body mesh: it leans with the body; wheels do not.
#[derive(Component)]
pub struct BodyNode {
    base: Transform,
}

/// A car mesh that can move with its skeleton bone (doors, hood, trunk).
#[derive(Component, Clone)]
pub struct CarPart {
    pub bone: String,
    pub pivot: Vec3,
    pub panel: Option<fh6_core::panels::Hinge>,
}

/// Body pitch and roll as a spring-damper on top of the suspension.
#[derive(Resource, Default)]
pub struct BodyPose {
    pitch: f32,
    roll: f32,
    pitch_rate: f32,
    roll_rate: f32,
    pub matrix: Mat4,
}

/// Tag each loaded mesh node from its exported metadata.
fn tag_nodes(mut commands: Commands, q: Query<(Entity, &GltfExtras, &Transform), Added<GltfExtras>>) {
    for (entity, extras, tf) in &q {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&extras.value) else { continue };
        let bone = value.get("bone").and_then(|v| v.as_str());
        let pivot = value
            .get("bonePivot")
            .and_then(|v| v.as_array())
            .filter(|p| p.len() == 3)
            .map(|p| Vec3::from_array([0, 1, 2].map(|i| p[i].as_f64().unwrap_or(0.0) as f32)));
        let (Some(bone), Some(pivot)) = (bone, pivot) else {
            commands.entity(entity).insert(BodyNode { base: *tf });
            continue;
        };
        let lower = bone.to_ascii_lowercase();
        if let Some(radius) = value.get("wheelRadius").and_then(|v| v.as_f64()) {
            commands.entity(entity).insert(WheelVisual {
                front: lower.ends_with('f'),
                rotates: lower.starts_with("wheel"),
                pivot,
                radius: radius as f32,
                spin: 0.0,
                base: *tf,
            });
        } else {
            let panel = value.get("panelHinge").and_then(|v| serde_json::from_value(v.clone()).ok());
            commands.entity(entity).insert((
                BodyNode { base: *tf },
                CarPart { bone: bone.to_string(), pivot, panel },
            ));
        }
    }
}

/// Wheelbase and front track from the stock wheel pivots.
fn measure_chassis(mut car: ResMut<Car>, added: Query<(), Added<WheelVisual>>, wheels: Query<&WheelVisual>) {
    if added.is_empty() {
        return;
    }
    let rotating: Vec<&WheelVisual> = wheels.iter().filter(|w| w.rotates).collect();
    let mean = |front: bool| {
        let set: Vec<_> = rotating.iter().filter(|w| w.front == front).collect();
        (!set.is_empty()).then(|| set.iter().map(|w| w.pivot).sum::<Vec3>() / set.len() as f32)
    };
    if let (Some(front), Some(rear)) = (mean(true), mean(false)) {
        let wheelbase = front.z - rear.z;
        if (1.2..6.0).contains(&wheelbase) {
            car.sim.spec.wheelbase = wheelbase;
        }
        let track = rotating
            .iter()
            .filter(|w| w.front)
            .map(|w| w.pivot.x.abs() * 2.0)
            .fold(0.0, f32::max);
        if track > 0.5 {
            car.sim.spec.track = track;
        }
    }
}

fn drive(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<UiFocus>,
    mut car: ResMut<Car>,
    mut cars: Query<&mut Transform, With<CarRoot>>,
    loaded: Res<LoadedCar>,
) {
    let enabled = !focus.keyboard;
    let pressed = |k: KeyCode| enabled && keys.pressed(k);
    let input = Input {
        forward: pressed(KeyCode::KeyW),
        back: pressed(KeyCode::KeyS),
        steer: f32::from(u8::from(pressed(KeyCode::KeyA))) - f32::from(u8::from(pressed(KeyCode::KeyD))),
        handbrake: pressed(KeyCode::Space),
    };
    if enabled && keys.just_pressed(KeyCode::KeyR) {
        car.reset();
    }
    // Fixed sub-steps keep the gearbox and limiter timing independent of frame rate.
    let mut dt = time.delta_secs().min(0.1);
    while dt > 1e-5 {
        let step = dt.min(1.0 / 120.0);
        car.sim.step(step, input);
        let [x, z] = car.sim.forward();
        let speed = car.sim.speed;
        car.position += Vec3::new(x, 0.0, z) * speed * step;
        dt -= step;
    }
    let Ok(mut tf) = cars.single_mut() else { return };
    tf.translation = car.position + Vec3::Y * loaded.ride_height;
    tf.rotation = Quat::from_rotation_y(car.sim.yaw);
}

fn body_motion(time: Res<Time>, car: Res<Car>, loaded: Res<LoadedCar>, mut pose: ResMut<BodyPose>) {
    let dt = time.delta_secs().min(0.05);
    // Nose dives under braking and lifts under power; the body rolls out of the turn.
    // About a degree at full effort, like a stiff sports-car setup.
    let pitch_target = (car.sim.accel * 0.0012).clamp(-0.015, 0.015);
    let roll_target = (car.sim.lateral * 0.0014).clamp(-0.018, 0.018);
    let (omega, zeta) = (13.0, 0.8);
    let pose = pose.as_mut();
    for (angle, rate, target) in [
        (&mut pose.pitch, &mut pose.pitch_rate, pitch_target),
        (&mut pose.roll, &mut pose.roll_rate, roll_target),
    ] {
        let accel = omega * omega * (target - *angle) - 2.0 * zeta * omega * *rate;
        *rate += accel * dt;
        *angle += *rate * dt;
    }
    let (min, max) = loaded.bounds.unwrap_or((Vec3::new(-1.0, 0.0, -2.2), Vec3::new(1.0, 1.3, 2.2)));
    let centre = Vec3::new(0.0, min.y + (max.y - min.y) * 0.35, (min.z + max.z) * 0.5);
    // glTF car space: +Z forward, +X left. Positive pitch lifts the nose.
    let rotation = Quat::from_rotation_x(-pose.pitch) * Quat::from_rotation_z(pose.roll);
    pose.matrix = Mat4::from_translation(centre) * Mat4::from_quat(rotation) * Mat4::from_translation(-centre);
}

/// Spin tires, rims and rotors together; front wheels steer with Ackermann geometry.
fn animate_wheels(time: Res<Time>, car: Res<Car>, mut wheels: Query<(&mut WheelVisual, &mut Transform)>) {
    let dt = time.delta_secs().min(0.05);
    for (mut wheel, mut tf) in &mut wheels {
        if wheel.rotates {
            wheel.spin = (wheel.spin + car.sim.speed * dt / wheel.radius).rem_euclid(std::f32::consts::TAU);
        }
        let steer = if wheel.front { car.sim.wheel_angle(wheel.pivot.x) } else { 0.0 };
        let r = Quat::from_rotation_y(steer) * Quat::from_rotation_x(wheel.spin);
        let m = Mat4::from_translation(wheel.pivot) * Mat4::from_quat(r) * Mat4::from_translation(-wheel.pivot) * wheel.base.to_matrix();
        *tf = Transform::from_matrix(m);
    }
}

/// Keys 1..4 open and close the doors, hood and trunk about their real hinges.
fn animate_body_and_parts(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<UiFocus>,
    pose: Res<BodyPose>,
    mut anim: ResMut<PartAnim>,
    mut sounds: ResMut<PanelSounds>,
    mut nodes: Query<(&BodyNode, Option<&CarPart>, &mut Transform)>,
) {
    use KeyCode::*;
    let toggles: [(KeyCode, &str, &str); 4] = [
        (Digit1, "AV_DOOROPEN_L", "AV_DOORCLOSE_L"),
        (Digit2, "AV_DOOROPEN_R", "AV_DOORCLOSE_R"),
        (Digit3, "AV_HOODOPEN", "AV_HOODCLOSE"),
        (Digit4, "AV_TRUNKOPEN", "AV_TRUNKCLOSE"),
    ];
    if !focus.keyboard {
        for (i, (key, open, close)) in toggles.iter().enumerate() {
            if keys.just_pressed(*key) {
                anim.targets[i] = !anim.targets[i];
                sounds.0.push(if anim.targets[i] { open } else { close });
            }
        }
    }
    let step = (time.delta_secs() * 2.5).min(1.0);
    for i in 0..4 {
        let goal = if anim.targets[i] { 1.0 } else { 0.0 };
        anim.open[i] += (goal - anim.open[i]) * step;
    }
    let [dl, dr, hood, trunk] = anim.open;
    for (body, part, mut tf) in &mut nodes {
        let mut m = body.base.to_matrix();
        if let Some(part) = part {
            let b = part.bone.to_ascii_lowercase();
            let hinge = if let Some(h) = &part.panel {
                let t = if h.part == fh6_core::panels::Panel::Hood { hood } else { trunk };
                Some((t, Vec3::from_array(h.pivot), Vec3::from_array(h.axis), h.open_angle_radians))
            } else if b.contains("doorlf") {
                Some((dl, part.pivot, Vec3::Y, -1.15))
            } else if b.contains("doorrf") {
                Some((dr, part.pivot, Vec3::Y, 1.15))
            } else {
                None
            };
            if let Some((t, pivot, axis, angle)) = hinge {
                m = Mat4::from_translation(pivot) * Mat4::from_quat(Quat::from_axis_angle(axis, angle * t)) * Mat4::from_translation(-pivot) * m;
            }
        }
        *tf = Transform::from_matrix(pose.matrix * m);
    }
}
