//! Clips written as a script of key poses.
//!
//! A script names clips and, for each, key poses on frames. A key starts from the pose
//! before it (the first from the skeleton's rest, or from a frame of one of the skeleton's
//! own clips) and changes it: where the hips are and how they lean, how the spine and the
//! head bend, where each hand and foot is (the limb is bent to reach), which way a held
//! shaft points, how the fingers are, and extra turns of single bones. Between keys the
//! pose is blended on every frame, and hands and feet that both keys place are placed
//! again on each frame, so a planted hand or foot stays where it is.
//!
//! Directions: the figure faces +y, its right is +x, up is +z, in metres and degrees.
//!
//! ```text
//! folder animations/characters/<name>/authored [exact]
//!                                      (exact: the clips are named <folder>/<clip>.caf; without it
//!                                      they go in a folder named after the database under it)
//! clip <name> [fps <n>]
//! lag <frames>                         places on bones follow the body this many frames late
//! fingers alive <degrees>              keys that do not set a hand's fingers get a relaxed
//!                                      hand, every other one curled this much more
//! in place [forward]                   the clip keeps the figure where it starts; its travel
//!                                      over the ground (or only forward) is written out
//! base <own clip> [<frame>]            the pose the first key starts from
//! key <frame> [smooth|linear|accel|decel]   how the pose arrives at this key
//!   from <own clip> <frame>            start this key from an own clip's pose instead
//!   like <frame>                       the pose of an earlier key of this clip, as it is
//!   hips <x> <y> <z>                   where the hips are
//!   move <dx> <dy> <dz>                the hips moved from where they were
//!   lean [to] <forward> <right> <left turn>   the hips turned (to: from rest, not added
//!                                      to the key before)
//!   spine [to] <forward> <right> <left turn>  spread over the spine bones (to: from rest,
//!                                      on the hips)
//!   head [to] <forward> <right> <left turn>   spread over the neck bones and the head
//!   hand right|left <x> <y> <z> [on <bone>] [elbow <x> <y> <z>] [turn <forward> <right> <left turn>]
//!                                      (on: the place is from that bone, along the figure's
//!                                      directions as the bone has them, and moves with it)
//!                                      (a hand keeps its turn on the forearm: the wrist
//!                                      does not bend as the arm moves)
//!   wrist right|left <forward> <right> <left turn>  the hand's turn on the forearm, from rest
//!   foot right|left <x> <y> <z> [on <bone>] [knee <x> <y> <z>] [turn <toes down> <right> <left turn>]
//!                                      (turn: from how the hand or foot rests; without
//!                                      it the foot stays turned as it is in space)
//!   free hand|foot right|left          stop placing that hand or foot
//!   shaft right|left <x> <y> <z>       the line across the knuckles (index to little finger)
//!   point right|left <x> <y> <z>       the fingers' direction (wrist to the middle knuckles)
//!                                      (point, shaft and a hand's turn are worked out after
//!                                      the key's other lines; with both, point is exact and
//!                                      the knuckle line comes as near the shaft as it can)
//!   fingers right|left curl [to] <degrees> | relax | <own clip> <frame>
//!                                      (to: from rest; relax: a hand as it hangs)
//!   turn <bone> <forward> <right> <left turn>   any bone, by name
//!   jaw <degrees>                      the mouth opened so far from rest (0 closes it)
//!   picture                            draw this key (front and side) beside the output
//! ```

use std::collections::HashMap;

use crate::anim::{BoneKeys, Motion};
use crate::footing::{pose as play, tracks};
use crate::skeleton::{conjugate, multiply, rotate, unit, Skeleton, Transform};

type V3 = [f32; 3];
type Quat = [f32; 4];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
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
fn direction(a: V3) -> Option<V3> {
    let l = length(a);
    (l > 1e-6).then(|| scale(a, 1.0 / l))
}
fn about(axis: V3, degrees: f32) -> Quat {
    let (s, c) = (degrees.to_radians() * 0.5).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}
/// A lean forward, a lean to the figure's right and a turn to its left, as one turn.
fn leaned(v: V3) -> Quat {
    unit(multiply(about([0.0, 0.0, 1.0], v[2]), multiply(about([1.0, 0.0, 0.0], -v[0]), about([0.0, 1.0, 0.0], v[1]))))
}
/// A lean forward, a lean to the figure's right and a turn to its left, in degrees, as one
/// turn: the script's three numbers, for other tools that take them.
pub fn leaned_turn(v: [f32; 3]) -> [f32; 4] {
    leaned(v)
}
fn shortest(from: V3, to: V3) -> Quat {
    let (c, axis) = (dot(from, to), cross(from, to));
    if c < -0.999_999 {
        let other = if from[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let a = direction(cross(from, other)).unwrap_or([0.0, 0.0, 1.0]);
        return [a[0], a[1], a[2], 0.0];
    }
    unit([axis[0], axis[1], axis[2], 1.0 + c])
}
fn slerp(a: Quat, b: Quat, t: f32) -> Quat {
    let mut d: f32 = (0..4).map(|k| a[k] * b[k]).sum();
    let sign = if d < 0.0 { -1.0 } else { 1.0 };
    d = d.abs().min(1.0);
    let angle = d.acos();
    if angle < 1e-4 {
        return unit(std::array::from_fn(|k| a[k] + (sign * b[k] - a[k]) * t));
    }
    let (wa, wb) = (((1.0 - t) * angle).sin() / angle.sin(), (t * angle).sin() / angle.sin());
    unit(std::array::from_fn(|k| wa * a[k] + wb * sign * b[k]))
}
fn lerp(a: V3, b: V3, t: f32) -> V3 {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ease {
    Smooth,
    Linear,
    Accel,
    Decel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Limb {
    RightHand,
    LeftHand,
    RightFoot,
    LeftFoot,
}

impl Limb {
    fn slot(self) -> usize {
        self as usize
    }
    fn side(self) -> &'static str {
        match self {
            Limb::RightHand | Limb::RightFoot => "Right",
            _ => "Left",
        }
    }
    /// The three bones: the one swung, the one bent, and the end.
    fn bones(self) -> [String; 3] {
        let side = self.side();
        match self {
            Limb::RightHand | Limb::LeftHand => [format!("{side}Arm"), format!("{side}ForeArm"), format!("{side}Hand")],
            _ => [format!("{side}UpLeg"), format!("{side}Leg"), format!("{side}Foot")],
        }
    }
}

/// Where a hand or foot is placed and which way its middle joint leans. A foot keeps the
/// turn `end` gives it in the skeleton's space. A hand has no `end`: it keeps its turn on
/// the forearm, which blends from key to key like any bone's while the arm is bent again
/// on every frame, so the wrist does not bend as the arm swings.
#[derive(Debug, Clone, PartialEq)]
struct Goal {
    at: V3,
    hint: V3,
    end: Option<Quat>,
    /// The bone `at` is given from, along the figure's own directions as that bone has them;
    /// none when `at` is in the skeleton's space. A place on a bone moves with the body.
    on: Option<usize>,
}

/// Which way a hand is to face, worked out when its key is sealed: after every line of the
/// key and after the arm is bent, so the order of the lines does not matter.
#[derive(Debug, Clone, Default, PartialEq)]
struct Aim {
    /// A turn in the skeleton's space (a hand line's `turn`).
    turn: Option<Quat>,
    /// The fingers' direction: from the wrist to the middle of the first knuckles.
    point: Option<V3>,
    /// The line across the knuckles: from the index finger's first knuckle to the little
    /// finger's.
    shaft: Option<V3>,
}

#[derive(Debug, Clone)]
struct Pose {
    local: Vec<Transform>,
    goals: [Option<Goal>; 4],
    /// For the right and left hand.
    aims: [Aim; 2],
}

/// The turn that takes the pair of directions (a1, a2) onto (b1, b2): a1 exactly onto b1,
/// and a2 as near b2 as that allows.
fn onto(a1: V3, a2: V3, b1: V3, b2: V3) -> Option<Quat> {
    let frame = |x: V3, y: V3| -> Option<[V3; 3]> {
        let x = direction(x)?;
        let y = direction(sub(y, scale(x, dot(y, x))))?;
        Some([x, y, cross(x, y)])
    };
    let (a, b) = (frame(a1, a2)?, frame(b1, b2)?);
    // Rows of the turn's matrix: sum over k of b[k] (outer) a[k].
    let m: [[f32; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| b[k][r] * a[k][c]).sum()));
    let trace = m[0][0] + m[1][1] + m[2][2];
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s, 0.25 * s]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [0.25 * s, (m[0][1] + m[1][0]) / s, (m[0][2] + m[2][0]) / s, (m[2][1] - m[1][2]) / s]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [(m[0][1] + m[1][0]) / s, 0.25 * s, (m[1][2] + m[2][1]) / s, (m[0][2] - m[2][0]) / s]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [(m[0][2] + m[2][0]) / s, (m[1][2] + m[2][1]) / s, 0.25 * s, (m[1][0] - m[0][1]) / s]
    };
    Some(unit(q))
}

