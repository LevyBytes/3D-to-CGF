//! Reading binary glTF 2.0 (`.glb`) into a `Mesh`.
//!
//! Every mesh in the default scene is merged into one, with its node's transform applied.
//! glTF is Y up; the result is Z up: (x, y, z) becomes (x, -z, y).
//!
//! Read so far: triangle meshes with positions, normals, first UV set, materials and their
//! pictures, and one skin: its joints become bones, and skinned vertices are placed where
//! the scene shows them, so that the bones' places in the scene are the rest pose.
//! Not read yet: animations, more than one skin, and data stored outside the file.

use crate::bytes::{Error, Result};
use crate::json::{self, Value};
use crate::mesh::Part;
use crate::obj::Model;
use crate::anim::BoneKeys;
use crate::glb::Motion;
use crate::skeleton::{Skeleton, Transform, multiply as quat_multiply, rotation_from_axes, unit};

const MAX_NODE_DEPTH: usize = 256;

pub(crate) type Matrix = [f32; 16];

pub(crate) const IDENTITY: Matrix = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Column-major product: apply `b`, then `a`.
pub(crate) fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = [0.0; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum();
        }
    }
    out
}

pub(crate) fn point(m: &Matrix, p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

/// A direction across a surface keeps being across it under the inverse transpose of the
/// matrix's 3 x 3 part, which is its cofactor matrix up to scale.
pub(crate) fn normal(m: &Matrix, n: [f32; 3]) -> [f32; 3] {
    let c = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
    let cof = [
        [c(5, 6, 9, 10), -c(1, 2, 9, 10), c(1, 2, 5, 6)],
        [-c(4, 6, 8, 10), c(0, 2, 8, 10), -c(0, 2, 4, 6)],
        [c(4, 5, 8, 9), -c(0, 1, 8, 9), c(0, 1, 4, 5)],
    ];
    let v = [
        cof[0][0] * n[0] + cof[0][1] * n[1] + cof[0][2] * n[2],
        cof[1][0] * n[0] + cof[1][1] * n[1] + cof[1][2] * n[2],
        cof[2][0] * n[0] + cof[2][1] * n[1] + cof[2][2] * n[2],
    ];
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-20 { [v[0] / len, v[1] / len, v[2] / len] } else { n }
}

pub(crate) fn determinant3(m: &Matrix) -> f32 {
    m[0] * (m[5] * m[10] - m[6] * m[9]) - m[4] * (m[1] * m[10] - m[2] * m[9]) + m[8] * (m[1] * m[6] - m[2] * m[5])
}

fn turn(v: [f32; 3]) -> [f32; 3] {
    [v[0], 0.0 - v[2], v[1]]
}

fn floats<const N: usize>(value: Option<&Value>) -> Option<[f32; N]> {
    let list = value?.as_list()?;
    if list.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (slot, v) in out.iter_mut().zip(list) {
        *slot = v.as_f64()? as f32;
    }
    Some(out)
}

fn node_matrix(node: &Value) -> Matrix {
    if let Some(m) = floats::<16>(node.get("matrix")) {
        return m;
    }
    let t = floats::<3>(node.get("translation")).unwrap_or([0.0; 3]);
    let [x, y, z, w] = floats::<4>(node.get("rotation")).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let s = floats::<3>(node.get("scale")).unwrap_or([1.0; 3]);
    [
        (1.0 - 2.0 * (y * y + z * z)) * s[0],
        (2.0 * (x * y + w * z)) * s[0],
        (2.0 * (x * z - w * y)) * s[0],
        0.0,
        (2.0 * (x * y - w * z)) * s[1],
        (1.0 - 2.0 * (x * x + z * z)) * s[1],
        (2.0 * (y * z + w * x)) * s[1],
        0.0,
        (2.0 * (x * z + w * y)) * s[2],
        (2.0 * (y * z - w * x)) * s[2],
        (1.0 - 2.0 * (x * x + y * y)) * s[2],
        0.0,
        t[0],
        t[1],
        t[2],
        1.0,
    ]
}

struct File<'a> {
    doc: Value,
    bin: &'a [u8],
}

/// A skin read for use: its joints as bones, parents first.
struct Rig {
    skin: usize,
    /// Per joint, as the skin lists them: the matrix that takes a bound vertex to where the
    /// scene shows it (the joint's place in the scene times its inverse bind matrix).
    matrices: Vec<Matrix>,
    /// Per joint, as the skin lists them: its number among the bones.
    bone: Vec<u16>,
    /// Per joint, as the skin lists them: its node.
    joints: Vec<usize>,
    skeleton: Skeleton,
}

/// Frames per second that animation times are counted in.
const FPS: f32 = 30.0;

