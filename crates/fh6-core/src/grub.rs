//! Reader for ForzaTech "Grub" bundles (`burG`).
//!
//! Models (`modelbin`), textures (`swatchbin`), materials (`materialbin`) and
//! shaders (`shaderbin`) are all stored as Grub bundles.
//!
//! Layout (little-endian):
//! ```text
//! header (20 bytes)
//!   0x00 u32  magic  = "burG"  (0x47727562)
//!   0x04 u8   major
//!   0x05 u8   minor
//!   0x06 u16  (unused / zero)
//!   0x08 u32  header size  (= start of blob data)
//!   0x0C u32  total size
//!   0x10 u32  blob count
//! then `blob count` entries of 24 bytes at 0x14:
//!   tag[4] (stored reversed), u8 major, u8 minor, u16 metadata count,
//!   u32 metadata offset, u32 data offset, u32 size, u32 unpacked size
//! then metadata records, then blob data (4-byte aligned).
//! ```

use crate::{Error, Result};

pub const MAGIC: u32 = 0x4772_7562; // bytes b'b','u','r','G' read LE

#[derive(Debug, Clone)]
pub struct Bundle {
    pub major: u8,
    pub minor: u8,
    pub header_size: u32,
    pub total_size: u32,
    pub blobs: Vec<Blob>,
}

#[derive(Debug, Clone)]
pub struct Blob {
    /// Tag as stored in the file (reversed), e.g. `b"ldoM"` for `Modl`.
    pub raw_tag: [u8; 4],
    pub major: u8,
    pub minor: u8,
    pub metadata_count: u16,
    pub metadata_offset: u32,
    pub data_offset: u32,
    pub size: u32,
    pub unpacked_size: u32,
    /// Blob payload bytes.
    pub data: Vec<u8>,
    /// Metadata records belonging to this blob.
    pub metadata: Vec<Metadata>,
}

#[derive(Debug, Clone)]
pub struct Metadata {
    pub raw_tag: [u8; 4],
    pub version: u8,
    pub size: u16,
    pub offset: u16,
    pub value: Vec<u8>,
}

impl Blob {
    /// Human tag, e.g. `Modl`.
    pub fn tag(&self) -> String {
        tag_string(&self.raw_tag)
    }
}

impl Metadata {
    pub fn tag(&self) -> String {
        tag_string(&self.raw_tag)
    }
}

fn tag_string(raw: &[u8; 4]) -> String {
    let mut b = *raw;
    b.reverse();
    String::from_utf8_lossy(&b).to_string()
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn u8(&mut self) -> Result<u8> {
        let v = *self
            .buf
            .get(self.pos)
            .ok_or_else(|| Error::Other("grub: unexpected end of data".into()))?;
        self.pos += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16> {
        let b = self
            .buf
            .get(self.pos..self.pos + 2)
            .ok_or_else(|| Error::Other("grub: unexpected end of data".into()))?;
        self.pos += 2;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self
            .buf
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| Error::Other("grub: unexpected end of data".into()))?;
        self.pos += 4;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn tag(&mut self) -> Result<[u8; 4]> {
        let b = self
            .buf
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| Error::Other("grub: unexpected end of data".into()))?;
        self.pos += 4;
        Ok([b[0], b[1], b[2], b[3]])
    }
    fn slice(&self, off: u32, len: u32) -> Result<&'a [u8]> {
        let start = off as usize;
        let end = start
            .checked_add(len as usize)
            .ok_or_else(|| Error::Other("grub: offset overflow".into()))?;
        self.buf
            .get(start..end)
            .ok_or_else(|| Error::Other(format!("grub: range {start}..{end} out of bounds")))
    }
}

