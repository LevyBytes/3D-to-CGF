//! Two small chunks that tie a mesh to its material file.
//!
//! The material name chunk (kind 0x83353333):
//!
//! ```text
//! 0    128 bytes: the material file's name, then zeros
//! 128  u32 slot count
//! 132  32 reserved bytes
//! 164  count x u16 material slot
//! ..   count x f32, one value per slot
//! ..   zero bytes to a multiple of 8
//! ```
//!
//! The mesh info chunk (kind 0x92914444):
//!
//! ```text
//! 0    u32 flags, u32 vertex count, u32 index count, u32 submesh count
//! 16   two f32
//! 24   bounding box: minimum and maximum, 3 f32 each
//! 48   three u32
//! 60   u32 vertex format
//! 64   u32 slot count
//! 68   28 reserved bytes
//! 96   count x u16 material slot
//! ..   count x f32, one value per slot
//! ..   zero bytes to a multiple of 8
//! ```
//!
//! The meaning of the per-slot values and of the fields named `unknown` is not known yet.
//! They are kept exactly so that files round-trip.

use crate::bytes::{Error, Reader, Result, Writer};

const NAME_SIZE: usize = 128;
const ALIGN: usize = 8;

/// A material slot used by the mesh, with the value stored beside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub material: u16,
    pub value: f32,
}

fn read_slots(r: &mut Reader, count: usize) -> Result<Vec<Slot>> {
    if count > r.remaining() / 6 {
        return Err(Error::new(r.pos(), format!("slot count {count} does not fit the chunk")));
    }
    let mut slots = Vec::with_capacity(count);
    for _ in 0..count {
        slots.push(Slot { material: r.u16()?, value: 0.0 });
    }
    for slot in &mut slots {
        slot.value = r.f32()?;
    }
    r.align_zero(ALIGN)?;
    if r.remaining() != 0 {
        return Err(Error::new(r.pos(), format!("{} bytes after the slots", r.remaining())));
    }
    Ok(slots)
}

fn write_slots(w: &mut Writer, slots: &[Slot]) {
    for slot in slots {
        w.u16(slot.material);
    }
    for slot in slots {
        w.f32(slot.value);
    }
    w.align_zero(ALIGN);
}

#[derive(Debug, Clone, PartialEq)]
pub struct MaterialName {
    /// The material file's name, at most 127 bytes.
    pub name: String,
    pub reserved: [u8; 32],
    pub slots: Vec<Slot>,
}

impl MaterialName {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let field = r.bytes(NAME_SIZE)?;
        let len = field.iter().position(|&b| b == 0).ok_or_else(|| Error::new(0, "material name has no ending zero byte"))?;
        if field[len..].iter().any(|&b| b != 0) {
            return Err(Error::new(len, "bytes after the material name are not zero"));
        }
        let name = std::str::from_utf8(&field[..len])
            .map_err(|_| Error::new(0, "material name is not UTF-8"))?
            .to_string();
        let count = r.u32()? as usize;
        let mut reserved = [0u8; 32];
        reserved.copy_from_slice(r.bytes(32)?);
        let slots = read_slots(&mut r, count)?;
        Ok(Self { name, reserved, slots })
    }

    /// Fails when the name does not fit its 128-byte field.
    pub fn write(&self) -> Result<Vec<u8>> {
        if self.name.len() >= NAME_SIZE || self.name.contains('\0') {
            return Err(Error::new(0, format!("material name must be under {NAME_SIZE} bytes with no zero byte")));
        }
        let mut w = Writer::new();
        w.bytes(self.name.as_bytes());
        w.out.resize(NAME_SIZE, 0);
        w.u32(self.slots.len() as u32);
        w.bytes(&self.reserved);
        write_slots(&mut w, &self.slots);
        Ok(w.out)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeshInfo {
    pub flags: u32,
    pub vertex_count: u32,
    pub index_count: u32,
    pub submesh_count: u32,
    pub unknown_f: [f32; 2],
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub unknown_u: [u32; 3],
    pub vertex_format: u32,
    pub reserved: [u8; 28],
    pub slots: Vec<Slot>,
}

impl MeshInfo {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let flags = r.u32()?;
        let vertex_count = r.u32()?;
        let index_count = r.u32()?;
        let submesh_count = r.u32()?;
        let unknown_f = [r.f32()?, r.f32()?];
        let min = r.vec3()?;
        let max = r.vec3()?;
        let unknown_u = [r.u32()?, r.u32()?, r.u32()?];
        let vertex_format = r.u32()?;
        let count = r.u32()? as usize;
        let mut reserved = [0u8; 28];
        reserved.copy_from_slice(r.bytes(28)?);
        let slots = read_slots(&mut r, count)?;
        Ok(Self {
            flags,
            vertex_count,
            index_count,
            submesh_count,
            unknown_f,
            min,
            max,
            unknown_u,
            vertex_format,
            reserved,
            slots,
        })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u32(self.flags);
        w.u32(self.vertex_count);
        w.u32(self.index_count);
        w.u32(self.submesh_count);
        w.f32(self.unknown_f[0]);
        w.f32(self.unknown_f[1]);
        w.vec3(self.min);
        w.vec3(self.max);
        for v in self.unknown_u {
            w.u32(v);
        }
        w.u32(self.vertex_format);
        w.u32(self.slots.len() as u32);
        w.bytes(&self.reserved);
        write_slots(&mut w, &self.slots);
        w.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots() -> Vec<Slot> {
        vec![Slot { material: 1, value: 0.5 }, Slot { material: 8, value: 0.25 }, Slot { material: 10, value: 2.0 }]
    }

    #[test]
    fn written_material_name_reads_back_the_same() {
        let chunk = MaterialName { name: "objects/props/crate".to_string(), reserved: [0; 32], slots: slots() };
        let bytes = chunk.write().unwrap();
        assert_eq!(bytes.len(), 184);
        assert_eq!(MaterialName::parse(&bytes).unwrap(), chunk);
    }

    #[test]
    fn material_name_that_does_not_fit_is_refused() {
        let chunk = MaterialName { name: "x".repeat(128), reserved: [0; 32], slots: Vec::new() };
        assert!(chunk.write().is_err());
    }

    #[test]
    fn junk_after_the_material_name_is_refused() {
        let chunk = MaterialName { name: "a".to_string(), reserved: [0; 32], slots: slots() };
        let mut bytes = chunk.write().unwrap();
        bytes[100] = b'z';
        assert!(MaterialName::parse(&bytes).is_err());
    }

    #[test]
    fn huge_slot_count_is_refused() {
        let chunk = MaterialName { name: "a".to_string(), reserved: [0; 32], slots: slots() };
        let mut bytes = chunk.write().unwrap();
        bytes[128..132].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(MaterialName::parse(&bytes).is_err());
    }

    #[test]
    fn written_mesh_info_reads_back_the_same() {
        let chunk = MeshInfo {
            flags: 4,
            vertex_count: 6886,
            index_count: 23136,
            submesh_count: 3,
            unknown_f: [0.0002, 0.015],
            min: [-1.0, -1.0, 0.0],
            max: [1.0, 1.0, 1.0],
            unknown_u: [144, 46272, 179036],
            vertex_format: 4,
            reserved: [0; 28],
            slots: slots(),
        };
        let bytes = chunk.write();
        assert_eq!(bytes.len(), 120);
        assert_eq!(MeshInfo::parse(&bytes).unwrap(), chunk);
    }

    #[test]
    fn truncated_mesh_info_is_refused() {
        assert!(MeshInfo::parse(&[0u8; 90]).is_err());
    }
}
