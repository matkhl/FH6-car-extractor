//! Portable PCM WAV export from a selected car's source archives and Studio sample banks.

mod extractor;
mod fsb;
mod tracks;
pub use tracks::TrackList;

use crate::{Error, Result};
use forzatech_formats::{
    keys::Keys,
    zip::{Entry, Method, Zip},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Cursor, ErrorKind},
    path::{Component, Path},
};
use symphonia::core::{
    audio::SampleBuffer, errors::Error as MediaError, io::MediaSourceStream, probe::Hint,
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DecodedAudio {
    pub clips: Vec<AudioClip>,
    pub unavailable: Vec<UnavailableClip>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub track_lists: Vec<TrackList>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnavailableClip {
    pub source_member: String,
    pub role: String,
    pub rpm: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioClip {
    /// Path relative to this source's clip directory.
    pub file: String,
    pub source_member: String,
    pub role: String,
    pub rpm: Option<u32>,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
    /// Largest absolute PCM16 sample. Some authored intake layers are digital silence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_pcm16: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_crc32: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub track_lists: Vec<String>,
    /// Four-stroke engine cycles in a whole seamless loop, from the authored throttle table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycles: Option<u32>,
}

/// The local reader for encrypted EngineSynth archives, if one is installed.
/// Without it, engine loops in encrypted archives stay undecoded.
pub fn audio_reader() -> Result<Option<std::path::PathBuf>> {
    extractor::executable()
}

/// Read a stock EngineSynth ZIP or a Studio sample bank. Loose WAVs must match
/// the exact ZIP stem, member path, size and CRC. Nothing reads from the game process.
pub fn decode_source(source: &Path, out: &Path, loose_root: Option<&Path>) -> Result<DecodedAudio> {
    match source.extension().and_then(|s| s.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("zip") => decode_engine(source, out, loose_root),
        Some(ext) if ext.eq_ignore_ascii_case("bank") => fsb::decode_bank(source, out),
        _ => Err(Error::Other("Unknown audio source format".into())),
    }
}

fn error(message: impl std::fmt::Display) -> Error {
    Error::Other(message.to_string())
}

fn engine_member(name: &str) -> UnavailableClip {
    let stem = Path::new(name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let parts: Vec<_> = stem.split('_').collect();
    let role = if parts.contains(&"gearcrack") {
        "gearcrack"
    } else if parts.first() == Some(&"idle") {
        "idle"
    } else if stem.contains("sweep") && parts.contains(&"acc") {
        "acceleration_sweep"
    } else if stem.contains("sweep") && parts.contains(&"dec") {
        "deceleration_sweep"
    } else if parts.contains(&"acc") {
        "acceleration"
    } else if parts.contains(&"dec") {
        "deceleration"
    } else {
        "engine_sample"
    };
    // RPM is explicitly encoded in names like Acc_01_Acc_1523_ADPCM.
    let rpm = parts
        .windows(2)
        .rev()
        .find(|pair| matches!(pair[0], "acc" | "dec" | "idle") && pair[1].len() >= 3)
        .and_then(|pair| pair[1].parse().ok());
    UnavailableClip {
        source_member: name.into(),
        role: role.into(),
        rpm,
    }
}

fn verified_loose(root: &Path, entry: &Entry) -> Result<Option<Vec<u8>>> {
    let relative = Path::new(&entry.name);
    if relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(Error::UnsafeEntry(entry.name.clone()));
    }
    let path = root.join(relative);
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if metadata.len() != entry.size {
        return Err(error("loose member size differs from the archive"));
    }
    let bytes = fs::read(path)?;
    if crc32fast::hash(&bytes) != entry.crc32 {
        return Err(error("loose member CRC-32 differs from the archive"));
    }
    Ok(Some(bytes))
}

fn decode_engine(source: &Path, out: &Path, loose_root: Option<&Path>) -> Result<DecodedAudio> {
    let mut file = fs::File::open(source)?;
    let archive = Zip::read(&mut file).map_err(error)?;
    let mut result = DecodedAudio::default();
    let keys = std::env::var_os("FH6_AUDIO_KEYS").and_then(|path| {
        // The key parser may include malformed input in its diagnostic.
        // Never put file contents or key material in an export manifest.
        let keys = fs::read_to_string(path)
            .ok()
            .and_then(|text| Keys::parse(&text).ok());
        if keys.is_none() {
            result
                .warnings
                .push("FH6_AUDIO_KEYS could not be read as a forzatech-formats keys file.".into());
        }
        keys
    });
    let stem = source
        .file_stem()
        .ok_or_else(|| error("Missing engine bank name"))?;
    let loose_dir = loose_root.map(|dir| dir.join(stem));
    let extraction = std::cell::OnceCell::new();
    let mut read = |index: usize, entry: &Entry, warnings: &mut Vec<String>| {
        if let Some(dir) = &loose_dir {
            match verified_loose(dir, entry) {
                Ok(Some(bytes)) => return Some(bytes),
                Err(e) => warnings.push(format!("{}: {e}", entry.name)),
                Ok(None) => {}
            }
        }
        if entry.method != Method::Encrypted || keys.is_some() {
            match archive.read_entry(&mut file, index, keys.as_ref()) {
                Ok(bytes) => return Some(bytes),
                Err(e) => {
                    warnings.push(format!("{}: {e}", entry.name));
                    if entry.method != Method::Encrypted {
                        return None;
                    }
                }
            }
        }
        let files = extraction
            .get_or_init(|| extractor::unpack(source))
            .as_ref()
            .ok()?
            .as_ref()?;
        match verified_loose(&files.members(), entry) {
            Ok(Some(bytes)) => Some(bytes),
            other => {
                let reason = other
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "extractor omitted this member".into());
                warnings.push(format!("{}: {reason}", entry.name));
                None
            }
        }
    };
    let mut bindings = std::collections::BTreeMap::new();
    for (index, entry) in archive
        .entries()
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name.to_ascii_lowercase().ends_with(".txt"))
    {
        if let Some(bytes) = read(index, entry, &mut result.warnings) {
            if let Some(table) = tracks::write_table(out, index, entry, &bytes, &mut bindings)? {
                result.track_lists.push(table);
            }
        }
    }
    for (index, entry) in archive
        .entries()
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name.to_ascii_lowercase().ends_with(".wav"))
    {
        let mut member = engine_member(&entry.name);
        let tagged = bindings
            .get(&entry.name.to_ascii_lowercase())
            .map(Vec::as_slice)
            .unwrap_or_default();
        if let Some(binding) = tagged
            .iter()
            .find(|b| b.role == member.role)
            .or_else(|| tagged.first())
        {
            if member.role != "idle" {
                member.role.clone_from(&binding.role);
            }
            member.rpm = binding.rpm;
        }
        let cycles = tagged
            .iter()
            .find(|b| b.rpm == member.rpm && b.cycles.is_some())
            .and_then(|b| b.cycles);
        let Some(bytes) = read(index, entry, &mut result.warnings) else {
            result.unavailable.push(member);
            continue;
        };
        let next = result.clips.len();
        save_decoded(&mut result, out, index, member, decode_wave(bytes))?;
        if let Some(clip) = result.clips.get_mut(next) {
            clip.source_crc32 = Some(entry.crc32);
            clip.track_lists = tagged.iter().map(|b| b.table.clone()).collect();
            clip.track_lists.dedup();
            clip.cycles = cycles;
        }
    }
    match extraction.into_inner() {
        Some(Err(e)) => result.warnings.push(format!("Local driving audio extractor: {e}")),
        Some(Ok(None)) if !result.unavailable.is_empty() => result.warnings.push("Run tools/setup_audio_extractor.ps1 once to install the offline driving audio reader. Alternatively provide matching FH6_AUDIO_KEYS or original members under FH6_ENGINE_AUDIO_DIR/<archive stem>/<member>.".into()),
        _ => {}
    }
    Ok(result)
}