/// The lengths of a matrix's three axes, and the rotation left when they are squared up.
pub(crate) fn scale_and_rotation(m: &Matrix) -> ([f32; 3], [f32; 4]) {
    let column = |c: usize| [m[c * 4], m[c * 4 + 1], m[c * 4 + 2]];
    let length = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let scale = [length(column(0)), length(column(1)), length(column(2))];
    if scale.iter().any(|s| *s < 1e-12) {
        return (scale, [0.0, 0.0, 0.0, 1.0]);
    }
    let x = column(0).map(|v| v / scale[0]);
    let y = column(1).map(|v| v / scale[1]);
    let z = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    (scale, rotation_from_axes(x, y, z))
}

/// The file's animations, for the joints of `rig`: each joint's keys relative to its parent
/// bone, with times counted in frames. Scale keys and keys for other nodes are left out.
fn motions(file: &File, rig: &Rig, worlds: &[Option<Matrix>], parents: &[Option<usize>]) -> Result<Vec<Motion>> {
    let Some(list) = file.doc.get("animations").and_then(Value::as_list) else { return Ok(Vec::new()) };
    let joint_of: std::collections::HashMap<usize, usize> = rig.joints.iter().enumerate().map(|(k, &n)| (n, k)).collect();
    let mut out = Vec::new();
    for (number, animation) in list.iter().enumerate() {
        let fail = |what: &str| Error::new(0, format!("animation {number}: {what}"));
        let name = animation.get("name").and_then(Value::as_str).map_or(format!("clip_{number}"), str::to_string);
        let mut bones: std::collections::BTreeMap<u16, BoneKeys> = std::collections::BTreeMap::new();
        for channel in animation.get("channels").and_then(Value::as_list).unwrap_or(&[]) {
            let Some(target) = channel.get("target") else { continue };
            let Some(&joint) = target.get("node").and_then(Value::as_usize).and_then(|n| joint_of.get(&n)) else { continue };
            let width = match target.get("path").and_then(Value::as_str) {
                Some("rotation") => 4,
                Some("translation") => 3,
                _ => continue,
            };
            let sampler = channel
                .get("sampler")
                .and_then(Value::as_usize)
                .and_then(|s| animation.get("samplers")?.at(s))
                .ok_or_else(|| fail("a channel has no sampler"))?;
            let times = file.accessor(sampler.get("input").and_then(Value::as_usize).ok_or_else(|| fail("a sampler has no times"))?, 1)?;
            let values = file.accessor(sampler.get("output").and_then(Value::as_usize).ok_or_else(|| fail("a sampler has no values"))?, width)?;
            // A cubic sampler stores a slope, the value and another slope for each key.
            let (per_key, skip) = if sampler.get("interpolation").and_then(Value::as_str) == Some("CUBICSPLINE") { (3, 1) } else { (1, 0) };
            if values.len() != times.len() * width * per_key {
                return Err(fail("a sampler's values do not match its times"));
            }
            // A joint under another joint is already relative to its parent bone; any other
            // is a root bone, placed by the node above it. Lengths follow the parent's scale.
            let node = rig.joints[joint];
            let above = parents[node].and_then(|p| worlds[p]).unwrap_or(IDENTITY);
            let under_joint = parents[node].is_some_and(|p| joint_of.contains_key(&p));
            let (scale, turn_above) = scale_and_rotation(&above);
            let bone = rig.bone[joint];
            let keys = bones.entry(bone).or_insert_with(|| BoneKeys { bone: rig.skeleton.bones[bone as usize].controller_id, ..BoneKeys::default() });
            for (i, time) in times.iter().enumerate() {
                let frame = (time * FPS).round().clamp(0.0, 65535.0) as u16;
                let v = &values[(i * per_key + skip) * width..][..width];
                if width == 4 {
                    let mut q = unit([v[0], v[1], v[2], v[3]]);
                    if !under_joint {
                        q = unit(quat_multiply(turn_above, q));
                    }
                    keys.rotations.push((frame, [q[0], 0.0 - q[2], q[1], q[3]]));
                } else {
                    let p = if under_joint { [v[0] * scale[0], v[1] * scale[1], v[2] * scale[2]] } else { point(&above, [v[0], v[1], v[2]]) };
                    keys.positions.push((frame, turn(p)));
                }
            }
        }
        // One key per frame, in frame order: of several keys on one frame the last wins.
        let mut bones: Vec<BoneKeys> = bones.into_values().collect();
        for keys in &mut bones {
            keys.rotations.sort_by_key(|k| k.0);
            keys.rotations.reverse();
            keys.rotations.dedup_by_key(|k| k.0);
            keys.rotations.reverse();
            keys.positions.sort_by_key(|k| k.0);
            keys.positions.reverse();
            keys.positions.dedup_by_key(|k| k.0);
            keys.positions.reverse();
        }
        if !bones.is_empty() {
            out.push(Motion { name, fps: FPS, bones });
        }
    }
    Ok(out)
}

