//! Turning real values back into the files' packed forms: the inverse of `mesh`'s decoders.

use crate::mesh::Mesh;

/// A 32-bit float as a 16-bit one, rounded to the nearest, ties to even.
pub fn f32_to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let frac = bits & 0x007F_FFFF;
    if exp == 0xFF {
        return sign | 0x7C00 | if frac != 0 { 0x0200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7C00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        // Too small for a normal half: shift the full mantissa down.
        let mantissa = frac | 0x0080_0000;
        let shift = (14 - e) as u32;
        let half = mantissa >> shift;
        let rest = mantissa & ((1 << shift) - 1);
        let mid = 1 << (shift - 1);
        let up = rest > mid || (rest == mid && half & 1 == 1);
        return sign | (half as u16 + up as u16);
    }
    let half = ((e as u32) << 10) | (frac >> 13);
    let rest = frac & 0x1FFF;
    let up = rest > 0x1000 || (rest == 0x1000 && half & 1 == 1);
    // A carry out of the mantissa moves into the exponent, which is what is wanted.
    sign | (half as u16 + up as u16)
}

fn to_snorm(v: f32) -> u16 {
    (v * 32767.0).round().clamp(-32767.0, 32767.0) as i16 as u16
}

/// The inverse of `mesh::dequantize`.
pub fn quantize(p: [f32; 3], min: [f32; 3], max: [f32; 3]) -> [u16; 3] {
    let mut out = [0u16; 3];
    for i in 0..3 {
        let half = ((max[i] - min[i]) / 2.0).max(1.0);
        out[i] = to_snorm((p[i] - (max[i] + min[i]) / 2.0) / half);
    }
    out
}

/// The inverse of `mesh::decode_packed_vector`. The top two bits are left clear.
pub fn pack_vector(v: [f32; 3]) -> u32 {
    let part = |c: f32| ((c * 16383.0).round().clamp(-16383.0, 16384.0) as i32 + 0x3FFF) as u32;
    part(v[0]) | (part(v[1]) << 15) | if v[2] < 0.0 { 1 << 30 } else { 0 }
}

/// The inverse of `mesh::decode_packed_frame`: the tangent, then the bitangent, each with the
/// side in its top bit, as shipped files store it.
pub fn pack_frame(tangent: [f32; 4], bitangent: [f32; 3]) -> (u32, u32) {
    let side = if tangent[3] < 0.0 { 0x8000_0000 } else { 0 };
    (pack_vector([tangent[0], tangent[1], tangent[2]]) | side, pack_vector(bitangent) | side)
}

