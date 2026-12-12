//! A look at every frame of a clip, for what a body cannot do.
//!
//! Each arm and leg is read on every frame: how far the wrist or ankle is bent from how it
//! rests on the forearm or shin, how sharply the elbow or knee is folded, and which way the
//! elbow or knee points (a knee bending backwards, an elbow pointing into the body). Each
//! finding is one line naming the limb, the frames it holds on and the worst value.
//!
//! The bones are found by the names the authoring script uses: `RightArm`, `RightForeArm`,
//! `RightHand`, `RightUpLeg`, `RightLeg`, `RightFoot` and the same on the left. A skeleton
//! without them is not read for that limb.

use crate::anim::Motion;
use crate::footing::{pose as play, tracks};
use crate::skeleton::{conjugate, multiply, rotate, unit, Skeleton, Transform};

type V3 = [f32; 3];
type Quat = [f32; 4];

/// A wrist or ankle bent further than this from how it rests, in degrees, is reported.
pub const WRIST_LIMIT: f32 = 45.0;
/// An elbow or knee folded further than this from straight, in degrees, is reported.
pub const FOLD_LIMIT: f32 = 150.0;
/// A knee pointing this far behind the figure (a cosine), or an elbow pointing this far into
/// the body, is reported once the joint is bent more than `BENT` degrees.
pub const WRONG_WAY: f32 = 0.5;
/// A hand or foot this share of its limb's rest length from the limb's root, or further,
/// has the limb all but straight, and is reported when the reference never holds it as
/// straight.
pub const STRAIGHT: f32 = 0.98;
/// A limb bone longer or shorter than at rest by this share is reported as stretched.
pub const STRETCH: f32 = 0.03;
const BENT: f32 = 15.0;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn direction(a: V3) -> Option<V3> {
    let l = dot(a, a).sqrt();
    (l > 1e-6).then(|| [a[0] / l, a[1] / l, a[2] / l])
}
fn angle(a: Quat, b: Quat) -> f32 {
    let d: f32 = (0..4).map(|k| a[k] * b[k]).sum();
    2.0 * d.abs().min(1.0).acos().to_degrees()
}
fn between(a: V3, b: V3) -> f32 {
    dot(a, b).clamp(-1.0, 1.0).acos().to_degrees()
}

/// The last frame any bone is keyed on.
pub fn last_frame(motion: &Motion) -> u16 {
    motion.bones.iter().flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0))).max().unwrap_or(0)
}

/// The world transform of every bone on every frame of a clip.
pub fn frames(skeleton: &Skeleton, motion: &Motion) -> Vec<Vec<Transform>> {
    let tracks = tracks(skeleton, motion);
    (0..=last_frame(motion)).map(|f| play(skeleton, &tracks, f as f32)).collect()
}

/// Frames of the skeleton's own clips to measure against, at most about `most` of them,
/// spread evenly over every clip.
pub fn reference(skeleton: &Skeleton, own: &[Motion], most: usize) -> Vec<Vec<Transform>> {
    let total: usize = own.iter().map(|m| last_frame(m) as usize + 1).sum();
    let step = total.div_ceil(most.max(1)).max(1);
    let mut out = Vec::new();
    for motion in own {
        let tracks = tracks(skeleton, motion);
        if tracks.iter().all(Option::is_none) {
            continue;
        }
        out.extend((0..=last_frame(motion)).step_by(step).map(|f| play(skeleton, &tracks, f as f32)));
    }
    out
}

/// A skinned mesh's vertices posed by the bones' places in `world`: each vertex moved with
/// its bones from where the skeleton binds them, by its weights.
pub fn skinned(mesh: &crate::mesh::Mesh, skeleton: &Skeleton, world: &[Transform]) -> Vec<V3> {
    mesh.positions
        .iter()
        .enumerate()
        .map(|(v, &p)| {
            let (Some(j), Some(w)) = (mesh.joints.get(v), mesh.weights.get(v)) else { return p };
            let mut out = [0.0; 3];
            let mut total = 0.0;
            for k in (0..8).filter(|&k| w[k] > 0) {
                let b = j[k] as usize;
                let (Some(bind), Some(now)) = (skeleton.bones.get(b).map(|x| x.world), world.get(b)) else { continue };
                let turn = unit(multiply(now.rotation, conjugate(bind.rotation)));
                let q = rotate(turn, sub(p, bind.position));
                let weight = w[k] as f32 / 255.0;
                for i in 0..3 {
                    out[i] += (q[i] + now.position[i]) * weight;
                }
                total += weight;
            }
            if total > 0.0 { out.map(|c| c / total) } else { p }
        })
        .collect()
}

/// How far each hand (right, left) is in front of the chest, in metres along the chest's
/// forward: square to the shoulder line (LeftArm to RightArm) and to the line from Spine3 to
/// the Neck. Negative is behind.
pub fn hands_ahead(skeleton: &Skeleton, world: &[Transform]) -> Option<[f32; 2]> {
    let find = |name: &str| skeleton.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let (chest, neck, right, left, rh, lh) = (find("Spine3")?, find("Neck")?, find("RightArm")?, find("LeftArm")?, find("RightHand")?, find("LeftHand")?);
    let up = sub(world[neck].position, world[chest].position);
    let across = sub(world[right].position, world[left].position);
    // Forward is up x right for a figure facing +y with +x on its right and +z up.
    let f = [up[1] * across[2] - up[2] * across[1], up[2] * across[0] - up[0] * across[2], up[0] * across[1] - up[1] * across[0]];
    let l = dot(f, f).sqrt();
    if l < 1e-9 {
        return None;
    }
    let f = [f[0] / l, f[1] / l, f[2] / l];
    let middle = [(world[right].position[0] + world[left].position[0]) * 0.5, (world[right].position[1] + world[left].position[1]) * 0.5, (world[right].position[2] + world[left].position[2]) * 0.5];
    Some([dot(sub(world[rh].position, middle), f), dot(sub(world[lh].position, middle), f)])
}

