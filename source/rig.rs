//! Put a posed static mesh on a skeleton.
//!
//! A static mesh baked from a posed character (a statue) has no bones. Parts of it were often
//! made from skinned meshes that exist on their own (a body, a head, hands), vertex for vertex:
//! posing moves vertices but never their texture coordinates. Those parts are matched to their
//! skinned meshes by texture coordinates, and from the matches each bone's posed place and turn
//! is solved. Every vertex then takes weights (a matched one its skinned mesh's, any other the
//! blend of the nearest matched ones) and is carried back from the pose to the skeleton's rest.

use std::collections::HashMap;

use crate::mesh::Mesh;
use crate::skeleton::{conjugate, multiply, rotate, unit, Skeleton, Transform};

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn distance(a: V3, b: V3) -> f32 {
    let d = sub(a, b);
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// The triangles of a mesh's parts whose material is in `materials` (all when empty), as
/// corner numbers.
pub fn triangles_of(mesh: &Mesh, materials: &[u16]) -> Vec<[usize; 3]> {
    mesh.parts
        .iter()
        .filter(|p| materials.is_empty() || materials.contains(&p.material))
        .flat_map(|p| p.indices.chunks_exact(3).map(|t| [t[0] as usize, t[1] as usize, t[2] as usize]))
        .collect()
}

fn uv_key(uv: [f32; 2]) -> (i32, i32) {
    ((uv[0] * 4096.0).round() as i32, (uv[1] * 4096.0).round() as i32)
}

/// What matching a part found.
#[derive(Debug, Clone, PartialEq)]
pub struct Matched {
    /// Static vertex to skinned vertex.
    pub pairs: HashMap<usize, usize>,
    /// Vertices of the static part.
    pub vertices: usize,
    /// Triangles whose texture coordinates more than one skinned triangle shares.
    pub shared: usize,
    /// How much matched edges differ in length between the two meshes: median, 99th share
    /// and most, in metres. A pose bends a mesh at its joints, so a little is expected.
    pub edge_change: [f32; 3],
}

/// Match the static triangles to the skinned ones by the texture coordinates of their
/// corners. A triangle whose coordinates are shared (a mirrored or repeated island) is left
/// to its neighbours: a vertex not yet matched takes the skinned vertex at its texture
/// coordinates whose distances to its matched neighbours agree best.
pub fn uv_match(statue: &Mesh, static_tris: &[[usize; 3]], skinned: &Mesh, skinned_tris: &[[usize; 3]]) -> Matched {
    let name = |tri: &[usize; 3], uvs: &[[f32; 2]]| {
        let keys = tri.map(|i| uv_key(uvs.get(i).copied().unwrap_or([0.0, 0.0])));
        let k = (0..3).min_by_key(|&k| keys[k]).unwrap_or(0);
        ([keys[k], keys[(k + 1) % 3], keys[(k + 2) % 3]], [tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]])
    };
    let mut by_name: HashMap<[(i32, i32); 3], Vec<[usize; 3]>> = HashMap::new();
    for tri in skinned_tris {
        let (n, ordered) = name(tri, &skinned.uvs);
        by_name.entry(n).or_default().push(ordered);
    }
    let mut votes: HashMap<usize, HashMap<usize, u32>> = HashMap::new();
    let mut shared = 0;
    for tri in static_tris {
        let (n, ordered) = name(tri, &statue.uvs);
        match by_name.get(&n).map(Vec::as_slice) {
            Some([one]) => {
                for (a, b) in ordered.iter().zip(one) {
                    *votes.entry(*a).or_default().entry(*b).or_default() += 1;
                }
            }
            Some(_) => shared += 1,
            None => {}
        }
    }
    let mut pairs: HashMap<usize, usize> = votes.into_iter().map(|(a, c)| (a, c.into_iter().max_by_key(|&(b, n)| (n, std::cmp::Reverse(b))).map(|(b, _)| b).unwrap_or(0))).collect();
    let mut used: Vec<usize> = static_tris.iter().flatten().copied().collect();
    used.sort_unstable();
    used.dedup();
    let mut neighbours: HashMap<usize, Vec<usize>> = HashMap::new();
    for tri in static_tris {
        for &a in tri {
            neighbours.entry(a).or_default().extend(tri.iter().filter(|&&b| b != a));
        }
    }
    let mut at_uv: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let mut skinned_used: Vec<usize> = skinned_tris.iter().flatten().copied().collect();
    skinned_used.sort_unstable();
    skinned_used.dedup();
    for &i in &skinned_used {
        at_uv.entry(uv_key(skinned.uvs.get(i).copied().unwrap_or([0.0, 0.0]))).or_default().push(i);
    }
    for _ in 0..3 {
        for &a in &used {
            if pairs.contains_key(&a) {
                continue;
            }
            let Some(candidates) = at_uv.get(&uv_key(statue.uvs.get(a).copied().unwrap_or([0.0, 0.0]))) else { continue };
            let mut best = (f32::MAX, None);
            for &c in candidates {
                let known: Vec<f32> = neighbours.get(&a).into_iter().flatten().filter_map(|nb| pairs.get(nb).map(|&m| (distance(statue.positions[a], statue.positions[*nb]) - distance(skinned.positions[c], skinned.positions[m])).abs())).collect();
                if !known.is_empty() {
                    let e = known.iter().sum::<f32>() / known.len() as f32;
                    if e < best.0 {
                        best = (e, Some(c));
                    }
                }
            }
            if let (_, Some(c)) = best {
                pairs.insert(a, c);
            }
        }
    }
    let mut changes: Vec<f32> = static_tris
        .iter()
        .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
        .filter_map(|(x, y)| Some((distance(statue.positions[x], statue.positions[y]) - distance(skinned.positions[*pairs.get(&x)?], skinned.positions[*pairs.get(&y)?])).abs()))
        .collect();
    changes.sort_by(f32::total_cmp);
    let at = |share: f32| changes.get(((changes.len() as f32 * share) as usize).min(changes.len().saturating_sub(1))).copied().unwrap_or(0.0);
    Matched { pairs, vertices: used.len(), shared, edge_change: [at(0.5), at(0.99), changes.last().copied().unwrap_or(0.0)] }
}

