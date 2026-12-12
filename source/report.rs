//! The two commands' work: describing one file, and round-tripping a folder.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::anim::{ClipData, ClipIndex};
use crate::bytes::Result;
use crate::container::Container;
use crate::geometry::Geometry;
use crate::mesh::{Images, Mesh};
use crate::material::{MaterialName, MeshInfo, Slot};
use crate::names::{chunk, stream};
use crate::nodes::{ExportFlags, LodDistance, NodeTree};
use crate::skeleton::Skeleton;

/// File extensions that hold an `#ivo` container.
pub const EXTENSIONS: [&str; 8] = ["cgf", "cgfm", "cga", "cgam", "skin", "skinm", "chr", "dba"];

/// File extensions that hold binary XML.
pub const XML_EXTENSIONS: [&str; 3] = ["mtl", "cdf", "chrparams"];

/// A chunk decoded into fields: what it writes back to, and what is wrong inside it.
struct Decoded {
    written: Vec<u8>,
    problems: Vec<String>,
}

/// Decode a chunk whose layout this library knows. `None` for the kinds it carries as bytes.
fn decode(kind: u32, data: &[u8]) -> Option<Result<Decoded>> {
    match kind {
        chunk::GEOMETRY => {
            Some(Geometry::parse(data).map(|g| Decoded { written: g.write(), problems: g.problems() }))
        }
        chunk::COMPILED_BONES => {
            Some(Skeleton::parse(data).map(|s| Decoded { written: s.write(), problems: s.problems() }))
        }
        chunk::MATERIAL_NAME => Some(MaterialName::parse(data).and_then(|m| Ok(Decoded { written: m.write()?, problems: Vec::new() }))),
        chunk::EXPORT_FLAGS => {
            Some(ExportFlags::parse(data).map(|c| Decoded { written: c.write(), problems: Vec::new() }))
        }
        chunk::LOD_DISTANCE => {
            Some(LodDistance::parse(data).map(|c| Decoded { written: c.write(), problems: Vec::new() }))
        }
        chunk::NODE_MESH_COMBOS => {
            Some(NodeTree::parse(data).map(|c| Decoded { written: c.write(), problems: c.problems() }))
        }
        chunk::MESH_INFO => {
            Some(MeshInfo::parse(data).map(|m| Decoded { written: m.write(), problems: Vec::new() }))
        }
        chunk::CLIP_DATA => Some(ClipData::parse(data).and_then(|c| Ok(Decoded { written: c.write()?, problems: c.problems() }))),
        chunk::CLIP_INDEX => Some(ClipIndex::parse(data).map(|c| Decoded { written: c.write(), problems: Vec::new() })),
        _ => None,
    }
}

/// Describe one container file as text.
pub fn inspect(path: &Path) -> io::Result<String> {
    let data = fs::read(path)?;
    let mut out = String::new();
    let _ = writeln!(out, "{}: {} bytes", path.display(), data.len());
    let container = match Container::parse(&data) {
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(out, "  cannot read: {e}");
            return Ok(out);
        }
    };
    let _ = writeln!(out, "  container version 0x{:X}, {} chunks", container.version, container.chunks.len());
    for c in &container.chunks {
        let _ = writeln!(
            out,
            "  chunk 0x{:08X} {:<18} v0x{:X}  offset {:>9}  {:>9} bytes",
            c.kind,
            chunk::name(c.kind),
            c.version,
            c.offset,
            c.data.len()
        );
        match c.kind {
            chunk::GEOMETRY => match Geometry::parse(&c.data) {
                Ok(g) => describe_geometry(&mut out, &g),
                Err(e) => {
                    let _ = writeln!(out, "    cannot read: {e}");
                }
            },
            chunk::COMPILED_BONES => match Skeleton::parse(&c.data) {
                Ok(s) => describe_skeleton(&mut out, &s),
                Err(e) => {
                    let _ = writeln!(out, "    cannot read: {e}");
                }
            },
            chunk::MATERIAL_NAME => match MaterialName::parse(&c.data) {
                Ok(m) => {
                    let _ = writeln!(out, "    material file {:?}, slots {}", m.name, slot_text(&m.slots));
                }
                Err(e) => {
                    let _ = writeln!(out, "    cannot read: {e}");
                }
            },
            chunk::NODE_MESH_COMBOS => match NodeTree::parse(&c.data) {
                Ok(t) => {
                    for (i, n) in t.nodes.iter().enumerate() {
                        let parent = n.parent.map_or("-".to_string(), |p| p.to_string());
                        let name = n.name.lines().next().unwrap_or("");
                        let _ = writeln!(out, "    node {i} parent {parent} kind {} {name}", n.kind);
                    }
                    let _ = writeln!(out, "    materials {:?}", t.materials);
                }
                Err(e) => {
                    let _ = writeln!(out, "    cannot read: {e}");
                }
            },
            chunk::LOD_DISTANCE => match LodDistance::parse(&c.data) {
                Ok(l) => {
                    let _ = writeln!(out, "    count {}, distances {:?}", l.count, l.distances);
                }
                Err(e) => {
                    let _ = writeln!(out, "    cannot read: {e}");
                }
            },
            chunk::MESH_INFO => match MeshInfo::parse(&c.data) {
                Ok(m) => {
                    let _ = writeln!(
                        out,
                        "    {} vertices, {} indices, {} submeshes, box {:?} to {:?}, slots {}",
                        m.vertex_count,
                        m.index_count,
                        m.submesh_count,
                        m.min,
                        m.max,
                        slot_text(&m.slots)
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "    cannot read: {e}");
                }
            },
            chunk::CLIP_INDEX => match ClipIndex::parse(&c.data) {
                Ok(index) => {
                    for (i, clip) in index.clips.iter().enumerate() {
                        let _ = writeln!(
                            out,
                            "    clip {i}: frames 0 to {} at {} per second, {} bones, {}",
                            clip.end_frame, clip.fps, clip.controllers, clip.name
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "    cannot read: {e}");
                }
            },
            chunk::CLIP_DATA => match ClipData::parse(&c.data) {
                Ok(data) => {
                    let _ = writeln!(out, "    {} clips, {} blobs of key data", data.clips.len(), data.blobs.len());
                    for (i, clip) in data.clips.iter().enumerate() {
                        let turning = clip.controllers.iter().filter(|c| c.rotation.is_some()).count();
                        let moving = clip.controllers.iter().filter(|c| c.position.is_some()).count();
                        let keys: usize = clip
                            .controllers
                            .iter()
                            .flat_map(|c| [&c.rotation, &c.position])
                            .flatten()
                            .map(|t| t.count as usize)
                            .sum();
                        let _ = writeln!(
                            out,
                            "    clip {i}: {} bones, {turning} with rotation keys, {moving} with position keys, {keys} keys",
                            clip.controllers.len()
                        );
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "    cannot read: {e}");
                }
            },
            _ => {}
        }
    }
    Ok(out)
}

fn slot_text(slots: &[Slot]) -> String {
    let ids: Vec<String> = slots.iter().map(|s| s.material.to_string()).collect();
    format!("[{}]", ids.join(", "))
}

fn describe_geometry(out: &mut String, g: &Geometry) {
    let _ = writeln!(
        out,
        "    {} vertices, {} indices, {} submeshes, flags {} / {}, vertex format 0x{:X}",
        g.vertex_count,
        g.index_count,
        g.submeshes.len(),
        g.flags,
        g.flags2,
        g.vertex_format
    );
    let _ = writeln!(out, "    model box {:?} to {:?}", g.model_min, g.model_max);
    let _ = writeln!(out, "    scale box {:?} to {:?}", g.scale_min, g.scale_max);
    for (i, s) in g.submeshes.iter().enumerate() {
        let _ = writeln!(
            out,
            "    submesh {i}: material {}, node {}, indices {}+{}, vertices {}+{}, page base {}",
            s.material, s.node, s.first_index, s.index_count, s.first_vertex, s.vertex_count, s.page_base
        );
    }
    if !g.extra.is_empty() {
        let _ = writeln!(out, "    {} extra words", g.extra.len());
    }
    for s in &g.streams {
        let _ = writeln!(
            out,
            "    stream 0x{:08X} {:<12} {} x {} bytes",
            s.tag,
            stream::name(s.tag),
            s.count(),
            s.element_size
        );
    }
    for problem in g.problems() {
        let _ = writeln!(out, "    PROBLEM {problem}");
    }
    match Mesh::decode(g) {
        Ok(mesh) => {
            if let Some((min, max)) = mesh.bounds() {
                let _ = writeln!(out, "    decoded positions span {min:?} to {max:?}");
            }
            if let Some(share) = mesh.normal_agreement() {
                let _ = writeln!(out, "    normals on the face side: {:.1}%", share * 100.0);
            }
            let skinned = if mesh.joints.is_empty() { "not skinned" } else { "skinned" };
            let _ = writeln!(out, "    {} normals, {skinned}", mesh.normals.len());
        }
        Err(e) => {
            let _ = writeln!(out, "    cannot decode vertices: {e}");
        }
    }
}

fn describe_skeleton(out: &mut String, s: &Skeleton) {
    let _ = writeln!(out, "    {} bones", s.bones.len());
    for (i, b) in s.bones.iter().enumerate() {
        let parent = b.parent.map_or("-".to_string(), |p| p.to_string());
        let _ = writeln!(
            out,
            "    bone {i:>3} parent {parent:>3} id 0x{:08X}  {:<40} at {:?}",
            b.controller_id, b.name, b.world.position
        );
    }
    for problem in s.problems() {
        let _ = writeln!(out, "    PROBLEM {problem}");
    }
}

/// What `export_glb` wrote.
#[derive(Debug)]
pub struct Exported {
    pub vertices: usize,
    pub triangles: usize,
    pub bones: usize,
    /// How far the exported bounds are from the stored model box, in metres.
    pub box_error: f32,
    pub bytes: usize,
    /// Animation clips that move at least one of the model's bones.
    pub clips: usize,
}

/// The clips of an animation database, named by the index beside them.
pub fn read_motions(path: &Path) -> io::Result<Vec<crate::glb::Motion>> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let file = Container::parse(&fs::read(path)?).map_err(|e| bad(e.to_string()))?;
    if let Some(single) = file.find(chunk::SINGLE_CLIP) {
        // A single-clip file: named by the file, its frames a second in its facts chunk.
        let data = ClipData::parse_single(&single.data).map_err(|e| bad(e.to_string()))?;
        let fps = file.find(chunk::SINGLE_CLIP_INFO).and_then(|c| c.data.get(4..6)).map_or(30.0, |b| u16::from_le_bytes([b[0], b[1]]) as f32);
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("clip").to_string();
        return Ok(vec![crate::glb::Motion { name, fps, bones: data.keys(0).map_err(|e| bad(e.message))? }]);
    }
    let data = file.find(chunk::CLIP_DATA).ok_or_else(|| bad("no clip data chunk".to_string()))?;
    let data = ClipData::parse(&data.data).map_err(|e| bad(e.to_string()))?;
    let index = match file.find(chunk::CLIP_INDEX) {
        Some(c) => ClipIndex::parse(&c.data).map_err(|e| bad(e.to_string()))?,
        None => ClipIndex::default(),
    };
    (0..data.clips.len())
        .map(|i| {
            let entry = index.clips.get(i);
            let name = entry
                .and_then(|e| Path::new(&e.name).file_stem().and_then(|s| s.to_str()).map(str::to_string))
                .unwrap_or_else(|| format!("clip_{i}"));
            let fps = entry.map_or(30.0, |e| e.fps as f32);
            Ok(crate::glb::Motion { name, fps, bones: data.keys(i).map_err(|e| bad(format!("clip {i}: {}", e.message)))? })
        })
        .collect()
}

/// What fitting the clips of animation files to a mesh's feet did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FitClips {
    pub files: Vec<PathBuf>,
    pub clips: usize,
    /// Clips in which a foot was raised.
    pub changed: usize,
    /// The lowest point a foot reached, in metres from the ground, before and after.
    pub before: f32,
    pub after: f32,
    /// The clip that went lowest before.
    pub worst: String,
    /// Clips left as they are because they are not on level ground.
    pub sloped: usize,
    /// Clips left as they are because they are laid over another clip (their names end in `_add` or `_additive`):
    /// their keys are changes to a pose, not a pose.
    pub overlays: usize,
    /// Clips in which a foot still passes more than a millimetre below the ground: the
    /// clip's name, and the lowest point before and after.
    pub left: Vec<(String, f32, f32)>,
    /// A line on each helper bone keyed by a rule from the skeleton's own clips.
    pub rules: Vec<String>,
    /// A line on each own clip played back with its helper bones keyed by rule instead of
    /// by the clip: how far the mesh is from the clip as made.
    pub replayed: Vec<String>,
    /// For clips carried from a skeleton of other anatomy (`made_for`): a line on how far
    /// in front of the chest each hand is on average, on the clip's own figure and fitted.
    pub arms: Vec<String>,
}

/// Play each of a skeleton's own clips back with its helper bones keyed by rule instead of
/// by the clip, and measure how far the whole mesh is from the clip as made, three ways:
/// with the rules from every clip, with rules worked out without the clip being played
/// (what a clip from elsewhere gets), and with the helper bones held still at rest.
fn replay_own_clips(mesh: &Mesh, skeleton: &Skeleton, real: &[bool], own: &[crate::glb::Motion], learned: &crate::follow::Learned, held: &[crate::anim::BoneKeys]) -> Vec<String> {
    use crate::footing::{pose, tracks};
    use crate::skeleton::{conjugate, multiply, rotate};
    let ruled: Vec<u32> = learned.rules.iter().map(|r| skeleton.bones[r.bone].controller_id).collect();
    let skinned = |world: &[crate::skeleton::Transform]| -> Vec<[f32; 3]> {
        // Each bone's move from where the mesh was bound to it.
        let moves: Vec<([f32; 4], [f32; 3])> = skeleton
            .bones
            .iter()
            .zip(world)
            .map(|(b, w)| {
                let turn = multiply(w.rotation, conjugate(b.world.rotation));
                let shift = rotate(turn, b.world.position);
                (turn, [w.position[0] - shift[0], w.position[1] - shift[1], w.position[2] - shift[2]])
            })
            .collect();
        mesh.positions
            .iter()
            .enumerate()
            .map(|(v, p)| {
                let all: f32 = mesh.weights[v].iter().map(|w| *w as f32).sum();
                let mut out = [0.0f32; 3];
                for (joint, weight) in mesh.joints[v].iter().zip(&mesh.weights[v]).filter(|(_, w)| **w > 0) {
                    let (turn, shift) = &moves[*joint as usize];
                    let at = rotate(*turn, *p);
                    for k in 0..3 {
                        out[k] += (at[k] + shift[k]) * *weight as f32 / all.max(1.0);
                    }
                }
                out
            })
            .collect()
    };
    let mut lines = Vec::new();
    let mut totals = [(0.0f64, 0usize, 0.0f32); 3];
    for (n, clip) in own.iter().enumerate() {
        // Only clips that key the helper bones can say where they belong.
        if clip.bones.iter().filter(|b| ruled.contains(&b.bone)).count() < ruled.len() / 2 {
            continue;
        }
        let Some(last) = clip.bones.iter().flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0))).max() else { continue };
        let others: Vec<crate::glb::Motion> = own.iter().enumerate().filter(|(m, _)| *m != n).map(|(_, m)| m.clone()).collect();
        let without = crate::follow::learn(skeleton, real, &others);
        let mut bare = clip.clone();
        bare.bones.retain(|b| !ruled.contains(&b.bone));
        let mut still = bare.clone();
        for keys in held {
            if !still.bones.iter().any(|b| b.bone == keys.bone) {
                still.bones.push(keys.clone());
            }
        }
        let played = [crate::follow::apply(skeleton, learned, &bare, 2), crate::follow::apply(skeleton, &without, &bare, 2), still];
        let truth = tracks(skeleton, clip);
        let step = (last / 20).max(1) | 1;
        let mut parts = Vec::new();
        for (way, motion) in played.iter().enumerate() {
            let tr = tracks(skeleton, motion);
            let mut errors: Vec<f32> = Vec::new();
            for frame in (0..=last).step_by(step as usize) {
                let (a, b) = (skinned(&pose(skeleton, &truth, frame as f32)), skinned(&pose(skeleton, &tr, frame as f32)));
                errors.extend(a.iter().zip(&b).map(|(p, q)| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()));
            }
            if errors.is_empty() {
                continue;
            }
            errors.sort_by(f32::total_cmp);
            let mean = errors.iter().map(|e| *e as f64).sum::<f64>() / errors.len() as f64;
            let (most, worst) = (errors[(errors.len() - 1) * 99 / 100], errors[errors.len() - 1]);
            totals[way].0 += mean * errors.len() as f64;
            totals[way].1 += errors.len();
            totals[way].2 = totals[way].2.max(worst);
            parts.push(format!("{} {:.1} mm on average, {:.1} for 99 of 100 vertices, {:.1} at worst", ["rules", "rules made without this clip", "held still"][way], mean * 1000.0, most * 1000.0, worst * 1000.0));
        }
        lines.push(format!("{}: {}", clip.name, parts.join("; ")));
    }
    if totals[0].1 > 0 {
        let all = |way: usize| format!("{:.1} mm on average, {:.1} at worst", totals[way].0 / totals[way].1.max(1) as f64 * 1000.0, totals[way].2 * 1000.0);
        lines.push(format!("all {} clips: rules {}; rules made without the clip {}; held still {}", lines.len(), all(0), all(1), all(2)));
    }
    lines
}

/// A skinned mesh ready to be posed: the mesh, the skeleton its clips play on, and keys
/// that hold bones where the mesh was bound to them. With `played_on`, the skeleton file
/// the game plays clips on, the mesh's bones are found in it; with `other_meshes`, bones
/// only other meshes of that skeleton hang on are settled too (see `reshape::bound`).
fn rig(skin: &Path, played_on: Option<&Path>, other_meshes: Option<&Path>) -> io::Result<(Mesh, Skeleton, Vec<crate::anim::BoneKeys>)> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    // The mesh and the bones it is skinned to.
    let mut companion = skin.as_os_str().to_owned();
    companion.push("m");
    let companion = PathBuf::from(companion);
    let geometry_file = Container::parse(&fs::read(&companion).map_err(|e| bad(&companion, e.to_string()))?).map_err(|e| bad(&companion, e.to_string()))?;
    let chunk = geometry_file.find(chunk::GEOMETRY).ok_or_else(|| bad(&companion, "no geometry chunk".to_string()))?;
    let geometry = Geometry::parse(&chunk.data).map_err(|e| bad(&companion, e.to_string()))?;
    let mut mesh = Mesh::decode(&geometry).map_err(|e| bad(&companion, e.to_string()))?;
    let main = Container::parse(&fs::read(skin).map_err(|e| bad(skin, e.to_string()))?).map_err(|e| bad(skin, e.to_string()))?;
    if let Some(c) = main.find(chunk::NODE_MESH_COMBOS) {
        let tree = NodeTree::parse(&c.data).map_err(|e| bad(skin, e.to_string()))?;
        let matrices: Vec<[f32; 12]> = tree.nodes.iter().map(|n| n.node_to_world).collect();
        mesh.bake_nodes(&matrices);
    }
    let bones = main.find(chunk::COMPILED_BONES).ok_or_else(|| bad(skin, "no bones chunk: not a skinned mesh".to_string()))?;
    let skeleton = Skeleton::parse(&bones.data).map_err(|e| bad(skin, e.to_string()))?;
    let mut held: Vec<crate::anim::BoneKeys> = Vec::new();
    let skeleton = match played_on {
        None => skeleton,
        Some(path) => {
            let (mut full, mut keys) = crate::reshape::bound(&read_skeleton(path)?, &skeleton, &[]);
            // A bone of this mesh is settled, moved or not.
            let mut settled: Vec<u32> = skeleton.bones.iter().map(|b| b.controller_id).collect();
            if let Some(folder) = other_meshes {
                let mut others = Vec::new();
                collect(folder, &mut others)?;
                others.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("skin")));
                others.sort();
                for other in &others {
                    let file = Container::parse(&fs::read(other)?).map_err(|e| bad(other, e.to_string()))?;
                    let Some(bones) = file.find(chunk::COMPILED_BONES) else { continue };
                    let theirs = Skeleton::parse(&bones.data).map_err(|e| bad(other, e.to_string()))?;
                    let (next, more) = crate::reshape::bound(&full, &theirs, &settled);
                    full = next;
                    keys.extend(more);
                    settled.extend(theirs.bones.iter().map(|b| b.controller_id));
                }
            }
            let place: Vec<Option<usize>> = skeleton.bones.iter().map(|b| full.bones.iter().position(|f| f.controller_id == b.controller_id)).collect();
            for (joints, weights) in mesh.joints.iter_mut().zip(&mesh.weights) {
                for (joint, weight) in joints.iter_mut().zip(weights) {
                    *joint = match (*weight > 0, place.get(*joint as usize).copied().flatten()) {
                        (false, _) => 0,
                        (true, Some(at)) => at as u16,
                        (true, None) => return Err(bad(path, format!("the mesh hangs on {}, which this skeleton lacks", skeleton.bones[*joint as usize].name))),
                    };
                }
            }
            held = keys;
            full
        }
    };
    Ok((mesh, skeleton, held))
}

/// The clips under a folder that are a skeleton's own (single-clip files and databases),
/// overlay clips left out.
fn own_motions(folder: &Path) -> io::Result<Vec<crate::glb::Motion>> {
    let mut files = Vec::new();
    every_file(folder, &mut files)?;
    files.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("caf") || e.eq_ignore_ascii_case("dba")));
    files.sort();
    let mut own = Vec::new();
    for file in &files {
        own.extend(read_motions(file)?.into_iter().filter(|m| {
            let n = m.name.to_ascii_lowercase();
            !(n.ends_with("_add") || n.ends_with("_additive"))
        }));
    }
    Ok(own)
}

