//! Keeping feet above the ground through an animation clip made for other feet.
//!
//! A clip rolls the foot at heel strike and toe-off for the foot it was made with; a longer
//! or thicker-soled boot on the same bones swings its heel or toe below the ground. Here
//! each frame of a clip is played on the mesh, and where the lowest point of a foot would
//! pass below the ground (z = 0), that ankle is raised by just that much: the knee bends a
//! little more and the thigh swings to carry the ankle there, bone lengths unchanged, and
//! the foot keeps the angle the clip gave it.

use crate::anim::{BoneKeys, Motion};
use crate::mesh::Mesh;
use crate::skeleton::{conjugate, multiply, rotate, unit, Skeleton, Transform};

type V3 = [f32; 3];
type Quat = [f32; 4];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}
fn direction(a: V3) -> V3 {
    let l = length(a).max(1e-12);
    [a[0] / l, a[1] / l, a[2] / l]
}

/// A turn by `angle` about a unit `axis`.
fn turn(axis: V3, angle: f32) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

/// The shortest turn that takes direction `a` to direction `b`.
fn between(a: V3, b: V3) -> Quat {
    let (a, b) = (direction(a), direction(b));
    let d = dot(a, b);
    if d < -0.9999 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let c = cross(a, b);
    unit([c[0], c[1], c[2], 1.0 + d])
}

/// One leg: the three bones of its chain, and the points of the mesh its foot carries,
/// each as (bone, weight, place in that bone's own space).
struct Leg {
    thigh: usize,
    calf: usize,
    foot: usize,
    points: Vec<Vec<(usize, f32, V3)>>,
    /// Where the skeleton's own foot meets the ground at rest: the point on the ground
    /// under each bone of the foot, as (bone, place in that bone's own space).
    soles: Vec<(usize, V3)>,
}