impl Bundle {
    pub fn parse(bytes: &[u8]) -> Result<Bundle> {
        let mut r = Reader::new(bytes);
        let magic = r.u32()?;
        if magic != MAGIC {
            return Err(Error::Other(format!(
                "grub: bad magic {magic:#010x} (expected {MAGIC:#010x})"
            )));
        }
        let major = r.u8()?;
        let minor = r.u8()?;
        let _reserved = r.u16()?;
        let header_size = r.u32()?;
        let total_size = r.u32()?;
        let count = r.u32()?;

        // Entry table starts right after the 20-byte header.
        const ENTRY_BASE: usize = 0x14;
        let table_end = ENTRY_BASE + count as usize * 24;
        if table_end > bytes.len() {
            return Err(Error::Other("grub: entry table past end".into()));
        }

        let mut blobs = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let raw_tag = r.tag()?;
            let major = r.u8()?;
            let minor = r.u8()?;
            let metadata_count = r.u16()?;
            let metadata_offset = r.u32()?;
            let data_offset = r.u32()?;
            let size = r.u32()?;
            let unpacked_size = r.u32()?;

            let data = r.slice(data_offset, size)?.to_vec();

            let mut metadata = Vec::with_capacity(metadata_count as usize);
            let mut mpos = metadata_offset as usize;
            for _ in 0..metadata_count {
                let record = bytes
                    .get(mpos..mpos + 8)
                    .ok_or_else(|| Error::Other("grub: metadata record out of bounds".into()))?;
                let raw_tag = [record[0], record[1], record[2], record[3]];
                let packed = u16::from_le_bytes([record[4], record[5]]);
                let offset = u16::from_le_bytes([record[6], record[7]]);
                let size = packed >> 4;
                let version = (packed & 0xF) as u8;
                mpos += 8;

                // Value is addressed relative to the blob entry's start.
                let entry_start = ENTRY_BASE + blobs.len() * 24;
                let value_start = entry_start.saturating_add(offset as usize);
                let value = bytes
                    .get(value_start..value_start + size as usize)
                    .unwrap_or_default()
                    .to_vec();

                metadata.push(Metadata {
                    raw_tag,
                    version,
                    size,
                    offset,
                    value,
                });
            }

            blobs.push(Blob {
                raw_tag,
                major,
                minor,
                metadata_count,
                metadata_offset,
                data_offset,
                size,
                unpacked_size,
                data,
                metadata,
            });
        }

        Ok(Bundle {
            major,
            minor,
            header_size,
            total_size,
            blobs,
        })
    }

    pub fn blob(&self, tag: &str) -> Option<&Blob> {
        self.blobs.iter().find(|b| b.tag() == tag)
    }

    pub fn blobs_named(&self, tag: &str) -> impl Iterator<Item = &Blob> {
        let tag = tag.to_string();
        self.blobs.iter().filter(move |b| b.tag() == tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny synthetic bundle: one `Modl` blob with one metadata record.
    fn synthetic() -> Vec<u8> {
        let header_size = 0x14 + 24 + 8; // header + entry + one metadata record
        let data_offset = header_size as u32; // data right after metadata
        let payload = b"hello";
        let total = header_size + payload.len();
        let mut v = Vec::new();
        v.extend_from_slice(&MAGIC.to_le_bytes());
        v.push(1);
        v.push(0);
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(&(header_size as u32).to_le_bytes());
        v.extend_from_slice(&(total as u32).to_le_bytes());
        v.extend_from_slice(&1u32.to_le_bytes()); // blob count
        // entry
        v.extend_from_slice(b"ldoM"); // reversed "Modl"
        v.push(1);
        v.push(1);
        v.extend_from_slice(&1u16.to_le_bytes()); // metadata count
        v.extend_from_slice(&(0x14u32 + 24).to_le_bytes()); // metadata offset
        v.extend_from_slice(&data_offset.to_le_bytes());
        v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        // metadata record: tag "Id  ", packed (size=4 << 4 | version=1), offset 0
        v.extend_from_slice(b"  dI");
        v.extend_from_slice(&((4u16 << 4) | 1).to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(payload);
        v
    }

    #[test]
    fn parses_synthetic() {
        let bytes = synthetic();
        let b = Bundle::parse(&bytes).unwrap();
        assert_eq!(b.blobs.len(), 1);
        let blob = &b.blobs[0];
        assert_eq!(blob.tag(), "Modl");
        assert_eq!(blob.data, b"hello");
        assert_eq!(blob.metadata.len(), 1);
        assert_eq!(blob.metadata[0].tag(), "Id  ");
        assert_eq!(blob.metadata[0].version, 1);
        assert_eq!(blob.metadata[0].size, 4);
    }

    #[test]
    fn rejects_bad_magic() {
        assert!(Bundle::parse(&[0u8; 16]).is_err());
    }
}
