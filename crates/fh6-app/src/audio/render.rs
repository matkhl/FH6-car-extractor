//! Offline test drive: the same vehicle model and synth as the live preview,
//! rendered to a WAV with a spectrogram and an automatic check report. Listen to
//! the WAV to judge the sound; the report only catches mechanical faults.

use super::cues::Cues;
use super::synth::{Controls, EngineSynth, Event as SynthEvent, SynthHandle, RATE};
use crate::vehicle::sim::{Input, Spec, Vehicle};
use fh6_core::engine_profile::EngineProfile;
use std::path::Path;

const TICK: f32 = 1.0 / 60.0;

/// Vehicle properties from the engine profile.
pub fn spec_from_profile(profile: &EngineProfile, wheel_radius: Option<f32>) -> Spec {
    let mut spec = Spec::default();
    // Engine RPM is scaled before choosing recordings. Idle should play the idle loop unchanged.
    let scalar = if profile.rpm_scalar > 0.0 { profile.rpm_scalar } else { 1.0 };
    if let Some(idle) = profile.idle_rpm {
        spec.idle = idle / scalar;
    }
    if let Some(redline) = profile.redline_rpm {
        spec.redline = redline.max(spec.idle * 2.0);
    }
    if let Some(g) = &profile.gearing {
        let valid = |r: &f32| r.is_finite() && *r != 0.0;
        if !g.forward.is_empty() && g.forward.iter().all(valid) && valid(&g.final_drive) {
            spec.forward = g.forward.iter().map(|r| (r * g.final_drive).abs()).collect();
            spec.final_drive = g.final_drive.abs();
            if valid(&g.reverse) {
                spec.reverse = (g.reverse * g.final_drive).abs();
            }
            spec.shift_seconds = g.shift_seconds.clamp(0.0, 1.5);
        }
    }
    spec.turbo = profile.aspiration.as_deref().is_some_and(|a| a.to_ascii_lowercase().contains("turbo"))
        || profile.layers.iter().any(|l| l.control == "TurboRPM");
    if let Some(r) = wheel_radius.filter(|r| r.is_finite() && *r > 0.1) {
        spec.wheel_radius = r;
    }
    spec
}

struct Rig {
    synth: EngineSynth,
    handle: SynthHandle,
    out: Vec<f32>,
    /// Seconds at which one-shots or the starter begin; level jumps there are expected.
    onsets: Vec<f32>,
    /// Engine RPM and load at the start of each tick.
    states: Vec<(f32, f32)>,
}

impl Rig {
    fn tick(&mut self, controls: Controls, events: Vec<SynthEvent>) {
        if !events.is_empty() {
            self.onsets.push(self.out.len() as f32 / 2.0 / RATE as f32);
        }
        self.states.push((controls.engine_rpm, controls.load));
        *self.handle.controls.lock().unwrap() = controls;
        for e in events {
            let _ = self.handle.events.send(e);
        }
        let frames = (RATE as f32 * TICK) as usize;
        let start = self.out.len();
        self.out.resize(start + frames * 2, 0.0);
        self.synth.render(&mut self.out[start..]);
    }
}

fn controls(v: &Vehicle, one_shots: bool) -> Controls {
    Controls {
        one_shots,
        engine_rpm: v.rpm,
        load: v.load,
        driveshaft_rpm: v.driveshaft_rpm(),
        boost: v.boost,
        speed: v.speed,
        ..Default::default()
    }
}

/// Startup, neutral blips, a limiter hold, a full-throttle run, a lift, braking to rest.
fn test_drive(profile: &EngineProfile, root: &Path, spec: Spec, one_shots: bool) -> Result<Rig, String> {
    let (synth, handle) = EngineSynth::load(profile, root)?;
    let mut rig = Rig { synth, handle, out: Vec::new(), onsets: vec![0.0], states: Vec::new() };
    let mut cues = Cues::new(profile, rig.handle.one_shot_roles.clone());
    let mut v = Vehicle::new(spec);
    v.starting = rig.handle.startup_seconds;
    let _ = rig.handle.events.send(SynthEvent::Start);
    let neutral = Input { forward: true, handbrake: true, ..Default::default() };
    let rest = Input { handbrake: true, ..Default::default() };
    let w = Input { forward: true, ..Default::default() };
    let brake = Input { back: true, ..Default::default() };
    let script: Vec<(f32, Input)> = vec![
        (rig.handle.startup_seconds + 1.5, rest),
        (0.35, neutral),
        (1.2, rest),
        (0.5, neutral),
        (1.4, rest),
        (2.2, neutral),
        (1.8, rest),
        (13.0, w),
        (3.0, Input::default()),
        (5.0, brake),
        (2.0, Input::default()),
    ];
    for (seconds, input) in script {
        for _ in 0..(seconds / TICK).round() as usize {
            v.step(TICK, input);
            let events = v.take_events();
            cues.handle(&events, &v.spec);
            let due = cues.advance(TICK);
            rig.tick(controls(&v, one_shots), due);
        }
    }
    Ok(rig)
}

