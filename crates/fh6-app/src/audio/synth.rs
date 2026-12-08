//! Sample-accurate engine synthesizer. Independent of Bevy so the preview, the
//! offline test-drive render and the tests all use the same code.
//!
//! Each EngineSynth loop holds a whole number of four-stroke cycles. A layer
//! keeps one engine phase; every loop reads the same point of its own cycle,
//! shifted by an offset found at load time so firing pulses line up. Blending
//! neighbouring recordings then does not comb-filter, and silent loops can join
//! at any moment without a click.

use fh6_core::engine_profile::{EngineProfile, LoopClip, SynthLayer};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

pub const RATE: u32 = 48_000;
const BLOCK: usize = 64;
const ENVELOPE_BINS: usize = 256;

/// Mono samples in [-1, 1] at their recorded rate.
#[derive(Clone)]
pub struct Pcm {
    pub samples: Arc<[f32]>,
    pub rate: u32,
}

/// Read a PCM16 WAV and mix it to mono.
pub fn read_wav(path: &Path) -> Result<Pcm, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_wav(&bytes).ok_or_else(|| format!("{}: not a PCM16 WAV", path.display()))
}

pub fn parse_wav(bytes: &[u8]) -> Option<Pcm> {
    if bytes.get(0..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let word = |i: usize| -> Option<u32> { Some(u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?)) };
    let half = |i: usize| -> Option<u16> { Some(u16::from_le_bytes(bytes.get(i..i + 2)?.try_into().ok()?)) };
    let (mut channels, mut rate, mut bits) = (0u16, 0u32, 0u16);
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let size = word(at + 4)? as usize;
        let body = at + 8;
        match bytes.get(at..at + 4)? {
            b"fmt " => {
                if half(body)? != 1 {
                    return None;
                }
                channels = half(body + 2)?;
                rate = word(body + 4)?;
                bits = half(body + 14)?;
            }
            b"data" => {
                if channels == 0 || bits != 16 || rate == 0 {
                    return None;
                }
                let data = bytes.get(body..body + size.min(bytes.len() - body))?;
                let frames = data.len() / (2 * channels as usize);
                let scale = 1.0 / (32768.0 * channels as f32);
                let samples: Vec<f32> = (0..frames)
                    .map(|f| {
                        (0..channels as usize)
                            .map(|c| {
                                let i = (f * channels as usize + c) * 2;
                                f32::from(i16::from_le_bytes([data[i], data[i + 1]]))
                            })
                            .sum::<f32>()
                            * scale
                    })
                    .collect();
                return Some(Pcm { samples: samples.into(), rate });
            }
            _ => {}
        }
        at = body + size + (size & 1);
    }
    None
}

/// Where a sound comes from on the car, for stereo placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emitter {
    Front,
    Center,
    Rear,
}

/// Values the game loop sends to the synth once per frame. The synth smooths
/// them per sample, so a 60 Hz update rate does not produce zipper noise.
#[derive(Clone, Copy, Debug)]
pub struct Controls {
    pub engine_rpm: f32,
    /// 0 off load (coasting, gear change, limiter cut) to 1 full load.
    pub load: f32,
    /// Propeller-shaft speed, wheel speed times the final drive.
    pub driveshaft_rpm: f32,
    /// Induction pressure from 0 to 1.
    pub boost: f32,
    /// Road speed in m/s.
    pub speed: f32,
    pub master: f32,
    /// Pan from -1 (left) to 1 (right) for the front, centre and rear of the car.
    pub pan: [f32; 3],
    /// Overall level from the listener's distance.
    pub distance_gain: f32,
    /// One bit per layer; a set bit silences it.
    pub muted: u32,
    /// Only this layer plays when set.
    pub solo: Option<usize>,
    /// One-shots (starter, pops, gear cracks, doors) play; off for checking the loops alone.
    pub one_shots: bool,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            engine_rpm: 0.0,
            load: 0.0,
            driveshaft_rpm: 0.0,
            boost: 0.0,
            speed: 0.0,
            master: 1.0,
            pan: [0.0; 3],
            distance_gain: 1.0,
            muted: 0,
            solo: None,
            one_shots: true,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    /// Play the starter, then bring in the running engine under its tail.
    Start,
    /// Play one clip of a one-shot pool, chosen at random.
    OneShot { role: String, gain: f32, emitter: Emitter },
}

/// Levels for the audio panel, updated about 20 times per second.
#[derive(Clone, Debug, Default)]
pub struct Meters {
    pub layers: Vec<f32>,
    pub output: f32,
}

fn smoothing(seconds: f32) -> f32 {
    1.0 - (-1.0 / (seconds * RATE as f32)).exp()
}