/// The largest eigenvector of a symmetric 4 x 4 matrix, by Jacobi rotations.
fn largest_eigenvector(mut a: [[f64; 4]; 4]) -> [f64; 4] {
    let mut v = [[0.0f64; 4]; 4];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..100 {
        let mut most = (0.0, 0, 1);
        for i in 0..4 {
            for j in i + 1..4 {
                if a[i][j].abs() > most.0 {
                    most = (a[i][j].abs(), i, j);
                }
            }
        }
        let (size, i, j) = most;
        if size < 1e-15 {
            break;
        }
        let th = 0.5 * (2.0 * a[i][j]).atan2(a[j][j] - a[i][i]);
        let (s, c) = th.sin_cos();
        for k in 0..4 {
            let (aki, akj) = (a[k][i], a[k][j]);
            a[k][i] = c * aki - s * akj;
            a[k][j] = s * aki + c * akj;
        }
        for k in 0..4 {
            let (aik, ajk) = (a[i][k], a[j][k]);
            a[i][k] = c * aik - s * ajk;
            a[j][k] = s * aik + c * ajk;
        }
        for row in &mut v {
            let (vi, vj) = (row[i], row[j]);
            row[i] = c * vi - s * vj;
            row[j] = s * vi + c * vj;
        }
    }
    let k = (0..4).max_by(|&x, &y| a[x][x].total_cmp(&a[y][y])).unwrap_or(0);
    [v[0][k], v[1][k], v[2][k], v[3][k]]
}