impl Rig {
    fn read(file: &File, skin: usize, worlds: &[Option<Matrix>], parents: &[Option<usize>]) -> Result<Rig> {
        let fail = |what: &str| Error::new(0, format!("skin {skin}: {what}"));
        let entry = file.item("skins", skin)?;
        let joints: Vec<usize> = entry
            .get("joints")
            .and_then(Value::as_list)
            .map(|l| l.iter().filter_map(Value::as_usize).collect())
            .unwrap_or_default();
        if joints.is_empty() || joints.len() > u16::MAX as usize {
            return Err(fail("no joints, or too many"));
        }
        let mut places = Vec::with_capacity(joints.len());
        for &node in &joints {
            places.push(worlds.get(node).copied().flatten().ok_or_else(|| fail("a joint is not in the scene"))?);
        }
        let bind = match entry.get("inverseBindMatrices").and_then(Value::as_usize) {
            Some(a) => file.accessor(a, 16)?,
            None => Vec::new(),
        };
        if !bind.is_empty() && bind.len() != joints.len() * 16 {
            return Err(fail("the inverse bind matrices do not match the joints"));
        }
        let matrices = (0..joints.len())
            .map(|k| match bind.get(k * 16..k * 16 + 16) {
                Some(m) => multiply(&places[k], m.try_into().expect("16 values")),
                None => places[k],
            })
            .collect();

        // A joint's parent bone is its nearest ancestor among the joints.
        let number: std::collections::HashMap<usize, usize> = joints.iter().enumerate().map(|(k, &n)| (n, k)).collect();
        let mut parent = vec![None; joints.len()];
        let mut depth = vec![0usize; joints.len()];
        for (k, &node) in joints.iter().enumerate() {
            let mut at = parents[node];
            let mut steps = 0;
            while let Some(n) = at {
                if parent[k].is_none() {
                    parent[k] = number.get(&n).copied();
                }
                if number.contains_key(&n) {
                    depth[k] += 1;
                }
                at = parents[n];
                steps += 1;
                if steps > parents.len() {
                    return Err(fail("the joints do not form a tree"));
                }
            }
        }
        let mut order: Vec<usize> = (0..joints.len()).collect();
        order.sort_by_key(|&k| depth[k]);
        let mut bone = vec![0u16; joints.len()];
        for (i, &k) in order.iter().enumerate() {
            bone[k] = i as u16;
        }
        let mut list = Vec::with_capacity(joints.len());
        for &k in &order {
            let name = file.item("nodes", joints[k])?.get("name").and_then(Value::as_str).map_or(format!("joint_{k}"), str::to_string);
            let m = &places[k];
            // The joint's axes, squared up: scale and shear are left behind.
            let axis = |c: usize| {
                let v = [m[c * 4], m[c * 4 + 1], m[c * 4 + 2]];
                let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                if len > 1e-12 { [v[0] / len, v[1] / len, v[2] / len] } else { [0.0; 3] }
            };
            let (x, y) = (axis(0), axis(1));
            let z = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
            let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
            let q = if x == [0.0; 3] || z == [0.0; 3] { [0.0, 0.0, 0.0, 1.0] } else { rotation_from_axes(x, y, z) };
            let world = Transform { rotation: [q[0], 0.0 - q[2], q[1], q[3]], position: turn([m[12], m[13], m[14]]) };
            list.push((name, parent[k].map(|p| bone[p] as u32), world));
        }
        Ok(Rig { skin, matrices, bone, joints, skeleton: Skeleton::from_world(&list)? })
    }
}