/// The vertex stream: position, colour and UV per vertex, 16 bytes quantized or 20 bytes float.
pub fn vertices(mesh: &Mesh, min: [f32; 3], max: [f32; 3], quantized: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(mesh.positions.len() * 20);
    for (i, p) in mesh.positions.iter().enumerate() {
        if quantized {
            for v in quantize(*p, min, max) {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&32767u16.to_le_bytes());
        } else {
            for v in p {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        let c = mesh.colors.get(i).copied().unwrap_or([255; 4]);
        out.extend_from_slice(&[c[2], c[1], c[0], c[3]]);
        let uv = mesh.uvs.get(i).copied().unwrap_or([0.0; 2]);
        out.extend_from_slice(&f32_to_half(uv[0]).to_le_bytes());
        out.extend_from_slice(&f32_to_half(uv[1]).to_le_bytes());
    }
    out
}

/// The tangent stream of a static mesh: two packed vectors per vertex.
pub fn packed_frames(mesh: &Mesh) -> Vec<u8> {
    let mut out = Vec::with_capacity(mesh.tangents.len() * 8);
    for (t, b) in mesh.tangents.iter().zip(&mesh.bitangents) {
        let (first, second) = pack_frame(*t, *b);
        out.extend_from_slice(&first.to_le_bytes());
        out.extend_from_slice(&second.to_le_bytes());
    }
    out
}

/// The inverse of `mesh::decode_tangent_frame`: the rotation whose X axis is the tangent
/// and whose Z axis is the normal on the frame's side, as four signed 16-bit values. The
/// sign of the last value carries the side, so it is never stored as zero on the far side.
pub fn tangent_frame(normal: [f32; 3], tangent: [f32; 4]) -> [u16; 4] {
    let side = if tangent[3] < 0.0 { -1.0f32 } else { 1.0 };
    let z = [normal[0] * side, normal[1] * side, normal[2] * side];
    // Square the tangent up against the normal, then complete the frame.
    let along = tangent[0] * z[0] + tangent[1] * z[1] + tangent[2] * z[2];
    let mut x = [tangent[0] - z[0] * along, tangent[1] - z[1] * along, tangent[2] - z[2] * along];
    let length = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
    if length > 1e-6 {
        x = x.map(|v| v / length);
    } else {
        let spare = if z[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let c = [spare[1] * z[2] - spare[2] * z[1], spare[2] * z[0] - spare[0] * z[2], spare[0] * z[1] - spare[1] * z[0]];
        let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt().max(1e-12);
        x = c.map(|v| v / l);
    }
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    // The rotation matrix has columns x, y, z; take the quaternion by its largest part.
    let (m00, m11, m22) = (x[0], y[1], z[2]);
    let trace = m00 + m11 + m22;
    let mut q = if trace > 0.0 {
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
    if (q[3] < 0.0) != (side < 0.0) {
        q = q.map(|v| -v);
    }
    // Shipped frames are cut towards zero, not rounded: 93% of one mesh's quaternions come
    // back the same that way, against 28% with rounding.
    let mut out = q.map(|v| (v * 32767.0).clamp(-32767.0, 32767.0) as i16 as u16);
    if side < 0.0 && out[3] as i16 >= 0 {
        out[3] = (-1i16) as u16;
    } else if side > 0.0 && (out[3] as i16) < 0 {
        out[3] = 0;
    }
    out
}

/// The tangent stream of a skinned mesh: one frame quaternion per vertex.
pub fn quaternion_frames(mesh: &Mesh) -> Vec<u8> {
    let mut out = Vec::with_capacity(mesh.tangents.len() * 8);
    for (n, t) in mesh.normals.iter().zip(&mesh.tangents) {
        for v in tangent_frame(*n, *t) {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

/// The normal stream: one packed unit vector per vertex.
pub fn packed_normals(mesh: &Mesh) -> Vec<u8> {
    mesh.normals.iter().flat_map(|n| pack_vector(*n).to_le_bytes()).collect()
}

/// The bone stream: bone numbers as 16-bit values, then weights as bytes, four of each per
/// vertex or eight when `wide`.
pub fn bone_map(mesh: &Mesh, wide: bool) -> Vec<u8> {
    let width = if wide { 8 } else { 4 };
    let mut out = Vec::with_capacity(mesh.joints.len() * width * 3);
    for (j, w) in mesh.joints.iter().zip(&mesh.weights) {
        for v in &j[..width] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&w[..width]);
    }
    out
}

/// Bone weights as bytes that sum to 255, heaviest first, with bone 0 wherever the weight
/// is 0. `influences` are (bone, weight) pairs of any scale; at most eight are kept.
pub fn weights(influences: &[(u16, f32)]) -> ([u16; 8], [u8; 8]) {
    let mut list: Vec<(u16, f32)> = influences.iter().copied().filter(|(_, w)| *w > 0.0 && w.is_finite()).collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    list.truncate(8);
    let total: f32 = list.iter().map(|(_, w)| w).sum();
    let mut joints = [0u16; 8];
    let mut bytes = [0u8; 8];
    if list.is_empty() || total <= 0.0 {
        bytes[0] = 255;
        return (joints, bytes);
    }
    let mut left = 255i32;
    for (i, (_, w)) in list.iter().enumerate() {
        let v = ((w / total * 255.0).round() as i32).clamp(0, left);
        bytes[i] = v as u8;
        left -= v;
    }
    // What rounding left over goes to the heaviest bone.
    bytes[0] = (bytes[0] as i32 + left) as u8;
    for (i, (bone, _)) in list.iter().enumerate() {
        if bytes[i] != 0 {
            joints[i] = *bone;
        }
    }
    (joints, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{decode_packed_vector, dequantize, half_to_f32};

    #[test]
    fn tangent_frames_survive_a_round_trip() {
        use crate::mesh::decode_tangent_frame;
        let cases: [([f32; 3], [f32; 4]); 6] = [
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0, -1.0]),
            ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0, 1.0]),
            ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0, -1.0]),
            ([0.6, 0.0, 0.8], [0.8, 0.0, -0.6, 1.0]),
            ([0.0, -1.0, 0.0], [-1.0, 0.0, 0.0, -1.0]),
        ];
        for (n, t) in cases {
            let raw = tangent_frame(n, t);
            let (bn, bt) = decode_tangent_frame(raw);
            for k in 0..3 {
                assert!((bn[k] - n[k]).abs() < 1e-3, "normal {n:?} came back {bn:?}");
                assert!((bt[k] - t[k]).abs() < 1e-3, "tangent {t:?} came back {bt:?}");
            }
            assert_eq!(bt[3], t[3], "side of {n:?} {t:?}");
        }
    }

    #[test]
    fn weights_sum_to_255_heaviest_first() {
        let (j, w) = weights(&[(7, 0.2), (3, 0.5), (9, 0.3), (4, 0.0)]);
        assert_eq!(&j[..4], &[3, 9, 7, 0]);
        assert_eq!(w.iter().map(|&v| v as u32).sum::<u32>(), 255);
        assert!(w[0] >= w[1] && w[1] >= w[2] && w[3] == 0);
        assert_eq!(weights(&[]), ([0; 8], [255, 0, 0, 0, 0, 0, 0, 0]));
        let (j, w) = weights(&[(5, 1.0), (6, 0.0001)]);
        assert_eq!((j[0], j[1], w[0], w[1]), (5, 0, 255, 0));
        let thirds = weights(&[(1, 1.0), (2, 1.0), (3, 1.0)]).1;
        assert_eq!(&thirds[..3], &[85, 85, 85]);
    }

    #[test]
    fn every_half_survives_a_round_trip() {
        for h in 0..=u16::MAX {
            let f = half_to_f32(h);
            if f.is_nan() {
                assert_eq!(f32_to_half(f) & 0x7C00, 0x7C00);
            } else {
                assert_eq!(f32_to_half(f), h, "half 0x{h:04X} = {f}");
            }
        }
    }

    #[test]
    fn halves_round_to_nearest_even() {
        assert_eq!(f32_to_half(1.0 + 1.0 / 2048.0), 0x3C00);
        assert_eq!(f32_to_half(1.0 + 3.0 / 2048.0), 0x3C02);
        assert_eq!(f32_to_half(1.0e10), 0x7C00);
        assert_eq!(f32_to_half(-1.0e-10), 0x8000);
    }

    #[test]
    fn every_quantized_step_survives_a_round_trip() {
        for (min, max) in [([-0.3, -5.0, 0.0], [0.4, 9.0, 1.9]), ([-10.0, 0.0, 2.0], [30.0, 0.5, 2.25])] {
            for raw in (-32767i32..=32767).step_by(7) {
                let r = raw as i16 as u16;
                assert_eq!(quantize(dequantize([r, r, r], min, max), min, max), [r, r, r]);
            }
        }
    }

    #[test]
    fn packed_vectors_survive_a_round_trip() {
        for v in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.6, -0.8, 0.0], [0.48, 0.6, -0.64]] {
            let back = decode_packed_vector(pack_vector(v));
            for i in 0..3 {
                // A vector lying in the XY plane gets its small Z from a square root, so allow more there.
                assert!((back[i] - v[i]).abs() < 6e-3, "{v:?} came back as {back:?}");
            }
        }
    }
}