struct Pcm {
    channels: u16,
    sample_rate: u32,
    samples: Vec<i16>,
    /// Keep authored sampler settings and loop points in their original RIFF representation.
    sampler: Option<Vec<u8>>,
}

fn decode_wave(bytes: Vec<u8>) -> Result<Pcm> {
    if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(error("Member does not contain a RIFF WAVE"));
    }
    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let mut chunks = bytes
        .get(12..8 + riff_size)
        .ok_or_else(|| error("Truncated RIFF WAVE"))?;
    let mut sampler = None;
    let mut fact_frames = None;
    while !chunks.is_empty() {
        let header = chunks
            .get(..8)
            .ok_or_else(|| error("Truncated WAVE chunk header"))?;
        let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let data = chunks
            .get(8..8 + size)
            .ok_or_else(|| error("Truncated WAVE chunk data"))?;
        match &header[..4] {
            b"smpl" => sampler = Some(data.to_vec()),
            b"fact" if size >= 4 => {
                fact_frames = Some(u32::from_le_bytes(data[..4].try_into().unwrap()))
            }
            _ => {}
        }
        chunks = chunks
            .get(8 + size + size % 2..)
            .ok_or_else(|| error("Missing WAVE chunk padding"))?;
    }
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            Hint::new().with_extension("wav"),
            source,
            &Default::default(),
            &Default::default(),
        )
        .map_err(error)?
        .format;
    let track = format
        .default_track()
        .ok_or_else(|| error("WAV contains no audio track"))?;
    let rate = track
        .codec_params
        .sample_rate
        .ok_or_else(|| error("WAV has no sample rate"))?;
    let channels = track
        .codec_params
        .channels
        .ok_or_else(|| error("WAV has no channel count"))?
        .count() as u16;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &Default::default())
        .map_err(error)?;
    let mut samples = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(MediaError::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(error(e)),
        };
        let audio = decoder.decode(&packet).map_err(error)?;
        let mut buf = SampleBuffer::<i16>::new(audio.capacity() as u64, *audio.spec());
        buf.copy_interleaved_ref(audio);
        samples.extend_from_slice(buf.samples());
    }
    // ADPCM's last block can extend beyond the advertised number of frames.
    if let Some(frames) = fact_frames.filter(|&n| n != 0 && n != u32::MAX) {
        let length = (frames as usize)
            .checked_mul(channels as usize)
            .ok_or_else(|| error("Invalid WAVE frame count"))?;
        if length > samples.len() {
            return Err(error("WAVE contains fewer frames than advertised"));
        }
        samples.truncate(length);
    }
    Ok(Pcm {
        channels,
        sample_rate: rate,
        samples,
        sampler,
    })
}

