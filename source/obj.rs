//! Reading Wavefront OBJ files, the simplest common mesh format, into a `Mesh`.
//!
//! OBJ files are Y up with UVs measured from the bottom; the result is Z up with UVs measured
//! from the top: (x, y, z) becomes (x, -z, y) and v becomes 1 - v.

use std::collections::HashMap;

use crate::bytes::{Error, Result};
use crate::mesh::{Mesh, Part};

/// A mesh and the names of its materials; a part's material number indexes `materials`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    pub mesh: Mesh,
    pub materials: Vec<String>,
    /// The material library the file names, if any.
    pub library: Option<String>,
    /// The pictures stored inside the file for each material, where the format has any.
    pub images: Vec<crate::mesh::Images>,
    /// The bones the mesh's bone numbers refer to, when the file has a skin.
    pub skeleton: Option<crate::skeleton::Skeleton>,
    /// The animation clips that move those bones.
    pub motions: Vec<crate::glb::Motion>,
}

fn turn(v: [f32; 3]) -> [f32; 3] {
    [v[0], 0.0 - v[2], v[1]]
}

fn numbers<const N: usize>(words: &[&str], line: usize) -> Result<[f32; N]> {
    let mut out = [0.0; N];
    for (i, slot) in out.iter_mut().enumerate() {
        let word = words.get(i).ok_or_else(|| Error::new(line, "too few numbers on the line"))?;
        let value: f32 = word.parse().map_err(|_| Error::new(line, format!("{word:?} is not a number")))?;
        if !value.is_finite() {
            return Err(Error::new(line, "a number is not finite"));
        }
        *slot = value;
    }
    Ok(out)
}

/// One corner reference, 1-based or negative from the end, as a 0-based index.
fn index(word: &str, len: usize, line: usize) -> Result<Option<usize>> {
    if word.is_empty() {
        return Ok(None);
    }
    let n: i64 = word.parse().map_err(|_| Error::new(line, format!("{word:?} is not an index")))?;
    let at = if n > 0 { n - 1 } else { len as i64 + n };
    if n == 0 || at < 0 || at as usize >= len {
        return Err(Error::new(line, format!("index {n} is outside the {len} values read so far")));
    }
    Ok(Some(at as usize))
}