/// A turn as the authoring script writes one: a lean forward, a lean to the figure's right
/// and a turn to its left, in degrees (the inverse of the script's `lean`).
pub fn leaning(q: Quat) -> V3 {
    let [x, y, z, w] = q;
    // Row 0 and row 2 of the turn's matrix.
    let (m01, m11) = (2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z));
    let (m20, m21, m22) = (2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y));
    let forward = -m21.clamp(-1.0, 1.0).asin();
    let right = (-m20).atan2(m22);
    let turn = (-m01).atan2(m11);
    // Past 90 degrees forward or back the same turn reads also as a lean under 90 with the
    // other two half turned; a body leans to its side less than 90, so that reading is kept.
    let wrap = |a: f32| (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    let other = (wrap(std::f32::consts::PI.copysign(forward) - forward), wrap(right + std::f32::consts::PI), wrap(turn + std::f32::consts::PI));
    let (forward, right, turn) = if right.abs() > std::f32::consts::FRAC_PI_2 { other } else { (forward, right, turn) };
    [forward.to_degrees(), right.to_degrees(), turn.to_degrees()]
}

/// A line of measurements of one frame: where the hips, head, hands and feet are, how the
/// hips, chest and head are turned in all from rest (forward, right, left turn, in degrees),
/// and the lowest and highest point of the posed mesh with the bone the lowest hangs on most.
pub fn measure(mesh: &crate::mesh::Mesh, skeleton: &Skeleton, world: &[Transform], posed: &[V3]) -> String {
    let find = |name: &str| skeleton.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let at = |name: &str, label: &str| find(name).map(|b| { let p = world[b].position; format!("{label} {:.3} {:.3} {:.3}", p[0], p[1], p[2]) });
    let mut parts: Vec<String> = [("Hips", "hips"), ("Head", "head"), ("RightHand", "right hand"), ("LeftHand", "left hand"), ("RightFoot", "right foot"), ("LeftFoot", "left foot")].iter().filter_map(|(n, l)| at(n, l)).collect();
    // Each hand in front of (+) or behind (-) the chest, along the chest's own forward: the
    // line square to the shoulder line and to the line up the chest to the neck.
    if let Some(ahead) = hands_ahead(skeleton, world) {
        parts.push(format!("hands {:+.3} {:+.3} m in front of the chest", ahead[0], ahead[1]));
    }
    let turned: Vec<String> = [("Hips", "hips"), ("Spine3", "chest"), ("Head", "head")]
        .iter()
        .filter_map(|(n, l)| {
            let b = find(n)?;
            let v = leaning(unit(multiply(world[b].rotation, conjugate(skeleton.bones[b].world.rotation))));
            Some(format!("{l} {:.0} {:.0} {:.0}", v[0], v[1], v[2]))
        })
        .collect();
    if !turned.is_empty() {
        parts.push(format!("turned {}", turned.join(", ")));
    }
    let used: Vec<usize> = {
        let mut u: Vec<usize> = mesh.parts.iter().flat_map(|p| p.indices.iter().map(|&i| i as usize)).collect();
        u.sort_unstable();
        u.dedup();
        u
    };
    if let (Some(&low), Some(&high)) = (used.iter().min_by(|&&a, &&b| posed[a][2].total_cmp(&posed[b][2])), used.iter().max_by(|&&a, &&b| posed[a][2].total_cmp(&posed[b][2]))) {
        let on = mesh.joints.get(low).zip(mesh.weights.get(low)).and_then(|(j, w)| (0..8).filter(|&k| w[k] > 0).max_by_key(|&k| w[k]).map(|k| j[k] as usize)).and_then(|b| skeleton.bones.get(b)).map_or(String::new(), |b| format!(" (on {})", b.name));
        parts.push(format!("mesh from {:.3}{on} to {:.3} m high", posed[low][2], posed[high][2]));
    }
    parts.join(", ")
}

/// Mesh this far below the ground (z = 0), in metres, is reported.
pub const GROUND_LIMIT: f32 = 0.01;

/// What of the posed mesh goes below the ground on the frames of a clip, other than the
/// feet (which `footing` reads): a line on each bone whose flesh goes under, deepest first,
/// at most `most` of them, with the frames and the script's keys either side.
pub fn ground(mesh: &crate::mesh::Mesh, skeleton: &Skeleton, frames: &[Vec<Transform>], keys: &[u16], most: usize) -> Vec<String> {
    let heaviest: Vec<Option<usize>> = (0..mesh.positions.len())
        .map(|v| {
            let (j, w) = (mesh.joints.get(v)?, mesh.weights.get(v)?);
            (0..8).filter(|&k| w[k] > 0).max_by_key(|&k| w[k]).map(|k| j[k] as usize)
        })
        .collect();
    let mut used = vec![false; mesh.positions.len()];
    for p in &mesh.parts {
        for &i in &p.indices {
            used[i as usize] = true;
        }
    }
    let foot = |b: usize| {
        let name = skeleton.bones[b].name.to_ascii_lowercase();
        ["foot", "toe", "heel", "ball", "ankle"].iter().any(|w| name.contains(w))
    };
    // The depth below the ground of each bone's flesh on each frame.
    let mut depth: Vec<Vec<f32>> = vec![vec![0.0; frames.len()]; skeleton.bones.len()];
    for (f, world) in frames.iter().enumerate() {
        let posed = skinned(mesh, skeleton, world);
        for (v, p) in posed.iter().enumerate() {
            if let (true, Some(b)) = (used[v], heaviest[v]) {
                if b < depth.len() && -p[2] > depth[b][f] {
                    depth[b][f] = -p[2];
                }
            }
        }
    }
    let mut found: Vec<(f32, String)> = Vec::new();
    for (b, d) in depth.iter().enumerate() {
        if foot(b) {
            continue;
        }
        for run in runs(d.iter().enumerate().map(|(f, &x)| (f as u16, Some(x).filter(|&x| x > GROUND_LIMIT)))) {
            found.push((run.worst, format!("the mesh on {} goes {:.3} m below the ground {}", skeleton.bones[b].name, run.worst, span(&run, keys))));
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let more = found.len().saturating_sub(most);
    let mut out: Vec<String> = found.into_iter().take(most).map(|(_, s)| s).collect();
    if more > 0 {
        out.push(format!("and {more} more stretches of frames where other bones' flesh goes below the ground"));
    }
    out
}

/// Flesh moved this far, in metres, nearer to or further from its limb bone than where the
/// mesh is bound is reported: a joint collapsing or bulging.
pub const SHAPE_LIMIT: f32 = 0.03;

fn to_segment(p: V3, a: V3, b: V3) -> f32 {
    let ab = sub(b, a);
    let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-12)).clamp(0.0, 1.0);
    let q = [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t];
    dot(sub(p, q), sub(p, q)).sqrt()
}

