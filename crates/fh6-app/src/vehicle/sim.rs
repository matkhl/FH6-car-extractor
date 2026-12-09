//! One vehicle model for both the car's motion and its sound. Engine speed,
//! gear, clutch and load all come from the same state that moves the car, so a
//! gear change you see is the gear change you hear.

/// Driver input for one step.
#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    /// W: accelerate (brake when rolling backwards in reverse).
    pub forward: bool,
    /// S: brake, then reverse from a standstill.
    pub back: bool,
    /// -1 (right) to 1 (left).
    pub steer: f32,
    /// Space: handbrake. With W at a standstill the engine revs in neutral.
    pub handbrake: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Upshift { rpm: f32 },
    Downshift { rpm: f32 },
    /// The rev limiter cut ignition.
    LimiterCut,
    /// The throttle closed quickly at high RPM.
    LiftOff { rpm: f32 },
    /// The throttle opened quickly.
    ThrottleStab,
    /// Boost was released through the blow-off valve.
    BlowOff { boost: f32 },
}

/// Fixed properties of the car.
#[derive(Clone, Debug)]
pub struct Spec {
    pub idle: f32,
    pub redline: f32,
    /// Overall ratios (gear times final drive), first gear first.
    pub forward: Vec<f32>,
    pub reverse: f32,
    pub final_drive: f32,
    pub shift_seconds: f32,
    pub wheel_radius: f32,
    pub wheelbase: f32,
    pub track: f32,
    pub turbo: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Self {
            idle: 850.0,
            redline: 7000.0,
            forward: vec![13.0, 8.4, 6.1, 4.7, 3.8, 3.1],
            reverse: 12.0,
            final_drive: 3.7,
            shift_seconds: 0.18,
            wheel_radius: 0.34,
            wheelbase: 2.6,
            track: 1.6,
            turbo: false,
        }
    }
}

/// Normalised torque at a fraction of redline: rises to a peak near 70 %.
fn torque(n: f32) -> f32 {
    (0.55 + 1.1 * n - 0.8 * n * n).clamp(0.2, 1.0)
}

// Raw first-gear pull; traction caps it, so the upper gears set the pace.
const FIRST_GEAR_ACCEL: f32 = 13.0;
const TRACTION: f32 = 9.5;
const MAX_LATERAL: f32 = 13.0;
const LOCK: f32 = 0.6;

#[derive(Clone, Debug)]
pub struct Vehicle {
    pub spec: Spec,
    /// Signed road speed (m/s), positive forwards.
    pub speed: f32,
    pub yaw: f32,
    /// Bicycle-model steering angle (rad), positive to the left.
    pub steer: f32,
    pub rpm: f32,
    /// -1 reverse, 0 neutral, 1.. forward gears.
    pub gear: i32,
    /// Smoothed pedal position.
    pub throttle: f32,
    /// Engine load for the sound: 0 off load, 1 full load.
    pub load: f32,
    pub boost: f32,
    pub braking: bool,
    /// Longitudinal and lateral acceleration (m/s²) for body motion.
    pub accel: f32,
    pub lateral: f32,
    shift_timer: f32,
    shift_from: f32,
    shift_down: bool,
    cut_timer: f32,
    reverse_hold: f32,
    accel_scale: f32,
    drag: f32,
    last_pedal: f32,
    /// Seconds left of the starter recording; the engine holds idle meanwhile.
    pub starting: f32,
    pub events: Vec<Event>,
}

impl Vehicle {
    pub fn new(spec: Spec) -> Self {
        let first = spec.forward.first().copied().unwrap_or(10.0);
        let top = spec.forward.last().copied().unwrap_or(3.0);
        let accel_scale = FIRST_GEAR_ACCEL / (torque(0.7) * first);
        // Top speed: just under redline in top gear, at most 95 m/s.
        let v_top = (spec.redline * 0.97 * std::f32::consts::TAU * spec.wheel_radius / 60.0 / top).min(95.0);
        let drag = (accel_scale * torque(0.97) * top - 0.15).max(0.1) / (v_top * v_top);
        Self {
            rpm: spec.idle,
            gear: 1,
            spec,
            speed: 0.0,
            yaw: 0.0,
            steer: 0.0,
            throttle: 0.0,
            load: 0.0,
            boost: 0.0,
            braking: false,
            accel: 0.0,
            lateral: 0.0,
            shift_timer: 0.0,
            shift_from: 0.0,
            shift_down: false,
            cut_timer: 0.0,
            reverse_hold: 0.0,
            accel_scale,
            drag,
            last_pedal: 0.0,
            starting: 0.0,
            events: Vec::new(),
        }
    }

