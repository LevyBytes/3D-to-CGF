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
//! folder animations/characters/<name>/authored
//! clip <name> [fps <n>]
//! base <own clip> [<frame>]            the pose the first key starts from
//! key <frame> [smooth|linear|accel|decel]   how the pose arrives at this key
//!   from <own clip> <frame>            start this key from an own clip's pose instead
//!   like <frame>                       the pose of an earlier key of this clip, as it is
//!   hips <x> <y> <z>                   where the hips are
//!   move <dx> <dy> <dz>                the hips moved from where they were
//!   lean <forward> <right> <left turn> the hips turned
//!   spine <forward> <right> <left turn>   spread over the spine bones
//!   head <forward> <right> <left turn>    spread over the neck bones and the head
//!   hand right|left <x> <y> <z> [elbow <x> <y> <z>]
//!   foot right|left <x> <y> <z> [knee <x> <y> <z>] [turn <toes down> <right> <left turn>]
//!                                      (turn: from how the hand or foot rests; without
//!                                      it the hand or foot stays turned as it is)
//!   free hand|foot right|left          stop placing that hand or foot
//!   shaft right|left <x> <y> <z>       the line across the knuckles follows this direction
//!   point right|left <x> <y> <z>       the fingers' direction
//!   fingers right|left curl <degrees> | <own clip> <frame>
//!   turn <bone> <forward> <right> <left turn>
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

/// Where a hand or foot is placed, which way its middle joint leans, and how the end is turned.
#[derive(Debug, Clone, PartialEq)]
struct Goal {
    at: V3,
    hint: V3,
    end: Quat,
}

#[derive(Debug, Clone)]
struct Pose {
    local: Vec<Transform>,
    goals: [Option<Goal>; 4],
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
    fn settle(&self, pose: &mut Pose) -> Result<(), String> {
        for limb in [Limb::RightHand, Limb::LeftHand, Limb::RightFoot, Limb::LeftFoot] {
            if let Some(goal) = pose.goals[limb.slot()].clone() {
                self.reach(pose, limb, goal.at, goal.hint)?;
                let end = self.bone(&limb.bones()[2])?;
                self.face(pose, end, goal.end);
            }
        }
        Ok(())
    }
}

/// What a script made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Authored {
    /// The folder the clips are named under.
    pub folder: String,
    pub clips: Vec<Motion>,
    /// Each key of each clip as a clip of one frame, to look at.
    pub stills: Vec<Motion>,
}

