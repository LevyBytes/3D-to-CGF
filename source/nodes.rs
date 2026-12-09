//! Three chunks of a static mesh's main file: export flags, level-of-detail distances, and
//! the node tree that places each submesh.
//!
//! Fields whose meaning is not known yet are kept exactly so that files round-trip.

use crate::bytes::{Error, Reader, Result, Writer};

/// Export flags (kind 0xBE5E493E): four u32, then either nothing or a 16-byte identifier and
/// 96 reserved bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFlags {
    pub words: [u32; 4],
    /// Present in static mesh files, absent in skinned mesh and skeleton files.
    pub identifier: Option<[u8; 16]>,
}

impl ExportFlags {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let words = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
        let identifier = if r.remaining() == 0 {
            None
        } else {
            let mut id = [0u8; 16];
            id.copy_from_slice(r.bytes(16)?);
            let at = r.pos();
            if r.bytes(96)?.iter().any(|&b| b != 0) {
                return Err(Error::new(at, "reserved bytes are not zero"));
            }
            Some(id)
        };
        if r.remaining() != 0 {
            return Err(Error::new(r.pos(), format!("{} bytes after the export flags", r.remaining())));
        }
        Ok(Self { words, identifier })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer::new();
        for v in self.words {
            w.u32(v);
        }
        if let Some(id) = &self.identifier {
            w.bytes(id);
            w.bytes(&[0; 96]);
        }
        w.out
    }
}

/// Level-of-detail distances (kind 0x9351756F): a count, six distances, a u32 and 16 reserved bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct LodDistance {
    pub count: u32,
    pub distances: [f32; 6],
    pub unknown: u32,
    pub reserved: [u8; 16],
}

impl LodDistance {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let count = r.u32()?;
        let mut distances = [0.0; 6];
        for d in &mut distances {
            *d = r.f32()?;
        }
        let unknown = r.u32()?;
        let mut reserved = [0u8; 16];
        reserved.copy_from_slice(r.bytes(16)?);
        if r.remaining() != 0 {
            return Err(Error::new(r.pos(), format!("{} bytes after the distances", r.remaining())));
        }
        Ok(Self { count, distances, unknown, reserved })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u32(self.count);
        for d in self.distances {
            w.f32(d);
        }
        w.u32(self.unknown);
        w.bytes(&self.reserved);
        w.out
    }
}

/// One node of the tree, 208 bytes in the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// The node's name, and after a line break any `key=value` properties.
    pub name: String,
    pub head: [u8; 32],
    /// World to node, 3 rows of 4.
    pub world_to_node: [f32; 12],
    /// Node to world, 3 rows of 4.
    pub node_to_world: [f32; 12],
    pub scale: [f32; 3],
    pub id: u32,
    pub unknown: u32,
    pub parent: Option<u16>,
    pub kind: u16,
    pub box_min: [f32; 3],
    pub box_max: [f32; 3],
    pub tail: [u8; 32],
}

/// The node tree (kind 0x70697FDA).
///
/// ```text
/// 0    8 x u32: h0, node count, geometry node count, index count, material count,
///      name table size, h6, h7
/// 32   node count x 208-byte node
/// ..   32 bytes
/// ..   index count x u16, material count x u16
/// ..   name table: node count names, each ended by a zero byte
/// ..   the rest of the chunk
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct NodeTree {
    pub h0: u32,
    pub geometry_nodes: u32,
    pub h6: u32,
    pub h7: u32,
    pub nodes: Vec<Node>,
    pub footer: [u8; 32],
    pub indices: Vec<u16>,
    pub materials: Vec<u16>,
    /// What follows the name table, kept as bytes.
    pub rest: Vec<u8>,
}

fn floats<const N: usize>(r: &mut Reader) -> Result<[f32; N]> {
    let mut out = [0.0; N];
    for v in &mut out {
        *v = r.f32()?;
    }
    Ok(out)
}

fn block32(r: &mut Reader) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    out.copy_from_slice(r.bytes(32)?);
    Ok(out)
}