/// How the flesh of each upper arm, forearm, thigh and shin keeps its distance from its bone
/// (the line from the bone to the next joint) on the given frames, against the bind: a line
/// on each limb bone whose flesh moves more than `SHAPE_LIMIT` past what the `reference`
/// frames (the skeleton's own clips; up to 200 of them are read) already move it, with the
/// frame it is worst on.
pub fn shape(mesh: &crate::mesh::Mesh, skeleton: &Skeleton, frames: &[(u16, &[Transform])], reference: &[Vec<Transform>]) -> Vec<String> {
    let rest: Vec<Transform> = skeleton.bones.iter().map(|b| b.world).collect();
    let heaviest: Vec<Option<usize>> = (0..mesh.positions.len())
        .map(|v| {
            let (j, w) = (mesh.joints.get(v)?, mesh.weights.get(v)?);
            (0..8).filter(|&k| w[k] > 0).max_by_key(|&k| w[k]).map(|k| j[k] as usize)
        })
        .collect();
    let mut out = Vec::new();
    let posed: Vec<(u16, &[Transform], Vec<V3>)> = frames.iter().map(|&(f, w)| (f, w, skinned(mesh, skeleton, w))).collect();
    let step = reference.len().div_ceil(200).max(1);
    let held: Vec<(&[Transform], Vec<V3>)> = reference.iter().step_by(step).map(|w| (&w[..], skinned(mesh, skeleton, w))).collect();
    for limb in limbs(skeleton) {
        let names = if limb.arm { ["upper arm", "forearm"] } else { ["thigh", "shin"] };
        for (n, (&bone, &next)) in limb.bones.iter().zip(&limb.bones[1..]).enumerate() {
            let flesh: Vec<usize> = (0..mesh.positions.len()).filter(|&v| heaviest[v] == Some(bone)).collect();
            if flesh.is_empty() {
                continue;
            }
            let bound: Vec<f32> = flesh.iter().map(|&v| to_segment(mesh.positions[v], rest[bone].position, rest[next].position)).collect();
            let (bound_ref, flesh_ref) = (&bound, &flesh);
            let baseline = held.iter().flat_map(|(w, p)| flesh_ref.iter().enumerate().map(move |(i, &v)| (to_segment(p[v], w[bone].position, w[next].position) - bound_ref[i]).abs())).fold(0.0f32, f32::max);
            let mut worst = (0.0f32, 0u16);
            for (f, w, p) in &posed {
                for (i, &v) in flesh.iter().enumerate() {
                    let moved = (to_segment(p[v], w[bone].position, w[next].position) - bound[i]).abs();
                    if moved > worst.0 {
                        worst = (moved, *f);
                    }
                }
            }
            if worst.0 > baseline + SHAPE_LIMIT {
                let own = if baseline > 0.005 { format!(" (the skeleton's own clips move it up to {baseline:.3} m)") } else { String::new() };
                out.push(format!("the {} {}'s flesh moves up to {:.3} m nearer to or further from its bone than it is bound{own}, on frame {}", side(&limb), names[n], worst.0, worst.1));
            }
        }
    }
    out
}

/// An arm or leg: its three bones and the bone above it.
pub struct Limb {
    pub name: &'static str,
    pub arm: bool,
    /// The outward direction of the figure at rest, +x on the right.
    pub outward: V3,
    pub bones: [usize; 3],
    pub above: Option<usize>,
}

/// The arms and legs a skeleton has, found by name.
pub fn limbs(skeleton: &Skeleton) -> Vec<Limb> {
    let find = |name: &str| skeleton.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let mut out = Vec::new();
    for (name, side, arm, parts, outward) in [
        ("right arm", "Right", true, ["Arm", "ForeArm", "Hand"], [1.0, 0.0, 0.0]),
        ("left arm", "Left", true, ["Arm", "ForeArm", "Hand"], [-1.0, 0.0, 0.0]),
        ("right leg", "Right", false, ["UpLeg", "Leg", "Foot"], [1.0, 0.0, 0.0]),
        ("left leg", "Left", false, ["UpLeg", "Leg", "Foot"], [-1.0, 0.0, 0.0]),
    ] {
        let (Some(a), Some(b), Some(c)) = (find(&format!("{side}{}", parts[0])), find(&format!("{side}{}", parts[1])), find(&format!("{side}{}", parts[2]))) else { continue };
        out.push(Limb { name, arm, outward, bones: [a, b, c], above: skeleton.bones[a].parent.map(|p| p as usize) });
    }
    out
}

/// Frames a finding holds on, with its worst value.
struct Run {
    first: u16,
    last: u16,
    worst: f32,
    at: u16,
}

/// Gather the frames where `value` is `Some` into runs of following frames.
fn runs(values: impl Iterator<Item = (u16, Option<f32>)>) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for (frame, value) in values {
        let Some(v) = value else { continue };
        match out.last_mut() {
            Some(run) if run.last + 1 == frame => {
                run.last = frame;
                if v > run.worst {
                    (run.worst, run.at) = (v, frame);
                }
            }
            _ => out.push(Run { first: frame, last: frame, worst: v, at: frame }),
        }
    }
    out
}