/// Make the clips a script describes, on `own`. `skip` are bones not to key (bones keyed
/// by rule afterwards). `own_clips` are the skeleton's own clips, for poses the script borrows.
pub fn author(own: &Skeleton, own_clips: &[Motion], skip: &[bool], script: &str) -> Result<Authored, String> {
    let rig = Rig { own, names: own.bones.iter().enumerate().map(|(n, b)| (b.name.to_ascii_lowercase(), n)).collect(), clips: own_clips };
    let rest = Pose { local: own.bones.iter().map(|b| b.local.clone()).collect(), goals: [None, None, None, None] };
    let mut out = Authored { folder: "animations/authored".to_string(), ..Authored::default() };
    // The clip being read: its name, frames a second, and keys in order.
    let mut clip: Option<(String, f32, Vec<(u16, Ease, Pose)>)> = None;
    let mut start = rest.clone();
    let mut current: Option<Pose> = None;

    let finish = |clip: Option<(String, f32, Vec<(u16, Ease, Pose)>)>, out: &mut Authored| -> Result<(), String> {
        let Some((name, fps, keys)) = clip else { return Ok(()) };
        if keys.is_empty() {
            return Err(format!("clip {name} has no keys"));
        }
        let last = keys.last().expect("not empty").0;
        let mut frames: Vec<Pose> = Vec::with_capacity(last as usize + 1);
        for f in 0..=last {
            let after = keys.iter().position(|k| k.0 >= f).unwrap_or(keys.len() - 1);
            let (a, b) = (&keys[after.saturating_sub(1)], &keys[after]);
            if f <= keys[0].0 || a.0 == b.0 {
                frames.push(b.2.clone());
                continue;
            }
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
                    (Some(x), Some(y)) => Some(Goal { at: lerp(x.at, y.at, t), hint: lerp(x.hint, y.hint, t), end: slerp(x.end, y.end, t) }),
                    _ => None,
                }),
            };
            rig.settle(&mut pose)?;
            frames.push(pose);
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
            "folder" => out.folder = words.get(1).ok_or_else(|| fail("folder needs a path".to_string()))?.to_string(),
            "clip" => {
                finish(clip.take(), &mut out)?;
                let fps = match words.get(2) {
                    Some(&"fps") => numbers(3, 1)?[0],
                    _ => 30.0,
                };
                clip = Some((words.get(1).ok_or_else(|| fail("clip needs a name".to_string()))?.to_string(), fps, Vec::new()));
                start = rest.clone();
                current = None;
            }
            "base" => {
                let frame = words.get(2).and_then(|w| w.parse().ok()).unwrap_or(0);
                start = Pose { local: rig.own_pose(words.get(1).ok_or_else(|| fail("base needs a clip".to_string()))?, frame).map_err(fail)?, goals: [None, None, None, None] };
            }
            "key" => {
                let Some((_, _, keys)) = &mut clip else { return Err(fail("key before clip".to_string())) };
                if let Some(pose) = current.take() {
                    let (frame, ease, _) = keys.pop().expect("a key is open");
                    keys.push((frame, ease, pose));
                }
                let frame: u16 = words.get(1).and_then(|w| w.parse().ok()).ok_or_else(|| fail("key needs a frame".to_string()))?;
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
                    "lean" => rig.lean(pose, hips, three(1)?),
                    "spine" | "head" => {
                        let chain: &[&str] = if words[0] == "spine" { &["Spine", "Spine1", "Spine2", "Spine3"] } else { &["Neck", "Neck1", "Head"] };
                        let part = scale(three(1)?, 1.0 / chain.len() as f32);
                        for name in chain {
                            rig.lean(pose, rig.bone(name).map_err(fail)?, part);
                        }
                    }
                    "turn" => rig.lean(pose, rig.bone(words.get(1).ok_or_else(|| fail("turn needs a bone".to_string()))?).map_err(fail)?, three(2)?),
                    "hand" | "foot" => {
                        let limb = side(1, words[0] == "hand")?;
                        let at = three(2)?;
                        let end = rig.bone(&limb.bones()[2]).map_err(fail)?;
                        // The end keeps the turn it has, unless told otherwise.
                        let before = rig.world(pose)[end].rotation;
                        let mut hint = pose.goals[limb.slot()].as_ref().map_or(if words[0] == "hand" { [if limb == Limb::RightHand { 0.5 } else { -0.5 }, -1.0, -0.5] } else { [0.0, 1.0, 0.0] }, |g| g.hint);
                        let mut turned = before;
                        let mut n = 5;
                        while let Some(word) = words.get(n) {
                            match *word {
                                "elbow" | "knee" => hint = three(n + 1)?,
                                "turn" => turned = unit(multiply(leaned(three(n + 1)?), own.bones[end].world.rotation)),
                                other => return Err(fail(format!("unknown word {other}"))),
                            }
                            n += 4;
                        }
                        pose.goals[limb.slot()] = Some(Goal { at, hint, end: turned });
                        rig.settle(pose).map_err(fail)?;
                    }
                    "free" => {
                        let limb = side(2, words.get(1) == Some(&"hand"))?;
                        pose.goals[limb.slot()] = None;
                    }
                    "shaft" | "point" => {
                        let limb = side(1, true)?;
                        let Some(want) = direction(three(2)?) else { return Err(fail("a direction cannot be zero".to_string())) };
                        let name = |part: &str| format!("{}{part}", limb.side());
                        let hand = rig.bone(&name("Hand")).map_err(fail)?;
                        let world = rig.world(pose);
                        let (index, pinky) = (world[rig.bone(&name("HandIndex1")).map_err(fail)?].position, world[rig.bone(&name("HandPinky1")).map_err(fail)?].position);
                        let now = if words[0] == "shaft" { sub(pinky, index) } else { sub(scale(add(index, pinky), 0.5), world[hand].position) };
                        let Some(now) = direction(now) else { return Err(fail("the hand has no such line".to_string())) };
                        let turned = unit(multiply(shortest(now, want), world[hand].rotation));
                        rig.face(pose, hand, turned);
                        if let Some(goal) = &mut pose.goals[limb.slot()] {
                            goal.end = turned;
                        }
                    }
                    "fingers" => {
                        let limb = side(1, true)?;
                        let hand = rig.bone(&format!("{}Hand", limb.side())).map_err(fail)?;
                        let under = |mut b: usize| loop {
                            match own.bones[b].parent.map(|p| p as usize) {
                                Some(p) if p == hand => return true,
                                Some(p) => b = p,
                                None => return false,
                            }
                        };
                        let fingers: Vec<usize> = (0..own.bones.len()).filter(|&b| under(b) && !own.bones[b].name.to_ascii_lowercase().contains("weapon") && !own.bones[b].name.contains("IK")).collect();
                        if words.get(2) == Some(&"curl") {
                            let degrees = numbers(3, 1)?[0];
                            // Each finger joint turns about the line its finger already curls about.
                            let world = rig.world(pose);
                            let mut turns = Vec::new();
                            for &b in &fingers {
                                let child = fingers.iter().copied().find(|&c| own.bones[c].parent == Some(b as u32));
                                let above = own.bones[b].parent.map(|p| p as usize);
                                let (Some(child), Some(above)) = (child, above) else { continue };
                                if !fingers.contains(&above) {
                                    continue;
                                }
                                let (rest_in, rest_out) = (sub(own.bones[b].world.position, own.bones[above].world.position), sub(own.bones[child].world.position, own.bones[b].world.position));
                                let Some(axis) = direction(cross(rest_in, rest_out)) else { continue };
                                // The line as the joint now has it.
                                let axis = rotate(multiply(world[b].rotation, conjugate(own.bones[b].world.rotation)), axis);
                                turns.push((b, about(axis, degrees)));
                            }
                            for (b, turn) in turns {
                                rig.swing(pose, b, turn);
                            }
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
    if let (Some(pose), Some((_, _, keys))) = (current.take(), &mut clip) {
        let (frame, ease, _) = keys.pop().expect("a key is open");
        keys.push((frame, ease, pose));
    }
    finish(clip.take(), &mut out)?;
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
    fn a_script_with_a_mistake_names_its_line() {
        let own = figure();
        let skip = vec![false; own.bones.len()];
        assert_eq!(author(&own, &[], &skip, "clip a\nkey 0\n wave right 1 2 3\n").unwrap_err(), "line 3: unknown word wave");
        assert_eq!(author(&own, &[], &skip, "clip a\nkey 5\nkey 5\n").unwrap_err(), "line 3: keys must be in frame order");
        assert!(author(&own, &[], &skip, "clip a\nkey 0\n turn Tail 1 2 3\n").unwrap_err().contains("no bone named Tail"));
    }
}
