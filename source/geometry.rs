//! The geometry chunk: counts and bounds, submesh ranges, then the vertex streams.
//!
//! Layout, all little-endian:
//!
//! ```text
//! 0    u32 flags
//! 4    mesh info, 76 bytes
//! 80   88 reserved bytes
//! 168  submesh count x 48-byte submesh
//! ..   extra count x u32, then zero bytes to a multiple of 8
//! ..   streams: { u32 tag, u32 element size, elements, zero bytes to a multiple of 8 }
//! ```
//!
//! The index stream holds one element per index; every other stream holds one per vertex.

use crate::bytes::{Error, Reader, Result, Writer};
use crate::names::stream;

const RESERVED: usize = 88;
const ALIGN: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct SubMesh {
    pub material: u16,
    pub node: u16,
    pub first_index: u32,
    pub index_count: u32,
    pub first_vertex: u32,
    /// Added to each 16-bit index of this submesh to reach its vertex.
    pub page_base: u32,
    pub vertex_count: u32,
    pub radius: f32,
    pub center: [f32; 3],
    pub unknown0: u32,
    pub unknown1: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub tag: u32,
    pub element_size: u32,
    /// The elements, back to back, without padding.
    pub data: Vec<u8>,
}

impl Stream {
    pub fn count(&self) -> usize {
        if self.element_size == 0 { 0 } else { self.data.len() / self.element_size as usize }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    pub flags: u32,
    pub flags2: u32,
    pub vertex_count: u32,
    pub index_count: u32,
    pub unknown: u32,
    pub model_min: [f32; 3],
    pub model_max: [f32; 3],
    /// The box that quantized positions are scaled by.
    pub scale_min: [f32; 3],
    pub scale_max: [f32; 3],
    pub vertex_format: u32,
    pub reserved: [u8; RESERVED],
    pub submeshes: Vec<SubMesh>,
    pub extra: Vec<u32>,
    pub streams: Vec<Stream>,
}

impl Geometry {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let flags = r.u32()?;
        let flags2 = r.u32()?;
        let vertex_count = r.u32()?;
        let index_count = r.u32()?;
        let submesh_count = r.u32()? as usize;
        let unknown = r.u32()?;
        let model_min = r.vec3()?;
        let model_max = r.vec3()?;
        let scale_min = r.vec3()?;
        let scale_max = r.vec3()?;
        let vertex_format = r.u32()?;
        let extra_count = r.u32()? as usize;
        let mut reserved = [0u8; RESERVED];
        reserved.copy_from_slice(r.bytes(RESERVED)?);

        // Counts come from the file, so check them against what is left before allocating.
        if submesh_count > r.remaining() / 48 {
            return Err(Error::new(16, format!("submesh count {submesh_count} does not fit the chunk")));
        }
        let mut submeshes = Vec::with_capacity(submesh_count);
        for _ in 0..submesh_count {
            submeshes.push(SubMesh {
                material: r.u16()?,
                node: r.u16()?,
                first_index: r.u32()?,
                index_count: r.u32()?,
                first_vertex: r.u32()?,
                page_base: r.u32()?,
                vertex_count: r.u32()?,
                radius: r.f32()?,
                center: r.vec3()?,
                unknown0: r.u32()?,
                unknown1: r.u32()?,
            });
        }
        if extra_count > r.remaining() / 4 {
            return Err(Error::new(76, format!("extra count {extra_count} does not fit the chunk")));
        }
        let mut extra = Vec::with_capacity(extra_count);
        for _ in 0..extra_count {
            extra.push(r.u32()?);
        }
        r.align_zero(ALIGN)?;

        let mut streams = Vec::new();
        while r.remaining() > 0 {
            let at = r.pos();
            let tag = r.u32()?;
            let element_size = r.u32()?;
            let count = if tag == stream::INDICES { index_count } else { vertex_count } as usize;
            let size = count
                .checked_mul(element_size as usize)
                .ok_or_else(|| Error::new(at, "stream size overflows"))?;
            let data = r.bytes(size).map_err(|e| {
                Error::new(at, format!("stream 0x{tag:08X} with element size {element_size}: {}", e.message))
            })?;
            streams.push(Stream { tag, element_size, data: data.to_vec() });
            r.align_zero(ALIGN)?;
        }