/// Make clips from a script of key poses (see `author`) for a skinned mesh on its own
/// skeleton, and write them as an animation database, with a second database beside it
/// (`<name>_keys.dba`) holding each key pose as a clip of one frame. Bones that clips of
/// the skeleton `made_for` do not key, and that skeleton's twist helpers, are keyed by the
/// rules the skeleton's own clips show (see `follow`). Returns a line on each clip.
pub fn author_clips(skin: &Path, script: &Path, out: &Path, made_for: &Path, played_on: Option<&Path>, other_meshes: Option<&Path>, own_clips: &Path, standalone: Option<&Path>, attached: Option<&Path>) -> io::Result<Vec<String>> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", script.display()));
    let (mesh, skeleton, held) = rig(skin, played_on, other_meshes)?;
    // An attached skeleton (a head's, joined where the bone names meet) adds bones the
    // script can key, such as the jaw.
    let (skeleton, attached_bones) = match attached {
        Some(path) => skeleton.with_attached(&read_skeleton(path)?),
        None => (skeleton, Vec::new()),
    };
    let original = read_skeleton(made_for)?;
    let played = played_on.map(read_skeleton).transpose()?;
    let locks_on = played.as_ref().unwrap_or(&original);
    let own = own_motions(own_clips)?;
    // A script keys the joints; everything that follows them is keyed by rule.
    let mut real: Vec<bool> = skeleton.bones.iter().map(|b| original.bones.iter().any(|o| o.name.eq_ignore_ascii_case(&b.name)) && !b.name.contains("_sIk")).collect();
    for &b in &attached_bones {
        real[b] = true;
    }
    let learned = crate::follow::learn(&skeleton, &real, &own);
    let mut skip = vec![false; skeleton.bones.len()];
    for rule in &learned.rules {
        skip[rule.bone] = true;
    }
    let made = crate::author::author(&skeleton, &own, &skip, &fs::read_to_string(script)?).map_err(bad)?;
    let finished = |motions: &[crate::glb::Motion]| -> Vec<crate::glb::Motion> {
        motions
            .iter()
            .map(|m| {
                let mut motion = crate::follow::apply(&skeleton, &learned, m, 1);
                for keys in &held {
                    if !motion.bones.iter().any(|b| b.bone == keys.bone) {
                        motion.bones.push(keys.clone());
                    }
                }
                // The feet-lock bones are on the skeleton file the clips play on, not in
                // the mesh; keyed to the feet so the engine lets a foot leave the ground.
                crate::footing::feet_locks(locks_on, &motion)
            })
            .collect()
    };
    let (clips, mut stills) = (finished(&made.clips), finished(&made.stills));
    // A key pose is for looking at: it is brought back over the middle of the ground and
    // no higher than a stand, wherever the clip has carried the figure.
    if let Some(hips) = skeleton.bones.iter().find(|b| b.name.eq_ignore_ascii_case("Hips")) {
        for key in stills.iter_mut().flat_map(|m| &mut m.bones).filter(|b| b.bone == hips.controller_id).flat_map(|b| &mut b.positions) {
            key.1 = [0.0, 0.0, key.1[2].min(hips.local.position[2])];
        }
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    // Shipped databases name their clips <database path without .dba>/<clip>.caf, so the
    // clips go in a folder named after the database file under the script's folder.
    let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("clips").to_ascii_lowercase();
    let under = |folder: &str, name: &str| {
        let folder = folder.trim_end_matches('/');
        if folder.rsplit('/').next() == Some(name) { folder.to_string() } else { format!("{folder}/{name}") }
    };
    let script_folder = made.folder.trim_end_matches('/').trim_end_matches(&format!("/{stem}")).to_string();
    let folder = if made.exact { made.folder.trim_end_matches('/').to_string() } else { under(&script_folder, &stem) };
    match standalone {
        // Each clip in a single-clip file at its own path under the data folder, which the
        // engine plays from loose files once the header image has a record for it (see
        // animation-image); a loose database it does not register.
        Some(root) => {
            let (_, index) = crate::anim::database(&clips, &folder).map_err(|e| bad(e.to_string()))?;
            for (clip, entry) in clips.iter().zip(&index.clips) {
                let path = root.join(&entry.name);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&path, crate::build::clip_file(clip).map_err(|e| bad(e.to_string()))?)?;
            }
        }
        None => fs::write(out, crate::build::animation_file(&clips, &folder).map_err(|e| bad(e.to_string()))?)?,
    }
    let keys = out.with_file_name(format!("{stem}_keys.dba"));
    fs::write(&keys, crate::build::animation_file(&stills, &under(&script_folder, &format!("{stem}_keys"))).map_err(|e| bad(e.to_string()))?)?;
    let mut lines = Vec::new();
    // How the skeleton's own clips hold the wrists and ankles, to measure against.
    let reference = crate::examine::reference(&skeleton, &own, 2000);
    for (m, keys) in clips.iter().zip(&made.keys) {
        let last = crate::examine::last_frame(m);
        let low = crate::footing::lowest_point(&mesh, &skeleton, m).map_or(String::new(), |l| format!(", feet {:+.3} m from the ground at their lowest", l));
        lines.push(format!("{folder}/{}: {} frames at {} a second, {} bones{low}", m.name, last + 1, m.fps, m.bones.len()));
        // What a body cannot do, on every frame.
        let frames = crate::examine::frames(&skeleton, m);
        // Where things are on each key, for checking without the game (see also look).
        for &k in keys {
            if let Some(world) = frames.get(k as usize) {
                lines.push(format!("  key {k}: {}", crate::examine::measure(&mesh, &skeleton, world, &crate::examine::skinned(&mesh, &skeleton, world))));
            }
        }
        lines.extend(made.warnings.iter().filter(|(clip, _)| *clip == m.name).map(|(_, w)| format!("  warning: {w}")));
        // The travel taken out of a clip made in place, for the scene to carry.
        if let Some((_, travel)) = made.travel.iter().find(|(clip, _)| *clip == m.name) {
            let file = out.with_file_name(format!("{stem}_{}_travel.txt", m.name));
            let mut text = format!("# {}: where the figure travels over the ground on each frame, in metres from frame 0 (x right, y forward, z up); the clip is made in place\n", m.name);
            for (f, t) in travel.iter().enumerate() {
                text.push_str(&format!("{f} {:.4} {:.4} {:.4}\n", t[0], t[1], t[2]));
            }
            fs::write(&file, text)?;
            let end = travel.last().copied().unwrap_or([0.0; 3]);
            lines.push(format!("  made in place; travel {:.3} m right, {:.3} m forward by the last frame, written to {}", end[0], end[1], file.display()));
        }
        // Pictures of the keys the script asks for, framed alike, beside the output.
        let wanted: Vec<usize> = made.pictures.iter().filter(|(clip, _)| *clip == m.name).map(|&(_, f)| f as usize).filter(|&f| f < frames.len()).collect();
        if !wanted.is_empty() {
            let triangles: Vec<[u32; 3]> = mesh.parts.iter().flat_map(|p| p.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]])).collect();
            let posed: Vec<Vec<[f32; 3]>> = wanted.iter().map(|&f| crate::examine::skinned(&mesh, &skeleton, &frames[f])).collect();
            let box_of = crate::still::Frame::around(posed.iter().flat_map(|p| triangles.iter().flatten().map(move |&i| &p[i as usize])));
            for (&f, p) in wanted.iter().zip(&posed) {
                let file = out.with_file_name(format!("{stem}_{}_frame{f:03}.png", m.name));
                fs::write(&file, crate::png::encode(&crate::still::picture(p, &triangles, &box_of)))?;
                lines.push(format!("  picture of frame {f}: {}", file.display()));
            }
        }
        let read = crate::examine::joints(&skeleton, &frames, &reference, keys);
        lines.extend(read.ranges.into_iter().map(|r| format!("  {r}")));
        lines.extend(read.warnings.into_iter().map(|w| format!("  warning: {w}")));
        let every: Vec<(u16, &[crate::skeleton::Transform])> = frames.iter().enumerate().map(|(f, w)| (f as u16, &w[..])).collect();
        lines.extend(crate::examine::shape(&mesh, &skeleton, &every, &reference).into_iter().map(|w| format!("  warning: {w}")));
        lines.extend(crate::examine::ground(&mesh, &skeleton, &frames, keys, 6).into_iter().map(|w| format!("  warning: {w}")));
    }
    Ok(lines)
}

/// Look at a clip on a skinned mesh without the game: for chosen frames (`frames` as
/// `0,10,20`; five spread over the clip when not given), a line of measurements and a
/// picture (front and side, with the ground) written under `out` as
/// `<clip>_frame<n>.png`, then the clip's joint read-out (see `examine`). `clip` names the
/// clip of a database (its first when not given); `own_clips`, the skeleton's own clips
/// that wrists, reach and stretch are measured against.
pub fn look(skin: &Path, animation: &Path, out: &Path, clip: Option<&str>, frames: Option<&str>, own_clips: Option<&Path>, played_on: Option<&Path>) -> io::Result<Vec<String>> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let (mesh, skeleton, held) = rig(skin, played_on, None)?;
    let motions = read_motions(animation)?;
    let mut motion = match clip {
        Some(name) => motions
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name) || m.name.to_ascii_lowercase().ends_with(&format!("/{}.caf", name.to_ascii_lowercase())))
            .ok_or_else(|| bad(format!("{} has no clip named {name}; it has {}", animation.display(), motions.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", "))))?
            .clone(),
        None => motions.first().ok_or_else(|| bad(format!("{} has no clips", animation.display())))?.clone(),
    };
    for keys in &held {
        if !motion.bones.iter().any(|b| b.bone == keys.bone) {
            motion.bones.push(keys.clone());
        }
    }
    let all = crate::examine::frames(&skeleton, &motion);
    let last = all.len().saturating_sub(1);
    let chosen: Vec<usize> = match frames {
        Some(list) => list
            .split([',', ' '])
            .filter(|w| !w.is_empty())
            .map(|w| w.parse::<usize>().map_err(|_| bad(format!("{w} is not a frame number"))).and_then(|f| if f <= last { Ok(f) } else { Err(bad(format!("frame {f} is past the clip's last, {last}"))) }))
            .collect::<io::Result<_>>()?,
        None => {
            let mut c: Vec<usize> = (0..5).map(|k| k * last / 4).collect();
            c.dedup();
            c
        }
    };
    let triangles: Vec<[u32; 3]> = mesh.parts.iter().flat_map(|p| p.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]])).collect();
    let posed: Vec<Vec<[f32; 3]>> = chosen.iter().map(|&f| crate::examine::skinned(&mesh, &skeleton, &all[f])).collect();
    let used: Vec<usize> = {
        let mut u: Vec<usize> = triangles.iter().flatten().map(|&i| i as usize).collect();
        u.sort_unstable();
        u.dedup();
        u
    };
    let frame = crate::still::Frame::around(posed.iter().flat_map(|p| used.iter().map(move |&i| &p[i])));
    fs::create_dir_all(out)?;
    let stem: String = motion.name.rsplit('/').next().unwrap_or("clip").trim_end_matches(".caf").chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    let mut lines = vec![format!("{}: {} frames at {} a second, {} bones keyed", motion.name, last + 1, motion.fps, motion.bones.len())];
    for (&f, p) in chosen.iter().zip(&posed) {
        let file = out.join(format!("{stem}_frame{f:03}.png"));
        fs::write(&file, crate::png::encode(&crate::still::picture(p, &triangles, &frame)))?;
        lines.push(format!("frame {f}: {}; picture {}", crate::examine::measure(&mesh, &skeleton, &all[f], p), file.display()));
    }
    let reference = match own_clips {
        Some(folder) => crate::examine::reference(&skeleton, &own_motions(folder)?, 2000),
        None => Vec::new(),
    };
    let read = crate::examine::joints(&skeleton, &all, &reference, &[]);
    lines.extend(read.ranges.into_iter().map(|r| format!("  {r}")));
    lines.extend(read.warnings.into_iter().map(|w| format!("  warning: {w}")));
    let every: Vec<(u16, &[crate::skeleton::Transform])> = all.iter().enumerate().map(|(f, w)| (f as u16, &w[..])).collect();
    lines.extend(crate::examine::shape(&mesh, &skeleton, &every, &reference).into_iter().map(|w| format!("  warning: {w}")));
    lines.extend(crate::examine::ground(&mesh, &skeleton, &all, &[], 6).into_iter().map(|w| format!("  warning: {w}")));
    Ok(lines)
}

/// The sub-materials of a material file, in order: its `SubMaterials` list, or the file's
/// own material when it has none.
fn sub_materials(tree: &crate::xmlb::Element) -> Vec<&crate::xmlb::Element> {
    match tree.children.iter().find(|c| c.tag.eq_ignore_ascii_case("SubMaterials")) {
        Some(list) => list.children.iter().collect(),
        None => vec![tree],
    }
}

/// A skinned mesh read for its parts, the material file's name as the mesh gives it, and
/// the material file when it is found beside the mesh or under a folder above it.
fn read_parts_skin(skin: &Path) -> io::Result<(crate::parts::Skin, String, Option<(PathBuf, crate::xmlb::Element)>)> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let mut companion = skin.as_os_str().to_owned();
    companion.push("m");
    let companion = PathBuf::from(companion);
    let geometry_file = Container::parse(&fs::read(&companion).map_err(|e| bad(&companion, e.to_string()))?).map_err(|e| bad(&companion, e.to_string()))?;
    let chunk_data = geometry_file.find(chunk::GEOMETRY).ok_or_else(|| bad(&companion, "no geometry chunk".to_string()))?;
    let geometry = Geometry::parse(&chunk_data.data).map_err(|e| bad(&companion, e.to_string()))?;
    let mut mesh = Mesh::decode(&geometry).map_err(|e| bad(&companion, e.to_string()))?;
    let main = Container::parse(&fs::read(skin).map_err(|e| bad(skin, e.to_string()))?).map_err(|e| bad(skin, e.to_string()))?;
    if let Some(c) = main.find(chunk::NODE_MESH_COMBOS) {
        let tree = NodeTree::parse(&c.data).map_err(|e| bad(skin, e.to_string()))?;
        let matrices: Vec<[f32; 12]> = tree.nodes.iter().map(|n| n.node_to_world).collect();
        mesh.bake_nodes(&matrices);
    }
    let bones = main.find(chunk::COMPILED_BONES).ok_or_else(|| bad(skin, "no bones chunk: not a skinned mesh".to_string()))?;
    let skeleton = Skeleton::parse(&bones.data).map_err(|e| bad(skin, e.to_string()))?;
    let named = main.find(chunk::MATERIAL_NAME).and_then(|c| MaterialName::parse(&c.data).ok()).map(|m| m.name).unwrap_or_default();
    let found = stored_materials(skin, &main);
    let materials = found.as_ref().map(|(_, tree)| sub_materials(tree).iter().map(|m| m.attribute("Name").unwrap_or("").to_string()).collect()).unwrap_or_default();
    Ok((crate::parts::Skin { mesh, skeleton, materials }, named, found))
}

/// Put a posed static mesh (a statue: `.glb` or `.obj`) on a skeleton, as a plan says, and
/// write it as a skinned `.glb` for `convert`. The plan's lines:
///
/// - `skeleton <file.chr>`: the skeleton to put it on;
/// - `match <material> with <mesh.skin> [<its material>]`: a part of the statue made from
///   that skinned mesh vertex for vertex, matched by texture coordinates.
///
/// The matched parts give each bone's posed place (see `rig`). A matched vertex takes its
/// skinned mesh's weights; any other the blend of the six nearest matched vertices, then
/// smoothed along the mesh. Every vertex is carried back to the skeleton's rest through its
/// bones; a matched vertex whose bones rest where the skeleton has them takes its skinned
/// mesh's own place.
pub fn rig_statue(input: &Path, plan: &Path, out: &Path) -> io::Result<Vec<String>> {
    use crate::rig;
    use std::collections::HashMap;
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", plan.display()));
    let folder = plan.parent().unwrap_or(Path::new("."));
    let (model, _) = read_model(input, None)?;
    let statue = &model.mesh;
    let mut skeleton_path = None;
    let mut matches: Vec<(u16, PathBuf, Option<String>)> = Vec::new();
    for (number, line) in fs::read_to_string(plan)?.lines().enumerate() {
        let at = |m: String| bad(format!("line {}: {m}", number + 1));
        let words = plan_words(line);
        if words.is_empty() || words[0].starts_with('#') {
            continue;
        }
        match words[0].to_ascii_lowercase().as_str() {
            "skeleton" => skeleton_path = Some(folder.join(words.get(1).ok_or_else(|| at("skeleton needs a file".to_string()))?)),
            "match" => {
                let with = words.iter().position(|w| w.eq_ignore_ascii_case("with")).ok_or_else(|| at("match needs with <mesh.skin>".to_string()))?;
                let name = words[1..with].join(" ");
                let material = model
                    .materials
                    .iter()
                    .position(|m| m.eq_ignore_ascii_case(&name))
                    .or_else(|| name.parse::<usize>().ok().filter(|&n| n < model.materials.len()))
                    .ok_or_else(|| at(format!("the model has no material {name}; it has {}", model.materials.join(", "))))?;
                let file = folder.join(words.get(with + 1).ok_or_else(|| at("match needs with <mesh.skin>".to_string()))?);
                let theirs = (words.len() > with + 2).then(|| words[with + 2..].join(" "));
                matches.push((material as u16, file, theirs));
            }
            other => return Err(at(format!("unknown word {other}"))),
        }
    }
    let skeleton_path = skeleton_path.ok_or_else(|| bad("a skeleton line names the skeleton to put the mesh on".to_string()))?;
    let target = read_skeleton(&skeleton_path)?;
    let find = |name: &str| target.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let mut lines = Vec::new();
    // Each matched statue vertex: its bones on the target, with weight and its place in each
    // bone's frame at its skinned mesh's rest, and whether those bones rest as the target's do.
    let mut matched: HashMap<usize, (Vec<(usize, f32, [f32; 3])>, [f32; 3], [f32; 3], bool)> = HashMap::new();
    for (material, file, theirs) in &matches {
        let skin = read_skin(file)?;
        let their_materials: Vec<u16> = match theirs {
            None => Vec::new(),
            Some(n) => vec![skin
                .materials
                .iter()
                .position(|m| m.eq_ignore_ascii_case(n))
                .or_else(|| n.parse::<usize>().ok())
                .ok_or_else(|| bad(format!("{} has no material {n}", file.display())))? as u16],
        };
        let found = rig::uv_match(statue, &rig::triangles_of(statue, &[*material]), &skin.mesh, &rig::triangles_of(&skin.mesh, &their_materials));
        let name = &model.materials[*material as usize];
        let e = found.edge_change;
        let head = format!("{name} with {}: matched {} of {} vertices ({} triangles share their texture coordinates), edges differ by {:.4} m median, {:.4} m at 99%, {:.4} m most", file.display(), found.pairs.len(), found.vertices, found.shared, e[0], e[1], e[2]);
        if (found.pairs.len() as f32) < 0.95 * found.vertices as f32 {
            lines.push(format!("{head}: too few to use"));
            continue;
        }
        lines.push(head);
        // The skinned mesh's bones on the target: by name, or the nearest bone above that is.
        let onto: Vec<Option<usize>> = (0..skin.skeleton.bones.len())
            .map(|mut b| loop {
                if let Some(t) = find(&skin.skeleton.bones[b].name) {
                    return Some(t);
                }
                match skin.skeleton.bones[b].parent {
                    Some(p) => b = p as usize,
                    None => return None,
                }
            })
            .collect();
        let rests_alike = |b: usize, t: usize| {
            let (x, y) = (skin.skeleton.bones[b].world, target.bones[t].world);
            let d = [0, 1, 2].map(|k| x.position[k] - y.position[k]);
            let dot = (0..4).map(|k| x.rotation[k] * y.rotation[k]).sum::<f32>().abs();
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() < 0.001 && dot > 0.9999
        };
        for (&a, &b) in &found.pairs {
            let (Some(j), Some(w)) = (skin.mesh.joints.get(b), skin.mesh.weights.get(b)) else { continue };
            let mut on: Vec<(usize, f32, [f32; 3])> = Vec::new();
            let mut alike = true;
            for k in (0..8).filter(|&k| w[k] > 0) {
                let rb = j[k] as usize;
                let Some(Some(t)) = onto.get(rb) else { continue };
                let source = if target.bones[*t].name.eq_ignore_ascii_case(&skin.skeleton.bones[rb].name) { rb } else { skin.skeleton.bones.iter().position(|x| x.name.eq_ignore_ascii_case(&target.bones[*t].name)).unwrap_or(rb) };
                alike &= rests_alike(source, *t);
                let place = rig::local(&skin.skeleton.bones[source].world, skin.mesh.positions[b]);
                match on.iter_mut().find(|x| x.0 == *t) {
                    Some(x) => x.1 += w[k] as f32 / 255.0,
                    None => on.push((*t, w[k] as f32 / 255.0, place)),
                }
            }
            if !on.is_empty() {
                let normal = skin.mesh.normals.get(b).copied().unwrap_or([0.0, 0.0, 1.0]);
                matched.insert(a, (on, skin.mesh.positions[b], normal, alike));
            }
        }
    }
    if matched.is_empty() {
        return Err(bad("no part was matched well enough to solve the pose from".to_string()));
    }
    let mut keys: Vec<usize> = matched.keys().copied().collect();
    keys.sort_unstable();
    let samples: Vec<rig::Sample> = keys.iter().map(|&a| rig::Sample { posed: statue.positions[a], on: matched[&a].0.clone() }).collect();
    let mut g = rig::solve(target.bones.len(), &samples, 6);
    let solved = g.iter().filter(|x| x.is_some()).count();
    let r = rig::residual(&samples, &g);
    lines.push(format!("solved {solved} bones from {} matched vertices; they land {:.4} m from the statue median, {:.4} m at 99%, {:.4} m most", samples.len(), r[0], r[1], r[2]));
    let (filled, dropped) = rig::fill(&target, &mut g);
    lines.push(format!("{filled} bones keep their rest place under their parent: those too few matched vertices hang on{}", if dropped.is_empty() { String::new() } else { format!(", and {} whose fit pulled their joint off its parent's ({})", dropped.len(), dropped.join(", ")) }));

    // Weights: matched vertices their own; the rest from the nearest matched ones, smoothed.
    let count = statue.positions.len();
    let mut shares: Vec<Vec<(usize, f32)>> = vec![Vec::new(); count];
    for (&a, (on, _, _, _)) in &matched {
        shares[a] = on.iter().map(|x| (x.0, x.1)).collect();
    }
    let points: Vec<[f32; 3]> = keys.iter().map(|&a| statue.positions[a]).collect();
    let near = rig::Near::new(&points, 0.03);
    let mut free = Vec::new();
    let used: std::collections::HashSet<usize> = statue.parts.iter().flat_map(|p| p.indices.iter().map(|&i| i as usize)).collect();
    for v in 0..count {
        if matched.contains_key(&v) || !used.contains(&v) {
            continue;
        }
        free.push(v);
        let mut blend: Vec<(usize, f32)> = Vec::new();
        for i in near.nearest(statue.positions[v], 6) {
            let d = {
                let (p, q) = (points[i], statue.positions[v]);
                ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
            };
            let w = 1.0 / (d + 0.005);
            for &(b, s) in &shares[keys[i]] {
                match blend.iter_mut().find(|x| x.0 == b) {
                    Some(x) => x.1 += s * w,
                    None => blend.push((b, s * w)),
                }
            }
        }
        shares[v] = blend;
    }
    let mut next: HashMap<usize, Vec<usize>> = HashMap::new();
    for p in &statue.parts {
        for t in p.indices.chunks_exact(3) {
            for &a in t {
                next.entry(a as usize).or_default().extend(t.iter().map(|&b| b as usize).filter(|&b| b != a as usize));
            }
        }
    }
    for _ in 0..4 {
        let before = shares.clone();
        for &v in &free {
            let mut blend: Vec<(usize, f32)> = Vec::new();
            let around = next.get(&v).map(Vec::as_slice).unwrap_or(&[]);
            for &n in std::iter::once(&v).chain(around) {
                let total: f32 = before[n].iter().map(|x| x.1).sum::<f32>().max(1e-9);
                for &(b, s) in &before[n] {
                    match blend.iter_mut().find(|x| x.0 == b) {
                        Some(x) => x.1 += s / total,
                        None => blend.push((b, s / total)),
                    }
                }
            }
            shares[v] = blend;
        }
    }

    // Back to rest.
    let mut mesh = statue.clone();
    mesh.joints = vec![[0; 8]; count];
    mesh.weights = vec![[255, 0, 0, 0, 0, 0, 0, 0]; count];
    mesh.tangents.clear();
    mesh.bitangents.clear();
    let mut exact = 0;
    let mut failed = 0;
    for v in 0..count {
        let total: f32 = shares[v].iter().map(|x| x.1).sum();
        if total <= 0.0 {
            continue;
        }
        let on: Vec<(usize, f32)> = shares[v].iter().map(|x| (x.0, x.1 / total)).collect();
        (mesh.joints[v], mesh.weights[v]) = rig::packed(&on);
        let normal = statue.normals.get(v).copied().unwrap_or([0.0, 0.0, 1.0]);
        match matched.get(&v) {
            Some((_, own, own_normal, true)) => {
                mesh.positions[v] = *own;
                if let Some(n) = mesh.normals.get_mut(v) {
                    *n = *own_normal;
                }
                exact += 1;
            }
            _ => match rig::unpose(&target, &g, &on, statue.positions[v], normal) {
                Some((p, n)) => {
                    mesh.positions[v] = p;
                    if let Some(x) = mesh.normals.get_mut(v) {
                        *x = n;
                    }
                }
                None => failed += 1,
            },
        }
    }
    lines.push(format!(
        "{} vertices: {} matched ({exact} at their skinned mesh's own rest place), {} weighted from the nearest matched ones and carried back to rest{}",
        used.len(),
        matched.len(),
        free.len(),
        if failed > 0 { format!("; {failed} could not be carried back and stay where the statue has them") } else { String::new() }
    ));
    let mut images = model.images.clone();
    images.resize(model.materials.len(), crate::mesh::Images::default());
    for (image, name) in images.iter_mut().zip(&model.materials) {
        image.name = Some(name.clone());
    }
    let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("rigged");
    let glb = crate::glb::to_glb(&mesh, Some(&target), stem, &images, &[]);
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out, &glb)?;
    lines.push(format!("wrote {}: {} bones; convert it to a skinned mesh", out.display(), target.bones.len()));
    Ok(lines)
}

/// A skinned mesh (`.skin` with its `.skinm`): its mesh, its own bones and its sub-material
/// names when its material file is found.
pub fn read_skin(skin: &Path) -> io::Result<crate::parts::Skin> {
    Ok(read_parts_skin(skin)?.0)
}

/// A line on a skinned mesh's sub-materials and its largest connected pieces, for
/// choosing parts (see `parts`).
pub fn list_parts(skin: &Path) -> io::Result<Vec<String>> {
    let (read, named, found) = read_parts_skin(skin)?;
    let triangles: usize = read.mesh.parts.iter().map(|p| p.indices.len() / 3).sum();
    let material = match &found {
        Some((path, _)) => format!("material file {named} (read from {})", path.display()),
        None => format!("material file {named} (not found, so sub-materials are known by number only)"),
    };
    let mut lines = vec![format!("{}: {} vertices, {triangles} triangles, {} bones, {material}", skin.display(), read.mesh.positions.len(), read.skeleton.bones.len())];
    lines.extend(crate::parts::list(&read, 20));
    Ok(lines)
}

/// Split a plan line into words; a word in double quotes may hold spaces.
fn plan_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            words.push(chars.by_ref().take_while(|&c| c != '"').collect());
        } else {
            let mut word = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                word.push(c);
                chars.next();
            }
            words.push(word);
        }
    }
    words
}