/// Engine RPM from idle to redline and back at steady load, without the vehicle.
fn sweep(profile: &EngineProfile, root: &Path, spec: &Spec) -> Result<(Vec<f32>, Vec<(f32, f32)>), String> {
    let (mut synth, handle) = EngineSynth::load(profile, root)?;
    // Run through the starter before recording, so the sweep starts at a settled idle.
    let _ = handle.events.send(SynthEvent::Start);
    *handle.controls.lock().unwrap() = Controls { engine_rpm: spec.idle, ..Default::default() };
    let mut warm = vec![0.0; (RATE as f32 * (handle.startup_seconds + 1.0)) as usize * 2];
    synth.render(&mut warm);
    let mut rig = Rig { synth, handle, out: Vec::new(), onsets: vec![], states: Vec::new() };
    let mut trace = Vec::new();
    let seconds = 16.0;
    let steps = (seconds / TICK) as usize;
    for (load, up) in [(1.0, true), (0.0, false)] {
        for i in 0..steps {
            let t = i as f32 / steps as f32;
            let rpm = if up { spec.idle + (spec.redline - spec.idle) * t } else { spec.redline - (spec.redline - spec.idle) * t };
            trace.push((rpm, load));
            rig.tick(Controls { engine_rpm: rpm, load, ..Default::default() }, vec![]);
        }
    }
    Ok((rig.out, trace))
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

fn window_rms(stereo: &[f32], frames: usize) -> Vec<f32> {
    stereo
        .chunks(frames * 2)
        .map(|c| (c.iter().map(|x| x * x).sum::<f32>() / c.len().max(1) as f32).sqrt())
        .collect()
}

/// Times (s) of click-like spikes in a mono signal at `RATE`.
pub fn clicks(x: &[f32]) -> Vec<f32> {
    if x.len() < 3 {
        return Vec::new();
    }
    let d2: Vec<f32> = x.windows(3).map(|w| w[2] - 2.0 * w[1] + w[0]).collect();
    let block = (RATE / 200) as usize; // 5 ms
    let level: Vec<f32> = d2
        .chunks(block)
        .map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt())
        .collect();
    let mut out: Vec<f32> = Vec::new();
    for (i, v) in d2.iter().enumerate() {
        let b = i / block;
        // Local level: the spike's own block, or its neighbours when they are louder.
        let neighbours = [b.wrapping_sub(2), b.wrapping_sub(1), b + 1, b + 2];
        let (sum, n) = neighbours.iter().filter_map(|&k| level.get(k)).fold((0.0, 0), |(s, n), l| (s + l, n + 1));
        let reference = if n > 0 { (sum / n as f32).max(level[b]) } else { level[b] };
        if v.abs() > 0.02 && v.abs() > 10.0 * reference.max(1e-4) {
            let t = (i + 1) as f32 / RATE as f32;
            if out.last().is_none_or(|last| t - last > 0.005) {
                out.push(t);
            }
        }
    }
    out
}

pub struct Report {
    pub lines: Vec<String>,
    pub passed: bool,
}

/// How far 50 ms loudness strays from its 1 s trend in the loop recordings
/// themselves, played at their own speed (75th percentile over the clips):
/// the sweep cannot be smoother than its sources.
fn natural_variation(profile: &EngineProfile, root: &Path) -> f32 {
    let mut each = Vec::new();
    for clip in profile.layers.iter().flat_map(|l| &l.loops) {
        let Ok(pcm) = super::synth::read_wav(&root.join(&clip.file)) else { continue };
        let w = (pcm.rate / 20).max(1) as usize;
        let rms: Vec<f32> = pcm
            .samples
            .chunks(w)
            .filter(|c| c.len() == w)
            .map(|c| db((c.iter().map(|x| x * x).sum::<f32>() / w as f32).sqrt()))
            .collect();
        each.push(trend_deviation(&rms).0);
    }
    each.sort_by(f32::total_cmp);
    each.get(each.len() * 3 / 4).copied().unwrap_or(0.0)
}

