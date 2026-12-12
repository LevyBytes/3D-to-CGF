//! Putting a skinned mesh made for one skeleton onto a copy of another skeleton that is
//! reshaped to fit it.
//!
//! Animation keys turn each bone from its rest direction, so a clip made for one skeleton
//! twists a mesh on a skeleton whose bones rest in other directions, even where the bones
//! share names. Here the mesh stays where it is. A copy of the animated skeleton is made
//! with its own bone names, order and rest directions, and each bone moved to where the
//! mesh's matching bone sits. The mesh's weights are handed to the matching bones. Clips
//! of the animated skeleton then turn the reshaped copy as they turn the original, and at
//! the original's rest pose the mesh stands in its own shape.

use crate::bytes::{Error, Result};
use crate::mesh::Mesh;
use crate::retarget::Mapping;
use crate::skeleton::{conjugate, rotate, Skeleton, Transform};

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn length(a: V3) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// For each bone of `target`, the bone of `source` it stands for: the first pair of the
/// mapping that names it and a bone `source` has.
fn stands_for(source: &Skeleton, target: &Skeleton, mapping: &Mapping) -> Vec<Option<usize>> {
    let find = |s: &Skeleton, name: &str| s.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    target
        .bones
        .iter()
        .map(|t| mapping.pairs.iter().filter(|(_, to)| to.eq_ignore_ascii_case(&t.name)).find_map(|(from, _)| find(source, from)))
        .collect()
}

/// A copy of `target` with each mapped bone moved to where its `source` bone sits. Rest
/// directions, names, order and ids are `target`'s. A bone with no counterpart keeps its
/// place under its parent, stretched by as much as the parent's own bone grew.
pub fn shaped(source: &Skeleton, target: &Skeleton, mapping: &Mapping) -> Skeleton {
    let from = stands_for(source, target, mapping);
    let count = target.bones.len();
    let mut out = target.clone();
    let mut placed = vec![false; count];
    // How much each bone grew: the distance to its first mapped child, new over old.
    let mut grew = vec![1.0f32; count];
    fn place(b: usize, target: &Skeleton, source: &Skeleton, from: &[Option<usize>], out: &mut Skeleton, placed: &mut [bool], grew: &mut [f32]) {
        if placed[b] {
            return;
        }
        let parent = target.bones[b].parent.map(|p| p as usize);
        if let Some(p) = parent {
            place(p, target, source, from, out, placed, grew);
        }
        out.bones[b].world.position = match (from[b], parent) {
            (Some(s), _) => source.bones[s].world.position,
            (None, Some(p)) => {
                let above = &out.bones[p].world;
                let offset = target.bones[b].local.position.map(|v| v * grew[p]);
                let turned = rotate(above.rotation, offset);
                [above.position[0] + turned[0], above.position[1] + turned[1], above.position[2] + turned[2]]
            }
            (None, None) => target.bones[b].world.position,
        };
        placed[b] = true;
        // A bone's own growth follows from its first mapped child, else its parent's.
        grew[b] = parent.map_or(1.0, |p| grew[p]);
        let child = (0..target.bones.len()).find(|&c| target.bones[c].parent == Some(b as u32) && from[c].is_some() && target.bones[c].local.position.iter().any(|v| v.abs() > 0.01));
        if let Some(c) = child {
            let old = length(target.bones[c].local.position);
            let new = length(sub(source.bones[from[c].expect("mapped")].world.position, out.bones[b].world.position));
            if old > 0.01 {
                grew[b] = new / old;
            }
        }
    }
    for b in 0..count {
        place(b, target, source, &from, &mut out, &mut placed, &mut grew);
    }
    for b in 0..count {
        let world = out.bones[b].world.clone();
        out.bones[b].local = match out.bones[b].parent {
            Some(p) => {
                let above = out.bones[p as usize].world.clone();
                Transform { rotation: out.bones[b].local.rotation, position: rotate(conjugate(above.rotation), sub(world.position, above.position)) }
            }
            None => world,
        };
    }
    out
}