/// Take parts away from a skinned mesh, add parts of other skinned meshes, or swap one for
/// the other, as a plan file says, and write the result as `out` (with its `.skinm`, and a
/// material file beside it when sub-materials were added). See `parts` for the choices.
///
/// ```text
/// material <file.mtl>                         the mesh's material file, when it is not found
/// prune <choice>                              take the chosen triangles away
/// add <other.skin> [<choice>] [in place]      add the chosen part of another mesh (all of it
///                                             when no choice is given)
/// swap <choice> with <other.skin> [<choice>] [in place]   prune, then add
/// ```
///
/// An added part is carried from where its own skeleton holds its bones to where this
/// mesh's skeleton holds them, unless `in place` is given. Paths are taken from the plan's
/// folder. Lines starting with `#` are notes.
pub fn edit_parts(skin: &Path, plan: &Path, out: &Path) -> io::Result<Vec<String>> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", plan.display()));
    let folder = plan.parent().unwrap_or(Path::new("."));
    let (mut to, named, mut found) = read_parts_skin(skin)?;
    let mut lines = Vec::new();
    let mut others: Vec<(PathBuf, crate::parts::Skin, Option<(PathBuf, crate::xmlb::Element)>)> = Vec::new();
    // Sub-materials to add to the material file: the element each came from.
    let mut new_materials: Vec<crate::xmlb::Element> = Vec::new();
    let mut added_bones: Vec<String> = Vec::new();
    let mut skeleton_file: Option<PathBuf> = None;
    for (number, line) in fs::read_to_string(plan)?.lines().enumerate() {
        let at = |m: String| bad(format!("line {}: {m}", number + 1));
        let words = plan_words(line);
        if words.is_empty() || words[0].starts_with('#') {
            continue;
        }
        let w: Vec<&str> = words.iter().map(String::as_str).collect();
        let prune = |to: &mut crate::parts::Skin, choice: &[&str], lines: &mut Vec<String>| -> io::Result<()> {
            let select = crate::parts::parse_select(choice).map_err(at)?;
            let chosen = crate::parts::choose(to, &select).map_err(at)?;
            let gone = crate::parts::prune(&mut to.mesh, &chosen);
            if gone == 0 {
                return Err(at(format!("{} matches nothing", choice.join(" "))));
            }
            lines.push(format!("pruned {gone} triangles: {}", choice.join(" ")));
            Ok(())
        };
        let (add_at, prune_choice): (usize, Option<&[&str]>) = match w[0].to_ascii_lowercase().as_str() {
            "material" => {
                let path = folder.join(w.get(1).ok_or_else(|| at("material needs a file".to_string()))?);
                let tree = crate::xmlb::parse_any(&fs::read(&path)?).map_err(|e| at(format!("{}: {e}", path.display())))?;
                to.materials = sub_materials(&tree).iter().map(|m| m.attribute("Name").unwrap_or("").to_string()).collect();
                found = Some((path, tree));
                continue;
            }
            "prune" => {
                prune(&mut to, &w[1..], &mut lines)?;
                continue;
            }
            "skeleton" => {
                skeleton_file = Some(folder.join(w.get(1).ok_or_else(|| at("skeleton needs a file".to_string()))?));
                continue;
            }
            "chain" => {
                let on = w.iter().position(|x| x.eq_ignore_ascii_case("on")).ok_or_else(|| at("chain needs on <bone>".to_string()))?;
                let bone_name = w.get(on + 1).ok_or_else(|| at("chain needs on <bone>".to_string()))?;
                let bone = to.skeleton.bones.iter().position(|b| b.name.eq_ignore_ascii_case(bone_name)).ok_or_else(|| at(format!("the skeleton has no bone {bone_name}")))?;
                let (mut count, mut prefix) = (12usize, "Strand".to_string());
                let mut k = on + 2;
                while k < w.len() {
                    match (w[k].to_ascii_lowercase().as_str(), w.get(k + 1)) {
                        ("bones", Some(n)) => count = n.parse().map_err(|_| at(format!("bones takes a number, not {n}")))?,
                        ("name", Some(n)) => prefix = n.to_string(),
                        (other, _) => return Err(at(format!("unknown word {other} after the bone; bones <n> and name <prefix> may follow"))),
                    }
                    k += 2;
                }
                let select = crate::parts::parse_select(&w[1..on]).map_err(at)?;
                let chosen = crate::parts::choose(&to, &select).map_err(at)?;
                let made = crate::parts::chains(&mut to, &chosen, bone, count, &prefix).map_err(at)?;
                for chain in &made {
                    let (short, long) = chain.lengths.iter().fold((f32::MAX, 0.0f32), |(a, b), &l| (a.min(l), b.max(l)));
                    lines.push(format!(
                        "chain {} to {} on {bone_name}: {} bones of {short:.3} to {long:.3} m ({:.3} m in all), {} vertices{}",
                        chain.bones[0],
                        chain.bones[chain.bones.len() - 1],
                        chain.bones.len(),
                        chain.lengths.iter().sum::<f32>(),
                        chain.vertices,
                        if chain.beads > 0 { format!(", {} beads", chain.beads) } else { String::new() }
                    ));
                    added_bones.extend(chain.bones.iter().cloned());
                }
                continue;
            }
            "add" => (1, None),
            "swap" => {
                let with = w.iter().position(|x| x.eq_ignore_ascii_case("with")).ok_or_else(|| at("swap needs with <other.skin>".to_string()))?;
                (with + 1, Some(&w[1..with]))
            }
            other => return Err(at(format!("unknown word {other}"))),
        };
        if let Some(choice) = prune_choice {
            prune(&mut to, choice, &mut lines)?;
        }
        let file = folder.join(w.get(add_at).ok_or_else(|| at("a mesh file is missing".to_string()))?);
        let mut rest = &w[add_at + 1..];
        let in_place = rest.len() >= 2 && rest[rest.len() - 2].eq_ignore_ascii_case("in") && rest[rest.len() - 1].eq_ignore_ascii_case("place");
        if in_place {
            rest = &rest[..rest.len() - 2];
        }
        if !others.iter().any(|(p, _, _)| p == &file) {
            let (skin, _, found) = read_parts_skin(&file)?;
            others.push((file.clone(), skin, found));
        }
        let (_, from, from_found) = others.iter().find(|(p, _, _)| p == &file).expect("just read");
        let select = if rest.is_empty() { vec![crate::parts::Select::All] } else { crate::parts::parse_select(rest).map_err(at)? };
        let chosen = crate::parts::choose(from, &select).map_err(at)?;
        let part = crate::parts::take(&from.mesh, &chosen);
        if part.parts.is_empty() {
            return Err(at(format!("nothing of {} matches {}", file.display(), rest.join(" "))));
        }
        // Where this mesh's triangles already have corners, to see a part added twice.
        let key = |v: [f32; 3]| v.map(|c| (c * 1e5).round() as i64);
        let taken: std::collections::HashSet<[i64; 3]> = to.mesh.parts.iter().flat_map(|p| p.indices.iter()).map(|&i| key(to.mesh.positions[i as usize])).collect();
        let first = to.mesh.positions.len();
        let done = crate::parts::add(&mut to, from, &part, !in_place).map_err(at)?;
        let twice = to.mesh.positions[first..].iter().filter(|&&v| taken.contains(&key(v))).count();
        for (name, number) in &done.materials {
            let element = from_found.as_ref().and_then(|(_, tree)| sub_materials(tree).get(*number as usize).map(|e| (*e).clone()));
            new_materials.push(element.ok_or_else(|| at(format!("the sub-material {name} of {} is not in a material file found for it", file.display())))?);
        }
        added_bones.extend(done.bones.iter().cloned());
        let moved = if in_place { "kept in place".to_string() } else { format!("moved up to {:.3} m onto this skeleton", done.moved) };
        let materials = if done.materials.is_empty() { String::new() } else { format!(", sub-materials added: {}", done.materials.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")) };
        let bones = if done.bones.is_empty() { String::new() } else { format!(", bones added: {}", done.bones.join(", ")) };
        lines.push(format!("added {} vertices, {} triangles of {} ({}), {moved}{materials}{bones}", done.vertices, done.triangles, file.display(), if rest.is_empty() { "all".to_string() } else { rest.join(" ") }));
        if twice * 2 > done.vertices {
            lines.push(format!("warning: {twice} of the {} added vertices sit where the mesh already has corners; the part may now be there twice (a bone choice takes the bones under it too)", done.vertices));
        }
    }
    // The material file: unchanged, or a copy with the added sub-materials after the others,
    // named after the output.
    let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("parts").to_string();
    let material = if new_materials.is_empty() {
        named.clone()
    } else {
        let (_, tree) = found.as_ref().ok_or_else(|| bad(format!("the material file {named} of {} was not found; name it with a material line", skin.display())))?;
        let mut tree = tree.clone();
        match tree.children.iter_mut().find(|c| c.tag.eq_ignore_ascii_case("SubMaterials")) {
            Some(list) => list.children.extend(new_materials),
            None => return Err(bad(format!("the material file {named} has no sub-material list to add to"))),
        }
        let path = out.with_extension("mtl");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, crate::xmlb::write(&tree))?;
        lines.push(format!("wrote {} with {} sub-materials", path.display(), to.materials.len()));
        match named.rsplit_once(['/', '\\']) {
            Some((dir, _)) => format!("{dir}/{stem}"),
            None => stem.clone(),
        }
    };
    let files = crate::build::skin_files(&to.mesh, &to.skeleton, &material).map_err(|e| bad(e.to_string()))?;
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut companion = out.as_os_str().to_owned();
    companion.push("m");
    fs::write(out, &files.main)?;
    fs::write(PathBuf::from(&companion), &files.companion)?;
    let triangles: usize = to.mesh.parts.iter().map(|p| p.indices.len() / 3).sum();
    lines.push(format!("wrote {} and its .skinm: {triangles} triangles, {} bones, material {material}", out.display(), to.skeleton.bones.len()));
    // A copy of the character's skeleton file with the bones the mesh gained, under their
    // parents by name; its other chunks are carried as they are.
    if let Some(file) = &skeleton_file {
        let mut whole = read_skeleton(file)?;
        let before = whole.bones.len();
        let names: Vec<&str> = to.skeleton.bones.iter().map(|b| b.name.as_str()).collect();
        crate::parts::take_bones(&mut whole, &to.skeleton, &names);
        let mut container = Container::parse(&fs::read(file)?).map_err(|e| bad(format!("{}: {e}", file.display())))?;
        for c in container.chunks.iter_mut().filter(|c| c.kind == chunk::COMPILED_BONES) {
            c.data = whole.write();
        }
        let path = out.with_file_name(format!("{stem}_skeleton.chr"));
        fs::write(&path, container.write())?;
        if read_skeleton(&path)?.bones != whole.bones {
            return Err(bad(format!("{}: the skeleton does not read back the same", path.display())));
        }
        lines.push(format!("wrote {}: {} bones, {} of them added", path.display(), whole.bones.len(), whole.bones.len() - before));
        added_bones.clear();
    }
    if !added_bones.is_empty() {
        lines.push(format!(
            "note: the mesh now hangs on bones its own skeleton lacked ({}); clips move them only where the character gives the game those bones too, as a head's skeleton does when the character definition joins it",
            added_bones.join(", ")
        ));
    }
    Ok(lines)
}

/// Write copies of animation database files (one file, or every `.dba` under a folder, kept
/// in the same folders under `out`) in which the feet of a skinned mesh stay above the
/// ground: see `footing`. Rotations are packed again, so every clip's keys differ from the
/// source's by the packing step. With `scale`, the places bones are moved to are multiplied
/// by it, for a mesh on a copy of the skeleton enlarged by that factor. With `made_for`,
/// the skeleton the clips were made for, when the mesh is on a reshaped copy of it: each
/// place a bone is moved to becomes the copy's rest place plus the clip's move from the
/// original's rest place, scaled by how much that bone's offset grew (a bone that rests
/// on its parent, such as one that carries travel, by how much the longest bone grew).
///
/// With `played_on`, the skeleton file the game plays the clips on, when it holds more
/// bones than the mesh hangs on: the clips are made for all of its bones, and a bone the
/// mesh was bound to at another place than that file rests it at is keyed to stay where
/// the mesh has it in every clip that does not key it (see `reshape::bound`). With
/// `other_meshes` as well, a folder of other meshes worn on the same skeleton, bones only
/// they hang on are kept where they have them too; where meshes differ, the first wins.
///
/// With `own_clips`, a folder of the skeleton's own clips (single-clip files and
/// databases), bones the carried clips lack are keyed by the rules those clips show them
/// to follow (see `follow`), after the feet are fitted.
#[allow(clippy::too_many_arguments)]
pub fn fit_clips(skin: &Path, animation: &Path, out: &Path, scale: Option<f32>, rename: Option<(&str, &str)>, made_for: Option<&Path>, played_on: Option<&Path>, other_meshes: Option<&Path>, own_clips: Option<&Path>) -> io::Result<FitClips> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let (mesh, skeleton, held) = rig(skin, played_on, other_meshes)?;

    let mut sources = Vec::new();
    if animation.is_dir() {
        collect(animation, &mut sources)?;
        sources.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dba")));
        sources.sort();
    } else {
        sources.push(animation.to_path_buf());
    }
    // For each bone id, the original's rest place, the copy's, and how much it grew.
    let mut grown: Vec<(u32, [f32; 3], [f32; 3], f32)> = Vec::new();
    let mut stride = 1.0f32;
    let original = match made_for {
        Some(path) => Some(read_skeleton(path)?),
        None => None,
    };
    if let Some(original) = &original {
        let long = |p: [f32; 3]| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        let pairs: Vec<(&crate::skeleton::Bone, &crate::skeleton::Bone)> =
            original.bones.iter().filter_map(|o| skeleton.bones.iter().find(|c| c.controller_id == o.controller_id).map(|c| (o, c))).collect();
        stride = pairs.iter().max_by(|a, b| long(a.0.local.position).total_cmp(&long(b.0.local.position))).map_or(1.0, |(o, c)| long(c.local.position) / long(o.local.position).max(1e-6));
        let overall = pairs.iter().max_by(|a, b| long(a.0.local.position).total_cmp(&long(b.0.local.position))).map_or(1.0, |(o, c)| long(c.local.position) / long(o.local.position).max(1e-6));
        for (o, c) in pairs {
            let was = long(o.local.position);
            grown.push((o.controller_id, o.local.position, c.local.position, if was > 0.01 { long(c.local.position) / was } else { overall }));
        }
    }
    // A skeleton that rests in other directions than the one the clips were made for is
    // not a reshaped copy of it: the clips are carried over bone by bone.
    let turned = original.as_ref().is_some_and(|original| {
        original.bones.iter().any(|o| {
            skeleton.bones.iter().find(|c| c.controller_id == o.controller_id).is_some_and(|c| {
                let same: f32 = (0..4).map(|k| o.world.rotation[k] * c.world.rotation[k]).sum();
                same.abs() < 0.9998
            })
        })
    });
    let mut result = FitClips { before: f32::MAX, after: f32::MAX, ..FitClips::default() };
    // Rules for the bones the clips' skeleton lacks, from this skeleton's own clips.
    let learned = match (own_clips, &original) {
        (Some(folder), Some(original)) => {
            let own = own_motions(folder)?;
            let real: Vec<bool> = skeleton.bones.iter().map(|b| original.bones.iter().any(|o| o.name.eq_ignore_ascii_case(&b.name))).collect();
            let learned = crate::follow::learn(&skeleton, &real, &own);
            result.rules = learned.notes.clone();
            result.replayed = replay_own_clips(&mesh, &skeleton, &real, &own, &learned, &held);
            Some(learned)
        }
        _ => None,
    };
    for source in &sources {
        let mut file = Container::parse(&fs::read(source)?).map_err(|e| bad(source, e.to_string()))?;
        let data = file.find(chunk::CLIP_DATA).ok_or_else(|| bad(source, "no clip data chunk".to_string()))?;
        let data = ClipData::parse(&data.data).map_err(|e| bad(source, e.to_string()))?;
        let mut index = match file.find(chunk::CLIP_INDEX) {
            Some(c) => ClipIndex::parse(&c.data).map_err(|e| bad(source, e.to_string()))?,
            None => ClipIndex::default(),
        };
        let mut fitted = ClipData::default();
        for i in 0..data.clips.len() {
            let name = index.clips.get(i).map_or_else(|| format!("clip_{i}"), |e| e.name.clone());
            let fps = index.clips.get(i).map_or(30.0, |e| e.fps as f32);
            let mut motion = crate::glb::Motion { name: name.clone(), fps, bones: data.keys(i).map_err(|e| bad(source, format!("clip {i}: {}", e.message)))? };
            let overlay = Path::new(&name).file_stem().and_then(|s| s.to_str()).is_some_and(|s| { let s = s.to_ascii_lowercase(); s.ends_with("_add") || s.ends_with("_additive") });
            let as_made = motion.clone();
            if let (true, Some(original)) = (turned, &original) {
                motion = if overlay { crate::reshape::carried_overlay(original, &skeleton, &as_made, stride) } else { crate::reshape::carried(original, &skeleton, &as_made, stride) };
            } else if !overlay {
                for keys in &mut motion.bones {
                    if let Some((_, was, now, grew)) = grown.iter().find(|g| g.0 == keys.bone) {
                        for key in &mut keys.positions {
                            key.1 = std::array::from_fn(|k| now[k] + (key.1[k] - was[k]) * grew);
                        }
                    }
                }
            }
            // Where the hands are against the chest, as made and as carried.
            if let (true, false, Some(original)) = (turned, overlay, &original) {
                let mean = |s: &Skeleton, m: &crate::glb::Motion| -> Option<[f32; 2]> {
                    let frames = crate::examine::frames(s, m);
                    let all: Vec<[f32; 2]> = frames.iter().filter_map(|w| crate::examine::hands_ahead(s, w)).collect();
                    (!all.is_empty()).then(|| [0, 1].map(|k| all.iter().map(|a| a[k]).sum::<f32>() / all.len() as f32))
                };
                if let (Some(made), Some(now)) = (mean(original, &as_made), mean(&skeleton, &motion)) {
                    result.arms.push(format!("{name}: hands {:+.3} {:+.3} m in front of the chest as made, {:+.3} {:+.3} fitted", made[0], made[1], now[0], now[1]));
                }
            }
            let mut fit = if overlay { crate::footing::Fitted { motion: motion.clone(), before: None, raised: 0, level: true } } else {
                let made_for = original.as_ref().map(|skeleton| crate::footing::MadeFor { skeleton, motion: &as_made, stride });
                crate::footing::fit_to(&mesh, &skeleton, &motion, made_for.as_ref())
            };
            if let (false, Some(learned)) = (overlay, &learned) {
                fit.motion = crate::follow::apply(&skeleton, learned, &fit.motion, 2);
            }
            if !overlay {
                for keys in &held {
                    match fit.motion.bones.iter_mut().find(|b| b.bone == keys.bone) {
                        Some(own) => {
                            if own.rotations.is_empty() {
                                own.rotations = keys.rotations.clone();
                            }
                            if own.positions.is_empty() {
                                own.positions = keys.positions.clone();
                            }
                        }
                        None => fit.motion.bones.push(keys.clone()),
                    }
                }
            }
            result.clips += 1;
            result.overlays += usize::from(overlay);
            result.changed += usize::from(fit.raised > 0);
            if !fit.level {
                result.sloped += 1;
            } else if let Some(before) = fit.before {
                if before < result.before {
                    (result.before, result.worst) = (before, name.clone());
                }
                let after = if fit.raised > 0 { crate::footing::lowest_point(&mesh, &skeleton, &fit.motion).unwrap_or(before) } else { before };
                result.after = result.after.min(after);
                if after < -0.001 {
                    result.left.push((motion.name.clone(), before, after));
                }
            }
            // The feet-lock bones follow the fitted feet (see footing::feet_locks), on the
            // skeleton that has them: the one the clips play on, or the one they were made for.
            if !overlay {
                let has_locks = |s: &Skeleton| s.bones.iter().any(|b| b.name.eq_ignore_ascii_case("RightFoot_IKLock"));
                let locks_on = if has_locks(&skeleton) { &skeleton } else { original.as_ref().filter(|o| has_locks(o)).unwrap_or(&skeleton) };
                fit.motion = crate::footing::feet_locks(locks_on, &fit.motion);
            }
            if let Some(scale) = scale {
                for key in fit.motion.bones.iter_mut().flat_map(|b| &mut b.positions) {
                    key.1 = key.1.map(|v| v * scale);
                }
                if let Some(entry) = index.clips.get_mut(i) {
                    entry.start_position = entry.start_position.map(|v| v * scale);
                }
            }
            fitted.add(&fit.motion.bones).map_err(|e| bad(source, format!("clip {i}: {}", e.message)))?;
            // A clip is found by its name under the folder its skeleton's file names.
            if let (Some((from, to)), Some(entry)) = (rename, index.clips.get_mut(i)) {
                if entry.name.len() >= from.len() && entry.name[..from.len()].eq_ignore_ascii_case(from) {
                    entry.name = format!("{}{}", to.to_ascii_lowercase(), &entry.name[from.len()..]);
                }
            }
            // The words whose rule is not known are carried over.
            let (new, old) = (fitted.clips.last_mut().expect("just added"), &data.clips[i]);
            (new.mark, new.size) = (old.mark, old.size);
            if let Some(entry) = index.clips.get_mut(i) {
                entry.controllers = new.controllers.len() as u16;
            }
        }
        for c in &mut file.chunks {
            if c.kind == chunk::CLIP_DATA {
                c.data = fitted.write().map_err(|e| bad(source, e.to_string()))?;
            } else if c.kind == chunk::CLIP_INDEX {
                c.data = index.write();
            }
        }
        let relative = if animation.is_dir() { source.strip_prefix(animation).unwrap_or(source).to_path_buf() } else { PathBuf::from(source.file_name().unwrap_or_default()) };
        let target = out.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target, file.write())?;
        result.files.push(target);
    }
    Ok(result)
}

/// Write a copy of a skeleton parameters file (`.chrparams`) in which the animation paths
/// that start with `from` start with `to` instead (event files left as they are), so a
/// skeleton can take its animations from a folder of its own. Returns how many paths changed.
pub fn swap_animation_folder(params: &Path, out: &Path, from: &str, to: &str) -> io::Result<usize> {
    let mut tree = crate::xmlb::parse(&fs::read(params)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", params.display())))?;
    fn swap(e: &mut crate::xmlb::Element, from: &str, to: &str, changed: &mut usize) {
        if e.tag == "Animation" {
            for (key, value) in &mut e.attributes {
                if key == "path" && value.len() >= from.len() && value[..from.len()].eq_ignore_ascii_case(from) && !value.to_ascii_lowercase().ends_with(".animevents") {
                    *value = format!("{to}{}", &value[from.len()..]);
                    *changed += 1;
                }
            }
        }
        e.children.iter_mut().for_each(|c| swap(c, from, to, changed));
    }
    let mut changed = 0;
    swap(&mut tree, from.trim_matches('/'), to.trim_matches('/'), &mut changed);
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out, crate::xmlb::write(&tree))?;
    Ok(changed)
}

/// Write a copy of a skeleton parameters file (`.chrparams`) whose animation list also
/// loads the animation databases at `path` (one file, or a pattern such as
/// `Animations/Characters/<name>/*/*.dba`), so a skeleton gains clips without losing any
/// it lists. Returns false, writing the copy unchanged, when the list already has the line.
pub fn add_animation_database(params: &Path, out: &Path, path: &str) -> io::Result<bool> {
    let bad = |message: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {message}", params.display()));
    let mut tree = crate::xmlb::parse(&fs::read(params)?).map_err(|e| bad(e.to_string()))?;
    fn list(e: &mut crate::xmlb::Element) -> Option<&mut crate::xmlb::Element> {
        if e.tag == "AnimationList" {
            return Some(e);
        }
        e.children.iter_mut().find_map(list)
    }
    let list = list(&mut tree).ok_or_else(|| bad("no animation list".to_string()))?;
    let is = |e: &crate::xmlb::Element, name: &str| e.attribute("name").is_some_and(|n| n.eq_ignore_ascii_case(name));
    let listed = list.children.iter().any(|e| is(e, "$TracksDatabase") && e.attribute("path").is_some_and(|p| p.eq_ignore_ascii_case(path)));
    if !listed {
        // Databases are named before the folders whose clips they hold.
        let at = list.children.iter().position(|e| is(e, "#filepath")).unwrap_or(list.children.len());
        let line = crate::xmlb::Element { tag: "Animation".to_string(), content: String::new(), attributes: vec![("name".to_string(), "$TracksDatabase".to_string()), ("path".to_string(), path.to_string())], children: Vec::new() };
        list.children.insert(at, line);
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out, crate::xmlb::write(&tree))?;
    Ok(!listed)
}

/// What `reshape` did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reshaped {
    pub files: Vec<PathBuf>,
    /// Bones of the animated skeleton moved to a bone of the mesh's skeleton, of how many.
    pub moved: usize,
    pub bones: usize,
    /// How tall the reshaped skeleton's highest bone stands, and the animated skeleton's.
    pub height: (f32, f32),
    /// For each mesh: its name, its vertices, and how many of its bones the mapping left
    /// out, which follow a bone above them.
    pub meshes: Vec<(String, usize, usize)>,
}

