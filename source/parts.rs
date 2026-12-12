//! Parts of a skinned mesh taken away, added from another mesh, or swapped.
//!
//! A part is chosen by what it is made of, what moves it or where it is:
//!
//! ```text
//! all                                every triangle
//! material <name or number>          triangles of one sub-material
//! bone <name>                        triangles whose corners all hang mostly on the bone or
//!                                    a bone under it
//! box <x0> <y0> <z0> <x1> <y1> <z1>  triangles whose middle is inside the box, in metres
//! piece <number>                     one connected piece, numbered as the list shows them
//! ```
//!
//! Several are joined with `and`: `material vdl_head_m and bone Jaw`.
//!
//! An added part keeps its skinning. Each bone it hangs on is found in the receiving mesh's
//! skeleton by name; a bone that skeleton lacks is added under the nearest bone above it
//! that it has, keeping its place relative to that bone. The part is moved from where its
//! own skeleton holds those bones to where the receiving skeleton holds them, each vertex by
//! its weights, so a mouth from a smaller head lands in the larger head's mouth. Its
//! sub-materials are found in the receiving mesh's material list by name, or added to it.

use std::collections::HashMap;

use crate::mesh::{Mesh, Part};
use crate::skeleton::{conjugate, multiply, rotate, unit, Bone, Skeleton, Transform};

type V3 = [f32; 3];

/// A skinned mesh with its skeleton and the names of its sub-materials, by number.
#[derive(Debug, Clone)]
pub struct Skin {
    pub mesh: Mesh,
    pub skeleton: Skeleton,
    pub materials: Vec<String>,
}

/// One way of choosing triangles.
#[derive(Debug, Clone, PartialEq)]
pub enum Select {
    All,
    Material(String),
    Bone(String),
    Box(V3, V3),
    Piece(usize),
}

/// Read a choice from words such as `material teeth and bone Jaw`.
pub fn parse_select(words: &[&str]) -> Result<Vec<Select>, String> {
    let mut out = Vec::new();
    let mut n = 0;
    let number = |w: Option<&&str>| -> Result<f32, String> { w.ok_or("a number is missing")?.parse::<f32>().map_err(|_| format!("{} is not a number", w.unwrap())) };
    while n < words.len() {
        let (select, used) = match words[n].to_ascii_lowercase().as_str() {
            "all" => (Select::All, 1),
            "material" => (Select::Material(words.get(n + 1).ok_or("material needs a name or number")?.to_string()), 2),
            "bone" => (Select::Bone(words.get(n + 1).ok_or("bone needs a name")?.to_string()), 2),
            "piece" => (Select::Piece(words.get(n + 1).ok_or("piece needs a number")?.parse().map_err(|_| "piece needs a number".to_string())?), 2),
            "box" => {
                let v: Vec<f32> = (1..=6).map(|k| number(words.get(n + k))).collect::<Result<_, _>>()?;
                (Select::Box([v[0].min(v[3]), v[1].min(v[4]), v[2].min(v[5])], [v[0].max(v[3]), v[1].max(v[4]), v[2].max(v[5])]), 7)
            }
            other => return Err(format!("unknown choice {other}")),
        };
        out.push(select);
        n += used;
        match words.get(n) {
            None => {}
            Some(w) if w.eq_ignore_ascii_case("and") => {
                n += 1;
                if n == words.len() {
                    return Err("nothing after and".to_string());
                }
            }
            Some(w) => return Err(format!("expected and, found {w}")),
        }
    }
    if out.is_empty() {
        return Err("nothing is chosen".to_string());
    }
    Ok(out)
}

/// Each triangle as (part, triangle number in the part).
fn triangles(mesh: &Mesh) -> Vec<(usize, usize)> {
    mesh.parts.iter().enumerate().flat_map(|(p, part)| (0..part.indices.len() / 3).map(move |t| (p, t))).collect()
}

fn corners(mesh: &Mesh, (p, t): (usize, usize)) -> [usize; 3] {
    let i = &mesh.parts[p].indices[t * 3..t * 3 + 3];
    [i[0] as usize, i[1] as usize, i[2] as usize]
}

/// The connected pieces of a mesh, largest first: corners at the same place join, so a
/// piece is not split along its texture seams. Each is a list of triangles.
pub fn pieces(mesh: &Mesh) -> Vec<Vec<(usize, usize)>> {
    let mut place: HashMap<[i64; 3], usize> = HashMap::new();
    let key = |v: V3| v.map(|c| (c * 1e5).round() as i64);
    let welded: Vec<usize> = mesh.positions.iter().map(|&v| { let n = place.len(); *place.entry(key(v)).or_insert(n) }).collect();
    let mut root: Vec<usize> = (0..place.len()).collect();
    fn find(root: &mut [usize], mut a: usize) -> usize {
        while root[a] != a {
            root[a] = root[root[a]];
            a = root[a];
        }
        a
    }
    let all = triangles(mesh);
    for &tri in &all {
        let [a, b, c] = corners(mesh, tri).map(|i| welded[i]);
        for (x, y) in [(a, b), (b, c)] {
            let (x, y) = (find(&mut root, x), find(&mut root, y));
            root[x] = y;
        }
    }
    let mut groups: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    for &tri in &all {
        let r = find(&mut root, welded[corners(mesh, tri)[0]]);
        groups.entry(r).or_default().push(tri);
    }
    let mut out: Vec<Vec<(usize, usize)>> = groups.into_values().collect();
    out.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
    out
}