/// Hand a mesh's weights to the bones of `target`. `own` is the bone list the mesh's bone
/// numbers index (a skinned mesh file's own, often part of `source`). Each bone goes to the
/// target bone the mapping gives it; a bone the mapping leaves out follows the nearest
/// bone above it that the mapping does give one, looking up through `source` and, for a
/// bone `source` lacks (a face bone of a head's own skeleton), up through `own`. Returns how many of the
/// mesh's bones were left out and followed a bone above.
pub fn reskin(mesh: &mut Mesh, own: &Skeleton, source: &Skeleton, target: &Skeleton, mapping: &Mapping) -> Result<usize> {
    let find = |s: &Skeleton, name: &str| s.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let mapped = |name: &str| mapping.pairs.iter().filter(|(from, _)| from.eq_ignore_ascii_case(name)).find_map(|(_, to)| find(target, to));
    let mut followed = 0;
    let mut to = Vec::with_capacity(own.bones.len());
    for bone in &own.bones {
        let mut found = mapped(&bone.name);
        if found.is_none() {
            followed += 1;
            // Up the mesh's own list until a bone the mapping pairs or `source` has.
            let mut name = bone.name.clone();
            let mut up = Some(bone);
            while found.is_none() && find(source, &name).is_none() {
                up = up.and_then(|b| b.parent).and_then(|p| own.bones.get(p as usize));
                let Some(above) = up else { break };
                name = above.name.clone();
                found = mapped(&name);
            }
            let mut at = find(source, &name);
            while let (None, Some(s)) = (found, at) {
                at = source.bones[s].parent.map(|p| p as usize);
                found = at.and_then(|p| mapped(&source.bones[p].name));
            }
        }
        to.push(found.ok_or_else(|| Error::new(0, format!("bone {} has no mapped bone above it", bone.name)))?);
    }
    for (joints, weights) in mesh.joints.iter_mut().zip(&mut mesh.weights) {
        // Weights that land on one bone are added together.
        let mut merged: Vec<(u16, u32)> = Vec::with_capacity(8);
        for (j, w) in joints.iter().zip(weights.iter()).filter(|(_, w)| **w > 0) {
            let bone = *to.get(*j as usize).ok_or_else(|| Error::new(0, "a vertex names a bone the mesh's bone list lacks"))? as u16;
            match merged.iter_mut().find(|m| m.0 == bone) {
                Some(m) => m.1 += *w as u32,
                None => merged.push((bone, *w as u32)),
            }
        }
        merged.sort_by(|a, b| b.1.cmp(&a.1));
        (*joints, *weights) = ([0; 8], [0; 8]);
        for (slot, (bone, weight)) in merged.into_iter().enumerate() {
            (joints[slot], weights[slot]) = (bone, weight.min(255) as u8);
        }
    }
    Ok(followed)
}

/// For each bone of `own`, whether it only holds numbers for the game (a blend weight, a
/// switch) in its keys: a bone both skeletons have, without children, that rests on its
/// parent unturned in both, and is not named as a target. Such keys mean the same on any
/// skeleton and are carried as they are.
fn holders(made_for: &Skeleton, own: &Skeleton) -> Vec<bool> {
    let childless = |s: &Skeleton, b: usize| !s.bones.iter().any(|c| c.parent == Some(b as u32));
    let still = |t: &Transform| length(t.position) < 1e-4 && t.rotation[3].abs() > 0.99999;
    own.bones
        .iter()
        .enumerate()
        .map(|(b, bone)| {
            let Some(o) = made_for.bones.iter().position(|o| o.name.eq_ignore_ascii_case(&bone.name)) else { return false };
            bone.parent.is_some() && childless(own, b) && childless(made_for, o) && still(&bone.local) && still(&made_for.bones[o].local) && !bone.name.to_ascii_lowercase().ends_with("target")
        })
        .collect()
}

/// A skeleton file's bones as a mesh was bound to them. A mesh's own bone list can hold
/// some bones (muscle helpers, say) at other places under their parents than the skeleton
/// file rests them at, because the skeleton's own clips key those bones on every frame. A
/// clip from elsewhere does not, and the mesh would be pulled to the skeleton file's
/// places. Returns a copy of `full` in which each such bone rests where `bind` has it, and
/// for each of them a key that holds it there, to add to clips that do not key it. Bones
/// in `settled` (by their numbers) are left as `full` has them: an earlier mesh placed them.
pub fn bound(full: &Skeleton, bind: &Skeleton, settled: &[u32]) -> (Skeleton, Vec<crate::anim::BoneKeys>) {
    use crate::skeleton::multiply;
    let mut out = full.clone();
    let mut held = Vec::new();
    for b in 0..out.bones.len() {
        let bone = &full.bones[b];
        let theirs = bind.bones.iter().find(|o| o.controller_id == bone.controller_id);
        let name_above = |s: &Skeleton, bone: &crate::skeleton::Bone| bone.parent.map(|p| s.bones[p as usize].name.to_ascii_lowercase());
        if let Some(theirs) = theirs.filter(|o| name_above(bind, o) == name_above(full, bone) && !settled.contains(&bone.controller_id)) {
            let apart = length(sub(theirs.local.position, bone.local.position));
            let same: f32 = (0..4).map(|k| theirs.local.rotation[k] * bone.local.rotation[k]).sum();
            if apart > 0.001 || same.abs() < 0.99999 {
                out.bones[b].local = theirs.local.clone();
                held.push(crate::anim::BoneKeys { bone: bone.controller_id, rotations: vec![(0, theirs.local.rotation)], positions: vec![(0, theirs.local.position)] });
            }
        }
        // Parents come before their children in a skeleton file.
        let local = out.bones[b].local.clone();
        out.bones[b].world = match out.bones[b].parent.map(|p| out.bones[p as usize].world.clone()) {
            Some(above) if (out.bones[b].parent.unwrap_or(0) as usize) < b => {
                let moved = rotate(above.rotation, local.position);
                Transform { rotation: crate::skeleton::unit(multiply(above.rotation, local.rotation)), position: std::array::from_fn(|k| above.position[k] + moved[k]) }
            }
            Some(_) => out.bones[b].world.clone(),
            None => local,
        };
    }
    (out, held)
}