/// The frames of a run, and the keys of the script it lies between.
fn span(run: &Run, keys: &[u16]) -> String {
    let frames = if run.first == run.last { format!("on frame {}", run.first) } else { format!("on frames {} to {} (most on frame {})", run.first, run.last, run.at) };
    let before = keys.iter().rev().find(|&&k| k <= run.first);
    let after = keys.iter().find(|&&k| k >= run.last);
    match (before, after) {
        (Some(a), Some(b)) if a == b => format!("{frames}, at key {a}"),
        (Some(a), Some(b)) => format!("{frames}, from key {a} to key {b}"),
        (Some(a), None) => format!("{frames}, after key {a}"),
        (None, Some(b)) => format!("{frames}, up to key {b}"),
        (None, None) => frames,
    }
}

/// What `joints` read: a line on each limb's range of angles, and a line on each thing a
/// body cannot do.
#[derive(Debug, Default, PartialEq)]
pub struct Joints {
    pub ranges: Vec<String>,
    pub warnings: Vec<String>,
}

/// The turn that takes the figure's rest directions to how the bone above a limb has them now.
fn figure(skeleton: &Skeleton, world: &[Transform], above: Option<usize>) -> Quat {
    match above {
        Some(p) => unit(multiply(world[p].rotation, conjugate(skeleton.bones[p].world.rotation))),
        None => [0.0, 0.0, 0.0, 1.0],
    }
}

/// What on the frames of a clip passes the joint limits above, one line each. A wrist or
/// ankle is measured from the nearest of the ways the `reference` frames hold it (the frames
/// of the skeleton's own clips, see `frames`), or from rest when there are none, since a
/// bind pose need not be a way a body holds its hand. `keys` are the frames of the script's
/// keys, named beside the frames of each finding.
pub fn joints(skeleton: &Skeleton, frames: &[Vec<Transform>], reference: &[Vec<Transform>], keys: &[u16]) -> Joints {
    let rest: Vec<Transform> = skeleton.bones.iter().map(|b| b.world.clone()).collect();
    let from = if reference.is_empty() { "from how it rests" } else { "past the nearest hold of the skeleton's own clips" };
    let reference: Vec<&[Transform]> = if reference.is_empty() { vec![&rest[..]] } else { reference.iter().map(|w| &w[..]).collect() };
    let mut out = Joints::default();
    for limb in limbs(skeleton) {
        let [upper, middle, end] = limb.bones;
        let on_lower = |w: &[Transform]| unit(multiply(conjugate(w[middle].rotation), w[end].rotation));
        // The holds, without near repeats.
        let mut holds: Vec<Quat> = Vec::new();
        for w in &reference {
            let q = on_lower(w);
            if holds.iter().all(|h| angle(*h, q) > 2.0) {
                holds.push(q);
            }
        }
        let nearest = |q: Quat| holds.iter().map(|h| angle(*h, q)).fold(f32::INFINITY, f32::min);
        let (joint, end_name) = if limb.arm { ("elbow", "wrist") } else { ("knee", "ankle") };
        let at = |f: usize| f as u16;
        // How far the middle joint is folded, and which way it points off the line from the
        // limb's root to its end (none when the limb is straight).
        let bend = |w: &[Transform]| -> Option<(f32, Option<V3>)> {
            let (s, e, h) = (w[upper].position, w[middle].position, w[end].position);
            let fold = between(direction(sub(e, s))?, direction(sub(h, e))?);
            let off = sub(e, s);
            let o = direction(sub(h, s)).and_then(|u| direction(sub(off, [u[0] * dot(off, u), u[1] * dot(off, u), u[2] * dot(off, u)])));
            Some((fold, o))
        };
        let wrists: Vec<f32> = frames.iter().map(|w| nearest(on_lower(w))).collect();
        let folds: Vec<Option<f32>> = frames.iter().map(|w| bend(w).map(|b| b.0)).collect();
        let range = |values: &mut dyn Iterator<Item = f32>| values.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
        let (fold_lo, fold_hi) = range(&mut folds.iter().flatten().copied());
        let (wrist_lo, wrist_hi) = range(&mut wrists.iter().copied());
        // How far the end is from the root, as a share of the limb's rest length, and how
        // much its two bones are longer or shorter than at rest.
        let length = |w: &[Transform], a: usize, b: usize| dot(sub(w[b].position, w[a].position), sub(w[b].position, w[a].position)).sqrt();
        let full = length(&rest, upper, middle) + length(&rest, middle, end);
        let reaches: Vec<f32> = frames.iter().map(|w| if full > 0.0 { length(w, upper, end) / full } else { 0.0 }).collect();
        let stretch = |w: &[Transform]| -> f32 {
            [(upper, middle), (middle, end)].iter().map(|&(a, b)| { let r = length(&rest, a, b); if r > 0.0 { (length(w, a, b) / r - 1.0).abs() } else { 0.0 } }).fold(0.0, f32::max)
        };
        let (reach_lo, reach_hi) = range(&mut reaches.iter().copied());
        // A limb is warned of only past how straight the reference holds it, since a standing
        // leg is straight.
        let held = reference.iter().map(|w| if full > 0.0 { length(w, upper, end) / full } else { 0.0 }).fold(0.0, f32::max);
        let straight = STRAIGHT.max(held + 0.005);
        if wrist_lo.is_finite() {
            let folded = if fold_lo.is_finite() { format!("{joint} folded {fold_lo:.0} to {fold_hi:.0} degrees from straight, ") } else { String::new() };
            out.ranges.push(format!("the {} {}: {folded}{end_name} {wrist_lo:.0} to {wrist_hi:.0} degrees {from}, reach {:.0} to {:.0}%", side(&limb), if limb.arm { "arm" } else { "leg" }, reach_lo * 100.0, reach_hi * 100.0));
        }
        let what = if limb.arm { "arm" } else { "leg" };
        for run in runs(reaches.iter().enumerate().map(|(f, &r)| (at(f), Some(r).filter(|&r| r >= straight)))) {
            out.warnings.push(format!("the {} {what} is all but straight, at {:.0}% of its reach, {}", side(&limb), run.worst * 100.0, span(&run, keys)));
        }
        // Stretch beyond what the reference already does: a skeleton's own clips may hold
        // its bones at other lengths than the mesh was bound at.
        let held_stretch = reference.iter().map(|w| stretch(w)).fold(0.0, f32::max);
        for run in runs(frames.iter().enumerate().map(|(f, w)| (at(f), Some(stretch(w)).filter(|&s| s > held_stretch + STRETCH)))) {
            let beyond = if held_stretch > 0.005 { format!(" (the skeleton's own clips go to {:.0}%)", held_stretch * 100.0) } else { String::new() };
            out.warnings.push(format!("the {} {what}'s bones are stretched by up to {:.0}% of their length{beyond} {}", side(&limb), run.worst * 100.0, span(&run, keys)));
        }
        for run in runs(wrists.iter().enumerate().map(|(f, &a)| (at(f), Some(a).filter(|&a| a > WRIST_LIMIT)))) {
            out.warnings.push(format!("the {} {end_name} bent {:.0} degrees {from} {}", side(&limb), run.worst, span(&run, keys)));
        }
        for run in runs(folds.iter().enumerate().map(|(f, a)| (at(f), a.filter(|&a| a > FOLD_LIMIT)))) {
            out.warnings.push(format!("the {} {joint} folded {:.0} degrees from straight {}", side(&limb), run.worst, span(&run, keys)));
        }
        let wrong = |w: &[Transform]| -> Option<f32> {
            let (fold, o) = bend(w)?;
            let o = o?;
            if fold < BENT {
                return None;
            }
            let turn = figure(skeleton, w, limb.above);
            let away = if limb.arm { -dot(o, rotate(turn, limb.outward)) } else { -dot(o, rotate(turn, [0.0, 1.0, 0.0])) };
            (away > WRONG_WAY).then_some(fold)
        };
        for run in runs(frames.iter().enumerate().map(|(f, w)| (at(f), wrong(w)))) {
            let what = if limb.arm { "points into the body" } else { "bends backwards" };
            out.warnings.push(format!("the {} {joint} {what}, folded up to {:.0} degrees, {}", side(&limb), run.worst, span(&run, keys)));
        }
    }
    out
}