/// (max, rms) deviation from a ±0.5 s moving average of 50 ms levels in dB.
fn trend_deviation(part: &[f32]) -> (f32, f32) {
    let k = 10;
    let mut worst = 0.0f32;
    let mut sum2 = 0.0;
    for i in k..part.len().saturating_sub(k) {
        let trend = part[i - k..=i + k].iter().sum::<f32>() / (2 * k + 1) as f32;
        let d = part[i] - trend;
        worst = worst.max(d.abs());
        sum2 += d * d;
    }
    let n = part.len().saturating_sub(2 * k).max(1) as f32;
    (worst, (sum2 / n).sqrt())
}

fn analyse(drive: &Rig, loops_only: &Rig, sweep_out: &[f32], sweep_trace: &[(f32, f32)], natural: f32) -> Report {
    let mut lines = Vec::new();
    let mut passed = true;
    let out = &drive.out;
    let clipped = out.iter().filter(|x| x.abs() >= 0.999).count();
    let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    lines.push(format!("Test drive: {:.1} s, peak {:.1} dBFS, {clipped} clipped samples", out.len() as f32 / 2.0 / RATE as f32, db(peak)));
    if clipped > 0 {
        passed = false;
    }
    // Clicks: single-sample spikes in the second difference, far above its local level.
    // Recorded transients rise over many samples; a splice or a jump in gain does not.
    // Checked on the same drive without one-shots: pops and gear cracks are sharp by nature.
    let left: Vec<f32> = loops_only.out.iter().step_by(2).copied().collect();
    let clicks = clicks(&left);
    lines.push(format!("Clicks in the engine loops and road noise: {}", clicks.len()));
    if !clicks.is_empty() {
        let at = |t: f32| drive.states.get((t / TICK) as usize).copied().unwrap_or_default();
        let listed: Vec<String> = clicks
            .iter()
            .take(8)
            .map(|t| {
                let (rpm, load) = at(*t);
                format!("{t:.3}s ({rpm:.0} rpm, load {load:.2})")
            })
            .collect();
        lines.push(format!("  first at {}", listed.join(", ")));
        passed = false;
    }
    // Loudness steps are informational: lumpy idles and burbles have them by nature.
    let w = (RATE / 200) as usize; // 5 ms
    let rms = window_rms(out, w);
    let jumps = (1..rms.len())
        .filter(|&i| {
            let t = i as f32 * w as f32 / RATE as f32;
            !drive.onsets.iter().any(|o| t >= *o - 0.01 && t <= *o + 0.06) && rms[i] > 0.01 && db(rms[i]) - db(rms[i - 1]) > 12.0
        })
        .count();
    lines.push(format!("Level steps over 12 dB within 5 ms (informational): {jumps}"));
    // Sample-to-sample steps far beyond the recordings' own slope.
    let steps = out.chunks(2).collect::<Vec<_>>().windows(2).filter(|p| (p[1][0] - p[0][0]).abs() > 0.6).count();
    lines.push(format!("Sample steps above 0.6 full scale: {steps}"));
    if steps > 0 {
        passed = false;
    }
    // Steady sweep: loudness should follow a smooth trend through every crossfade.
    let w = (RATE / 20) as usize; // 50 ms
    let rms: Vec<f32> = window_rms(sweep_out, w).iter().map(|r| db(*r)).collect();
    let half = rms.len() / 2;
    let limit = (natural + 1.5).max(3.0);
    lines.push(format!("Loop recordings alone vary by {natural:.2} dB (75th percentile); sweep limit {limit:.2} dB"));
    for (name, part) in [("on load, rising", &rms[3..half]), ("off load, falling", &rms[half + 3..])] {
        let (worst, rms) = trend_deviation(part);
        let ok = worst < limit;
        passed &= ok;
        lines.push(format!(
            "Sweep {name}: level deviation from 1 s trend: max {worst:.2} dB, rms {rms:.2} dB {}",
            if ok { "(ok)" } else { "(uneven)" }
        ));
    }
    if !sweep_trace.is_empty() {
        let (lo, hi) = sweep_trace.iter().fold((f32::MAX, f32::MIN), |(lo, hi), (rpm, _)| (lo.min(*rpm), hi.max(*rpm)));
        lines.push(format!("Sweep range {lo:.0}–{hi:.0} RPM"));
    }
    lines.push(format!("Result: {}", if passed { "PASS" } else { "CHECK" }));
    Report { lines, passed }
}