/// The turn and move that best carry `from` onto `to`, each pair weighted (Horn's method).
pub fn rigid_fit(from: &[V3], to: &[V3], weights: &[f32]) -> Option<Transform> {
    let total: f64 = weights.iter().map(|&w| w as f64).sum();
    if from.len() < 3 || total <= 0.0 {
        return None;
    }
    let mean = |ps: &[V3]| {
        let mut m = [0.0f64; 3];
        for (p, &w) in ps.iter().zip(weights) {
            for k in 0..3 {
                m[k] += p[k] as f64 * w as f64 / total;
            }
        }
        m
    };
    let (cf, ct) = (mean(from), mean(to));
    let mut s = [[0.0f64; 3]; 3];
    for ((f, t), &w) in from.iter().zip(to).zip(weights) {
        let a = [f[0] as f64 - cf[0], f[1] as f64 - cf[1], f[2] as f64 - cf[2]];
        let b = [t[0] as f64 - ct[0], t[1] as f64 - ct[1], t[2] as f64 - ct[2]];
        for i in 0..3 {
            for j in 0..3 {
                s[i][j] += w as f64 * a[i] * b[j];
            }
        }
    }
    let (xx, xy, xz, yx, yy, yz, zx, zy, zz) = (s[0][0], s[0][1], s[0][2], s[1][0], s[1][1], s[1][2], s[2][0], s[2][1], s[2][2]);
    let n = [
        [xx + yy + zz, yz - zy, zx - xz, xy - yx],
        [yz - zy, xx - yy - zz, xy + yx, zx + xz],
        [zx - xz, xy + yx, -xx + yy - zz, yz + zy],
        [xy - yx, zx + xz, yz + zy, -xx - yy + zz],
    ];
    let e = largest_eigenvector(n);
    let rotation = unit([e[1] as f32, e[2] as f32, e[3] as f32, e[0] as f32]);
    let moved = rotate(rotation, [cf[0] as f32, cf[1] as f32, cf[2] as f32]);
    Some(Transform { rotation, position: sub([ct[0] as f32, ct[1] as f32, ct[2] as f32], moved) })
}

fn apply(t: &Transform, p: V3) -> V3 {
    add(rotate(t.rotation, p), t.position)
}

/// A point at rest in a bone's own frame: where the bone holds it.
pub fn local(bind: &Transform, p: V3) -> V3 {
    rotate(conjugate(bind.rotation), sub(p, bind.position))
}

/// One matched vertex: where the statue has it, and the bones of `skeleton` it hangs on,
/// with weight and its place in each bone's frame at the skinned mesh's rest.
pub struct Sample {
    pub posed: V3,
    pub on: Vec<(usize, f32, V3)>,
}

/// Each bone's posed world place and turn from the samples, by a weighted fit per bone
/// refined over `rounds` (each bone fitted to what the others leave of each vertex). Bones
/// no sample hangs on are `None`.
pub fn solve(bones: usize, samples: &[Sample], rounds: usize) -> Vec<Option<Transform>> {
    let mut by_bone: Vec<Vec<usize>> = vec![Vec::new(); bones];
    for (i, s) in samples.iter().enumerate() {
        for &(b, _, _) in &s.on {
            by_bone[b].push(i);
        }
    }
    let mut g: Vec<Option<Transform>> = vec![None; bones];
    for (b, list) in by_bone.iter().enumerate() {
        let pick = |least: f32| {
            let mut from = Vec::new();
            let mut to = Vec::new();
            let mut weight = Vec::new();
            for &i in list {
                if let Some(&(_, w, p)) = samples[i].on.iter().find(|x| x.0 == b) {
                    if w >= least {
                        from.push(p);
                        to.push(samples[i].posed);
                        weight.push(w * w);
                    }
                }
            }
            (from, to, weight)
        };
        let (mut from, mut to, mut weight) = pick(0.5);
        if from.len() < LEAST_SAMPLES {
            (from, to, weight) = pick(0.0);
        }
        if from.len() >= LEAST_SAMPLES {
            g[b] = rigid_fit(&from, &to, &weight);
        }
    }
    for _ in 0..rounds {
        for (b, list) in by_bone.iter().enumerate() {
            if g[b].is_none() {
                continue;
            }
            let (mut from, mut to, mut weight) = (Vec::new(), Vec::new(), Vec::new());
            for &i in list {
                let s = &samples[i];
                let Some(&(_, w, p)) = s.on.iter().find(|x| x.0 == b) else { continue };
                if w < 0.05 || s.on.iter().any(|x| g[x.0].is_none()) {
                    continue;
                }
                let mut rest = [0.0; 3];
                for &(o, wo, po) in s.on.iter().filter(|x| x.0 != b) {
                    rest = add(rest, scale(apply(g[o].as_ref().expect("checked"), po), wo));
                }
                from.push(p);
                to.push(scale(sub(s.posed, rest), 1.0 / w));
                weight.push(w * w);
            }
            if let Some(t) = rigid_fit(&from, &to, &weight) {
                g[b] = Some(t);
            }
        }
    }
    g
}