struct Rig<'a> {
    own: &'a Skeleton,
    names: HashMap<String, usize>,
    clips: &'a [Motion],
}

impl Rig<'_> {
    fn bone(&self, name: &str) -> Result<usize, String> {
        self.names.get(&name.to_ascii_lowercase()).copied().ok_or_else(|| format!("no bone named {name}"))
    }
    fn world(&self, pose: &Pose) -> Vec<Transform> {
        let mut out: Vec<Transform> = Vec::with_capacity(pose.local.len());
        for (b, local) in pose.local.iter().enumerate() {
            let at = match self.own.bones[b].parent.map(|p| p as usize).filter(|p| *p < b) {
                Some(p) => Transform { rotation: unit(multiply(out[p].rotation, local.rotation)), position: add(out[p].position, rotate(out[p].rotation, local.position)) },
                None => local.clone(),
            };
            out.push(at);
        }
        out
    }
    fn above(&self, world: &[Transform], bone: usize) -> Transform {
        match self.own.bones[bone].parent {
            Some(p) => world[p as usize].clone(),
            None => Transform { rotation: [0.0, 0.0, 0.0, 1.0], position: [0.0; 3] },
        }
    }
    /// Turn a bone to a rotation in the skeleton's space; the bones under it follow.
    fn face(&self, pose: &mut Pose, bone: usize, rotation: Quat) {
        let world = self.world(pose);
        pose.local[bone].rotation = unit(multiply(conjugate(self.above(&world, bone).rotation), rotation));
    }
    /// Turn a bone by a turn given in the skeleton's space.
    fn swing(&self, pose: &mut Pose, bone: usize, turn: Quat) {
        let world = self.world(pose);
        self.face(pose, bone, unit(multiply(turn, world[bone].rotation)));
    }
    /// Turn a bone by a lean given along the figure's own directions as the bone's parent
    /// now has them.
    fn lean(&self, pose: &mut Pose, bone: usize, v: V3) {
        let world = self.world(pose);
        let frame = match self.own.bones[bone].parent {
            Some(p) => unit(multiply(world[p as usize].rotation, conjugate(self.own.bones[p as usize].world.rotation))),
            None => [0.0, 0.0, 0.0, 1.0],
        };
        self.swing(pose, bone, unit(multiply(frame, multiply(leaned(v), conjugate(frame)))));
    }
    fn own_pose(&self, clip: &str, frame: u16) -> Result<Vec<Transform>, String> {
        let motion = self.clips.iter().find(|m| m.name.eq_ignore_ascii_case(clip)).ok_or_else(|| format!("no own clip named {clip}"))?;
        let world = play(self.own, &tracks(self.own, motion), frame as f32);
        Ok((0..world.len())
            .map(|b| match self.own.bones[b].parent {
                Some(p) => {
                    let above = &world[p as usize];
                    Transform { rotation: unit(multiply(conjugate(above.rotation), world[b].rotation)), position: rotate(conjugate(above.rotation), sub(world[b].position, above.position)) }
                }
                None => world[b].clone(),
            })
            .collect())
    }
    /// Bend a limb so its end is at `target`, the middle joint leaning toward `hint`.
    fn reach(&self, pose: &mut Pose, limb: Limb, target: V3, hint: V3) -> Result<(), String> {
        let [upper, lower, end] = limb.bones();
        let (upper, lower, end) = (self.bone(&upper)?, self.bone(&lower)?, self.bone(&end)?);
        let w = self.world(pose);
        let (s, e, h) = (w[upper].position, w[lower].position, w[end].position);
        let (l1, l2) = (length(sub(e, s)), length(sub(h, e)));
        let to = sub(target, s);
        let Some(u) = direction(to) else { return Ok(()) };
        let d = length(to).clamp((l1 - l2).abs() + 1e-4, l1 + l2 - 1e-4);
        let a = (l1 * l1 - l2 * l2 + d * d) / (2.0 * d);
        let r = (l1 * l1 - a * a).max(0.0).sqrt();
        let now = sub(e, s);
        let pole = direction(sub(hint, scale(u, dot(hint, u)))).or_else(|| direction(sub(now, scale(u, dot(now, u))))).unwrap_or([0.0, 0.0, 1.0]);
        let elbow = add(s, add(scale(u, a), scale(pole, r)));
        if let (Some(from), Some(to)) = (direction(now), direction(sub(elbow, s))) {
            self.swing(pose, upper, shortest(from, to));
        }
        let w = self.world(pose);
        let wrist = add(s, scale(u, d));
        if let (Some(from), Some(to)) = (direction(sub(w[end].position, w[lower].position)), direction(sub(wrist, w[lower].position))) {
            self.swing(pose, lower, shortest(from, to));
        }
        Ok(())
    }
    /// The turn from the figure's rest directions to how a bone has them now.
    fn frame_of(&self, world: &[Transform], bone: usize) -> Quat {
        unit(multiply(world[bone].rotation, conjugate(self.own.bones[bone].world.rotation)))
    }
    /// Where a goal's place is in the skeleton's space, with `world` the bones' places.
    fn place(&self, world: &[Transform], goal: &Goal) -> V3 {
        match goal.on {
            Some(bone) => add(world[bone].position, rotate(self.frame_of(world, bone), goal.at)),
            None => goal.at,
        }
    }
    /// A place in the skeleton's space as a goal's `at` on its bone.
    fn unplace(&self, world: &[Transform], on: Option<usize>, at: V3) -> V3 {
        match on {
            Some(bone) => rotate(conjugate(self.frame_of(world, bone)), sub(at, world[bone].position)),
            None => at,
        }
    }
    fn settle(&self, pose: &mut Pose) -> Result<(), String> {
        self.settle_on(pose, None)
    }
    /// Bend the limbs to their places. Places on bones are read from `anchors` when given
    /// (the bones of an earlier frame, for a lag), else from the pose itself.
    fn settle_on(&self, pose: &mut Pose, anchors: Option<&[Transform]>) -> Result<(), String> {
        let own_world;
        let anchors = match anchors {
            Some(a) => a,
            None => {
                own_world = self.world(pose);
                &own_world[..]
            }
        };
        let places: Vec<Option<V3>> = pose.goals.iter().map(|g| g.as_ref().map(|g| self.place(anchors, g))).collect();
        for limb in [Limb::RightHand, Limb::LeftHand, Limb::RightFoot, Limb::LeftFoot] {
            if let Some(goal) = pose.goals[limb.slot()].clone() {
                let at = places[limb.slot()].expect("a goal has a place");
                self.reach(pose, limb, at, goal.hint)?;
                if let Some(end) = goal.end {
                    let end_bone = self.bone(&limb.bones()[2])?;
                    self.face(pose, end_bone, end);
                }
            }
        }
        Ok(())
    }
    /// The finger bones of a hand: the bones under it, less weapon and helper bones.
    fn fingers(&self, limb: Limb) -> Result<Vec<usize>, String> {
        let hand = self.bone(&format!("{}Hand", limb.side()))?;
        let under = |mut b: usize| loop {
            match self.own.bones[b].parent.map(|p| p as usize) {
                Some(p) if p == hand => return true,
                Some(p) => b = p,
                None => return false,
            }
        };
        Ok((0..self.own.bones.len()).filter(|&b| under(b) && !self.own.bones[b].name.to_ascii_lowercase().contains("weapon") && !self.own.bones[b].name.contains("IK")).collect())
    }
    /// Curl each finger joint about the line its finger already curls about, by the degrees
    /// `by` gives for the joint's name.
    fn curl(&self, pose: &mut Pose, fingers: &[usize], by: &dyn Fn(&str) -> f32) {
        let own = self.own;
        let world = self.world(pose);
        let mut turns = Vec::new();
        // The rest axis each joint curls about, for a fingertip to take its joint's.
        let mut axes: HashMap<usize, V3> = HashMap::new();
        for &b in fingers {
            let child = fingers.iter().copied().find(|&c| own.bones[c].parent == Some(b as u32));
            let Some(above) = own.bones[b].parent.map(|p| p as usize) else { continue };
            // A joint on another finger joint, or a first knuckle (Index1, Thumb1) on the hand,
            // bent from the line out of the hand; not a palm bone such as InHandPinky.
            if !fingers.contains(&above) && !own.bones[b].name.ends_with('1') {
                continue;
            }
            let axis = match child {
                Some(child) => {
                    let (rest_in, rest_out) = (sub(own.bones[b].world.position, own.bones[above].world.position), sub(own.bones[child].world.position, own.bones[b].world.position));
                    direction(cross(rest_in, rest_out)).or_else(|| axes.get(&above).copied())
                }
                // A fingertip curls about the line its joint does.
                None => axes.get(&above).copied(),
            };
            let Some(axis) = axis else { continue };
            axes.insert(b, axis);
            // The line as the joint now has it.
            let axis = rotate(multiply(world[b].rotation, conjugate(own.bones[b].world.rotation)), axis);
            turns.push((b, about(axis, by(&own.bones[b].name))));
        }
        for (b, turn) in turns {
            self.swing(pose, b, turn);
        }
    }
    /// A relaxed hand: the fingers from rest, curled a little, more toward the little finger,
    /// as a hand hangs when nothing holds it; `more` is added to every joint.
    fn relax(&self, pose: &mut Pose, limb: Limb, more: f32) -> Result<(), String> {
        let fingers = self.fingers(limb)?;
        for &b in &fingers {
            pose.local[b].rotation = self.own.bones[b].local.rotation;
        }
        self.curl(pose, &fingers, &|name: &str| {
            let n = name.to_ascii_lowercase();
            more + if n.contains("thumb") { 5.0 } else if n.contains("index") { 12.0 } else if n.contains("middle") { 16.0 } else if n.contains("ring") { 20.0 } else if n.contains("pinky") { 24.0 } else { 15.0 }
        });
        Ok(())
    }
    /// Turn a hand the way an aim asks, in the pose as it now is.
    fn aim(&self, pose: &mut Pose, limb: Limb, aim: &Aim) -> Result<(), String> {
        let name = |part: &str| format!("{}{part}", limb.side());
        let hand = self.bone(&name("Hand"))?;
        if let Some(turn) = aim.turn {
            self.face(pose, hand, turn);
        }
        if aim.point.is_none() && aim.shaft.is_none() {
            return Ok(());
        }
        let world = self.world(pose);
        let (index, pinky) = (world[self.bone(&name("HandIndex1"))?].position, world[self.bone(&name("HandPinky1"))?].position);
        let lines = (direction(sub(scale(add(index, pinky), 0.5), world[hand].position)), direction(sub(pinky, index)));
        let no_line = || "the hand has no such line".to_string();
        let turn = match (aim.point, aim.shaft) {
            (Some(point), Some(shaft)) => onto(lines.0.ok_or_else(no_line)?, lines.1.ok_or_else(no_line)?, point, shaft).ok_or_else(|| "point and shaft cannot be the same line".to_string())?,
            (Some(point), None) => shortest(lines.0.ok_or_else(no_line)?, point),
            (None, Some(shaft)) => shortest(lines.1.ok_or_else(no_line)?, shaft),
            (None, None) => unreachable!("one of them is given"),
        };
        self.face(pose, hand, unit(multiply(turn, world[hand].rotation)));
        Ok(())
    }
    /// Seal a key: bend the limbs to their places, then turn each hand as its aim asks.
    /// Bring each place past its limb's reach in to the limb's length, along the line from
    /// where the limb starts in this key's pose, so the place it gets does not depend on where
    /// the body is between keys. Returns a line on each, and on each hand placed past `REACH`.
    fn within_reach(&self, pose: &mut Pose) -> Result<Vec<String>, String> {
        let world = self.world(pose);
        let mut notes = Vec::new();
        for limb in [Limb::RightHand, Limb::LeftHand, Limb::RightFoot, Limb::LeftFoot] {
            let Some(goal) = &mut pose.goals[limb.slot()] else { continue };
            let [upper, lower, end] = limb.bones();
            let (upper, lower, end) = (self.bone(&upper)?, self.bone(&lower)?, self.bone(&end)?);
            let full = length(sub(world[lower].position, world[upper].position)) + length(sub(world[end].position, world[lower].position));
            let root = world[upper].position;
            let to = sub(self.place(&world, goal), root);
            let far = length(to);
            let (what, whole) = match limb {
                Limb::RightHand => ("right hand", "arm"),
                Limb::LeftHand => ("left hand", "arm"),
                Limb::RightFoot => ("right foot", "leg"),
                Limb::LeftFoot => ("left foot", "leg"),
            };
            if full > 0.0 && far > full {
                goal.at = self.unplace(&world, goal.on, add(root, scale(to, full / far)));
                notes.push(format!("the {what} was placed at {:.0}% of the {whole}'s reach, past it; it was brought in to the {whole}'s length", far / full * 100.0));
            } else if full > 0.0 && far > REACH * full && matches!(limb, Limb::RightHand | Limb::LeftHand) {
                notes.push(format!("the {what} is placed at {:.0}% of the {whole}'s reach: the elbow is all but straight and may snap as the body moves", far / full * 100.0));
            }
        }
        Ok(notes)
    }
    fn seal(&self, pose: &mut Pose) -> Result<Vec<String>, String> {
        let notes = self.within_reach(pose)?;
        self.settle(pose)?;
        for limb in [Limb::RightHand, Limb::LeftHand] {
            let aim = std::mem::take(&mut pose.aims[limb.slot()]);
            if aim != Aim::default() {
                self.aim(pose, limb, &aim)?;
            }
        }
        Ok(notes)
    }
}