fn side(limb: &Limb) -> &'static str {
    if limb.name.starts_with("right") { "right" } else { "left" }
}

/// A bone seen from outside through more than this share of the directions square to it
/// (out of all directions looked in) is reported as showing through a gap.
pub const GAP_LIMIT: f32 = 0.02;
/// A bone is looked from when at least this many vertices hang mostly on it.
const GAP_FLESH: usize = 30;

/// Triangles sorted into a grid of cubes, for casting rays.
struct Grid {
    corners: Vec<[V3; 3]>,
    low: V3,
    side: f32,
    cells: [usize; 3],
    lists: Vec<Vec<u32>>,
}

impl Grid {
    fn new(corners: Vec<[V3; 3]>) -> Grid {
        let mut low = [f32::MAX; 3];
        let mut high = [f32::MIN; 3];
        for c in corners.iter().flatten() {
            for i in 0..3 {
                low[i] = low[i].min(c[i]);
                high[i] = high[i].max(c[i]);
            }
        }
        let size = sub(high, low).map(|s| s.max(1e-3));
        let side = (size[0] * size[1] * size[2] / (corners.len().max(1) as f32 / 2.0)).cbrt().max(0.005);
        let cells = size.map(|s| ((s / side).ceil() as usize).clamp(1, 256));
        let mut lists = vec![Vec::new(); cells[0] * cells[1] * cells[2]];
        let cell = |p: f32, i: usize| (((p - low[i]) / side) as usize).min(cells[i] - 1);
        for (n, c) in corners.iter().enumerate() {
            let a: Vec<usize> = (0..3).map(|i| cell(c[0][i].min(c[1][i]).min(c[2][i]), i)).collect();
            let b: Vec<usize> = (0..3).map(|i| cell(c[0][i].max(c[1][i]).max(c[2][i]), i)).collect();
            for x in a[0]..=b[0] {
                for y in a[1]..=b[1] {
                    for z in a[2]..=b[2] {
                        lists[(z * cells[1] + y) * cells[0] + x].push(n as u32);
                    }
                }
            }
        }
        Grid { corners, low, side, cells, lists }
    }

    fn hits(&self, n: u32, from: V3, way: V3) -> bool {
        let [a, b, c] = self.corners[n as usize];
        let (e1, e2) = (sub(b, a), sub(c, a));
        let p = cross(way, e2);
        let det = dot(e1, p);
        if det.abs() < 1e-12 {
            return false;
        }
        let s = sub(from, a);
        let u = dot(s, p) / det;
        if !(0.0..=1.0).contains(&u) {
            return false;
        }
        let q = cross(s, e1);
        let v = dot(way, q) / det;
        v >= 0.0 && u + v <= 1.0 && dot(e2, q) / det > 1e-5
    }