/// Put skinned meshes made for one skeleton onto a reshaped copy of another: see
/// `reshape`. Writes `<name>_skeleton.chr`, the animated skeleton's file with its bones
/// moved (its other chunks carried as they are), and each mesh under its own name with
/// its weights on that skeleton's bones, its vertices and material name unchanged.
pub fn reshape(source: &Path, target: &Path, mapping: &Path, out_dir: &Path, name: &str, skins: &[PathBuf]) -> io::Result<Reshaped> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let (from, to) = (read_skeleton(source)?, read_skeleton(target)?);
    let map = crate::retarget::Mapping::parse(&fs::read_to_string(mapping)?).map_err(|e| bad(mapping, format!("line {}: {}", e.offset, e.message)))?;
    let copy = crate::reshape::shaped(&from, &to, &map);
    if let Some(problem) = copy.problems().first() {
        return Err(bad(target, format!("the reshaped skeleton: {problem}")));
    }
    fs::create_dir_all(out_dir)?;
    let top = |s: &Skeleton| s.bones.iter().map(|b| b.world.position[2]).fold(f32::MIN, f32::max);
    let mut result = Reshaped {
        moved: copy.bones.iter().zip(&to.bones).filter(|(a, b)| a.world.position != b.world.position).count(),
        bones: copy.bones.len(),
        height: (top(&copy), top(&to)),
        ..Reshaped::default()
    };
    let mut container = Container::parse(&fs::read(target)?).map_err(|e| bad(target, e.to_string()))?;
    for c in container.chunks.iter_mut().filter(|c| c.kind == chunk::COMPILED_BONES) {
        c.data = copy.write();
    }
    let path = out_dir.join(format!("{name}_skeleton.chr"));
    fs::write(&path, container.write())?;
    if read_skeleton(&path)?.bones != copy.bones {
        return Err(bad(&path, "the reshaped skeleton does not read back the same".to_string()));
    }
    result.files.push(path);

    for skin in skins {
        let mut companion = skin.as_os_str().to_owned();
        companion.push("m");
        let companion = PathBuf::from(companion);
        let geometry_file = Container::parse(&fs::read(&companion).map_err(|e| bad(&companion, e.to_string()))?).map_err(|e| bad(&companion, e.to_string()))?;
        let chunk = geometry_file.find(chunk::GEOMETRY).ok_or_else(|| bad(&companion, "no geometry chunk".to_string()))?;
        let geometry = Geometry::parse(&chunk.data).map_err(|e| bad(&companion, e.to_string()))?;
        let mut mesh = Mesh::decode(&geometry).map_err(|e| bad(&companion, e.to_string()))?;
        let main = Container::parse(&fs::read(skin).map_err(|e| bad(skin, e.to_string()))?).map_err(|e| bad(skin, e.to_string()))?;
        if let Some(c) = main.find(chunk::NODE_MESH_COMBOS) {
            let tree = NodeTree::parse(&c.data).map_err(|e| bad(skin, e.to_string()))?;
            let matrices: Vec<[f32; 12]> = tree.nodes.iter().map(|n| n.node_to_world).collect();
            mesh.bake_nodes(&matrices);
            for part in &mut mesh.parts {
                part.node = 0;
            }
        }
        let own = main.find(chunk::COMPILED_BONES).ok_or_else(|| bad(skin, "no bones chunk: not a skinned mesh".to_string()))?;
        let own = Skeleton::parse(&own.data).map_err(|e| bad(skin, e.to_string()))?;
        let material = main
            .find(chunk::MATERIAL_NAME)
            .and_then(|c| MaterialName::parse(&c.data).ok())
            .map(|m| m.name)
            .ok_or_else(|| bad(skin, "no material name".to_string()))?;
        let followed = crate::reshape::reskin(&mut mesh, &own, &from, &copy, &map).map_err(|e| bad(skin, e.message))?;
        let files = crate::build::skin_files(&mesh, &copy, material.trim_end_matches(".mtl")).map_err(|e| bad(skin, e.message))?;
        let stem = skin.file_stem().and_then(|s| s.to_str()).unwrap_or("mesh").to_string();
        let paths = [out_dir.join(format!("{stem}.skin")), out_dir.join(format!("{stem}.skinm"))];
        fs::write(&paths[0], &files.main)?;
        fs::write(&paths[1], &files.companion)?;
        result.meshes.push((stem, mesh.positions.len(), followed));
        result.files.extend(paths);
    }
    Ok(result)
}

/// What `package` is told.
#[derive(Debug, Clone)]
pub struct PackageOptions {
    /// The folder `convert` wrote, holding `<stem>.skin`, `<stem>.mtl`, the textures and,
    /// when a height was asked for, the `<stem>_tall` files.
    pub converted: PathBuf,
    pub stem: String,
    /// The folder to lay the files out under, as the root the paths below start from.
    pub out: PathBuf,
    /// Where the mesh, material and textures go, such as `Objects/Characters/hero`.
    pub place: String,
    /// The parameters file (`.chrparams`) of the skeleton the mesh was moved onto.
    pub params: PathBuf,
    /// Animation databases made for that skeleton, to fit to the mesh: a folder, with the
    /// path its files have where they are used, such as `Animations/Characters/Human/male`.
    pub animations: Option<(PathBuf, String)>,
    /// The factor the `<stem>_tall` files were enlarged by.
    pub scale: f32,
    /// An archive (`.p4k`) or an animation header image to start from: with one, the
    /// package also gets `Animations/Animations.img` with a record for each of its clips.
    pub archive: Option<PathBuf>,
}

/// `package`, then, when an archive or image is given, the animation header image for every
/// animation database under the package. Returns the files written, what fitting did, and
/// what the image holds.
pub fn package_all(options: &PackageOptions) -> io::Result<(Vec<PathBuf>, Option<FitClips>, Option<crate::clip_image::Built>)> {
    let (mut written, fitted) = package(options)?;
    let Some(original) = &options.archive else { return Ok((written, fitted, None)) };
    let target = options.out.join("Animations").join("Animations.img");
    let built = crate::clip_image::build(original, &target, std::slice::from_ref(&options.out)).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    written.push(target);
    Ok((written, fitted, Some(built)))
}

/// Lay converted files out ready to use: the mesh, material and textures under `place`
/// with the material's texture paths written in full; a character definition (`.cdf`) on
/// the skeleton's own file; and, when the conversion wrote an enlarged set, a second
/// definition on the enlarged skeleton, that skeleton's parameters file pointing at an
/// animation folder of its own, and the given animations fitted to the mesh's feet,
/// enlarged and renamed into that folder. Returns the files written and what fitting did.
pub fn package(options: &PackageOptions) -> io::Result<(Vec<PathBuf>, Option<FitClips>)> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let stem = &options.stem;
    let place = options.place.trim_matches(|c| c == '/' || c == '\\').replace('\\', "/");
    let folder = options.out.join(&place);
    fs::create_dir_all(&folder)?;
    let mut written = Vec::new();
    let attrs = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();

    // Every converted file, the material with its texture paths in full.
    for entry in fs::read_dir(&options.converted)? {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }
        let target = folder.join(path.file_name().unwrap_or_default());
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mtl")) {
            let mut tree = crate::xmlb::parse(&fs::read(&path)?).map_err(|e| bad(&path, e.to_string()))?;
            fn place_textures(e: &mut crate::xmlb::Element, place: &str) {
                if e.tag == "Texture" {
                    for (key, value) in &mut e.attributes {
                        if key == "File" && !value.is_empty() && !value.contains('/') && !value.starts_with('$') {
                            *value = format!("{place}/{value}");
                        }
                    }
                }
                e.children.iter_mut().for_each(|c| place_textures(c, place));
            }
            place_textures(&mut tree, &place);
            fs::write(&target, crate::xmlb::write(&tree))?;
        } else {
            fs::copy(&path, &target)?;
        }
        written.push(target);
    }

    // The skeleton's own path where it is used: the parameters file's, from its
    // `Objects` folder on.
    let params_text = options.params.to_string_lossy().replace('\\', "/");
    let native = params_text.to_ascii_lowercase().rfind("/objects/").map(|at| Path::new(&params_text[at + 1..]).with_extension("chr").to_string_lossy().replace('\\', "/"));
    let definition = |model: &str, skin: &str| crate::xmlb::Element {
        tag: "CharacterDefinition".to_string(),
        children: vec![
            crate::xmlb::Element { tag: "Model".to_string(), attributes: attrs(&[("File", model)]), ..Default::default() },
            crate::xmlb::Element {
                tag: "AttachmentList".to_string(),
                children: vec![crate::xmlb::Element {
                    tag: "Attachment".to_string(),
                    attributes: attrs(&[("Type", "CA_SKIN"), ("AName", stem), ("Binding", &format!("{place}/{skin}.skin")), ("Material", &format!("{place}/{stem}.mtl")), ("Flags", "0"), ("VisFlags", "15")]),
                    ..Default::default()
                }],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    if let Some(native) = &native {
        let target = folder.join(format!("{stem}_standard.cdf"));
        fs::write(&target, crate::xmlb::write(&definition(native, stem)))?;
        written.push(target);
    }
    let tall = format!("{stem}_tall");
    if !folder.join(format!("{tall}_skeleton.chr")).is_file() {
        return Ok((written, None));
    }
    let target = folder.join(format!("{stem}.cdf"));
    fs::write(&target, crate::xmlb::write(&definition(&format!("{place}/{tall}_skeleton.chr"), &tall)))?;
    written.push(target);

    // The enlarged skeleton's parameters: the given ones, with the animation folder that
    // was fitted swapped for one of its own.
    let own = format!("Animations/Characters/{stem}");
    let mut tree = crate::xmlb::parse(&fs::read(&options.params)?).map_err(|e| bad(&options.params, e.to_string()))?;
    let mut fitted = None;
    if let Some((source, from)) = &options.animations {
        let from = from.trim_matches('/').to_string();
        fn swap(e: &mut crate::xmlb::Element, from: &str, to: &str) {
            if e.tag == "Animation" {
                for (key, value) in &mut e.attributes {
                    if key == "path" && value.len() >= from.len() && value[..from.len()].eq_ignore_ascii_case(from) && !value.to_ascii_lowercase().ends_with(".animevents") {
                        *value = format!("{to}{}", &value[from.len()..]);
                    }
                }
            }
            e.children.iter_mut().for_each(|c| swap(c, from, to));
        }
        swap(&mut tree, &from, &own);
        let fit = fit_clips(&options.converted.join(format!("{stem}.skin")), source, &options.out.join(&own), Some(options.scale), Some((&from, &own)), None, None, None, None)?;
        written.extend(fit.files.iter().cloned());
        fitted = Some(fit);
    }
    let target = folder.join(format!("{tall}_skeleton.chrparams"));
    fs::write(&target, crate::xmlb::write(&tree))?;
    written.push(target);
    Ok((written, fitted))
}

/// A mesh that shows a skeleton: one thin double pyramid from each bone's parent to the
/// bone, moving with the parent.
fn stick_figure(skeleton: &Skeleton) -> Mesh {
    let mut mesh = Mesh::default();
    for bone in &skeleton.bones {
        let Some(parent) = bone.parent else { continue };
        // Sticks from a root bone run from the ground to everything; leave them out.
        if skeleton.bones[parent as usize].parent.is_none() {
            continue;
        }
        let (a, b) = (skeleton.bones[parent as usize].world.position, bone.world.position);
        let along = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let length = (along[0] * along[0] + along[1] * along[1] + along[2] * along[2]).sqrt();
        if length < 1e-4 || !length.is_finite() {
            continue;
        }
        let d = along.map(|v| v / length);
        let spare = if d[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let cross = |p: [f32; 3], q: [f32; 3]| [p[1] * q[2] - p[2] * q[1], p[2] * q[0] - p[0] * q[2], p[0] * q[1] - p[1] * q[0]];
        let u = cross(d, spare);
        let u_length = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
        let u = u.map(|v| v / u_length);
        let v = cross(d, u);
        let width = (length * 0.1).clamp(0.002, 0.02);
        let first = mesh.positions.len() as u32;
        mesh.positions.push(a);
        for (su, sv) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] {
            mesh.positions.push(std::array::from_fn(|i| a[i] + d[i] * length * 0.2 + (u[i] * su + v[i] * sv) * width));
        }
        mesh.positions.push(b);
        let mut indices = Vec::with_capacity(24);
        for k in 0..4u32 {
            let (this, next) = (first + 1 + k, first + 1 + (k + 1) % 4);
            indices.extend_from_slice(&[first, next, this, first + 5, this, next]);
        }
        for _ in 0..6 {
            mesh.joints.push([parent as u16, 0, 0, 0, 0, 0, 0, 0]);
            mesh.weights.push([255, 0, 0, 0, 0, 0, 0, 0]);
        }
        match mesh.parts.first_mut() {
            Some(part) => part.indices.extend(indices),
            None => mesh.parts.push(crate::mesh::Part { material: 0, node: 0, indices }),
        }
    }
    mesh
}

/// Any supported model as binary glTF: a `.glb` as it is, an `.obj` converted, a mesh pair
/// read from its two files (`path` may name either one), and a skeleton file as a stick
/// figure. With an animation database, its clips are added for the bones the model has.
pub fn model_glb(path: &Path, animation: Option<&Path>) -> io::Result<(Vec<u8>, Exported)> {
    source_glb(path, animation, None)
}

/// The longer side, in pixels, of the pictures sent to the view for a `.blend` source.
const VIEW_SIDE: usize = 512;

/// A picture no larger than the view needs.
fn small(bytes: &[u8]) -> Vec<u8> {
    match crate::jpeg::picture(bytes) {
        Ok(image) if image.width.max(image.height) > VIEW_SIDE => {
            let scale = VIEW_SIDE as f32 / image.width.max(image.height) as f32;
            let side = |v: usize| ((v as f32 * scale).round() as usize).max(1);
            crate::png::encode(&image.resized(side(image.width), side(image.height)))
        }
        _ => bytes.to_vec(),
    }
}

/// Write a stored texture (its head file, with the numbered files beside it) as a PNG at
/// full size; returns a line saying what it was.
pub fn texture_png(head: &Path, out: &Path) -> io::Result<String> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let texture = crate::dds::read_split(head)?;
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let first = texture.mips.first().ok_or_else(|| bad("the texture has no mip levels".to_string()))?;
    let image = crate::dds::decode(texture.format(), width, height, first).map_err(|e| bad(e.message))?;
    fs::write(out, crate::png::encode(&image))?;
    Ok(format!("{width} x {height}, {}, {} mip levels", texture.format().name(), texture.mip_count()))
}

/// The picture a viewer wants for how a surface reflects: roughness in green and the metal
/// share in blue, from a roughness picture and a metal picture (or one fixed share). Nothing
/// when there is neither a roughness picture nor any metal.
fn surface_png(roughness: Option<&[u8]>, metal: Option<&[u8]>, fixed: u8) -> Option<Vec<u8>> {
    let open = |bytes: Option<&[u8]>| {
        let image = crate::jpeg::picture(bytes?).ok()?;
        let longest = image.width.max(image.height);
        if longest <= VIEW_SIDE {
            return Some(image);
        }
        let side = |v: usize| (v * VIEW_SIDE / longest).max(1);
        Some(image.resized(side(image.width), side(image.height)))
    };
    let (rough, metal) = (open(roughness), open(metal));
    if rough.is_none() && metal.is_none() && fixed == 0 {
        return None;
    }
    let (width, height) = rough.as_ref().or(metal.as_ref()).map_or((4, 4), |i| (i.width, i.height));
    let metal = metal.map(|m| if (m.width, m.height) == (width, height) { m } else { m.resized(width, height) });
    let mut out = crate::dds::Image { width, height, rgba: vec![255; width * height * 4] };
    for (i, p) in out.rgba.chunks_exact_mut(4).enumerate() {
        p[0] = 0;
        p[1] = rough.as_ref().map_or(178, |r| r.rgba[i * 4 + 1]);
        p[2] = metal.as_ref().map_or(fixed, |m| m.rgba[i * 4 + 2]);
    }
    Some(crate::png::encode(&out))
}

/// What surfaces that are not metal reflect: 4% of the light, whatever their colour.
const PLAIN_REFLECTION: f32 = 0.04;

/// Split a surface colour into the two colours the material file wants, by how much of each
/// pixel is bare metal (0 to 255): metal has no colour of its own and reflects in its
/// colour; anything else keeps its colour and reflects 4%, uncoloured. `colour` becomes the
/// first and the second is returned.
fn split_metal(colour: &mut crate::dds::Image, metal: impl Fn(usize) -> u8) -> crate::dds::Image {
    let table = crate::shade::srgb_to_linear();
    let byte = |c: f32| (crate::shade::linear_to_srgb(c) * 255.0 + 0.5) as u8;
    let mut reflection = colour.clone();
    for (i, (c, r)) in colour.rgba.chunks_exact_mut(4).zip(reflection.rgba.chunks_exact_mut(4)).enumerate() {
        let m = metal(i) as f32 / 255.0;
        for k in 0..3 {
            let base = table[c[k] as usize];
            c[k] = byte(base * (1.0 - m));
            r[k] = byte(PLAIN_REFLECTION * (1.0 - m) + base * m);
        }
        r[3] = 255;
    }
    reflection
}

/// The opposite of `split_metal`, for viewing stored textures: `colour` gets the surface
/// colour back and the metal share of each pixel is returned.
fn join_metal(colour: &mut crate::dds::Image, reflection: &crate::dds::Image) -> Vec<u8> {
    let table = crate::shade::srgb_to_linear();
    let byte = |c: f32| (crate::shade::linear_to_srgb(c) * 255.0 + 0.5) as u8;
    let mut shares = Vec::with_capacity(colour.width * colour.height);
    for (c, r) in colour.rgba.chunks_exact_mut(4).zip(reflection.rgba.chunks_exact(4)) {
        let own: [f32; 3] = std::array::from_fn(|k| table[c[k] as usize]);
        let back: [f32; 3] = std::array::from_fn(|k| table[r[k] as usize]);
        // With the brightest channels: own + back = base + 4% (1 - m), and
        // back - 4% = m (base - 4%); the two give m.
        let s = back[0].max(back[1]).max(back[2]) - PLAIN_REFLECTION;
        let a = own[0].max(own[1]).max(own[2]) + s - PLAIN_REFLECTION;
        let m = if s <= 0.004 { 0.0 } else { ((-a + (a * a + 4.0 * PLAIN_REFLECTION * s).sqrt()) / (2.0 * PLAIN_REFLECTION)).clamp(0.0, 1.0) };
        for k in 0..3 {
            c[k] = byte(own[k] + back[k] - PLAIN_REFLECTION * (1.0 - m));
        }
        shares.push((m * 255.0 + 0.5) as u8);
    }
    shares
}

/// `model_glb`, with the collection to take from a `.blend` file.
pub fn source_glb(path: &Path, animation: Option<&Path>, collection: Option<&str>) -> io::Result<(Vec<u8>, Exported)> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let text = path.to_string_lossy().to_string();
    let lower = text.to_ascii_lowercase();
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("mesh").to_string();
    let (main, companion) = if lower.ends_with("cgfm") || lower.ends_with("skinm") || lower.ends_with("cgam") {
        (PathBuf::from(&text[..text.len() - 1]), path.to_path_buf())
    } else {
        (path.to_path_buf(), PathBuf::from(format!("{text}m")))
    };
    // Without a named animation database, one beside the model with its name is used.
    let beside = main.with_extension("dba");
    let motions = match animation {
        Some(p) => read_motions(p)?,
        None if !lower.ends_with(".glb") && !lower.ends_with(".obj") && beside.is_file() => read_motions(&beside)?,
        None => Vec::new(),
    };
    let finish = |mesh: &Mesh, skeleton: Option<&Skeleton>, box_error: f32, name: &str, images: &[Images]| {
        let glb = crate::glb::to_glb(mesh, skeleton, name, images, &motions);
        let moves = |m: &crate::glb::Motion| {
            skeleton.is_some_and(|s| m.bones.iter().any(|k| s.bones.iter().any(|b| b.controller_id == k.bone)))
        };
        let exported = Exported {
            vertices: mesh.positions.len(),
            triangles: mesh.parts.iter().map(|p| p.indices.len() / 3).sum(),
            bones: skeleton.map_or(0, |s| s.bones.len()),
            box_error,
            bytes: glb.len(),
            clips: motions.iter().filter(|m| moves(m)).count(),
        };
        (glb, exported)
    };
    if lower.ends_with(".glb") {
        let glb = fs::read(path)?;
        if !glb.starts_with(b"glTF") {
            return Err(bad(format!("{}: not a binary glTF file", path.display())));
        }
        let exported = Exported { vertices: 0, triangles: 0, bones: 0, box_error: 0.0, bytes: glb.len(), clips: 0 };
        return Ok((glb, exported));
    }
    if lower.ends_with(".blend") {
        let (model, _) = read_model(path, collection)?;
        let name = collection.unwrap_or(&name).to_string();
        crate::progress::set("Making the view's pictures");
        // Source pictures can be very large; the view gets small copies, each made once, all
        // at the same time on threads of their own.
        let mut unique: Vec<&Vec<u8>> = Vec::new();
        for picture in model.images.iter().flat_map(|i| [&i.colour, &i.normal]).flatten() {
            if !unique.iter().any(|u| *u == picture) {
                unique.push(picture);
            }
        }
        let (shrunk, surfaces): (Vec<Vec<u8>>, Vec<Option<Vec<u8>>>) = std::thread::scope(|scope| {
            let shrinking: Vec<_> = unique.iter().map(|&picture| scope.spawn(move || small(picture))).collect();
            let surfacing: Vec<_> = model
                .images
                .iter()
                .map(|i| scope.spawn(move || surface_png(i.roughness.as_deref(), i.metal.as_deref(), i.metal_fixed)))
                .collect();
            let join = "a picture worker stopped";
            (shrinking.into_iter().map(|h| h.join().expect(join)).collect(), surfacing.into_iter().map(|h| h.join().expect(join)).collect())
        });
        crate::progress::clear();
        let view = |picture: &Option<Vec<u8>>| picture.as_ref().map(|p| shrunk[unique.iter().position(|u| *u == p).expect("listed above")].clone());
        let images: Vec<Images> = model
            .images
            .iter()
            .zip(surfaces)
            .map(|(i, surface)| Images { colour: view(&i.colour), normal: view(&i.normal), roughness: surface, ..Images::default() })
            .collect();
        return Ok(finish(&model.mesh, model.skeleton.as_ref(), 0.0, &name, &images));
    }
    if lower.ends_with(".obj") {
        let model = crate::obj::parse(&fs::read_to_string(path)?)
            .map_err(|e| bad(format!("{}: line {}: {}", path.display(), e.offset, e.message)))?;
        let (found, _) = pictures(path, &model, &name);
        let images: Vec<Images> = found
            .into_iter()
            .map(|p| Images {
                colour: p.colour.map(|p| p.bytes),
                normal: p.normal.map(|p| p.bytes),
                roughness: surface_png(p.roughness.as_ref().map(|p| &p.bytes[..]), None, 0),
                ..Images::default()
            })
            .collect();
        return Ok(finish(&model.mesh, None, 0.0, &name, &images));
    }
    let companion_bytes = match fs::read(&companion) {
        Ok(bytes) => bytes,
        Err(missing) => {
            // A file of bones alone is shown as a stick figure.
            let file = Container::parse(&fs::read(&main)?).map_err(|e| bad(format!("{}: {e}", main.display())))?;
            let Some(c) = file.find(chunk::COMPILED_BONES) else { return Err(missing) };
            let skeleton = Skeleton::parse(&c.data).map_err(|e| bad(format!("{}: {e}", main.display())))?;
            return Ok(finish(&stick_figure(&skeleton), Some(&skeleton), 0.0, &name, &[]));
        }
    };
    let geometry_file = Container::parse(&companion_bytes).map_err(|e| bad(format!("{}: {e}", companion.display())))?;
    let chunk = geometry_file.find(chunk::GEOMETRY).ok_or_else(|| bad(format!("{}: no geometry chunk", companion.display())))?;
    let geometry = Geometry::parse(&chunk.data).map_err(|e| bad(format!("{}: {e}", companion.display())))?;
    let mut mesh = Mesh::decode(&geometry).map_err(|e| bad(format!("{}: {e}", companion.display())))?;

    let mut skeleton = None;
    let mut images = Vec::new();
    if let Ok(bytes) = fs::read(&main) {
        let file = Container::parse(&bytes).map_err(|e| bad(format!("{}: {e}", main.display())))?;
        images = stored_images(&main, &file);
        if let Some(c) = file.find(chunk::NODE_MESH_COMBOS) {
            let tree = NodeTree::parse(&c.data).map_err(|e| bad(format!("{}: {e}", main.display())))?;
            let matrices: Vec<[f32; 12]> = tree.nodes.iter().map(|n| n.node_to_world).collect();
            mesh.bake_nodes(&matrices);
        }
        if let Some(c) = file.find(chunk::COMPILED_BONES) {
            skeleton = Some(Skeleton::parse(&c.data).map_err(|e| bad(format!("{}: {e}", main.display())))?);
        }
    }
    let box_error = mesh.bounds().map_or(0.0, |(min, max)| {
        (0..3).map(|i| (min[i] - geometry.model_min[i]).abs().max((max[i] - geometry.model_max[i]).abs())).fold(0.0f32, f32::max)
    });
    let name = main.file_stem().and_then(|s| s.to_str()).unwrap_or("mesh").to_string();
    Ok(finish(&mesh, skeleton.as_ref(), box_error, &name, &images))
}


/// The longest side of a picture sent to the viewer.
const PREVIEW_SIDE: usize = 512;

/// The material file a mesh names: beside the mesh, or under any folder above it.
fn stored_materials(main: &Path, file: &Container) -> Option<(PathBuf, crate::xmlb::Element)> {
    let mut candidates = vec![main.with_extension("mtl")];
    if let Some(named) = file.find(chunk::MATERIAL_NAME).and_then(|c| MaterialName::parse(&c.data).ok()) {
        let relative = PathBuf::from(format!("{}.mtl", named.name.trim_end_matches(".mtl")));
        if let Some(last) = relative.file_name() {
            candidates.push(main.with_file_name(last));
        }
        candidates.extend(main.ancestors().skip(1).map(|a| a.join(&relative)));
    }
    candidates.into_iter().find_map(|path| {
        let tree = crate::xmlb::parse_any(&fs::read(&path).ok()?).ok()?;
        Some((path, tree))
    })
}

/// The stored texture a material file's texture path means: the same name with a `.dds`
/// ending, beside the material file or under any folder above it.
fn stored_texture(file: &str, material_file: &Path) -> Option<PathBuf> {
    if file.is_empty() || file.starts_with('$') {
        return None;
    }
    let relative = Path::new(file).with_extension("dds");
    let beside = material_file.with_file_name(relative.file_name()?);
    if beside.is_file() {
        return Some(beside);
    }
    material_file.ancestors().skip(1).map(|a| a.join(&relative)).find(|p| p.is_file())
}