/// How far each sample lands from the statue with the solved bones: median, 99th share and
/// most, in metres.
pub fn residual(samples: &[Sample], g: &[Option<Transform>]) -> [f32; 3] {
    let mut d: Vec<f32> = samples
        .iter()
        .filter(|s| s.on.iter().all(|x| g[x.0].is_some()))
        .map(|s| distance(s.on.iter().fold([0.0; 3], |acc, &(b, w, p)| add(acc, scale(apply(g[b].as_ref().expect("checked"), p), w))), s.posed))
        .collect();
    d.sort_by(f32::total_cmp);
    let at = |share: f32| d.get(((d.len() as f32 * share) as usize).min(d.len().saturating_sub(1))).copied().unwrap_or(0.0);
    [at(0.5), at(0.99), d.last().copied().unwrap_or(0.0)]
}

/// A bone is fitted only from at least this many vertices.
pub const LEAST_SAMPLES: usize = 12;
/// A solved bone whose joint is farther than this from where its parent holds it (its rest
/// distance from its parent's joint) is not trusted.
pub const UNSTEADY: f32 = 0.03;

/// Bones not solved keep their rest place under their parent, and so do solved bones whose
/// joint is more than `UNSTEADY` off their rest distance from their parent's; a root not
/// solved stays at rest. Returns how many were filled and the names of those not trusted.
pub fn fill(skeleton: &Skeleton, g: &mut [Option<Transform>]) -> (usize, Vec<String>) {
    let mut filled = 0;
    let mut dropped = Vec::new();
    // Only a parent that was itself solved says where a joint should be.
    let mut solved: Vec<bool> = g.iter().map(Option::is_some).collect();
    for b in 0..skeleton.bones.len() {
        let bone = &skeleton.bones[b];
        let parent = bone.parent.and_then(|p| g[p as usize]);
        let parent_solved = bone.parent.is_some_and(|p| solved[p as usize]);
        if let (Some(mine), Some(above), true) = (g[b], parent, parent_solved) {
            if (distance(mine.position, above.position) - length3(bone.local.position)).abs() <= UNSTEADY {
                continue;
            }
            dropped.push(bone.name.clone());
            solved[b] = false;
        } else if g[b].is_some() {
            continue;
        }
        g[b] = Some(match parent {
            Some(parent) => Transform { rotation: unit(multiply(parent.rotation, bone.local.rotation)), position: apply(&parent, bone.local.position) },
            None => bone.world,
        });
        filled += 1;
    }
    (filled, dropped)
}

fn length3(a: V3) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// The 3 x 4 matrix carrying a point at rest to its pose on bone `b`: posed after rest
/// inverted.
fn carry(skeleton: &Skeleton, g: &[Option<Transform>], b: usize) -> [[f32; 4]; 3] {
    let bind = skeleton.bones[b].world;
    let posed = g[b].unwrap_or(bind);
    let turn = unit(multiply(posed.rotation, conjugate(bind.rotation)));
    let shift = sub(posed.position, rotate(turn, bind.position));
    let cols = [rotate(turn, [1.0, 0.0, 0.0]), rotate(turn, [0.0, 1.0, 0.0]), rotate(turn, [0.0, 0.0, 1.0])];
    [0, 1, 2].map(|r| [cols[0][r], cols[1][r], cols[2][r], shift[r]])
}

/// Carry a posed point back to rest through the blend of its bones' carries.
pub fn unpose(skeleton: &Skeleton, g: &[Option<Transform>], on: &[(usize, f32)], posed: V3, normal: V3) -> Option<(V3, V3)> {
    let mut m = [[0.0f32; 4]; 3];
    for &(b, w) in on {
        let c = carry(skeleton, g, b);
        for r in 0..3 {
            for k in 0..4 {
                m[r][k] += c[r][k] * w;
            }
        }
    }
    let a = [[m[0][0], m[0][1], m[0][2]], [m[1][0], m[1][1], m[1][2]], [m[2][0], m[2][1], m[2][2]]];
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if det.abs() < 1e-6 {
        return None;
    }
    let inv = [
        [(a[1][1] * a[2][2] - a[1][2] * a[2][1]) / det, (a[0][2] * a[2][1] - a[0][1] * a[2][2]) / det, (a[0][1] * a[1][2] - a[0][2] * a[1][1]) / det],
        [(a[1][2] * a[2][0] - a[1][0] * a[2][2]) / det, (a[0][0] * a[2][2] - a[0][2] * a[2][0]) / det, (a[0][2] * a[1][0] - a[0][0] * a[1][2]) / det],
        [(a[1][0] * a[2][1] - a[1][1] * a[2][0]) / det, (a[0][1] * a[2][0] - a[0][0] * a[2][1]) / det, (a[0][0] * a[1][1] - a[0][1] * a[1][0]) / det],
    ];
    let d = [posed[0] - m[0][3], posed[1] - m[1][3], posed[2] - m[2][3]];
    let rest = [0, 1, 2].map(|r| inv[r][0] * d[0] + inv[r][1] * d[1] + inv[r][2] * d[2]);
    // A normal goes back by the matrix transposed.
    let n = [0, 1, 2].map(|r| a[0][r] * normal[0] + a[1][r] * normal[1] + a[2][r] * normal[2]);
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    Some((rest, if len > 1e-9 { scale(n, 1.0 / len) } else { normal }))
}

