//! Turn vehicle events into the car's own one-shot recordings, spread over time
//! where a real car would (a lift-off produces a short burst of pops).

use super::synth::{Emitter, Event as SynthEvent};
use crate::vehicle::sim::{Event, Spec};
use fh6_core::engine_profile::EngineProfile;

pub struct Cues {
    pending: Vec<(f32, String, f32, Emitter)>,
    clock: f32,
    rng: u64,
    gear_crack_min: f32,
    gear_crack_down: bool,
    gear_crack_volume: f32,
    limiter_count: u32,
    roles: Vec<String>,
}

impl Cues {
    pub fn new(profile: &EngineProfile, roles: Vec<String>) -> Self {
        let crack = profile.layers.iter().find_map(|l| l.gear_crack.clone()).unwrap_or_default();
        Self {
            pending: Vec::new(),
            clock: 0.0,
            rng: 0x2545_F491,
            gear_crack_min: crack.min_rpm,
            gear_crack_down: crack.on_downshift,
            gear_crack_volume: if crack.volume > 0.0 { crack.volume } else { 1.0 },
            limiter_count: 0,
            roles,
        }
    }

    fn has(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }

    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % 10_000) as f32 / 10_000.0
    }

    fn at(&mut self, delay: f32, role: &str, gain: f32, emitter: Emitter) {
        if self.has(role) {
            self.pending.push((self.clock + delay, role.to_owned(), gain, emitter));
        }
    }

    /// Queue the sounds for these events.
    pub fn handle(&mut self, events: &[Event], spec: &Spec) {
        for event in events {
            match *event {
                Event::Upshift { rpm } if rpm >= self.gear_crack_min => {
                    let gain = 0.55 * self.gear_crack_volume;
                    self.at(0.0, "GearCrack", gain, Emitter::Rear);
                    self.at(0.0, "GearsExternal", 0.25, Emitter::Center);
                }
                Event::Downshift { rpm } => {
                    if self.gear_crack_down && rpm >= self.gear_crack_min {
                        self.at(0.0, "GearCrack", 0.4 * self.gear_crack_volume, Emitter::Rear);
                    }
                    self.at(0.0, "GearsExternal", 0.2, Emitter::Center);
                    if rpm > spec.redline * 0.6 && self.random() < 0.5 {
                        let delay = 0.05 + 0.1 * self.random();
                        self.at(delay, "Backfire", 0.4, Emitter::Rear);
                    }
                }
                Event::LimiterCut => {
                    // The limiter recordings are bursts; one every few cuts keeps them distinct.
                    if self.limiter_count % 3 == 0 {
                        self.at(0.0, "Limiter", 0.45, Emitter::Rear);
                    }
                    self.limiter_count += 1;
                }
                Event::LiftOff { rpm } => {
                    let strength = ((rpm / spec.redline - 0.55) / 0.4).clamp(0.0, 1.0);
                    let pops = 1 + (strength * 3.0 + self.random() * 1.5) as usize;
                    let mut delay = 0.08 + 0.08 * self.random();
                    for _ in 0..pops {
                        let gain = 0.3 + 0.3 * strength * self.random();
                        self.at(delay, "Backfire", gain, Emitter::Rear);
                        self.at(delay, "Burbles", gain, Emitter::Rear);
                        delay += 0.06 + 0.16 * self.random();
                    }
                }
                Event::ThrottleStab => self.at(0.0, "ThrottleBody", 0.35, Emitter::Front),
                Event::BlowOff { boost } => {
                    let gain = 0.3 + 0.4 * boost.clamp(0.0, 1.0);
                    self.at(0.0, "TurboBOV", gain, Emitter::Center);
                    self.at(0.0, "CentrifugalBOV", gain, Emitter::Center);
                }
                Event::Upshift { .. } => {}
            }
        }
    }

    /// Advance time and return the one-shots that are due.
    pub fn advance(&mut self, dt: f32) -> Vec<SynthEvent> {
        self.clock += dt;
        let clock = self.clock;
        let mut due = Vec::new();
        self.pending.retain(|(time, role, gain, emitter)| {
            if *time <= clock {
                due.push(SynthEvent::OneShot { role: role.clone(), gain: *gain, emitter: *emitter });
                false
            } else {
                true
            }
        });
        due
    }
}
