use serde::Deserialize;
use std::io::BufReader;
use std::path::Path;

#[derive(Deserialize)]
struct Parameters {
    #[serde(rename = "Channel")]
    channel: Channel,
    #[serde(rename = "VolumeCurves", default)]
    curves: Curves,
}

#[derive(Deserialize)]
struct Channel {
    #[serde(rename = "@MasterVolume")]
    gain: f32,
}

#[derive(Default, Deserialize)]
struct Curves {
    #[serde(rename = "VolumeCurve", default)]
    curves: Vec<Curve>,
}

#[derive(Deserialize)]
struct Curve {
    #[serde(rename = "@InputType")]
    input: String,
    #[serde(rename = "Point", default)]
    points: Vec<Point>,
}

#[derive(Deserialize)]
struct Point {
    #[serde(rename = "@Key")]
    key: f32,
    #[serde(rename = "@Value")]
    value: f32,
}

pub(super) struct Levels {
    pub master: f32,
    throttle: Vec<Point>,
    rpm: Vec<Point>,
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            master: 1.0,
            throttle: vec![],
            rpm: vec![],
        }
    }
}

impl Levels {
    pub fn read(path: &Path) -> Option<Self> {
        let reader = BufReader::new(std::fs::File::open(path).ok()?);
        let doc: Parameters = quick_xml::de::from_reader(reader).ok()?;
        if !doc.channel.gain.is_finite() || doc.channel.gain < 0.0 {
            return None;
        }
        let mut levels = Self {
            master: doc.channel.gain,
            ..Default::default()
        };
        for mut curve in doc.curves.curves {
            curve
                .points
                .retain(|p| p.key.is_finite() && p.value.is_finite() && p.value >= 0.0);
            curve.points.sort_by(|a, b| a.key.total_cmp(&b.key));
            match curve.input.as_str() {
                "Throttle" => levels.throttle = curve.points,
                "NormEngineRPM" => levels.rpm = curve.points,
                _ => {}
            }
        }
        Some(levels)
    }

    pub fn modulation(&self, throttle: f32, normalized_rpm: f32) -> f32 {
        sample(&self.throttle, throttle) * sample(&self.rpm, normalized_rpm)
    }

    pub fn max_gain(&self) -> f32 {
        let peak = |points: &[Point]| {
            points
                .iter()
                .map(|p| p.value)
                .reduce(f32::max)
                .unwrap_or(1.0)
        };
        self.master * peak(&self.throttle) * peak(&self.rpm)
    }
}

fn sample(points: &[Point], key: f32) -> f32 {
    let i = points.partition_point(|p| p.key <= key);
    match (points.get(i.wrapping_sub(1)), points.get(i)) {
        (Some(a), Some(b)) => a.value + (b.value - a.value) * (key - a.key) / (b.key - a.key),
        (Some(p), _) | (_, Some(p)) => p.value,
        _ => 1.0,
    }
}
