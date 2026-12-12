//! Writing a decoded mesh as a binary glTF 2.0 file, for viewing.
//!
//! The files are Z up; glTF is Y up. Every position, direction and rotation is turned on the
//! way out: (x, y, z) becomes (x, z, -y).

use std::fmt::Write as _;

use crate::mesh::{Images, Mesh};
use crate::skeleton::Skeleton;

fn finite(v: f32) -> f32 {
    // Adding zero turns a negative zero into a plain one.
    if v.is_finite() { v + 0.0 } else { 0.0 }
}

fn turn(v: [f32; 3]) -> [f32; 3] {
    [finite(v[0]), finite(v[2]), finite(0.0 - v[1])]
}

/// A rotation (x, y, z, w) in the turned axes.
fn turn_rotation(q: [f32; 4]) -> [f32; 4] {
    [q[0], q[2], -q[1], q[3]]
}

fn conjugate(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn multiply(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let p = multiply(multiply(q, [v[0], v[1], v[2], 0.0]), conjugate(q));
    [p[0], p[1], p[2]]
}

fn unit(q: [f32; 4]) -> [f32; 4] {
    let len = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if len > 1e-8 && len.is_finite() { q.map(|v| v / len) } else { [0.0, 0.0, 0.0, 1.0] }
}

/// The column-major matrix of a rotation and a position.
fn matrix(q: [f32; 4], t: [f32; 3]) -> [f32; 16] {
    let x = rotate(q, [1.0, 0.0, 0.0]);
    let y = rotate(q, [0.0, 1.0, 0.0]);
    let z = rotate(q, [0.0, 0.0, 1.0]);
    [x[0], x[1], x[2], 0.0, y[0], y[1], y[2], 0.0, z[0], z[1], z[2], 0.0, t[0], t[1], t[2], 1.0]
}

struct Builder {
    bin: Vec<u8>,
    views: Vec<String>,
    accessors: Vec<String>,
}

impl Builder {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        self.bin.extend_from_slice(bytes);
        let target = target.map_or(String::new(), |t| format!(",\"target\":{t}"));
        self.views.push(format!("{{\"buffer\":0,\"byteOffset\":{offset},\"byteLength\":{}{target}}}", bytes.len()));
        self.views.len() - 1
    }

    fn floats(&mut self, values: &[f32], kind: &str, width: usize, bounds: bool) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|v| finite(*v).to_le_bytes()).collect();
        let view = self.view(&bytes, (width <= 4).then_some(34962));
        let mut extra = String::new();
        if bounds {
            let mut min = vec![f32::INFINITY; width];
            let mut max = vec![f32::NEG_INFINITY; width];
            for row in values.chunks_exact(width) {
                for i in 0..width {
                    min[i] = min[i].min(finite(row[i]));
                    max[i] = max[i].max(finite(row[i]));
                }
            }
            let _ = write!(extra, ",\"min\":{min:?},\"max\":{max:?}");
        }
        self.accessors.push(format!(
            "{{\"bufferView\":{view},\"componentType\":5126,\"count\":{},\"type\":\"{kind}\"{extra}}}",
            values.len() / width
        ));
        self.accessors.len() - 1
    }

    /// Floats that are not vertex data: animation times and values.
    fn plain(&mut self, values: &[f32], kind: &str, width: usize, bounds: bool) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|v| finite(*v).to_le_bytes()).collect();
        let view = self.view(&bytes, None);
        let mut extra = String::new();
        if bounds {
            let min = values.iter().copied().map(finite).fold(f32::INFINITY, f32::min);
            let max = values.iter().copied().map(finite).fold(f32::NEG_INFINITY, f32::max);
            let _ = write!(extra, ",\"min\":[{min:?}],\"max\":[{max:?}]");
        }
        self.accessors.push(format!(
            "{{\"bufferView\":{view},\"componentType\":5126,\"count\":{},\"type\":\"{kind}\"{extra}}}",
            values.len() / width
        ));
        self.accessors.len() - 1
    }

    fn indices(&mut self, values: &[u32]) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(34963));
        self.accessors
            .push(format!("{{\"bufferView\":{view},\"componentType\":5125,\"count\":{},\"type\":\"SCALAR\"}}", values.len()));
        self.accessors.len() - 1
    }

    fn joints(&mut self, values: &[u16]) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(34962));
        self.accessors
            .push(format!("{{\"bufferView\":{view},\"componentType\":5123,\"count\":{},\"type\":\"VEC4\"}}", values.len() / 4));
        self.accessors.len() - 1
    }
}