/// The bone a vertex hangs on most.
fn heaviest(mesh: &Mesh, v: usize) -> Option<usize> {
    let (j, w) = (mesh.joints.get(v)?, mesh.weights.get(v)?);
    (0..8).filter(|&k| w[k] > 0).max_by_key(|&k| w[k]).map(|k| j[k] as usize)
}

/// Which triangles a choice takes, by part and triangle number.
pub fn choose(skin: &Skin, select: &[Select]) -> Result<Vec<Vec<bool>>, String> {
    let mesh = &skin.mesh;
    let mut chosen: Vec<Vec<bool>> = mesh.parts.iter().map(|p| vec![true; p.indices.len() / 3]).collect();
    for s in select {
        let keep: Box<dyn Fn((usize, usize)) -> bool> = match s {
            Select::All => Box::new(|_| true),
            Select::Material(m) => {
                let number = match m.parse::<u16>() {
                    Ok(n) => n,
                    Err(_) => skin.materials.iter().position(|x| x.eq_ignore_ascii_case(m)).ok_or_else(|| format!("no sub-material named {m}; the mesh has {}", skin.materials.join(", ")))? as u16,
                };
                Box::new(move |(p, _)| mesh.parts[p].material == number)
            }
            Select::Bone(name) => {
                let top = skin.skeleton.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no bone named {name}"))?;
                let under: Vec<bool> = (0..skin.skeleton.bones.len())
                    .map(|mut b| loop {
                        if b == top {
                            break true;
                        }
                        match skin.skeleton.bones[b].parent {
                            Some(p) => b = p as usize,
                            None => break false,
                        }
                    })
                    .collect();
                Box::new(move |tri| corners(mesh, tri).iter().all(|&v| heaviest(mesh, v).is_some_and(|b| under.get(b).copied().unwrap_or(false))))
            }
            Select::Box(lo, hi) => {
                let (lo, hi) = (*lo, *hi);
                Box::new(move |tri| {
                    let c = corners(mesh, tri).map(|i| mesh.positions[i]);
                    (0..3).all(|k| {
                        let m = (c[0][k] + c[1][k] + c[2][k]) / 3.0;
                        m >= lo[k] && m <= hi[k]
                    })
                })
            }
            Select::Piece(n) => {
                let all = pieces(mesh);
                let piece = all.get(*n).ok_or_else(|| format!("no piece {n}; the mesh has {}", all.len()))?;
                let mut inside: Vec<Vec<bool>> = mesh.parts.iter().map(|p| vec![false; p.indices.len() / 3]).collect();
                for &(p, t) in piece {
                    inside[p][t] = true;
                }
                Box::new(move |(p, t)| inside[p][t])
            }
        };
        for (p, part) in chosen.iter_mut().enumerate() {
            for (t, c) in part.iter_mut().enumerate() {
                *c = *c && keep((p, t));
            }
        }
    }
    Ok(chosen)
}

/// The mesh without the chosen triangles. Returns how many were taken away.
pub fn prune(mesh: &mut Mesh, chosen: &[Vec<bool>]) -> usize {
    let mut gone = 0;
    for (part, chosen) in mesh.parts.iter_mut().zip(chosen) {
        let kept: Vec<u32> = part.indices.chunks_exact(3).zip(chosen).filter(|(_, c)| !**c).flat_map(|(t, _)| t.iter().copied()).collect();
        gone += part.indices.len() / 3 - kept.len() / 3;
        part.indices = kept;
    }
    mesh.parts.retain(|p| !p.indices.is_empty());
    gone
}

/// The chosen triangles as a mesh of their own, with only the vertices they use.
pub fn take(mesh: &Mesh, chosen: &[Vec<bool>]) -> Mesh {
    let mut map: HashMap<u32, u32> = HashMap::new();
    let mut order: Vec<usize> = Vec::new();
    let mut parts: Vec<Part> = Vec::new();
    for (part, chosen) in mesh.parts.iter().zip(chosen) {
        let mut indices = Vec::new();
        for (t, _) in part.indices.chunks_exact(3).zip(chosen).filter(|(_, c)| **c) {
            for &i in t {
                let n = *map.entry(i).or_insert_with(|| {
                    order.push(i as usize);
                    (order.len() - 1) as u32
                });
                indices.push(n);
            }
        }
        if !indices.is_empty() {
            parts.push(Part { material: part.material, node: part.node, indices });
        }
    }
    let pick = |len: usize| len == mesh.positions.len();
    let copy = |v: &Vec<_>| order.iter().map(|&i| v[i]).collect();
    Mesh {
        positions: copy(&mesh.positions),
        uvs: if pick(mesh.uvs.len()) { order.iter().map(|&i| mesh.uvs[i]).collect() } else { Vec::new() },
        colors: if pick(mesh.colors.len()) { order.iter().map(|&i| mesh.colors[i]).collect() } else { Vec::new() },
        normals: if pick(mesh.normals.len()) { order.iter().map(|&i| mesh.normals[i]).collect() } else { Vec::new() },
        tangents: if pick(mesh.tangents.len()) { order.iter().map(|&i| mesh.tangents[i]).collect() } else { Vec::new() },
        bitangents: if pick(mesh.bitangents.len()) { order.iter().map(|&i| mesh.bitangents[i]).collect() } else { Vec::new() },
        joints: if pick(mesh.joints.len()) { order.iter().map(|&i| mesh.joints[i]).collect() } else { Vec::new() },
        weights: if pick(mesh.weights.len()) { order.iter().map(|&i| mesh.weights[i]).collect() } else { Vec::new() },
        parts,
    }
}