/// A clip made for one skeleton, carried to another whose bones share names but rest in
/// other directions and sit in other places. Nothing of the second skeleton changes: each
/// of its bones that the first also has is turned, from its own rest direction, by as much
/// as the clip turns the first skeleton's bone from its rest direction, measured in the
/// skeleton's space. A bone the first skeleton lacks keeps its rest place under its
/// parent. A bone the clip moves keeps the direction the clip puts it in from its parent,
/// at a distance scaled by how much longer its rest offset from the parent is on this
/// skeleton (by `stride` for a bone that rests on its parent, or has none). A bone that
/// only holds numbers (see `holders`) keeps its keys as they are. Keys fall on the frames
/// the clip has them for that bone.
/// A body's frame: right, forward and up, from the line up the trunk and the line across it.
fn body_frame(up: V3, across: V3) -> Option<[V3; 3]> {
    let unit3 = |v: V3| {
        let l = length(v);
        (l > 1e-6).then(|| [v[0] / l, v[1] / l, v[2] / l])
    };
    let u = unit3(up)?;
    let d = across[0] * u[0] + across[1] * u[1] + across[2] * u[2];
    let r = unit3([across[0] - u[0] * d, across[1] - u[1] * d, across[2] - u[2] * d])?;
    // Forward is up x right for a figure facing +y with +x on its right and +z up.
    let f = [u[1] * r[2] - u[2] * r[1], u[2] * r[0] - u[0] * r[2], u[0] * r[1] - u[1] * r[0]];
    Some([r, f, u])
}

/// Turn each arm and leg bone of `own` (posed as `world`), parents first, about its joint
/// with everything under it, so that it points, in the body's frame, as the same bone of
/// `made_for` (posed as `them`) points in that figure's frame. The body's frame for the arms
/// is the line from Spine3 to the Neck and the shoulder line; for the legs, the line from
/// the Hips to the first spine bone and the hip line. Each bone keeps the twist its turn gave
/// it. A figure whose arms rest at other angles from its trunk than the clip's figure then
/// holds its arms where the clip's figure does, in front of the trunk or beside it.
fn align_limbs(made_for: &Skeleton, own: &Skeleton, them: &[Transform], world: &mut [Transform]) {
    use crate::skeleton::{multiply, unit};
    let find = |s: &Skeleton, name: &str| s.bones.iter().position(|b| b.name.eq_ignore_ascii_case(name));
    let both = |name: &str| Some((find(made_for, name)?, find(own, name)?));
    let spine = ["Spine1", "Spine"].iter().find_map(|n| both(n));
    let frames = |world: &[Transform]| -> Option<([V3; 3], [V3; 3])> {
        let (chest, neck, rarm, larm) = (both("Spine3")?, both("Neck")?, both("RightArm")?, both("LeftArm")?);
        let mine = body_frame(sub(world[neck.1].position, world[chest.1].position), sub(world[rarm.1].position, world[larm.1].position))?;
        let theirs = body_frame(sub(them[neck.0].position, them[chest.0].position), sub(them[rarm.0].position, them[larm.0].position))?;
        Some((theirs, mine))
    };
    let leg_frames = |world: &[Transform]| -> Option<([V3; 3], [V3; 3])> {
        let (hips, low) = (both("Hips")?, spine?);
        let (rleg, lleg) = (both("RightUpLeg")?, both("LeftUpLeg")?);
        let mine = body_frame(sub(world[low.1].position, world[hips.1].position), sub(world[rleg.1].position, world[lleg.1].position))?;
        let theirs = body_frame(sub(them[low.0].position, them[hips.0].position), sub(them[rleg.0].position, them[lleg.0].position))?;
        Some((theirs, mine))
    };
    let under: Vec<Vec<usize>> = {
        let mut kids = vec![Vec::new(); own.bones.len()];
        for (b, bone) in own.bones.iter().enumerate() {
            if let Some(p) = bone.parent {
                kids[p as usize].push(b);
            }
        }
        kids
    };
    for (bone, next, legs) in [("Arm", "ForeArm", false), ("ForeArm", "Hand", false), ("UpLeg", "Leg", true), ("Leg", "Foot", true)] {
        for side in ["Right", "Left"] {
            let (Some(b), Some(c)) = (both(&format!("{side}{bone}")), both(&format!("{side}{next}"))) else { continue };
            let Some((theirs, mine)) = (if legs { leg_frames(world) } else { frames(world) }) else { continue };
            let t = sub(them[c.0].position, them[b.0].position);
            let coords = [0, 1, 2].map(|k| t[0] * theirs[k][0] + t[1] * theirs[k][1] + t[2] * theirs[k][2]);
            let want: V3 = std::array::from_fn(|i| coords[0] * mine[0][i] + coords[1] * mine[1][i] + coords[2] * mine[2][i]);
            let now = sub(world[c.1].position, world[b.1].position);
            let (ln, lw) = (length(now), length(want));
            if ln < 1e-6 || lw < 1e-6 {
                continue;
            }
            let (n, w) = (now.map(|v| v / ln), want.map(|v| v / lw));
            let d = n[0] * w[0] + n[1] * w[1] + n[2] * w[2];
            if d > 0.999_999 {
                continue;
            }
            let axis = [n[1] * w[2] - n[2] * w[1], n[2] * w[0] - n[0] * w[2], n[0] * w[1] - n[1] * w[0]];
            let turn = if d < -0.999_999 { continue } else { unit([axis[0], axis[1], axis[2], 1.0 + d]) };
            // The bone and everything under it, about the joint.
            let pivot = world[b.1].position;
            let mut stack = vec![b.1];
            while let Some(x) = stack.pop() {
                world[x].rotation = unit(multiply(turn, world[x].rotation));
                let off = rotate(turn, sub(world[x].position, pivot));
                world[x].position = [pivot[0] + off[0], pivot[1] + off[1], pivot[2] + off[2]];
                stack.extend(under[x].iter().copied());
            }
        }
    }
}