    /// Whether a ray from `from` along `way` (a unit direction) meets a triangle.
    fn blocked(&self, from: V3, way: V3) -> bool {
        let mut at = [0i64; 3];
        let mut step = [0i64; 3];
        let mut next = [f32::MAX; 3];
        let mut delta = [f32::MAX; 3];
        for i in 0..3 {
            let local = (from[i] - self.low[i]) / self.side;
            at[i] = local.floor() as i64;
            if way[i] > 0.0 {
                step[i] = 1;
                next[i] = ((at[i] + 1) as f32 - local) * self.side / way[i];
                delta[i] = self.side / way[i];
            } else if way[i] < 0.0 {
                step[i] = -1;
                next[i] = (local - at[i] as f32) * self.side / -way[i];
                delta[i] = self.side / -way[i];
            }
        }
        // Start outside the grid: walk in until inside or past it.
        let limit = (self.cells[0] + self.cells[1] + self.cells[2]) * 2 + 8;
        let mut was_inside = false;
        for _ in 0..limit {
            let inside = (0..3).all(|i| at[i] >= 0 && (at[i] as usize) < self.cells[i]);
            if inside {
                was_inside = true;
                let list = &self.lists[(at[2] as usize * self.cells[1] + at[1] as usize) * self.cells[0] + at[0] as usize];
                if list.iter().any(|&n| self.hits(n, from, way)) {
                    return true;
                }
            } else if was_inside {
                return false;
            }
            let i = if next[0] < next[1] { if next[0] < next[2] { 0 } else { 2 } } else if next[1] < next[2] { 1 } else { 2 };
            at[i] += step[i];
            next[i] += delta[i];
        }
        false
    }
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Directions spread evenly over the sphere.
fn spread(count: usize) -> Vec<V3> {
    let turn = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    (0..count)
        .map(|k| {
            let z = 1.0 - 2.0 * (k as f32 + 0.5) / count as f32;
            let r = (1.0 - z * z).sqrt();
            let a = turn * k as f32;
            [r * a.cos(), r * a.sin(), z]
        })
        .collect()
}

/// A bone seen from outside through gaps in the meshes it carries.
#[derive(Debug, Clone, PartialEq)]
pub struct Gap {
    pub bone: String,
    /// The share of all directions, looked in from the bone and halfway to its next joint,
    /// that leave every mesh without meeting a triangle while running square to the bone
    /// (more than 60 degrees from its line): gaps at its side rather than the open ends of
    /// a sleeve or collar.
    pub share: f32,
    /// Which way most of those directions point: front (+y), back, right (+x), left, up
    /// (+z) or down.
    pub toward: &'static str,
}

/// How many bones of `skeleton` were looked from, and those that can be seen from outside
/// through gaps in `meshes` (all bound to it, as at rest), most first: each bone that at
/// least `GAP_FLESH` vertices hang mostly on is looked from, in 256 directions, at its
/// joint and halfway to its next one.
pub fn see_through(meshes: &[&crate::mesh::Mesh], skeleton: &Skeleton) -> (usize, Vec<Gap>) {
    let mut corners = Vec::new();
    let mut flesh = vec![0usize; skeleton.bones.len()];
    for mesh in meshes {
        for part in &mesh.parts {
            for tri in part.indices.chunks_exact(3) {
                corners.push([0, 1, 2].map(|k| mesh.positions[tri[k] as usize]));
            }
        }
        for (j, w) in mesh.joints.iter().zip(&mesh.weights) {
            if let Some(k) = (0..8).filter(|&k| w[k] > 0).max_by_key(|&k| w[k]) {
                if let Some(f) = flesh.get_mut(j[k] as usize) {
                    *f += 1;
                }
            }
        }
    }
    if corners.is_empty() {
        return (0, Vec::new());
    }
    let grid = Grid::new(corners);
    let mut looked = 0;
    let ways = spread(256);
    let mut out = Vec::new();
    for (b, bone) in skeleton.bones.iter().enumerate() {
        if flesh[b] < GAP_FLESH {
            continue;
        }
        looked += 1;
        let at = bone.world.position;
        let child = skeleton.bones.iter().enumerate().filter(|(c, x)| x.parent == Some(b as u32) && flesh[*c] >= GAP_FLESH).map(|(_, x)| x.world.position).next();
        let parent = bone.parent.map(|p| skeleton.bones[p as usize].world.position);
        let line = child.map(|c| sub(c, at)).or_else(|| parent.map(|p| sub(at, p))).and_then(direction);
        let points: Vec<V3> = match child {
            Some(c) => vec![at, [(at[0] + c[0]) / 2.0, (at[1] + c[1]) / 2.0, (at[2] + c[2]) / 2.0]],
            None => vec![at],
        };
        let mut seen = 0usize;
        let mut sum = [0.0f32; 3];
        for p in &points {
            for &w in &ways {
                if line.is_some_and(|l| dot(l, w).abs() > 0.5) {
                    continue;
                }
                if !grid.blocked(*p, w) {
                    seen += 1;
                    for i in 0..3 {
                        sum[i] += w[i];
                    }
                }
            }
        }
        let share = seen as f32 / (points.len() * ways.len()) as f32;
        if share > GAP_LIMIT {
            let k = (0..3).max_by(|&a, &c| sum[a].abs().total_cmp(&sum[c].abs())).unwrap_or(0);
            let toward = match (k, sum[k] >= 0.0) {
                (0, true) => "right (+x)",
                (0, false) => "left (-x)",
                (1, true) => "front (+y)",
                (1, false) => "back (-y)",
                (2, true) => "up (+z)",
                _ => "down (-z)",
            };
            out.push(Gap { bone: bone.name.clone(), share, toward });
        }
    }
    out.sort_by(|a, b| b.share.total_cmp(&a.share));
    (looked, out)
}

/// A worn mesh is taken to lack a body under it when at least this share of the bones
/// looked from are seen through gaps; a whole body has a few, at its open ends.
pub const GAPPY: f32 = 0.25;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::BoneKeys;

    fn figure() -> Skeleton {
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let bones: Vec<(String, Option<u32>, Transform)> = [
            ("Hips", None, [0.0, 0.0, 1.0]),
            ("RightArm", Some(0), [0.2, 0.0, 1.4]),
            ("RightForeArm", Some(1), [0.5, 0.0, 1.4]),
            ("RightHand", Some(2), [0.8, 0.0, 1.4]),
            ("RightUpLeg", Some(0), [0.1, 0.0, 0.95]),
            ("RightLeg", Some(4), [0.1, 0.0, 0.5]),
            ("RightFoot", Some(5), [0.1, 0.0, 0.05]),
        ]
        .iter()
        .map(|(name, parent, p)| (name.to_string(), *parent, at(*p)))
        .collect();
        Skeleton::from_world(&bones).unwrap()
    }

    fn about(axis: V3, degrees: f32) -> Quat {
        let (s, c) = (degrees.to_radians() * 0.5).sin_cos();
        [axis[0] * s, axis[1] * s, axis[2] * s, c]
    }

    /// A clip of 11 frames turning bones from rest to `degrees` about `axis`, each.
    fn turns(skeleton: &Skeleton, turns: &[(usize, V3, f32)]) -> Motion {
        let bones = turns.iter().map(|&(bone, axis, degrees)| BoneKeys { bone: skeleton.bones[bone].controller_id, rotations: vec![(0, [0.0, 0.0, 0.0, 1.0]), (10, about(axis, degrees))], positions: vec![] }).collect();
        Motion { name: "t".into(), fps: 30.0, bones }
    }
    fn turning(skeleton: &Skeleton, bone: usize, axis: V3, degrees: f32) -> Motion {
        turns(skeleton, &[(bone, axis, degrees)])
    }