/// What adding a part did.
#[derive(Debug, Default, PartialEq)]
pub struct Added {
    pub vertices: usize,
    pub triangles: usize,
    /// Bones the receiving skeleton lacked, added to it.
    pub bones: Vec<String>,
    /// Sub-materials the receiving material list lacked, added to it, with their number in
    /// the part's own list.
    pub materials: Vec<(String, u16)>,
    /// The farthest any vertex moved, in metres, going from one skeleton's bones to the other's.
    pub moved: f32,
}

fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale3(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn normal3(a: V3) -> V3 {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l > 1e-12 { scale3(a, 1.0 / l) } else { a }
}

/// Give `to` each bone of `names` it lacks that `whole` has, with the bones above it that
/// `to` also lacks, as `whole` holds them; returns how many were given. A part added after
/// this is carried onto `whole`'s places for those bones.
pub fn take_bones(to: &mut Skeleton, whole: &Skeleton, names: &[&str]) -> usize {
    let find = |s: &Skeleton, name: &str| s.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let mut given = 0;
    for name in names {
        if find(to, name).is_some() {
            continue;
        }
        let Some(start) = find(whole, name) else { continue };
        let mut chain = Vec::new();
        let mut at = Some(start);
        let anchor = loop {
            let Some(x) = at else { break None };
            if let Some(t) = find(to, &whole.bones[x].name) {
                break Some(t);
            }
            chain.push(x);
            at = whole.bones[x].parent.map(|p| p as usize);
        };
        let Some(mut parent) = anchor else { continue };
        for &x in chain.iter().rev() {
            let bone = &whole.bones[x];
            let above = to.bones[parent].world;
            to.bones.push(Bone {
                name: bone.name.clone(),
                controller_id: bone.controller_id,
                limb_id: bone.limb_id,
                parent: Some(parent as u32),
                local: bone.local,
                world: Transform { rotation: unit(multiply(above.rotation, bone.local.rotation)), position: add3(above.position, rotate(above.rotation, bone.local.position)) },
            });
            parent = to.bones.len() - 1;
            given += 1;
        }
    }
    given
}

/// Add `part` (cut from `from`) to `to`. With `rebind`, each vertex is moved from where
/// `from`'s skeleton holds its bones to where `to`'s holds them.
pub fn add(to: &mut Skin, from: &Skin, part: &Mesh, rebind: bool) -> Result<Added, String> {
    if part.joints.len() != part.positions.len() || part.weights.len() != part.positions.len() {
        return Err("the added part has no bone weights".to_string());
    }
    let mut out = Added::default();
    // Each bone of `from` the part hangs on, as a bone of `to`.
    let find = |s: &Skeleton, name: &str| s.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let mut bone_map: HashMap<usize, usize> = HashMap::new();
    let mut used: Vec<usize> = part.joints.iter().zip(&part.weights).flat_map(|(j, w)| (0..8).filter(move |&k| w[k] > 0).map(move |k| j[k] as usize)).collect();
    used.sort_unstable();
    used.dedup();
    for b in used {
        if b >= from.skeleton.bones.len() {
            return Err(format!("the added part hangs on bone {b}, past its skeleton's {}", from.skeleton.bones.len()));
        }
        // The bone and those above it that `to` lacks, nearest the root first.
        let mut chain = Vec::new();
        let mut at = Some(b);
        let anchor = loop {
            let Some(x) = at else { break None };
            if let Some(&t) = bone_map.get(&x) {
                break Some(t);
            }
            if let Some(t) = find(&to.skeleton, &from.skeleton.bones[x].name) {
                bone_map.insert(x, t);
                break Some(t);
            }
            chain.push(x);
            at = from.skeleton.bones[x].parent.map(|p| p as usize);
        };
        let Some(mut parent) = anchor else {
            return Err(format!("the added part hangs on {}, and no bone above it is in the receiving skeleton", from.skeleton.bones[b].name));
        };
        for &x in chain.iter().rev() {
            let bone = &from.skeleton.bones[x];
            let above = to.skeleton.bones[parent].world;
            to.skeleton.bones.push(Bone {
                name: bone.name.clone(),
                controller_id: bone.controller_id,
                limb_id: bone.limb_id,
                parent: Some(parent as u32),
                local: bone.local,
                world: Transform { rotation: unit(multiply(above.rotation, bone.local.rotation)), position: add3(above.position, rotate(above.rotation, bone.local.position)) },
            });
            parent = to.skeleton.bones.len() - 1;
            bone_map.insert(x, parent);
            out.bones.push(bone.name.clone());
        }
    }
    // Each sub-material of the part, as a number in `to`'s list.
    let mut material_map: HashMap<u16, u16> = HashMap::new();
    for p in &part.parts {
        if material_map.contains_key(&p.material) {
            continue;
        }
        let name = from.materials.get(p.material as usize).cloned().unwrap_or_else(|| format!("material{}", p.material));
        let number = match to.materials.iter().position(|m| m.eq_ignore_ascii_case(&name)) {
            Some(n) => n,
            None => {
                to.materials.push(name.clone());
                out.materials.push((name, p.material));
                to.materials.len() - 1
            }
        };
        material_map.insert(p.material, number as u16);
    }
    // The vertices, carried from one skeleton's bones to the other's.
    let first = to.mesh.positions.len() as u32;
    let count = part.positions.len();
    let has_colours = !to.mesh.colors.is_empty() || !part.colors.is_empty();
    let before = to.mesh.positions.len();
    for v in 0..count {
        let (j, w) = (part.joints[v], part.weights[v]);
        let (mut p, mut n, mut t, mut bt) = ([0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]);
        for k in (0..8).filter(|&k| w[k] > 0) {
            let s = from.skeleton.bones[j[k] as usize].world;
            let d = to.skeleton.bones[bone_map[&(j[k] as usize)]].world;
            let turn = if rebind { unit(multiply(d.rotation, conjugate(s.rotation))) } else { [0.0, 0.0, 0.0, 1.0] };
            let weight = w[k] as f32 / 255.0;
            let moved = if rebind { add3(rotate(turn, sub3(part.positions[v], s.position)), d.position) } else { part.positions[v] };
            p = add3(p, scale3(moved, weight));
            if let Some(x) = part.normals.get(v) {
                n = add3(n, scale3(rotate(turn, *x), weight));
            }
            if let Some(x) = part.tangents.get(v) {
                t = add3(t, scale3(rotate(turn, [x[0], x[1], x[2]]), weight));
            }
            if let Some(x) = part.bitangents.get(v) {
                bt = add3(bt, scale3(rotate(turn, *x), weight));
            }
        }
        out.moved = out.moved.max({
            let d = sub3(p, part.positions[v]);
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
        });
        to.mesh.positions.push(p);
        if part.normals.get(v).is_some() {
            to.mesh.normals.push(normal3(n));
        }
        if let Some(x) = part.tangents.get(v) {
            let t = normal3(t);
            to.mesh.tangents.push([t[0], t[1], t[2], x[3]]);
        }
        if part.bitangents.get(v).is_some() {
            to.mesh.bitangents.push(normal3(bt));
        }
        to.mesh.uvs.push(part.uvs.get(v).copied().unwrap_or([0.0; 2]));
        let mut joints = [0u16; 8];
        for k in 0..8 {
            if w[k] > 0 {
                joints[k] = bone_map[&(j[k] as usize)] as u16;
            }
        }
        to.mesh.joints.push(joints);
        to.mesh.weights.push(w);
    }
    // Streams one side lacks are dropped, to be worked out again when the mesh is written.
    let total = before + count;
    if to.mesh.normals.len() != total {
        to.mesh.normals.clear();
    }
    if to.mesh.tangents.len() != total || to.mesh.bitangents.len() != total {
        to.mesh.tangents.clear();
        to.mesh.bitangents.clear();
    }
    // Colours: a vertex whose alpha is its sub-material's number (alpha = 255 - number, as
    // layered materials read it) keeps that rule under its new number; others are kept.
    if has_colours {
        let material_of = |mesh: &Mesh| {
            let mut m = vec![0u16; mesh.positions.len()];
            for part in &mesh.parts {
                for &i in &part.indices {
                    m[i as usize] = part.material;
                }
            }
            m
        };
        if to.mesh.colors.len() != before {
            let of = material_of(&to.mesh);
            to.mesh.colors = (0..before).map(|v| [255, 255, 255, crate::build::material_alpha(of[v])]).collect();
        }
        let of = material_of(part);
        for v in 0..count {
            let old = of[v];
            let new = material_map.get(&old).copied().unwrap_or(old);
            let c = part.colors.get(v).copied().unwrap_or([255, 255, 255, crate::build::material_alpha(old)]);
            let alpha = if c[3] == crate::build::material_alpha(old) { crate::build::material_alpha(new) } else { c[3] };
            to.mesh.colors.push([c[0], c[1], c[2], alpha]);
        }
    }
    for p in &part.parts {
        to.mesh.parts.push(Part { material: material_map[&p.material], node: 0, indices: p.indices.iter().map(|&i| i + first).collect() });
        out.triangles += p.indices.len() / 3;
    }
    out.vertices = count;
    Ok(out)
}

/// A line on each sub-material and on the largest connected pieces of a mesh.
pub fn list(skin: &Skin, most_pieces: usize) -> Vec<String> {
    let mesh = &skin.mesh;
    let name = |m: u16| skin.materials.get(m as usize).cloned().unwrap_or_else(|| "(no name)".to_string());
    let describe = |tris: &[(usize, usize)]| -> String {
        let mut vertices: Vec<usize> = tris.iter().flat_map(|&t| corners(mesh, t)).collect();
        vertices.sort_unstable();
        vertices.dedup();
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        let mut on: HashMap<usize, usize> = HashMap::new();
        for &v in &vertices {
            for k in 0..3 {
                lo[k] = lo[k].min(mesh.positions[v][k]);
                hi[k] = hi[k].max(mesh.positions[v][k]);
            }
            if let Some(b) = heaviest(mesh, v) {
                *on.entry(b).or_default() += 1;
            }
        }
        let mut bones: Vec<(usize, usize)> = on.into_iter().collect();
        bones.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let bones: Vec<String> = bones.iter().take(3).map(|&(b, n)| format!("{} {}%", skin.skeleton.bones.get(b).map_or("?", |x| x.name.as_str()), n * 100 / vertices.len().max(1))).collect();
        let on = if bones.is_empty() { String::new() } else { format!(", mostly on {}", bones.join(", ")) };
        format!("{} vertices, {} triangles, box {:.3} {:.3} {:.3} to {:.3} {:.3} {:.3}{on}", vertices.len(), tris.len(), lo[0], lo[1], lo[2], hi[0], hi[1], hi[2])
    };
    let all = triangles(mesh);
    let mut out = Vec::new();
    let mut materials: Vec<u16> = mesh.parts.iter().map(|p| p.material).collect();
    materials.sort_unstable();
    materials.dedup();
    for m in materials {
        let tris: Vec<(usize, usize)> = all.iter().copied().filter(|&(p, _)| mesh.parts[p].material == m).collect();
        out.push(format!("material {m} {}: {}", name(m), describe(&tris)));
    }
    let pieces = pieces(mesh);
    out.push(format!("{} connected pieces{}", pieces.len(), if pieces.len() > most_pieces { format!(", the {most_pieces} largest:") } else { ":".to_string() }));
    for (n, piece) in pieces.iter().take(most_pieces).enumerate() {
        let mut ms: Vec<u16> = piece.iter().map(|&(p, _)| mesh.parts[p].material).collect();
        ms.sort_unstable();
        ms.dedup();
        out.push(format!("piece {n} (material {}): {}", ms.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", "), describe(piece)));
    }
    out
}