fn save_decoded(
    report: &mut DecodedAudio,
    out: &Path,
    index: usize,
    member: UnavailableClip,
    decoded: Result<Pcm>,
) -> Result<()> {
    let pcm = match decoded {
        Ok(pcm) if pcm.channels > 0 && pcm.sample_rate > 0 && !pcm.samples.is_empty() => pcm,
        failed => {
            let reason = failed
                .err()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "empty audio stream".into());
            report
                .warnings
                .push(format!("{}: {reason}", member.source_member));
            report.unavailable.push(member);
            return Ok(());
        }
    };
    let suffix = member
        .rpm
        .map(|rpm| format!("_{rpm}rpm"))
        .unwrap_or_default();
    let file = format!("{:03}_{}{suffix}.wav", index + 1, member.role);
    fs::create_dir_all(out)?;
    let frames = pcm.samples.len() as u64 / u64::from(pcm.channels);
    let peak_pcm16 = pcm.samples.iter().map(|sample| sample.unsigned_abs()).max();
    fs::write(out.join(&file), pcm.wave_bytes()?)?;
    report.clips.push(AudioClip {
        file,
        source_member: member.source_member,
        role: member.role,
        rpm: member.rpm,
        sample_rate: pcm.sample_rate,
        channels: pcm.channels,
        frames,
        peak_pcm16,
        source_crc32: None,
        track_lists: Vec::new(),
        cycles: None,
    });
    Ok(())
}