/// Four-point Hermite interpolation on a looping buffer.
#[inline]
fn cubic(data: &[f32], pos: f64) -> f32 {
    let n = data.len();
    let i = pos.floor();
    let t = (pos - i) as f32;
    let i = i as isize;
    let at = |k: isize| data[(i + k).rem_euclid(n as isize) as usize];
    let (y0, y1, y2, y3) = (at(-1), at(0), at(1), at(2));
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + y1
}

/// Neighbouring recordings around `value` and their linear weights.
pub fn bracket(rpms: &[f32], value: f32) -> [(usize, f32); 2] {
    match rpms.len() {
        0 => [(0, 0.0), (0, 0.0)],
        _ if value <= rpms[0] => [(0, 1.0), (0, 0.0)],
        n if value >= rpms[n - 1] => [(n - 1, 1.0), (n - 1, 0.0)],
        _ => {
            let i = rpms.partition_point(|&r| r <= value) - 1;
            let t = (value - rpms[i]) / (rpms[i + 1] - rpms[i]).max(1e-3);
            [(i, 1.0 - t), (i + 1, t)]
        }
    }
}

fn sample_curve(points: &[[f32; 2]], key: f32) -> f32 {
    let i = points.partition_point(|p| p[0] <= key);
    match (points.get(i.wrapping_sub(1)), points.get(i)) {
        (Some(a), Some(b)) => a[1] + (b[1] - a[1]) * (key - a[0]) / (b[0] - a[0]).max(1e-6),
        (Some(p), _) | (_, Some(p)) => p[1],
        _ => 1.0,
    }
}

/// Mean waveform at each point of the engine cycle, `bins` points per cycle.
fn cycle_waveform(pcm: &[f32], cycles: u32, bins: usize) -> Vec<f32> {
    let mut sum = vec![0.0f64; bins];
    let mut count = vec![0u32; bins];
    let period = pcm.len() as f64 / f64::from(cycles.max(1));
    for (i, x) in pcm.iter().enumerate() {
        let bin = (((i as f64 / period).fract() * bins as f64) as usize).min(bins - 1);
        sum[bin] += f64::from(*x);
        count[bin] += 1;
    }
    sum.iter().zip(&count).map(|(s, &c)| (s / f64::from(c.max(1))) as f32).collect()
}

fn correlate(a: &[f32], b: &[f32], s: usize) -> f32 {
    let n = a.len();
    (0..n).map(|i| a[i] * b[(i + s) % n]).sum()
}

/// Phase shift d (in cycles) and polarity p that best match `b` to `a`, so that
/// p·b(x + d) ≈ a(x). A coarse search over the whole cycle, then a fine one.
pub fn best_shift(a: &[f32], b: &[f32]) -> (f64, f32) {
    let n = a.len();
    let factor = (n / ENVELOPE_BINS).max(1);
    let coarse = |v: &[f32]| -> Vec<f32> { v.chunks(factor).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect() };
    let (ca, cb) = (coarse(a), coarse(b));
    let m = ca.len();
    let mut best = (0.0f32, 0usize);
    for s in 0..m {
        let score = correlate(&ca, &cb, s);
        if score.abs() > best.0.abs() {
            best = (score, s);
        }
    }
    let centre = best.1 * factor;
    let sign = if best.0 < 0.0 { -1.0 } else { 1.0 };
    let mut fine = (f32::MIN, centre);
    for d in 0..=2 * factor {
        let s = (centre + n + d - factor) % n;
        let score = sign * correlate(a, b, s);
        if score > fine.0 {
            fine = (score, s);
        }
    }
    (fine.1 as f64 / n as f64, sign)
}

/// Cycle offsets and polarities that line up each loop's waveform with its
/// nearest already-aligned neighbour, starting from the idle (or lowest)
/// recording. Matching the waveform, not just its loudness envelope, keeps
/// neighbouring recordings from cancelling while they crossfade.
fn align(loops: &[(Pcm, &LoopClip)]) -> Vec<(f64, f32)> {
    let shapes: Vec<Vec<f32>> = loops.iter().map(|(pcm, clip)| cycle_waveform(&pcm.samples, clip.cycles, FOLD_BINS)).collect();
    let mut offsets = vec![(f64::NAN, 1.0f32); loops.len()];
    let Some(first) = loops
        .iter()
        .position(|(_, c)| c.band == "idle")
        .or_else(|| (0..loops.len()).min_by(|&a, &b| loops[a].1.rpm.total_cmp(&loops[b].1.rpm)))
    else {
        return offsets;
    };
    offsets[first] = (0.0, 1.0);
    for _ in 1..loops.len() {
        let mut pick = None;
        for (v, (_, clip)) in loops.iter().enumerate().filter(|(v, _)| offsets[*v].0.is_nan()) {
            for (a, (_, done)) in loops.iter().enumerate().filter(|(a, _)| !offsets[*a].0.is_nan()) {
                let distance = (clip.rpm.ln() - done.rpm.ln()).abs() + if clip.band == done.band { 0.0 } else { 0.05 };
                if pick.is_none_or(|(_, _, d)| distance < d) {
                    pick = Some((v, a, distance));
                }
            }
        }
        let Some((v, a, _)) = pick else { break };
        let (shift, sign) = best_shift(&shapes[a], &shapes[v]);
        offsets[v] = ((offsets[a].0 + shift).rem_euclid(1.0), offsets[a].1 * sign);
    }
    offsets
}