pub fn carried(made_for: &Skeleton, own: &Skeleton, motion: &crate::anim::Motion, stride: f32) -> crate::anim::Motion {
    use crate::footing::{pose, tracks};
    use crate::skeleton::{multiply, unit};
    let theirs: Vec<Option<usize>> = own.bones.iter().map(|b| made_for.bones.iter().position(|o| o.name.eq_ignore_ascii_case(&b.name))).collect();
    let their_tracks = tracks(made_for, motion);
    let mut out = crate::anim::Motion { name: motion.name.clone(), fps: motion.fps, bones: Vec::new() };
    // The bones to key, with the clip's keys for each.
    let holds = holders(made_for, own);
    let all: Vec<(usize, &crate::anim::BoneKeys)> = (0..own.bones.len()).filter_map(|b| theirs[b].and_then(|o| their_tracks[o]).map(|k| (b, k))).collect();
    let keyed: Vec<(usize, &crate::anim::BoneKeys)> = all.iter().filter(|(b, _)| !holds[*b]).cloned().collect();
    let Some(last) = keyed.iter().flat_map(|(_, k)| k.rotations.iter().map(|x| x.0).chain(k.positions.iter().map(|x| x.0))).max() else { return out };
    for (b, _) in &keyed {
        out.bones.push(crate::anim::BoneKeys { bone: own.bones[*b].controller_id, rotations: Vec::new(), positions: Vec::new() });
    }
    for frame in 0..=last {
        if !keyed.iter().any(|(_, k)| k.rotations.iter().any(|x| x.0 == frame) || k.positions.iter().any(|x| x.0 == frame)) {
            continue;
        }
        let them = pose(made_for, &their_tracks, frame as f32);
        // This skeleton's bones in its own space at this frame.
        let mut world: Vec<Option<Transform>> = vec![None; own.bones.len()];
        fn place(b: usize, own: &Skeleton, made_for: &Skeleton, theirs: &[Option<usize>], them: &[Transform], moved: &[bool], stride: f32, world: &mut Vec<Option<Transform>>) -> Transform {
            if let Some(done) = &world[b] {
                return done.clone();
            }
            let bone = &own.bones[b];
            let above = bone.parent.map(|p| place(p as usize, own, made_for, theirs, them, moved, stride, world));
            let rest = match &above {
                Some(a) => Transform { rotation: multiply(a.rotation, bone.local.rotation), position: std::array::from_fn(|k| a.position[k] + rotate(a.rotation, bone.local.position)[k]) },
                None => bone.world.clone(),
            };
            let out = match theirs[b] {
                Some(o) => {
                    let turned = unit(multiply(multiply(them[o].rotation, conjugate(made_for.bones[o].world.rotation)), bone.world.rotation));
                    let position = if moved[b] {
                        let their_parent = made_for.bones[o].parent.map(|p| p as usize);
                        let same_parent = match (bone.parent, their_parent) {
                            (Some(p), Some(q)) => theirs[p as usize] == Some(q),
                            (None, None) => true,
                            _ => false,
                        };
                        match (&above, their_parent, same_parent) {
                            (Some(a), Some(q), true) => {
                                let (was, now) = (length(made_for.bones[o].local.position), length(bone.local.position));
                                let grew = if was > 0.01 { now / was } else { stride };
                                let offset = sub(them[o].position, them[q].position);
                                std::array::from_fn(|k| a.position[k] + offset[k] * grew)
                            }
                            (None, None, true) => them[o].position.map(|v| v * stride),
                            _ => {
                                let (was, now) = (made_for.bones[o].world.position[2], bone.world.position[2]);
                                let taller = if was > 0.05 { now / was } else { stride };
                                [them[o].position[0] * stride, them[o].position[1] * stride, them[o].position[2] * taller]
                            }
                        }
                    } else {
                        rest.position
                    };
                    Transform { rotation: turned, position }
                }
                None => rest,
            };
            world[b] = Some(out.clone());
            out
        }
        let moved: Vec<bool> = (0..own.bones.len()).map(|b| keyed.iter().any(|(k, keys)| *k == b && !keys.positions.is_empty())).collect();
        // Every bone placed, then the arms and legs pointed as the clip's figure points them.
        let mut placed: Vec<Transform> = (0..own.bones.len()).map(|b| place(b, own, made_for, &theirs, &them, &moved, stride, &mut world)).collect();
        align_limbs(made_for, own, &them, &mut placed);
        for (slot, (b, keys)) in keyed.iter().enumerate() {
            let at = placed[*b].clone();
            let above = own.bones[*b].parent.map(|p| placed[p as usize].clone());
            if keys.rotations.iter().any(|x| x.0 == frame) {
                let local = above.as_ref().map_or(at.rotation, |a| unit(multiply(conjugate(a.rotation), at.rotation)));
                out.bones[slot].rotations.push((frame, local));
            }
            if keys.positions.iter().any(|x| x.0 == frame) {
                let local = above.as_ref().map_or(at.position, |a| rotate(conjugate(a.rotation), sub(at.position, a.position)));
                out.bones[slot].positions.push((frame, local));
            }
        }
    }
    for (b, keys) in all.iter().filter(|(b, _)| holds[*b]) {
        out.bones.push(crate::anim::BoneKeys { bone: own.bones[*b].controller_id, rotations: keys.rotations.clone(), positions: keys.positions.clone() });
    }
    out
}