/// The share of an arm's full length past which a placed hand is warned of: the elbow is all
/// but straight there and snaps as the body moves.
pub const REACH: f32 = 0.97;

/// What a script made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Authored {
    /// The folder the clips are named under.
    pub folder: String,
    /// The clips are named `<folder>/<clip>.caf` as given (`folder <path> exact`), not in a
    /// folder named after the database under it.
    pub exact: bool,
    pub clips: Vec<Motion>,
    /// Each key of each clip as a clip of one frame, to look at.
    pub stills: Vec<Motion>,
    /// The frames of each clip's keys, in order.
    pub keys: Vec<Vec<u16>>,
    /// What the script asked that could not be done as asked: the clip's name and a line.
    pub warnings: Vec<(String, String)>,
    /// Keys to draw a picture of (`picture`): the clip's name and the key's frame.
    pub pictures: Vec<(String, u16)>,
    /// For each clip made in place (`in place`): its name and, on each frame, how far the
    /// hips had travelled over the ground from frame 0, which the clip no longer does.
    pub travel: Vec<(String, Vec<[f32; 3]>)>,
}

/// With `fingers alive`, give each hand whose fingers the key did not set the relaxed hand,
/// curled `alive` degrees more on every other key, so hands are never still.
fn liven(rig: &Rig, pose: &mut Pose, alive: Option<f32>, set: [bool; 2], index: usize) -> Result<(), String> {
    let Some(more) = alive else { return Ok(()) };
    for limb in [Limb::RightHand, Limb::LeftHand] {
        if !set[limb.slot()] && rig.fingers(limb).is_ok_and(|f| !f.is_empty()) {
            rig.relax(pose, limb, if index % 2 == 1 { more } else { 0.0 })?;
        }
    }
    Ok(())
}