struct LoopVoice {
    data: Arc<[f32]>,
    rpm: f32,
    cycles: u64,
    /// Frames per cycle at the recording's rate.
    period: f64,
    offset: f64,
    /// -1 when the recording plays inverted to match its neighbours.
    polarity: f32,
    gain: f32,
}

impl LoopVoice {
    #[inline]
    fn read(&self, cycle: u64, fraction: f64) -> f32 {
        let mut phase = (cycle % self.cycles) as f64 + fraction + self.offset;
        if phase >= self.cycles as f64 {
            phase -= self.cycles as f64;
        }
        self.polarity * cubic(&self.data, phase * self.period)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Engine,
    Transmission,
    Turbo,
}

#[derive(Clone, Copy)]
enum Input {
    Throttle,
    Normalized,
    Control,
    Boost,
}

pub struct Layer {
    pub name: String,
    control: Control,
    emitter: Emitter,
    master: f32,
    max_rpm: f32,
    min_rpm: f32,
    curves: Vec<(Input, Vec<[f32; 2]>)>,
    voices: Vec<LoopVoice>,
    /// Indices into `voices`, sorted by RPM. Idle belongs to the off-load set.
    on_load: Vec<usize>,
    off_load: Vec<usize>,
    on_rpms: Vec<f32>,
    off_rpms: Vec<f32>,
    /// Mean power of each voice, and the cross power of each neighbouring pair
    /// in the on-load and off-load sets, for a crossfade that holds the level.
    power: Vec<f32>,
    on_cross: Vec<f32>,
    off_cross: Vec<f32>,
    cycle: u64,
    fraction: f64,
    value: f32,
    level: f32,
    meter: f32,
}

impl Layer {
    fn new(layer: &SynthLayer, clips: Vec<(Pcm, &LoopClip)>) -> Self {
        let offsets = align(&clips);
        let control = match layer.control.as_str() {
            "TransmissionRPM" => Control::Transmission,
            "TurboRPM" => Control::Turbo,
            _ => Control::Engine,
        };
        let emitter = match layer.channel.as_str() {
            "Exhaust" => Emitter::Rear,
            _ => Emitter::Center,
        };
        let mut voices: Vec<LoopVoice> = Vec::new();
        let mut on = Vec::new();
        let mut off = Vec::new();
        for ((pcm, clip), (offset, polarity)) in clips.iter().zip(offsets) {
            let index = voices.len();
            voices.push(LoopVoice {
                rpm: clip.rpm,
                cycles: u64::from(clip.cycles.max(1)),
                period: pcm.samples.len() as f64 / f64::from(clip.cycles.max(1)),
                offset: if offset.is_nan() { 0.0 } else { offset },
                polarity,
                data: pcm.samples.clone(),
                gain: 0.0,
            });
            if clip.band == "acceleration" {
                on.push(index);
            } else {
                off.push(index);
            }
        }
        let by_rpm = |v: &mut Vec<usize>| v.sort_by(|&a, &b| voices[a].rpm.total_cmp(&voices[b].rpm));
        by_rpm(&mut on);
        by_rpm(&mut off);
        // A bank without one load state uses the other for both.
        if on.is_empty() {
            on = off.clone();
        }
        if off.is_empty() {
            off = on.clone();
        }
        let curves = layer
            .curves
            .iter()
            .filter_map(|(name, points)| {
                let input = match name.as_str() {
                    "Throttle" => Input::Throttle,
                    "NormEngineRPM" | "NormTransmissionRPM" | "NormTurboRPM" => Input::Normalized,
                    "EngineRPM" | "TransmissionRPM" | "TurboRPM" => Input::Control,
                    "NormInductionPressure" => Input::Boost,
                    _ => return None,
                };
                Some((input, points.clone()))
            })
            .collect();
        let folded: Vec<Vec<f32>> = voices.iter().map(folded_mean).collect();
        let power: Vec<f32> = voices
            .iter()
            .map(|v| (v.data.iter().map(|x| f64::from(x * x)).sum::<f64>() / v.data.len().max(1) as f64) as f32)
            .collect();
        let cross = |set: &[usize]| -> Vec<f32> {
            set.windows(2)
                .map(|p| {
                    let (a, b) = (&folded[p[0]], &folded[p[1]]);
                    a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() / FOLD_BINS as f32
                })
                .collect()
        };
        let (on_cross, off_cross) = (cross(&on), cross(&off));
        Self {
            name: layer.channel.clone(),
            control,
            emitter,
            master: layer.master_volume,
            max_rpm: layer.max_rpm.max(1.0),
            min_rpm: layer.min_rpm,
            curves,
            on_rpms: on.iter().map(|&i| voices[i].rpm).collect(),
            off_rpms: off.iter().map(|&i| voices[i].rpm).collect(),
            on_load: on,
            off_load: off,
            voices,
            power,
            on_cross,
            off_cross,
            cycle: 0,
            fraction: 0.0,
            value: 0.0,
            level: 0.0,
            meter: 0.0,
        }
    }

