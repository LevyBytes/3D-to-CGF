//! The compiled bones chunk (kind 0xC2011111): the skeleton a skinned mesh is bound to.
//!
//! Layout, all little-endian:
//!
//! ```text
//! 0   u32 bone count
//! 4   count x 68-byte bone: u32 controller id, u32 limb id, i32 parent index (-1 for none),
//!     parent-relative rotation (x, y, z, w) and position, world rotation and position
//! ..  count names, each ended by a zero byte, then zero bytes to a multiple of 8
//! ```
//!
//! One quirk of shipped files is kept so that they round-trip: when the names end exactly
//! on a multiple of 8, the file's material name follows them, ended by a zero byte and
//! padded to a multiple of 8. Every shipped chunk seen whose names end that way has it,
//! and no other chunk does.

use crate::bytes::{Error, Reader, Result, Writer};

const BONE_SIZE: usize = 68;
const ALIGN: usize = 8;

/// A rotation as (x, y, z, w) and a position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub rotation: [f32; 4],
    pub position: [f32; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bone {
    pub name: String,
    /// A 32-bit number identifying the bone to animation data.
    pub controller_id: u32,
    pub limb_id: u32,
    pub parent: Option<u32>,
    /// Relative to the parent bone.
    pub local: Transform,
    /// In the skeleton's own space.
    pub world: Transform,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Skeleton {
    pub bones: Vec<Bone>,
    /// The material name that follows the bone names when they end on a multiple of 8.
    pub trailing_material: Option<String>,
}

fn read_transform(r: &mut Reader) -> Result<Transform> {
    Ok(Transform { rotation: [r.f32()?, r.f32()?, r.f32()?, r.f32()?], position: r.vec3()? })
}

fn write_transform(w: &mut Writer, t: &Transform) {
    for v in t.rotation {
        w.f32(v);
    }
    w.vec3(t.position);
}

pub(crate) fn conjugate(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

pub(crate) fn multiply(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

pub(crate) fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let p = multiply(multiply(q, [v[0], v[1], v[2], 0.0]), conjugate(q));
    [p[0], p[1], p[2]]
}

pub(crate) fn unit(q: [f32; 4]) -> [f32; 4] {
    let len = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if len > 1e-8 && len.is_finite() { q.map(|v| v / len) } else { [0.0, 0.0, 0.0, 1.0] }
}

/// The rotation (x, y, z, w) whose matrix has the columns `x`, `y` and `z`, which must be
/// at right angles and of unit length.
pub fn rotation_from_axes(x: [f32; 3], y: [f32; 3], z: [f32; 3]) -> [f32; 4] {
    let (m00, m11, m22) = (x[0], y[1], z[2]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(y[2] - z[1]) / s, (z[0] - x[2]) / s, (x[1] - y[0]) / s, s / 4.0]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [s / 4.0, (y[0] + x[1]) / s, (z[0] + x[2]) / s, (y[2] - z[1]) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(y[0] + x[1]) / s, s / 4.0, (z[1] + y[2]) / s, (z[0] - x[2]) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(z[0] + x[2]) / s, (z[1] + y[2]) / s, s / 4.0, (x[1] - y[0]) / s]
    };
    unit(q)
}

impl Transform {
    /// This transform as seen from `parent`: both are in the same space.
    pub fn relative_to(&self, parent: &Transform) -> Transform {
        let inverse = conjugate(parent.rotation);
        let offset = [
            self.position[0] - parent.position[0],
            self.position[1] - parent.position[1],
            self.position[2] - parent.position[2],
        ];
        Transform { rotation: unit(multiply(inverse, self.rotation)), position: rotate(inverse, offset) }
    }
}

impl Skeleton {
    /// A skeleton from each bone's name, parent and place in the skeleton's space. Parents
    /// must come before their children. The two ids of a bone are the CRC-32 of its name
    /// and of its name in lower case, as in shipped files.
    pub fn from_world(bones: &[(String, Option<u32>, Transform)]) -> Result<Self> {
        let mut out = Vec::with_capacity(bones.len());
        for (i, (name, parent, world)) in bones.iter().enumerate() {
            let local = match parent {
                Some(p) if (*p as usize) < i => world.relative_to(&bones[*p as usize].2),
                Some(_) => return Err(Error::new(0, format!("bone {i} ({name}) comes before its parent"))),
                None => *world,
            };
            out.push(Bone {
                name: name.clone(),
                controller_id: crate::crc::crc32(name.as_bytes()),
                limb_id: crate::crc::crc32(name.to_ascii_lowercase().as_bytes()),
                parent: *parent,
                local,
                world: *world,
            });
        }
        Ok(Self { bones: out, trailing_material: None })
    }

    /// This skeleton with the bones of an attached one (a head's own skeleton, joined to the
    /// body's where they share bone names, as the engine joins them) added after its own.
    /// A bone whose name this skeleton has is this skeleton's; any other keeps its place
    /// under its parent, which is found by name. Bones whose parent is nowhere are left out.
    /// Returns the joined skeleton and the numbers of the bones added.
    pub fn with_attached(&self, other: &Skeleton) -> (Skeleton, Vec<usize>) {
        let mut out = self.clone();
        let find = |s: &Skeleton, name: &str| s.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
        let mut added = Vec::new();
        for bone in &other.bones {
            if find(&out, &bone.name).is_some() {
                continue;
            }
            let Some(parent) = bone.parent.and_then(|p| find(&out, &other.bones[p as usize].name)) else { continue };
            let above = out.bones[parent].world;
            out.bones.push(Bone {
                name: bone.name.clone(),
                controller_id: bone.controller_id,
                limb_id: bone.limb_id,
                parent: Some(parent as u32),
                local: bone.local,
                world: Transform { rotation: unit(multiply(above.rotation, bone.local.rotation)), position: { let r = rotate(above.rotation, bone.local.position); [above.position[0] + r[0], above.position[1] + r[1], above.position[2] + r[2]] } },
            });
            added.push(out.bones.len() - 1);
        }
        (out, added)
    }

    /// How far each bone's stored parent-relative place is from the one worked out from the
    /// two world places: the largest difference in any position or rotation value.
    pub fn local_error(&self) -> f32 {
        let mut worst = 0.0f32;
        for bone in &self.bones {
            let expected = match bone.parent {
                Some(p) => bone.world.relative_to(&self.bones[p as usize].world),
                None => bone.world,
            };
            // A rotation and its negative are the same rotation.
            let flip = if (0..4).map(|i| expected.rotation[i] * bone.local.rotation[i]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
            for i in 0..4 {
                worst = worst.max((expected.rotation[i] * flip - bone.local.rotation[i]).abs());
            }
            for i in 0..3 {
                worst = worst.max((expected.position[i] - bone.local.position[i]).abs());
            }
        }
        worst
    }

    /// The ids this library would give each bone, against the stored ones: how many bones
    /// have both as `from_world` makes them.
    pub fn ids_as_built(&self) -> usize {
        self.bones
            .iter()
            .filter(|b| {
                b.controller_id == crate::crc::crc32(b.name.as_bytes())
                    && b.limb_id == crate::crc::crc32(b.name.to_ascii_lowercase().as_bytes())
            })
            .count()
    }

    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let count = r.u32()? as usize;
        if count > r.remaining() / BONE_SIZE {
            return Err(Error::new(0, format!("bone count {count} does not fit the chunk")));
        }
        let mut bones = Vec::with_capacity(count);
        for _ in 0..count {
            let at = r.pos();
            let controller_id = r.u32()?;
            let limb_id = r.u32()?;
            let parent = r.u32()? as i32;
            let parent = match parent {
                -1 => None,
                p if p >= 0 && (p as usize) < count => Some(p as u32),
                p => return Err(Error::new(at + 8, format!("parent index {p} is outside the {count} bones"))),
            };
            let local = read_transform(&mut r)?;
            let world = read_transform(&mut r)?;
            bones.push(Bone { name: String::new(), controller_id, limb_id, parent, local, world });
        }
        for bone in &mut bones {
            let at = r.pos();
            bone.name = std::str::from_utf8(r.cstr()?)
                .map_err(|_| Error::new(at, "bone name is not UTF-8"))?
                .to_string();
        }
        r.align_zero(ALIGN)?;
        let mut trailing_material = None;
        if r.remaining() != 0 {
            let at = r.pos();
            let name = std::str::from_utf8(r.cstr()?).map_err(|_| Error::new(at, "trailing material name is not UTF-8"))?;
            trailing_material = Some(name.to_string());
            r.align_zero(ALIGN)?;
        }
        if r.remaining() != 0 {
            return Err(Error::new(r.pos(), format!("{} bytes after the bone names", r.remaining())));
        }
        Ok(Self { bones, trailing_material })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u32(self.bones.len() as u32);
        for bone in &self.bones {
            w.u32(bone.controller_id);
            w.u32(bone.limb_id);
            w.u32(bone.parent.map_or(u32::MAX, |p| p));
            write_transform(&mut w, &bone.local);
            write_transform(&mut w, &bone.world);
        }
        for bone in &self.bones {
            w.bytes(bone.name.as_bytes());
            w.bytes(&[0]);
        }
        w.align_zero(ALIGN);
        if let Some(name) = &self.trailing_material {
            w.bytes(name.as_bytes());
            w.bytes(&[0]);
            w.align_zero(ALIGN);
        }
        w.out
    }

    /// Problems in the bone hierarchy. Empty when it is a forest with parents before children.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, bone) in self.bones.iter().enumerate() {
            if let Some(p) = bone.parent {
                if p as usize >= i {
                    out.push(format!("bone {i} ({}) comes before its parent {p}", bone.name));
                }
            }
            if bone.name.is_empty() {
                out.push(format!("bone {i} has no name"));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REST: Transform = Transform { rotation: [0.0, 0.0, 0.0, 1.0], position: [0.0, 0.0, 0.0] };

    fn sample() -> Skeleton {
        let bone = |name: &str, parent| Bone {
            name: name.to_string(),
            controller_id: 0x1234,
            limb_id: 0,
            parent,
            local: REST,
            world: Transform { rotation: REST.rotation, position: [0.0, 0.5, 1.0] },
        };
        Skeleton { bones: vec![bone("Hips", None), bone("Spine", Some(0)), bone("Head", Some(1))], trailing_material: None }
    }

    #[test]
    fn written_skeleton_reads_back_the_same() {
        let skeleton = sample();
        let bytes = skeleton.write();
        assert_eq!(bytes.len() % 8, 0);
        assert_eq!(Skeleton::parse(&bytes).unwrap(), skeleton);
        assert!(skeleton.problems().is_empty());
    }

    #[test]
    fn trailing_material_name_survives() {
        let mut skeleton = sample();
        skeleton.trailing_material = Some("m_suit_01".to_string());
        let bytes = skeleton.write();
        assert_eq!(bytes.len() % 8, 0);
        assert_eq!(Skeleton::parse(&bytes).unwrap(), skeleton);
    }

    #[test]
    fn parent_outside_the_bones_is_refused() {
        let mut bytes = sample().write();
        bytes[12..16].copy_from_slice(&7i32.to_le_bytes());
        assert!(Skeleton::parse(&bytes).is_err());
    }

    #[test]
    fn huge_bone_count_is_refused() {
        let mut bytes = sample().write();
        bytes[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Skeleton::parse(&bytes).is_err());
    }

    #[test]
    fn missing_name_is_refused() {
        let bytes = sample().write();
        assert!(Skeleton::parse(&bytes[..4 + 3 * BONE_SIZE + 5]).is_err());
    }

    #[test]
    fn child_before_parent_is_reported() {
        let mut skeleton = sample();
        skeleton.bones[0].parent = Some(2);
        assert_eq!(skeleton.problems().len(), 1);
    }
}