/// A stored texture as a PNG small enough for the viewer.
/// The gloss texture stored beside a normal texture (the same name with `.a` added), as
/// the roughness picture glTF wants: roughness, the opposite of gloss, in every channel.
fn roughness_png(normals: &Path) -> Option<Vec<u8>> {
    let mut name = normals.as_os_str().to_owned();
    name.push(".a");
    let head = PathBuf::from(name);
    if !head.is_file() {
        return None;
    }
    let mut image = crate::dds::read_split(&head).ok()?.preview(PREVIEW_SIDE).ok()?;
    for p in image.rgba.chunks_exact_mut(4) {
        let rough = 255 - p[0];
        p.copy_from_slice(&[rough, rough, rough, 255]);
    }
    Some(crate::png::encode(&image))
}

fn preview_png(path: &Path, normal: bool) -> Option<Vec<u8>> {
    let texture = crate::dds::read_split(path).ok()?;
    let mut image = texture.preview(PREVIEW_SIDE).ok()?;
    if normal {
        image.normals_to_colours();
    }
    Some(crate::png::encode(&image))
}

/// The pictures of a stored mesh's materials, by material number, for the viewer.
fn stored_images(main: &Path, file: &Container) -> Vec<Images> {
    let Some((path, tree)) = stored_materials(main, file) else { return Vec::new() };
    let list: Vec<&crate::xmlb::Element> = match tree.children.iter().find(|c| c.tag == "SubMaterials") {
        Some(sub) => sub.children.iter().collect(),
        None => vec![&tree],
    };
    list.into_iter()
        .map(|material| {
            let file = |map: &str| {
                material
                    .children
                    .iter()
                    .filter(|c| c.tag == "Textures")
                    .flat_map(|t| &t.children)
                    .find(|t| t.attribute("Map") == Some(map))
                    .and_then(|t| stored_texture(t.attribute("File").unwrap_or(""), &path))
            };
            let preview = |path: PathBuf| crate::dds::read_split(&path).ok()?.preview(PREVIEW_SIDE).ok();
            // A layered material's look comes from its layers; its normals are in another slot.
            let layered = if material.child("MatLayers").is_some() { crate::layers::flatten(material, &path, PREVIEW_SIDE) } else { None };
            let normals = if layered.is_some() { file("TexSlot3") } else { file("TexSlot2") };
            let mut roughness = normals.as_ref().and_then(|p| roughness_png(p));
            let (mut colour, reflection) = match layered {
                Some((colour, reflection, gloss)) => {
                    let rgba = gloss.iter().flat_map(|&g| [255 - g, 255 - g, 255 - g, 255]).collect();
                    roughness = Some(crate::png::encode(&crate::dds::Image { width: colour.width, height: colour.height, rgba }));
                    (Some(colour), Some(reflection))
                }
                None => (file("TexSlot1").and_then(preview), file("TexSlot4").and_then(preview)),
            };
            // A reflection colour means the surface colour was split in two.
            let mut metal = None;
            if let (Some(colour), Some(reflection)) = (&mut colour, reflection) {
                let reflection = if (reflection.width, reflection.height) == (colour.width, colour.height) {
                    reflection
                } else {
                    reflection.resized(colour.width, colour.height)
                };
                let shares = join_metal(colour, &reflection);
                let rgba = shares.iter().flat_map(|&m| [0, 0, m, 255]).collect();
                metal = Some(crate::png::encode(&crate::dds::Image { width: colour.width, height: colour.height, rgba }));
            }
            Images {
                colour: colour.map(|c| crate::png::encode(&c)),
                normal: normals.as_ref().and_then(|p| preview_png(p, true)),
                roughness: surface_png(roughness.as_deref(), metal.as_deref(), 0),
                name: material.attribute("Name").map(String::from),
                ..Images::default()
            }
        })
        .collect()
}

/// Write any supported model as a GLB at `out`.
pub fn export_glb(path: &Path, out: &Path, animation: Option<&Path>, collection: Option<&str>) -> io::Result<Exported> {
    let (glb, exported) = source_glb(path, animation, collection)?;
    fs::write(out, &glb)?;
    Ok(exported)
}
/// What `convert` wrote, and how the written files compare with the source.
#[derive(Debug)]
pub struct Converted {
    pub files: Vec<PathBuf>,
    pub vertices: usize,
    pub triangles: usize,
    pub materials: usize,
    /// The largest distance between a source vertex and the same vertex read back, in metres.
    pub position_error: f32,
    /// The largest UV difference between source and read back.
    pub uv_error: f32,
    /// The share of triangle corners whose read-back normal is on the face's side.
    pub normal_agreement: f32,
    /// How many textures were written, each with its numbered files.
    pub textures: usize,
    /// The largest mean difference, on a scale of 0 to 255, between a source picture and
    /// its texture read back.
    pub texture_error: f32,
    /// How many animation clips were written, and the largest difference between a source
    /// key and the same key read back: in degrees for rotations, in metres for positions.
    pub clips: usize,
    pub rotation_error: f32,
    pub key_position_error: f32,
    /// Things the conversion left out or could not do.
    pub warnings: Vec<String>,
}

impl Converted {
    /// One line with the counts and the read-back comparison.
    pub fn summary(&self) -> String {
        let mut text = format!(
            "{} vertices, {} triangles, {} materials; read back: positions within {:.5} m, UVs within {:.5}, normals on the face side {:.1}%",
            self.vertices,
            self.triangles,
            self.materials,
            self.position_error,
            self.uv_error,
            self.normal_agreement * 100.0
        );
        if self.textures > 0 {
            let _ = write!(text, "; {} textures, read back within a mean of {:.2} in 255", self.textures, self.texture_error);
        }
        if self.clips > 0 {
            let _ = write!(
                text,
                "; {} animation clips, keys read back within {:.3} degrees and {:.6} m",
                self.clips, self.rotation_error, self.key_position_error
            );
        }
        text
    }
}

/// One source picture: the name its converted files take, and the picture file's bytes.
struct Picture {
    name: String,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Pictures {
    colour: Option<Picture>,
    normal: Option<Picture>,
    roughness: Option<Picture>,
    metal: Option<Picture>,
    metal_fixed: u8,
}

/// A name that is safe as a file name: letters, digits, `_` and `-` kept, the rest `_`.
fn clean_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

/// The pictures each material of a source model uses: those stored inside the file, then
/// those its material library names, read from beside the file. Also what could not be read.
fn pictures(input: &Path, model: &crate::obj::Model, stem: &str) -> (Vec<Pictures>, Vec<String>) {
    let library = model
        .library
        .as_ref()
        .and_then(|name| fs::read_to_string(input.with_file_name(name)).ok())
        .map(|text| read_library(&text))
        .unwrap_or_default();
    let mut warnings = Vec::new();
    let mut read = |file: &str| {
        if file.is_empty() {
            return None;
        }
        match fs::read(input.with_file_name(file)) {
            Ok(bytes) => Some(Picture { name: clean_name(Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or("texture")), bytes }),
            Err(e) => {
                warnings.push(format!("{file}: {e}"));
                None
            }
        }
    };
    let found = model
        .materials
        .iter()
        .enumerate()
        .map(|(i, material)| {
            let mut out = Pictures::default();
            if let Some(inside) = model.images.get(i) {
                let named = |bytes: &Option<Vec<u8>>, what: &str| {
                    bytes.clone().map(|bytes| Picture { name: clean_name(&format!("{stem}_{material}{what}")), bytes })
                };
                out = Pictures {
                    colour: named(&inside.colour, ""),
                    normal: named(&inside.normal, ""),
                    roughness: named(&inside.roughness, ""),
                    metal: named(&inside.metal, ""),
                    metal_fixed: inside.metal_fixed,
                };
            }
            if let Some(entry) = library.iter().find(|m| m.0 == *material) {
                out.colour = out.colour.or_else(|| read(&entry.1));
                out.normal = out.normal.or_else(|| read(&entry.2));
            }
            out
        })
        .collect();
    (found, warnings)
}

/// Writes the textures of one conversion and compares each with its source.
struct TextureWriter<'a> {
    out_dir: &'a Path,
    files: Vec<PathBuf>,
    /// The textures written so far, by name, so that a shared picture is converted once.
    done: Vec<String>,
    worst: f32,
    warnings: Vec<String>,
}

impl TextureWriter<'_> {
    fn open(&mut self, picture: &Picture) -> Option<crate::dds::Image> {
        match crate::jpeg::picture(&picture.bytes) {
            Ok(image) => Some(image),
            Err(e) => {
                self.warnings.push(format!("texture {}: {}", picture.name, e.message));
                None
            }
        }
    }

    /// Build a texture, write it as `<name>.dds` (or `.dds.a`) with its numbered files,
    /// read it back and compare the first `channels` channels with the source.
    fn write(&mut self, name: &str, image: &crate::dds::Image, kind: crate::dds::Kind, channels: usize) -> io::Result<()> {
        let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
        let texture = crate::dds::build(image, kind).map_err(|e| bad(format!("{name}: {}", e.message)))?;
        let ending = if kind == crate::dds::Kind::Gloss { ".dds.a" } else { ".dds" };
        let head = self.out_dir.join(format!("{name}{ending}"));
        self.files.extend(crate::dds::write_split(&texture, &head)?);
        let back = crate::dds::read_split(&head)?;
        if back != texture {
            return Err(bad(format!("{}: the written texture does not read back the same", head.display())));
        }
        let (width, height) = (back.width() as usize, back.height() as usize);
        let decoded = crate::dds::decode(back.format(), width, height, &back.mips[0]).map_err(|e| bad(format!("{name}: {}", e.message)))?;
        let source = if (image.width, image.height) == (width, height) { image.clone() } else { image.resized(width, height) };
        let total: u64 = decoded
            .rgba
            .chunks_exact(4)
            .zip(source.rgba.chunks_exact(4))
            .map(|(a, b)| (0..channels).map(|c| a[c].abs_diff(b[c]) as u64).sum::<u64>())
            .sum();
        self.worst = self.worst.max(total as f32 / (width * height * channels) as f32);
        Ok(())
    }

    /// Convert a colour picture; returns the name for the material file, or nothing.
    fn colour(&mut self, picture: &Picture) -> io::Result<String> {
        let name = with_ending(&picture.name, "_diff");
        if !self.done.contains(&name) {
            let Some(image) = self.open(picture) else { return Ok(String::new()) };
            let channels = if image.rgba.chunks_exact(4).any(|p| p[3] != 255) { 4 } else { 3 };
            self.write(&name, &image, crate::dds::Kind::Colour, channels)?;
            self.done.push(name.clone());
        }
        Ok(format!("{name}.tif"))
    }

    /// Build a layered material's textures from a surface's pictures: sort the surface
    /// into zones, pick a layer for each, and write the blend texture that says which zone
    /// is where. Returns the name of a decal texture (none is written: the shader reads a
    /// decal by a second UV set, which converted meshes do not carry), the blend's name and
    /// the layers; nothing when the pictures cannot be read or no layer fits.
    fn layered(&mut self, library: &crate::layers::Library, picture: &Picture, source: &Pictures) -> io::Result<Option<(String, String, Vec<crate::layers::Chosen>)>> {
        let Some(image) = self.open(picture) else { return Ok(None) };
        let fit = |other: crate::dds::Image, to: &crate::dds::Image| if (other.width, other.height) == (to.width, to.height) { other } else { other.resized(to.width, to.height) };
        let metal = source.metal.as_ref().and_then(|m| self.open(m)).map(|m| fit(m, &image));
        let rough = source.roughness.as_ref().and_then(|r| self.open(r)).map(|r| fit(r, &image));
        let fixed = source.metal_fixed;
        let sample = |image: &crate::dds::Image, i: usize| -> crate::layers::Sample {
            let p = &image.rgba[i * 4..i * 4 + 4];
            let share = metal.as_ref().map_or(fixed, |m| m.rgba[i * 4 + 2]);
            let gloss = rough.as_ref().map_or(128, |r| 255 - r.rgba[i * 4 + 1]);
            [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, share as f32 / 255.0, gloss as f32 / 255.0]
        };
        // Zones are found from a spread of the surface's points, then every point is placed.
        let count = image.width * image.height;
        let step = (count / 20_000).max(1);
        let samples: Vec<crate::layers::Sample> = (0..count).step_by(step).map(|i| sample(&image, i)).collect();
        let centres = crate::layers::zones(&samples);
        let mut layers = Vec::new();
        for (zone, centre) in centres.iter().enumerate() {
            let want = crate::layers::wanted(centre);
            let Some((layer, tint, gloss)) = library.pick(&want) else { return Ok(None) };
            layers.push(crate::layers::Chosen { slot: crate::layers::zone_slot(zone).0, path: library.layers[layer].0.clone(), tint, gloss });
        }
        if layers.is_empty() {
            return Ok(None);
        }
        let name = with_ending(&picture.name, "_blend");
        let mut blend = crate::dds::Image { width: image.width, height: image.height, rgba: vec![255; count * 4] };
        for i in 0..count {
            let s = sample(&image, i);
            let zone = crate::layers::nearest(&centres, &s);
            blend.rgba[i * 4..i * 4 + 3].copy_from_slice(&crate::layers::zone_slot(zone).1);
        }
        if !self.done.contains(&name) {
            self.write(&name, &blend, crate::dds::Kind::Colour, 3)?;
            self.done.push(name.clone());
        }
        Ok(Some((String::new(), format!("{name}.tif"), layers)))
    }

    /// Convert the colour picture of a surface that is partly or wholly bare metal into a
    /// colour texture and a reflection colour texture; returns both names. `metal` is the
    /// picture of the metal share (in its blue channel), or `fixed` out of 255 without one.
    fn metal(&mut self, picture: &Picture, metal: Option<&Picture>, fixed: u8) -> io::Result<(String, String)> {
        let names = (with_ending(&picture.name, "_diff"), with_ending(&picture.name, "_spec"));
        if !self.done.contains(&names.1) {
            let Some(mut image) = self.open(picture) else { return Ok((String::new(), String::new())) };
            let shares = metal.and_then(|m| self.open(m)).map(|m| if (m.width, m.height) == (image.width, image.height) { m } else { m.resized(image.width, image.height) });
            // A metal picture that is black all over is a surface with no metal.
            if shares.as_ref().map_or(fixed == 0, |m| m.rgba.chunks_exact(4).all(|p| p[2] < 3)) {
                return Ok((self.colour(picture)?, String::new()));
            }
            let reflection = split_metal(&mut image, |i| shares.as_ref().map_or(fixed, |m| m.rgba[i * 4 + 2]));
            let channels = if image.rgba.chunks_exact(4).any(|p| p[3] != 255) { 4 } else { 3 };
            self.write(&names.0, &image, crate::dds::Kind::Colour, channels)?;
            self.write(&names.1, &reflection, crate::dds::Kind::Colour, 3)?;
            self.done.push(names.0.clone());
            self.done.push(names.1.clone());
        }
        Ok((format!("{}.tif", names.0), format!("{}.tif", names.1)))
    }

    /// Convert a normal picture, with gloss from a roughness picture when there is one.
    fn normal(&mut self, picture: &Picture, roughness: Option<&Picture>) -> io::Result<String> {
        let gloss = roughness.and_then(|r| self.open(r));
        let name = with_ending(&picture.name, if gloss.is_some() { "_ddna" } else { "_ddn" });
        if !self.done.contains(&name) {
            let Some(mut image) = self.open(picture) else { return Ok(String::new()) };
            image.colours_to_normals();
            self.write(&name, &image, crate::dds::Kind::Normal { gloss: gloss.is_some() }, 2)?;
            if let Some(mut gloss) = gloss {
                if (gloss.width, gloss.height) != (image.width, image.height) {
                    gloss = gloss.resized(image.width, image.height);
                }
                // Gloss is the opposite of roughness, which glTF keeps in the green channel.
                for p in gloss.rgba.chunks_exact_mut(4) {
                    p[0] = 255 - p[1];
                }
                self.write(&name, &gloss, crate::dds::Kind::Gloss, 1)?;
            }
            self.done.push(name.clone());
        }
        Ok(format!("{name}.tif"))
    }
}

/// `name` ending in `ending`, added when it is not already there.
fn with_ending(name: &str, ending: &str) -> String {
    if name.to_ascii_lowercase().ends_with(ending) { name.to_string() } else { format!("{name}{ending}") }
}

/// The texture a material library names for each material: (material, colour map, bump map).
fn read_library(text: &str) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let (keyword, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        // A map line may carry options before the file name; the name is the last word.
        let file = value.split_whitespace().last().unwrap_or("").to_string();
        match (keyword, out.last_mut()) {
            ("newmtl", _) => out.push((value.trim().to_string(), String::new(), String::new())),
            ("map_Kd", Some(m)) => m.1 = file,
            ("map_Bump" | "map_bump" | "bump" | "norm", Some(m)) => m.2 = file,
            _ => {}
        }
    }
    out
}

/// The collections of a `.blend` file that hold objects, sorted by name, each with how many
/// objects it holds counting the collections inside it. Also the file's version number.
pub fn collections(path: &Path) -> io::Result<(Vec<(String, usize)>, u32)> {
    crate::progress::set(format!("Reading the blocks of {}", path.file_name().map_or(String::new(), |n| n.to_string_lossy().to_string())));
    let file = crate::blend::Blend::open(path);
    crate::progress::clear();
    let file = file?;
    let collections = file.collections()?;
    let by_address: std::collections::HashMap<u64, usize> = collections.iter().enumerate().map(|(i, c)| (c.address, i)).collect();
    let mut out: Vec<(String, usize)> = Vec::new();
    for c in &collections {
        // Objects of this collection and of every collection under it.
        let (mut total, mut todo, mut seen) = (0, vec![c.address], std::collections::HashSet::new());
        while let Some(address) = todo.pop() {
            if !seen.insert(address) {
                continue;
            }
            if let Some(&i) = by_address.get(&address) {
                total += collections[i].objects;
                todo.extend(&collections[i].children);
            }
        }
        if total > 0 {
            out.push((c.name.clone(), total));
        }
    }
    out.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
    Ok((out, file.version as u32))
}

/// What a source file holds that can be converted: for a `.blend` file, its collections
/// with how many objects each holds, counting the collections inside it.
pub fn list_source(path: &Path) -> io::Result<String> {
    let (list, version) = collections(path)?;
    let mut out = format!("{}: version {}.{:02}, {} collections with objects\n", path.display(), version / 100, version % 100, list.len());
    for (name, total) in list {
        out.push_str(&format!("  {total:>6} objects  {name}\n"));
    }
    Ok(out)
}

/// Choices for `convert` beyond the two paths.
#[derive(Debug, Clone, Default)]
pub struct ConvertOptions {
    /// A skeleton file (`.chr`) to move a skinned model onto.
    pub skeleton: Option<PathBuf>,
    /// A bone mapping file for that move; without one the mapping is guessed from names.
    pub bones: Option<PathBuf>,
    /// The collection to convert, for a source file that holds several (`.blend`).
    pub collection: Option<String>,
    /// The folder the textures will sit in where the files are used, written before each
    /// texture's name in the material file. Without one, names stand alone.
    pub texture_folder: Option<String>,
    /// The height the model should stand, in metres from the ground (z = 0) to its top.
    /// A static mesh is scaled to it. A skinned mesh on a skeleton keeps that skeleton's
    /// size, the factor is reported, and a second set of files is written at the height
    /// on an enlarged copy of the skeleton.
    pub height: Option<f32>,
    /// A folder that holds a layer library (layer files under `materials/layers`). With
    /// one, each textured material becomes a layered material built from those layers.
    pub layers: Option<PathBuf>,
    /// Source material files (`.mtl`). With them, each material of the written material
    /// file is replaced by the sub-material of the same name from the first source that has
    /// it, with all its textures and settings, keeping the mesh's order.
    pub materials: Vec<PathBuf>,
    /// A skinned body (`.skin`) to put under a skinned model, such as armour made without
    /// one: it joins the model's mesh, each vertex carried from where the body's skeleton
    /// holds its bones to where the model's holds them. It must hang only on bones the
    /// model's skeleton has, by name. Its material file gives its sub-materials, after
    /// `materials`.
    pub body: Option<PathBuf>,
}

/// The files of a skinned model at another size: mesh, bones and animation travel all
/// scaled by `factor`, named `<stem>_tall`, with an enlarged copy of the whole skeleton
/// file when one was named. Returns the files written.
fn write_tall(
    out_dir: &Path,
    stem: &str,
    factor: f32,
    mesh: &Mesh,
    skeleton: &Skeleton,
    motions: &[crate::anim::Motion],
    skeleton_file: Option<&Path>,
) -> io::Result<Vec<PathBuf>> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let grown = |s: &Skeleton| {
        let mut s = s.clone();
        for bone in &mut s.bones {
            bone.local.position = bone.local.position.map(|v| v * factor);
            bone.world.position = bone.world.position.map(|v| v * factor);
        }
        s
    };
    let mut tall_mesh = mesh.clone();
    for p in &mut tall_mesh.positions {
        *p = p.map(|v| v * factor);
    }
    let tall_skeleton = grown(skeleton);
    let files = crate::build::skin_files(&tall_mesh, &tall_skeleton, stem).map_err(|e| bad(e.message))?;
    let name = format!("{stem}_tall");
    let mut paths = vec![out_dir.join(format!("{name}.skin")), out_dir.join(format!("{name}.skinm"))];
    fs::write(&paths[0], &files.main)?;
    fs::write(&paths[1], &files.companion)?;
    // Read the bones back: they must be the enlarged ones.
    let back = Container::parse(&fs::read(&paths[0])?).map_err(|e| bad(e.to_string()))?;
    let bones = back
        .find(chunk::COMPILED_BONES)
        .ok_or_else(|| bad("the enlarged file has no bones".to_string()))
        .and_then(|c| Skeleton::parse(&c.data).map_err(|e| bad(e.to_string())))?;
    if bones.bones != tall_skeleton.bones {
        return Err(bad("the enlarged bones do not read back the same".to_string()));
    }
    if let Some(file) = skeleton_file {
        // The whole skeleton file with its bones enlarged; its other chunks are carried.
        let mut container = Container::parse(&fs::read(file)?).map_err(|e| bad(e.to_string()))?;
        let whole = read_skeleton(file)?;
        for c in container.chunks.iter_mut().filter(|c| c.kind == chunk::COMPILED_BONES) {
            c.data = grown(&whole).write();
        }
        let path = out_dir.join(format!("{name}_skeleton.chr"));
        fs::write(&path, container.write())?;
        let again = read_skeleton(&path)?;
        if again.bones != grown(&whole).bones {
            return Err(bad("the enlarged skeleton file does not read back the same".to_string()));
        }
        paths.push(path);
    }
    if !motions.is_empty() {
        let mut moved = motions.to_vec();
        for key in moved.iter_mut().flat_map(|m| &mut m.bones).flat_map(|b| &mut b.positions) {
            key.1 = key.1.map(|v| v * factor);
        }
        let path = out_dir.join(format!("{name}.dba"));
        fs::write(&path, crate::build::animation_file(&moved, &format!("animations/{}", clean_name(&name))).map_err(|e| bad(e.message))?)?;
        paths.push(path);
    }
    Ok(paths)
}

/// A texture folder as material files write paths: forward slashes, none at either end.
fn folder_prefix(folder: Option<&str>) -> String {
    let parts: Vec<&str> = folder.unwrap_or("").split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() { String::new() } else { format!("{}/", parts.join("/")) }
}

/// A material file for a mesh made from source material files: for each sub-material of the
/// mesh's own material file, in its order (the order the mesh's triangles number them in),
/// the sub-material of the same name (case aside) from the first of `sources` that has one,
/// with all its textures and settings. A name no source has keeps the mesh's own entry and is
/// listed. Written to `out`, as binary XML.
pub fn material_from(mesh: &Path, out: &Path, sources: &[PathBuf]) -> io::Result<Vec<String>> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let bytes = fs::read(mesh).map_err(|e| bad(mesh, e.to_string()))?;
    let main = Container::parse(&bytes).map_err(|e| bad(mesh, e.to_string()))?;
    let (own_path, own) = stored_materials(mesh, &main).ok_or_else(|| bad(mesh, "its material file was not found beside it or under a folder above it".to_string()))?;
    let mut trees = Vec::new();
    for source in sources {
        let data = fs::read(source).map_err(|e| bad(source, e.to_string()))?;
        trees.push((source, crate::xmlb::parse_any(&data).map_err(|e| bad(source, e.to_string()))?));
    }
    let sources: Vec<(String, crate::xmlb::Element)> = trees.into_iter().map(|(p, tree)| (p.display().to_string(), tree)).collect();
    let (tree, picked, missing) = pick_materials(&own, &sources);
    let mut lines = vec![format!("{}: material file {}", mesh.display(), own_path.display())];
    lines.extend(picked);
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out, crate::xmlb::write(&tree))?;
    lines.push(format!("wrote {} with {} sub-materials, {} taken from the sources{}", out.display(), sub_materials(&tree).len(), sub_materials(&tree).len() - missing.len(), if missing.is_empty() { String::new() } else { format!("; not found: {}", missing.join(", ")) }));
    Ok(lines)
}