    /// (rpm, rpm, normalised correlation) of each neighbouring pair, on load then off load.
    #[cfg(test)]
    pub fn pair_correlations(&self) -> Vec<(f32, f32, f32)> {
        let mut out = Vec::new();
        for (set, cross) in [(&self.on_load, &self.on_cross), (&self.off_load, &self.off_cross)] {
            for (p, c) in set.windows(2).zip(cross.iter()) {
                let norm = (self.power[p[0]] * self.power[p[1]]).sqrt().max(1e-12);
                out.push((self.voices[p[0]].rpm, self.voices[p[1]].rpm, c / norm));
            }
        }
        out
    }

    fn target(&self, c: &Controls, rpm_scalar: f32, turbo_top: f32) -> f32 {
        match self.control {
            Control::Engine => c.engine_rpm * rpm_scalar,
            Control::Transmission => c.driveshaft_rpm,
            Control::Turbo => self.min_rpm.max(0.0) + c.boost.clamp(0.0, 1.0) * (turbo_top - self.min_rpm.max(0.0)),
        }
    }

    fn level(&self, value: f32, load: f32, boost: f32) -> f32 {
        let mut gain = self.master;
        for (input, points) in &self.curves {
            let key = match input {
                Input::Throttle => load,
                Input::Normalized => value / self.max_rpm,
                Input::Control => value,
                Input::Boost => boost,
            };
            gain *= sample_curve(points, key);
        }
        gain
    }

