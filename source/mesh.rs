//! A geometry chunk decoded into real values: positions in metres, UVs, normals, triangles.
//!
//! Axes are the files' own: Z up.

use crate::bytes::{Error, Result};
use crate::geometry::{Geometry, Stream};
use crate::names::stream;

/// The triangles of one submesh, as indices into the mesh's vertices.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub material: u16,
    pub node: u16,
    pub indices: Vec<u32>,
}

/// The pictures one material uses, each as the bytes of an image file (PNG or JPEG).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Images {
    pub colour: Option<Vec<u8>>,
    /// Tangent-space normals drawn as colours.
    pub normal: Option<Vec<u8>>,
    /// Roughness in the green channel, as glTF stores it.
    pub roughness: Option<Vec<u8>>,
    /// How much of the surface is bare metal, in the blue channel, as glTF stores it.
    pub metal: Option<Vec<u8>>,
    /// The metal share out of 255 when there is no metal picture.
    pub metal_fixed: u8,
    /// The material's own name, when the source gives one.
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Red, green, blue, alpha: the colour channels sRGB-encoded, as painted vertex colours
    /// are kept, and alpha as it is. Empty when the mesh has no vertex colours.
    pub colors: Vec<[u8; 4]>,
    pub normals: Vec<[f32; 3]>,
    /// Tangent direction, and +1 or -1 for the bitangent's side.
    pub tangents: Vec<[f32; 4]>,
    /// The third direction of each vertex's frame, as stored or worked out from the other two.
    pub bitangents: Vec<[f32; 3]>,
    /// Up to 8 bones per vertex. Empty when the mesh is not skinned.
    pub joints: Vec<[u16; 8]>,
    /// Weights out of 255, matching `joints`.
    pub weights: Vec<[u8; 8]>,
    pub parts: Vec<Part>,
}

/// A linear colour (red, green, blue, alpha, each 0 to 1) as a vertex colour of `Mesh::colors`.
pub fn colour_from_linear(c: [f32; 4]) -> [u8; 4] {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let srgb = |v: f32| byte(crate::shade::linear_to_srgb(v));
    [srgb(c[0]), srgb(c[1]), srgb(c[2]), byte(c[3])]
}

/// A vertex colour of `Mesh::colors` as a linear colour, the inverse of `colour_from_linear`.
pub fn colour_to_linear(c: [u8; 4]) -> [f32; 4] {
    let table = crate::shade::srgb_to_linear();
    [table[c[0] as usize], table[c[1] as usize], table[c[2] as usize], c[3] as f32 / 255.0]
}

/// A 16-bit float as a 32-bit one.
pub fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = (h >> 10) & 0x1F;
    let frac = (h & 0x3FF) as f32;
    let value = match exp {
        0 => frac * 2f32.powi(-24),
        31 => {
            if frac == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + frac / 1024.0) * 2f32.powi(e as i32 - 15),
    };
    sign * value
}

fn snorm(v: u16) -> f32 {
    v as i16 as f32 / 32767.0
}

/// A quantized position scaled by its box. An axis whose half extent is under one metre is
/// stored unscaled, so the half extent never goes below 1.
pub fn dequantize(raw: [u16; 3], min: [f32; 3], max: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0; 3];
    for i in 0..3 {
        let half = ((max[i] - min[i]) / 2.0).max(1.0);
        out[i] = snorm(raw[i]) * half + (max[i] + min[i]) / 2.0;
    }
    out
}

fn normalize(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-8 { [v[0] / len, v[1] / len, v[2] / len] } else { fallback }
}