/// The legs of a skeleton that a mesh is skinned to: under the deepest bone above the
/// ground that has low bones under children on both sides of the body, each child's highest low bone is
/// an ankle, with the calf and thigh above it. Low bones that carry none of the mesh
/// (helpers a mesh does not use) are passed over.
fn legs(mesh: &Mesh, skeleton: &Skeleton, turns: &dyn Fn(usize) -> bool) -> Vec<Leg> {
    let count = skeleton.bones.len();
    let high = |b: usize| skeleton.bones[b].world.position[2];
    let top = (0..count).map(high).fold(f32::MIN, f32::max);
    if count == 0 || top < 1e-4 || mesh.joints.len() != mesh.positions.len() {
        return Vec::new();
    }
    let parent = |b: usize| skeleton.bones[b].parent.map(|p| p as usize);
    let low: Vec<bool> = (0..count).map(|b| high(b) < 0.15 * top).collect();
    let under = |mut b: usize, above: usize| loop {
        let p = parent(b)?;
        if p == above {
            return Some(b);
        }
        b = p;
    };
    let depth = |mut b: usize| {
        let mut n = 0;
        while let Some(p) = parent(b) {
            (b, n) = (p, n + 1);
        }
        n
    };
    let mut hips: Option<(usize, usize, Vec<usize>)> = None;
    for b in (0..count).filter(|&b| !low[b]) {
        let mut children: Vec<usize> = (0..count).filter(|&l| low[l]).filter_map(|l| under(l, b)).collect();
        children.sort_unstable();
        children.dedup();
        // Legs stand either side of the body: a knee with two low bones under it is not hips.
        let side = |child: usize| {
            let under_it: Vec<f32> = (0..count).filter(|&l| low[l] && (l == child || under(l, child).is_some())).map(|l| skeleton.bones[l].world.position[0]).collect();
            under_it.iter().sum::<f32>() / under_it.len().max(1) as f32
        };
        children.retain(|&c| side(c).abs() > 0.01);
        let both = children.iter().any(|&c| side(c) > 0.0) && children.iter().any(|&c| side(c) < 0.0);
        if both && hips.as_ref().is_none_or(|h| depth(b) > h.1) {
            hips = Some((b, depth(b), children));
        }
    }
    let Some((hips, _, children)) = hips else { return Vec::new() };
    let mut out = Vec::new();
    for child in children {
        let in_leg = |b: usize| b == child || under(b, hips) == Some(child);
        // How many vertices hang mostly on a bone and the bones under it.
        let carries = |top: usize| {
            mesh.joints
                .iter()
                .zip(&mesh.weights)
                .filter(|(joints, weights)| {
                    let all: u32 = weights.iter().map(|w| *w as u32).sum();
                    let on: u32 = joints.iter().zip(*weights).filter(|(j, _)| **j as usize == top || under(**j as usize, top).is_some()).map(|(_, w)| *w as u32).sum();
                    all > 0 && on * 2 >= all
                })
                .count()
        };
        // The foot: the highest low bone that carries mesh. A helper bone can sit on the
        // same joint and carry a little: of the bones at that joint, the one carrying most.
        let lows: Vec<(usize, usize)> = (0..count).filter(|&b| low[b] && in_leg(b)).map(|b| (b, carries(b))).filter(|l| l.1 > 0).collect();
        let Some(highest) = lows.iter().map(|l| high(l.0)).max_by(f32::total_cmp) else { continue };
        let Some(&(foot, _)) = lows.iter().filter(|l| high(l.0) > highest - 0.02).max_by_key(|l| l.1) else { continue };
        // The joint above: the nearest bone up the chain that sits apart from this one.
        // Helper bones that share a joint's place are passed over.
        let joint_above = |b: usize| {
            let mut up = parent(b)?;
            while length(sub(skeleton.bones[up].world.position, skeleton.bones[b].world.position)) < 0.02 || !turns(up) {
                up = parent(up)?;
            }
            Some(up)
        };
        let (Some(calf), Some(thigh)) = (joint_above(foot), joint_above(foot).and_then(joint_above)) else { continue };
        if !in_leg(calf) || !in_leg(thigh) {
            continue;
        }
        let in_foot = |b: usize| b == foot || under(b, foot).is_some();
        let mut points = Vec::new();
        for (v, position) in mesh.positions.iter().enumerate() {
            let (joints, weights) = (&mesh.joints[v], &mesh.weights[v]);
            let all: f32 = weights.iter().map(|w| *w as f32).sum();
            let held: Vec<(usize, f32)> = joints.iter().zip(weights).filter(|(j, w)| **w > 0 && in_foot(**j as usize)).map(|(j, w)| (*j as usize, *w as f32)).collect();
            let on: f32 = held.iter().map(|h| h.1).sum();
            if all <= 0.0 || on < 0.5 * all {
                continue;
            }
            points.push(
                held.into_iter()
                    .map(|(b, w)| {
                        let bind = &skeleton.bones[b].world;
                        (b, w / on, rotate(conjugate(bind.rotation), sub(*position, bind.position)))
                    })
                    .collect(),
            );
        }
        // Only bones the mesh hangs on: helper bones under a foot go their own way.
        let used = |b: usize| b == foot || mesh.joints.iter().zip(&mesh.weights).any(|(joints, weights)| joints.iter().zip(weights).any(|(j, w)| *w > 0 && *j as usize == b));
        let soles = (0..count)
            .filter(|&b| in_foot(b) && used(b))
            .map(|b| {
                let bind = &skeleton.bones[b].world;
                (b, rotate(conjugate(bind.rotation), [0.0, 0.0, -bind.position[2]]))
            })
            .collect();
        if !points.is_empty() {
            out.push(Leg { thigh, calf, foot, points, soles });
        }
    }
    out
}