/// Points in a grid of cubes, for the nearest ones to a place.
pub struct Near<'a> {
    points: &'a [V3],
    side: f32,
    cells: HashMap<[i32; 3], Vec<usize>>,
}

impl<'a> Near<'a> {
    pub fn new(points: &'a [V3], side: f32) -> Self {
        let mut cells: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
        for (i, p) in points.iter().enumerate() {
            cells.entry(p.map(|c| (c / side).floor() as i32)).or_default().push(i);
        }
        Near { points, side, cells }
    }

    /// The `k` nearest points to `p`, nearest first.
    pub fn nearest(&self, p: V3, k: usize) -> Vec<usize> {
        let at = p.map(|c| (c / self.side).floor() as i32);
        let mut found = Vec::new();
        for reach in 1..64 {
            found.clear();
            for x in at[0] - reach..=at[0] + reach {
                for y in at[1] - reach..=at[1] + reach {
                    for z in at[2] - reach..=at[2] + reach {
                        if let Some(list) = self.cells.get(&[x, y, z]) {
                            found.extend(list);
                        }
                    }
                }
            }
            if found.len() >= k {
                found.sort_by(|&a, &b| distance(self.points[a], p).total_cmp(&distance(self.points[b], p)));
                if distance(self.points[found[k - 1]], p) <= reach as f32 * self.side {
                    found.truncate(k);
                    return found;
                }
            }
        }
        found.sort_by(|&a, &b| distance(self.points[a], p).total_cmp(&distance(self.points[b], p)));
        found.truncate(k);
        found
    }
}

/// Weights out of 255 from shares, the 8 largest kept.
pub fn packed(on: &[(usize, f32)]) -> ([u16; 8], [u8; 8]) {
    let mut list: Vec<(usize, f32)> = on.iter().copied().filter(|x| x.1 > 0.0).collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    list.truncate(8);
    let total: f32 = list.iter().map(|x| x.1).sum();
    let mut joints = [0u16; 8];
    let mut weights = [0u8; 8];
    if total <= 0.0 {
        weights[0] = 255;
        return (joints, weights);
    }
    let mut given = 0u32;
    for (k, (b, w)) in list.iter().enumerate() {
        joints[k] = *b as u16;
        weights[k] = ((w / total) * 255.0).round() as u8;
        given += weights[k] as u32;
    }
    // The heaviest takes what rounding left over, so they sum to 255.
    weights[0] = (weights[0] as i32 + 255 - given as i32).clamp(0, 255) as u8;
    (joints, weights)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn about_z(degrees: f32) -> [f32; 4] {
        let (s, c) = (degrees.to_radians() * 0.5).sin_cos();
        [0.0, 0.0, s, c]
    }

    #[test]
    fn a_rigid_fit_finds_the_turn_and_move() {
        let t = Transform { rotation: about_z(40.0), position: [0.3, -0.2, 1.0] };
        let from = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.5, 0.3, 0.2]];
        let to: Vec<V3> = from.iter().map(|p| apply(&t, *p)).collect();
        let fit = rigid_fit(&from, &to, &[1.0; 5]).unwrap();
        for p in &from {
            assert!(distance(apply(&fit, *p), apply(&t, *p)) < 1e-4);
        }
    }

    #[test]
    fn packed_weights_sum_to_255() {
        let (j, w) = packed(&[(3, 0.2), (1, 0.5), (7, 0.3)]);
        assert_eq!(j[..3], [1, 7, 3]);
        assert_eq!(w.iter().map(|&x| x as u32).sum::<u32>(), 255);
    }
}