/// Normal and tangent from a tangent-frame quaternion stored as four signed 16-bit values.
pub fn decode_tangent_frame(raw: [u16; 4]) -> ([f32; 3], [f32; 4]) {
    let (x, y, z, w) = (snorm(raw[0]), snorm(raw[1]), snorm(raw[2]), snorm(raw[3]));
    let side = if w < 0.0 { -1.0 } else { 1.0 };
    // Stored values are cut towards zero, which leaves the quaternion a little short; the
    // formulas below want it at unit length.
    let length = (x * x + y * y + z * z + w * w).sqrt();
    let (x, y, z, w) = if length > 1e-6 { (x / length, y / length, z / length, w / length) } else { (0.0, 0.0, 0.0, 1.0) };
    let n = [2.0 * (x * z + w * y) * side, 2.0 * (y * z - w * x) * side, (1.0 - 2.0 * (x * x + y * y)) * side];
    let t = [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)];
    let t = normalize(t, [1.0, 0.0, 0.0]);
    (normalize(n, [0.0, 0.0, 1.0]), [t[0], t[1], t[2], side])
}

/// A unit vector packed in 32 bits: 15 bits of X, 15 bits of Y, one bit for the sign of Z.
pub fn decode_packed_vector(v: u32) -> [f32; 3] {
    let x = ((v & 0x7FFF) as i32 - 0x3FFF) as f32 / 16383.0;
    let y = (((v >> 15) & 0x7FFF) as i32 - 0x3FFF) as f32 / 16383.0;
    let z = (1.0 - x * x - y * y).max(0.0).sqrt();
    normalize([x, y, if (v >> 30) & 1 != 0 { -z } else { z }], [0.0, 0.0, 1.0])
}

/// Normal and tangent from two packed unit vectors: the tangent, whose top bit gives the
/// bitangent's side, then the bitangent. The normal is their cross product on that side.
pub fn decode_packed_frame(tangent: u32, bitangent: u32) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let t = decode_packed_vector(tangent);
    let b = decode_packed_vector(bitangent);
    let side = if tangent & 0x8000_0000 != 0 { -1.0 } else { 1.0 };
    let n = [(t[1] * b[2] - t[2] * b[1]) * side, (t[2] * b[0] - t[0] * b[2]) * side, (t[0] * b[1] - t[1] * b[0]) * side];
    (normalize(n, [0.0, 0.0, 1.0]), [t[0], t[1], t[2], side], b)
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn elements(s: &Stream) -> std::slice::ChunksExact<'_, u8> {
    s.data.chunks_exact(s.element_size.max(1) as usize)
}