    /// A closed box around a bone, with `open` taking away its +x side.
    fn boxed(open: bool) -> (crate::mesh::Mesh, Skeleton) {
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let skeleton = Skeleton::from_world(&[("Root".to_string(), None, at([0.0, 0.0, 0.0])), ("Chest".to_string(), Some(0), at([0.0, 0.0, 1.0])), ("Neck".to_string(), Some(1), at([0.0, 0.0, 1.4]))]).unwrap();
        let mut mesh = crate::mesh::Mesh::default();
        let mut indices = Vec::new();
        // Six faces of the box from (-0.3, -0.3, 0.8) to (0.3, 0.3, 1.6), each two triangles.
        let faces: [(usize, f32); 6] = [(0, 0.3), (0, -0.3), (1, 0.3), (1, -0.3), (2, 1.6), (2, 0.8)];
        for (axis, value) in faces {
            if open && axis == 0 && value > 0.0 {
                continue;
            }
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let base = mesh.positions.len() as u32;
            for (du, dv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let mut p = [0.0, 0.0, 1.2];
                p[axis] = value;
                p[u] += du * if u == 2 { 0.4 } else { 0.3 };
                p[v] += dv * if v == 2 { 0.4 } else { 0.3 };
                mesh.positions.push(p);
                mesh.joints.push([1, 0, 0, 0, 0, 0, 0, 0]);
                mesh.weights.push([255, 0, 0, 0, 0, 0, 0, 0]);
            }
            indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        // Enough vertices on the chest to be looked from.
        for _ in 0..GAP_FLESH {
            mesh.positions.push([0.0, 0.0, 1.2]);
            mesh.joints.push([1, 0, 0, 0, 0, 0, 0, 0]);
            mesh.weights.push([255, 0, 0, 0, 0, 0, 0, 0]);
        }
        mesh.parts.push(crate::mesh::Part { material: 0, node: 0, indices });
        (mesh, skeleton)
    }

    #[test]
    fn a_bone_seen_through_an_open_side_is_named() {
        let (closed, skeleton) = boxed(false);
        assert_eq!(see_through(&[&closed], &skeleton), (1, vec![]));
        let (open, skeleton) = boxed(true);
        let (looked, gaps) = see_through(&[&open], &skeleton);
        assert_eq!(looked, 1);
        assert_eq!(gaps.len(), 1, "{gaps:?}");
        assert_eq!(gaps[0].bone, "Chest");
        assert_eq!(gaps[0].toward, "right (+x)");
        assert!(gaps[0].share > 0.05 && gaps[0].share < 0.3, "{}", gaps[0].share);
        // A second mesh closing the side closes the gap.
        let (whole, _) = boxed(false);
        assert_eq!(see_through(&[&open, &whole], &skeleton).1, []);
    }

    #[test]
    fn a_wrist_bent_past_its_limit_is_named_with_its_frames() {
        let s = figure();
        let found = joints(&s, &frames(&s, &turning(&s, 3, [0.0, 0.0, 1.0], 80.0)), &[], &[]).warnings;
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("the right wrist bent 80 degrees from how it rests on frames 6 to 10 (most on frame 10)"), "{found:?}");
        assert!(joints(&s, &frames(&s, &turning(&s, 3, [0.0, 0.0, 1.0], 40.0)), &[], &[]).warnings.is_empty());
        // An own clip that holds the hand turned 70 degrees makes 80 a 10 degree bend; the
        // reference is every frame of it (11 here, at most 100 asked).
        let own = reference(&s, &[turning(&s, 3, [0.0, 0.0, 1.0], 70.0)], 100);
        assert_eq!(own.len(), 11);
        assert!(joints(&s, &frames(&s, &turning(&s, 3, [0.0, 0.0, 1.0], 80.0)), &own, &[]).warnings.is_empty());
        let far = joints(&s, &frames(&s, &turning(&s, 3, [0.0, 0.0, -1.0], 80.0)), &own, &[]).warnings;
        assert_eq!(far, ["the right wrist bent 80 degrees past the nearest hold of the skeleton's own clips on frames 6 to 10 (most on frame 10)"]);
        // The script's keys are named, and each limb's range of angles is given.
        let read = joints(&s, &frames(&s, &turning(&s, 3, [0.0, 0.0, 1.0], 80.0)), &[], &[0, 4, 10]);
        assert_eq!(read.warnings, ["the right wrist bent 80 degrees from how it rests on frames 6 to 10 (most on frame 10), from key 4 to key 10"]);
        assert_eq!(read.ranges[0], "the right arm: elbow folded 0 to 0 degrees from straight, wrist 0 to 80 degrees from how it rests, reach 100 to 100%");
    }

    #[test]
    fn a_stretched_arm_and_a_straighter_limb_than_the_reference_are_named() {
        let s = figure();
        // The forearm moved 0.03 m further from the elbow than at rest: 10% longer.
        let id = s.bones[2].controller_id;
        let motion = Motion { name: "t".into(), fps: 30.0, bones: vec![BoneKeys { bone: id, rotations: vec![], positions: vec![(0, [0.3, 0.0, 0.0]), (10, [0.33, 0.0, 0.0])] }] };
        let read = joints(&s, &frames(&s, &motion), &[], &[0, 10]);
        assert!(read.warnings.contains(&"the right arm's bones are stretched by up to 10% of their length on frames 4 to 10 (most on frame 10), from key 0 to key 10".to_string()), "{:?}", read.warnings);
        assert!(read.warnings.iter().any(|w| w.starts_with("the right arm is all but straight, at 105% of its reach")), "{:?}", read.warnings);
        // A straight leg, as at rest, is not warned of: the reference holds it so.
        assert!(!read.warnings.iter().any(|w| w.contains("leg")), "{:?}", read.warnings);
    }