/// A value of a track at a frame: between the keys either side, the first or last key
/// outside them, nothing without keys.
fn sample<const N: usize>(keys: &[(u16, [f32; N])], frame: f32, turn: bool) -> Option<[f32; N]> {
    let (first, last) = (keys.first()?, keys.last()?);
    if frame <= first.0 as f32 {
        return Some(first.1);
    }
    if frame >= last.0 as f32 {
        return Some(last.1);
    }
    let after = keys.partition_point(|k| (k.0 as f32) <= frame);
    let (a, b) = (&keys[after - 1], &keys[after]);
    let t = (frame - a.0 as f32) / (b.0 as f32 - a.0 as f32).max(1e-6);
    // Two rotations a half turn apart in their numbers are the same rotation.
    let sign = if turn && (0..N).map(|k| a.1[k] * b.1[k]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
    Some(std::array::from_fn(|k| a.1[k] + (sign * b.1[k] - a.1[k]) * t))
}

/// Every bone's place in the skeleton's space at a frame of a clip. A bone the clip does
/// not move keeps its rest place under its parent.
pub(crate) fn pose(skeleton: &Skeleton, tracks: &[Option<&BoneKeys>], frame: f32) -> Vec<Transform> {
    let mut world: Vec<Option<Transform>> = vec![None; skeleton.bones.len()];
    fn place(b: usize, skeleton: &Skeleton, tracks: &[Option<&BoneKeys>], frame: f32, world: &mut Vec<Option<Transform>>) -> Transform {
        if let Some(done) = &world[b] {
            return done.clone();
        }
        let bone = &skeleton.bones[b];
        let rotation = tracks[b].and_then(|k| sample(&k.rotations, frame, true)).map_or(bone.local.rotation, unit);
        let position = tracks[b].and_then(|k| sample(&k.positions, frame, false)).unwrap_or(bone.local.position);
        let out = match bone.parent {
            Some(p) => {
                let above = place(p as usize, skeleton, tracks, frame, world);
                Transform { rotation: multiply(above.rotation, rotation), position: add(above.position, rotate(above.rotation, position)) }
            }
            None => Transform { rotation, position },
        };
        world[b] = Some(out.clone());
        out
    }
    (0..skeleton.bones.len()).map(|b| place(b, skeleton, tracks, frame, &mut world)).collect()
}

fn lowest(leg: &Leg, world: &[Transform]) -> f32 {
    let mut low = f32::MAX;
    for point in &leg.points {
        let z: f32 = point.iter().map(|(b, w, own)| w * (world[*b].position[2] + rotate(world[*b].rotation, *own)[2])).sum();
        low = low.min(z);
    }
    low
}

/// The feet-lock bones a skeleton's parameters name (`FeetLock_Definition`: `Target` for
/// each leg), with the foot each follows. Human and creature skeletons alike use these names.
const FEET_LOCKS: [(&str, &str); 2] = [("RightFoot_IKLock", "RightFoot"), ("LeftFoot_IKLock", "LeftFoot")];

/// A clip with its feet-lock bones keyed on every frame to their feet's place and rotation,
/// as the game's own clips key them. Without these tracks the engine holds each foot at its
/// lock bone's rest place, so a foot the clip lifts stays on the ground and the leg
/// stretches (measured on a creature skeleton: a foot at 1.33 m held at 0.12 m). A clip is returned
/// as it is when the skeleton has no such bones; tracks it had for them are replaced.
pub fn feet_locks(skeleton: &Skeleton, motion: &Motion) -> Motion {
    let find = |name: &str| skeleton.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let pairs: Vec<(usize, usize)> = FEET_LOCKS.iter().filter_map(|(lock, foot)| Some((find(lock)?, find(foot)?))).collect();
    let Some(last) = motion.bones.iter().flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0))).max() else { return motion.clone() };
    if pairs.is_empty() {
        return motion.clone();
    }
    let locks: Vec<u32> = pairs.iter().map(|(lock, _)| skeleton.bones[*lock].controller_id).collect();
    let mut out = motion.clone();
    out.bones.retain(|b| !locks.contains(&b.bone));
    let tr = tracks(skeleton, motion);
    let mut keys: Vec<BoneKeys> = locks.iter().map(|&bone| BoneKeys { bone, rotations: Vec::new(), positions: Vec::new() }).collect();
    for frame in 0..=last {
        let world = pose(skeleton, &tr, frame as f32);
        for ((lock, foot), keys) in pairs.iter().zip(&mut keys) {
            let above = match skeleton.bones[*lock].parent {
                Some(p) => world[p as usize].clone(),
                None => Transform { rotation: [0.0, 0.0, 0.0, 1.0], position: [0.0; 3] },
            };
            let back = conjugate(above.rotation);
            keys.rotations.push((frame, unit(multiply(back, world[*foot].rotation))));
            keys.positions.push((frame, rotate(back, sub(world[*foot].position, above.position))));
        }
    }
    out.bones.extend(keys);
    out
}

