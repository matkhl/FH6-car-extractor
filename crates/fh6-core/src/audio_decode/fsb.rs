//! Read the SND chunks of an FMOD Studio FEV and decode their original FSB5 packets.
use super::{error, save_decoded, DecodedAudio, Pcm, UnavailableClip};
use crate::Result;
use lewton::{
    audio::{read_audio_packet_generic, PreviousWindowRight},
    header::{read_header_ident, read_header_setup},
    samples::InterleavedSamples,
};
use std::{fs, path::Path};

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (value, rest) = input
        .split_at_checked(n)
        .ok_or_else(|| error("Truncated FMOD bank"))?;
    *input = rest;
    Ok(value)
}

fn u32le(input: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(take(input, 4)?.try_into().unwrap()))
}

pub(super) fn decode_bank(source: &Path, out: &Path) -> Result<DecodedAudio> {
    let bytes = fs::read(source)?;
    let mut riff = &bytes[..];
    if take(&mut riff, 4)? != b"RIFF" {
        return Err(error("Expected FMOD Studio RIFF bank"));
    }
    let size = u32le(&mut riff)? as usize;
    let mut chunks = take(&mut riff, size)?;
    if take(&mut chunks, 4)? != b"FEV " {
        return Err(error("Expected FEV bank"));
    }
    let name = source
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let prefix = name
        .trim_start_matches("av_")
        .split(['_', '.'])
        .next()
        .unwrap_or_default();
    let role: String = prefix
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(48)
        .collect();
    let role = if role.is_empty() { "sample" } else { &role };
    let mut result = DecodedAudio::default();
    let mut bank_index = 0;
    while !chunks.is_empty() {
        let tag = take(&mut chunks, 4)?;
        let size = u32le(&mut chunks)? as usize;
        let payload = take(&mut chunks, size)?;
        if size % 2 == 1 {
            take(&mut chunks, 1)?;
        }
        if tag != b"SND " {
            continue;
        }
        // Studio inserts zero padding to align the embedded FSB on disk.
        let first = payload
            .iter()
            .position(|&b| b != 0)
            .unwrap_or(payload.len());
        decode_fsb(&payload[first..], role, bank_index, out, &mut result)?;
        bank_index += 1;
    }
    if bank_index == 0 {
        result
            .warnings
            .push("Studio bank contains no embedded sample data.".into());
    }
    Ok(result)
}

struct Stream {
    offset: usize,
    frames: usize,
    channels: u8,
    rate: u32,
    setup_crc: u32,
}

impl Stream {
    fn read(headers: &mut &[u8]) -> Result<Self> {
        let descriptor = u64::from_le_bytes(take(headers, 8)?.try_into().unwrap());
        let rates = [
            4000, 8000, 11000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 96000,
        ];
        let mut stream = Self {
            offset: ((descriptor >> 7 & 0x7ffffff) * 32) as usize,
            frames: (descriptor >> 34) as usize,
            rate: rates
                .get((descriptor >> 1 & 15) as usize)
                .copied()
                .unwrap_or(0),
            channels: [1, 2, 6, 8][(descriptor >> 5 & 3) as usize],
            setup_crc: 0,
        };
        let mut more = descriptor & 1 != 0;
        while more {
            let h = u32le(headers)?;
            more = h & 1 != 0;
            let mut chunk = take(headers, (h >> 1 & 0xffffff) as usize)?;
            match h >> 25 {
                1 => stream.channels = take(&mut chunk, 1)?[0],
                2 => stream.rate = u32le(&mut chunk)?,
                11 => stream.setup_crc = u32le(&mut chunk)?,
                _ => {}
            }
        }
        Ok(stream)
    }
}

fn decode_fsb(
    mut input: &[u8],
    role: &str,
    bank_index: usize,
    out: &Path,
    result: &mut DecodedAudio,
) -> Result<()> {
    if take(&mut input, 4)? != b"FSB5" {
        return Err(error("Expected FSB5 in FMOD SND chunk"));
    }
    let version = u32le(&mut input)?;
    let count = u32le(&mut input)? as usize;
    let header_size = u32le(&mut input)? as usize;
    let names_size = u32le(&mut input)? as usize;
    let data_size = u32le(&mut input)? as usize;
    let codec = u32le(&mut input)?;
    match version {
        0 => {
            take(&mut input, 36)?;
        }
        1 => {
            take(&mut input, 32)?;
        }
        _ => return Err(error(format!("Unsupported FSB5 version {version}"))),
    }
    let mut headers = take(&mut input, header_size)?;
    let names = take(&mut input, names_size)?;
    let data = take(&mut input, data_size)?;
    if count > header_size / 8 {
        return Err(error("Invalid FSB5 stream count"));
    }
    let streams: Vec<Stream> = (0..count)
        .map(|_| Stream::read(&mut headers))
        .collect::<Result<_>>()?;
    for (index, stream) in streams.iter().enumerate() {
        let end = streams
            .get(index + 1)
            .map(|next| next.offset)
            .unwrap_or(data.len());
        let payload = data
            .get(stream.offset..end)
            .ok_or_else(|| error("Invalid FSB5 audio offset"))?;
        let id = format!("fsb{:02}/stream{:03}", bank_index + 1, index + 1);
        let member = if names.is_empty() {
            id
        } else {
            let offset = u32le(
                &mut names
                    .get(index * 4..)
                    .ok_or_else(|| error("Truncated FSB5 names"))?,
            )? as usize;
            let name = names
                .get(offset..)
                .and_then(|b| b.split(|&v| v == 0).next())
                .ok_or_else(|| error("Invalid FSB5 name offset"))?;
            format!("{id}/{}", String::from_utf8_lossy(name))
        };
        let member = UnavailableClip {
            source_member: member,
            role: role.into(),
            rpm: None,
        };
        let ordinal = result.clips.len() + result.unavailable.len();
        save_decoded(
            result,
            out,
            ordinal,
            member,
            decode_stream(stream, codec, payload),
        )?;
    }
    Ok(())
}