    #[test]
    fn flesh_that_collapses_at_a_folded_elbow_is_named_and_posed_skin_follows_its_bones() {
        let s = figure();
        // One point on the upper arm, 5 cm off it; one by the elbow shared with the forearm.
        let mesh = crate::mesh::Mesh {
            positions: vec![[0.35, 0.0, 1.45], [0.48, 0.0, 1.45]],
            joints: vec![[1, 0, 0, 0, 0, 0, 0, 0], [1, 2, 0, 0, 0, 0, 0, 0]],
            weights: vec![[255, 0, 0, 0, 0, 0, 0, 0], [128, 127, 0, 0, 0, 0, 0, 0]],
            ..crate::mesh::Mesh::default()
        };
        // The forearm folded 150 degrees about y: the shared point is drawn into the elbow.
        let all = frames(&s, &turning(&s, 2, [0.0, 1.0, 0.0], 150.0));
        let every: Vec<(u16, &[Transform])> = all.iter().enumerate().map(|(f, w)| (f as u16, &w[..])).collect();
        let found = shape(&mesh, &s, &every, &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("the right upper arm's flesh moves up to 0.03") && found[0].ends_with("on frame 10"), "{found:?}");
        // Unfolded, nothing; and the posed point on the upper arm moves with it.
        let still = frames(&s, &turning(&s, 1, [0.0, 0.0, 1.0], 90.0));
        assert!(shape(&mesh, &s, &[(10, &still[10][..])], &[]).is_empty());
        // Measured against own clips that fold the elbow so too, nothing.
        assert!(shape(&mesh, &s, &every, &all).is_empty());
        let p = skinned(&mesh, &s, &still[10])[0];
        assert!((p[0] - 0.2).abs() < 1e-4 && (p[1] - 0.15).abs() < 1e-4 && (p[2] - 1.45).abs() < 1e-4, "{p:?}");
    }

    #[test]
    fn a_hand_through_the_floor_is_named_and_a_foot_is_left_to_footing() {
        let s = figure();
        // A point on the hand 0.1 m from it, and one on the foot at the ground.
        let mesh = crate::mesh::Mesh {
            positions: vec![[0.9, 0.0, 1.4], [0.1, 0.0, 0.0], [0.1, 0.0, 0.0]],
            joints: vec![[3, 0, 0, 0, 0, 0, 0, 0], [6, 0, 0, 0, 0, 0, 0, 0], [6, 0, 0, 0, 0, 0, 0, 0]],
            weights: vec![[255, 0, 0, 0, 0, 0, 0, 0]; 3],
            parts: vec![crate::mesh::Part { material: 0, node: 0, indices: vec![0, 1, 2] }],
            ..crate::mesh::Mesh::default()
        };
        // The hips dropped 1.5 m over the clip: the hand goes 0.1 m under at frame 10.
        let id = s.bones[0].controller_id;
        let motion = Motion { name: "t".into(), fps: 30.0, bones: vec![BoneKeys { bone: id, rotations: vec![], positions: vec![(0, [0.0, 0.0, 1.0]), (10, [0.0, 0.0, -0.5])] }] };
        let found = ground(&mesh, &s, &frames(&s, &motion), &[0, 10], 5);
        // The foot goes 1.5 m under too; that is left to the feet's own line.
        assert_eq!(found, ["the mesh on RightHand goes 0.100 m below the ground on frame 10, at key 10"]);
    }

    #[test]
    fn a_turn_reads_back_as_the_script_wrote_it() {
        let lean = |v: V3| {
            let about = |axis: V3, d: f32| {
                let (s, c) = (d.to_radians() * 0.5).sin_cos();
                [axis[0] * s, axis[1] * s, axis[2] * s, c]
            };
            unit(multiply(about([0.0, 0.0, 1.0], v[2]), multiply(about([1.0, 0.0, 0.0], -v[0]), about([0.0, 1.0, 0.0], v[1]))))
        };
        for v in [[20.0, 0.0, 0.0], [0.0, -15.0, 0.0], [0.0, 0.0, 90.0], [30.0, 10.0, -45.0], [-60.0, 25.0, 170.0], [110.0, 0.0, 0.0], [-100.0, 5.0, 10.0]] {
            let back = leaning(lean(v));
            assert!((0..3).all(|k| (back[k] - v[k]).abs() < 0.01), "{v:?} read back as {back:?}");
        }
    }

    #[test]
    fn a_knee_bending_backwards_and_a_folded_elbow_are_named() {
        let s = figure();
        // The shin swung back (about -x the foot goes behind) bends the knee as a knee bends;
        // swung forward it bends backwards.
        assert!(joints(&s, &frames(&s, &turning(&s, 5, [1.0, 0.0, 0.0], -60.0)), &[], &[]).warnings.is_empty());
        let back = joints(&s, &frames(&s, &turning(&s, 5, [1.0, 0.0, 0.0], 60.0)), &[], &[]).warnings;
        assert_eq!(back, ["the right knee bends backwards, folded up to 60 degrees, on frames 3 to 10 (most on frame 10)"]);
        // The forearm folded 160 degrees forward: past the limit, with the elbow out.
        let fold = joints(&s, &frames(&s, &turning(&s, 2, [0.0, 0.0, 1.0], 160.0)), &[], &[]).warnings;
        assert_eq!(fold, ["the right elbow folded 160 degrees from straight on frame 10"]);
        // The upper arm swung 135 degrees forward and in, the forearm back out 90: the hand is
        // straight in front of the shoulder and the elbow points into the body.
        let inward = joints(&s, &frames(&s, &turns(&s, &[(1, [0.0, 0.0, 1.0], 135.0), (2, [0.0, 0.0, 1.0], -90.0)])), &[], &[]).warnings;
        assert!(inward.iter().any(|l| l.starts_with("the right elbow points into the body, folded up to 90 degrees, on frames") && l.ends_with("(most on frame 10)")), "{inward:?}");
        // Swung out instead (the forearm forward and the elbow out to the side), nothing.
        assert!(joints(&s, &frames(&s, &turns(&s, &[(2, [0.0, 0.0, 1.0], 90.0)])), &[], &[]).warnings.is_empty());
    }
}