pub(crate) fn tracks<'a>(skeleton: &Skeleton, motion: &'a Motion) -> Vec<Option<&'a BoneKeys>> {
    skeleton.bones.iter().map(|b| motion.bones.iter().find(|k| k.bone == b.controller_id)).collect()
}

/// The lowest point any foot of the mesh reaches through a clip, in metres from the ground.
pub fn lowest_point(mesh: &Mesh, skeleton: &Skeleton, motion: &Motion) -> Option<f32> {
    let legs = legs(mesh, skeleton, &|_| true);
    let tracks = tracks(skeleton, motion);
    let last = motion.bones.iter().flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0))).max()?;
    let mut low: Option<f32> = None;
    for frame in 0..=last {
        let world = pose(skeleton, &tracks, frame as f32);
        for leg in &legs {
            let z = lowest(leg, &world);
            low = Some(low.map_or(z, |l| l.min(z)));
        }
    }
    low
}

/// What fitting a clip did.
#[derive(Debug, Clone, PartialEq)]
pub struct Fitted {
    pub motion: Motion,
    /// The lowest point a foot reached before, in metres from the ground; nothing when the
    /// mesh has no feet this finds or the clip has no keys.
    pub before: Option<f32>,
    /// How many (frame, foot) pairs were raised.
    pub raised: usize,
    /// Whether the clip is played on level ground; one that is not is left as it is.
    pub level: bool,
}

/// A foot may pass this far below the ground without being raised.
const ALLOWED: f32 = 0.0005;

/// A clip in which the skeleton's own feet go further below z = 0 than this is not played
/// on level ground (a slope, a step down, a fall), so there is no ground here to hold a
/// mesh's feet to.
const DEEPEST: f32 = 0.02;

/// Whether a clip is played on level ground: the skeleton's own feet, whatever mesh is on
/// them, stay above it.
fn level(legs: &[Leg], skeleton: &Skeleton, tracks: &[Option<&BoneKeys>], last: u16) -> bool {
    (0..=last).all(|frame| {
        let world = pose(skeleton, tracks, frame as f32);
        legs.iter().flat_map(|leg| &leg.soles).all(|(b, own)| world[*b].position[2] + rotate(world[*b].rotation, *own)[2] > -DEEPEST)
    })
}

/// A copy of a clip in which no foot of the mesh passes below the ground. A leg that never
/// does keeps its keys as they are; one that does gets a key on every frame for its thigh,
/// calf and foot. A clip that is not on level ground (see `level`) is returned unchanged.
pub fn fit(mesh: &Mesh, skeleton: &Skeleton, motion: &Motion) -> Fitted {
    fit_to(mesh, skeleton, motion, None)
}

/// The skeleton a clip was made for and the clip as made, when the mesh is on a reshaped
/// copy of that skeleton, with how much the copy's stride grew.
pub struct MadeFor<'a> {
    pub skeleton: &'a Skeleton,
    pub motion: &'a Motion,
    pub stride: f32,
}

