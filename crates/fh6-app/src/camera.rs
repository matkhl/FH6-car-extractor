//! Preview camera: a damped orbit framed to the car, a chase mode, preset
//! shots and a slow turntable. The 3D view renders only between the panels.

use crate::{CarRoot, LoadedCar, UiFocus};
use crate::vehicle::Car;
use bevy::camera::Viewport;
use bevy::input::mouse::{AccumulatedMouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

pub fn install(app: &mut App) {
    app.init_resource::<CameraRig>()
        .add_systems(Update, (frame_new_car, controls, follow).chain().in_set(crate::Stage::Present));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Orbit,
    Chase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shot {
    FrontThreeQuarter,
    RearThreeQuarter,
    Side,
    Front,
    Top,
    Wheel,
}

impl Shot {
    pub const ALL: [Shot; 6] = [Shot::FrontThreeQuarter, Shot::RearThreeQuarter, Shot::Side, Shot::Front, Shot::Top, Shot::Wheel];

    pub fn label(self) -> &'static str {
        match self {
            Shot::FrontThreeQuarter => "Front ¾",
            Shot::RearThreeQuarter => "Rear ¾",
            Shot::Side => "Side",
            Shot::Front => "Front",
            Shot::Top => "Top",
            Shot::Wheel => "Wheel",
        }
    }

    /// Yaw (relative to the car, 0 = in front), pitch and distance as a fraction of the framing distance.
    fn pose(self) -> (f32, f32, f32) {
        use std::f32::consts::PI;
        match self {
            Shot::FrontThreeQuarter => (0.75, 0.16, 1.0),
            Shot::RearThreeQuarter => (PI - 0.75, 0.18, 1.0),
            Shot::Side => (PI / 2.0, 0.06, 1.05),
            Shot::Front => (0.0, 0.08, 1.0),
            Shot::Top => (0.6, 1.2, 1.25),
            Shot::Wheel => (0.95, 0.05, 0.42),
        }
    }
}

#[derive(Resource)]
pub struct CameraRig {
    pub mode: Mode,
    pub turntable: bool,
    /// Targets and smoothed values: yaw relative to the car (0 = in front), pitch, distance.
    yaw: f32,
    pitch: f32,
    distance: f32,
    yaw_s: f32,
    pitch_s: f32,
    distance_s: f32,
    /// Look-at offset in car space, set by panning and by the wheel shot.
    pan: Vec3,
    pan_s: Vec3,
    /// Distance that fits the whole car in view.
    pub framing: f32,
    pub fov: f32,
    fov_s: f32,
    pub viewport: Option<Rect>,
    idle: f32,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            mode: Mode::Orbit,
            turntable: false,
            yaw: 0.75,
            pitch: 0.16,
            distance: 7.5,
            yaw_s: 0.75,
            pitch_s: 0.16,
            distance_s: 7.5,
            pan: Vec3::ZERO,
            pan_s: Vec3::ZERO,
            framing: 7.5,
            fov: 36f32.to_radians(),
            fov_s: 36f32.to_radians(),
            viewport: None,
            idle: 0.0,
        }
    }
}

impl CameraRig {
    pub fn shot(&mut self, shot: Shot, loaded: &LoadedCar) {
        let (yaw, pitch, distance) = shot.pose();
        self.mode = Mode::Orbit;
        self.yaw = yaw;
        self.pitch = pitch;
        self.distance = self.framing * distance;
        self.pan = Vec3::ZERO;
        if shot == Shot::Wheel {
            if let Some((min, max)) = loaded.bounds {
                // Front-left wheel: +X is the car's left, +Z its front.
                let front = min.z + (max.z - min.z) * 0.8;
                self.pan = Vec3::new(max.x * 0.9, -(loaded.focus_height - 0.35).max(0.0), front);
            }
        }
    }

    pub fn frame(&mut self) {
        self.distance = self.framing;
        self.pan = Vec3::ZERO;
    }
}

fn frame_new_car(mut rig: ResMut<CameraRig>, loaded: Res<LoadedCar>, mut last: Local<Option<Entity>>) {
    if loaded.root == *last {
        return;
    }
    *last = loaded.root;
    let (min, max) = loaded.bounds.unwrap_or((Vec3::splat(-2.0), Vec3::splat(2.0)));
    let radius = ((max - min) * 0.5).length().max(0.5);
    rig.framing = radius / (rig.fov * 0.5).sin() * 1.08;
    rig.frame();
}