impl File<'_> {
    fn item(&self, list: &str, index: usize) -> Result<&Value> {
        self.doc
            .get(list)
            .and_then(|l| l.at(index))
            .ok_or_else(|| Error::new(0, format!("the file has no {list} entry {index}")))
    }

    /// An accessor's elements as rows of `width` floats, with normalized integers scaled.
    fn accessor(&self, index: usize, width: usize) -> Result<Vec<f32>> {
        let fail = |what: &str| Error::new(0, format!("accessor {index}: {what}"));
        let a = self.item("accessors", index)?;
        if a.get("sparse").is_some() {
            return Err(fail("sparse storage is not read yet"));
        }
        let kind = a.get("type").and_then(Value::as_str).unwrap_or("");
        let have = match kind {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => return Err(fail("an unexpected element type")),
        };
        if have != width {
            return Err(fail("the wrong number of components"));
        }
        let count = a.get("count").and_then(Value::as_usize).ok_or_else(|| fail("no count"))?;
        let component = a.get("componentType").and_then(Value::as_usize).unwrap_or(0);
        let normalized = a.get("normalized") == Some(&Value::Bool(true));
        let size = match component {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return Err(fail("an unknown component type")),
        };
        let view = self.item("bufferViews", a.get("bufferView").and_then(Value::as_usize).ok_or_else(|| fail("no buffer view"))?)?;
        if view.get("buffer").and_then(Value::as_usize).unwrap_or(0) != 0 {
            return Err(fail("data outside the file is not read yet"));
        }
        let start = view.get("byteOffset").and_then(Value::as_usize).unwrap_or(0)
            + a.get("byteOffset").and_then(Value::as_usize).unwrap_or(0);
        let stride = view.get("byteStride").and_then(Value::as_usize).filter(|s| *s > 0).unwrap_or(size * width);
        let needed = count
            .checked_sub(1)
            .map_or(Some(0), |n| n.checked_mul(stride).and_then(|b| b.checked_add(size * width)))
            .and_then(|len| start.checked_add(len))
            .filter(|end| *end <= self.bin.len())
            .ok_or_else(|| fail("the data passes the end of the file"))?;
        debug_assert!(needed <= self.bin.len());
        let mut out = Vec::with_capacity(count * width);
        for i in 0..count {
            for c in 0..width {
                let at = start + i * stride + c * size;
                let b = &self.bin[at..at + size];
                let value = match component {
                    5120 => {
                        let v = b[0] as i8 as f32;
                        if normalized { (v / 127.0).max(-1.0) } else { v }
                    }
                    5121 => {
                        let v = b[0] as f32;
                        if normalized { v / 255.0 } else { v }
                    }
                    5122 => {
                        let v = i16::from_le_bytes([b[0], b[1]]) as f32;
                        if normalized { (v / 32767.0).max(-1.0) } else { v }
                    }
                    5123 => {
                        let v = u16::from_le_bytes([b[0], b[1]]) as f32;
                        if normalized { v / 65535.0 } else { v }
                    }
                    5125 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
                    _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                };
                if !value.is_finite() {
                    return Err(fail("a number is not finite"));
                }
                out.push(value);
            }
        }
        Ok(out)
    }

    /// The bytes of the image file a texture reference points at, when they are in this file.
    fn image(&self, reference: Option<&Value>) -> Option<Vec<u8>> {
        let texture = reference?.get("index")?.as_usize()?;
        let source = self.doc.get("textures")?.at(texture)?.get("source")?.as_usize()?;
        let view = self.doc.get("images")?.at(source)?.get("bufferView")?.as_usize()?;
        let view = self.doc.get("bufferViews")?.at(view)?;
        if view.get("buffer").and_then(Value::as_usize).unwrap_or(0) != 0 {
            return None;
        }
        let start = view.get("byteOffset").and_then(Value::as_usize).unwrap_or(0);
        let end = start.checked_add(view.get("byteLength")?.as_usize()?)?;
        self.bin.get(start..end).map(<[u8]>::to_vec)
    }

    fn indices(&self, index: usize) -> Result<Vec<u32>> {
        let a = self.item("accessors", index)?;
        // Read through f64-safe integer paths: 32-bit indices do not fit an f32 exactly.
        let component = a.get("componentType").and_then(Value::as_usize).unwrap_or(0);
        if component != 5125 {
            return Ok(self.accessor(index, 1)?.into_iter().map(|v| v as u32).collect());
        }
        let fail = |what: &str| Error::new(0, format!("accessor {index}: {what}"));
        let count = a.get("count").and_then(Value::as_usize).ok_or_else(|| fail("no count"))?;
        let view = self.item("bufferViews", a.get("bufferView").and_then(Value::as_usize).ok_or_else(|| fail("no buffer view"))?)?;
        let start = view.get("byteOffset").and_then(Value::as_usize).unwrap_or(0)
            + a.get("byteOffset").and_then(Value::as_usize).unwrap_or(0);
        let stride = view.get("byteStride").and_then(Value::as_usize).filter(|s| *s > 0).unwrap_or(4);
        let mut out = Vec::with_capacity(count.min(self.bin.len() / 4));
        for i in 0..count {
            let at = i.checked_mul(stride).and_then(|o| o.checked_add(start)).ok_or_else(|| fail("the data passes the end of the file"))?;
            let b = self.bin.get(at..at + 4).ok_or_else(|| fail("the data passes the end of the file"))?;
            out.push(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        }
        Ok(out)
    }
}