/// The bones of skinned meshes worn together that can be seen from outside through gaps in
/// them, one line each, most first. The meshes after the first are carried onto the first
/// one's skeleton by their bones' names, as `--body` does.
pub fn see_through(skins: &[PathBuf]) -> io::Result<Vec<String>> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let first = skins.first().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no meshes named"))?;
    let (mut together, _, _) = read_parts_skin(first)?;
    for skin in &skins[1..] {
        let (read, _, _) = read_parts_skin(skin)?;
        crate::parts::add(&mut together, &read, &read.mesh, true).map_err(|e| bad(skin, e))?;
    }
    let (looked, gaps) = crate::examine::see_through(&[&together.mesh], &together.skeleton);
    let verdict = if looked > 0 && gaps.len() as f32 >= crate::examine::GAPPY * looked as f32 { "; that many suggests a worn mesh with no body under it" } else { "" };
    let mut lines = vec![format!(
        "{} meshes, {} triangles: {} of the {looked} bones looked from are seen through gaps{verdict}",
        skins.len(),
        together.mesh.parts.iter().map(|p| p.indices.len() / 3).sum::<usize>(),
        gaps.len()
    )];
    for g in gaps {
        lines.push(format!("{}: seen through gaps from {:.1}% of directions, mostly {}", g.bone, g.share * 100.0, g.toward));
    }
    Ok(lines)
}

/// The mesh's own material file with each sub-material replaced by the one of the same name
/// (case aside) from the first source that has it, in the own file's order; the lines say
/// where each came from, and the names no source has are kept as they were and returned.
fn pick_materials(own: &crate::xmlb::Element, sources: &[(String, crate::xmlb::Element)]) -> (crate::xmlb::Element, Vec<String>, Vec<String>) {
    let mut lines = Vec::new();
    let mut list = Vec::new();
    let mut missing = Vec::new();
    for (number, mine) in sub_materials(own).into_iter().enumerate() {
        let name = mine.attribute("Name").unwrap_or("").to_string();
        let found = sources.iter().find_map(|(source, tree)| sub_materials(tree).into_iter().find(|m| m.attribute("Name").is_some_and(|n| n.eq_ignore_ascii_case(&name))).map(|m| (source, m.clone())));
        match found {
            Some((source, element)) => {
                lines.push(format!("  {number} {name}: from {source}"));
                list.push(element);
            }
            None => {
                lines.push(format!("  {number} {name}: no source has it; kept as the mesh's material file has it"));
                missing.push(name);
                list.push(mine.clone());
            }
        }
    }
    let mut tree = own.clone();
    match tree.children.iter_mut().find(|c| c.tag.eq_ignore_ascii_case("SubMaterials")) {
        Some(sub) => sub.children = list,
        None => tree = list.into_iter().next().unwrap_or(tree),
    }
    (tree, lines, missing)
}

/// The helper nodes of a static mesh (`.cgf`): points such as grips that the game finds by
/// name, without geometry (node kind 3).
fn helper_lines(tree: &NodeTree) -> Vec<String> {
    tree.nodes
        .iter()
        .filter(|n| n.kind == 3)
        .map(|n| {
            let m = n.node_to_world;
            format!("helper {} at {:.4} {:.4} {:.4} under {}", n.name, m[3], m[7], m[11], n.parent.and_then(|p| tree.nodes.get(p as usize)).map_or("nothing", |p| p.name.as_str()))
        })
        .collect()
}

/// List a static mesh's helper nodes, or add, replace and remove them as `list` says and
/// write the result to `out` (its `.cgfm` copied beside it). Lines of the list:
///
/// ```text
/// <name> <x> <y> <z> [<forward> <right> <left turn>]   a helper at a place in the model,
///                                                     in metres, turned in degrees
/// <name> from <other.cgf> [<its name>]                 a helper as another model has it
/// -<name>                                              take a helper away
/// ```
///
/// A helper hangs on the model's first node. One of the same name is replaced.
pub fn helpers(model: &Path, list: Option<&Path>, out: Option<&Path>) -> io::Result<Vec<String>> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let read_tree = |path: &Path| -> io::Result<(Container, NodeTree)> {
        let bytes = fs::read(path).map_err(|e| bad(path, e.to_string()))?;
        let file = Container::parse(&bytes).map_err(|e| bad(path, e.to_string()))?;
        let c = file.find(chunk::NODE_MESH_COMBOS).ok_or_else(|| bad(path, "no node tree: not a static mesh".to_string()))?;
        let tree = NodeTree::parse(&c.data).map_err(|e| bad(path, e.to_string()))?;
        Ok((file, tree))
    };
    let (mut file, mut tree) = read_tree(model)?;
    let (Some(list), Some(out)) = (list, out) else {
        let mut lines = vec![format!("{}: {} nodes", model.display(), tree.nodes.len())];
        lines.extend(helper_lines(&tree));
        return Ok(lines);
    };
    let folder = list.parent().unwrap_or(Path::new("."));
    let shape = tree.nodes.iter().position(|n| n.kind == 3).map(|h| tree.nodes[h].clone());
    let mut lines = Vec::new();
    for (number, line) in fs::read_to_string(list)?.lines().enumerate() {
        let at = |m: String| bad(list, format!("line {}: {m}", number + 1));
        let words: Vec<String> = plan_words(line);
        if words.is_empty() || words[0].starts_with('#') {
            continue;
        }
        if let Some(name) = words[0].strip_prefix('-') {
            let before = tree.nodes.len();
            remove_node(&mut tree, name);
            if tree.nodes.len() == before {
                return Err(at(format!("there is no helper named {name}")));
            }
            lines.push(format!("took away {name}"));
            continue;
        }
        let name = words[0].clone();
        let (local, world) = if words.get(1).map(String::as_str) == Some("from") {
            let other = folder.join(words.get(2).ok_or_else(|| at("from needs a model".to_string()))?);
            let theirs = words.get(3).cloned().unwrap_or_else(|| name.clone());
            let (_, other_tree) = read_tree(&other)?;
            let node = other_tree.nodes.iter().find(|n| n.kind == 3 && n.name.eq_ignore_ascii_case(&theirs)).ok_or_else(|| at(format!("{} has no helper named {theirs}", other.display())))?;
            (node.world_to_node, node.node_to_world)
        } else {
            let n: Vec<f32> = words[1..].iter().map(|w| w.parse::<f32>().map_err(|_| at(format!("{w} is not a number")))).collect::<io::Result<_>>()?;
            if n.len() != 3 && n.len() != 6 {
                return Err(at("a helper needs x y z, and may have forward right left-turn".to_string()));
            }
            let q = if n.len() == 6 { crate::author::leaned_turn([n[3], n[4], n[5]]) } else { [0.0, 0.0, 0.0, 1.0] };
            let [x, y, z, w] = q;
            let r = [
                [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
                [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
                [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
            ];
            let m = [r[0][0], r[0][1], r[0][2], n[0], r[1][0], r[1][1], r[1][2], n[1], r[2][0], r[2][1], r[2][2], n[2]];
            (m, m)
        };
        remove_node(&mut tree, &name);
        // Laid out as the game's own helpers are (a carryable prop's grips).
        let head: [u8; 32] = std::array::from_fn(|i| [0x00, 0x00, 0x80, 0xBF, 0x00, 0x00, 0x80, 0xBF, 0, 0, 0, 0, 0x00, 0x00, 0x80, 0xBF, 0x00, 0x00, 0x80, 0xBF, 0, 0, 0, 0, 0x00, 0x01, 0, 0, 0, 0, 0, 0][i]);
        let mut tail = [0u8; 32];
        tail[24..32].copy_from_slice(&[0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x80, 0x3F]);
        let node = crate::nodes::Node {
            name: name.clone(),
            head: shape.as_ref().map_or(head, |s| s.head),
            world_to_node: local,
            node_to_world: world,
            scale: [0.0; 3],
            id: crate::crc::crc32(name.as_bytes()),
            unknown: 0xFFFF,
            parent: Some(0),
            kind: 3,
            box_min: [0.0; 3],
            box_max: [0.0; 3],
            tail: shape.as_ref().map_or(tail, |s| s.tail),
        };
        tree.nodes.push(node);
        tree.indices = (0..tree.nodes.len() as u16).filter(|&i| tree.nodes[i as usize].kind == 3).collect();
        tree.h6 = tree.nodes.len() as u32;
        lines.push(format!("helper {name} at {:.4} {:.4} {:.4}", world[3], world[7], world[11]));
    }
    let data = tree.write();
    if NodeTree::parse(&data).map_err(|e| bad(out, e.to_string()))? != tree {
        return Err(bad(out, "the node tree does not read back the same".to_string()));
    }
    for c in file.chunks.iter_mut().filter(|c| c.kind == chunk::NODE_MESH_COMBOS) {
        c.data = data.clone();
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out, file.write())?;
    let (mut from, mut to) = (model.as_os_str().to_owned(), out.as_os_str().to_owned());
    from.push("m");
    to.push("m");
    if Path::new(&from).is_file() {
        fs::copy(&from, &to)?;
    }
    lines.extend(helper_lines(&tree));
    lines.push(format!("wrote {} and its .cgfm", out.display()));
    Ok(lines)
}

/// Take a helper node away by name, renumbering the parents and the helper list.
fn remove_node(tree: &mut NodeTree, name: &str) {
    while let Some(at) = tree.nodes.iter().position(|n| n.kind == 3 && n.name.eq_ignore_ascii_case(name)) {
        tree.nodes.remove(at);
        for n in &mut tree.nodes {
            n.parent = n.parent.map(|p| if p as usize > at { p - 1 } else { p });
        }
        tree.indices = (0..tree.nodes.len() as u16).filter(|&i| tree.nodes[i as usize].kind == 3).collect();
        tree.h6 = tree.nodes.len() as u32;
    }
}

/// Check a skeleton file against skinned meshes bound to it: each bone that rests at
/// another place under its parent, or turned otherwise, than a mesh was bound to it (more
/// than 1 mm or about 0.5 degree) is listed, worst first, with whether the skeleton's own
/// clips (`own_clips`) key it. Clips that do not key such a bone pull the mesh out of shape
/// (forearms and shoulders, typically), so a copy of the skeleton file with each such bone
/// resting where the meshes were bound is written to `out` when any is found.
pub fn check_skeleton(skeleton_file: &Path, out: &Path, skins: &[PathBuf], own_clips: Option<&Path>) -> io::Result<Vec<String>> {
    let bad = |path: &Path, m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let original = read_skeleton(skeleton_file)?;
    let keyed: Vec<u32> = match own_clips {
        Some(folder) => {
            let mut ids: Vec<u32> = own_motions(folder)?.iter().flat_map(|m| m.bones.iter().map(|b| b.bone)).collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        }
        None => Vec::new(),
    };
    let mut full = original.clone();
    let mut settled: Vec<u32> = Vec::new();
    let mut lines = Vec::new();
    for skin in skins {
        let bind = read_skeleton(skin)?;
        let (next, held) = crate::reshape::bound(&full, &bind, &settled);
        let mut found: Vec<(f32, String)> = held
            .iter()
            .filter_map(|keys| {
                let b = full.bones.iter().position(|x| x.controller_id == keys.bone)?;
                let (was, now) = (&full.bones[b].local, &next.bones[b].local);
                let apart = (0..3).map(|k| (was.position[k] - now.position[k]).powi(2)).sum::<f32>().sqrt();
                let dot: f32 = (0..4).map(|k| was.rotation[k] * now.rotation[k]).sum();
                let turned = 2.0 * dot.abs().min(1.0).acos().to_degrees();
                let own = if own_clips.is_none() { "" } else if keyed.contains(&keys.bone) { ", keyed by the own clips" } else { ", not keyed by the own clips" };
                Some((apart * 100.0 + turned, format!("  {}: {:.1} mm and {:.1} degrees from where the mesh is bound{own}", full.bones[b].name, apart * 1000.0, turned)))
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        lines.push(format!("{}: {} of its {} bones rest otherwise in the skeleton file than the mesh is bound to them", skin.display(), found.len(), bind.bones.len()));
        lines.extend(found.into_iter().map(|(_, l)| l));
        settled.extend(bind.bones.iter().map(|b| b.controller_id));
        full = next;
    }
    let moved = full.bones.iter().zip(&original.bones).filter(|(a, b)| a.local != b.local).count();
    if moved == 0 {
        lines.push("the skeleton file rests every bone where the meshes are bound; no copy is written".to_string());
        return Ok(lines);
    }
    let mut container = Container::parse(&fs::read(skeleton_file)?).map_err(|e| bad(skeleton_file, e.to_string()))?;
    for c in container.chunks.iter_mut().filter(|c| c.kind == chunk::COMPILED_BONES) {
        c.data = full.write();
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out, container.write())?;
    if read_skeleton(out)?.bones != full.bones {
        return Err(bad(out, "the corrected skeleton does not read back the same".to_string()));
    }
    lines.push(format!("wrote {} with {moved} bones resting where the meshes are bound and every other bone as the original rests it", out.display()));
    Ok(lines)
}

/// The bones of a skeleton or skinned mesh file.
pub fn read_skeleton(path: &Path) -> io::Result<Skeleton> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", path.display()));
    let file = Container::parse(&fs::read(path)?).map_err(|e| bad(e.to_string()))?;
    let chunk = file.find(chunk::COMPILED_BONES).ok_or_else(|| bad("no bones chunk this program reads".to_string()))?;
    Skeleton::parse(&chunk.data).map_err(|e| bad(e.to_string()))
}

/// How many `.blend` collections already read are kept while the program runs.
const KEPT_COLLECTIONS: usize = 3;

/// A collection read from a `.blend` file: the file's full path, length and modified time,
/// and the collection's name. A file changed on disk no longer matches.
type CollectionKey = (PathBuf, u64, Option<std::time::SystemTime>, String);

/// The collections read most recently, newest last. Working out a collection's materials
/// takes many seconds, and the window reads the same one to show it and again to convert it.
static KEPT: std::sync::Mutex<Vec<(CollectionKey, std::sync::Arc<(crate::obj::Model, Vec<String>)>)>> = std::sync::Mutex::new(Vec::new());

/// The key a `.blend` collection is kept under, or none when the file cannot be looked at.
fn collection_key(input: &Path, collection: &str) -> Option<CollectionKey> {
    let full = fs::canonicalize(input).ok()?;
    let meta = fs::metadata(&full).ok()?;
    Some((full, meta.len(), meta.modified().ok(), collection.to_string()))
}

/// A source model, and what was left out while reading it.
fn read_model(input: &Path, collection: Option<&str>) -> io::Result<(crate::obj::Model, Vec<String>)> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let ending = input.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ending == "blend" {
        let collection = collection
            .ok_or_else(|| bad(format!("{}: name the collection to convert; the list command shows them", input.display())))?;
        let key = collection_key(input, collection);
        if let Some(key) = &key {
            // A collection used again becomes the newest kept.
            let kept = KEPT.lock().ok().and_then(|mut kept| {
                let at = kept.iter().position(|(k, _)| k == key)?;
                let entry = kept.remove(at);
                let read = std::sync::Arc::clone(&entry.1);
                kept.push(entry);
                Some(read)
            });
            if let Some(read) = kept {
                return Ok((*read).clone());
            }
        }
        let read = (|| {
            crate::progress::set(format!("Reading the blocks of {}", input.file_name().map_or(String::new(), |n| n.to_string_lossy().to_string())));
            let file = crate::blend::Blend::open(input)?;
            file.model(collection).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", input.display())))
        })();
        crate::progress::clear();
        let read = read?;
        // Kept only when the file is unchanged since it was looked at.
        if let Some(key) = key.filter(|k| collection_key(input, collection).as_ref() == Some(k)) {
            if let Ok(mut kept) = KEPT.lock() {
                kept.retain(|(k, _)| k != &key);
                kept.push((key, std::sync::Arc::new(read.clone())));
                let over = kept.len().saturating_sub(KEPT_COLLECTIONS);
                kept.drain(..over);
            }
        }
        Ok(read)
    } else if ending == "glb" {
        crate::gltf::parse(&fs::read(input)?).map(|m| (m, Vec::new())).map_err(|e| bad(format!("{}: {}", input.display(), e.message)))
    } else {
        let text = fs::read_to_string(input)?;
        crate::obj::parse(&text).map(|m| (m, Vec::new())).map_err(|e| bad(format!("{}: line {}: {}", input.display(), e.offset, e.message)))
    }
}

/// Guess which bone of `skeleton` takes over for each bone of a skinned model, and write
/// the guess to `out` as a mapping file to check and correct. Returns how many of the
/// model's bones were mapped, how many it has, and how many target bones they land on.
pub fn map_bones(input: &Path, skeleton: &Path, out: &Path, collection: Option<&str>) -> io::Result<(usize, usize, usize)> {
    let (model, _) = read_model(input, collection)?;
    let source = model
        .skeleton
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{}: the model has no skin", input.display())))?;
    let target = read_skeleton(skeleton)?;
    let mapping = crate::retarget::guess(&source, &target, &model.mesh);
    fs::write(out, mapping.to_text(&source))?;
    let mut targets: Vec<&str> = mapping.pairs.iter().map(|(_, t)| t.as_str()).collect();
    targets.sort_unstable();
    targets.dedup();
    Ok((mapping.pairs.len(), source.bones.len(), targets.len()))
}

/// Convert a Wavefront OBJ or binary glTF file into a static mesh (`.cgf`, `.cgfm`), or a
/// skinned mesh (`.skin`, `.skinm`) when it has a skin, with its material file (`.mtl`),
/// textures and animation in `out_dir`, then read the written files back and compare them
/// with the source.
pub fn convert(input: &Path, out_dir: &Path, options: &ConvertOptions) -> io::Result<Converted> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let (mut model, unread) = read_model(input, options.collection.as_deref())?;
    // The source material files are read first, so a bad one stops the run before any file
    // is written.
    let mut material_sources = Vec::new();
    for source in &options.materials {
        let data = fs::read(source).map_err(|e| bad(format!("{}: {e}", source.display())))?;
        material_sources.push((source.display().to_string(), crate::xmlb::parse_any(&data).map_err(|e| bad(format!("{}: {e}", source.display())))?));
    }
    // A collection gives the files its own name; any other source gives the file's.
    let stem = match &options.collection {
        Some(name) if input.extension().is_some_and(|e| e.eq_ignore_ascii_case("blend")) => clean_name(name).to_ascii_lowercase(),
        _ => input.file_stem().and_then(|s| s.to_str()).unwrap_or("mesh").to_string(),
    };
    let mut warnings = vec!["no lower detail levels are written".to_string()];
    warnings.extend(unread);
    let mut extra_files = Vec::new();

    // Move a skinned model onto another skeleton when one is named.
    let moved = options.skeleton.is_some();
    if let Some(path) = &options.skeleton {
        let source = model.skeleton.take().ok_or_else(|| bad(format!("{}: the model has no skin to move onto a skeleton", input.display())))?;
        let target = read_skeleton(path)?;
        let mapping = match &options.bones {
            Some(file) => crate::retarget::Mapping::parse(&fs::read_to_string(file)?)
                .map_err(|e| bad(format!("{}: line {}: {}", file.display(), e.offset, e.message)))?,
            None => {
                // Keep the guess beside the result, to check and correct.
                let mapping = crate::retarget::guess(&source, &target, &model.mesh);
                fs::create_dir_all(out_dir)?;
                let file = out_dir.join(format!("{stem}_bones.txt"));
                fs::write(&file, mapping.to_text(&source))?;
                warnings.push(format!("the bone mapping was guessed from names and written to {}; check it", file.display()));
                extra_files.push(file);
                mapping
            }
        };
        let result = crate::retarget::retarget(&model.mesh, &source, &target, &mapping).map_err(|e| bad(e.message))?;
        warnings.push(format!(
            "moved onto {} of the skeleton's {} bones: {} of {} source bones mapped, source scaled by {:.3}, bone lengths differ by up to {:.1} cm (mean {:.1} cm)",
            result.skeleton.bones.len(),
            target.bones.len(),
            result.mapped,
            source.bones.len(),
            result.scale,
            result.worst_length_gap * 100.0,
            result.mean_length_gap * 100.0
        ));
        warnings.extend(result.warnings.iter().cloned());
        if !model.motions.is_empty() {
            let clips = model.motions.len();
            model.motions = crate::retarget::motions(&model.motions, &source, &target, &result);
            warnings.push(format!(
                "{} of {clips} animation clips were moved onto the skeleton's bones; bones the mapping leaves out stay at rest",
                model.motions.len()
            ));
        }
        model.mesh = result.mesh;
        if let Some(done) = crate::retarget::ground(&mut model.mesh, &result.skeleton) {
            let (way, change) = if done.lift > 0.0 { ("below", "shortened") } else { ("above", "lengthened") };
            if done.tilt > 0.0 {
                warnings.push(format!("the soles were tilted on the skeleton's feet; each foot was turned about its ankle by up to {:.1} degrees to lie level", done.tilt));
            }
            if done.lift != 0.0 {
                warnings.push(format!(
                    "the soles stood {:.1} cm {way} the skeleton's ground; the feet below the ankle were moved onto it unchanged, and the legs between ankle and hips were {change} by {:.1}%",
                    done.lift.abs() * 100.0,
                    done.squeeze.abs() * 100.0
                ));
            }
        }
        model.skeleton = Some(result.skeleton);
    }
    // The height asked for, against how tall the model stands now.
    let stands = model.mesh.positions.iter().map(|p| p[2]).fold(0.0f32, f32::max);
    // A body under the model, joined before any scaling so every set written has it.
    if let Some(body) = &options.body {
        let skeleton = model.skeleton.clone().ok_or_else(|| bad(format!("{}: a body goes under a skinned model, and this one has no skin", input.display())))?;
        let (read, _, found) = read_parts_skin(body)?;
        let mut to = crate::parts::Skin { mesh: std::mem::take(&mut model.mesh), skeleton, materials: model.materials.clone() };
        // A skin lists only the bones it hangs on, so a body may bring bones the model does
        // not use. With a skeleton file named they are taken from it, where it holds them,
        // and the body is carried onto them; a bone it lacks is refused.
        if let Some(path) = &options.skeleton {
            let whole = read_skeleton(path)?;
            let names: Vec<&str> = read.skeleton.bones.iter().map(|b| b.name.as_str()).collect();
            crate::parts::take_bones(&mut to.skeleton, &whole, &names);
        }
        let added = crate::parts::add(&mut to, &read, &read.mesh, true).map_err(|e| bad(format!("{}: {e}", body.display())))?;
        if !added.bones.is_empty() {
            match &options.skeleton {
                Some(path) => {
                    return Err(bad(format!(
                        "{}: the body hangs on bones {} lacks ({}); put it on that skeleton first with reshape",
                        body.display(),
                        path.display(),
                        added.bones.join(", ")
                    )));
                }
                None => warnings.push(format!("the body brought {} bones the model did not hang on, placed as its skeleton has them: {}", added.bones.len(), added.bones.join(", "))),
            }
        }
        model.mesh = to.mesh;
        model.skeleton = Some(to.skeleton);
        model.materials = to.materials;
        model.images.resize(model.materials.len(), Images::default());
        if let Some((path, tree)) = found {
            material_sources.push((path.display().to_string(), tree));
        }
        warnings.push(format!(
            "put the body {} under the model: {} vertices and {} triangles, carried up to {:.3} m from its skeleton's bones to the model's{}",
            body.display(),
            added.vertices,
            added.triangles,
            added.moved,
            if added.moved > 0.02 { "; that far means the skeletons hold some bones in other places, which bends the body: check-skeleton compares a skeleton with the meshes worn on it" } else { "" }
        ));
    }
    let mut grow = None;
    if let Some(height) = options.height {
        if !(height > 0.0 && height.is_finite()) || stands <= 1e-4 {
            return Err(bad(format!("a height of {height} m cannot be given to a model that stands {stands:.3} m")));
        }
        let factor = height / stands;
        if model.skeleton.is_none() {
            for p in &mut model.mesh.positions {
                *p = p.map(|v| v * factor);
            }
            warnings.push(format!("scaled by {factor:.3} to stand {height} m (it stood {stands:.3} m)"));
        } else if moved {
            grow = Some(factor);
        } else {
            // The bones are the source's own, so mesh, bones and travel are scaled together.
            for p in &mut model.mesh.positions {
                *p = p.map(|v| v * factor);
            }
            if let Some(skeleton) = &mut model.skeleton {
                for bone in &mut skeleton.bones {
                    bone.local.position = bone.local.position.map(|v| v * factor);
                    bone.world.position = bone.world.position.map(|v| v * factor);
                }
            }
            for key in model.motions.iter_mut().flat_map(|m| &mut m.bones).flat_map(|b| &mut b.positions) {
                key.1 = key.1.map(|v| v * factor);
            }
            warnings.push(format!("scaled by {factor:.3}, bones and all, to stand {height} m (it stood {stands:.3} m)"));
        }
    }
    // A source's own vertex colours keep their red, green and blue; the alpha becomes each
    // part's sub-material number, which layered materials read (a mesh without colours gets
    // it when it is laid out).
    if !model.mesh.colors.is_empty() {
        let mut laid = crate::build::prepare(&model.mesh).map_err(|e| bad(e.message))?;
        let replaced = crate::build::alpha_from_material(&mut laid);
        if replaced > 0 {
            warnings.push(format!(
                "{replaced} vertices had an alpha of their own; it is replaced by their sub-material's number (255 less it), which layered materials read"
            ));
        }
        model.mesh = laid;
    }
    // Gaps that show the inside of a worn model from outside.
    if let Some(skeleton) = &model.skeleton {
        let (looked, gaps) = crate::examine::see_through(&[&model.mesh], skeleton);
        if looked > 0 && gaps.len() as f32 >= crate::examine::GAPPY * looked as f32 {
            let list: Vec<String> = gaps.iter().take(8).map(|g| format!("{} ({:.0}%, mostly {})", g.bone, g.share * 100.0, g.toward)).collect();
            let more = if gaps.len() > 8 { format!(" and {} more", gaps.len() - 8) } else { String::new() };
            let hint = if options.body.is_some() { "" } else { "; if this is armour or clothing without a body, put one under it with --body <body.skin> (a body on the same skeleton; reshape puts one made for another skeleton on it)" };
            warnings.push(format!(
                "the inside shows from outside through gaps at {} of the {looked} bones looked from (share of directions, square to the bone): {}{more}{hint}",
                gaps.len(),
                list.join(", ")
            ));
        }
    }
    // A model with a skin becomes a skinned mesh pair; any other becomes a static one.
    let (main, companion, endings) = match &model.skeleton {
        Some(skeleton) => {
            let files = crate::build::skin_files(&model.mesh, skeleton, &stem).map_err(|e| bad(e.message))?;
            if !moved {
                warnings.push(format!(
                    "the {} bones are the source's own, in its rest pose; name a skeleton to move the mesh onto it",
                    skeleton.bones.len()
                ));
            }
            (files.main, files.companion, ["skin", "skinm"])
        }
        None => {
            let files = crate::build::static_files(&model.mesh, &stem, &stem).map_err(|e| bad(e.message))?;
            warnings.push("no collision chunk is written; the layout of shipped collision data is not known yet".to_string());
            (files.main, files.companion, ["cgf", "cgfm"])
        }
    };
    fs::create_dir_all(out_dir)?;

    // Textures: material files name them with a .tif ending whatever the stored file is.
    let (found, unread) = pictures(input, &model, &stem);
    let prefix = folder_prefix(options.texture_folder.as_deref());
    let mut writer = TextureWriter { out_dir, files: Vec::new(), done: Vec::new(), worst: 0.0, warnings: unread };
    let mut specs = Vec::with_capacity(model.materials.len());
    let mut metals = 0;
    let library = match &options.layers {
        Some(folder) => {
            let library = crate::layers::Library::read(folder)?;
            if library.layers.is_empty() {
                return Err(bad(format!("{}: no layer files found under a materials/layers folder", folder.display())));
            }
            Some(library)
        }
        None => None,
    };
    let mut layered_count = 0;
    let mut layers_used = std::collections::BTreeSet::new();
    for (name, source) in model.materials.iter().zip(&found) {
        if let (Some(library), Some(colour)) = (&library, &source.colour) {
            if let Some((diffuse, blend, layers)) = writer.layered(library, colour, source)? {
                let normal = match &source.normal {
                    Some(p) => writer.normal(p, source.roughness.as_ref())?,
                    None => String::new(),
                };
                let placed = |file: String| if file.is_empty() { file } else { format!("{prefix}{file}") };
                layers_used.extend(layers.iter().map(|l| l.path.clone()));
                layered_count += 1;
                specs.push(crate::build::MaterialSpec {
                    name: name.clone(),
                    diffuse: placed(diffuse),
                    normal: placed(normal),
                    layered: Some(crate::build::Layered { blend: placed(blend), layers }),
                    ..Default::default()
                });
                continue;
            }
        }
        let (diffuse, specular) = match &source.colour {
            Some(p) if source.metal.is_some() || source.metal_fixed > 0 => writer.metal(p, source.metal.as_ref(), source.metal_fixed)?,
            Some(p) => (writer.colour(p)?, String::new()),
            None => (String::new(), String::new()),
        };
        let normal = match &source.normal {
            Some(p) => writer.normal(p, source.roughness.as_ref())?,
            None => String::new(),
        };
        metals += usize::from(!specular.is_empty());
        let placed = |file: String| if file.is_empty() { file } else { format!("{prefix}{file}") };
        let gloss = normal.ends_with("_ddna.tif");
        specs.push(crate::build::MaterialSpec { name: name.clone(), diffuse: placed(diffuse), normal: placed(normal), specular: placed(specular), gloss, layered: None });
    }
    let textures = writer.done.len();
    let texture_error = writer.worst;
    warnings.append(&mut writer.warnings);
    if layered_count > 0 {
        warnings.push(format!(
            "{layered_count} of {} materials are layered, from {} layer files of the library: each zone of like colour, metal and gloss became a tinted layer; detail of the source's colour finer than its zones is not carried, and no wear layers are written, and how the layers look where the files are used has not been checked there",
            specs.len(),
            layers_used.len()
        ));
    }
    if metals > 0 {
        warnings.push(format!("{metals} of {} materials have bare metal: each has a reflection colour texture (_spec), and its colour texture is dark where the metal is", specs.len()));
    }
    if textures > 0 && prefix.is_empty() {
        warnings.push("the material file names its textures by file name alone, as they sit beside it; name a texture folder to write their path".to_string());
    }

    let mut paths = vec![
        out_dir.join(format!("{stem}.{}", endings[0])),
        out_dir.join(format!("{stem}.{}", endings[1])),
        out_dir.join(format!("{stem}.mtl")),
    ];
    fs::write(&paths[0], &main)?;
    fs::write(&paths[1], &companion)?;
    let mut material_tree = crate::build::material_file(&specs);
    if !material_sources.is_empty() {
        let (tree, _, missing) = pick_materials(&material_tree, &material_sources);
        material_tree = tree;
        if !missing.is_empty() && !options.materials.is_empty() {
            warnings.push(format!("no source material file has {}; written as made from the model", missing.join(", ")));
        }
    }
    fs::write(&paths[2], crate::xmlb::write(&material_tree))?;

    // Read the companion back from disk and compare it with the source, laid out the same way.
    let source = crate::build::prepare(&model.mesh).map_err(|e| bad(e.message))?;
    let container = Container::parse(&fs::read(&paths[1])?).map_err(|e| bad(e.to_string()))?;
    let chunk = container.find(chunk::GEOMETRY).ok_or_else(|| bad("the written file has no geometry".to_string()))?;
    let geometry = Geometry::parse(&chunk.data).map_err(|e| bad(e.to_string()))?;
    for problem in geometry.problems() {
        warnings.push(format!("written geometry: {problem}"));
    }
    let back = Mesh::decode(&geometry).map_err(|e| bad(e.to_string()))?;
    if back.positions.len() != source.positions.len() || back.parts != source.parts {
        return Err(bad("the written mesh does not read back with the same vertices and triangles".to_string()));
    }
    if let Some(skeleton) = &model.skeleton {
        if back.joints != source.joints || back.weights != source.weights {
            return Err(bad("the written mesh does not read back with the same bone weights".to_string()));
        }
        let file = Container::parse(&fs::read(&paths[0])?).map_err(|e| bad(e.to_string()))?;
        let bones = file
            .find(chunk::COMPILED_BONES)
            .ok_or_else(|| bad("the written file has no bones".to_string()))
            .and_then(|c| Skeleton::parse(&c.data).map_err(|e| bad(e.to_string())))?;
        if bones.bones != skeleton.bones {
            return Err(bad("the written bones do not read back the same".to_string()));
        }
    }

    // Animation: one database beside the mesh, read back and compared key by key.
    let mut clips = 0;
    let (mut rotation_error, mut key_position_error) = (0.0f32, 0.0f32);
    if model.skeleton.is_some() && !model.motions.is_empty() {
        let path = out_dir.join(format!("{stem}.dba"));
        let bytes = crate::build::animation_file(&model.motions, &format!("animations/{}", clean_name(&stem))).map_err(|e| bad(e.message))?;
        fs::write(&path, bytes)?;
        let back = read_motions(&path)?;
        if back.len() != model.motions.len() {
            return Err(bad("the written animation does not read back with the same clips".to_string()));
        }
        for (a, b) in back.iter().zip(&model.motions) {
            let same_keys = a.bones.len() == b.bones.len()
                && a.bones.iter().zip(&b.bones).all(|(x, y)| {
                    x.bone == y.bone
                        && x.rotations.iter().map(|k| k.0).eq(y.rotations.iter().map(|k| k.0))
                        && x.positions.iter().map(|k| k.0).eq(y.positions.iter().map(|k| k.0))
                });
            if !same_keys {
                return Err(bad(format!("clip {} does not read back with the same bones and frames", b.name)));
            }
            for (x, y) in a.bones.iter().zip(&b.bones) {
                for (p, q) in x.rotations.iter().zip(&y.rotations) {
                    let along = (0..4).map(|i| p.1[i] * q.1[i]).sum::<f32>().abs().min(1.0);
                    rotation_error = rotation_error.max(2.0 * along.acos().to_degrees());
                }
                for (p, q) in x.positions.iter().zip(&y.positions) {
                    key_position_error = key_position_error.max((0..3).map(|i| (p.1[i] - q.1[i]).abs()).fold(0.0, f32::max));
                }
            }
        }
        clips = back.len();
        paths.push(path);
        warnings.push("the animation clips' start places and size words are guesses; no game has read them yet".to_string());
    } else if !model.motions.is_empty() {
        warnings.push("the animations move nothing the mesh is bound to and were left out".to_string());
    }
    if let (Some(factor), Some(height), Some(skeleton)) = (grow, options.height, &model.skeleton) {
        let tall = write_tall(out_dir, &stem, factor, &model.mesh, skeleton, &model.motions, options.skeleton.as_deref())?;
        warnings.push(format!(
            "on the skeleton it stands {stands:.3} m; to stand {height} m, scale the placed character by {factor:.3}"
        ));
        warnings.push(format!(
            "also written at {height} m: {stem}_tall, on a copy of the skeleton enlarged by {factor:.3}; an animation made for the skeleton's own size that carries bone places would pull it back to that size"
        ));
        extra_files.extend(tall);
    }
    let position_error = back
        .positions
        .iter()
        .zip(&source.positions)
        .map(|(a, b)| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt())
        .fold(0.0f32, f32::max);
    let uv_error = back
        .uvs
        .iter()
        .zip(&source.uvs)
        .map(|(a, b)| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()))
        .fold(0.0f32, f32::max);
    paths.append(&mut writer.files);
    paths.append(&mut extra_files);
    Ok(Converted {
        clips,
        rotation_error,
        key_position_error,
        textures,
        texture_error,
        files: paths,
        vertices: back.positions.len(),
        triangles: back.parts.iter().map(|p| p.indices.len() / 3).sum(),
        materials: specs.len(),
        position_error,
        uv_error,
        normal_agreement: back.normal_agreement().unwrap_or(0.0),
        warnings,
    })
}