fn decode_stream(s: &Stream, codec: u32, mut payload: &[u8]) -> Result<Pcm> {
    if s.channels == 0 || s.channels > 8 || s.rate == 0 || s.frames == 0 {
        return Err(error("Invalid FSB5 audio format"));
    }
    let length = s
        .frames
        .checked_mul(s.channels as usize)
        .ok_or_else(|| error("Invalid FSB5 frame count"))?;
    let mut samples = Vec::new();
    match codec {
        2 => {
            let bytes = length
                .checked_mul(2)
                .ok_or_else(|| error("Invalid FSB5 PCM size"))?;
            samples.extend(
                take(&mut payload, bytes)?
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]])),
            );
        }
        15 => {
            // FSB5 strips the standard identification and setup packets. The
            // sample descriptor identifies the setup packet by its CRC-32.
            let setup = codebook(s.setup_crc).ok_or_else(|| {
                error(format!(
                    "Unrecognized FMOD Vorbis setup {:08x}",
                    s.setup_crc
                ))
            })?;
            let mut ident = [0; 30];
            ident[..7].copy_from_slice(b"\x01vorbis");
            ident[11] = s.channels;
            ident[12..16].copy_from_slice(&s.rate.to_le_bytes());
            ident[28] = 0xb8; // Block sizes of 2^8 and 2^11 samples.
            ident[29] = 1; // Vorbis identification packet framing bit.
            let ident = read_header_ident(&ident).map_err(error)?;
            let setup = read_header_setup(setup, s.channels, (8, 11)).map_err(error)?;
            let mut window = PreviousWindowRight::new();
            while payload.len() >= 2 && samples.len() < length {
                let size = u16::from_le_bytes(take(&mut payload, 2)?.try_into().unwrap());
                if size == 0 || size == u16::MAX {
                    break;
                }
                let packet = take(&mut payload, size as usize)?;
                let pcm: InterleavedSamples<i16> =
                    read_audio_packet_generic(&ident, &setup, packet, &mut window)
                        .map_err(error)?;
                samples.extend(pcm.samples);
            }
            if samples.len() < length {
                return Err(error(format!(
                    "FSB5 ended after {} of {} frames",
                    samples.len() / usize::from(s.channels),
                    s.frames
                )));
            }
            samples.truncate(length);
        }
        _ => return Err(error(format!("Unsupported FSB5 codec {codec}"))),
    }
    Ok(Pcm {
        channels: s.channels.into(),
        sample_rate: s.rate,
        samples,
        sampler: None,
    })
}

// Standard Vorbis setup packets from fsbex 0.3.0's vorbis_lookup.rs. The
// upstream MIT notice is shipped with these files. All ten CRCs were observed
// in this installation, and none of the files contains sound recordings.
fn codebook(crc: u32) -> Option<&'static [u8]> {
    match crc {
        0x20591e7a => Some(include_bytes!("codebooks/20591e7a.bin")),
        0x355295ca => Some(include_bytes!("codebooks/355295ca.bin")),
        0x56e8ad09 => Some(include_bytes!("codebooks/56e8ad09.bin")),
        0x69ef6302 => Some(include_bytes!("codebooks/69ef6302.bin")),
        0x6d39bf3e => Some(include_bytes!("codebooks/6d39bf3e.bin")),
        0xa4f666fc => Some(include_bytes!("codebooks/a4f666fc.bin")),
        0xb62ad8df => Some(include_bytes!("codebooks/b62ad8df.bin")),
        0xc4c30a29 => Some(include_bytes!("codebooks/c4c30a29.bin")),
        0xc55efa16 => Some(include_bytes!("codebooks/c55efa16.bin")),
        0xd6e0bbd4 => Some(include_bytes!("codebooks/d6e0bbd4.bin")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vorbis_packets_decode_to_the_authored_number_of_frames() {
        let stream = Stream {
            offset: 0,
            frames: 95,
            channels: 1,
            rate: 48000,
            setup_crc: 0xb62ad8df,
        };
        assert_eq!(
            crc32fast::hash(codebook(stream.setup_crc).unwrap()),
            stream.setup_crc
        );
        // Two independent short-block packets with empty floors. The first
        // primes the overlap window and the second yields 128 silent frames.
        let pcm = decode_stream(&stream, 15, &[1, 0, 0, 1, 0, 0]).unwrap();
        assert_eq!(pcm.samples, vec![0; 95]);
        assert!(decode_stream(&stream, 15, &[1, 0, 0]).is_err());
    }
}