pub fn write_wav(path: &Path, stereo: &[f32]) -> std::io::Result<()> {
    let data = (stereo.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + data).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 4).to_le_bytes());
    wav.extend(4u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(data.to_le_bytes());
    for x in stereo {
        wav.extend(((x.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
    }
    std::fs::write(path, wav)
}

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -std::f32::consts::TAU / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (angle * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

/// Spectrogram (0–6 kHz, log magnitude) with the output level below it.
pub fn write_spectrogram(path: &Path, stereo: &[f32]) -> Result<(), String> {
    const N: usize = 2048;
    let mono: Vec<f32> = stereo.chunks(2).map(|c| 0.5 * (c[0] + c[1])).collect();
    let width = 1600usize;
    let hop = (mono.len() / width).max(1);
    let bins = (6000.0 / (RATE as f32 / N as f32)) as usize;
    let height = 400usize;
    let strip = 80usize;
    let mut img = image::RgbImage::new(width as u32, (height + strip) as u32);
    let window: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).collect();
    for x in 0..width {
        let start = x * hop;
        let mut re: Vec<f32> = (0..N).map(|i| mono.get(start + i).copied().unwrap_or(0.0) * window[i]).collect();
        let mut im = vec![0.0; N];
        fft(&mut re, &mut im);
        for y in 0..height {
            let bin = (y as f32 / height as f32 * bins as f32) as usize;
            let mag = (re[bin] * re[bin] + im[bin] * im[bin]).sqrt();
            let v = ((db(mag) + 30.0) / 70.0).clamp(0.0, 1.0);
            let colour = [(255.0 * v.powf(0.7)) as u8, (255.0 * v.powi(2)) as u8, (255.0 * (0.4 * (1.0 - v) + v.powi(4))) as u8];
            img.put_pixel(x as u32, (height - 1 - y) as u32, image::Rgb(colour));
        }
        let level = window_rms(&stereo[(start * 2).min(stereo.len())..((start + hop) * 2).min(stereo.len())], hop).first().copied().unwrap_or(0.0);
        let h = (((db(level) + 48.0) / 48.0).clamp(0.0, 1.0) * strip as f32) as usize;
        for y in 0..strip {
            let on = strip - 1 - y < h;
            img.put_pixel(x as u32, (height + y) as u32, image::Rgb(if on { [110, 200, 140] } else { [20, 22, 26] }));
        }
    }
    img.save(path).map_err(|e| e.to_string())
}

/// Render the test drive and the steady sweep for one profile into `out` (a .wav path).
pub fn render(profile: &EngineProfile, root: &Path, wheel_radius: Option<f32>, out: &Path) -> Result<Report, String> {
    let spec = spec_from_profile(profile, wheel_radius);
    let drive = test_drive(profile, root, spec.clone(), true)?;
    let loops_only = test_drive(profile, root, spec.clone(), false)?;
    let (sweep_out, trace) = sweep(profile, root, &spec)?;
    let report = analyse(&drive, &loops_only, &sweep_out, &trace, natural_variation(profile, root));
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    write_wav(out, &drive.out).map_err(|e| e.to_string())?;
    let sweep_path = out.with_extension("sweep.wav");
    write_wav(&sweep_path, &sweep_out).map_err(|e| e.to_string())?;
    write_spectrogram(&out.with_extension("png"), &drive.out)?;
    let mut text = vec![
        format!("{} engine audio check (exporter build {})", profile.car, fh6_core::BUILD_ID),
        format!(
            "Idle {:.0} RPM, redline {:.0} RPM, {} gears, turbo {}, layers: {}",
            spec.idle,
            spec.redline,
            spec.forward.len(),
            spec.turbo,
            profile.layers.iter().map(|l| l.channel.as_str()).collect::<Vec<_>>().join(", ")
        ),
    ];
    text.extend(report.lines.iter().cloned());
    std::fs::write(out.with_extension("txt"), text.join("\n") + "\n").map_err(|e| e.to_string())?;
    Ok(Report { lines: text, passed: report.passed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_detector_finds_a_splice_but_not_engine_pulses() {
        let tone = |i: usize| (i as f32 * 0.05).sin() * 0.5;
        let clean: Vec<f32> = (0..RATE as usize).map(tone).collect();
        assert!(clicks(&clean).is_empty());
        let mut spliced = clean.clone();
        for x in &mut spliced[RATE as usize / 2..] {
            *x = -*x * 0.8;
        }
        assert_eq!(clicks(&spliced).len(), 1);
        // Exhaust-like pulses with a 1 ms rise are not clicks.
        let pulses: Vec<f32> = (0..RATE as usize)
            .map(|i| {
                let t = (i % 900) as f32 / 48.0; // ms into each pulse
                (-(t - 5.0).powi(2)).exp() * (i as f32 * 0.2).sin()
            })
            .collect();
        assert!(clicks(&pulses).is_empty(), "{:?}", clicks(&pulses));
    }
}

#[cfg(test)]
mod diagnostics {
    use super::*;

    fn workspace_profile(car: &str) -> Option<(EngineProfile, std::path::PathBuf)> {
        let workspace = fh6_core::Config::load(&fh6_core::Config::default_path()).ok()?.workspace();
        let root = fh6_core::engine_profile::preview_cache(&workspace);
        let bytes = std::fs::read(root.join("profiles").join(format!("{car}.json"))).ok()?;
        Some((serde_json::from_slice(&bytes).ok()?, root))
    }

    /// Where the steady sweep deviates from its trend, per layer. Needs a previewed car in the workspace.
    #[test]
    #[ignore]
    fn sweep_deviation_by_layer() {
        let car = std::env::var("FH6_CAR").unwrap_or_else(|_| "POR_911GT3RS_23".into());
        let Some((profile, root)) = workspace_profile(&car) else { return };
        let spec = spec_from_profile(&profile, None);
        let layers = profile.layers.len();
        let (probe, _) = EngineSynth::load(&profile, &root).unwrap();
        for layer in &probe.layers {
            let pairs: Vec<String> = layer.pair_correlations().iter().map(|(a, b, r)| format!("{a:.0}-{b:.0}:{r:+.2}")).collect();
            println!("{:>12} correlations: {}", layer.name, pairs.join(" "));
        }
        for solo in (0..layers).map(Some).chain([None]) {
            let (mut synth, handle) = EngineSynth::load(&profile, &root).unwrap();
            *handle.controls.lock().unwrap() = Controls { engine_rpm: spec.idle, solo, ..Default::default() };
            let _ = handle.events.send(SynthEvent::Start);
            let mut warm = vec![0.0; (RATE as f32 * (handle.startup_seconds + 1.0)) as usize * 2];
            synth.render(&mut warm);
            let steps = (16.0 / TICK) as usize;
            let mut out = Vec::new();
            let mut rpms = Vec::new();
            for load in [1.0f32, 0.0] {
                for i in 0..steps {
                    let t = i as f32 / steps as f32;
                    let rpm = spec.idle + (spec.redline - spec.idle) * t;
                    *handle.controls.lock().unwrap() = Controls { engine_rpm: rpm, load, solo, ..Default::default() };
                    let start = out.len();
                    out.resize(start + (RATE as f32 * TICK) as usize * 2, 0.0);
                    synth.render(&mut out[start..]);
                    rpms.push(rpm);
                }
            }
            let w = (RATE / 20) as usize;
            let rms: Vec<f32> = window_rms(&out, w).iter().map(|r| db(*r)).collect();
            let per_window = rpms.len() as f32 / rms.len() as f32;
            let k = 10;
            let half = rms.len() / 2;
            let mut worst: Vec<(f32, f32, f32)> = Vec::new();
            for (range, load) in [(0..half, 1.0), (half..rms.len(), 0.0)] {
                let part = &rms[range.clone()];
                for i in k..part.len().saturating_sub(k) {
                    let trend = part[i - k..=i + k].iter().sum::<f32>() / (2 * k + 1) as f32;
                    let tick = (((range.start + i) as f32 * per_window) as usize).min(rpms.len() - 1);
                    worst.push((part[i] - trend, rpms[tick], load));
                }
            }
            worst.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
            let name = solo.map_or("mix".to_string(), |i| profile.layers[i].channel.clone());
            let lines: Vec<String> = worst.iter().take(6).map(|(d, r, l)| format!("{d:+.1}dB@{r:.0}/{l}")).collect();
            println!("{name:>12}: {}", lines.join("  "));
        }
    }
}