    fn ratio(&self, gear: i32) -> f32 {
        match gear {
            g if g > 0 => self.spec.forward[(g as usize - 1).min(self.spec.forward.len() - 1)],
            g if g < 0 => self.spec.reverse,
            _ => 0.0,
        }
    }

    pub fn wheel_rpm(&self) -> f32 {
        self.speed * 60.0 / (std::f32::consts::TAU * self.spec.wheel_radius)
    }

    /// Propeller-shaft speed for the transmission whine.
    pub fn driveshaft_rpm(&self) -> f32 {
        self.wheel_rpm().abs() * self.spec.final_drive
    }

    /// Largest bicycle steering angle that keeps lateral acceleration in grip.
    pub fn steer_limit(&self) -> f32 {
        let v2 = self.speed * self.speed;
        if v2 < 1e-3 {
            LOCK
        } else {
            LOCK.min((self.spec.wheelbase * MAX_LATERAL / v2).atan())
        }
    }

    /// Steering angle of a front wheel at lateral position `x` (left positive).
    pub fn wheel_angle(&self, x: f32) -> f32 {
        let tan = self.steer.tan();
        let l = self.spec.wheelbase;
        (l * tan).atan2(l - x * tan)
    }

    pub fn step(&mut self, dt: f32, input: Input) {
        let s = &self.spec;
        let (idle, redline) = (s.idle, s.redline);
        let gears = s.forward.len() as i32;
        self.starting = (self.starting - dt).max(0.0);

        // Pedals: W drives, S brakes and selects reverse after a short hold at rest.
        let reversing = self.gear < 0;
        let (drive, brake) = if reversing {
            (input.back, input.forward)
        } else {
            (input.forward, input.back)
        };
        if !reversing && input.back && self.speed.abs() < 0.3 && !input.forward {
            self.reverse_hold += dt;
            if self.reverse_hold > 0.25 {
                self.gear = -1;
            }
        } else if reversing && input.forward && self.speed > -0.3 && !input.back {
            self.reverse_hold += dt;
            if self.reverse_hold > 0.25 {
                self.gear = 1;
            }
        } else {
            self.reverse_hold = 0.0;
        }
        let pedal = if drive && self.starting == 0.0 { 1.0 } else { 0.0 };
        self.throttle += (pedal - self.throttle) * (1.0 - (-dt * 12.0).exp());
        if self.last_pedal < 0.1 && self.throttle >= 0.1 && pedal > 0.0 {
            self.events.push(Event::ThrottleStab);
        }
        if self.last_pedal > 0.6 && self.throttle < 0.6 && pedal == 0.0 && self.rpm > redline * 0.55 {
            self.events.push(Event::LiftOff { rpm: self.rpm });
        }
        self.last_pedal = self.throttle;

        // Rev limiter: short ignition cuts while pinned at redline.
        self.cut_timer = (self.cut_timer - dt).max(0.0);
        if self.rpm >= redline && self.throttle > 0.5 && self.cut_timer == 0.0 {
            self.cut_timer = 0.06;
            self.events.push(Event::LimiterCut);
        }
        let shifting = self.shift_timer > 0.0;
        let firing = if self.cut_timer > 0.0 || (shifting && !self.shift_down) { 0.0 } else { self.throttle };

        // Neutral revving: handbrake held at a standstill.
        let neutral = input.handbrake && self.speed.abs() < 0.5;
        let ratio = self.ratio(self.gear);
        let locked = (self.wheel_rpm() * ratio).abs();
        let launch = idle + self.throttle * (redline * 0.42 - idle).max(0.0);

        // Drive force.
        let n = self.rpm / redline;
        let mut a = 0.0;
        if !neutral && self.gear != 0 {
            let push = (self.accel_scale * torque(n) * ratio * firing).min(TRACTION);
            let engine_brake = if firing < 0.05 && locked > idle {
                -0.35 * ratio * self.accel_scale * (self.rpm / redline)
            } else {
                0.0
            };
            a += (push + engine_brake) * self.gear.signum() as f32;
        }
        let sign = if self.speed > 0.0 { 1.0 } else if self.speed < 0.0 { -1.0 } else { 0.0 };
        a -= sign * (self.drag * self.speed * self.speed + 0.15);
        self.braking = (brake && self.speed.abs() > 0.05) || input.handbrake;
        if brake {
            a -= sign * 9.0;
        }
        if input.handbrake {
            a -= sign * 6.0;
        }
        let before = self.speed;
        self.speed += a * dt;
        // Resistances and brakes stop the car; they never push it backwards.
        if (before > 0.0 && self.speed < 0.0 && self.gear >= 0) || (before < 0.0 && self.speed > 0.0 && self.gear <= 0) {
            self.speed = 0.0;
        }
        if self.speed.abs() < 0.02 && firing < 0.05 {
            self.speed = 0.0;
        }
        self.accel = (self.speed - before) / dt.max(1e-4);

        // Engine speed. Free revving and clutch slip follow the throttle directly;
        // a locked drivetrain follows the wheels through a short filter.
        let locked = (self.wheel_rpm() * ratio).abs();
        if self.starting > 0.0 {
            self.rpm += (idle - self.rpm) * (1.0 - (-dt * 25.0).exp());
        } else if neutral || self.gear == 0 {
            let up = redline * 1.8 * firing;
            let down = redline * 0.9 * (1.0 - firing);
            self.rpm = (self.rpm + (up - down) * dt).clamp(idle, redline + 150.0);
        } else if shifting {
            let progress = 1.0 - self.shift_timer / self.spec.shift_seconds.max(1e-3);
            let blip = if self.shift_down { 1.0 + 0.08 * (1.0 - progress) } else { 1.0 };
            let target = (self.shift_from + (locked.max(idle) * blip - self.shift_from) * progress).max(idle);
            self.rpm += (target - self.rpm) * (1.0 - (-dt * 25.0).exp());
        } else if locked < launch && self.throttle > 0.05 {
            // Clutch slipping at launch.
            self.rpm += (launch - self.rpm) * (1.0 - (-dt * 8.0).exp());
        } else {
            self.rpm += (locked.max(idle) - self.rpm) * (1.0 - (-dt * 25.0).exp());
        }
        self.rpm = self.rpm.clamp(idle * 0.9, redline + 200.0);

        // Automatic gearbox.
        self.shift_timer = (self.shift_timer - dt).max(0.0);
        if self.shift_timer == 0.0 && self.gear > 0 && !neutral {
            let up_at = idle + (redline - idle) * (0.5 + 0.47 * self.throttle);
            let down_at = (redline * (0.32 + 0.2 * self.throttle)).max(idle * 1.35);
            if self.gear < gears && locked > up_at && self.speed > 0.5 {
                self.shift_from = self.rpm;
                self.gear += 1;
                self.shift_down = false;
                self.shift_timer = self.spec.shift_seconds.max(0.09);
                self.events.push(Event::Upshift { rpm: self.rpm });
            } else if self.gear > 1 && locked < down_at {
                let next = (self.wheel_rpm() * self.ratio(self.gear - 1)).abs();
                if next < redline * 0.9 {
                    self.shift_from = self.rpm;
                    self.gear -= 1;
                    self.shift_down = true;
                    self.shift_timer = 0.16;
                    self.events.push(Event::Downshift { rpm: next });
                }
            }
        }

        // Sound load: firing torque, with a small blip on downshifts.
        let load_target = if self.shift_timer > 0.0 && self.shift_down { 0.45 } else { firing };
        self.load += (load_target - self.load) * (1.0 - (-dt * 30.0).exp());

        // Turbo spools with load and RPM, and vents when the throttle closes.
        if self.spec.turbo {
            let want = firing * ((self.rpm - redline * 0.3) / (redline * 0.35)).clamp(0.0, 1.0);
            let rate = if want > self.boost { 1.6 } else { 5.0 };
            if self.boost > 0.5 && want < 0.1 && self.throttle < 0.3 {
                self.events.push(Event::BlowOff { boost: self.boost });
                self.boost *= 0.3;
            }
            self.boost += (want - self.boost) * (1.0 - (-dt * rate).exp());
        }

        // Steering, limited by grip at speed and returned to centre when released.
        let wanted = input.steer.clamp(-1.0, 1.0) * self.steer_limit();
        let rate = if input.steer.abs() > 0.01 { 11.0 } else { 14.0 };
        self.steer += (wanted - self.steer) * (1.0 - (-dt * rate).exp());
        self.steer = self.steer.clamp(-self.steer_limit(), self.steer_limit());
        let yaw_rate = self.speed / self.spec.wheelbase * self.steer.tan();
        self.yaw += yaw_rate * dt;
        self.lateral = self.speed * yaw_rate;
    }