/// Counts for one kind of decoded chunk.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    pub seen: usize,
    pub identical: usize,
    pub consistent: usize,
}

/// Compiled bones chunks against the rules this library builds them by.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BoneTally {
    pub seen: usize,
    /// Chunks whose parent-relative places follow from the world places within 0.001.
    pub locals: usize,
    /// Chunks whose every bone has the two ids `Skeleton::from_world` gives.
    pub ids: usize,
    /// Chunks that repeat the file's material name after the bone names exactly when the
    /// names end on a multiple of 8.
    pub trailing: usize,
}

/// Skinned meshes built again from their decoded values.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SkinTally {
    pub seen: usize,
    /// Meshes whose submesh table, index bytes, vertex bytes and bone bytes come back the same.
    pub rebuilt: usize,
    /// Meshes whose stream count word equals the number of streams.
    pub stream_count_rule: usize,
    /// Meshes that store eight weights per vertex exactly when some vertex has more than four.
    pub width_rule: usize,
    /// Tangent frame quaternions: all, those that come back byte for byte, and those that
    /// come back more than one step away in some value.
    pub frames: u64,
    pub frames_same: u64,
    pub frames_far: u64,
    /// Separately stored normals: all, and those that come back byte for byte.
    pub normals: u64,
    pub normals_same: u64,
}

/// What a round trip over a folder found.
#[derive(Debug, Default)]
pub struct RoundTrip {
    pub files: usize,
    pub containers_identical: usize,
    /// Chunks decoded field by field and written back, by chunk name.
    pub decoded: BTreeMap<&'static str, Tally>,
    /// Chunks carried as bytes, by chunk name. These test only the container's layout.
    pub carried: BTreeMap<String, usize>,
    /// Split textures joined from their files, how many split again into the same bytes, and
    /// how many have a largest mip level this program can decode.
    pub textures: usize,
    pub textures_identical: usize,
    pub textures_decoded: usize,
    /// Stored tangent frames against the frames this library works out from the UVs:
    /// vertices compared, those whose tangent points the same way, and of those the ones
    /// whose third direction does too.
    pub uv_frames: [u64; 3],
    /// Binary XML files read, and how many came back byte for byte.
    pub xml_files: usize,
    pub xml_identical: usize,
    /// Geometry chunks whose vertices decode, whose decoded bounds match the stored scale box
    /// within a millimetre (the model box differs when child nodes move their submeshes), and whose normals lie on the face side for 90% of corners.
    pub meshes_decoded: usize,
    pub bounds_match: usize,
    pub normals_agree: usize,
    /// Vertex streams and static tangent streams that come back byte for byte when encoded
    /// again from their decoded values.
    pub vertices_reencoded: usize,
    pub frames_seen: usize,
    pub frames_reencoded: usize,
    /// Static meshes built again from their decoded values: how many come back with the same
    /// submesh table, index bytes and positions (within 0.1 mm), how many submeshes get a
    /// texture density within 5% of the stored one, and how many draw lists match byte for byte.
    pub static_seen: usize,
    pub static_rebuilt: usize,
    pub density_seen: usize,
    pub density_close: usize,
    pub draw_seen: usize,
    pub draw_same: usize,
    /// Single tangent frames across all static meshes, and how many re-encode differently.
    pub frame_total: u64,
    pub frame_differing: u64,
    pub skins: SkinTally,
    /// Mesh info chunks built from the companion file's geometry: seen, the same in every
    /// field, and (as `consistent`) the same but for the distances or the slot values.
    pub static_info: Tally,
    pub skin_info: Tally,
    pub bones: BoneTally,
    /// Packed animation rotations, and how many pack again into the same six bytes.
    pub rotation_keys: u64,
    pub rotation_keys_same: u64,
    /// Files that miss one of those three, with the measurement.
    pub notes: Vec<String>,
    /// One line per file that did not come back byte for byte, or that could not be read.
    pub failures: Vec<String>,
}

impl RoundTrip {
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }

    pub fn summary(&self) -> String {
        let mut out = format!(
            "{} files, {} containers byte identical, {} failures\n",
            self.files,
            self.containers_identical,
            self.failures.len()
        );
        for (name, t) in &self.decoded {
            let _ = writeln!(
                out,
                "  decoded {name}: {} chunks, {} byte identical, {} internally consistent",
                t.seen, t.identical, t.consistent
            );
        }
        let _ = writeln!(
            out,
            "  vertices decoded: {} meshes, {} with bounds matching the stored box, {} with normals on the face side",
            self.meshes_decoded, self.bounds_match, self.normals_agree
        );
        let _ = writeln!(
            out,
            "  encoded again from decoded values: {} of {} vertex streams and {} of {} static tangent streams byte identical; {} of {} single tangent frames differ",
            self.vertices_reencoded, self.meshes_decoded, self.frames_reencoded, self.frames_seen, self.frame_differing, self.frame_total
        );
        let _ = writeln!(
            out,
            "  static meshes built again from decoded values: {} of {} the same; {} of {} submesh densities within 5%; {} of {} draw lists byte identical",
            self.static_rebuilt, self.static_seen, self.density_close, self.density_seen, self.draw_same, self.draw_seen
        );
        let s = &self.skins;
        let _ = writeln!(
            out,
            "  skinned meshes built again from decoded values: {} of {} the same (table, indices, vertices, bones); stream count word holds on {}, weight width rule on {}; {} of {} frame quaternions byte identical, {} more than one step off; {} of {} stored normals byte identical",
            s.rebuilt, s.seen, s.stream_count_rule, s.width_rule, s.frames_same, s.frames, s.frames_far, s.normals_same, s.normals
        );
        let b = &self.bones;
        let _ = writeln!(
            out,
            "  bones against the build rules: {} chunks; parent-relative places follow from world places in {}, both ids are name checksums in {}, the trailing material name rule holds in {}",
            b.seen, b.locals, b.ids, b.trailing
        );
        let _ = writeln!(
            out,
            "  animation rotations packed again from their values: {} of {} byte identical",
            self.rotation_keys_same, self.rotation_keys
        );
        for (what, t) in [("static", &self.static_info), ("skinned", &self.skin_info)] {
            let _ = writeln!(
                out,
                "  {what} mesh info built from the geometry: {} of {} the same in every field, {} more but for distances or slot values",
                t.identical, t.seen, t.consistent
            );
        }
        let _ = writeln!(
            out,
            "  split textures: {} joined, {} split again byte identical, {} with a decodable largest level",
            self.textures, self.textures_identical, self.textures_decoded
        );
        let _ = writeln!(
            out,
            "  tangent frames worked out from the UVs: {} vertices, tangent the same way on {}, third direction the same way on {} of those",
            self.uv_frames[0], self.uv_frames[1], self.uv_frames[2]
        );
        let _ = writeln!(out, "  binary XML: {} files, {} byte identical", self.xml_files, self.xml_identical);
        for (name, count) in &self.carried {
            let _ = writeln!(out, "  carried as bytes {name}: {count} chunks");
        }
        out
    }
}

/// Read every container under `root`, write it back from the parsed form, and compare bytes.
///
/// Chunks this library can decode are decoded and re-encoded field by field, so they test
/// the writer's layout rules and not only the container's.
pub fn round_trip(root: &Path) -> io::Result<RoundTrip> {
    let mut result = RoundTrip::default();
    let mut files = Vec::new();
    collect(root, &mut files)?;
    files.sort();
    for path in files {
        result.files += 1;
        let name = path.strip_prefix(root).unwrap_or(&path).display().to_string();
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".dds") || lower.ends_with(".dds.a") {
            result.files -= 1;
            result.textures += 1;
            match texture_round_trip(&path) {
                Ok(decoded) => {
                    result.textures_identical += 1;
                    result.textures_decoded += decoded as usize;
                }
                Err(e) => result.failures.push(format!("{name}: {e}")),
            }
            continue;
        }
        let data = fs::read(&path)?;
        if crate::xmlb::is_xmlb(&data) {
            result.files -= 1;
            result.xml_files += 1;
            match crate::xmlb::parse(&data) {
                Ok(tree) => {
                    let written = crate::xmlb::write(&tree);
                    if written == data {
                        result.xml_identical += 1;
                    } else {
                        result.failures.push(format!("{name}: binary XML differs at byte {}", first_difference(&written, &data)));
                    }
                }
                Err(e) => result.failures.push(format!("{name}: binary XML: {e}")),
            }
            continue;
        }
        if XML_EXTENSIONS.iter().any(|x| name.to_ascii_lowercase().ends_with(x)) {
            result.files -= 1;
            result.notes.push(format!("{name}: not binary XML, skipped"));
            continue;
        }
        let mut container = match Container::parse(&data) {
            Ok(c) => c,
            Err(e) => {
                result.failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        let mut ok = true;
        let draw = container.find(chunk::DRAW_LIST).map(|c| c.data.clone());
        for c in &mut container.chunks {
            let kind = chunk::name(c.kind);
            let Some(decoded) = decode(c.kind, &c.data) else {
                let label = if kind == "unknown" { format!("0x{:08X}", c.kind) } else { kind.to_string() };
                *result.carried.entry(label).or_default() += 1;
                continue;
            };
            if c.kind == chunk::GEOMETRY {
                if let Ok(g) = Geometry::parse(&c.data) {
                    measure(&mut result, &name, &g, draw.as_deref());
                }
            }
            if c.kind == chunk::CLIP_DATA {
                if let Ok(clips) = ClipData::parse(&c.data) {
                    // Packed rotations, unpacked and packed again.
                    for t in clips.clips.iter().flat_map(|c| &c.controllers).filter_map(|c| c.rotation.as_ref()) {
                        if t.format >> 8 != 0x82 {
                            continue;
                        }
                        for raw in clips.blobs[t.values].chunks_exact(6) {
                            result.rotation_keys += 1;
                            if crate::anim::pack_rotation(crate::anim::unpack_rotation(raw)) == raw {
                                result.rotation_keys_same += 1;
                            }
                        }
                    }
                }
            }
            let tally = result.decoded.entry(kind).or_default();
            tally.seen += 1;
            match decoded {
                Ok(d) => {
                    if d.problems.is_empty() {
                        tally.consistent += 1;
                    } else {
                        result.failures.push(format!("{name}: {kind}: {}", d.problems[0]));
                    }
                    if d.written == c.data {
                        tally.identical += 1;
                    } else {
                        ok = false;
                        result.failures.push(format!(
                            "{name}: {kind} differs at byte {}",
                            first_difference(&d.written, &c.data)
                        ));
                    }
                    c.data = d.written;
                }
                Err(e) => {
                    ok = false;
                    result.failures.push(format!("{name}: {kind}: {e}"));
                }
            }
        }
        // Bones: the stored parent-relative places and ids against the ones this library makes.
        if let Some(s) = container.find(chunk::COMPILED_BONES).and_then(|c| Skeleton::parse(&c.data).ok()) {
            let t = &mut result.bones;
            t.seen += 1;
            let error = s.local_error();
            if error < 1e-3 {
                t.locals += 1;
            } else {
                result.notes.push(format!("{name}: bone places relative to parents are {error:.4} from the world places"));
            }
            if s.ids_as_built() == s.bones.len() {
                t.ids += 1;
            }
            let material = container.find(chunk::MATERIAL_NAME).and_then(|c| MaterialName::parse(&c.data).ok()).map(|m| m.name);
            let names_end = 4 + 68 * s.bones.len() + s.bones.iter().map(|b| b.name.len() + 1).sum::<usize>();
            let expected = if names_end % 8 == 0 { material } else { None };
            if s.trailing_material == expected {
                t.trailing += 1;
            }
        }
        // A mesh info chunk has to follow from the geometry in the companion file.
        if let Some(info) = container.find(chunk::MESH_INFO).and_then(|c| MeshInfo::parse(&c.data).ok()) {
            let geometry = fs::read(format!("{}m", path.display()))
                .ok()
                .and_then(|d| Container::parse(&d).ok())
                .and_then(|c| c.find(chunk::GEOMETRY).and_then(|c| Geometry::parse(&c.data).ok()));
            if let Some(g) = geometry {
                let skinned = g.stream(stream::VERTS_UVS).is_some();
                let built = if skinned { crate::build::skin_mesh_info(&g) } else { crate::build::mesh_info(&g, info.unknown_f[1]) };
                let tally = if skinned { &mut result.skin_info } else { &mut result.static_info };
                tally.seen += 1;
                if built == info {
                    tally.identical += 1;
                } else {
                    let mut off = Vec::new();
                    for (what, same) in [
                        ("flags", built.flags == info.flags),
                        ("counts", (built.vertex_count, built.index_count, built.submesh_count) == (info.vertex_count, info.index_count, info.submesh_count)),
                        ("distances", built.unknown_f == info.unknown_f),
                        ("box", (built.min, built.max) == (info.min, info.max)),
                        ("sizes", built.unknown_u == info.unknown_u),
                        ("vertex format", built.vertex_format == info.vertex_format),
                        ("reserved", built.reserved == info.reserved),
                        ("slots", built.slots == info.slots),
                    ] {
                        if !same {
                            off.push(what);
                        }
                    }
                    if off == ["slots"] || off == ["distances"] || off == ["distances", "slots"] {
                        tally.consistent += 1;
                    }
                    result.notes.push(format!(
                        "{name}: mesh info built from the geometry differs in {} (stored sizes {:?}, distances {:?}, flags {})",
                        off.join(", "),
                        info.unknown_u,
                        info.unknown_f,
                        info.flags
                    ));
                }
            }
        }
        let written = container.write();
        if written == data {
            result.containers_identical += 1;
        } else if ok {
            result.failures.push(format!("{name}: container differs at byte {}", first_difference(&written, &data)));
        }
    }
    Ok(result)
}

fn rebuild(result: &mut RoundTrip, name: &str, g: &Geometry, mesh: &Mesh, draw: Option<&[u8]>) {
    use crate::build;
    result.static_seen += 1;
    if let Some(original) = draw {
        result.draw_seen += 1;
        if build::draw_list(g) == original {
            result.draw_same += 1;
        } else if g.submeshes.iter().all(|s| s.node == 0) {
            result.notes.push(format!("{name}: single-node draw list differs"));
        }
    }
    let full: Vec<f32> = g.submeshes.iter().map(|s| f32::from_bits(s.unknown1)).collect();
    let built = build::prepare(mesh).and_then(|laid| {
        let spec = build::StaticSpec { mesh: &laid, lod_distance: f32::from_bits(g.unknown).sqrt(), full_areas: Some(&full) };
        build::static_geometry(&spec)
    });
    let built = match built {
        Ok(b) => b,
        Err(e) => {
            result.notes.push(format!("{name}: cannot build again: {e}"));
            return;
        }
    };
    let same_table = built.submeshes.len() == g.submeshes.len()
        && built.submeshes.iter().zip(&g.submeshes).all(|(a, b)| {
            (a.material, a.node, a.first_index, a.index_count, a.first_vertex, a.page_base, a.vertex_count)
                == (b.material, b.node, b.first_index, b.index_count, b.first_vertex, b.page_base, b.vertex_count)
        });
    let same_indices = built.stream(stream::INDICES).map(|s| &s.data) == g.stream(stream::INDICES).map(|s| &s.data);
    let same_positions = Mesh::decode(&built).is_ok_and(|again| {
        again.positions.len() == mesh.positions.len()
            && again.positions.iter().zip(&mesh.positions).all(|(a, b)| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-4))
    });
    if same_table && same_indices && same_positions && built.streams.len() == g.streams.len() {
        result.static_rebuilt += 1;
    } else {
        result.notes.push(format!("{name}: built again differs (table {same_table}, indices {same_indices}, positions {same_positions})"));
    }
    for (a, b) in built.submeshes.iter().zip(&g.submeshes) {
        let (mine, theirs) = (f32::from_bits(a.unknown0), f32::from_bits(b.unknown0));
        result.density_seen += 1;
        if (mine - theirs).abs() <= 0.05 * theirs.abs().max(1e-6) {
            result.density_close += 1;
        }
    }
}