/// Make the clips a script describes, on `own`. `skip` are bones not to key (bones keyed
/// by rule afterwards). `own_clips` are the skeleton's own clips, for poses the script borrows.
pub fn author(own: &Skeleton, own_clips: &[Motion], skip: &[bool], script: &str) -> Result<Authored, String> {
    let rig = Rig { own, names: own.bones.iter().enumerate().map(|(n, b)| (b.name.to_ascii_lowercase(), n)).collect(), clips: own_clips };
    let rest = Pose { local: own.bones.iter().map(|b| b.local.clone()).collect(), goals: [None, None, None, None], aims: Default::default() };
    let mut out = Authored { folder: "animations/authored".to_string(), ..Authored::default() };
    // The clip being read: its name, frames a second, and keys in order.
    let mut clip: Option<(String, f32, Vec<(u16, Ease, Pose)>)> = None;
    let mut start = rest.clone();
    let mut current: Option<Pose> = None;

    // Frames the places on bones follow the body by, in the clip being read (lag).
    let mut lag: u16 = 0;
    // Whether the clip being read is made in place, and then whether only its forward travel
    // is taken out (in place [forward]).
    let mut in_place: Option<bool> = None;
    // fingers alive <degrees> in the clip being read, and whether the open key set each hand's
    // fingers.
    let mut alive: Option<f32> = None;
    let mut fingers_set = [false; 2];
    let finish = |clip: Option<(String, f32, Vec<(u16, Ease, Pose)>)>, lag: u16, in_place: Option<bool>, out: &mut Authored| -> Result<(), String> {
        let Some((name, fps, keys)) = clip else { return Ok(()) };
        if keys.is_empty() {
            return Err(format!("clip {name} has no keys"));
        }
        let last = keys.last().expect("not empty").0;
        let mut frames: Vec<Pose> = Vec::with_capacity(last as usize + 1);
        // The bones of each frame made, for places on bones that lag behind the body, and of
        // each key, to blend a place on a bone with one in space.
        let mut worlds: Vec<Vec<Transform>> = Vec::with_capacity(last as usize + 1);
        let key_worlds: Vec<Vec<Transform>> = keys.iter().map(|k| rig.world(&k.2)).collect();
        for f in 0..=last {
            let after = keys.iter().position(|k| k.0 >= f).unwrap_or(keys.len() - 1);
            let (a, b) = (&keys[after.saturating_sub(1)], &keys[after]);
            if f <= keys[0].0 || a.0 == b.0 {
                worlds.push(rig.world(&b.2));
                frames.push(b.2.clone());
                continue;
            }
            let (wa, wb) = (&key_worlds[after.saturating_sub(1)], &key_worlds[after]);
            let t = (f - a.0) as f32 / (b.0 - a.0) as f32;
            let t = match b.1 {
                Ease::Smooth => t * t * (3.0 - 2.0 * t),
                Ease::Linear => t,
                Ease::Accel => t * t,
                Ease::Decel => 1.0 - (1.0 - t) * (1.0 - t),
            };
            let mut pose = Pose {
                local: a.2.local.iter().zip(&b.2.local).map(|(x, y)| Transform { rotation: slerp(x.rotation, y.rotation, t), position: lerp(x.position, y.position, t) }).collect(),
                goals: std::array::from_fn(|n| match (&a.2.goals[n], &b.2.goals[n]) {
                    (Some(x), Some(y)) => Some(Goal {
                        // On the same bone, the place blends on it; else in space.
                        at: if x.on == y.on { lerp(x.at, y.at, t) } else { lerp(rig.place(wa, x), rig.place(wb, y), t) },
                        hint: lerp(x.hint, y.hint, t),
                        end: match (x.end, y.end) {
                            (Some(p), Some(q)) => Some(slerp(p, q, t)),
                            _ => None,
                        },
                        on: if x.on == y.on { x.on } else { None },
                    }),
                    _ => None,
                }),
                aims: Default::default(),
            };
            // A lag reads the places on bones from the body as it was that many frames before.
            let anchors = (lag > 0).then(|| {
                let earlier = (f as usize).saturating_sub(lag as usize);
                if earlier < worlds.len() { worlds[earlier].clone() } else { rig.world(&pose) }
            });
            rig.settle_on(&mut pose, anchors.as_deref())?;
            worlds.push(rig.world(&pose));
            frames.push(pose);
        }
        // In place: the hips' travel over the ground from frame 0 is taken out of every
        // frame and kept, for whatever moves the figure in the scene to carry it.
        if let (Some(forward_only), Ok(hips)) = (in_place, rig.bone("Hips")) {
            let parent = own.bones[hips].parent.map(|p| p as usize);
            let start = worlds.first().map(|w| w[hips].position).unwrap_or([0.0; 3]);
            let mut travel = Vec::with_capacity(frames.len());
            for (pose, world) in frames.iter_mut().zip(&worlds) {
                let d = sub(world[hips].position, start);
                let moved = if forward_only { [0.0, d[1], 0.0] } else { [d[0], d[1], 0.0] };
                let turn = parent.map_or([0.0, 0.0, 0.0, 1.0], |p| world[p].rotation);
                pose.local[hips].position = sub(pose.local[hips].position, rotate(conjugate(turn), moved));
                travel.push(moved);
            }
            out.travel.push((name.clone(), travel));
        }
        let motion = |name: String, frames: &[&Pose]| {
            let mut bones = Vec::new();
            for b in (0..own.bones.len()).filter(|&b| !skip[b] && own.bones[b].parent.is_some()) {
                let turned = frames.iter().any(|p| (0..4).map(|k| p.local[b].rotation[k] * own.bones[b].local.rotation[k]).sum::<f32>().abs() < 0.999_999);
                let moved = frames.iter().any(|p| length(sub(p.local[b].position, own.bones[b].local.position)) > 1e-5);
                if turned || moved {
                    bones.push(BoneKeys {
                        bone: own.bones[b].controller_id,
                        rotations: frames.iter().enumerate().map(|(f, p)| (f as u16, p.local[b].rotation)).collect(),
                        positions: if moved { frames.iter().enumerate().map(|(f, p)| (f as u16, p.local[b].position)).collect() } else { Vec::new() },
                    });
                }
            }
            Motion { name, fps, bones }
        };
        for (f, _, pose) in &keys {
            out.stills.push(motion(format!("{name}_key{f:03}"), &[pose]));
        }
        out.clips.push(motion(name, &frames.iter().collect::<Vec<_>>()));
        out.keys.push(keys.iter().map(|k| k.0).collect());
        Ok(())
    };

    for (number, line) in script.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let fail = |m: String| format!("line {}: {m}", number + 1);
        let numbers = |from: usize, count: usize| -> Result<Vec<f32>, String> {
            (from..from + count).map(|n| words.get(n).and_then(|w| w.parse::<f32>().ok()).ok_or_else(|| format!("line {}: expected {count} numbers after {}", number + 1, words[from - 1]))).collect()
        };
        let three = |from: usize| numbers(from, 3).map(|v| [v[0], v[1], v[2]]);
        let side = |n: usize, hand: bool| match (words.get(n).copied(), hand) {
            (Some("right"), true) => Ok(Limb::RightHand),
            (Some("left"), true) => Ok(Limb::LeftHand),
            (Some("right"), false) => Ok(Limb::RightFoot),
            (Some("left"), false) => Ok(Limb::LeftFoot),
            _ => Err(format!("line {}: expected right or left", number + 1)),
        };
        match words[0] {
            "folder" => {
                out.folder = words.get(1).ok_or_else(|| fail("folder needs a path".to_string()))?.to_string();
                out.exact = match words.get(2).copied() {
                    None => false,
                    Some("exact") => true,
                    Some(other) => return Err(fail(format!("unknown word {other}"))),
                };
            }
            "clip" => {
                // The open key's lines belong to the clip before; without this its last key
                // kept the pose of the key before it.
                if let (Some(mut pose), Some((name, _, keys))) = (current.take(), &mut clip) {
                    liven(&rig, &mut pose, alive, fingers_set, keys.len() - 1).map_err(fail)?;
                    let notes = rig.seal(&mut pose).map_err(fail)?;
                    let (frame, ease, _) = keys.pop().expect("a key is open");
                    out.warnings.extend(notes.into_iter().map(|n| (name.clone(), format!("key {frame}: {n}"))));
                    keys.push((frame, ease, pose));
                }
                finish(clip.take(), lag, in_place, &mut out)?;
                lag = 0;
                in_place = None;
                alive = None;
                let fps = match words.get(2) {
                    Some(&"fps") => numbers(3, 1)?[0],
                    _ => 30.0,
                };
                clip = Some((words.get(1).ok_or_else(|| fail("clip needs a name".to_string()))?.to_string(), fps, Vec::new()));
                start = rest.clone();
                current = None;
            }
            "in" => {
                // in place [forward]: the clip keeps the figure where it starts; its travel
                // over the ground (or only forward) is written out beside it.
                if clip.is_none() {
                    return Err(fail("in place before clip".to_string()));
                }
                in_place = match (words.get(1).copied(), words.get(2).copied()) {
                    (Some("place"), None) => Some(false),
                    (Some("place"), Some("forward")) => Some(true),
                    _ => return Err(fail("expected in place or in place forward".to_string())),
                };
            }
            "fingers" if words.get(1) == Some(&"alive") => {
                // Hands never still: each key that does not set a hand's fingers gets the
                // relaxed hand, every other key curled this many degrees more.
                if clip.is_none() {
                    return Err(fail("fingers alive before clip".to_string()));
                }
                alive = Some(numbers(2, 1)?[0]);
            }
            "lag" => {
                // Places on bones (hand ... on <bone>) follow the body this many frames late.
                if clip.is_none() {
                    return Err(fail("lag before clip".to_string()));
                }
                lag = words.get(1).and_then(|w| w.parse().ok()).ok_or_else(|| fail("lag needs a whole number of frames".to_string()))?;
            }
            "base" => {
                let frame = words.get(2).and_then(|w| w.parse().ok()).unwrap_or(0);
                start = Pose { local: rig.own_pose(words.get(1).ok_or_else(|| fail("base needs a clip".to_string()))?, frame).map_err(fail)?, goals: [None, None, None, None], aims: Default::default() };
            }
            "key" => {
                let Some((name, _, keys)) = &mut clip else { return Err(fail("key before clip".to_string())) };
                if let Some(mut pose) = current.take() {
                    liven(&rig, &mut pose, alive, fingers_set, keys.len() - 1).map_err(fail)?;
                    let notes = rig.seal(&mut pose).map_err(fail)?;
                    let (frame, ease, _) = keys.pop().expect("a key is open");
                    out.warnings.extend(notes.into_iter().map(|n| (name.clone(), format!("key {frame}: {n}"))));
                    keys.push((frame, ease, pose));
                }
                let frame: u16 = words.get(1).and_then(|w| w.parse().ok()).ok_or_else(|| fail("key needs a frame".to_string()))?;
                fingers_set = [false; 2];
                if keys.last().is_some_and(|k| k.0 >= frame) {
                    return Err(fail("keys must be in frame order".to_string()));
                }
                let ease = match words.get(2).copied() {
                    None | Some("smooth") => Ease::Smooth,
                    Some("linear") => Ease::Linear,
                    Some("accel") => Ease::Accel,
                    Some("decel") => Ease::Decel,
                    Some(other) => return Err(fail(format!("unknown way to arrive: {other}"))),
                };
                let pose = keys.last().map_or_else(|| start.clone(), |k| k.2.clone());
                keys.push((frame, ease, pose.clone()));
                current = Some(pose);
            }
            _ => {
                let Some(pose) = &mut current else { return Err(fail(format!("{} before a key", words[0]))) };
                let hips = rig.bone("Hips").map_err(fail)?;
                match words[0] {
                    "from" => {
                        let frame = words.get(2).and_then(|w| w.parse().ok()).unwrap_or(0);
                        pose.local = rig.own_pose(words.get(1).ok_or_else(|| fail("from needs a clip".to_string()))?, frame).map_err(fail)?;
                        pose.goals = [None, None, None, None];
                        pose.aims = Default::default();
                    }
                    "like" => {
                        let frame: u16 = words.get(1).and_then(|w| w.parse().ok()).ok_or_else(|| fail("like needs a frame".to_string()))?;
                        let earlier = clip.as_ref().and_then(|c| c.2.iter().find(|k| k.0 == frame)).ok_or_else(|| fail(format!("no earlier key on frame {frame}")))?;
                        *pose = earlier.2.clone();
                    }
                    "hips" | "move" => {
                        let v = three(1)?;
                        let world = rig.world(pose);
                        let above = rig.above(&world, hips);
                        let at = if words[0] == "hips" { v } else { add(world[hips].position, v) };
                        pose.local[hips].position = rotate(conjugate(above.rotation), sub(at, above.position));
                    }
                    // With "to", the turn is set from rest, not added to the key before.
                    "lean" => {
                        let absolute = words.get(1) == Some(&"to");
                        if absolute {
                            pose.local[hips].rotation = own.bones[hips].local.rotation;
                        }
                        rig.lean(pose, hips, three(if absolute { 2 } else { 1 })?);
                    }
                    "spine" | "head" => {
                        let chain: &[&str] = if words[0] == "spine" { &["Spine", "Spine1", "Spine2", "Spine3"] } else { &["Neck", "Neck1", "Head"] };
                        let absolute = words.get(1) == Some(&"to");
                        let part = scale(three(if absolute { 2 } else { 1 })?, 1.0 / chain.len() as f32);
                        let bones: Vec<usize> = chain.iter().map(|name| rig.bone(name)).collect::<Result<_, _>>().map_err(fail)?;
                        if absolute {
                            for &b in &bones {
                                pose.local[b].rotation = own.bones[b].local.rotation;
                            }
                        }
                        for &b in &bones {
                            rig.lean(pose, b, part);
                        }
                    }
                    "turn" => rig.lean(pose, rig.bone(words.get(1).ok_or_else(|| fail("turn needs a bone".to_string()))?).map_err(fail)?, three(2)?),
                    "picture" => {
                        let Some((name, _, keys)) = &clip else { return Err(fail("picture before clip".to_string())) };
                        out.pictures.push((name.clone(), keys.last().map_or(0, |k| k.0)));
                    }
                    "jaw" => {
                        // Open by so many degrees from rest: a turn about the hinge, the x axis
                        // of the bone the jaw hangs from (the Face bone of a head skeleton,
                        // whose jaw corners lie along it). Positive opens.
                        let jaw = rig.bone("Jaw").map_err(|e| fail(format!("{e}; name the head's skeleton with --attached")))?;
                        let degrees = numbers(1, 1)?[0];
                        pose.local[jaw].rotation = unit(multiply(about([1.0, 0.0, 0.0], degrees), own.bones[jaw].local.rotation));
                    }
                    "hand" | "foot" => {
                        let limb = side(1, words[0] == "hand")?;
                        let at = three(2)?;
                        let end = rig.bone(&limb.bones()[2]).map_err(fail)?;
                        let hand = words[0] == "hand";
                        let mut hint = pose.goals[limb.slot()].as_ref().map_or(if hand { [if limb == Limb::RightHand { 0.5 } else { -0.5 }, -1.0, -0.5] } else { [0.0, 1.0, 0.0] }, |g| g.hint);
                        let mut turned = None;
                        let mut on = None;
                        let mut n = 5;
                        while let Some(word) = words.get(n) {
                            n += match *word {
                                "elbow" | "knee" => {
                                    hint = three(n + 1)?;
                                    4
                                }
                                "turn" => {
                                    turned = Some(unit(multiply(leaned(three(n + 1)?), own.bones[end].world.rotation)));
                                    4
                                }
                                "on" => {
                                    let bone = rig.bone(words.get(n + 1).ok_or_else(|| fail("on needs a bone".to_string()))?).map_err(fail)?;
                                    if limb.bones().iter().any(|b| rig.bone(b).ok() == Some(bone)) {
                                        return Err(fail("a place cannot be on a bone of its own limb".to_string()));
                                    }
                                    on = Some(bone);
                                    2
                                }
                                other => return Err(fail(format!("unknown word {other}"))),
                            };
                        }
                        if hand {
                            // A hand keeps its turn on the forearm unless told otherwise.
                            pose.goals[limb.slot()] = Some(Goal { at, hint, end: None, on });
                            if turned.is_some() {
                                pose.aims[limb.slot()].turn = turned;
                            }
                        } else {
                            // A foot keeps the turn it has in space unless told otherwise.
                            let before = rig.world(pose)[end].rotation;
                            pose.goals[limb.slot()] = Some(Goal { at, hint, end: Some(turned.unwrap_or(before)), on });
                        }
                        rig.settle(pose).map_err(fail)?;
                        let aim = pose.aims[limb.slot().min(1)].clone();
                        if hand && aim != Aim::default() {
                            rig.aim(pose, limb, &aim).map_err(fail)?;
                        }
                    }
                    "free" => {
                        let limb = side(2, words.get(1) == Some(&"hand"))?;
                        pose.goals[limb.slot()] = None;
                        if limb.slot() < 2 {
                            pose.aims[limb.slot()] = Aim::default();
                        }
                    }
                    "wrist" => {
                        // The hand's turn on the forearm, from rest: a lean forward, a lean to
                        // the figure's right and a turn to its left, along the figure's own
                        // directions as the forearm now has them. Exact, whatever else the key
                        // does, since it is kept relative to the forearm.
                        let limb = side(1, true)?;
                        let hand = rig.bone(&format!("{}Hand", limb.side())).map_err(fail)?;
                        pose.local[hand].rotation = own.bones[hand].local.rotation;
                        rig.lean(pose, hand, three(2)?);
                        pose.aims[limb.slot()] = Aim::default();
                    }
                    "shaft" | "point" => {
                        // Kept as an aim and worked out again when the key is sealed, after its
                        // other lines; with both, the fingers point exactly and the knuckle
                        // line is turned as near the shaft as that allows.
                        let limb = side(1, true)?;
                        let Some(want) = direction(three(2)?) else { return Err(fail("a direction cannot be zero".to_string())) };
                        if words[0] == "shaft" {
                            pose.aims[limb.slot()].shaft = Some(want);
                        } else {
                            pose.aims[limb.slot()].point = Some(want);
                        }
                        let aim = pose.aims[limb.slot()].clone();
                        rig.aim(pose, limb, &aim).map_err(fail)?;
                    }
                    "fingers" => {
                        let limb = side(1, true)?;
                        let fingers = rig.fingers(limb).map_err(fail)?;
                        fingers_set[limb.slot()] = true;
                        if words.get(2) == Some(&"relax") {
                            rig.relax(pose, limb, 0.0).map_err(fail)?;
                        } else if words.get(2) == Some(&"curl") {
                            // curl <degrees> adds to the fingers as they are; curl to <degrees>
                            // sets them from rest.
                            let absolute = words.get(3) == Some(&"to");
                            let degrees = numbers(if absolute { 4 } else { 3 }, 1)?[0];
                            if absolute {
                                for &b in &fingers {
                                    pose.local[b].rotation = own.bones[b].local.rotation;
                                }
                            }
                            rig.curl(pose, &fingers, &|_| degrees);
                        } else {
                            let frame = words.get(3).and_then(|w| w.parse().ok()).unwrap_or(0);
                            let theirs = rig.own_pose(words.get(2).ok_or_else(|| fail("fingers needs curl or a clip".to_string()))?, frame).map_err(fail)?;
                            for &b in &fingers {
                                pose.local[b] = theirs[b].clone();
                            }
                        }
                    }
                    other => return Err(fail(format!("unknown word {other}"))),
                }
            }
        }
    }
    if let (Some(mut pose), Some((name, _, keys))) = (current.take(), &mut clip) {
        liven(&rig, &mut pose, alive, fingers_set, keys.len() - 1)?;
        let notes = rig.seal(&mut pose)?;
        let (frame, ease, _) = keys.pop().expect("a key is open");
        out.warnings.extend(notes.into_iter().map(|n| (name.clone(), format!("key {frame}: {n}"))));
        keys.push((frame, ease, pose));
    }
    finish(clip.take(), lag, in_place, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn figure() -> Skeleton {
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let bones: Vec<(String, Option<u32>, Transform)> = [
            ("World", None, [0.0, 0.0, 0.0]),
            ("Hips", Some(0), [0.0, 0.0, 1.0]),
            ("Spine", Some(1), [0.0, 0.0, 1.1]),
            ("Spine1", Some(2), [0.0, 0.0, 1.2]),
            ("Spine2", Some(3), [0.0, 0.0, 1.3]),
            ("Spine3", Some(4), [0.0, 0.0, 1.4]),
            ("RightArm", Some(5), [0.2, 0.0, 1.4]),
            ("RightForeArm", Some(6), [0.5, 0.0, 1.4]),
            ("RightHand", Some(7), [0.8, 0.0, 1.4]),
            ("RightHandIndex1", Some(8), [0.9, 0.03, 1.4]),
            ("RightHandPinky1", Some(8), [0.9, -0.03, 1.4]),
            ("RightUpLeg", Some(1), [0.1, 0.0, 0.95]),
            ("RightLeg", Some(11), [0.1, 0.02, 0.5]),
            ("RightFoot", Some(12), [0.1, 0.0, 0.05]),
        ]
        .iter()
        .map(|(name, parent, p)| (name.to_string(), *parent, at(*p)))
        .collect();
        Skeleton::from_world(&bones).unwrap()
    }

    fn played(own: &Skeleton, motion: &Motion, frame: f32) -> Vec<Transform> {
        play(own, &tracks(own, motion), frame)
    }

    #[test]
    fn a_hand_and_a_foot_reach_where_the_script_puts_them_and_stay_there() {
        let own = figure();
        let script = "folder animations/test\nclip reach\nkey 0\n hand right 0.3 0.4 1.2\n foot right 0.1 0.0 0.05\nkey 10\n move 0 0 -0.2\n lean 20 0 0\n shaft right 0 0 1\n";
        let made = author(&own, &[], &vec![false; own.bones.len()], script).unwrap();
        assert_eq!((made.folder.as_str(), made.clips.len(), made.stills.len()), ("animations/test", 1, 2));
        let (hand, foot, hips) = (8, 13, 1);
        for frame in [0.0, 3.0, 7.0, 10.0] {
            let world = played(&own, &made.clips[0], frame);
            assert!(length(sub(world[hand].position, [0.3, 0.4, 1.2])) < 2e-3, "hand at {:?} on frame {frame}", world[hand].position);
            assert!(length(sub(world[foot].position, [0.1, 0.0, 0.05])) < 2e-3, "foot at {:?} on frame {frame}", world[foot].position);
        }
        let end = played(&own, &made.clips[0], 10.0);
        assert!((end[hips].position[2] - 0.8).abs() < 1e-4);
        // The knee went forward as the hips sank, and the knuckle line stands upright.
        assert!(end[12].position[1] > 0.1, "{:?}", end[12].position);
        let knuckles = direction(sub(end[10].position, end[9].position)).unwrap();
        assert!(knuckles[2] > 0.999, "{knuckles:?}");
    }

    #[test]
    fn the_last_key_is_reached_on_the_last_frame() {
        let own = figure();
        // A clip followed by another, as the VM's kneel clip was: its last key's lines were lost.
        let script = "clip loop\nkey 0\nkey 113\n move 0 0.3 -0.2\n lean 30 0 0\nkey 136\n like 0\nclip next\nkey 0\n";
        let made = author(&own, &[], &vec![false; own.bones.len()], script).unwrap();
        let (start, end) = (played(&own, &made.clips[0], 0.0), played(&own, &made.clips[0], 136.0));
        for (a, b) in start.iter().zip(&end) {
            assert!(length(sub(a.position, b.position)) < 1e-4, "{:?} against {:?}", a.position, b.position);
        }
        // And through a database written and read back, as the game and export-glb read it.
        let (data, index) = crate::anim::database(&made.clips, "animations/test").unwrap();
        assert_eq!(index.clips[0].end_frame, 136);
        let back = crate::anim::ClipData::parse(&data.write().unwrap()).unwrap().keys(0).unwrap();
        let back = Motion { name: "loop".into(), fps: 30.0, bones: back };
        let end = played(&own, &back, 136.0);
        for (a, b) in start.iter().zip(&end) {
            assert!(length(sub(a.position, b.position)) < 1e-3, "{:?} against {:?}", a.position, b.position);
        }
    }

    #[test]
    fn the_folder_can_be_taken_as_given() {
        let own = figure();
        let skip = vec![false; own.bones.len()];
        let made = author(&own, &[], &skip, "folder animations/characters/x exact
clip a
key 0
").unwrap();
        assert_eq!((made.folder.as_str(), made.exact), ("animations/characters/x", true));
        assert!(!author(&own, &[], &skip, "folder animations/x
clip a
key 0
").unwrap().exact);
        assert_eq!(author(&own, &[], &skip, "folder animations/x deep
").unwrap_err(), "line 1: unknown word deep");
    }

    #[test]
    fn the_jaw_of_an_attached_head_opens() {
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let head: Vec<(String, Option<u32>, Transform)> = [("World", None, [0.0, 0.0, 0.0]), ("Spine3", Some(0), [0.0, 0.0, 1.4]), ("Face", Some(1), [0.0, 0.05, 1.6]), ("Jaw", Some(2), [0.0, 0.08, 1.58])]
            .iter()
            .map(|(n, p, w)| (n.to_string(), *p, at(*w)))
            .collect();
        let head = Skeleton::from_world(&head).unwrap();
        let (own, added) = figure().with_attached(&head);
        assert_eq!(added.len(), 2);
        let jaw = own.bones.iter().position(|b| b.name == "Jaw").unwrap();
        assert_eq!(own.bones[jaw].world.position, [0.0, 0.08, 1.58]);
        assert_eq!(own.bones[jaw].controller_id, head.bones[3].controller_id);
        let made = author(&own, &[], &vec![false; own.bones.len()], "clip roar
key 0
key 10
 jaw 20
key 20
 jaw 0
").unwrap();
        let keys = made.clips[0].bones.iter().find(|b| b.bone == own.bones[jaw].controller_id).unwrap();
        let open = keys.rotations.iter().find(|k| k.0 == 10).unwrap().1;
        let want = about([1.0, 0.0, 0.0], 20.0);
        assert!((0..4).all(|k| (open[k] - want[k]).abs() < 1e-5), "{open:?}");
        assert_eq!(keys.rotations.last().unwrap().1, [0.0, 0.0, 0.0, 1.0]);
        // Without the head the word says what is missing.
        let lacking = author(&figure(), &[], &vec![false; 14], "clip a
key 0
 jaw 10
").unwrap_err();
        assert!(lacking.contains("--attached"), "{lacking}");
    }

    /// The hand's turn on the forearm, on a frame of a clip.
    fn wrist(own: &Skeleton, motion: &Motion, frame: f32) -> Quat {
        let world = played(own, motion, frame);
        unit(multiply(conjugate(world[7].rotation), world[8].rotation))
    }

    fn angle(a: Quat, b: Quat) -> f32 {
        let d: f32 = (0..4).map(|k| a[k] * b[k]).sum();
        2.0 * d.abs().min(1.0).acos().to_degrees()
    }

    #[test]
    fn a_placed_hand_keeps_its_turn_on_the_forearm_as_the_trunk_moves() {
        let own = figure();
        let script = "clip a\nkey 0\n hand right 0.4 0.3 1.1\nkey 10\n lean 30 0 20\n move 0 0 -0.1\n";
        let made = author(&own, &[], &vec![false; own.bones.len()], script).unwrap();
        let rest = wrist(&own, &made.clips[0], 0.0);
        for frame in 0..=10 {
            let world = played(&own, &made.clips[0], frame as f32);
            assert!(length(sub(world[8].position, [0.4, 0.3, 1.1])) < 2e-3, "hand at {:?} on frame {frame}", world[8].position);
            assert!(angle(wrist(&own, &made.clips[0], frame as f32), rest) < 0.1, "the wrist bent on frame {frame}");
        }
    }

    #[test]
    fn point_and_shaft_are_exact_in_any_order() {
        let own = figure();
        let skip = vec![false; own.bones.len()];
        let (point, shaft) = ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        let mut hands = Vec::new();
        for lines in [" point right 0 1 0\n shaft right 0 0 1\n hand right 0.4 0.3 1.1\n", " hand right 0.4 0.3 1.1\n shaft right 0 0 1\n point right 0 1 0\n"] {
            let made = author(&own, &[], &skip, &format!("clip a\nkey 0\n{lines} lean 10 0 0\n")).unwrap();
            let world = played(&own, &made.clips[0], 0.0);
            let fingers = direction(sub(scale(add(world[9].position, world[10].position), 0.5), world[8].position)).unwrap();
            let knuckles = direction(sub(world[10].position, world[9].position)).unwrap();
            assert!(dot(fingers, point) > 0.9999, "{fingers:?}");
            assert!(dot(knuckles, shaft) > 0.9999, "{knuckles:?}");
            hands.push(world[8].rotation);
        }
        assert!(angle(hands[0], hands[1]) < 0.05);
        // A wrist word turns the hand on the forearm by exactly what it says.
        let made = author(&own, &[], &skip, "clip a\nkey 0\n hand right 0.4 0.3 1.1\n wrist right 0 0 40\n").unwrap();
        assert!((angle(wrist(&own, &made.clips[0], 0.0), [0.0, 0.0, 0.0, 1.0]) - 40.0).abs() < 0.05);
    }

    #[test]
    fn the_wrist_turns_evenly_between_keys() {
        let own = figure();
        let script = "clip a\nkey 0\n hand right 0.6 0.2 1.3\nkey 10 linear\n hand right 0.2 0.5 0.9\n lean 20 0 30\n point right 0 0 -1\n";
        let made = author(&own, &[], &vec![false; own.bones.len()], script).unwrap();
        let turns: Vec<Quat> = (0..=10).map(|f| wrist(&own, &made.clips[0], f as f32)).collect();
        let whole = angle(turns[0], turns[10]);
        assert!(whole > 5.0, "the point word turned the hand {whole} degrees");
        for f in 0..10 {
            let step = angle(turns[f], turns[f + 1]);
            assert!(step < whole / 10.0 * 1.05 + 0.01, "a {step} degree step from frame {f} of {whole}");
        }
    }

    #[test]
    fn a_place_past_reach_is_brought_in_at_its_key_and_named() {
        let own = figure();
        let skip = vec![false; own.bones.len()];
        // The arm is 0.6 m from the shoulder at [0.2, 0, 1.4]; the hand is asked for 2 m ahead.
        let made = author(&own, &[], &skip, "clip a\nkey 0\n hand right 0.2 2.0 1.4\nkey 10\n move 0 0.3 0\n").unwrap();
        assert_eq!(made.warnings, [("a".to_string(), "key 0: the right hand was placed at 333% of the arm's reach, past it; it was brought in to the arm's length".to_string())]);
        // Brought in where the key put the shoulder, the place stays put as the body moves on,
        // in place of following the body toward the far place.
        for frame in [0.0, 5.0, 10.0] {
            let hand = played(&own, &made.clips[0], frame)[8].position;
            assert!(length(sub(hand, [0.2, 0.6, 1.4])) < 2e-3, "hand at {hand:?} on frame {frame}");
        }
        // A hand nearly as far as the arm reaches is warned of, and placed as asked.
        let near = author(&own, &[], &skip, "clip a\nkey 0\n hand right 0.2 0.588 1.4\n").unwrap();
        assert_eq!(near.warnings[0].1, "key 0: the right hand is placed at 98% of the arm's reach: the elbow is all but straight and may snap as the body moves");
        assert!(length(sub(played(&own, &near.clips[0], 0.0)[8].position, [0.2, 0.588, 1.4])) < 2e-3);
    }

    #[test]
    fn a_hand_placed_on_the_chest_moves_with_it_and_can_lag() {
        let own = figure();
        let skip = vec![false; own.bones.len()];
        let spine = 5;
        // 0.3 m to the right of and 0.3 m in front of the chest, which then leans 30 forward.
        let made = author(&own, &[], &skip, "clip a\nkey 0\n hand right 0.3 0.3 0 on Spine3\nkey 10\n lean 30 0 0\n").unwrap();
        for frame in [0.0, 5.0, 10.0] {
            let world = played(&own, &made.clips[0], frame);
            let frame_turn = unit(multiply(world[spine].rotation, conjugate(own.bones[spine].world.rotation)));
            let want = add(world[spine].position, rotate(frame_turn, [0.3, 0.3, 0.0]));
            assert!(length(sub(world[8].position, want)) < 2e-3, "hand at {:?}, chest place {want:?} on frame {frame}", world[8].position);
        }
        // With a lag of 3 the hand is where the chest place was 3 frames before.
        let lagged = author(&own, &[], &skip, "clip a\nlag 3\nkey 0\n hand right 0.3 0.3 0 on Spine3\nkey 10 linear\n move 0 0.3 0\n").unwrap();
        let (then, now) = (played(&own, &lagged.clips[0], 3.0), played(&own, &lagged.clips[0], 6.0));
        let want = add(then[spine].position, [0.3, 0.3, 0.0]);
        assert!(length(sub(now[8].position, want)) < 2e-3, "hand at {:?}, want {want:?}", now[8].position);
        assert!((now[spine].position[1] - then[spine].position[1] - 0.09).abs() < 1e-3);
        // A picture word marks its key.
        let shown = author(&own, &[], &skip, "clip a\nkey 0\nkey 12\n picture\n move 0 0 -0.1\n").unwrap();
        assert_eq!(shown.pictures, [("a".to_string(), 12)]);
        // A place on a bone of its own arm is refused.
        assert!(author(&own, &[], &skip, "clip a\nkey 0\n hand right 0 0 0 on RightForeArm\n").unwrap_err().contains("its own limb"));
    }

    #[test]
    fn a_trunk_turned_to_a_value_does_not_add_to_the_key_before() {
        let own = figure();
        let skip = vec![false; own.bones.len()];
        let made = author(&own, &[], &skip, "clip a\nkey 0\n lean 30 0 0\n spine 0 0 40\nkey 10\n lean 10 0 0\nkey 20\n lean to 10 0 0\n spine to 0 0 20\n").unwrap();
        let turned = |frame: f32, bone: usize| {
            let world = played(&own, &made.clips[0], frame);
            crate::examine::leaning(unit(multiply(world[bone].rotation, conjugate(own.bones[bone].world.rotation))))
        };
        // Added: 30 then 40 forward; set: 10 forward, and the chest 20 to the left on the hips.
        assert!((turned(10.0, 1)[0] - 40.0).abs() < 0.05, "{:?}", turned(10.0, 1));
        let (hips, chest) = (turned(20.0, 1), turned(20.0, 5));
        assert!((hips[0] - 10.0).abs() < 0.05 && hips[2].abs() < 0.05, "{hips:?}");
        let on_hips = {
            let world = played(&own, &made.clips[0], 20.0);
            crate::examine::leaning(unit(multiply(conjugate(world[1].rotation), world[5].rotation)))
        };
        assert!((on_hips[2] - 20.0).abs() < 0.05 && on_hips[0].abs() < 0.05, "{on_hips:?} (chest {chest:?})");
    }

    #[test]
    fn a_clip_made_in_place_keeps_its_travel_apart() {
        let own = figure();
        let skip = vec![false; own.bones.len()];
        let made = author(&own, &[], &skip, "clip walk\nin place\nkey 0\n foot right 0.1 0 0.05\nkey 10 linear\n move 0.1 0.2 -0.1\nclip step\nin place forward\nkey 0\nkey 10 linear\n move 0.2 0.5 0\n").unwrap();
        // Over the ground the hips stay where they start; they still sink.
        let end = played(&own, &made.clips[0], 10.0);
        assert!(length(sub(end[1].position, [0.0, 0.0, 0.9])) < 1e-4, "{:?}", end[1].position);
        assert_eq!(made.travel[0].0, "walk");
        let t = made.travel[0].1[10];
        assert!(length(sub(t, [0.1, 0.2, 0.0])) < 1e-4 && length(sub(made.travel[0].1[5], [0.05, 0.1, 0.0])) < 1e-4, "{t:?}");
        // The planted foot, held in space, slides back by the travel in the clip: the scene
        // moving the figure puts it back where it was.
        assert!(length(sub(end[13].position, [0.0, -0.2, 0.05])) < 2e-3, "{:?}", end[13].position);
        // Forward only: the hips keep their sideways move.
        let step = played(&own, &made.clips[1], 10.0);
        assert!(length(sub(step[1].position, [0.2, 0.0, 1.0])) < 1e-4, "{:?}", step[1].position);
        assert!(length(sub(made.travel[1].1[10], [0.0, 0.5, 0.0])) < 1e-4);
        assert!(author(&own, &[], &skip, "clip a\nin place sideways\n").unwrap_err().contains("in place forward"));
    }

    #[test]
    fn hands_relax_curl_to_a_value_and_stay_alive_between_keys() {
        // An arm with an index finger of three joints along +x, resting a little bent down.
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let bones: Vec<(String, Option<u32>, Transform)> = [
            ("World", None, [0.0, 0.0, 0.0]),
            ("Hips", Some(0), [0.0, 0.0, 1.0]),
            ("RightArm", Some(1), [0.2, 0.0, 1.4]),
            ("RightForeArm", Some(2), [0.5, 0.0, 1.4]),
            ("RightHand", Some(3), [0.8, 0.0, 1.4]),
            ("RightHandIndex1", Some(4), [0.9, 0.0, 1.4]),
            ("RightHandIndex2", Some(5), [0.94, 0.0, 1.396]),
            ("RightHandIndex3", Some(6), [0.97, 0.0, 1.389]),
            ("RightHandIndex4", Some(7), [0.99, 0.0, 1.38]),
        ]
        .iter()
        .map(|(n, p, w)| (n.to_string(), *p, at(*w)))
        .collect();
        let own = Skeleton::from_world(&bones).unwrap();
        let skip = vec![false; own.bones.len()];
        let bent = |motion: &Motion, frame: f32| {
            let world = played(&own, motion, frame);
            let q = unit(multiply(conjugate(world[5].rotation), world[6].rotation));
            2.0 * q[3].abs().min(1.0).acos().to_degrees()
        };
        // Relaxed: the index's middle joint curls 12; curl to 10 after curl 30 is 10, not 40.
        let made = author(&own, &[], &skip, "clip a\nkey 0\n fingers right relax\nkey 10\n fingers right curl 30\nkey 20\n fingers right curl to 10\n").unwrap();
        assert!((bent(&made.clips[0], 0.0) - 12.0).abs() < 0.05, "{}", bent(&made.clips[0], 0.0));
        assert!((bent(&made.clips[0], 10.0) - 42.0).abs() < 0.05);
        assert!((bent(&made.clips[0], 20.0) - 10.0).abs() < 0.05);
        // The fingertip, with no joint after it, curls with its finger; so does the first
        // knuckle on the hand.
        let world = played(&own, &made.clips[0], 0.0);
        let local = |b: usize| 2.0 * unit(multiply(conjugate(world[b - 1].rotation), world[b].rotation))[3].abs().min(1.0).acos().to_degrees();
        assert!((local(8) - 12.0).abs() < 0.05 && (local(5) - 12.0).abs() < 0.05, "{} {}", local(8), local(5));
        // Alive: keys without a fingers line relax, every other one 6 more, eased between.
        let alive = author(&own, &[], &skip, "clip a\nfingers alive 6\nkey 0\nkey 10\nkey 20\n fingers right curl to 40\nkey 30\n").unwrap();
        let angles: Vec<f32> = [0.0, 5.0, 10.0, 20.0, 30.0].iter().map(|&f| bent(&alive.clips[0], f)).collect();
        assert!((angles[0] - 12.0).abs() < 0.05 && (angles[2] - 18.0).abs() < 0.05 && (angles[3] - 40.0).abs() < 0.05 && (angles[4] - 18.0).abs() < 0.05, "{angles:?}");
        assert!(angles[1] > 12.5 && angles[1] < 17.5, "{angles:?}");
    }

    #[test]
    fn a_script_with_a_mistake_names_its_line() {
        let own = figure();
        let skip = vec![false; own.bones.len()];
        assert_eq!(author(&own, &[], &skip, "clip a\nkey 0\n wave right 1 2 3\n").unwrap_err(), "line 3: unknown word wave");
        assert_eq!(author(&own, &[], &skip, "clip a\nkey 5\nkey 5\n").unwrap_err(), "line 3: keys must be in frame order");
        assert!(author(&own, &[], &skip, "clip a\nkey 0\n turn Tail 1 2 3\n").unwrap_err().contains("no bone named Tail"));
    }
}