    pub fn forward(&self) -> [f32; 2] {
        [self.yaw.sin(), self.yaw.cos()]
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gt3() -> Vehicle {
        let fd = 4.27;
        Vehicle::new(Spec {
            idle: 776.0,
            redline: 9000.0,
            forward: [3.75, 2.38, 1.72, 1.34, 1.11, 0.96, 0.84].iter().map(|r| r * fd).collect(),
            reverse: 3.42 * fd,
            final_drive: fd,
            shift_seconds: 0.04,
            wheel_radius: 0.345,
            wheelbase: 2.45,
            track: 1.6,
            turbo: false,
        })
    }

    fn run(v: &mut Vehicle, seconds: f32, input: Input) {
        for _ in 0..(seconds * 120.0) as usize {
            v.step(1.0 / 120.0, input);
        }
    }

    const W: Input = Input { forward: true, back: false, steer: 0.0, handbrake: false };

    #[test]
    fn launch_slips_the_clutch_and_climbs_through_the_gears() {
        let mut v = gt3();
        run(&mut v, 0.3, W);
        assert!(v.rpm > 2000.0, "launch revs {}", v.rpm);
        run(&mut v, 12.0, W);
        assert!(v.gear >= 5, "gear {}", v.gear);
        assert!(v.speed > 55.0, "speed {}", v.speed);
        let events = v.take_events();
        assert!(events.iter().filter(|e| matches!(e, Event::Upshift { .. })).count() >= 4);
    }

    #[test]
    fn later_gears_accelerate_less() {
        let mut v = gt3();
        run(&mut v, 1.2, W);
        let early = v.accel;
        run(&mut v, 8.0, W);
        assert!(v.accel < early * 0.6, "{} vs {early}", v.accel);
    }

    #[test]
    fn neutral_revs_bounce_off_the_limiter() {
        let mut v = gt3();
        run(&mut v, 3.0, Input { handbrake: true, ..W });
        assert_eq!(v.speed, 0.0);
        assert!(v.rpm > 8000.0, "rpm {}", v.rpm);
        let cuts = v.take_events().iter().filter(|e| **e == Event::LimiterCut).count();
        assert!(cuts > 5, "cuts {cuts}");
        run(&mut v, 3.0, Input::default());
        assert!((v.rpm - 776.0).abs() < 60.0, "rpm {}", v.rpm);
    }

    #[test]
    fn braking_stops_and_downshifts_to_first_then_reverses() {
        let mut v = gt3();
        run(&mut v, 6.0, W);
        let brake = Input { back: true, ..Default::default() };
        let mut stopped = false;
        for _ in 0..(8.0 * 120.0) as usize {
            v.step(1.0 / 120.0, brake);
            if v.speed == 0.0 {
                stopped = true;
                break;
            }
        }
        assert!(stopped, "speed {}", v.speed);
        assert_eq!(v.gear, 1);
        run(&mut v, 0.2, Input::default());
        assert!(v.rpm < 1000.0, "rpm {}", v.rpm);
        // Holding S at rest selects reverse.
        run(&mut v, 1.5, brake);
        assert_eq!(v.gear, -1);
        assert!(v.speed < -0.5, "speed {}", v.speed);
    }

    #[test]
    fn steering_keeps_lateral_acceleration_within_grip() {
        let mut v = gt3();
        let mut worst: f32 = 0.0;
        for _ in 0..(10.0 * 120.0) as usize {
            v.step(1.0 / 120.0, Input { steer: 1.0, ..W });
            worst = worst.max(v.lateral.abs());
        }
        assert!(worst <= MAX_LATERAL * 1.05, "lateral {worst}");
        assert!(v.speed > 20.0);
    }

    #[test]
    fn inner_front_wheel_turns_more() {
        let mut v = gt3();
        v.steer = 0.3;
        let (left, right) = (v.wheel_angle(0.8), v.wheel_angle(-0.8));
        assert!(left > 0.3 && right < 0.3 && right > 0.0, "{left} {right}");
    }
}