/// Parse OBJ text. Errors carry the line number in place of a byte offset.
pub fn parse(text: &str) -> Result<Model> {
    let (mut positions, mut uvs, mut normals) = (Vec::new(), Vec::new(), Vec::new());
    // A colour after a position's three numbers (`v x y z r g b`, red to blue from 0 to 1 as
    // painted, an alpha after them if any), white where a position has none.
    let mut colours: Vec<[u8; 4]> = Vec::new();
    let mut any_colour = false;
    let mut model = Model::default();
    // A corner without a normal of its own is also told apart by its smoothing key, so a flat
    // face gets corners of its own.
    let mut corners: HashMap<(usize, Option<usize>, Option<usize>, Option<u64>), u32> = HashMap::new();
    let mut any_uv = false;
    let mut any_normal = false;
    let mut current: Option<usize> = None;
    // The smoothing group from the last `s` line; 0 is off, as it is before any `s` line.
    let mut group: u64 = 0;
    let mut faces: u64 = 0;
    // For each vertex: its position number and smoothing key. Faces that share a position
    // and a key share a normal; a face outside every group has a key of its own.
    let mut smoothing: Vec<(usize, u64)> = Vec::new();
    let mut sums: HashMap<(usize, u64), [f32; 3]> = HashMap::new();

    for (number, raw) in text.lines().enumerate() {
        let line = number + 1;
        let content = raw.split('#').next().unwrap_or("").trim();
        let mut words = content.split_whitespace();
        let Some(keyword) = words.next() else { continue };
        let rest: Vec<&str> = words.collect();
        match keyword {
            "v" => {
                positions.push(turn(numbers::<3>(&rest, line)?));
                // Four numbers are a position and its weight; six or seven carry a colour.
                colours.push(if rest.len() >= 6 {
                    let [r, g, b] = numbers::<3>(&rest[3..], line)?;
                    let a = if rest.len() >= 7 { numbers::<1>(&rest[6..], line)?[0] } else { 1.0 };
                    any_colour = true;
                    [r, g, b, a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
                } else {
                    [255; 4]
                });
            }
            "vt" => {
                let [u, v] = numbers::<2>(&rest, line)?;
                uvs.push([u, 1.0 - v]);
            }
            "vn" => normals.push(turn(numbers::<3>(&rest, line)?)),
            "mtllib" => model.library = Some(content["mtllib".len()..].trim().to_string()),
            "usemtl" => {
                let name = content["usemtl".len()..].trim().to_string();
                let slot = match model.materials.iter().position(|m| *m == name) {
                    Some(i) => i,
                    None => {
                        model.materials.push(name);
                        model.materials.len() - 1
                    }
                };
                current = Some(match model.mesh.parts.iter().position(|p| p.material as usize == slot) {
                    Some(i) => i,
                    None => {
                        model.mesh.parts.push(Part { material: slot as u16, node: 0, indices: Vec::new() });
                        model.mesh.parts.len() - 1
                    }
                });
            }
            "s" => {
                group = match rest.first().copied() {
                    None | Some("off") => 0,
                    Some(word) => word.parse().map_err(|_| Error::new(line, format!("{word:?} is not a smoothing group")))?,
                };
            }
            "f" => {
                if rest.len() < 3 {
                    return Err(Error::new(line, "a face needs at least 3 corners"));
                }
                let key = if group == 0 { (1u64 << 63) | faces } else { group };
                faces += 1;
                let mut places = Vec::with_capacity(rest.len());
                let part = match current {
                    Some(p) => p,
                    None => {
                        model.materials.push("default".to_string());
                        model.mesh.parts.push(Part { material: 0, node: 0, indices: Vec::new() });
                        current = Some(0);
                        0
                    }
                };
                let mut face = Vec::with_capacity(rest.len());
                for word in &rest {
                    let mut fields = word.split('/');
                    let p = index(fields.next().unwrap_or(""), positions.len(), line)?
                        .ok_or_else(|| Error::new(line, "a face corner has no position"))?;
                    let t = index(fields.next().unwrap_or(""), uvs.len(), line)?;
                    let n = index(fields.next().unwrap_or(""), normals.len(), line)?;
                    let next = model.mesh.positions.len() as u32;
                    let vertex = *corners.entry((p, t, n, n.is_none().then_some(key))).or_insert_with(|| {
                        model.mesh.positions.push(positions[p]);
                        model.mesh.colors.push(colours[p]);
                        model.mesh.uvs.push(t.map_or([0.0; 2], |t| uvs[t]));
                        model.mesh.normals.push(n.map_or([0.0; 3], |n| normals[n]));
                        smoothing.push((p, key));
                        next
                    });
                    any_uv |= t.is_some();
                    any_normal |= n.is_some();
                    face.push(vertex);
                    places.push(p);
                }
                // The face's normal by Newell's method, as long as the face is large, so
                // bigger faces weigh more where faces share a normal.
                let mut normal = [0.0f32; 3];
                for (i, &a) in places.iter().enumerate() {
                    let (a, b) = (positions[a], positions[places[(i + 1) % places.len()]]);
                    normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
                    normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
                    normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
                }
                for &p in &places {
                    let sum = sums.entry((p, key)).or_insert([0.0; 3]);
                    (0..3).for_each(|i| sum[i] += normal[i] / 2.0);
                }
                // A face with more than 3 corners becomes a fan of triangles.
                for k in 1..face.len() - 1 {
                    model.mesh.parts[part].indices.extend_from_slice(&[face[0], face[k], face[k + 1]]);
                }
            }
            _ => {}
        }
    }
    if model.mesh.positions.is_empty() {
        return Err(Error::new(0, "the file has no faces"));
    }
    // Without normals, or with them for only some corners, every normal is worked out as the
    // format defines: faces in one smoothing group are smooth where they meet, and the rest
    // are flat.
    if !any_normal || model.mesh.normals.iter().any(|n| n.iter().all(|v| *v == 0.0)) {
        for (normal, place) in model.mesh.normals.iter_mut().zip(&smoothing) {
            let sum = sums.get(place).copied().unwrap_or([0.0; 3]);
            let length = sum.iter().map(|v| v * v).sum::<f32>().sqrt();
            // A face with no area has no direction; it is given up.
            *normal = if length > 0.0 { sum.map(|v| v / length) } else { [0.0, 0.0, 1.0] };
        }
    }
    if !any_uv {
        model.mesh.uvs.clear();
    }
    if !any_colour {
        model.mesh.colors.clear();
    }
    model.mesh.parts.retain(|p| !p.indices.is_empty());
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUAD: &str = "\
# a square on two materials
mtllib quad.mtl
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
vn 0 0 1
usemtl paint
f 1/1/1 2/2/1 3/3/1
usemtl glass
f -4/1/1 -2/3/1 -1/4/1
";

    #[test]
    fn quad_reads_with_turned_axes() {
        let model = parse(QUAD).unwrap();
        assert_eq!(model.materials, vec!["paint", "glass"]);
        assert_eq!(model.library.as_deref(), Some("quad.mtl"));
        assert_eq!(model.mesh.positions.len(), 4);
        // OBJ (1, 1, 0) is up along Y; here that is up along Z.
        assert_eq!(model.mesh.positions[2], [1.0, 0.0, 1.0]);
        assert_eq!(model.mesh.uvs[2], [1.0, 0.0]);
        assert_eq!(model.mesh.normals[0], [0.0, -1.0, 0.0]);
        assert_eq!(model.mesh.parts[0].indices, vec![0, 1, 2]);
        assert_eq!(model.mesh.parts[1].indices, vec![0, 2, 3]);
        assert_eq!(model.mesh.normal_agreement(), Some(1.0));
    }

    #[test]
    fn four_corners_become_two_triangles() {
        let model = parse("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n").unwrap();
        assert_eq!(model.mesh.parts[0].indices, vec![0, 1, 2, 0, 2, 3]);
        assert_eq!(model.materials, vec!["default"]);
        assert!(model.mesh.uvs.is_empty());
        // No normals in the file: the face's own, OBJ +Z being -Y here.
        assert!(model.mesh.normals.iter().all(|n| *n == [0.0, -1.0, 0.0]));
    }

    #[test]
    fn colours_after_positions_are_kept() {
        let model = parse("v 0 0 0 1 0 0\nv 1 0 0 0 0.5 1 0.25\nv 1 1 0\nf 1 2 3\n").unwrap();
        assert_eq!(model.mesh.colors, vec![[255, 0, 0, 255], [0, 128, 255, 64], [255; 4]]);
        // A file without colours leaves them out, so the mesh is written white as before.
        assert!(parse("v 0 0 0\nv 1 0 0\nv 1 1 0 1\nf 1 2 3\n").unwrap().mesh.colors.is_empty());
    }

    /// Two faces folded along the edge from (0,0,0) to (0,1,0), one facing +Z, one +X.
    const FOLD: &str = "v 0 0 0\nv 0 1 0\nv 1 0 0\nv 0 0 -1\n";

    #[test]
    fn faces_outside_a_smoothing_group_are_flat() {
        let model = parse(&format!("{FOLD}f 1 3 2\nf 1 4 2\n")).unwrap();
        // The shared edge's two positions are split: each face keeps its own corners.
        assert_eq!(model.mesh.positions.len(), 6);
        let parts = &model.mesh.parts[0].indices;
        assert!(parts[..3].iter().all(|&v| model.mesh.normals[v as usize] == [0.0, -1.0, 0.0]));
        assert!(parts[3..].iter().all(|&v| model.mesh.normals[v as usize] == [1.0, 0.0, 0.0]));
        let off = parse(&format!("{FOLD}s 1\ns off\nf 1 3 2\nf 1 4 2\n")).unwrap();
        assert_eq!(off.mesh.normals, model.mesh.normals);
    }

    #[test]
    fn faces_in_one_smoothing_group_share_normals() {
        let model = parse(&format!("{FOLD}s 1\nf 1 3 2\nf 1 4 2\n")).unwrap();
        assert_eq!(model.mesh.positions.len(), 4);
        let half = std::f32::consts::FRAC_1_SQRT_2;
        // Corners on the fold lean halfway; the others keep their own face's direction.
        for (place, want) in [(0, [half, -half, 0.0]), (2, [half, -half, 0.0]), (1, [0.0, -1.0, 0.0]), (3, [1.0, 0.0, 0.0])] {
            let got = model.mesh.normals[place];
            assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1e-6), "{place}: {got:?}");
        }
    }

    #[test]
    fn bad_input_names_its_line() {
        assert_eq!(parse("v 0 0 0\nf 1 2 3\n").unwrap_err().offset, 2);
        assert_eq!(parse("v 0 zero 0\n").unwrap_err().offset, 1);
        assert_eq!(parse("v 0 0 0\nv 1 0 0\nf 1 2\n").unwrap_err().offset, 3);
        assert_eq!(parse("v 0 inf 0\n").unwrap_err().offset, 1);
        assert!(parse("# nothing\n").is_err());
    }
}
