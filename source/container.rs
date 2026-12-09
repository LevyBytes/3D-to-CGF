//! The `#ivo` chunk container: a 16-byte header, a table of 16-byte entries, then the chunks.
//!
//! Layout, all little-endian:
//!
//! ```text
//! 0   magic "#ivo"
//! 4   u32 version (0x900)
//! 8   u32 chunk count
//! 12  u32 table offset (16)
//! 16  count x { u32 kind, u32 version, u64 offset }
//! ..  chunks, each starting on a multiple of 8, in table order
//! ```
//!
//! A chunk's length is not stored; it runs to the next chunk or to the end of the file.

use crate::bytes::{Error, Reader, Result, Writer};

pub const MAGIC: [u8; 4] = *b"#ivo";
pub const VERSION: u32 = 0x900;
const HEADER_SIZE: usize = 16;
const ENTRY_SIZE: usize = 16;
const ALIGN: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub kind: u32,
    pub version: u32,
    /// Where the chunk was in the file it was read from. The writer ignores it.
    pub offset: u64,
    /// The chunk's bytes, with any padding up to the next chunk.
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub version: u32,
    /// Chunks in table order.
    pub chunks: Vec<Chunk>,
}

impl Container {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        if r.bytes(4)? != MAGIC {
            return Err(Error::new(0, "not an #ivo container"));
        }
        let version = r.u32()?;
        if version != VERSION {
            return Err(Error::new(4, format!("container version 0x{version:X} is not 0x{VERSION:X}")));
        }
        let count = r.u32()? as usize;
        let table = r.u32()? as usize;
        if table != HEADER_SIZE {
            return Err(Error::new(12, format!("chunk table at {table}, expected {HEADER_SIZE}")));
        }
        let table_end = count
            .checked_mul(ENTRY_SIZE)
            .and_then(|n| n.checked_add(HEADER_SIZE))
            .filter(|&end| end <= data.len())
            .ok_or_else(|| Error::new(8, format!("chunk count {count} does not fit the file")))?;

        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let at = r.pos();
            let kind = r.u32()?;
            let version = r.u32()?;
            let offset = r.u64()?;
            if offset < table_end as u64 || offset > data.len() as u64 {
                return Err(Error::new(at, format!("chunk offset {offset} is outside the file")));
            }
            entries.push((kind, version, offset as usize));
        }

        let mut starts: Vec<usize> = entries.iter().map(|e| e.2).collect();
        starts.sort_unstable();
        let chunks = entries
            .into_iter()
            .map(|(kind, version, offset)| {
                let end = starts.iter().copied().find(|&s| s > offset).unwrap_or(data.len());
                Chunk { kind, version, offset: offset as u64, data: data[offset..end].to_vec() }
            })
            .collect();
        Ok(Self { version, chunks })
    }

    /// Lay the container out from its chunks alone: header, table, then each chunk in
    /// table order on a multiple of 8.
    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.bytes(&MAGIC);
        w.u32(self.version);
        w.u32(self.chunks.len() as u32);
        w.u32(HEADER_SIZE as u32);

        let mut offset = HEADER_SIZE + ENTRY_SIZE * self.chunks.len();
        for chunk in &self.chunks {
            offset = offset.next_multiple_of(ALIGN);
            w.u32(chunk.kind);
            w.u32(chunk.version);
            w.u64(offset as u64);
            offset += chunk.data.len();
        }
        for chunk in &self.chunks {
            w.align_zero(ALIGN);
            w.bytes(&chunk.data);
        }
        w.out
    }

    pub fn find(&self, kind: u32) -> Option<&Chunk> {
        self.chunks.iter().find(|c| c.kind == kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Container {
        Container {
            version: VERSION,
            chunks: vec![
                Chunk { kind: 0x1111, version: 0x900, offset: 0, data: vec![1, 2, 3, 4, 5, 6, 7, 8] },
                Chunk { kind: 0x2222, version: 0x901, offset: 0, data: vec![9; 24] },
            ],
        }
    }

    #[test]
    fn written_container_reads_back_the_same() {
        let bytes = sample().write();
        let back = Container::parse(&bytes).unwrap();
        assert_eq!(back.chunks.len(), 2);
        assert_eq!(back.chunks[0].offset, 48);
        assert_eq!(back.chunks[1].offset, 56);
        assert_eq!(back.chunks[1].data, vec![9; 24]);
        assert_eq!(back.write(), bytes);
    }

    #[test]
    fn unaligned_chunk_is_padded_to_eight() {
        let mut c = sample();
        c.chunks[0].data = vec![1, 2, 3];
        let bytes = c.write();
        let back = Container::parse(&bytes).unwrap();
        assert_eq!(back.chunks[1].offset % 8, 0);
        assert_eq!(back.chunks[0].data, vec![1, 2, 3, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn wrong_magic_is_refused() {
        let err = Container::parse(b"CrCh\0\0\0\0\0\0\0\0\0\0\0\0").unwrap_err();
        assert_eq!(err.offset, 0);
    }

    #[test]
    fn wrong_version_is_refused() {
        let mut bytes = sample().write();
        bytes[4] = 0x46;
        assert_eq!(Container::parse(&bytes).unwrap_err().offset, 4);
    }

    #[test]
    fn chunk_count_past_the_file_is_refused() {
        let mut bytes = sample().write();
        bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Container::parse(&bytes).is_err());
    }

    #[test]
    fn chunk_offset_past_the_file_is_refused() {
        let mut bytes = sample().write();
        bytes[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(Container::parse(&bytes).is_err());
    }
}