/// A chain of bones put along a strand (a braid, a lock of hair, a cable).
#[derive(Debug, Clone, PartialEq)]
pub struct Chain {
    /// The bones, root first.
    pub bones: Vec<String>,
    /// Each bone's length, to the next joint.
    pub lengths: Vec<f32>,
    /// The vertices that now hang on the chain.
    pub vertices: usize,
    /// Smaller pieces (beads, rings) carried by this strand.
    pub beads: usize,
}

/// A strand's vertices with their distance along it from its root, as a share of its length.
fn along(mesh: &Mesh, tris: &[(usize, usize)], root_at: V3) -> (Vec<usize>, HashMap<usize, f32>) {
    let key = |v: V3| v.map(|c| (c * 2000.0).round() as i64);
    let mut place: HashMap<[i64; 3], usize> = HashMap::new();
    let mut verts: Vec<usize> = tris.iter().flat_map(|&tri| corners(mesh, tri)).collect();
    verts.sort_unstable();
    verts.dedup();
    let welded: HashMap<usize, usize> = verts.iter().map(|&v| { let n = place.len(); (v, *place.entry(key(mesh.positions[v])).or_insert(n)) }).collect();
    let mut spot = vec![[0.0f32; 3]; place.len()];
    for &v in &verts {
        spot[welded[&v]] = mesh.positions[v];
    }
    let mut next: Vec<Vec<(usize, f32)>> = vec![Vec::new(); place.len()];
    for &tri in tris {
        let c = corners(mesh, tri).map(|i| welded[&i]);
        for (a, b) in [(c[0], c[1]), (c[1], c[2]), (c[2], c[0])] {
            let d = length3(sub3(spot[a], spot[b]));
            next[a].push((b, d));
            next[b].push((a, d));
        }
    }
    // Distances over the mesh from the corners nearest the root.
    let nearest = (0..spot.len()).map(|i| length3(sub3(spot[i], root_at))).fold(f32::MAX, f32::min);
    let mut far = vec![f32::MAX; spot.len()];
    let mut heap = std::collections::BinaryHeap::new();
    for i in 0..spot.len() {
        if length3(sub3(spot[i], root_at)) <= nearest + 0.005 {
            far[i] = 0.0;
            heap.push((std::cmp::Reverse(0u32), i));
        }
    }
    while let Some((std::cmp::Reverse(d), i)) = heap.pop() {
        let d = f32::from_bits(d);
        if d > far[i] {
            continue;
        }
        for &(j, step) in &next[i] {
            let e = d + step;
            if e < far[j] {
                far[j] = e;
                heap.push((std::cmp::Reverse(e.to_bits()), j));
            }
        }
    }
    let most = far.iter().copied().filter(|d| d.is_finite() && *d < f32::MAX).fold(0.0f32, f32::max).max(1e-6);
    let share = verts.iter().map(|&v| (v, (far[welded[&v]].min(most) / most).clamp(0.0, 1.0))).collect();
    (verts, share)
}