fn rebuild_skin(result: &mut RoundTrip, name: &str, g: &Geometry, mesh: &Mesh) {
    use crate::build;
    result.skins.seen += 1;
    if g.flags2 as usize == g.streams.len() {
        result.skins.stream_count_rule += 1;
    }
    let wide = mesh.weights.iter().any(|w| w[4..].iter().any(|&v| v != 0));
    if wide == g.stream(stream::BONE_MAP_32).is_some() {
        result.skins.width_rule += 1;
    }
    if let Some(s) = g.stream(stream::NORMALS) {
        let again = crate::encode::packed_normals(mesh);
        result.skins.normals += s.count() as u64;
        result.skins.normals_same += again.chunks_exact(4).zip(s.data.chunks_exact(4)).filter(|(a, b)| a == b).count() as u64;
    }
    // The frame quaternion carries a normal of its own, which a separate normal stream overrides.
    let mut source = mesh.clone();
    if let Some(s) = g.stream(stream::TANGENTS) {
        source.normals = s
            .data
            .chunks_exact(8)
            .map(|e| crate::mesh::decode_tangent_frame(std::array::from_fn(|i| u16::from_le_bytes([e[2 * i], e[2 * i + 1]]))).0)
            .collect();
    }
    let full: Vec<f32> = g.submeshes.iter().map(|s| f32::from_bits(s.unknown1)).collect();
    let built = build::prepare(&source).and_then(|laid| {
        build::skin_geometry(&build::SkinSpec {
            mesh: &laid,
            distance_squared: f32::from_bits(g.unknown),
            full_areas: Some(&full),
            separate_normals: g.stream(stream::NORMALS).is_some(),
        })
    });
    let built = match built {
        Ok(b) => b,
        Err(e) => {
            result.notes.push(format!("{name}: cannot build the skinned mesh again: {e}"));
            return;
        }
    };
    let same = |tag: u32| built.stream(tag).map(|s| &s.data) == g.stream(tag).map(|s| &s.data);
    let same_table = built.submeshes.len() == g.submeshes.len()
        && built.submeshes.iter().zip(&g.submeshes).all(|(a, b)| {
            (a.material, a.node, a.first_index, a.index_count, a.first_vertex, a.page_base, a.vertex_count)
                == (b.material, b.node, b.first_index, b.index_count, b.first_vertex, b.page_base, b.vertex_count)
        });
    let (indices, vertices) = (same(stream::INDICES), same(stream::VERTS_UVS));
    let bones = same(stream::BONE_MAP) && same(stream::BONE_MAP_32);
    if same_table && indices && vertices && bones {
        result.skins.rebuilt += 1;
    } else {
        result.notes.push(format!(
            "{name}: skinned mesh built again differs (table {same_table}, indices {indices}, vertices {vertices}, bones {bones})"
        ));
    }
    if let (Some(a), Some(b), true) = (built.stream(stream::TANGENTS), g.stream(stream::TANGENTS), vertices) {
        for (x, y) in a.data.chunks_exact(8).zip(b.data.chunks_exact(8)) {
            result.skins.frames += 1;
            if x == y {
                result.skins.frames_same += 1;
            } else if (0..4).any(|i| {
                let v = |e: &[u8]| i16::from_le_bytes([e[2 * i], e[2 * i + 1]]) as i32;
                (v(x) - v(y)).abs() > 1
            }) {
                result.skins.frames_far += 1;
            }
        }
    }
}

fn measure(result: &mut RoundTrip, name: &str, g: &Geometry, draw: Option<&[u8]>) {
    let mesh = match Mesh::decode(g) {
        Ok(m) => m,
        Err(e) => {
            result.notes.push(format!("{name}: vertices: {e}"));
            return;
        }
    };
    result.meshes_decoded += 1;
    let verts = g.stream(stream::VERTS_UVS).or_else(|| g.stream(stream::VERTS_UVS_2));
    if let Some(s) = verts {
        if crate::encode::vertices(&mesh, g.scale_min, g.scale_max, s.element_size == 16) == s.data {
            result.vertices_reencoded += 1;
        } else {
            result.notes.push(format!("{name}: vertex stream does not re-encode to the same bytes"));
        }
    }
    if g.stream(stream::VERTS_UVS_2).is_some() {
        rebuild(result, name, g, &mesh, draw);
    } else if !mesh.joints.is_empty() {
        rebuild_skin(result, name, g, &mesh);
    }
    if let Some(s) = g.stream(stream::QTANGENTS) {
        result.frames_seen += 1;
        let again = crate::encode::packed_frames(&mesh);
        result.frame_total += s.count() as u64;
        if again == s.data {
            result.frames_reencoded += 1;
        } else {
            let differing = again.chunks_exact(8).zip(s.data.chunks_exact(8)).filter(|(a, b)| a != b).count();
            result.frame_differing += differing as u64;
        }
    }
    if mesh.tangents.len() == mesh.positions.len() && mesh.bitangents.len() == mesh.positions.len() && mesh.uvs.len() == mesh.positions.len() {
        let (tangents, bitangents) = crate::build::frames_from_uvs(&mesh);
        let dot = |a: &[f32], b: &[f32]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        for i in 0..mesh.positions.len() {
            result.uv_frames[0] += 1;
            if dot(&mesh.tangents[i], &tangents[i]) > 0.5 {
                result.uv_frames[1] += 1;
                result.uv_frames[2] += (dot(&mesh.bitangents[i], &bitangents[i]) > 0.0) as u64;
            }
        }
    }
    if let Some((min, max)) = mesh.bounds() {
        let off = (0..3).map(|i| (min[i] - g.scale_min[i]).abs().max((max[i] - g.scale_max[i]).abs())).fold(0.0f32, f32::max);
        if off < 0.001 {
            result.bounds_match += 1;
        } else {
            result.notes.push(format!("{name}: decoded bounds are {off:.3} m from the stored box"));
        }
    }
    match mesh.normal_agreement() {
        Some(share) if share >= 0.9 => result.normals_agree += 1,
        Some(share) => result.notes.push(format!("{name}: normals on the face side for {:.1}% of corners", share * 100.0)),
        None => result.notes.push(format!("{name}: no normals to check")),
    }
}

/// Join a split texture, split it again and compare every piece with its file. Returns
/// whether the largest mip level decodes.
fn texture_round_trip(head: &Path) -> io::Result<bool> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let texture = crate::dds::read_split(head)?;
    let is_alpha = head.to_string_lossy().ends_with(".a");
    let (head_bytes, parts) = texture.split(!is_alpha);
    if head_bytes != fs::read(head)? {
        return Err(bad("the header file differs after joining and splitting".to_string()));
    }
    let text = head.to_string_lossy();
    let base = text.strip_suffix(".a").unwrap_or(&text);
    for (k, part) in parts.iter().enumerate() {
        let path = format!("{base}.{}{}", k + 1, if is_alpha { "a" } else { "" });
        if *part != fs::read(&path)? {
            return Err(bad(format!("part {} differs after joining and splitting", k + 1)));
        }
    }
    Ok(crate::dds::decode(texture.format(), texture.width() as usize, texture.height() as usize, &texture.mips[0]).is_ok())
}

fn first_difference(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()))
}

/// Every file under a folder, whatever its kind.
fn every_file(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    if dir.is_file() {
        out.push(dir.to_path_buf());
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            every_file(&entry.path(), out)?;
        } else {
            out.push(entry.path());
        }
    }
    Ok(())
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    if dir.is_file() {
        out.push(dir.to_path_buf());
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect(&path, out)?;
        } else if kind.is_file() {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            let text = path.to_string_lossy().to_ascii_lowercase();
            if EXTENSIONS.contains(&ext.as_str()) || XML_EXTENSIONS.contains(&ext.as_str()) || ext == "dds" || text.ends_with(".dds.a") {
                out.push(path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materials_are_taken_from_the_sources_in_the_mesh_order() {
        let own = crate::xmlb::parse_text(r#"<Material MtlFlags="524544"><SubMaterials><Material Name="Mouth_M" Shader="Illum"/><Material Name="body_m" Shader="Illum"/><Material Name="extra" Shader="Illum"/></SubMaterials></Material>"#).unwrap();
        let body = crate::xmlb::parse_text(r#"<Material><SubMaterials><Material Name="eyes"/><Material Name="BODY_M" Shader="HumanSkin"><Textures><Texture Map="Diffuse" File="b.dds"/></Textures></Material></SubMaterials></Material>"#).unwrap();
        let head = crate::xmlb::parse_text(r#"<Material><SubMaterials><Material Name="body_m" Shader="Wrong"/><Material Name="mouth_m" Shader="HumanSkin"/></SubMaterials></Material>"#).unwrap();
        let (tree, lines, missing) = pick_materials(&own, &[("body.mtl".into(), body), ("head.mtl".into(), head)]);
        let subs = sub_materials(&tree);
        let names: Vec<&str> = subs.iter().map(|m| m.attribute("Name").unwrap()).collect();
        assert_eq!(names, ["mouth_m", "BODY_M", "extra"]);
        assert_eq!(subs[1].attribute("Shader"), Some("HumanSkin"), "the first source that has a name gives it");
        assert_eq!(subs[1].children[0].children[0].attribute("File"), Some("b.dds"));
        assert_eq!(subs[2].attribute("Shader"), Some("Illum"));
        assert_eq!(tree.attribute("MtlFlags"), Some("524544"));
        assert_eq!(missing, ["extra"]);
        assert_eq!(lines[0], "  0 Mouth_M: from head.mtl");
    }

    /// A box from -half to +half about (0, 0, 1.2), all on bone 1, with its +x side left out
    /// when `open`.
    fn worn_box(half: f32, open: bool) -> Mesh {
        let mut mesh = Mesh::default();
        let mut indices = Vec::new();
        for (axis, sign) in [(0, 1.0f32), (0, -1.0), (1, 1.0), (1, -1.0), (2, 1.0), (2, -1.0)] {
            if open && axis == 0 && sign > 0.0 {
                continue;
            }
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let base = mesh.positions.len() as u32;
            for (du, dv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let mut p = [0.0, 0.0, 1.2];
                p[axis] += sign * half;
                p[u] += du * half;
                p[v] += dv * half;
                let mut n = [0.0; 3];
                n[axis] = sign;
                mesh.positions.push(p);
                mesh.normals.push(n);
                mesh.uvs.push([0.5, 0.5]);
                mesh.joints.push([1, 0, 0, 0, 0, 0, 0, 0]);
                mesh.weights.push([255, 0, 0, 0, 0, 0, 0, 0]);
            }
            // Wound to face outward on every side.
            if sign > 0.0 {
                indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
            } else {
                indices.extend([base, base + 2, base + 1, base, base + 3, base + 2]);
            }
        }
        // Enough flesh on the bone to be looked from, at the box's corners.
        for k in 0..40 {
            mesh.positions.push(mesh.positions[k % 4]);
            mesh.normals.push(mesh.normals[k % 4]);
            mesh.uvs.push([0.5, 0.5]);
            mesh.joints.push([1, 0, 0, 0, 0, 0, 0, 0]);
            mesh.weights.push([255, 0, 0, 0, 0, 0, 0, 0]);
        }
        mesh.parts.push(crate::mesh::Part { material: 0, node: 0, indices });
        mesh
    }

    #[test]
    fn open_armour_is_warned_of_and_a_body_closes_it() {
        let at = |position: [f32; 3]| crate::skeleton::Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let skeleton = Skeleton::from_world(&[("Root".to_string(), None, at([0.0, 0.0, 0.0])), ("Chest".to_string(), Some(0), at([0.0, 0.0, 1.2]))]).unwrap();
        let folder = std::env::temp_dir().join(format!("3dtocgf_body_{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let armour = folder.join("armour.glb");
        fs::write(&armour, crate::glb::to_glb(&worn_box(0.3, true), Some(&skeleton), "armour", &[], &[])).unwrap();
        let files = crate::build::skin_files(&worn_box(0.25, false), &skeleton, "body").unwrap();
        let body = folder.join("body.skin");
        fs::write(&body, &files.main).unwrap();
        fs::write(folder.join("body.skinm"), &files.companion).unwrap();
        let mtl = crate::xmlb::parse_text(r#"<Material><SubMaterials><Material Name="skin_m" Shader="HumanSkin"/></SubMaterials></Material>"#).unwrap();
        fs::write(folder.join("body.mtl"), crate::xmlb::write(&mtl)).unwrap();

        let bare = convert(&armour, &folder.join("bare"), &ConvertOptions::default()).unwrap();
        assert!(bare.warnings.iter().any(|w| w.starts_with("the inside shows from outside through gaps at 1 of the 1 bones") && w.contains("Chest") && w.contains("right (+x)") && w.contains("--body")), "{:?}", bare.warnings);

        let options = ConvertOptions { body: Some(body.clone()), ..ConvertOptions::default() };
        let worn = convert(&armour, &folder.join("worn"), &options).unwrap();
        assert!(!worn.warnings.iter().any(|w| w.contains("through gaps")), "{:?}", worn.warnings);
        assert!(worn.warnings.iter().any(|w| w.starts_with("put the body") && w.contains("carried up to 0.000 m")), "{:?}", worn.warnings);
        assert_eq!(worn.materials, 2);
        let written = crate::xmlb::parse_any(&fs::read(folder.join("worn").join("armour.mtl")).unwrap()).unwrap();
        let subs = sub_materials(&written);
        assert_eq!(subs[1].attribute("Name"), Some("skin_m"));
        assert_eq!(subs[1].attribute("Shader"), Some("HumanSkin"), "the body's own material file gives its sub-material");
        let (_, gaps) = crate::examine::see_through(&[&read_parts_skin(&folder.join("worn").join("armour.skin")).unwrap().0.mesh], &skeleton);
        assert_eq!(gaps, []);

        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_statue_is_put_back_on_its_skeleton() {
        let at = |position: [f32; 3]| crate::skeleton::Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let skeleton = Skeleton::from_world(&[("Hips".to_string(), None, at([0.0, 0.0, 1.0])), ("Arm".to_string(), Some(0), at([0.3, 0.0, 1.4]))]).unwrap();
        // A skinned arm: a grid of points from the shoulder out along +x, each with its own
        // texture coordinates, on Arm (the first column shared with Hips).
        let mut arm = Mesh::default();
        let (cols, rows) = (8usize, 4usize);
        for c in 0..cols {
            for r in 0..rows {
                let a = r as f32 / rows as f32 * std::f32::consts::TAU;
                arm.positions.push([0.3 + 0.05 * c as f32, 0.05 * a.cos(), 1.4 + 0.05 * a.sin()]);
                arm.normals.push([0.0, a.cos(), a.sin()]);
                arm.uvs.push([c as f32 / 16.0, r as f32 / 16.0]);
                arm.joints.push([1, 0, 0, 0, 0, 0, 0, 0]);
                arm.weights.push(if c == 0 { [128, 127, 0, 0, 0, 0, 0, 0] } else { [255, 0, 0, 0, 0, 0, 0, 0] });
                if c == 0 {
                    arm.joints.last_mut().unwrap()[1] = 0;
                }
            }
        }
        let mut indices = Vec::new();
        for c in 0..cols - 1 {
            for r in 0..rows {
                let (a, b, d, e) = (c * rows + r, c * rows + (r + 1) % rows, (c + 1) * rows + r, (c + 1) * rows + (r + 1) % rows);
                indices.extend([a, b, e, a, e, d].map(|i| i as u32));
            }
        }
        arm.parts.push(crate::mesh::Part { material: 0, node: 0, indices });
        let folder = std::env::temp_dir().join(format!("3dtocgf_rig_{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let files = crate::build::skin_files(&arm, &skeleton, "arm").unwrap();
        fs::write(folder.join("arm.skin"), &files.main).unwrap();
        fs::write(folder.join("arm.skinm"), &files.companion).unwrap();

        // The statue: the arm raised 60 degrees about its joint, and a plate 2 cm above it
        // (its own material, made at rest and raised with the arm).
        let (s, c) = (30f32.to_radians().sin(), 30f32.to_radians().cos());
        let raise = |p: [f32; 3]| {
            let d = [p[0] - 0.3, p[1], p[2] - 1.4];
            // 60 degrees about -y: +x turns towards +z.
            let (s2, c2) = (2.0 * s * c, c * c - s * s);
            [0.3 + c2 * d[0] - s2 * d[2], d[1], 1.4 + s2 * d[0] + c2 * d[2]]
        };
        let mut statue = arm.clone();
        statue.joints.clear();
        statue.weights.clear();
        statue.positions = statue.positions.iter().map(|&p| raise(p)).collect();
        let plate_rest = [[0.45, -0.03, 1.47], [0.55, -0.03, 1.47], [0.55, 0.03, 1.47], [0.45, 0.03, 1.47]];
        let first = statue.positions.len() as u32;
        for p in plate_rest {
            statue.positions.push(raise(p));
            statue.normals.push([0.0, 0.0, 1.0]);
            statue.uvs.push([0.9, 0.9]);
        }
        statue.parts.push(crate::mesh::Part { material: 1, node: 0, indices: vec![first, first + 1, first + 2, first, first + 2, first + 3] });
        let mut images = vec![crate::mesh::Images::default(); 2];
        images[0].name = Some("skin".into());
        images[1].name = Some("plate".into());
        fs::write(folder.join("statue.glb"), crate::glb::to_glb(&statue, None, "statue", &images, &[])).unwrap();
        fs::write(folder.join("plan.txt"), "skeleton arm.skin\nmatch skin with arm.skin\n").unwrap();

        let lines = rig_statue(&folder.join("statue.glb"), &folder.join("plan.txt"), &folder.join("rigged.glb")).unwrap();
        assert!(lines[0].contains("matched 32 of 32 vertices"), "{lines:?}");
        let back = crate::gltf::parse(&fs::read(folder.join("rigged.glb")).unwrap()).unwrap();
        assert_eq!(back.materials, ["skin", "plate"]);
        let rigged = back.skeleton.unwrap();
        assert_eq!(rigged.bones.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Hips", "Arm"]);
        // Every arm vertex is back where the skinned arm has it, and the plate where it was made.
        let near = |p: [f32; 3], q: [f32; 3]| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>().sqrt();
        for p in &arm.positions {
            assert!(back.mesh.positions.iter().any(|q| near(*p, *q) < 1e-4), "{p:?}");
        }
        for p in plate_rest {
            let found = back.mesh.positions.iter().enumerate().map(|(i, q)| (near(p, *q), i)).fold((f32::MAX, 0), |a, b| if b.0 < a.0 { b } else { a });
            assert!(found.0 < 1e-3, "{p:?} {found:?}");
            let (j, w) = (back.mesh.joints[found.1], back.mesh.weights[found.1]);
            assert_eq!((j[0], w[0]), (1, 255), "the plate hangs on Arm");
        }
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn grip_helpers_are_added_turned_copied_and_taken_away() {
        let mesh = Mesh {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0]; 3],
            parts: vec![crate::mesh::Part { material: 0, node: 0, indices: vec![0, 1, 2] }],
            ..Mesh::default()
        };
        let files = crate::build::static_files(&mesh, "keg", "keg").unwrap();
        let folder = std::env::temp_dir().join(format!("3dtocgf_helpers_{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (model, list, out, again) = (folder.join("keg.cgf"), folder.join("grips.txt"), folder.join("out.cgf"), folder.join("again.cgf"));
        fs::write(&model, &files.main).unwrap();
        fs::write(folder.join("keg.cgfm"), &files.companion).unwrap();
        fs::write(&list, "# grips\ngrip_right_1 0.1 0.2 0.3 0 0 90\ngrip_left_1 -0.1 0.2 0.3\n").unwrap();
        let lines = helpers(&model, Some(&list), Some(&out)).unwrap();
        assert!(lines.contains(&"helper grip_left_1 at -0.1000 0.2000 0.3000 under keg".to_string()), "{lines:?}");
        assert!(folder.join("out.cgfm").is_file());
        let tree = NodeTree::parse(&Container::parse(&fs::read(&out).unwrap()).unwrap().find(chunk::NODE_MESH_COMBOS).unwrap().data).unwrap();
        assert_eq!((tree.nodes.len(), tree.h6, tree.indices.clone()), (3, 3, vec![1, 2]));
        // Turned 90 to the left: the helper's x axis points along +y.
        let m = tree.nodes[1].node_to_world;
        assert!((m[4] - 1.0).abs() < 1e-5 && m[0].abs() < 1e-5 && (m[3] - 0.1).abs() < 1e-6, "{m:?}");
        assert_eq!((tree.nodes[1].kind, tree.nodes[1].parent, tree.nodes[1].world_to_node), (3, Some(0), m));
        // Copied from that model, and one taken away.
        fs::write(&list, "-grip_left_1\nhandle from out.cgf grip_right_1\n").unwrap();
        helpers(&out, Some(&list), Some(&again)).unwrap();
        let tree = NodeTree::parse(&Container::parse(&fs::read(&again).unwrap()).unwrap().find(chunk::NODE_MESH_COMBOS).unwrap().data).unwrap();
        let names: Vec<&str> = tree.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["keg", "grip_right_1", "handle"]);
        assert_eq!(tree.nodes[2].node_to_world, m);
        assert!(helpers(&out, Some(&{ fs::write(&list, "-nothing\n").unwrap(); list.clone() }), Some(&again)).unwrap_err().to_string().contains("no helper named nothing"));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_helper_bone_resting_away_from_the_bind_is_found_and_put_back() {
        use crate::skeleton::Transform;
        let at = |position: [f32; 3]| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let file = |bones: &[(&str, Option<u32>, [f32; 3])]| {
            let list: Vec<(String, Option<u32>, Transform)> = bones.iter().map(|(n, p, w)| (n.to_string(), *p, at(*w))).collect();
            let skeleton = Skeleton::from_world(&list).unwrap();
            Container { version: crate::container::VERSION, chunks: vec![crate::container::Chunk { kind: chunk::COMPILED_BONES, version: 0x900, offset: 0, data: skeleton.write() }] }.write()
        };
        let folder = std::env::temp_dir().join(format!("3dtocgf_check_skeleton_{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (chr, skin, out) = (folder.join("a.chr"), folder.join("a.skin"), folder.join("fixed.chr"));
        // The skeleton file rests the helper 10 cm from its parent; the mesh was bound with it 2 cm off.
        fs::write(&chr, file(&[("Hips", None, [0.0, 0.0, 1.0]), ("Spine", Some(0), [0.0, 0.0, 1.2]), ("Pec_helper", Some(1), [0.1, 0.0, 1.2])])).unwrap();
        fs::write(&skin, file(&[("Hips", None, [0.0, 0.0, 1.0]), ("Spine", Some(0), [0.0, 0.0, 1.2]), ("Pec_helper", Some(1), [0.02, 0.0, 1.2])])).unwrap();
        let lines = check_skeleton(&chr, &out, &[skin.clone()], None).unwrap();
        assert!(lines[0].ends_with("1 of its 3 bones rest otherwise in the skeleton file than the mesh is bound to them"), "{lines:?}");
        assert_eq!(lines[1], "  Pec_helper: 80.0 mm and 0.0 degrees from where the mesh is bound");
        let fixed = read_skeleton(&out).unwrap();
        assert!((fixed.bones[2].world.position[0] - 0.02).abs() < 1e-6);
        // The corrected copy checks clean and writes nothing more.
        let again = check_skeleton(&out, &folder.join("again.chr"), &[skin], None).unwrap();
        assert_eq!(again.last().unwrap(), "the skeleton file rests every bone where the meshes are bound; no copy is written");
        assert!(!folder.join("again.chr").exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_surface_colour_splits_by_its_metal_share_and_joins_back() {
        // Gold, half gold, and paint of the same colour.
        let gold = [255u8, 195, 86, 255];
        let mut colour = crate::dds::Image { width: 3, height: 1, rgba: gold.repeat(3) };
        let shares = [255u8, 128, 0];
        let reflection = split_metal(&mut colour, |i| shares[i]);
        // Bare metal has no colour of its own and reflects in its colour.
        assert_eq!(&colour.rgba[0..3], &[0, 0, 0]);
        assert_eq!(&reflection.rgba[0..3], &gold[0..3]);
        // Paint keeps its colour and reflects 4%, which is 56 in 255 as stored.
        assert_eq!(&colour.rgba[8..11], &gold[0..3]);
        assert_eq!(&reflection.rgba[8..11], &[56, 56, 56]);
        let back = join_metal(&mut colour, &reflection);
        for (i, pixel) in colour.rgba.chunks_exact(4).enumerate() {
            assert!(pixel.iter().zip(&gold).all(|(a, b)| a.abs_diff(*b) <= 2), "{pixel:?}");
            assert!(back[i].abs_diff(shares[i]) <= 3, "{} for {}", back[i], shares[i]);
        }
    }
}