    /// Per-voice gains for this block. Neighbouring RPM recordings blend so that
    /// the summed power follows the interpolated power of the two, whatever their
    /// correlation; the two load states blend by equal power.
    fn voice_targets(&self, value: f32, load: f32, level: f32, out: &mut Vec<f32>) {
        out.clear();
        out.resize(self.voices.len(), 0.0);
        let angle = load.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
        for (set, rpms, cross, gain) in [
            (&self.on_load, &self.on_rpms, &self.on_cross, angle.sin()),
            (&self.off_load, &self.off_rpms, &self.off_cross, angle.cos()),
        ] {
            let [(i, w1), (j, w2)] = bracket(rpms, value);
            let mut g = 1.0;
            if j == i + 1 && w1 > 0.0 && w2 > 0.0 {
                if let (Some(&a), Some(&b), Some(&c)) = (set.get(i), set.get(j), cross.get(i)) {
                    g = crossfade_gain(w1, w2, self.power[a], self.power[b], c);
                }
            }
            for (k, w) in [(i, w1), (j, w2)] {
                if let Some(&voice) = set.get(k) {
                    out[voice] += gain * w * g * level;
                }
            }
        }
    }
}

const FOLD_BINS: usize = 2048;

/// A voice's mean waveform over one engine cycle, as it plays (offset applied).
fn folded_mean(v: &LoopVoice) -> Vec<f32> {
    let mut sum = vec![0.0f64; FOLD_BINS];
    let mut count = vec![0u32; FOLD_BINS];
    for (i, x) in v.data.iter().enumerate() {
        let phase = (i as f64 / v.period - v.offset).rem_euclid(1.0);
        let bin = ((phase * FOLD_BINS as f64) as usize).min(FOLD_BINS - 1);
        sum[bin] += f64::from(*x * v.polarity);
        count[bin] += 1;
    }
    sum.iter().zip(&count).map(|(s, &c)| (s / f64::from(c.max(1))) as f32).collect()
}

/// Gain for linear weights `w1`, `w2` that makes the mix of two signals with
/// powers `p1`, `p2` and cross power `c` carry `w1·p1 + w2·p2`.
pub fn crossfade_gain(w1: f32, w2: f32, p1: f32, p2: f32, c: f32) -> f32 {
    let wanted = w1 * p1 + w2 * p2;
    let actual = w1 * w1 * p1 + w2 * w2 * p2 + 2.0 * w1 * w2 * c;
    if wanted <= 1e-12 {
        return 1.0;
    }
    if actual <= 1e-12 {
        return 2.0;
    }
    (wanted / actual).sqrt().clamp(0.7, 2.0)
}

struct OneShotVoice {
    data: Arc<[f32]>,
    position: f64,
    step: f64,
    gain: f32,
    emitter: Emitter,
}

/// Continuous road noise from the chassis loops, chosen by speed.
struct RoadLoop {
    data: Arc<[f32]>,
    position: f64,
    step: f64,
    gain: f32,
    low: f32,
    high: f32,
}

struct Reverb {
    combs: Vec<(Vec<f32>, usize, f32)>,
    allpasses: Vec<(Vec<f32>, usize)>,
}

impl Reverb {
    fn new(spread: usize) -> Self {
        Self {
            combs: [1116, 1188, 1277, 1356]
                .iter()
                .map(|&n| (vec![0.0; n + spread], 0, 0.0))
                .collect(),
            allpasses: [556, 441].iter().map(|&n| (vec![0.0; n + spread / 2], 0)).collect(),
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let mut out = 0.0;
        for (buffer, index, filter) in &mut self.combs {
            let y = buffer[*index];
            *filter = y * 0.7 + *filter * 0.3;
            buffer[*index] = input + *filter * 0.78;
            *index = (*index + 1) % buffer.len();
            out += y;
        }
        for (buffer, index) in &mut self.allpasses {
            let delayed = buffer[*index];
            let y = -out + delayed;
            buffer[*index] = out + delayed * 0.5;
            *index = (*index + 1) % buffer.len();
            out = y;
        }
        out * 0.25
    }
}

pub struct EngineSynth {
    pub layers: Vec<Layer>,
    pools: BTreeMap<String, Vec<Pcm>>,
    one_shots: Vec<OneShotVoice>,
    road: Vec<RoadLoop>,
    rpm_scalar: f32,
    turbo_top: f32,
    controls: Arc<Mutex<Controls>>,
    events: Receiver<Event>,
    meters: Arc<Mutex<Meters>>,
    current: Controls,
    load: f32,
    boost: f32,
    speed: f32,
    pan: [f32; 3],
    distance: f32,
    /// Running-engine gate: rises under the starter's tail.
    gate: f32,
    gate_delay: f32,
    gate_rate: f32,
    started: bool,
    startup_seconds: f32,
    limiter: f32,
    reverb: [Reverb; 2],
    rng: u64,
    meter_count: usize,
    meter_out: f32,
    scratch: Vec<f32>,
}

/// Handles the game loop keeps to drive a synth that runs on the audio thread.
#[derive(Clone)]
pub struct SynthHandle {
    pub controls: Arc<Mutex<Controls>>,
    pub events: Sender<Event>,
    pub meters: Arc<Mutex<Meters>>,
    pub layer_names: Vec<String>,
    pub startup_seconds: f32,
    pub one_shot_roles: Vec<String>,
}

impl EngineSynth {
    /// Load every clip named by `profile` (paths relative to `root`).
    pub fn load(profile: &EngineProfile, root: &Path) -> Result<(Self, SynthHandle), String> {
        let mut layers = Vec::new();
        let mut cache: BTreeMap<String, Pcm> = BTreeMap::new();
        let mut read = |file: &str| -> Result<Pcm, String> {
            if let Some(p) = cache.get(file) {
                return Ok(p.clone());
            }
            let pcm = read_wav(&root.join(file))?;
            cache.insert(file.to_owned(), pcm.clone());
            Ok(pcm)
        };
        let mut turbo_top = 0.0f32;
        for layer in &profile.layers {
            let mut clips = Vec::new();
            for clip in &layer.loops {
                let pcm = read(&clip.file)?;
                if pcm.samples.len() < 4 {
                    continue;
                }
                clips.push((pcm, clip));
            }
            if clips.is_empty() {
                continue;
            }
            if layer.control == "TurboRPM" {
                turbo_top = turbo_top.max(layer.loops.iter().map(|c| c.rpm).fold(0.0, f32::max));
            }
            layers.push(Layer::new(layer, clips));
        }
        let mut pools = BTreeMap::new();
        for (role, clips) in &profile.one_shots {
            let mut pcms = Vec::new();
            for clip in clips {
                if let Ok(pcm) = read(&clip.file) {
                    if pcm.samples.len() > 4 {
                        pcms.push(pcm);
                    }
                }
            }
            if !pcms.is_empty() {
                pools.insert(role.clone(), pcms);
            }
        }
        let road = [("ChassisBaseSlow", 1.0, 14.0), ("ChassisBaseFast", 12.0, 60.0)]
            .iter()
            .filter_map(|(role, low, high)| {
                let pcm = pools.get(*role)?.first()?.clone();
                Some(RoadLoop {
                    step: f64::from(pcm.rate) / f64::from(RATE),
                    data: pcm.samples,
                    position: 0.0,
                    gain: 0.0,
                    low: *low,
                    high: *high,
                })
            })
            .collect();
        let startup_seconds = pools
            .get("AV_STARTUP")
            .and_then(|p| p.first())
            .map_or(0.0, |p| p.samples.len() as f32 / p.rate as f32);
        let controls = Arc::new(Mutex::new(Controls::default()));
        let meters = Arc::new(Mutex::new(Meters {
            layers: vec![0.0; layers.len()],
            output: 0.0,
        }));
        let (sender, receiver) = std::sync::mpsc::channel();
        let handle = SynthHandle {
            controls: controls.clone(),
            events: sender,
            meters: meters.clone(),
            layer_names: layers.iter().map(|l: &Layer| l.name.clone()).collect(),
            startup_seconds,
            one_shot_roles: pools.keys().cloned().collect(),
        };
        let synth = Self {
            layers,
            pools,
            one_shots: Vec::new(),
            road,
            rpm_scalar: profile.rpm_scalar,
            turbo_top,
            controls,
            events: receiver,
            meters,
            current: Controls::default(),
            load: 0.0,
            boost: 0.0,
            speed: 0.0,
            pan: [0.0; 3],
            distance: 1.0,
            gate: 0.0,
            gate_delay: 0.0,
            gate_rate: 0.0,
            started: false,
            startup_seconds,
            limiter: 1.0,
            reverb: [Reverb::new(0), Reverb::new(23)],
            rng: 0x9E37_79B9_7F4A_7C15,
            meter_count: 0,
            meter_out: 0.0,
            scratch: Vec::new(),
        };
        Ok((synth, handle))
    }