impl Mesh {
    pub fn decode(g: &Geometry) -> Result<Self> {
        let mut mesh = Mesh::default();
        let verts = g
            .stream(stream::VERTS_UVS)
            .or_else(|| g.stream(stream::VERTS_UVS_2))
            .ok_or_else(|| Error::new(0, "no vertex stream"))?;
        for e in elements(verts) {
            let (position, rest) = match verts.element_size {
                16 => (dequantize([u16_at(e, 0), u16_at(e, 2), u16_at(e, 4)], g.scale_min, g.scale_max), 8),
                20 => ([f32_at(e, 0), f32_at(e, 4), f32_at(e, 8)], 12),
                other => return Err(Error::new(0, format!("vertex element size {other} is not 16 or 20"))),
            };
            mesh.positions.push(position);
            // Stored blue, green, red, alpha.
            mesh.colors.push([e[rest + 2], e[rest + 1], e[rest], e[rest + 3]]);
            mesh.uvs.push([half_to_f32(u16_at(e, rest + 4)), half_to_f32(u16_at(e, rest + 6))]);
        }

        // Skinned meshes store a quaternion per vertex; static meshes store two packed vectors.
        if let Some(s) = g.stream(stream::QTANGENTS).filter(|s| s.element_size == 8) {
            for e in elements(s) {
                let first = u32::from_le_bytes([e[0], e[1], e[2], e[3]]);
                let second = u32::from_le_bytes([e[4], e[5], e[6], e[7]]);
                let (n, t, b) = decode_packed_frame(first, second);
                mesh.normals.push(n);
                mesh.tangents.push(t);
                mesh.bitangents.push(b);
            }
        } else if let Some(s) = g.stream(stream::TANGENTS).filter(|s| s.element_size == 8) {
            for e in elements(s) {
                let (n, t) = decode_tangent_frame([u16_at(e, 0), u16_at(e, 2), u16_at(e, 4), u16_at(e, 6)]);
                mesh.normals.push(n);
                mesh.tangents.push(t);
                mesh.bitangents.push([
                    (n[1] * t[2] - n[2] * t[1]) * t[3],
                    (n[2] * t[0] - n[0] * t[2]) * t[3],
                    (n[0] * t[1] - n[1] * t[0]) * t[3],
                ]);
            }
        }
        // A separate normal stream, when present, is the better normal.
        if let Some(s) = g.stream(stream::NORMALS).filter(|s| s.element_size == 4) {
            mesh.normals = elements(s)
                .map(|e| decode_packed_vector(u32::from_le_bytes([e[0], e[1], e[2], e[3]])))
                .collect();
        }

        if let Some(s) = g.stream(stream::BONE_MAP_32).filter(|s| s.element_size == 24) {
            for e in elements(s) {
                let mut j = [0u16; 8];
                let mut w = [0u8; 8];
                for i in 0..8 {
                    j[i] = u16_at(e, 2 * i);
                    w[i] = e[16 + i];
                }
                mesh.joints.push(j);
                mesh.weights.push(w);
            }
        } else if let Some(s) = g.stream(stream::BONE_MAP).filter(|s| s.element_size == 12) {
            for e in elements(s) {
                let mut j = [0u16; 8];
                let mut w = [0u8; 8];
                for i in 0..4 {
                    j[i] = u16_at(e, 2 * i);
                    w[i] = e[8 + i];
                }
                mesh.joints.push(j);
                mesh.weights.push(w);
            }
        }

        let indices = g.indices().ok_or_else(|| Error::new(0, "no usable index stream"))?;
        for s in &g.submeshes {
            let end = s.first_index as usize + s.index_count as usize;
            let range = indices
                .get(s.first_index as usize..end)
                .ok_or_else(|| Error::new(0, "submesh passes the index stream"))?;
            let absolute: Vec<u32> = range.iter().map(|&i| i + s.page_base).collect();
            if absolute.iter().any(|&i| i as usize >= mesh.positions.len()) {
                return Err(Error::new(0, "an index passes the vertices"));
            }
            mesh.parts.push(Part { material: s.material, node: s.node, indices: absolute });
        }
        Ok(mesh)
    }

    /// Move each submesh's vertices from its node's space into the model's, using the node
    /// tree's node-to-world matrices (3 rows of 4). Parts on a node the tree lacks stay put.
    pub fn bake_nodes(&mut self, node_to_world: &[[f32; 12]]) {
        let mut done = vec![false; self.positions.len()];
        for part in &self.parts {
            let Some(m) = node_to_world.get(part.node as usize) else { continue };
            for &i in &part.indices {
                let i = i as usize;
                if std::mem::replace(&mut done[i], true) {
                    continue;
                }
                let p = self.positions[i];
                self.positions[i] = [
                    m[0] * p[0] + m[1] * p[1] + m[2] * p[2] + m[3],
                    m[4] * p[0] + m[5] * p[1] + m[6] * p[2] + m[7],
                    m[8] * p[0] + m[9] * p[1] + m[10] * p[2] + m[11],
                ];
                if let Some(n) = self.normals.get_mut(i) {
                    let v = *n;
                    *n = normalize(
                        [
                            m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
                            m[4] * v[0] + m[5] * v[1] + m[6] * v[2],
                            m[8] * v[0] + m[9] * v[1] + m[10] * v[2],
                        ],
                        v,
                    );
                }
            }
        }
    }

    /// The smallest and largest position on each axis.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let first = *self.positions.first()?;
        let mut min = first;
        let mut max = first;
        for p in &self.positions {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        Some((min, max))
    }