fn json_text(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub use crate::anim::Motion;

/// Write `mesh` as a GLB. With a skeleton and bone weights, the result is skinned and the
/// bones become nodes; a weight naming a bone the skeleton lacks drops the skin. Motions
/// move the bones they name and are left out when there is no skin.
pub fn to_glb(mesh: &Mesh, skeleton: Option<&Skeleton>, name: &str, images: &[Images], motions: &[Motion]) -> Vec<u8> {
    let mut b = Builder { bin: Vec::new(), views: Vec::new(), accessors: Vec::new() };
    let count = mesh.positions.len();

    let positions: Vec<f32> = mesh.positions.iter().flat_map(|p| turn(*p)).collect();
    let mut attributes = format!("\"POSITION\":{}", b.floats(&positions, "VEC3", 3, true));
    if mesh.normals.len() == count && count > 0 {
        let normals: Vec<f32> = mesh.normals.iter().flat_map(|n| turn(*n)).collect();
        let _ = write!(attributes, ",\"NORMAL\":{}", b.floats(&normals, "VEC3", 3, false));
    }
    if mesh.uvs.len() == count && count > 0 {
        let uvs: Vec<f32> = mesh.uvs.iter().flatten().copied().collect();
        let _ = write!(attributes, ",\"TEXCOORD_0\":{}", b.floats(&uvs, "VEC2", 2, false));
    }
    // Stored meshes carry a colour on every vertex, white when it means nothing, with an
    // alpha that numbers the sub-material (see `build::material_alpha`). Colours are written
    // only when one is not white, as linear values the way glTF holds them.
    if mesh.colors.len() == count && mesh.colors.iter().any(|c| c[..3] != [255; 3]) {
        let colours: Vec<f32> = mesh.colors.iter().flat_map(|c| crate::mesh::colour_to_linear(*c)).collect();
        let _ = write!(attributes, ",\"COLOR_0\":{}", b.floats(&colours, "VEC4", 4, false));
    }

    let bones = skeleton.map_or(0, |s| s.bones.len());
    let skinned = bones > 0
        && mesh.joints.len() == count
        && mesh.weights.len() == count
        && mesh.joints.iter().zip(&mesh.weights).all(|(j, w)| (0..8).all(|i| w[i] == 0 || (j[i] as usize) < bones));
    if skinned {
        let sets = if mesh.weights.iter().any(|w| w[4..].iter().any(|&v| v != 0)) { 2 } else { 1 };
        for set in 0..sets {
            let mut joints = Vec::with_capacity(count * 4);
            let mut weights = Vec::with_capacity(count * 4);
            for (j, w) in mesh.joints.iter().zip(&mesh.weights) {
                let total: f32 = w.iter().map(|&v| v as f32).sum();
                for i in set * 4..set * 4 + 4 {
                    // glTF wants joint 0 wherever the weight is 0.
                    joints.push(if w[i] == 0 { 0 } else { j[i] });
                    weights.push(if total > 0.0 { w[i] as f32 / total } else { 0.0 });
                }
                if total == 0.0 && set == 0 {
                    let at = weights.len() - 4;
                    weights[at] = 1.0;
                }
            }
            let _ = write!(attributes, ",\"JOINTS_{set}\":{}", b.joints(&joints));
            let _ = write!(attributes, ",\"WEIGHTS_{set}\":{}", b.floats(&weights, "VEC4", 4, false));
        }
    }

    let mut slots: Vec<u16> = mesh.parts.iter().map(|p| p.material).collect();
    slots.sort_unstable();
    slots.dedup();
    let mut primitives = Vec::new();
    for part in mesh.parts.iter().filter(|p| !p.indices.is_empty()) {
        let material = slots.binary_search(&part.material).unwrap_or(0);
        primitives.push(format!(
            "{{\"attributes\":{{{attributes}}},\"indices\":{},\"material\":{material}}}",
            b.indices(&part.indices)
        ));
    }
    // One texture per picture; a picture that is neither PNG nor JPEG is left out.
    let mut pictures: Vec<String> = Vec::new();
    let mut picture = |b: &mut Builder, bytes: &Option<Vec<u8>>| -> Option<usize> {
        let bytes = bytes.as_ref()?;
        let kind = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            "image/png"
        } else if bytes.starts_with(&[0xFF, 0xD8]) {
            "image/jpeg"
        } else {
            return None;
        };
        let view = b.view(bytes, None);
        pictures.push(format!("{{\"bufferView\":{view},\"mimeType\":\"{kind}\"}}"));
        Some(pictures.len() - 1)
    };
    let mut materials: Vec<String> = Vec::new();
    for s in &slots {
        let empty = Images::default();
        let found = images.get(*s as usize).unwrap_or(&empty);
        let mut surface = String::new();
        if let Some(t) = picture(&mut b, &found.colour) {
            let _ = write!(surface, "\"baseColorTexture\":{{\"index\":{t}}},");
        }
        // Without a roughness picture the surface is plain: not metal, fairly rough. With
        // one, its blue channel is the metal share.
        match picture(&mut b, &found.roughness) {
            Some(t) => {
                let _ = write!(surface, "\"metallicRoughnessTexture\":{{\"index\":{t}}}");
            }
            None => surface.push_str("\"metallicFactor\":0,\"roughnessFactor\":0.7"),
        }
        let normal = picture(&mut b, &found.normal).map_or(String::new(), |t| format!(",\"normalTexture\":{{\"index\":{t}}}"));
        let name = found.name.as_deref().filter(|n| !n.is_empty()).map_or_else(|| json_text(&format!("slot {s}")), json_text);
        materials.push(format!("{{\"name\":{name},\"pbrMetallicRoughness\":{{{surface}}}{normal}}}"));
    }
    let textures = if pictures.is_empty() {
        String::new()
    } else {
        let list: Vec<String> = (0..pictures.len()).map(|i| format!("{{\"source\":{i},\"sampler\":0}}")).collect();
        format!(
            ",\"samplers\":[{{\"wrapS\":10497,\"wrapT\":10497}}],\"images\":[{}],\"textures\":[{}]",
            pictures.join(","),
            list.join(",")
        )
    };

    // Node 0 carries the mesh; bone i is node i + 1.
    let mut nodes = Vec::new();
    let mut scene = vec![0usize];
    let mut skins = String::new();
    let skin_ref = if skinned { ",\"skin\":0" } else { "" };
    nodes.push(format!("{{\"name\":{},\"mesh\":0{skin_ref}}}", json_text(name)));
    if let (true, Some(skeleton)) = (skinned, skeleton) {
        let world: Vec<([f32; 4], [f32; 3])> = skeleton
            .bones
            .iter()
            .map(|bone| (unit(turn_rotation(bone.world.rotation)), turn(bone.world.position)))
            .collect();
        let mut inverse_bind = Vec::with_capacity(bones * 16);
        for (i, bone) in skeleton.bones.iter().enumerate() {
            let (q, t) = world[i];
            // A bone's place relative to its parent, worked out from the two world places.
            let (lq, lt) = match bone.parent {
                Some(p) => {
                    let (pq, pt) = world[p as usize];
                    let inv = conjugate(pq);
                    (unit(multiply(inv, q)), rotate(inv, [t[0] - pt[0], t[1] - pt[1], t[2] - pt[2]]))
                }
                None => {
                    scene.push(i + 1);
                    (q, t)
                }
            };
            let children: Vec<String> = skeleton
                .bones
                .iter()
                .enumerate()
                .filter(|(_, c)| c.parent == Some(i as u32))
                .map(|(c, _)| (c + 1).to_string())
                .collect();
            let children =
                if children.is_empty() { String::new() } else { format!(",\"children\":[{}]", children.join(",")) };
            nodes.push(format!(
                "{{\"name\":{},\"rotation\":{:?},\"translation\":{:?}{children}}}",
                json_text(&bone.name),
                lq.map(finite),
                lt.map(finite)
            ));
            let inv = conjugate(q);
            let back = rotate(inv, [-t[0], -t[1], -t[2]]);
            inverse_bind.extend_from_slice(&matrix(inv, back));
        }
        let accessor = b.floats(&inverse_bind, "MAT4", 16, false);
        let joints: Vec<String> = (1..=bones).map(|i| i.to_string()).collect();
        skins = format!(",\"skins\":[{{\"inverseBindMatrices\":{accessor},\"joints\":[{}]}}]", joints.join(","));

        // Keys are places relative to the parent bone, as the bone nodes are.
        let mut clips = Vec::new();
        // Times are shared between tracks with the same frames and frame rate.
        let mut shared_times: std::collections::HashMap<(u32, Vec<u16>), usize> = std::collections::HashMap::new();
        for motion in motions {
            let fps = if motion.fps > 0.0 { motion.fps } else { 30.0 };
            let (mut samplers, mut channels) = (Vec::new(), Vec::new());
            for keys in &motion.bones {
                let Some(bone) = skeleton.bones.iter().position(|bone| bone.controller_id == keys.bone) else { continue };
                let mut times = |b: &mut Builder, frames: Vec<u16>| match shared_times.get(&(fps.to_bits(), frames.clone())) {
                    Some(&accessor) => accessor,
                    None => {
                        let seconds: Vec<f32> = frames.iter().map(|&f| f as f32 / fps).collect();
                        let accessor = b.plain(&seconds, "SCALAR", 1, true);
                        shared_times.insert((fps.to_bits(), frames), accessor);
                        accessor
                    }
                };
                if !keys.rotations.is_empty() {
                    let input = times(&mut b, keys.rotations.iter().map(|k| k.0).collect());
                    let mut values = Vec::with_capacity(keys.rotations.len() * 4);
                    let mut last = [0.0f32, 0.0, 0.0, 1.0];
                    for (_, q) in &keys.rotations {
                        let mut q = unit(turn_rotation(*q));
                        // A rotation and its negative are the same; keep to the side of the last key.
                        if (0..4).map(|i| q[i] * last[i]).sum::<f32>() < 0.0 {
                            q = q.map(|v| -v);
                        }
                        last = q;
                        values.extend_from_slice(&q);
                    }
                    let output = b.plain(&values, "VEC4", 4, false);
                    channels.push(format!("{{\"sampler\":{},\"target\":{{\"node\":{},\"path\":\"rotation\"}}}}", samplers.len(), bone + 1));
                    samplers.push(format!("{{\"input\":{input},\"output\":{output},\"interpolation\":\"LINEAR\"}}"));
                }
                if !keys.positions.is_empty() {
                    let input = times(&mut b, keys.positions.iter().map(|k| k.0).collect());
                    let values: Vec<f32> = keys.positions.iter().flat_map(|k| turn(k.1)).collect();
                    let output = b.plain(&values, "VEC3", 3, false);
                    channels.push(format!("{{\"sampler\":{},\"target\":{{\"node\":{},\"path\":\"translation\"}}}}", samplers.len(), bone + 1));
                    samplers.push(format!("{{\"input\":{input},\"output\":{output},\"interpolation\":\"LINEAR\"}}"));
                }
            }
            if !channels.is_empty() {
                clips.push(format!(
                    "{{\"name\":{},\"samplers\":[{}],\"channels\":[{}]}}",
                    json_text(&motion.name),
                    samplers.join(","),
                    channels.join(",")
                ));
            }
        }
        if !clips.is_empty() {
            let _ = write!(skins, ",\"animations\":[{}]", clips.join(","));
        }
    }

    while b.bin.len() % 4 != 0 {
        b.bin.push(0);
    }
    let scene: Vec<String> = scene.iter().map(|n| n.to_string()).collect();
    let materials =
        if materials.is_empty() { String::new() } else { format!(",\"materials\":[{}]", materials.join(",")) };
    let mut json = format!(
        "{{\"asset\":{{\"version\":\"2.0\",\"generator\":\"3dtocgf\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[{}]}}],\
         \"nodes\":[{}],\"meshes\":[{{\"name\":{},\"primitives\":[{}]}}]{materials}{textures}{skins},\
         \"buffers\":[{{\"byteLength\":{}}}],\"bufferViews\":[{}],\"accessors\":[{}]}}",
        scene.join(","),
        nodes.join(","),
        json_text(name),
        primitives.join(","),
        b.bin.len(),
        b.views.join(","),
        b.accessors.join(",")
    );
    while json.len() % 4 != 0 {
        json.push(' ');
    }

    let total = 12 + 8 + json.len() + 8 + b.bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(json.as_bytes());
    out.extend_from_slice(&(b.bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&b.bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Part;
    use crate::skeleton::{Bone, Transform};

    fn triangle() -> Mesh {
        Mesh {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 3.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            parts: vec![Part { material: 7, node: 0, indices: vec![0, 1, 2] }],
            ..Mesh::default()
        }
    }

    fn json_of(glb: &[u8]) -> &str {
        let len = u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize;
        std::str::from_utf8(&glb[20..20 + len]).unwrap()
    }

    #[test]
    fn glb_has_a_sound_frame() {
        let glb = to_glb(&triangle(), None, "tri \"x\"", &[], &[]);
        assert_eq!(&glb[0..4], b"glTF");
        assert_eq!(u32::from_le_bytes([glb[8], glb[9], glb[10], glb[11]]) as usize, glb.len());
        assert_eq!(glb.len() % 4, 0);
        let json = json_of(&glb);
        assert!(json.contains("\"name\":\"tri \\\"x\\\"\""));
        assert!(json.contains("\"slot 7\""));
        let mut images = vec![Images::default(); 8];
        images[7].name = Some("vdl_mouth_m".into());
        assert!(json_of(&to_glb(&triangle(), None, "tri", &images, &[])).contains("\"name\":\"vdl_mouth_m\""), "a material's own name is kept");
        assert!(!json.contains("skins"));
        // Z up becomes Y up: (0, 2, 3) is written as (0, 3, -2).
        assert!(json.contains("\"min\":[0.0, 0.0, -2.0],\"max\":[1.0, 3.0, 0.0]"));
    }

    #[test]
    fn weights_and_bones_make_a_skin() {
        let mut mesh = triangle();
        mesh.joints = vec![[1, 0, 0, 0, 0, 0, 0, 0]; 3];
        mesh.weights = vec![[255, 0, 0, 0, 0, 0, 0, 0]; 3];
        let bone = |name: &str, parent, z| Bone {
            name: name.to_string(),
            controller_id: 0,
            limb_id: 0,
            parent,
            local: Transform { rotation: [0.0, 0.0, 0.0, 1.0], position: [0.0; 3] },
            world: Transform { rotation: [0.0, 0.0, 0.0, 1.0], position: [0.0, 0.0, z] },
        };
        let skeleton = Skeleton { bones: vec![bone("root", None, 1.0), bone("tip", Some(0), 3.0)], trailing_material: None };
        let glb = to_glb(&mesh, Some(&skeleton), "skinned", &[], &[]);
        let json = json_of(&glb);
        assert!(json.contains("\"skins\""));
        assert!(json.contains("JOINTS_0"));
        assert!(!json.contains("JOINTS_1"));
        // The tip is 2 above the root on the file's Z axis, which is glTF's Y axis.
        assert!(json.contains("\"name\":\"tip\",\"rotation\":[0.0, 0.0, 0.0, 1.0],\"translation\":[0.0, 2.0, 0.0]"));
        assert!(json.contains("\"scenes\":[{\"nodes\":[0,1]}]"));
    }

    #[test]
    fn weight_on_a_missing_bone_drops_the_skin() {
        let mut mesh = triangle();
        mesh.joints = vec![[9, 0, 0, 0, 0, 0, 0, 0]; 3];
        mesh.weights = vec![[255, 0, 0, 0, 0, 0, 0, 0]; 3];
        let skeleton = Skeleton { bones: Vec::new(), trailing_material: None };
        assert!(!json_of(&to_glb(&mesh, Some(&skeleton), "x", &[], &[])).contains("skins"));
    }

    #[test]
    fn rotation_helpers_agree() {
        let quarter = unit([0.0, 0.0, 0.5f32.sqrt(), 0.5f32.sqrt()]);
        let v = rotate(quarter, [1.0, 0.0, 0.0]);
        assert!((v[0]).abs() < 1e-6 && (v[1] - 1.0).abs() < 1e-6);
        let back = rotate(conjugate(quarter), v);
        assert!((back[0] - 1.0).abs() < 1e-6);
    }
}