    fn random(&mut self) -> u64 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn play(&mut self, role: &str, gain: f32, emitter: Emitter) -> bool {
        let count = self.pools.get(role).map_or(0, Vec::len);
        if count == 0 {
            return false;
        }
        let pick = (self.random() % count as u64) as usize;
        let pcm = self.pools[role][pick].clone();
        if self.one_shots.len() >= 24 {
            self.one_shots.remove(0);
        }
        self.one_shots.push(OneShotVoice {
            step: f64::from(pcm.rate) / f64::from(RATE),
            data: pcm.samples,
            position: 0.0,
            gain,
            emitter,
        });
        true
    }

    fn handle_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Start => {
                    self.started = true;
                    self.gate = 0.0;
                    if self.play("AV_STARTUP", 0.9, Emitter::Center) {
                        // Bring the idle in under the last 0.7 s of the starter recording.
                        self.gate_delay = (self.startup_seconds - 0.7).max(0.0);
                        self.gate_rate = 1.0 / (0.7 * RATE as f32);
                    } else {
                        self.gate_delay = 0.0;
                        self.gate_rate = 1.0 / (0.3 * RATE as f32);
                    }
                }
                Event::OneShot { role, gain, emitter } => {
                    self.play(&role, gain, emitter);
                }
            }
        }
    }

    #[inline]
    fn pan_gains(pan: f32) -> (f32, f32) {
        let angle = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
        (angle.cos() * std::f32::consts::SQRT_2, angle.sin() * std::f32::consts::SQRT_2)
    }

    /// Fill interleaved stereo frames.
    pub fn render(&mut self, out: &mut [f32]) {
        for block in out.chunks_mut(BLOCK * 2) {
            self.render_block(block);
        }
    }

    fn render_block(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
        if let Ok(c) = self.controls.try_lock() {
            self.current = *c;
        }
        self.handle_events();
        let c = self.current;
        let control_smoothing = smoothing(0.012);
        let load_smoothing = smoothing(0.02);
        let pan_smoothing = smoothing(0.05);
        out.fill(0.0);
        // Pan and distance are shared by all sources of this block.
        let mut pans = [(0.0f32, 0.0f32); 3];
        for _ in 0..frames {
            for i in 0..3 {
                self.pan[i] += (c.pan[i] - self.pan[i]) * pan_smoothing;
            }
            self.distance += (c.distance_gain - self.distance) * pan_smoothing;
        }
        for i in 0..3 {
            pans[i] = Self::pan_gains(self.pan[i]);
        }
        let place = |emitter: Emitter| match emitter {
            Emitter::Front => pans[0],
            Emitter::Center => pans[1],
            Emitter::Rear => pans[2],
        };
        // Running-engine gate.
        let gate_start = self.gate;
        if self.started {
            let mut remaining = frames as f32;
            let delay = (self.gate_delay * RATE as f32).min(remaining);
            self.gate_delay -= delay / RATE as f32;
            remaining -= delay;
            self.gate = (self.gate + remaining * self.gate_rate).min(1.0);
        }
        let gate_end = self.gate;
        for _ in 0..frames {
            self.load += (c.load - self.load) * load_smoothing;
            self.boost += (c.boost - self.boost) * load_smoothing;
            self.speed += (c.speed - self.speed) * load_smoothing;
        }
        let load_end = self.load;
        let mut targets = std::mem::take(&mut self.scratch);
        let soloed = c.solo;
        for (index, layer) in self.layers.iter_mut().enumerate() {
            let target = layer.target(&c, self.rpm_scalar, self.turbo_top);
            let audible = (c.muted >> index) & 1 == 0 && soloed.is_none_or(|s| s == index);
            let level_target = if audible { layer.level(target, load_end, self.boost) } else { 0.0 };
            let (left, right) = place(layer.emitter);
            let level_start = layer.level;
            layer.voice_targets(target.max(1.0), load_end, 1.0, &mut targets);
            let starts: Vec<f32> = layer.voices.iter().map(|v| v.gain).collect();
            let mut energy = 0.0f32;
            for f in 0..frames {
                let t = (f + 1) as f32 / frames as f32;
                layer.value += (target - layer.value) * control_smoothing;
                // Four-stroke cycle: two revolutions.
                layer.fraction += f64::from(layer.value.max(0.0)) / 120.0 / f64::from(RATE);
                if layer.fraction >= 1.0 {
                    let whole = layer.fraction.floor();
                    layer.cycle += whole as u64;
                    layer.fraction -= whole;
                }
                let gate = gate_start + (gate_end - gate_start) * t;
                let level = (level_start + (level_target - level_start) * t) * gate;
                let mut sum = 0.0;
                for (v, voice) in layer.voices.iter().enumerate() {
                    let g = starts[v] + (targets[v] - starts[v]) * t;
                    if g > 1e-5 {
                        sum += g * voice.read(layer.cycle, layer.fraction);
                    }
                }
                let s = sum * level;
                energy += s * s;
                out[2 * f] += s * left;
                out[2 * f + 1] += s * right;
            }
            for (voice, &g) in layer.voices.iter_mut().zip(&targets) {
                voice.gain = g;
            }
            layer.level = level_target;
            layer.meter = (energy / frames as f32).sqrt();
        }
        self.scratch = targets;
        // Road noise.
        let (left, right) = place(Emitter::Center);
        let speed = self.speed.abs();
        for road in &mut self.road {
            let rise = ((speed - road.low) / (road.high - road.low)).clamp(0.0, 1.0);
            let target = if road.low < 5.0 {
                rise.min(((road.high * 2.5 - speed) / road.high).clamp(0.0, 1.0))
            } else {
                rise
            } * 0.35
                * self.gate.max(0.0);
            let start = road.gain;
            let len = road.data.len() as f64;
            for f in 0..frames {
                let g = start + (target - start) * (f + 1) as f32 / frames as f32;
                if g > 1e-5 {
                    let s = cubic(&road.data, road.position) * g;
                    out[2 * f] += s * left;
                    out[2 * f + 1] += s * right;
                }
                road.position = (road.position + road.step * (0.85 + speed as f64 / 80.0)) % len;
            }
            road.gain = target;
        }
        // One-shots.
        let shot_level = if c.one_shots { 1.0 } else { 0.0 };
        self.one_shots.retain_mut(|shot| {
            let (left, right) = place(shot.emitter);
            let len = shot.data.len() as f64;
            for f in 0..frames {
                if shot.position >= len - 1.0 {
                    return false;
                }
                let s = cubic(&shot.data, shot.position) * shot.gain * shot_level;
                out[2 * f] += s * left;
                out[2 * f + 1] += s * right;
                shot.position += shot.step;
            }
            true
        });
        // Master bus: distance, room, limiter.
        let release = smoothing(0.15);
        let mut peak_seen = 0.0f32;
        for f in 0..frames {
            let gain = c.master * self.distance;
            let (l, r) = (out[2 * f] * gain, out[2 * f + 1] * gain);
            let mono = 0.5 * (l + r);
            let wet = 0.12;
            let (l, r) = (
                l + wet * self.reverb[0].process(mono),
                r + wet * self.reverb[1].process(mono),
            );
            let peak = l.abs().max(r.abs());
            let wanted = if peak > 0.89 { 0.89 / peak } else { 1.0 };
            self.limiter = if wanted < self.limiter { wanted } else { self.limiter + (wanted - self.limiter) * release };
            let clip = |x: f32| (x * self.limiter).clamp(-1.5, 1.5);
            let soft = |x: f32| if x.abs() < 0.9 { x } else { x.signum() * (0.9 + 0.1 * ((x.abs() - 0.9) / 0.1).tanh()) };
            out[2 * f] = soft(clip(l));
            out[2 * f + 1] = soft(clip(r));
            peak_seen = peak_seen.max(out[2 * f].abs()).max(out[2 * f + 1].abs());
        }
        self.meter_out = self.meter_out.max(peak_seen);
        self.meter_count += frames;
        if self.meter_count >= RATE as usize / 20 {
            if let Ok(mut m) = self.meters.try_lock() {
                m.layers = self.layers.iter().map(|l| l.meter).collect();
                m.output = self.meter_out;
            }
            self.meter_count = 0;
            self.meter_out = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(rpm: f32, band: &str, cycles: u32, frames: u64) -> LoopClip {
        LoopClip {
            file: String::new(),
            band: band.into(),
            rpm,
            cycles,
            sample_rate: RATE,
            channels: 1,
            frames,
            peak: 1.0,
        }
    }

    /// A loop of `cycles` engine cycles at `rpm` with one pulse per cycle at `phase`.
    fn pulses(rpm: f32, cycles: u32, phase: f64) -> Pcm {
        let period = RATE as f64 * 120.0 / rpm as f64;
        let frames = (period * cycles as f64).round() as usize;
        let samples: Vec<f32> = (0..frames)
            .map(|i| {
                let x = (i as f64 / period - phase).rem_euclid(1.0);
                let d = x.min(1.0 - x);
                // A tone locked to the cycle, as an engine's firing harmonics are.
                (-(d * 40.0).powi(2)).exp() as f32 * (x * std::f64::consts::TAU * 25.0).sin() as f32
            })
            .collect();
        Pcm { samples: samples.into(), rate: RATE }
    }

    #[test]
    fn crossfade_holds_power_for_any_correlation() {
        // Identical signals: plain linear weights already hold the level.
        assert!((crossfade_gain(0.5, 0.5, 1.0, 1.0, 1.0) - 1.0).abs() < 1e-6);
        // Unrelated signals: equal power at the midpoint.
        assert!((crossfade_gain(0.5, 0.5, 1.0, 1.0, 0.0) - 2f32.sqrt()).abs() < 1e-6);
        // Opposed signals would cancel; the boost is capped at +6 dB.
        assert_eq!(crossfade_gain(0.5, 0.5, 1.0, 1.0, -1.0), 2.0);
        // At either end nothing changes.
        assert!((crossfade_gain(1.0, 0.0, 2.0, 1.0, 0.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn bracket_blends_neighbours_and_clamps_at_the_ends() {
        let rpms = [1000.0, 2000.0, 4000.0];
        assert_eq!(bracket(&rpms, 500.0), [(0, 1.0), (0, 0.0)]);
        assert_eq!(bracket(&rpms, 1500.0), [(0, 0.5), (1, 0.5)]);
        assert_eq!(bracket(&rpms, 3000.0), [(1, 0.5), (2, 0.5)]);
        assert_eq!(bracket(&rpms, 9000.0), [(2, 1.0), (2, 0.0)]);
    }

    #[test]
    fn alignment_recovers_a_known_cycle_shift() {
        let a = pulses(1000.0, 12, 0.0);
        let b = pulses(1300.0, 15, 0.3);
        let (ca, cb) = (clip(1000.0, "idle", 12, a.samples.len() as u64), clip(1300.0, "deceleration", 15, b.samples.len() as u64));
        let inverted = Pcm { samples: b.samples.iter().map(|x| -x).collect(), rate: RATE };
        let offsets = align(&[(a.clone(), &ca), (b, &cb)]);
        assert_eq!(offsets[0], (0.0, 1.0));
        let error = (offsets[1].0 - 0.3).rem_euclid(1.0);
        assert!(error.min(1.0 - error) < 2.0 / FOLD_BINS as f64, "offset {:?}", offsets[1]);
        assert_eq!(offsets[1].1, 1.0);
        // An inverted recording lines up with its polarity flipped.
        let offsets = align(&[(a, &ca), (inverted, &cb)]);
        let error = (offsets[1].0 - 0.3).rem_euclid(1.0);
        assert!(error.min(1.0 - error) < 2.0 / FOLD_BINS as f64, "offset {:?}", offsets[1]);
        assert_eq!(offsets[1].1, -1.0);
    }

    #[test]
    fn phase_locked_voice_plays_its_own_recording_at_its_own_rpm() {
        let pcm = pulses(1200.0, 6, 0.0);
        let voice = LoopVoice {
            data: pcm.samples.clone(),
            rpm: 1200.0,
            cycles: 6,
            period: pcm.samples.len() as f64 / 6.0,
            offset: 0.0,
            polarity: 1.0,
            gain: 1.0,
        };
        // At the recorded RPM one output frame advances one recorded frame.
        let step = 1200.0 / 120.0 / RATE as f64;
        let (mut cycle, mut fraction) = (0u64, 0.0f64);
        for i in 0..pcm.samples.len() * 2 {
            let expected = pcm.samples[i % pcm.samples.len()];
            assert!((voice.read(cycle, fraction) - expected).abs() < 1e-3, "frame {i}");
            fraction += step;
            if fraction >= 1.0 {
                fraction -= 1.0;
                cycle += 1;
            }
        }
    }

    #[test]
    fn wav_reader_mixes_stereo_to_mono() {
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend(44u32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(48000u32.to_le_bytes());
        wav.extend((48000u32 * 4).to_le_bytes());
        wav.extend(4u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(8u32.to_le_bytes());
        for s in [16384i16, 0, -32768, -32768] {
            wav.extend(s.to_le_bytes());
        }
        let pcm = parse_wav(&wav).unwrap();
        assert_eq!(pcm.rate, 48000);
        assert_eq!(&pcm.samples[..], &[0.25, -1.0]);
    }
}
