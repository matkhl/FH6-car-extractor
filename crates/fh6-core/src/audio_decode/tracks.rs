use crate::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

/// A verbatim EngineSynth throttle table. It references tracks by their
/// original source member names. Paths are relative to the source index.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrackList {
    pub file: String,
    pub source_member: String,
    pub source_crc32: u32,
    pub throttle: String,
}

pub(super) struct Binding {
    pub role: String,
    pub rpm: Option<u32>,
    /// Four-stroke cycles in the whole loop, from the table's last column.
    pub cycles: Option<u32>,
    pub table: String,
}

pub(super) fn read_table(
    bytes: &[u8],
    file: &str,
    bindings: &mut BTreeMap<String, Vec<Binding>>,
) -> Option<String> {
    let text = std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}');
    let mut rows = text.lines().map(|line| line.split(',').map(str::trim));
    let mut header = rows.next()?;
    if header.next()? != "ThrottleLevel" {
        return None;
    }
    let throttle = header.next()?;
    let regime = match throttle {
        "Acc" => "acceleration",
        "Dec" => "deceleration",
        _ => return None,
    };
    for mut row in rows {
        let (role, rpm) = match row.next() {
            Some("Loop") => {
                let Some(rpm) = row.next().and_then(|value| value.parse::<u32>().ok()) else {
                    continue;
                };
                (regime.to_owned(), Some(rpm))
            }
            Some("Granular") => {
                row.next(); // The first granular member is the sweep analysis data.
                (format!("{regime}_sweep"), None)
            }
            _ => continue,
        };
        let Some(member) = row.next() else { continue };
        let cycles = row.next().and_then(|value| value.parse::<u32>().ok()).filter(|&n| n > 0);
        bindings
            .entry(member.to_ascii_lowercase())
            .or_default()
            .push(Binding {
                role,
                rpm,
                cycles,
                table: file.to_owned(),
            });
    }
    Some(throttle.into())
}

pub(super) fn write_table(
    out: &Path,
    index: usize,
    entry: &forzatech_formats::zip::Entry,
    bytes: &[u8],
    bindings: &mut BTreeMap<String, Vec<Binding>>,
) -> Result<Option<TrackList>> {
    let file = format!("track-{:03}.txt", index + 1);
    let Some(throttle) = read_table(bytes, &file, bindings) else {
        return Ok(None);
    };
    fs::create_dir_all(out)?;
    fs::write(out.join(&file), bytes)?;
    Ok(Some(TrackList {
        file,
        source_member: entry.name.clone(),
        source_crc32: entry.crc32,
        throttle,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_throttle_and_rpm_can_override_an_ambiguous_filename() {
        let mut bindings = BTreeMap::new();
        let table = b"ThrottleLevel,Dec\r\nLoop,6796,Acc_01_Dec_6796_ADPCM.wav,60\r\nGranular,example.dat,unmarked.wav\r\n";
        assert_eq!(
            read_table(table, "track.txt", &mut bindings).as_deref(),
            Some("Dec")
        );
        let binding = &bindings["acc_01_dec_6796_adpcm.wav"][0];
        assert_eq!(binding.role, "deceleration");
        assert_eq!(binding.rpm, Some(6796));
        assert_eq!(binding.cycles, Some(60));
        assert_eq!(bindings["unmarked.wav"][0].role, "deceleration_sweep");
    }
}