    /// The share of triangle corners whose vertex normal points to the same side as the
    /// triangle's face. `None` without normals or triangles with area.
    pub fn normal_agreement(&self) -> Option<f32> {
        if self.normals.len() != self.positions.len() {
            return None;
        }
        let (mut agree, mut total) = (0u64, 0u64);
        for part in &self.parts {
            for tri in part.indices.chunks_exact(3) {
                let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
                let (p, q, r) = (self.positions[a], self.positions[b], self.positions[c]);
                let u = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
                let v = [r[0] - p[0], r[1] - p[1], r[2] - p[2]];
                let face = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                if face.iter().all(|x| x.abs() < 1e-12) {
                    continue;
                }
                for i in [a, b, c] {
                    let n = self.normals[i];
                    total += 1;
                    if n[0] * face[0] + n[1] * face[1] + n[2] * face[2] > 0.0 {
                        agree += 1;
                    }
                }
            }
        }
        (total > 0).then(|| agree as f32 / total as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_decode() {
        assert_eq!(half_to_f32(0x3C00), 1.0);
        assert_eq!(half_to_f32(0xBC00), -1.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
        assert_eq!(half_to_f32(0x0000), 0.0);
        assert_eq!(half_to_f32(0x0001), 2f32.powi(-24));
        assert_eq!(half_to_f32(0x7C00), f32::INFINITY);
        assert!(half_to_f32(0x7E00).is_nan());
    }

    #[test]
    fn large_box_scales_positions() {
        let (min, max) = ([0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
        assert_eq!(dequantize([0, 0, 0], min, max), [5.0, 10.0, 15.0]);
        assert_eq!(dequantize([32767, 32767, 32767], min, max), max);
        assert_eq!(dequantize([0x8001, 0x8001, 0x8001], min, max), min);
    }

    #[test]
    fn small_box_leaves_positions_unscaled() {
        let p = dequantize([16384, 0, 0], [-0.25, 0.0, 0.0], [0.25, 0.0, 0.0]);
        assert!((p[0] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn identity_frame_points_up() {
        let (n, t) = decode_tangent_frame([0, 0, 0, 0x7FFF]);
        assert_eq!(n, [0.0, 0.0, 1.0]);
        assert_eq!(t, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn packed_vector_sign_bit_flips_z() {
        let up = 0x3FFF | (0x3FFF << 15);
        assert_eq!(decode_packed_vector(up), [0.0, 0.0, 1.0]);
        assert_eq!(decode_packed_vector(up | (1 << 30)), [0.0, 0.0, -1.0]);
    }

    #[test]
    fn packed_frame_crosses_tangent_and_bitangent() {
        let x = 0x7FFE | (0x3FFF << 15);
        let y = 0x3FFF | (0x7FFE << 15);
        let (n, t, b) = decode_packed_frame(x, y);
        assert_eq!(n, [0.0, 0.0, 1.0]);
        assert_eq!(t, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(b, [0.0, 1.0, 0.0]);
        let (n, t, _) = decode_packed_frame(x | 0x8000_0000, y);
        assert_eq!(n, [0.0, 0.0, -1.0]);
        assert_eq!(t[3], -1.0);
    }

    fn triangle() -> Mesh {
        Mesh {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            parts: vec![Part { material: 0, node: 0, indices: vec![0, 1, 2] }],
            ..Mesh::default()
        }
    }

    #[test]
    fn normals_on_the_face_side_agree() {
        assert_eq!(triangle().normal_agreement(), Some(1.0));
        let mut flipped = triangle();
        flipped.parts[0].indices = vec![0, 2, 1];
        assert_eq!(flipped.normal_agreement(), Some(0.0));
    }

    #[test]
    fn baking_moves_a_part_by_its_node() {
        let mut mesh = triangle();
        mesh.parts[0].node = 1;
        let identity = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let mut lifted = identity;
        lifted[11] = 5.0;
        mesh.bake_nodes(&[identity, lifted]);
        assert_eq!(mesh.positions[1], [1.0, 0.0, 5.0]);
        assert_eq!(mesh.normals[1], [0.0, 0.0, 1.0]);
    }

    #[test]
    fn bounds_cover_every_position() {
        assert_eq!(triangle().bounds(), Some(([0.0, 0.0, 0.0], [1.0, 1.0, 0.0])));
        assert_eq!(Mesh::default().bounds(), None);
    }
}