/// An overlay clip (one whose keys are added onto another clip's pose) made for one
/// skeleton, carried to another. Each key of such a clip is a turn and a move measured
/// under the bone's parent, so it is restated under the second skeleton's parent: the same
/// turn about the same line in the skeleton's space, the move pointing the same way and
/// scaled by `stride`. Tracks of bones the second skeleton lacks are dropped.
pub fn carried_overlay(made_for: &Skeleton, own: &Skeleton, motion: &crate::anim::Motion, stride: f32) -> crate::anim::Motion {
    use crate::skeleton::{multiply, unit};
    let mut out = crate::anim::Motion { name: motion.name.clone(), fps: motion.fps, bones: Vec::new() };
    let holds = holders(made_for, own);
    for keys in &motion.bones {
        let Some(theirs) = made_for.bones.iter().find(|b| b.controller_id == keys.bone) else { continue };
        let Some(at) = own.bones.iter().position(|b| b.name.eq_ignore_ascii_case(&theirs.name)) else { continue };
        let ours = &own.bones[at];
        if holds[at] {
            out.bones.push(crate::anim::BoneKeys { bone: ours.controller_id, rotations: keys.rotations.clone(), positions: keys.positions.clone() });
            continue;
        }
        let above = |skeleton: &Skeleton, bone: &crate::skeleton::Bone| bone.parent.map_or([0.0, 0.0, 0.0, 1.0], |p| skeleton.bones[p as usize].world.rotation);
        // From the second skeleton's parent's directions to the first's.
        let across = unit(multiply(conjugate(above(made_for, theirs)), above(own, ours)));
        out.bones.push(crate::anim::BoneKeys {
            bone: ours.controller_id,
            rotations: keys.rotations.iter().map(|(f, q)| (*f, unit(multiply(multiply(conjugate(across), *q), across)))).collect(),
            positions: keys.positions.iter().map(|(f, p)| (*f, rotate(conjugate(across), *p).map(|v| v * stride))).collect(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arms_carried_to_a_figure_whose_arms_rest_otherwise_point_as_the_clip_points_them() {
        use crate::skeleton::unit;
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let figure = |right: [V3; 3]| {
            let left = right.map(|p| [-p[0], p[1], p[2]]);
            let bones: Vec<(String, Option<u32>, Transform)> = [
                ("World", None, [0.0, 0.0, 0.0]),
                ("Hips", Some(0), [0.0, 0.0, 1.0]),
                ("Spine1", Some(1), [0.0, 0.0, 1.1]),
                ("Spine3", Some(2), [0.0, 0.0, 1.4]),
                ("Neck", Some(3), [0.0, 0.0, 1.5]),
                ("RightArm", Some(3), right[0]),
                ("RightForeArm", Some(5), right[1]),
                ("RightHand", Some(6), right[2]),
                ("LeftArm", Some(3), left[0]),
                ("LeftForeArm", Some(8), left[1]),
                ("LeftHand", Some(9), left[2]),
            ]
            .iter()
            .map(|(n, p, w)| (n.to_string(), *p, at(*w)))
            .collect();
            Skeleton::from_world(&bones).unwrap()
        };
        // The clip's figure rests its arms straight out; the other hangs them down and back.
        let human = figure([[0.2, 0.0, 1.4], [0.5, 0.0, 1.4], [0.8, 0.0, 1.4]]);
        let other = figure([[0.2, 0.0, 1.4], [0.3, -0.2, 1.15], [0.35, -0.35, 0.9]]);
        // The clip points the human's right arm down and forward.
        let want = [0.0, 0.5, -0.866_025_4];
        let from = [1.0, 0.0, 0.0];
        let axis = [from[1] * want[2] - from[2] * want[1], from[2] * want[0] - from[0] * want[2], from[0] * want[1] - from[1] * want[0]];
        let turn = unit([axis[0], axis[1], axis[2], 1.0 + from[0] * want[0] + from[1] * want[1] + from[2] * want[2]]);
        // Clips key every limb bone; the forearm stays straight on the arm.
        let motion = crate::anim::Motion {
            name: "reach".into(),
            fps: 30.0,
            bones: vec![
                crate::anim::BoneKeys { bone: human.bones[5].controller_id, rotations: vec![(0, turn)], positions: vec![] },
                crate::anim::BoneKeys { bone: human.bones[6].controller_id, rotations: vec![(0, [0.0, 0.0, 0.0, 1.0])], positions: vec![] },
                crate::anim::BoneKeys { bone: human.bones[8].controller_id, rotations: vec![(0, [0.0, 0.0, 0.0, 1.0])], positions: vec![] },
                crate::anim::BoneKeys { bone: human.bones[9].controller_id, rotations: vec![(0, [0.0, 0.0, 0.0, 1.0])], positions: vec![] },
            ],
        };
        let carried = carried(&human, &other, &motion, 1.0);
        let world = crate::footing::pose(&other, &crate::footing::tracks(&other, &carried), 0.0);
        let along = |a: usize, b: usize| {
            let d = sub(world[b].position, world[a].position);
            let l = length(d);
            [d[0] / l, d[1] / l, d[2] / l]
        };
        // Upper arm and forearm both point as the human's (straight) arm does: forward, not back.
        for (a, b) in [(5, 6), (6, 7)] {
            let d = along(a, b);
            assert!(d[0] * want[0] + d[1] * want[1] + d[2] * want[2] > 0.999, "bone {a} points {d:?}");
        }
        // The left arm, keyed at the human's rest, goes straight out to the side as the human's.
        let l = along(8, 9);
        assert!(l[0] < -0.999, "{l:?}");
    }

    #[test]
    fn a_bone_the_mesh_was_bound_to_elsewhere_is_held_there() {
        // The skeleton file rests a helper 0.3 m from where the mesh was bound to it, and
        // a tip under the helper follows.
        let full = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.0], 0.0), ("helper", Some(1), [0.0, 0.3, 1.2], 0.0), ("tip", Some(2), [0.0, 0.3, 1.4], 0.0), ("spare", Some(1), [0.2, 0.0, 1.0], 0.0)]);
        let bind = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.0], 0.0), ("helper", Some(1), [0.0, 0.0, 1.2], 0.0), ("tip", Some(2), [0.0, 0.0, 1.4], 0.0)]);
        let (posed, held) = bound(&full, &bind, &[]);
        assert_eq!(bound(&full, &bind, &[full.bones[2].controller_id]), (full.clone(), Vec::new()));
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].bone, full.bones[2].controller_id);
        let at = held[0].positions[0].1;
        assert!(at[0].abs() < 1e-6 && at[1].abs() < 1e-6 && (at[2] - 0.2).abs() < 1e-6, "{at:?}");
        assert!((posed.bones[2].world.position[1]).abs() < 1e-6 && (posed.bones[3].world.position[1]).abs() < 1e-6, "{:?}", posed.bones[3].world.position);
        assert_eq!(posed.bones[4], full.bones[4]);
    }

    #[test]
    fn a_bone_that_only_holds_numbers_keeps_its_keys() {
        // Both skeletons have a childless bone resting on the hips: a weight for the game.
        // The second skeleton's hips rest turned, which would restate a real bone's keys.
        let made_for = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.0], 0.0), ("aim_blend", Some(1), [0.0, 0.0, 1.0], 0.0), ("aim_target", Some(1), [0.0, 0.0, 1.0], 0.0)]);
        let own = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.5], 90.0), ("aim_blend", Some(1), [0.0, 0.0, 1.5], 90.0), ("aim_target", Some(1), [0.0, 0.0, 1.5], 90.0)]);
        let id = |s: &Skeleton, name: &str| s.bones.iter().find(|b| b.name == name).unwrap().controller_id;
        let keys = |bone: u32| crate::anim::BoneKeys { bone, rotations: vec![(0, [0.0, 0.0, 0.0, 1.0])], positions: vec![(0, [0.7, 0.0, 0.0]), (3, [0.2, 0.0, 0.0])] };
        let motion = crate::anim::Motion { name: "aim".to_string(), fps: 30.0, bones: vec![keys(id(&made_for, "aim_blend")), keys(id(&made_for, "aim_target"))] };
        for moved in [carried(&made_for, &own, &motion, 1.5), carried_overlay(&made_for, &own, &motion, 1.5)] {
            let of = |name: &str| moved.bones.iter().find(|k| k.bone == id(&own, name)).unwrap();
            assert_eq!(of("aim_blend").positions, motion.bones[0].positions);
            // The target is a place: under hips turned a quarter turn it is keyed along another axis.
            assert!(of("aim_target").positions[0].1[0].abs() < 1e-5, "{:?}", of("aim_target").positions);
        }
    }

    #[test]
    fn an_overlay_clip_turns_the_second_skeleton_about_the_same_lines() {
        // The second skeleton's hips rest a quarter turn about z from the first's, so the
        // arm under them is keyed under other directions.
        let made_for = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.0], 0.0), ("arm", Some(1), [0.0, 0.0, 1.5], 0.0), ("extra", Some(1), [0.0, 0.0, 1.2], 0.0)]);
        let own = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.5], 90.0), ("arm", Some(1), [0.0, 0.0, 2.25], 90.0)]);
        let id = |s: &Skeleton, name: &str| s.bones.iter().find(|b| b.name == name).unwrap().controller_id;
        let (s, c) = (15f32.to_radians().sin(), 15f32.to_radians().cos());
        let motion = crate::anim::Motion {
            name: "breathe_add".to_string(),
            fps: 30.0,
            bones: vec![
                crate::anim::BoneKeys { bone: id(&made_for, "arm"), rotations: vec![(0, [s, 0.0, 0.0, c])], positions: vec![(0, [0.0, 0.1, 0.0])] },
                crate::anim::BoneKeys { bone: id(&made_for, "extra"), rotations: vec![(0, [s, 0.0, 0.0, c])], positions: Vec::new() },
            ],
        };
        let moved = carried_overlay(&made_for, &own, &motion, 2.0);
        assert_eq!(moved.bones.len(), 1);
        let (turn, slide) = (moved.bones[0].rotations[0].1, moved.bones[0].positions[0].1);
        // Under hips turned a quarter turn about z, the skeleton's x is the parent's -y and
        // its y is the parent's x: the same turn and move are keyed about those.
        assert!((turn[1] + s).abs() < 1e-5 && turn[0].abs() < 1e-5 && (turn[3] - c).abs() < 1e-5, "{turn:?}");
        assert!((slide[0] - 0.2).abs() < 1e-5 && slide[1].abs() < 1e-5, "{slide:?}");
        // In the skeleton's space both are what the clip asks of the first skeleton.
        let hips = own.bones[1].world.rotation;
        let line = rotate(hips, [turn[0], turn[1], turn[2]]);
        assert!((line[0] - s).abs() < 1e-5 && line[1].abs() < 1e-5, "{line:?}");
    }

    #[test]
    fn a_clip_is_carried_to_a_skeleton_that_rests_in_other_directions() {
        // The same two-bone arm, but the second skeleton's bones rest turned a half turn and
        // a quarter turn about z, it stands 1.5 times as tall, and it has a helper bone.
        let made_for = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.0], 0.0), ("arm", Some(1), [0.0, 0.0, 1.5], 0.0)]);
        let own = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.5], 180.0), ("muscle", Some(1), [0.0, 0.0, 1.6], 30.0), ("arm", Some(1), [0.0, 0.0, 2.25], 90.0)]);
        let id = |s: &Skeleton, name: &str| s.bones.iter().find(|b| b.name == name).unwrap().controller_id;
        // The clip turns the hips a quarter turn about x and moves them 0.2 m forward and up.
        let (s, c) = (45f32.to_radians().sin(), 45f32.to_radians().cos());
        let motion = crate::anim::Motion {
            name: "lean".to_string(),
            fps: 30.0,
            bones: vec![
                crate::anim::BoneKeys { bone: id(&made_for, "hips"), rotations: vec![(0, [0.0, 0.0, 0.0, 1.0]), (4, [s, 0.0, 0.0, c])], positions: vec![(0, [0.0, 0.0, 1.0]), (4, [0.0, 0.2, 1.2])] },
                crate::anim::BoneKeys { bone: id(&made_for, "arm"), rotations: vec![(0, [0.0, 0.0, 0.0, 1.0]), (4, [0.0, 0.0, 0.0, 1.0])], positions: Vec::new() },
            ],
        };
        let moved = carried(&made_for, &own, &motion, 1.5);
        let world = |skeleton: &Skeleton, motion: &crate::anim::Motion, frame: f32| crate::footing::pose(skeleton, &crate::footing::tracks(skeleton, motion), frame);
        let (theirs, ours) = (world(&made_for, &motion, 4.0), world(&own, &moved, 4.0));
        // At rest the carried clip is this skeleton's own rest pose.
        for (a, b) in world(&own, &moved, 0.0).iter().zip(&own.bones) {
            assert!(a.position.iter().zip(&b.world.position).all(|(x, y)| (x - y).abs() < 1e-5), "{:?} {:?}", a.position, b.world.position);
        }
        // The hips went 1.5 times as far forward and stand 1.5 times as high.
        assert!((ours[1].position[1] - 0.3).abs() < 1e-5 && (ours[1].position[2] - 1.8).abs() < 1e-5, "{:?}", ours[1].position);
        // The arm swings to the same side as the first skeleton's: its offset from the hips
        // points the same way, 1.5 times as long.
        let reach = |w: &[Transform], hips: usize, arm: usize| sub(w[arm].position, w[hips].position);
        let (a, b) = (reach(&theirs, 1, 2), reach(&ours, 1, 3));
        assert!((0..3).all(|k| (a[k] * 1.5 - b[k]).abs() < 1e-4), "{a:?} {b:?}");
        // The helper bone, which the clip's skeleton lacks, has no keys and rides the hips.
        assert!(moved.bones.iter().all(|k| k.bone != id(&own, "muscle")));
    }

    fn bones(list: &[(&str, Option<u32>, V3, f32)]) -> Skeleton {
        // Each bone turned about z by its angle, to give the two skeletons other rest directions.
        let all: Vec<(String, Option<u32>, Transform)> = list
            .iter()
            .map(|(name, parent, at, angle)| {
                let (s, c) = (angle.to_radians() * 0.5).sin_cos();
                (name.to_string(), *parent, Transform { rotation: [0.0, 0.0, s, c], position: *at })
            })
            .collect();
        Skeleton::from_world(&all).unwrap()
    }

    #[test]
    fn a_copy_takes_the_mesh_skeletons_places_and_keeps_its_own_rest_directions() {
        // The mesh's skeleton has a longer leg with one more joint, and rests turned about.
        let source = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.4], 180.0), ("knee", Some(1), [0.0, 0.1, 0.7], 90.0), ("hock", Some(2), [0.0, -0.1, 0.4], 90.0), ("pad", Some(3), [0.0, 0.1, 0.1], 0.0)]);
        let target = bones(&[("root", None, [0.0; 3], 0.0), ("hips", Some(0), [0.0, 0.0, 1.0], 0.0), ("knee", Some(1), [0.0, 0.0, 0.5], 0.0), ("twist", Some(2), [0.0, 0.0, 0.3], 0.0), ("foot", Some(2), [0.0, 0.0, 0.1], 0.0), ("toe", Some(4), [0.0, 0.15, 0.0], 0.0)]);
        let mapping = Mapping::parse("root = root\nhips = hips\nknee = knee\nhock = foot\npad = toe").unwrap();
        let copy = shaped(&source, &target, &mapping);
        let at = |name: &str| copy.bones.iter().find(|b| b.name == name).unwrap();
        assert_eq!(at("foot").world.position, [0.0, -0.1, 0.4]);
        assert_eq!(at("toe").world.position, [0.0, 0.1, 0.1]);
        // Rest directions are the animated skeleton's own.
        for (a, b) in copy.bones.iter().zip(&target.bones) {
            assert_eq!((a.world.rotation, a.local.rotation, a.controller_id, &a.name), (b.world.rotation, b.local.rotation, b.controller_id, &b.name));
        }
        // The twist bone has no counterpart: it stays 40% of the way down a shin that grew.
        let twist = at("twist").world.position;
        let grew = length(sub([0.0, -0.1, 0.4], [0.0, 0.1, 0.7])) / 0.4;
        assert!((twist[2] - (0.7 - 0.2 * grew)).abs() < 1e-5, "{twist:?}");
        assert!(copy.problems().is_empty(), "{:?}", copy.problems());

        // Weights: the hock goes to the foot, the pad to the toe; a helper under the knee
        // that the mapping leaves out follows the knee.
        let own = bones(&[("pad", None, [0.0, 0.1, 0.1], 0.0), ("hock", None, [0.0, -0.1, 0.4], 0.0), ("knee", None, [0.0, 0.1, 0.7], 0.0), ("muscle", None, [0.0, 0.1, 0.6], 0.0)]);
        let mut with_helper = source.clone();
        with_helper.bones.push(crate::skeleton::Bone { name: "muscle".to_string(), parent: Some(2), ..source.bones[2].clone() });
        let mut mesh = Mesh { positions: vec![[0.0; 3]], joints: vec![[0, 1, 2, 3, 0, 0, 0, 0]], weights: vec![[100, 55, 60, 40, 0, 0, 0, 0]], ..Mesh::default() };
        assert_eq!(reskin(&mut mesh, &own, &with_helper, &target, &mapping).unwrap(), 1);
        assert_eq!((mesh.joints[0], mesh.weights[0]), ([5, 2, 4, 0, 0, 0, 0, 0], [100, 100, 55, 0, 0, 0, 0, 0]));
    }
}