        Ok(Self {
            flags,
            flags2,
            vertex_count,
            index_count,
            unknown,
            model_min,
            model_max,
            scale_min,
            scale_max,
            vertex_format,
            reserved,
            submeshes,
            extra,
            streams,
        })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u32(self.flags);
        w.u32(self.flags2);
        w.u32(self.vertex_count);
        w.u32(self.index_count);
        w.u32(self.submeshes.len() as u32);
        w.u32(self.unknown);
        w.vec3(self.model_min);
        w.vec3(self.model_max);
        w.vec3(self.scale_min);
        w.vec3(self.scale_max);
        w.u32(self.vertex_format);
        w.u32(self.extra.len() as u32);
        w.bytes(&self.reserved);
        for s in &self.submeshes {
            w.u16(s.material);
            w.u16(s.node);
            w.u32(s.first_index);
            w.u32(s.index_count);
            w.u32(s.first_vertex);
            w.u32(s.page_base);
            w.u32(s.vertex_count);
            w.f32(s.radius);
            w.vec3(s.center);
            w.u32(s.unknown0);
            w.u32(s.unknown1);
        }
        for &word in &self.extra {
            w.u32(word);
        }
        w.align_zero(ALIGN);
        for s in &self.streams {
            w.u32(s.tag);
            w.u32(s.element_size);
            w.bytes(&s.data);
            w.align_zero(ALIGN);
        }
        w.out
    }

    pub fn stream(&self, tag: u32) -> Option<&Stream> {
        self.streams.iter().find(|s| s.tag == tag)
    }

    /// The index stream as 32-bit values, without the submesh page bases added.
    pub fn indices(&self) -> Option<Vec<u32>> {
        let s = self.stream(stream::INDICES)?;
        match s.element_size {
            2 => Some(s.data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32).collect()),
            4 => Some(s.data.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()),
            _ => None,
        }
    }

    /// Problems in how the parts refer to each other. Empty when the chunk is consistent.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let indices = self.indices();
        if indices.is_none() {
            out.push("no usable index stream".to_string());
        }
        for (i, s) in self.submeshes.iter().enumerate() {
            let index_end = s.first_index as u64 + s.index_count as u64;
            if index_end > self.index_count as u64 {
                out.push(format!("submesh {i}: indices {}..{index_end} pass the index count {}", s.first_index, self.index_count));
                continue;
            }
            if s.first_vertex as u64 + s.vertex_count as u64 > self.vertex_count as u64 {
                out.push(format!("submesh {i}: vertices pass the vertex count {}", self.vertex_count));
            }
            if s.index_count % 3 != 0 {
                out.push(format!("submesh {i}: index count {} is not a multiple of 3", s.index_count));
            }
            if let Some(indices) = &indices {
                let range = &indices[s.first_index as usize..index_end as usize];
                if let Some(max) = range.iter().max() {
                    let reach = *max as u64 + s.page_base as u64;
                    if reach >= self.vertex_count as u64 {
                        out.push(format!("submesh {i}: index reaches vertex {reach} of {}", self.vertex_count));
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Geometry {
        Geometry {
            flags: 0,
            flags2: 4,
            vertex_count: 3,
            index_count: 3,
            unknown: 7,
            model_min: [-1.0, -1.0, 0.0],
            model_max: [1.0, 1.0, 0.0],
            scale_min: [-1.0, -1.0, 0.0],
            scale_max: [1.0, 1.0, 0.0],
            vertex_format: 0,
            reserved: [0; RESERVED],
            submeshes: vec![SubMesh {
                material: 0,
                node: 0,
                first_index: 0,
                index_count: 3,
                first_vertex: 0,
                page_base: 0,
                vertex_count: 3,
                radius: 1.5,
                center: [0.0; 3],
                unknown0: 0,
                unknown1: 0,
            }],
            extra: vec![1, 2, 3],
            streams: vec![
                Stream { tag: stream::INDICES, element_size: 2, data: vec![0, 0, 1, 0, 2, 0] },
                Stream { tag: stream::VERTS_UVS, element_size: 20, data: vec![5; 60] },
            ],
        }
    }

    #[test]
    fn written_geometry_reads_back_the_same() {
        let geometry = sample();
        let bytes = geometry.write();
        assert_eq!(bytes.len() % 8, 0);
        assert_eq!(Geometry::parse(&bytes).unwrap(), geometry);
    }

    #[test]
    fn consistent_geometry_has_no_problems() {
        assert!(sample().problems().is_empty());
    }

    #[test]
    fn index_past_the_vertices_is_reported() {
        let mut geometry = sample();
        geometry.streams[0].data = vec![0, 0, 1, 0, 9, 0];
        assert_eq!(geometry.problems().len(), 1);
    }

    #[test]
    fn submesh_past_the_indices_is_reported() {
        let mut geometry = sample();
        geometry.submeshes[0].index_count = 6;
        assert_eq!(geometry.problems().len(), 1);
    }

    #[test]
    fn huge_counts_are_refused_without_allocating() {
        let mut bytes = sample().write();
        bytes[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Geometry::parse(&bytes).is_err());
        let mut bytes = sample().write();
        bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Geometry::parse(&bytes).is_err());
    }

    #[test]
    fn truncated_chunk_is_refused() {
        let bytes = sample().write();
        assert!(Geometry::parse(&bytes[..bytes.len() - 9]).is_err());
    }

    #[test]
    fn nonzero_padding_is_refused() {
        let mut bytes = sample().write();
        let last = bytes.len() - 1;
        bytes[last] = 1;
        assert!(Geometry::parse(&bytes).is_err());
    }
}