fn length3(a: V3) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot3(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Put a chain of `count` bones along each strand of the chosen triangles, hung from bone
/// `on`, and hang the strand's vertices on it. A strand is a connected piece at least half
/// as large as the largest chosen; smaller pieces (beads) go with the strand they are
/// nearest. A chain runs from the strand's corner nearest `on` to its farthest, its joints
/// on the strand's middle line, measured along the mesh. Each vertex is shared between the
/// two bones nearest it along the strand; the first half bone shares with `on`. Each bone's
/// x axis runs along the strand and its y axis across the body (+x as far as it can), as
/// pendulum hinges want it. Bones are named `<prefix><strand>_<nn>`.
pub fn chains(skin: &mut Skin, chosen: &[Vec<bool>], on: usize, count: usize, prefix: &str) -> Result<Vec<Chain>, String> {
    if count == 0 || count > 64 {
        return Err("a chain has 1 to 64 bones".to_string());
    }
    let parent = skin.skeleton.bones.get(on).ok_or_else(|| format!("bone {on} is past the skeleton"))?.world;
    let groups: Vec<Vec<(usize, usize)>> = pieces(&skin.mesh)
        .into_iter()
        .map(|p| p.into_iter().filter(|&(part, tri)| chosen.get(part).and_then(|c| c.get(tri)).copied().unwrap_or(false)).collect::<Vec<_>>())
        .filter(|p| !p.is_empty())
        .collect();
    let size = |p: &Vec<(usize, usize)>| p.len();
    let big = groups.iter().map(size).max().ok_or("the choice takes no triangles")?;
    let (strands, beads): (Vec<_>, Vec<_>) = groups.into_iter().partition(|p| size(p) * 2 > big);
    let mut out = Vec::new();
    let mut lines: Vec<Vec<V3>> = Vec::new();
    let mut members: Vec<Vec<(usize, f32)>> = Vec::new();
    for tris in &strands {
        let (verts, share) = along(&skin.mesh, tris, parent.position);
        // Joints at even shares along the strand: the middle of the corners near each.
        let mut joints = Vec::new();
        for k in 0..=count {
            let at = k as f32 / count as f32;
            // The ends take only the corners at them, so they are not drawn inward.
            let reach = if k == 0 || k == count { 0.15 / count as f32 } else { 0.5 / count as f32 };
            let near: Vec<V3> = verts.iter().filter(|v| (share[v] - at).abs() <= reach).map(|&v| skin.mesh.positions[v]).collect();
            if near.is_empty() {
                joints.push(None);
            } else {
                let n = near.len() as f32;
                joints.push(Some(near.iter().fold([0.0; 3], |s, p| add3(s, scale3(*p, 1.0 / n)))));
            }
        }
        // A share with no corners near it takes the joints either side of it.
        let known: Vec<(usize, V3)> = joints.iter().enumerate().filter_map(|(k, j)| j.map(|j| (k, j))).collect();
        if known.len() < 2 {
            return Err("a strand is too small to put bones along".to_string());
        }
        let line: Vec<V3> = (0..=count)
            .map(|k| match joints[k] {
                Some(j) => j,
                None => {
                    let before = known.iter().rev().find(|(i, _)| *i < k).unwrap_or(&known[0]);
                    let after = known.iter().find(|(i, _)| *i > k).unwrap_or(&known[known.len() - 1]);
                    let t = if after.0 == before.0 { 0.0 } else { (k - before.0) as f32 / (after.0 - before.0) as f32 };
                    add3(before.1, scale3(sub3(after.1, before.1), t))
                }
            })
            .collect();
        members.push(verts.iter().map(|&v| (v, share[&v])).collect());
        lines.push(line);
    }
    // Each bead goes with the strand whose line passes nearest its middle, at that share.
    let mut bead_count = vec![0usize; lines.len()];
    for tris in &beads {
        let mut verts: Vec<usize> = tris.iter().flat_map(|&tri| corners(&skin.mesh, tri)).collect();
        verts.sort_unstable();
        verts.dedup();
        let n = verts.len() as f32;
        let middle = verts.iter().fold([0.0; 3], |s, &v| add3(s, scale3(skin.mesh.positions[v], 1.0 / n)));
        let mut best = (f32::MAX, 0usize, 0.0f32);
        for (s, line) in lines.iter().enumerate() {
            for k in 0..count {
                let (a, b) = (line[k], line[k + 1]);
                let ab = sub3(b, a);
                let t = (dot3(sub3(middle, a), ab) / dot3(ab, ab).max(1e-12)).clamp(0.0, 1.0);
                let d = length3(sub3(middle, add3(a, scale3(ab, t))));
                if d < best.0 {
                    best = (d, s, (k as f32 + t) / count as f32);
                }
            }
        }
        bead_count[best.1] += 1;
        members[best.1].extend(verts.iter().map(|&v| (v, best.2)));
    }
    for (s, line) in lines.iter().enumerate() {
        let first = skin.skeleton.bones.len();
        let mut names = Vec::new();
        let mut lengths = Vec::new();
        for k in 0..count {
            let x = normal3(sub3(line[k + 1], line[k]));
            let across = if x[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let y = normal3(sub3(across, scale3(x, dot3(across, x))));
            let z = cross3(x, y);
            let world = Transform { rotation: crate::skeleton::rotation_from_axes(x, y, z), position: line[k] };
            let above = if k == 0 { on } else { first + k - 1 };
            let up = skin.skeleton.bones[above].world;
            let back = conjugate(up.rotation);
            let local = Transform { rotation: unit(multiply(back, world.rotation)), position: rotate(back, sub3(world.position, up.position)) };
            let name = format!("{prefix}{}_{k:02}", s + 1);
            if skin.skeleton.bones.iter().any(|b| b.name.eq_ignore_ascii_case(&name)) {
                return Err(format!("the skeleton already has a bone {name}"));
            }
            skin.skeleton.bones.push(Bone { name: name.clone(), controller_id: crate::crc::crc32(name.as_bytes()), limb_id: crate::crc::crc32(name.to_ascii_lowercase().as_bytes()), parent: Some(above as u32), local, world });
            names.push(name);
            lengths.push(length3(sub3(line[k + 1], line[k])));
        }
        // Each vertex on the two bones nearest it along the strand: bone k is whole at its
        // middle, share (k + 0.5) / count, and shares the way to the next middle.
        for &(v, f) in &members[s] {
            let t = f * count as f32 - 0.5;
            let (pair, further) = if t < 0.0 {
                ((on, first), 1.0 + t)
            } else if t >= (count - 1) as f32 {
                ((first + count - 1, first + count - 1), 1.0)
            } else {
                let k = t.floor() as usize;
                ((first + k, first + k + 1), t - k as f32)
            };
            let far = (further * 255.0).round().clamp(0.0, 255.0) as u8;
            let mut joints = [0u16; 8];
            let mut weights = [0u8; 8];
            joints[0] = pair.1 as u16;
            weights[0] = far;
            if far < 255 {
                joints[1] = pair.0 as u16;
                weights[1] = 255 - far;
            }
            if far == 0 {
                joints = [pair.0 as u16, 0, 0, 0, 0, 0, 0, 0];
                weights = [255, 0, 0, 0, 0, 0, 0, 0];
            }
            skin.mesh.joints[v] = joints;
            skin.mesh.weights[v] = weights;
        }
        out.push(Chain { bones: names, lengths, vertices: members[s].len(), beads: bead_count[s] });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bones_are_taken_from_a_whole_skeleton_with_those_above_them() {
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let mut to = Skeleton::from_world(&[("Root".to_string(), None, at([0.0, 0.0, 0.0]))]).unwrap();
        let whole = Skeleton::from_world(&[
            ("Root".to_string(), None, at([0.0, 0.0, 0.0])),
            ("Spine".to_string(), Some(0), at([0.0, 0.0, 1.0])),
            ("Arm".to_string(), Some(1), at([0.3, 0.0, 1.4])),
        ])
        .unwrap();
        assert_eq!(take_bones(&mut to, &whole, &["arm", "Missing", "Root"]), 2);
        let names: Vec<&str> = to.bones.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Root", "Spine", "Arm"]);
        assert_eq!((to.bones[2].parent, to.bones[2].world.position), (Some(1), [0.3, 0.0, 1.4]));
    }

    #[test]
    fn a_strand_gets_a_chain_down_its_middle_and_hangs_on_it() {
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let skeleton = Skeleton::from_world(&[("Root".to_string(), None, at([0.0, 0.0, 0.0])), ("Head".to_string(), Some(0), at([0.0, 0.0, 1.6]))]).unwrap();
        // A ribbon 4 cm wide hanging from 1.6 m down to 1.0 m behind the head, in 24 rows,
        // and a small bead beside its lower half.
        let mut mesh = Mesh::default();
        let mut indices = Vec::new();
        for row in 0..=24 {
            let z = 1.6 - 0.6 * row as f32 / 24.0;
            for x in [-0.02, 0.02] {
                mesh.positions.push([x, -0.1, z]);
            }
            if row > 0 {
                let b = (row * 2) as u32;
                indices.extend([b - 2, b - 1, b + 1, b - 2, b + 1, b]);
            }
        }
        let bead = mesh.positions.len() as u32;
        for p in [[0.03, -0.1, 1.2], [0.04, -0.1, 1.2], [0.035, -0.1, 1.21]] {
            mesh.positions.push(p);
        }
        indices.extend([bead, bead + 1, bead + 2]);
        let n = mesh.positions.len();
        mesh.normals = vec![[0.0, -1.0, 0.0]; n];
        mesh.uvs = vec![[0.0, 0.0]; n];
        mesh.joints = vec![[1, 0, 0, 0, 0, 0, 0, 0]; n];
        mesh.weights = vec![[255, 0, 0, 0, 0, 0, 0, 0]; n];
        mesh.parts.push(Part { material: 0, node: 0, indices });
        let mut skin = Skin { mesh, skeleton, materials: vec!["hair".into()] };
        let chosen = choose(&skin, &[Select::All]).unwrap();
        let made = chains(&mut skin, &chosen, 1, 4, "Braid").unwrap();
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].bones, ["Braid1_00", "Braid1_01", "Braid1_02", "Braid1_03"]);
        assert_eq!((made[0].beads, made[0].vertices), (1, 53));
        for l in &made[0].lengths {
            assert!((l - 0.15).abs() < 0.02, "{:?}", made[0].lengths);
        }
        let first = &skin.skeleton.bones[2];
        assert_eq!(first.parent, Some(1));
        assert!((first.world.position[2] - 1.6).abs() < 0.03 && (first.world.position[1] + 0.1).abs() < 1e-4, "{:?}", first.world.position);
        // x runs down the strand, y across the body.
        let x = rotate(first.world.rotation, [1.0, 0.0, 0.0]);
        let y = rotate(first.world.rotation, [0.0, 1.0, 0.0]);
        assert!(x[2] < -0.99 && y[0] > 0.99, "{x:?} {y:?}");
        // The top shares with Head; the middle of the second bone is whole on it; the tip is
        // whole on the last bone; the bead hangs where it sits.
        assert_eq!((skin.mesh.joints[0][..2].to_vec(), skin.mesh.weights[0][..2].to_vec()), (vec![2, 1], vec![128, 127]));
        let middle = (0..n).find(|&v| (skin.mesh.positions[v][2] - (1.6 - 0.225)).abs() < 1e-4).unwrap();
        // (Distance over the mesh's edges runs a little longer than straight down.)
        let on_second = (0..2).find(|&k| skin.mesh.joints[middle][k] == 3).map_or(0, |k| skin.mesh.weights[middle][k]);
        assert!(on_second >= 200, "{:?} {:?}", skin.mesh.joints[middle], skin.mesh.weights[middle]);
        assert_eq!((skin.mesh.joints[48][0], skin.mesh.weights[48][0]), (5, 255));
        assert!(skin.mesh.joints[bead as usize][..2].iter().all(|&j| j == 4 || j == 5), "{:?}", skin.mesh.joints[bead as usize]);
        assert!(skin.skeleton.problems().is_empty());
        // The same names again are refused.
        assert!(chains(&mut skin, &chosen, 1, 4, "Braid").is_err());
    }

    /// Two bones (Root, Head) and a quad on each, the second split from the first.
    fn skin(head_at: V3) -> Skin {
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let skeleton = Skeleton::from_world(&[("Root".to_string(), None, at([0.0; 3])), ("Head".to_string(), Some(0), at(head_at))]).unwrap();
        let quad = |o: V3| [o, add3(o, [0.1, 0.0, 0.0]), add3(o, [0.1, 0.0, 0.1]), add3(o, [0.0, 0.0, 0.1])];
        let positions: Vec<V3> = quad([0.0, 0.0, 0.0]).into_iter().chain(quad(head_at)).collect();
        let mesh = Mesh {
            normals: vec![[0.0, -1.0, 0.0]; 8],
            uvs: vec![[0.0; 2]; 8],
            joints: (0..8).map(|v| [if v < 4 { 0 } else { 1 }, 0, 0, 0, 0, 0, 0, 0]).collect(),
            weights: vec![[255, 0, 0, 0, 0, 0, 0, 0]; 8],
            parts: vec![Part { material: 0, node: 0, indices: vec![0, 1, 2, 0, 2, 3] }, Part { material: 1, node: 0, indices: vec![4, 5, 6, 4, 6, 7] }],
            positions,
            ..Mesh::default()
        };
        Skin { mesh, skeleton, materials: vec!["body".to_string(), "mouth".to_string()] }
    }

    #[test]
    fn choices_read_and_join() {
        assert_eq!(parse_select(&["material", "mouth", "and", "bone", "Head"]).unwrap(), [Select::Material("mouth".into()), Select::Bone("Head".into())]);
        assert_eq!(parse_select(&["box", "1", "0", "0", "0", "1", "1"]).unwrap(), [Select::Box([0.0, 0.0, 0.0], [1.0, 1.0, 1.0])]);
        assert!(parse_select(&["material", "a", "bone"]).unwrap_err().contains("expected and"));
        let s = skin([0.0, 0.0, 1.0]);
        assert_eq!(pieces(&s.mesh).len(), 2);
        assert_eq!(choose(&s, &[Select::Bone("Head".into())]).unwrap(), [vec![false, false], vec![true, true]]);
        assert_eq!(choose(&s, &[Select::Material("1".into())]).unwrap(), [vec![false, false], vec![true, true]]);
        assert_eq!(choose(&s, &[Select::Box([-1.0, -1.0, -1.0], [1.0, 1.0, 0.5])]).unwrap(), [vec![true, true], vec![false, false]]);
        assert!(choose(&s, &[Select::Material("teeth".into())]).unwrap_err().contains("body, mouth"));
    }

    #[test]
    fn a_mouth_is_swapped_for_another_heads_and_lands_in_this_head() {
        // The receiving figure's head is at 1.0; the giving figure's at 0.8, and its mouth
        // hangs on a jaw this skeleton lacks.
        let mut to = skin([0.0, 0.0, 1.0]);
        let mut from = skin([0.0, 0.0, 0.8]);
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        from.skeleton = Skeleton::from_world(&[("Root".to_string(), None, at([0.0; 3])), ("Head".to_string(), Some(0), at([0.0, 0.0, 0.8])), ("Jaw".to_string(), Some(1), at([0.0, 0.05, 0.78]))]).unwrap();
        for v in 4..8 {
            from.mesh.joints[v] = [2, 1, 0, 0, 0, 0, 0, 0];
            from.mesh.weights[v] = [200, 55, 0, 0, 0, 0, 0, 0];
        }
        from.materials = vec!["skin".to_string(), "teeth".to_string()];
        from.mesh.colors = vec![[10, 20, 30, 254]; 8];
        // Prune this mouth, take the other.
        let chosen = choose(&to, &[Select::Material("mouth".into())]).unwrap();
        let gone = prune(&mut to.mesh, &chosen);
        assert_eq!(gone, 2);
        let part = take(&from.mesh, &choose(&from, &[Select::Bone("Jaw".into())]).unwrap());
        assert_eq!((part.positions.len(), part.parts.len()), (4, 1));
        let done = add(&mut to, &from, &part, true).unwrap();
        assert_eq!(done.bones, ["Jaw"]);
        assert_eq!(done.materials, [("teeth".to_string(), 1)]);
        assert_eq!((done.vertices, done.triangles), (4, 2));
        // The jaw sits under this head where it sat under the other's, and the mouth with it.
        let jaw = to.skeleton.bones.iter().position(|b| b.name == "Jaw").unwrap();
        assert_eq!(to.skeleton.bones[jaw].parent, Some(1));
        assert!((to.skeleton.bones[jaw].world.position[2] - 0.98).abs() < 1e-5);
        assert!((to.mesh.positions[8][2] - 1.0).abs() < 1e-5, "{:?}", to.mesh.positions[8]);
        assert!((done.moved - 0.2).abs() < 1e-5);
        // Its triangles name the new sub-material, its corners the new bone numbers, and the
        // alpha that held the old sub-material's number holds the new one.
        assert_eq!(to.materials, ["body", "mouth", "teeth"]);
        assert_eq!(to.mesh.parts.last().unwrap().material, 2);
        assert_eq!(to.mesh.joints[8][0] as usize, jaw);
        assert_eq!(to.mesh.colors[8], [10, 20, 30, 253]);
        assert_eq!(to.mesh.colors[0], [255, 255, 255, 255]);
        // And the result writes as a skin.
        crate::build::skin_files(&to.mesh, &to.skeleton, "test").unwrap();
    }
}