/// `fit`, for a mesh on a reshaped copy of the skeleton the clip was made for. The copy's
/// legs have other proportions, so each ankle is first put where the original's ankle
/// goes: its place over the ground scaled by the stride, its height by how much higher the
/// copy's ankle rests. Then no foot is left below the ground, as in `fit`. Level ground
/// is judged on the original skeleton.
pub fn fit_to(mesh: &Mesh, skeleton: &Skeleton, motion: &Motion, made_for: Option<&MadeFor>) -> Fitted {
    // A bone the clip's own skeleton lacks is not a joint the clip can bend: it stays a
    // fixed bend between two joints.
    let turns = |b: usize| made_for.is_none_or(|m| m.skeleton.bones.iter().any(|o| o.controller_id == skeleton.bones[b].controller_id));
    let legs = legs(mesh, skeleton, &turns);
    let tracks = tracks(skeleton, motion);
    let Some(last) = motion.bones.iter().flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0))).max() else {
        return Fitted { motion: motion.clone(), before: None, raised: 0, level: true };
    };
    // The original's bones for the copy's foot bones, and its tracks.
    let original = made_for.map(|m| {
        let find = |b: usize| m.skeleton.bones.iter().position(|o| o.controller_id == skeleton.bones[b].controller_id);
        let feet: Vec<Option<usize>> = legs.iter().map(|leg| find(leg.foot)).collect();
        let soles: Vec<Leg> = legs
            .iter()
            .map(|leg| Leg {
                thigh: 0,
                calf: 0,
                foot: 0,
                points: Vec::new(),
                soles: leg
                    .soles
                    .iter()
                    .filter_map(|(b, _)| find(*b))
                    .map(|b| (b, rotate(conjugate(m.skeleton.bones[b].world.rotation), [0.0, 0.0, -m.skeleton.bones[b].world.position[2]])))
                    .collect(),
            })
            .collect();
        (m, feet, soles, self::tracks(m.skeleton, m.motion))
    });
    let on_level = match &original {
        Some((m, _, soles, theirs)) => level(soles, m.skeleton, theirs, last),
        None => level(&legs, skeleton, &tracks, last),
    };
    if !on_level {
        return Fitted { motion: motion.clone(), before: lowest_point(mesh, skeleton, motion), raised: 0, level: false };
    }
    let mut before: Option<f32> = None;
    let mut raised = 0;
    // For each leg, the three bones' rotations under their parents on every frame.
    let mut dense: Vec<Vec<[Quat; 3]>> = vec![Vec::new(); legs.len()];
    let mut changed = vec![false; legs.len()];
    for frame in 0..=last {
        let world = pose(skeleton, &tracks, frame as f32);
        let theirs = original.as_ref().map(|(m, _, _, tracks)| pose(m.skeleton, tracks, frame as f32));
        // A clip is played between its frames too, where a fast foot can dip lower than on
        // either: each frame answers for the half frame either side of it as well.
        let around = [pose(skeleton, &tracks, (frame as f32 - 0.5).max(0.0)), pose(skeleton, &tracks, (frame as f32 + 0.5).min(last as f32))];
        for (n, leg) in legs.iter().enumerate() {
            let low = around.iter().map(|w| lowest(leg, w)).fold(lowest(leg, &world), f32::min);
            before = Some(before.map_or(low, |b| b.min(low)));
            let (thigh, calf, foot) = (&world[leg.thigh], &world[leg.calf], &world[leg.foot]);
            let above = skeleton.bones[leg.thigh].parent.map_or([0.0, 0.0, 0.0, 1.0], |p| world[p as usize].rotation);
            let mut turns = (thigh.rotation, calf.rotation);
            // Where the ankle should be: where the original's goes, when there is one. The
            // foot keeps its angle, so its lowest point moves as the ankle does.
            let mut target = foot.position;
            if let (Some((m, feet, _, _)), Some(theirs)) = (&original, &theirs) {
                if let Some(o) = feet[n] {
                    let (at, rest) = (theirs[o].position, m.skeleton.bones[o].world.position[2]);
                    let taller = if rest > 0.01 { skeleton.bones[leg.foot].world.position[2] / rest } else { 1.0 };
                    target = [at[0] * m.stride, at[1] * m.stride, at[2] * taller];
                }
            }
            let low = low + (target[2] - foot.position[2]);
            if low < -ALLOWED {
                target[2] -= low;
            }
            if length(sub(target, foot.position)) > 1e-5 {
                let (hip, knee, ankle) = (thigh.position, calf.position, foot.position);
                let (upper, lower) = (length(sub(knee, hip)), length(sub(ankle, knee)));
                let reach = length(sub(target, hip)).max((upper - lower).abs() + 1e-4).min(upper + lower - 1e-4);
                let axis = cross(sub(hip, knee), sub(ankle, knee));
                if length(axis) > 1e-7 && upper > 0.01 && lower > 0.01 {
                    let now = (dot(direction(sub(hip, knee)), direction(sub(ankle, knee)))).clamp(-1.0, 1.0).acos();
                    let want = ((upper * upper + lower * lower - reach * reach) / (2.0 * upper * lower)).clamp(-1.0, 1.0).acos();
                    let bend = turn(direction(axis), want - now);
                    let bent = add(knee, rotate(bend, sub(ankle, knee)));
                    let swing = between(sub(bent, hip), sub(target, hip));
                    turns = (unit(multiply(swing, thigh.rotation)), unit(multiply(swing, multiply(bend, calf.rotation))));
                    changed[n] = true;
                    raised += 1;
                }
            }
            // A bone between two joints of the chain turns with the joint above it.
            let carried = |bone: usize, joint: &Transform, turned: Quat| {
                let own = skeleton.bones[bone].parent.map_or([0.0, 0.0, 0.0, 1.0], |p| world[p as usize].rotation);
                multiply(turned, multiply(conjugate(joint.rotation), own))
            };
            dense[n].push([
                unit(multiply(conjugate(above), turns.0)),
                unit(multiply(conjugate(carried(leg.calf, thigh, turns.0)), turns.1)),
                unit(multiply(conjugate(carried(leg.foot, calf, turns.1)), foot.rotation)),
            ]);
        }
    }
    let mut out = motion.clone();
    for (n, leg) in legs.iter().enumerate().filter(|(n, _)| changed[*n]) {
        for (k, bone) in [leg.thigh, leg.calf, leg.foot].into_iter().enumerate() {
            let id = skeleton.bones[bone].controller_id;
            let rotations = (0..=last).map(|f| (f, dense[n][f as usize][k])).collect();
            match out.bones.iter_mut().find(|b| b.bone == id) {
                Some(keys) => keys.rotations = rotations,
                None => out.bones.push(BoneKeys { bone: id, rotations, positions: Vec::new() }),
            }
        }
    }
    Fitted { motion: out, before, raised, level: true }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hips at 1 m with two straight legs down the z axis; each foot bone 10 cm up, and a
    /// boot whose toe reaches 30 cm forward of the ankle at ground height.
    fn figure() -> (Mesh, Skeleton) {
        let rest = |p: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position: p };
        let mut bones = vec![("root".to_string(), None, rest([0.0; 3])), ("hips".to_string(), Some(0), rest([0.0, 0.0, 1.0]))];
        let mut mesh = Mesh::default();
        for (side, x) in [("l", 0.1f32), ("r", -0.1)] {
            let first = bones.len() as u32;
            bones.push((format!("{side}_thigh"), Some(1), rest([x, 0.0, 0.95])));
            bones.push((format!("{side}_calf"), Some(first), rest([x, 0.02, 0.5])));
            bones.push((format!("{side}_foot"), Some(first + 1), rest([x, 0.0, 0.1])));
            for p in [[x, -0.05, 0.0], [x, 0.3, 0.0], [x, 0.0, 0.1]] {
                mesh.positions.push(p);
                mesh.joints.push([first as u16 + 2, 0, 0, 0, 0, 0, 0, 0]);
                mesh.weights.push([255, 0, 0, 0, 0, 0, 0, 0]);
            }
        }
        (mesh, Skeleton::from_world(&bones).unwrap())
    }

    #[test]
    fn a_foot_tipped_toe_down_is_raised_until_its_toe_is_on_the_ground() {
        let (mesh, skeleton) = figure();
        let foot = skeleton.bones.iter().find(|b| b.name == "l_foot").unwrap();
        // Tip the left foot 30 degrees toe down about x at frame 1, level at frames 0 and 2.
        let tipped = multiply(foot.local.rotation, turn([1.0, 0.0, 0.0], -30f32.to_radians()));
        let motion = Motion {
            name: "step".to_string(),
            fps: 30.0,
            bones: vec![BoneKeys { bone: foot.controller_id, rotations: vec![(0, foot.local.rotation), (1, tipped), (2, foot.local.rotation)], positions: Vec::new() }],
        };
        let before = lowest_point(&mesh, &skeleton, &motion).unwrap();
        assert!((before + 0.3 * 30f32.to_radians().sin() - 0.1 * (1.0 - 30f32.to_radians().cos())).abs() < 0.02, "{before}");
        let fitted = fit(&mesh, &skeleton, &motion);
        // The frames either side answer for the half frame towards the tipped one.
        assert_eq!(fitted.raised, 3);
        assert!((fitted.before.unwrap() - before).abs() < 1e-6);
        let after = lowest_point(&mesh, &skeleton, &fitted.motion).unwrap();
        assert!(after.abs() < 0.001, "{after}");
        // The right leg never went under, so it got no keys.
        let right = skeleton.bones.iter().find(|b| b.name == "r_thigh").unwrap();
        assert!(fitted.motion.bones.iter().all(|b| b.bone != right.controller_id));
        // The foot keeps the angle the clip gave it: its toe is still 15 cm below its ankle.
        let tracks = tracks(&skeleton, &fitted.motion);
        let world = pose(&skeleton, &tracks, 1.0);
        let at = skeleton.bones.iter().position(|b| b.name == "l_foot").unwrap();
        let toe = add(world[at].position, rotate(world[at].rotation, [0.0, 0.3, -0.1]));
        assert!(toe[2].abs() < 0.001 && (world[at].position[2] - toe[2] - 0.2366).abs() < 0.01, "{toe:?} {:?}", world[at].position);
    }

    #[test]
    fn a_clip_that_keeps_its_feet_up_is_left_as_it_is() {
        let (mesh, skeleton) = figure();
        let hips = &skeleton.bones[1];
        let motion = Motion {
            name: "hop".to_string(),
            fps: 30.0,
            bones: vec![BoneKeys { bone: hips.controller_id, rotations: Vec::new(), positions: vec![(0, [0.0, 0.0, 1.0]), (4, [0.0, 0.0, 1.2])] }],
        };
        let fitted = fit(&mesh, &skeleton, &motion);
        assert_eq!(fitted.raised, 0);
        assert_eq!(fitted.motion, motion);
    }

    #[test]
    fn the_feet_locks_follow_the_feet() {
        let rest = |p: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position: p };
        let bones: Vec<(String, Option<u32>, Transform)> = [
            ("World", None, [0.0, 0.0, 0.0]),
            ("Hips", Some(0), [0.0, 0.0, 1.0]),
            ("RightUpLeg", Some(1), [0.1, 0.0, 0.95]),
            ("RightLeg", Some(2), [0.1, 0.0, 0.5]),
            ("RightFoot", Some(3), [0.1, 0.0, 0.1]),
            ("RightFoot_IKLock", Some(0), [0.1, 0.0, 0.1]),
        ]
        .iter()
        .map(|(n, p, at)| (n.to_string(), *p, rest(*at)))
        .collect();
        let skeleton = Skeleton::from_world(&bones).unwrap();
        // The hips rise half a metre over ten frames, the thigh swings forward.
        let hips = skeleton.bones[1].controller_id;
        let thigh = skeleton.bones[2].controller_id;
        let motion = Motion {
            name: "lift".into(),
            fps: 30.0,
            bones: vec![
                BoneKeys { bone: hips, rotations: vec![], positions: vec![(0, [0.0, 0.0, 1.0]), (10, [0.0, 0.0, 1.5])] },
                BoneKeys { bone: thigh, rotations: vec![(0, [0.0, 0.0, 0.0, 1.0]), (10, turn([1.0, 0.0, 0.0], 0.8))], positions: vec![] },
            ],
        };
        let locked = feet_locks(&skeleton, &motion);
        assert_eq!(locked.bones.len(), 3);
        let tr = tracks(&skeleton, &locked);
        for frame in [0.0, 4.0, 10.0] {
            let world = pose(&skeleton, &tr, frame);
            assert!(length(sub(world[5].position, world[4].position)) < 1e-5, "frame {frame}: {:?} {:?}", world[5].position, world[4].position);
            let same: f32 = (0..4).map(|k| world[5].rotation[k] * world[4].rotation[k]).sum();
            assert!(same.abs() > 0.99999);
        }
        // Done again, the tracks are replaced, not added twice.
        assert_eq!(feet_locks(&skeleton, &locked).bones.len(), 3);
        // A skeleton without locks gets the clip back as it was.
        let plain = Skeleton::from_world(&bones[..5]).unwrap();
        assert_eq!(feet_locks(&plain, &motion), motion);
    }
}