impl Pcm {
    fn wave_bytes(&self) -> Result<Vec<u8>> {
        let size = self
            .samples
            .len()
            .checked_mul(2)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| error("PCM too large for RIFF"))?;
        let sampler_size = self
            .sampler
            .as_deref()
            .map_or(0, |data| 8 + data.len() + data.len() % 2);
        let riff_size = size
            .checked_add(36)
            .and_then(|n| n.checked_add(u32::try_from(sampler_size).ok()?))
            .ok_or_else(|| error("PCM too large for RIFF"))?;
        let align = self
            .channels
            .checked_mul(2)
            .ok_or_else(|| error("Invalid channel count"))?;
        let byte_rate = self
            .sample_rate
            .checked_mul(u32::from(align))
            .ok_or_else(|| error("Invalid sample rate"))?;
        let mut wav = Vec::with_capacity(riff_size as usize + 8);
        wav.extend(b"RIFF");
        wav.extend(riff_size.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(self.channels.to_le_bytes());
        wav.extend(self.sample_rate.to_le_bytes());
        wav.extend(byte_rate.to_le_bytes());
        wav.extend(align.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        if let Some(sampler) = &self.sampler {
            wav.extend(b"smpl");
            wav.extend((sampler.len() as u32).to_le_bytes());
            wav.extend(sampler);
            if sampler.len() % 2 == 1 {
                wav.push(0);
            }
        }
        wav.extend(b"data");
        wav.extend(size.to_le_bytes());
        wav.extend(self.samples.iter().flat_map(|s| s.to_le_bytes()));
        Ok(wav)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_the_authored_track_and_rejects_an_unrelated_same_size_loose_wav() {
        use std::io::Write;
        let fixture = std::env::temp_dir().join(format!(
            "fh6-source-track-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&fixture).unwrap();
        let source = fixture.join("bank.zip");
        let output = fixture.join("out");
        let pcm = Pcm {
            channels: 1,
            sample_rate: 48000,
            samples: vec![-2038, 1510, 0, 16],
            sampler: None,
        };
        let wave = pcm.wave_bytes().unwrap();
        let member = "Acc_01_Dec_6796_ADPCM.wav";
        let table = b"ThrottleLevel,Dec\r\nLoop,6796,Acc_01_Dec_6796_ADPCM.wav,60\r\n";
        let mut archive = zip::ZipWriter::new(fs::File::create(&source).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in [(member, wave.as_slice()), ("Dec.txt", table.as_slice())] {
            archive.start_file(name, options).unwrap();
            archive.write_all(data).unwrap();
        }
        archive.finish().unwrap();
        let loose = fixture.join("loose");
        fs::create_dir_all(loose.join("bank")).unwrap();
        fs::write(loose.join("bank").join(member), vec![0; wave.len()]).unwrap();
        let result = decode_source(&source, &output, Some(&loose)).unwrap();
        assert_eq!(result.clips.len(), 1);
        let clip = &result.clips[0];
        assert_eq!(clip.role, "deceleration");
        assert_eq!(clip.rpm, Some(6796));
        assert_eq!(clip.peak_pcm16, Some(2038));
        assert_eq!(clip.source_crc32, Some(crc32fast::hash(&wave)));
        assert_eq!(clip.track_lists, [result.track_lists[0].file.clone()]);
        assert_eq!(clip.cycles, Some(60));
        assert!(result
            .warnings
            .iter()
            .any(|message| message.contains("CRC-32")));
        assert_eq!(fs::read(output.join(&clip.file)).unwrap(), wave);
        assert_eq!(fs::read(output.join(&clip.track_lists[0])).unwrap(), table);
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn engine_roles_keep_rpm_bands_separate_from_sweeps_and_effects() {
        for (name, role, rpm) in [
            ("Acc_01_Acc_1523_ADPCM.wav", "acceleration", Some(1523)),
            ("Dec_07_Dec_4779_ADPCM.wav", "deceleration", Some(4779)),
            ("Idle_Dec_800_ADPCM.wav", "idle", Some(800)),
            (
                "Eng_Acc_F6_Acc_Sweep_GS.dat_ADPCM.wav",
                "acceleration_sweep",
                None,
            ),
            ("G_F6_Gearcrack_01_ADPCM.wav", "gearcrack", None),
        ] {
            let actual = engine_member(name);
            assert_eq!(actual.role, role);
            assert_eq!(actual.rpm, rpm);
        }
    }

    #[test]
    fn wave_preserves_original_samples_and_authored_loop_points() {
        let mut sampler = vec![0; 60];
        sampler[28..32].copy_from_slice(&1u32.to_le_bytes());
        sampler[44..48].copy_from_slice(&1u32.to_le_bytes());
        sampler[48..52].copy_from_slice(&2u32.to_le_bytes());
        let original = Pcm {
            channels: 1,
            sample_rate: 48000,
            samples: vec![-3200, 1000, 4000, 16],
            sampler: Some(sampler),
        };
        let wave = original.wave_bytes().unwrap();
        let decoded = decode_wave(wave).unwrap();
        assert_eq!(decoded.samples, original.samples);
        assert_eq!(decoded.sampler, original.sampler);
    }
}