impl NodeTree {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let h0 = r.u32()?;
        let node_count = r.u32()? as usize;
        let geometry_nodes = r.u32()?;
        let index_count = r.u32()? as usize;
        let material_count = r.u32()? as usize;
        let name_size = r.u32()? as usize;
        let h6 = r.u32()?;
        let h7 = r.u32()?;
        if node_count > r.remaining() / 208 {
            return Err(Error::new(4, format!("node count {node_count} does not fit the chunk")));
        }
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let head = block32(&mut r)?;
            let world_to_node = floats(&mut r)?;
            let node_to_world = floats(&mut r)?;
            let scale = r.vec3()?;
            let id = r.u32()?;
            let unknown = r.u32()?;
            let parent = match r.u16()? {
                0xFFFF => None,
                p => Some(p),
            };
            let kind = r.u16()?;
            let box_min = r.vec3()?;
            let box_max = r.vec3()?;
            let tail = block32(&mut r)?;
            nodes.push(Node {
                name: String::new(),
                head,
                world_to_node,
                node_to_world,
                scale,
                id,
                unknown,
                parent,
                kind,
                box_min,
                box_max,
                tail,
            });
        }
        let footer = block32(&mut r)?;
        if index_count > r.remaining() / 2 || material_count > r.remaining() / 2 {
            return Err(Error::new(12, "index or material count does not fit the chunk"));
        }
        let mut indices = Vec::with_capacity(index_count);
        for _ in 0..index_count {
            indices.push(r.u16()?);
        }
        let mut materials = Vec::with_capacity(material_count);
        for _ in 0..material_count {
            materials.push(r.u16()?);
        }
        let names_start = r.pos();
        for node in &mut nodes {
            let at = r.pos();
            node.name = std::str::from_utf8(r.cstr()?)
                .map_err(|_| Error::new(at, "node name is not UTF-8"))?
                .to_string();
        }
        if r.pos() - names_start != name_size {
            return Err(Error::new(
                names_start,
                format!("names take {} bytes, the header says {name_size}", r.pos() - names_start),
            ));
        }
        let rest = r.bytes(r.remaining())?.to_vec();
        Ok(Self { h0, geometry_nodes, h6, h7, nodes, footer, indices, materials, rest })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer::new();
        let name_size: usize = self.nodes.iter().map(|n| n.name.len() + 1).sum();
        w.u32(self.h0);
        w.u32(self.nodes.len() as u32);
        w.u32(self.geometry_nodes);
        w.u32(self.indices.len() as u32);
        w.u32(self.materials.len() as u32);
        w.u32(name_size as u32);
        w.u32(self.h6);
        w.u32(self.h7);
        for n in &self.nodes {
            w.bytes(&n.head);
            for v in n.world_to_node.iter().chain(&n.node_to_world) {
                w.f32(*v);
            }
            w.vec3(n.scale);
            w.u32(n.id);
            w.u32(n.unknown);
            w.u16(n.parent.unwrap_or(0xFFFF));
            w.u16(n.kind);
            w.vec3(n.box_min);
            w.vec3(n.box_max);
            w.bytes(&n.tail);
        }
        w.bytes(&self.footer);
        for &v in self.indices.iter().chain(&self.materials) {
            w.u16(v);
        }
        for n in &self.nodes {
            w.bytes(n.name.as_bytes());
            w.bytes(&[0]);
        }
        w.bytes(&self.rest);
        w.out
    }

    /// Problems in the tree. Empty when every parent is another node.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if let Some(p) = n.parent {
                if p as usize >= self.nodes.len() || p as usize == i {
                    out.push(format!("node {i} ({}) has parent {p} of {}", n.name, self.nodes.len()));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, parent: Option<u16>) -> Node {
        Node {
            name: name.to_string(),
            head: [1; 32],
            world_to_node: [0.5; 12],
            node_to_world: [2.0; 12],
            scale: [1.0; 3],
            id: 9,
            unknown: 0,
            parent,
            kind: 0,
            box_min: [-1.0; 3],
            box_max: [1.0; 3],
            tail: [0; 32],
        }
    }

    fn tree() -> NodeTree {
        NodeTree {
            h0: 0,
            geometry_nodes: 1,
            h6: 0,
            h7: 0,
            nodes: vec![node("root", None), node("lid", Some(0))],
            footer: [0; 32],
            indices: vec![0, 1],
            materials: vec![1, 8, 10],
            rest: vec![0; 3],
        }
    }

    #[test]
    fn written_tree_reads_back_the_same() {
        let t = tree();
        assert_eq!(NodeTree::parse(&t.write()).unwrap(), t);
        assert!(t.problems().is_empty());
    }

    #[test]
    fn parent_outside_the_tree_is_reported() {
        let mut t = tree();
        t.nodes[1].parent = Some(5);
        assert_eq!(t.problems().len(), 1);
    }

    #[test]
    fn huge_node_count_is_refused() {
        let mut bytes = tree().write();
        bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(NodeTree::parse(&bytes).is_err());
    }

    #[test]
    fn wrong_name_table_size_is_refused() {
        let mut bytes = tree().write();
        bytes[20..24].copy_from_slice(&3u32.to_le_bytes());
        assert!(NodeTree::parse(&bytes).is_err());
    }

    #[test]
    fn export_flags_round_trip_in_both_sizes() {
        let short = ExportFlags { words: [0, 1, 3, 0], identifier: None };
        assert_eq!(short.write().len(), 16);
        assert_eq!(ExportFlags::parse(&short.write()).unwrap(), short);
        let long = ExportFlags { words: [0, 1, 3, 0], identifier: Some([7; 16]) };
        assert_eq!(long.write().len(), 128);
        assert_eq!(ExportFlags::parse(&long.write()).unwrap(), long);
        assert!(ExportFlags::parse(&long.write()[..40]).is_err());
    }

    #[test]
    fn lod_distance_round_trips() {
        let lod = LodDistance { count: 4, distances: [0.015, 0.03, 0.06, 0.12, 0.24, 0.24], unknown: 0x100100, reserved: [0; 16] };
        let bytes = lod.write();
        assert_eq!(bytes.len(), 48);
        assert_eq!(LodDistance::parse(&bytes).unwrap(), lod);
        assert!(LodDistance::parse(&bytes[..40]).is_err());
    }
}