fn controls(
    mut rig: ResMut<CameraRig>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<UiFocus>,
    motion: Res<AccumulatedMouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    loaded: Res<LoadedCar>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    let over_view = windows
        .single()
        .ok()
        .and_then(|w| w.cursor_position())
        .zip(rig.viewport)
        .is_some_and(|(cursor, rect)| rect.contains(cursor));
    let delta = motion.delta;
    let mut active = false;
    if over_view && !focus.pointer {
        if buttons.pressed(MouseButton::Left) && delta != Vec2::ZERO {
            rig.yaw -= delta.x * 0.006;
            rig.pitch = (rig.pitch + delta.y * 0.005).clamp(-0.1, 1.45);
            active = true;
        }
        if (buttons.pressed(MouseButton::Right) || buttons.pressed(MouseButton::Middle)) && delta != Vec2::ZERO {
            // Pan in the view plane, scaled to the distance.
            let scale = rig.distance_s * 0.0015;
            let (s, c) = rig.yaw_s.sin_cos();
            let right = Vec3::new(c, 0.0, -s);
            rig.pan += -right * delta.x * scale + Vec3::Y * delta.y * scale;
            active = true;
        }
        for w in wheel.read() {
            let steps = match w.unit {
                MouseScrollUnit::Line => w.y,
                MouseScrollUnit::Pixel => w.y / 40.0,
            };
            let framing = rig.framing;
            rig.distance = (rig.distance * 0.88f32.powf(steps)).clamp(framing * 0.25, framing * 4.0);
            active = true;
        }
    } else {
        wheel.clear();
    }
    if !focus.keyboard {
        if keys.just_pressed(KeyCode::KeyF) {
            rig.frame();
        }
        if keys.just_pressed(KeyCode::KeyC) {
            rig.mode = if rig.mode == Mode::Orbit { Mode::Chase } else { Mode::Orbit };
        }
        if keys.just_pressed(KeyCode::KeyT) {
            rig.turntable = !rig.turntable;
        }
        if keys.just_pressed(KeyCode::KeyV) {
            // Cycle the preset shots.
            let current = Shot::ALL
                .iter()
                .position(|s| {
                    let (y, p, _) = s.pose();
                    (y - rig.yaw).abs() < 1e-3 && (p - rig.pitch).abs() < 1e-3
                })
                .map_or(0, |i| (i + 1) % Shot::ALL.len());
            rig.shot(Shot::ALL[current], &loaded);
        }
    }
    rig.idle = if active { 0.0 } else { rig.idle };
}

fn follow(
    time: Res<Time>,
    car: Res<Car>,
    loaded: Res<LoadedCar>,
    mut rig: ResMut<CameraRig>,
    cars: Query<&Transform, (With<CarRoot>, Without<Camera3d>)>,
    mut cameras: Query<(&mut Transform, &mut Projection, &mut Camera), With<Camera3d>>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    let dt = time.delta_secs().min(0.05);
    let Ok((mut cam, mut projection, mut camera)) = cameras.single_mut() else { return };
    // Render only into the area the panels leave free, so the car is centred in it.
    if let (Some(rect), Ok(window)) = (rig.viewport, windows.single()) {
        let scale = window.scale_factor();
        let size = window.physical_size();
        let min = (rect.min * scale).max(Vec2::ZERO).as_uvec2();
        let max = (rect.max * scale).as_uvec2().min(size);
        if max.x > min.x + 16 && max.y > min.y + 16 {
            let viewport = Viewport { physical_position: min, physical_size: max - min, ..default() };
            if camera.viewport.as_ref().is_none_or(|v| v.physical_position != viewport.physical_position || v.physical_size != viewport.physical_size) {
                camera.viewport = Some(viewport);
            }
        }
    }
    let Ok(car_tf) = cars.single() else { return };
    let speed = car.sim.speed;
    rig.idle += dt;
    if rig.turntable && rig.mode == Mode::Orbit && speed.abs() < 0.5 {
        rig.yaw += dt * 0.18;
    }
    // Drive the chase camera behind the direction of travel.
    let chase = rig.mode == Mode::Chase || (speed.abs() > 6.0 && rig.idle > 2.5 && rig.mode == Mode::Orbit && !rig.turntable);
    let mut fov = 36f32.to_radians();
    if chase {
        let behind = if speed < -0.5 { 0.0 } else { std::f32::consts::PI };
        // Look slightly into turns.
        let target = behind - car.sim.steer * 0.6;
        let mut diff = target - rig.yaw;
        diff = (diff + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        rig.yaw += diff * (1.0 - (-dt * 3.0).exp());
        rig.pitch += (0.2 - rig.pitch) * (1.0 - (-dt * 3.0).exp());
        let framing = rig.framing;
        rig.distance += (framing * (0.85 + speed.abs() / 160.0) - rig.distance) * (1.0 - (-dt * 2.0).exp());
        fov += (speed.abs() / 60.0).min(1.0) * 12f32.to_radians();
    }
    // Damped follow of every parameter.
    let k = 1.0 - (-dt * 9.0).exp();
    let mut yaw_diff = rig.yaw - rig.yaw_s;
    yaw_diff = (yaw_diff + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    rig.yaw_s += yaw_diff * k;
    rig.pitch_s += (rig.pitch - rig.pitch_s) * k;
    rig.distance_s += (rig.distance - rig.distance_s) * k;
    let rig = rig.as_mut();
    rig.pan_s += (rig.pan - rig.pan_s) * k;
    rig.fov_s += (fov - rig.fov_s) * (1.0 - (-dt * 4.0).exp());

    let car_yaw = car.sim.yaw;
    let rotation = Quat::from_rotation_y(car_yaw);
    let focus = car_tf.translation + Vec3::Y * loaded.focus_height + rotation * rig.pan_s;
    let world_yaw = car_yaw + rig.yaw_s;
    let mut pitch = rig.pitch_s;
    let distance = rig.distance_s;
    // Keep the camera above the ground.
    let min_height = 0.12;
    let lowest = ((min_height - focus.y) / distance).clamp(-1.0, 1.0).asin();
    pitch = pitch.max(lowest);
    let offset = Vec3::new(world_yaw.sin() * pitch.cos(), pitch.sin(), world_yaw.cos() * pitch.cos()) * distance;
    cam.translation = focus + offset;
    cam.look_at(focus, Vec3::Y);
    if let Projection::Perspective(lens) = projection.as_mut() {
        if (lens.fov - rig.fov_s).abs() > 1e-4 {
            lens.fov = rig.fov_s;
        }
    }
}
