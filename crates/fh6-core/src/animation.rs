//! FH6 "Mojo" animation assets (`.skeld` / `.clipd`).
//!
//! These files are a proprietary serialized container; the full object graph is
//! not decoded yet. What is established (see `docs/animations.md`):
//!
//! - Both file kinds begin with the magic `cc 14 a4 b1`.
//! - A 64-byte header carries per-kind shared ids and a per-file hash.
//! - The payload is padded to a 4 KiB block boundary with zeros.
//! - It is **not** encrypted or block-compressed as a whole: readable ASCII
//!   strings (e.g. `AudioEvent:/Master/Cars/Autovista/AV_DOOROPEN_L`) appear
//!   inline as `u32` length + bytes inside an otherwise binary object graph.
//!
//! This module extracts the readable strings and header facts that are known to
//! be correct, and explicitly does not guess at the rest.

use serde::{Deserialize, Serialize};

/// Magic at the start of every Mojo file (`u32` little-endian).
pub const MOJO_MAGIC: u32 = 0xb1a4_14cc;

/// Header fields that have been read from real files without interpretation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MojoHeader {
    pub magic_ok: bool,
    /// The u32 at 0x04 (differs per file kind).
    pub field_04: u32,
    /// The u32 at 0x14 (differs per file kind).
    pub field_14: u32,
    /// A value shared by every Mojo file seen (0x0c..0x10 and 0x20..0x28).
    pub shared_id: [u8; 8],
    /// A per-file 8-byte value at 0x28.
    pub file_hash: [u8; 8],
}

/// Strings recovered from a Mojo file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MojoStrings {
    /// Every `AudioEvent:` path found.
    pub audio_events: Vec<String>,
    /// All printable ASCII runs of length >= 4, in file order.
    pub all_strings: Vec<String>,
}

pub fn parse_header(bytes: &[u8]) -> Option<MojoHeader> {
    if bytes.len() < 0x40 {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    let mut shared = [0u8; 8];
    shared[0..4].copy_from_slice(&bytes[0x20..0x24]);
    shared[4..8].copy_from_slice(&bytes[0x24..0x28]);
    let mut file_hash = [0u8; 8];
    file_hash.copy_from_slice(&bytes[0x28..0x30]);
    Some(MojoHeader {
        magic_ok: u32_at(0) == MOJO_MAGIC,
        field_04: u32_at(4),
        field_14: u32_at(0x14),
        shared_id: shared,
        file_hash,
    })
}

/// All printable ASCII runs of length >= 4.
pub fn printable_strings(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for &b in bytes {
        if (0x20..0x7f).contains(&b) {
            cur.push(b);
        } else {
            if cur.len() >= 4 {
                out.push(String::from_utf8_lossy(&cur).to_string());
            }
            cur.clear();
        }
    }
    if cur.len() >= 4 {
        out.push(String::from_utf8_lossy(&cur).to_string());
    }
    out
}

/// Extract strings and classify audio events.
pub fn scan(bytes: &[u8]) -> MojoStrings {
    let all_strings = printable_strings(bytes);
    let audio_events = all_strings
        .iter()
        .filter(|s| s.starts_with("AudioEvent:"))
        .cloned()
        .collect();
    MojoStrings {
        audio_events,
        all_strings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_audio_events() {
        let mut data = vec![0u8; 16];
        let s = b"AudioEvent:/Master/Cars/Autovista/AV_DOOROPEN_L";
        data.extend_from_slice(&(s.len() as u32).to_le_bytes());
        data.extend_from_slice(s);
        data.extend_from_slice(&[0, 0, 0, 0]);
        let out = scan(&data);
        assert_eq!(
            out.audio_events,
            vec!["AudioEvent:/Master/Cars/Autovista/AV_DOOROPEN_L".to_string()]
        );
    }

    #[test]
    fn magic_is_checked() {
        let mut bytes = vec![0u8; 0x40];
        bytes[0..4].copy_from_slice(&MOJO_MAGIC.to_le_bytes());
        assert!(parse_header(&bytes).unwrap().magic_ok);
        bytes[0] ^= 0xff;
        assert!(!parse_header(&bytes).unwrap().magic_ok);
    }
}