/// Parse a `.glb` file.
pub fn parse(data: &[u8]) -> Result<Model> {
    if data.len() < 20 || &data[0..4] != b"glTF" {
        return Err(Error::new(0, "not a binary glTF file"));
    }
    if u32::from_le_bytes([data[4], data[5], data[6], data[7]]) != 2 {
        return Err(Error::new(4, "only glTF version 2 is read"));
    }
    let json_len = u32::from_le_bytes([data[12], data[13], data[14], data[15]]) as usize;
    if &data[16..20] != b"JSON" || 20 + json_len > data.len() {
        return Err(Error::new(12, "the first chunk is not the JSON chunk"));
    }
    let text = std::str::from_utf8(&data[20..20 + json_len]).map_err(|_| Error::new(20, "the JSON chunk is not UTF-8"))?;
    let doc = json::parse(text)?;
    let rest = &data[20 + json_len..];
    let bin = if rest.len() >= 8 && &rest[4..8] == b"BIN\0" {
        let len = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        rest.get(8..8 + len).ok_or_else(|| Error::new(20 + json_len, "the binary chunk passes the end of the file"))?
    } else {
        &[][..]
    };
    let file = File { doc, bin };

    let mut model = Model::default();
    if let Some(materials) = file.doc.get("materials").and_then(Value::as_list) {
        for (i, m) in materials.iter().enumerate() {
            model.materials.push(m.get("name").and_then(Value::as_str).map_or(format!("material_{i}"), str::to_string));
            let surface = m.get("pbrMetallicRoughness");
            // One picture holds roughness (green) and the metal share (blue). Without it the
            // metal share is one number, which the format takes as 1 when it is not written.
            let both = file.image(surface.and_then(|s| s.get("metallicRoughnessTexture")));
            let factor: f64 = surface.map_or(0.0, |s| s.get("metallicFactor").and_then(Value::as_f64).unwrap_or(1.0));
            model.images.push(crate::mesh::Images {
                colour: file.image(surface.and_then(|s| s.get("baseColorTexture"))),
                normal: file.image(m.get("normalTexture")),
                metal: if factor > 0.0 { both.clone() } else { None },
                metal_fixed: if both.is_some() { 0 } else { (factor.clamp(0.0, 1.0) * 255.0 + 0.5) as u8 },
                roughness: both,
                name: None,
            });
        }
    }
    let unnamed = model.materials.len();
    let mut used_default = false;

    // Walk the default scene, carrying each node's transform down to its children.
    let scene = file.doc.get("scene").and_then(Value::as_usize).unwrap_or(0);
    let roots: Vec<usize> = file
        .item("scenes", scene)?
        .get("nodes")
        .and_then(Value::as_list)
        .map(|l| l.iter().filter_map(Value::as_usize).collect())
        .unwrap_or_default();
    let node_count = file.doc.get("nodes").and_then(Value::as_list).map_or(0, <[Value]>::len);
    let mut worlds: Vec<Option<Matrix>> = vec![None; node_count];
    let mut parents: Vec<Option<usize>> = vec![None; node_count];
    let mut order = Vec::new();
    let mut todo: Vec<(usize, Option<usize>, Matrix, usize)> = roots.into_iter().map(|n| (n, None, IDENTITY, 0)).collect();
    while let Some((index, above, parent, depth)) = todo.pop() {
        if index >= node_count || depth > MAX_NODE_DEPTH || worlds[index].is_some() {
            return Err(Error::new(0, "the node tree is not a tree"));
        }
        let node = file.item("nodes", index)?;
        let world = multiply(&parent, &node_matrix(node));
        worlds[index] = Some(world);
        parents[index] = above;
        order.push(index);
        if let Some(children) = node.get("children").and_then(Value::as_list) {
            todo.extend(children.iter().filter_map(Value::as_usize).map(|c| (c, Some(index), world, depth + 1)));
        }
    }

    let mut rig: Option<Rig> = None;
    let mut any_colour = false;
    for index in order {
        let node = file.item("nodes", index)?;
        let world = worlds[index].expect("every node in the order was placed");
        let Some(mesh_index) = node.get("mesh").and_then(Value::as_usize) else { continue };
        let primitives = file.item("meshes", mesh_index)?.get("primitives").and_then(Value::as_list).unwrap_or(&[]);
        let skin = node.get("skin").and_then(Value::as_usize);
        for primitive in primitives {
            if primitive.get("mode").and_then(Value::as_usize).unwrap_or(4) != 4 {
                continue;
            }
            let attributes = primitive.get("attributes").ok_or_else(|| Error::new(0, "a primitive has no attributes"))?;
            let Some(position) = attributes.get("POSITION").and_then(Value::as_usize) else { continue };
            let positions = file.accessor(position, 3)?;
            let count = positions.len() / 3;
            let normals = match attributes.get("NORMAL").and_then(Value::as_usize) {
                Some(a) => Some(file.accessor(a, 3)?).filter(|n| n.len() == count * 3),
                None => None,
            };
            let uvs = match attributes.get("TEXCOORD_0").and_then(Value::as_usize) {
                Some(a) => Some(file.accessor(a, 2)?).filter(|u| u.len() == count * 2),
                None => None,
            };
            // Linear red, green, blue and, for four components, alpha.
            let colours = match attributes.get("COLOR_0").and_then(Value::as_usize) {
                Some(a) => {
                    let width = if file.item("accessors", a)?.get("type").and_then(Value::as_str) == Some("VEC3") { 3 } else { 4 };
                    let values = file.accessor(a, width)?;
                    if values.len() != count * width {
                        return Err(Error::new(0, "a primitive's colours do not match its vertices"));
                    }
                    any_colour = true;
                    Some((values, width))
                }
                None => None,
            };
            // Up to two sets of four bone numbers and weights, when the node has a skin.
            let mut bound: Vec<(Vec<f32>, Vec<f32>)> = Vec::new();
            if let Some(skin) = skin {
                for set in 0..2 {
                    let joints = attributes.get(&format!("JOINTS_{set}")).and_then(Value::as_usize);
                    let weights = attributes.get(&format!("WEIGHTS_{set}")).and_then(Value::as_usize);
                    let (Some(j), Some(w)) = (joints, weights) else { break };
                    let (j, w) = (file.accessor(j, 4)?, file.accessor(w, 4)?);
                    if j.len() != count * 4 || w.len() != count * 4 {
                        return Err(Error::new(0, "a primitive's bone weights do not match its vertices"));
                    }
                    bound.push((j, w));
                }
                if !bound.is_empty() {
                    match &rig {
                        None => rig = Some(Rig::read(&file, skin, &worlds, &parents)?),
                        Some(r) if r.skin != skin => return Err(Error::new(0, "more than one skin in a file is not read yet")),
                        Some(_) => {}
                    }
                }
            }
            // A mirroring transform turns triangles inside out; swap two corners to undo it.
            let mirrored = bound.is_empty() && determinant3(&world) < 0.0;
            let first = model.mesh.positions.len() as u32;
            for i in 0..count {
                let mut pairs: Vec<(u16, f32)> = Vec::new();
                let mut place = world;
                if let (Some(rig), false) = (&rig, bound.is_empty()) {
                    // A skinned vertex goes where its bones put it; the node's own transform
                    // does not apply.
                    let mut blend = [0.0f32; 16];
                    let mut total = 0.0f32;
                    for (joints, weights) in &bound {
                        for c in 0..4 {
                            let (joint, weight) = (joints[i * 4 + c] as usize, weights[i * 4 + c]);
                            if weight > 0.0 && weight.is_finite() {
                                let m = rig.matrices.get(joint).ok_or_else(|| Error::new(0, "a vertex names a joint the skin lacks"))?;
                                for (slot, v) in blend.iter_mut().zip(m) {
                                    *slot += v * weight;
                                }
                                total += weight;
                                pairs.push((rig.bone[joint], weight));
                            }
                        }
                    }
                    if total > 0.0 {
                        place = blend.map(|v| v / total);
                    }
                }
                let p = [positions[i * 3], positions[i * 3 + 1], positions[i * 3 + 2]];
                model.mesh.positions.push(turn(point(&place, p)));
                let n = normals.as_ref().map_or([0.0; 3], |n| turn(normal(&place, [n[i * 3], n[i * 3 + 1], n[i * 3 + 2]])));
                model.mesh.normals.push(n);
                model.mesh.uvs.push(uvs.as_ref().map_or([0.0; 2], |u| [u[i * 2], u[i * 2 + 1]]));
                model.mesh.colors.push(colours.as_ref().map_or([255; 4], |(c, width)| {
                    let at = i * width;
                    crate::mesh::colour_from_linear([c[at], c[at + 1], c[at + 2], if *width == 4 { c[at + 3] } else { 1.0 }])
                }));
                // A vertex with no weights rides the first bone.
                let (joints, weights) = crate::encode::weights(&pairs);
                model.mesh.joints.push(joints);
                model.mesh.weights.push(weights);
            }
            let mut indices = match primitive.get("indices").and_then(Value::as_usize) {
                Some(a) => file.indices(a)?,
                None => (0..count as u32).collect(),
            };
            if indices.len() % 3 != 0 || indices.iter().any(|&i| i as usize >= count) {
                return Err(Error::new(0, "a primitive's indices do not make triangles inside its vertices"));
            }
            if mirrored {
                for tri in indices.chunks_exact_mut(3) {
                    tri.swap(1, 2);
                }
            }
            let material = match primitive.get("material").and_then(Value::as_usize).filter(|m| *m < unnamed) {
                Some(m) => m,
                None => {
                    used_default = true;
                    unnamed
                }
            };
            let indices: Vec<u32> = indices.into_iter().map(|i| first + i).collect();
            match model.mesh.parts.iter_mut().find(|p| p.material as usize == material) {
                Some(part) => part.indices.extend(indices),
                None => model.mesh.parts.push(Part { material: material as u16, node: 0, indices }),
            }
        }
    }
    if used_default {
        model.materials.push("default".to_string());
    }
    if model.mesh.positions.is_empty() {
        return Err(Error::new(0, "the file has no triangle meshes in its scene"));
    }
    // Normals or UVs given for only some meshes are worse than none.
    if model.mesh.normals.iter().any(|n| n.iter().all(|v| *v == 0.0)) {
        model.mesh.normals.clear();
    }
    if model.mesh.uvs.iter().all(|uv| *uv == [0.0; 2]) {
        model.mesh.uvs.clear();
    }
    // Meshes without colours of their own are white beside those with them.
    if !any_colour {
        model.mesh.colors.clear();
    }
    model.mesh.parts.retain(|p| !p.indices.is_empty());
    match rig {
        Some(rig) => {
            model.motions = motions(&file, &rig, &worlds, &parents)?;
            model.skeleton = Some(rig.skeleton);
        }
        None => {
            model.mesh.joints.clear();
            model.mesh.weights.clear();
        }
    }
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glb::to_glb;
    use crate::mesh::Mesh;

    fn quad() -> Mesh {
        Mesh {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 2.0, 0.5], [0.0, 2.0, 0.5]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.25, 1.0]],
            parts: vec![
                Part { material: 3, node: 0, indices: vec![0, 1, 2] },
                Part { material: 7, node: 0, indices: vec![0, 2, 3] },
            ],
            ..Mesh::default()
        }
    }

    #[test]
    fn our_own_export_reads_back() {
        let source = quad();
        let png = crate::png::encode(&crate::dds::Image::new(2, 2));
        let mut images = vec![crate::mesh::Images::default(); 8];
        images[3].colour = Some(png.clone());
        images[7].normal = Some(png.clone());
        images[7].roughness = Some(vec![1, 2, 3]);
        let model = parse(&to_glb(&source, None, "quad", &images, &[])).unwrap();
        assert_eq!(model.materials, vec!["slot 3", "slot 7"]);
        assert_eq!(model.images[0], crate::mesh::Images { colour: Some(png.clone()), ..Default::default() });
        // A picture that is not an image file is left out.
        assert_eq!(model.images[1], crate::mesh::Images { normal: Some(png), ..Default::default() });
        // Each material group brings its own copy of the shared vertices.
        assert_eq!(model.mesh.positions.len(), 8);
        assert_eq!(&model.mesh.positions[..4], &source.positions[..]);
        assert_eq!(&model.mesh.uvs[..4], &source.uvs[..]);
        assert_eq!(model.mesh.normals[0], [0.0, 0.0, 1.0]);
        assert_eq!(model.mesh.parts[0].indices, vec![0, 1, 2]);
        assert_eq!(model.mesh.parts[1].indices, vec![4, 6, 7]);
        // No colours in, none out.
        assert!(model.mesh.colors.is_empty());
    }

    #[test]
    fn vertex_colours_read_back_through_our_own_export() {
        let mut source = quad();
        source.colors = vec![[255, 0, 0, 255], [0, 128, 255, 64], [1, 2, 3, 4], [255; 4]];
        let model = parse(&to_glb(&source, None, "quad", &[], &[])).unwrap();
        assert_eq!(model.mesh.colors.len(), model.mesh.positions.len());
        // Stored as linear values and turned back: every byte comes back as it was.
        assert_eq!(&model.mesh.colors[..4], &source.colors[..]);
        // A mesh whose colours are all white exports none, whatever their alpha.
        source.colors = vec![[255, 255, 255, 254]; 4];
        assert!(!String::from_utf8_lossy(&to_glb(&source, None, "quad", &[], &[])).contains("COLOR_0"));
    }

    #[test]
    fn three_component_byte_colours_are_read() {
        // One triangle with normalized unsigned byte colours, three per vertex, padded to 4.
        let mut bin = triangle_bin();
        bin.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0]);
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"COLOR_0":1}}]}],
        "buffers":[{"byteLength":48}],"bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":12,"byteStride":4}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},{"bufferView":1,"componentType":5121,"normalized":true,"count":3,"type":"VEC3"}]}"#;
        let model = parse(&glb(json, &bin)).unwrap();
        assert_eq!(model.mesh.colors, vec![[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]);
    }

    #[test]
    fn our_own_skinned_export_reads_back() {
        let rest = |rotation: [f32; 4], position: [f32; 3]| Transform { rotation, position };
        let skeleton = Skeleton::from_world(&[
            ("root".to_string(), None, rest([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0])),
            ("tip".to_string(), Some(0), rest([0.0, 0.0, 0.70710677, 0.70710677], [0.0, 1.0, 2.0])),
        ])
        .unwrap();
        let mut source = quad();
        source.parts = vec![Part { material: 0, node: 0, indices: vec![0, 1, 2, 0, 2, 3] }];
        source.joints = vec![[1, 0, 0, 0, 0, 0, 0, 0], [0; 8], [1, 0, 0, 0, 0, 0, 0, 0], [0, 1, 0, 0, 0, 0, 0, 0]];
        source.weights = vec![[255, 0, 0, 0, 0, 0, 0, 0], [255, 0, 0, 0, 0, 0, 0, 0], [200, 55, 0, 0, 0, 0, 0, 0], [128, 127, 0, 0, 0, 0, 0, 0]];
        let motion = Motion {
            name: "wave".to_string(),
            fps: 30.0,
            bones: vec![
                BoneKeys { bone: skeleton.bones[0].controller_id, rotations: Vec::new(), positions: vec![(0, [0.0, 0.0, 0.0]), (30, [0.0, 0.5, 0.25])] },
                BoneKeys {
                    bone: skeleton.bones[1].controller_id,
                    rotations: vec![(0, [0.0, 0.0, 0.70710677, 0.70710677]), (15, [0.5, 0.5, 0.5, 0.5]), (45, [0.0, 0.0, 0.70710677, 0.70710677])],
                    positions: Vec::new(),
                },
            ],
        };
        let model = parse(&to_glb(&source, Some(&skeleton), "skinned", &[], std::slice::from_ref(&motion))).unwrap();
        assert_eq!(model.motions.len(), 1);
        assert_eq!((model.motions[0].name.as_str(), model.motions[0].bones.len()), ("wave", 2));
        for (a, b) in model.motions[0].bones.iter().zip(&motion.bones) {
            assert_eq!(a.bone, b.bone);
            assert_eq!(a.positions.len(), b.positions.len());
            for (x, y) in a.positions.iter().zip(&b.positions) {
                assert_eq!(x.0, y.0);
                assert!((0..3).all(|i| (x.1[i] - y.1[i]).abs() < 1e-5), "{:?} against {:?}", x.1, y.1);
            }
            assert_eq!(a.rotations.len(), b.rotations.len());
            for (x, y) in a.rotations.iter().zip(&b.rotations) {
                assert_eq!(x.0, y.0);
                let same_way = (0..4).map(|i| x.1[i] * y.1[i]).sum::<f32>().abs();
                assert!(same_way > 0.9999, "{:?} against {:?}", x.1, y.1);
            }
        }
        let back = model.skeleton.expect("the skin was read");
        assert_eq!(back.bones.len(), 2);
        for (a, b) in back.bones.iter().zip(&skeleton.bones) {
            assert_eq!((&a.name, a.parent, a.controller_id, a.limb_id), (&b.name, b.parent, b.controller_id, b.limb_id));
            let same_way = (0..4).map(|i| a.world.rotation[i] * b.world.rotation[i]).sum::<f32>().abs();
            assert!(same_way > 0.9999, "rotation {:?} against {:?}", a.world.rotation, b.world.rotation);
            for i in 0..3 {
                assert!((a.world.position[i] - b.world.position[i]).abs() < 1e-5);
                assert!((a.local.position[i] - b.local.position[i]).abs() < 1e-5);
            }
        }
        // In the rest pose every vertex stays where it was.
        for (a, b) in model.mesh.positions.iter().zip(&source.positions) {
            for i in 0..3 {
                assert!((a[i] - b[i]).abs() < 1e-5, "{a:?} against {b:?}");
            }
        }
        assert_eq!(model.mesh.joints, source.joints);
        assert_eq!(model.mesh.weights, source.weights);
        // Without a skin there are no bone numbers.
        assert!(parse(&to_glb(&quad(), None, "quad", &[], &[])).unwrap().mesh.joints.is_empty());
    }

    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut json = json.to_string();
        while json.len() % 4 != 0 {
            json.push(' ');
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(json.as_bytes());
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(bin);
        out
    }

    fn triangle_bin() -> Vec<u8> {
        [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    const TRIANGLE: &str = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"translation":[0,5,0],"scale":[SCALE]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":COUNT,"type":"VEC3"}]}"#;

    #[test]
    fn node_transforms_are_applied() {
        let text = TRIANGLE.replace("SCALE", "2,2,2").replace("COUNT", "3");
        let model = parse(&glb(&text, &triangle_bin())).unwrap();
        // glTF (2, 5, 0) is 5 up along Y; here that is 5 up along Z.
        assert_eq!(model.mesh.positions[1], [2.0, 0.0, 5.0]);
        assert_eq!(model.mesh.positions[2], [0.0, 0.0, 7.0]);
        assert_eq!(model.materials, vec!["default"]);
        assert_eq!(model.mesh.parts[0].indices, vec![0, 1, 2]);
        assert!(model.mesh.normals.is_empty() && model.mesh.uvs.is_empty());
    }

    #[test]
    fn normals_turn_with_their_node_and_lean_away_from_a_stretch() {
        // A quarter turn about Z: X goes to Y.
        let quarter: Matrix = [0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        assert_eq!(point(&quarter, [1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]);
        let n = normal(&quarter, [1.0, 0.0, 0.0]);
        assert!((n[0]).abs() < 1e-6 && (n[1] - 1.0).abs() < 1e-6, "{n:?}");
        // Twice as wide along X: a surface facing (1, 1, 0) now faces (1, 2, 0).
        let wide: Matrix = [2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let n = normal(&wide, [0.70710677, 0.70710677, 0.0]);
        assert!((n[1] / n[0] - 2.0).abs() < 1e-5, "{n:?}");
    }

    #[test]
    fn a_mirroring_node_keeps_triangles_facing_out() {
        let text = TRIANGLE.replace("SCALE", "-1,1,1").replace("COUNT", "3");
        let model = parse(&glb(&text, &triangle_bin())).unwrap();
        assert_eq!(model.mesh.parts[0].indices, vec![0, 2, 1]);
    }

    #[test]
    fn data_past_the_file_is_refused() {
        let text = TRIANGLE.replace("SCALE", "1,1,1").replace("COUNT", "4");
        assert!(parse(&glb(&text, &triangle_bin())).is_err());
        assert!(parse(b"glTFxxxxxxxxxxxxxxxxxxxx").is_err());
        assert!(parse(b"nope").is_err());
    }

    #[test]
    fn a_node_that_is_its_own_child_is_refused() {
        let text = TRIANGLE.replace("SCALE", "1,1,1").replace("COUNT", "3").replace("\"mesh\":0,", "\"mesh\":0,\"children\":[0],");
        assert!(parse(&glb(&text, &triangle_bin())).is_err());
    }
}
