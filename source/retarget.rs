//! Moving a skinned mesh from its own skeleton onto another one.
//!
//! The two skeletons need not share names, proportions, rest pose or facing. A mapping
//! names, for source bones, the target bone that takes over their work; `guess` proposes
//! one from the bones' names, and it can be written to a file, corrected and read again.
//!
//! The mesh is then posed so that every mapped source joint lies on its target joint and
//! every source bone points the way its target bone does, and its weights are moved onto
//! the target bones. A source bone without a mapping follows its nearest mapped ancestor.

use std::collections::BTreeMap;

use crate::bytes::{Error, Result};
use crate::mesh::Mesh;
use crate::anim::{BoneKeys, Motion};
use crate::skeleton::{Skeleton, conjugate, multiply, rotate, unit};

/// Which target bone takes over for which source bone, by name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Mapping {
    pub pairs: Vec<(String, String)>,
}

/// What a bone is for, read off its name: a part of the body, a side, and a place in a
/// numbered chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Role {
    part: &'static str,
    /// `b'L'`, `b'R'`, or 0 for a bone on the centre line.
    side: u8,
    number: Option<u32>,
}

const CENTRE: [(&str, &[&str]); 4] = [
    ("hips", &["hips", "hip", "pelvis"]),
    ("spine", &["spine"]),
    ("neck", &["neck"]),
    ("head", &["head"]),
];

const SIDED: [(&str, &[&str]); 13] = [
    ("shoulder", &["shoulder", "clavicle", "clavical", "clav", "collar"]),
    ("arm", &["arm", "upperarm", "uparm", "armup", "armupper"]),
    ("forearm", &["forearm", "lowerarm", "lowarm", "armfor", "armlower"]),
    ("hand", &["hand"]),
    ("thumb", &["thumb", "handthumb", "thumbfinger"]),
    ("index", &["index", "handindex", "indexfinger"]),
    ("middle", &["middle", "handmiddle", "middlefinger"]),
    ("ring", &["ring", "handring", "ringfinger"]),
    ("pinky", &["pinky", "handpinky", "pinkyfinger", "little", "handlittle", "littlefinger"]),
    ("upleg", &["upleg", "thigh", "upperleg", "legup", "legupper"]),
    ("leg", &["leg", "calf", "shin", "lowerleg", "lowleg", "legfor", "leglower"]),
    ("foot", &["foot"]),
    ("toe", &["toe", "toes", "toebase", "ball"]),
];

/// Words that rigs put in front of every bone name and that say nothing about the bone.
const FILLER: [&str; 12] = ["def", "b", "bip", "bn", "bone", "f", "jnt", "joint", "mixamorig", "rig", "skel", "sk"];

/// A name cut into lower-case words: at anything that is not a letter or digit, between a
/// lower-case and an upper-case letter, and between letters and digits.
fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last: Option<char> = None;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            last = None;
            continue;
        }
        let split = match last {
            None => true,
            Some(p) => (p.is_ascii_lowercase() && c.is_ascii_uppercase()) || (p.is_ascii_digit() != c.is_ascii_digit()),
        };
        if split {
            out.push(String::new());
        }
        out.last_mut().expect("a word was started").push(c.to_ascii_lowercase());
        last = Some(c);
    }
    out
}

fn role(name: &str) -> Option<Role> {
    let mut side = 0u8;
    let mut number = None;
    let mut rest = String::new();
    let all = words(name);
    for (i, word) in all.iter().enumerate() {
        match word.as_str() {
            "l" | "left" => side = b'L',
            "r" | "right" => side = b'R',
            w if w.bytes().all(|b| b.is_ascii_digit()) => {
                // The number after "bip" belongs to the rig's name, not the bone's.
                if i > 0 && all[i - 1] == "bip" {
                    continue;
                }
                number = w.parse().ok();
            }
            w if FILLER.contains(&w) => {}
            w => rest.push_str(w),
        }
    }
    let table: &[(&'static str, &[&str])] = if side == 0 { &CENTRE } else { &SIDED };
    let part = table.iter().find(|(_, names)| names.contains(&rest.as_str()))?.0;
    Some(Role { part, side, number })
}

/// Every bone's role. Names alone mislead for rigs that number the neck and the head as
/// more of the spine: there, the bones of the spine chain that lie above the shoulders are
/// taken as neck, and one that sits where a bone named head sits (or, with no such bone,
/// the last of them) as head.
fn roles(skeleton: &Skeleton) -> Vec<Option<Role>> {
    let mut out: Vec<Option<Role>> = skeleton.bones.iter().map(|b| role(&b.name)).collect();
    let place = |i: usize| skeleton.bones[i].world.position;
    let first_of = |part: &str, side: u8| out.iter().position(|r| r.is_some_and(|r| r.part == part && r.side == side));
    let joint = |side: u8| first_of("shoulder", side).or_else(|| first_of("arm", side));
    let (Some(left), Some(right)) = (joint(b'L'), joint(b'R')) else { return out };
    let mut spine: Vec<usize> = (0..out.len()).filter(|&i| out[i].is_some_and(|r| r.part == "spine")).collect();
    spine.sort_by_key(|&i| out[i].expect("filtered above").number);
    let (Some(&low), Some(&high)) = (spine.first(), spine.last()) else { return out };
    let axis = sub(place(high), place(low));
    let span = dot(axis, axis);
    if span < 1e-8 {
        return out;
    }
    let (l, r) = (place(left), place(right));
    let shoulders = dot(sub([(l[0] + r[0]) / 2.0, (l[1] + r[1]) / 2.0, (l[2] + r[2]) / 2.0], place(low)), axis);
    let upper: Vec<usize> = spine.iter().copied().filter(|&i| dot(sub(place(i), place(low)), axis) > shoulders + 0.02 * span).collect();
    let head = first_of("head", 0).map(place);
    for (n, &i) in upper.iter().enumerate() {
        let number = out[i].expect("a spine bone has a role").number;
        let at_head = match head {
            Some(h) => length(sub(place(i), h)) < 0.05 * span.sqrt(),
            None => n + 1 == upper.len() && upper.len() > 1,
        };
        out[i] = Some(if at_head { Role { part: "head", side: 0, number: None } } else { Role { part: "neck", side: 0, number } });
    }
    out
}

fn depth(skeleton: &Skeleton, mut bone: usize) -> usize {
    let mut steps = 0;
    while let Some(p) = skeleton.bones[bone].parent {
        bone = p as usize;
        steps += 1;
    }
    steps
}

/// Propose a mapping from the bones' names. Bones are matched by what they are for (hips,
/// left forearm, second joint of the right index finger, ...); numbered chains of different
/// lengths, such as spines, are spread over one another. When several target bones are for
/// the same thing, the one nearest the root is used; several source bones may map to one
/// target bone.
///
/// `mesh` is the mesh bound to the source. A rig made for animators has many bones that
/// only steer others, often named like the bones they steer but placed elsewhere; so when
/// the mesh has weights, only bones that carry weight, or have such a bone below them,
/// are mapped.
pub fn guess(source: &Skeleton, target: &Skeleton, mesh: &Mesh) -> Mapping {
    // Each chain's numbers, in order, for both skeletons.
    let (mut source_roles, mut target_roles) = (roles(source), roles(target));
    let mut holds = vec![false; source.bones.len()];
    for (joints, weights) in mesh.joints.iter().zip(&mesh.weights) {
        for k in 0..8 {
            if weights[k] > 0 {
                if let Some(slot) = holds.get_mut(joints[k] as usize) {
                    *slot = true;
                }
            }
        }
    }
    if holds.contains(&true) {
        // Bones come parents first, so going backwards passes the mark up from each child.
        for i in (0..source.bones.len()).rev() {
            if holds[i] {
                if let Some(slot) = source.bones[i].parent.and_then(|p| holds.get_mut(p as usize)) {
                    *slot = true;
                }
            }
        }
        // A bone right under a mapped bone that holds weight is kept too: it is the far
        // end of that bone, which gives the bone its direction.
        let keep: Vec<bool> = (0..source.bones.len())
            .map(|i| holds[i] || source.bones[i].parent.is_some_and(|p| holds[p as usize] && source_roles[p as usize].is_some()))
            .collect();
        if source_roles.iter().zip(&keep).any(|(r, k)| r.is_some() && *k) {
            for (r, k) in source_roles.iter_mut().zip(&keep) {
                if !k {
                    *r = None;
                }
            }
        }
    }
    // A skeleton without a hips bone uses the first bone of its spine as one. When only one
    // of the two has a hips bone, that bone joins the front of its spine chain, so the two
    // trunks are spread over one another whole.
    let has = |roles: &[Option<Role>], part: &str| roles.iter().flatten().any(|r| r.part == part);
    if has(&source_roles, "hips") != has(&target_roles, "hips") && has(&source_roles, "spine") && has(&target_roles, "spine") {
        for roles in [&mut source_roles, &mut target_roles] {
            for r in roles.iter_mut().flatten() {
                if r.part == "hips" {
                    *r = Role { part: "spine", side: 0, number: Some(0) };
                } else if r.part == "spine" {
                    r.number = Some(r.number.map_or(1, |n| n + 2));
                }
            }
        }
    }
    let chains = |roles: &[Option<Role>]| {
        let mut out: BTreeMap<(&'static str, u8), Vec<Option<u32>>> = BTreeMap::new();
        for r in roles.iter().flatten() {
            let numbers = out.entry((r.part, r.side)).or_default();
            if !numbers.contains(&r.number) {
                numbers.push(r.number);
            }
        }
        for numbers in out.values_mut() {
            numbers.sort();
        }
        out
    };
    let (source_chains, target_chains) = (chains(&source_roles), chains(&target_roles));
    // The target bone for each place in each chain: the one nearest the root.
    let mut places: BTreeMap<(&'static str, u8, usize), usize> = BTreeMap::new();
    for i in 0..target.bones.len() {
        let Some(r) = target_roles[i] else { continue };
        let place = target_chains[&(r.part, r.side)].iter().position(|n| *n == r.number).expect("the number was collected");
        let key = (r.part, r.side, place);
        match places.get(&key) {
            Some(&held) if depth(target, held) <= depth(target, i) => {}
            _ => {
                places.insert(key, i);
            }
        }
    }
    let mut mapping = Mapping::default();
    for (bone, r) in source.bones.iter().zip(&source_roles) {
        let Some(r) = *r else { continue };
        let Some(theirs) = target_chains.get(&(r.part, r.side)) else { continue };
        let ours = &source_chains[&(r.part, r.side)];
        let place = ours.iter().position(|n| *n == r.number).expect("the number was collected");
        // Spread a chain of one length over a chain of another, ends on ends.
        let place = if ours.len() > 1 && theirs.len() > 1 {
            (place as f32 * (theirs.len() - 1) as f32 / (ours.len() - 1) as f32).round() as usize
        } else {
            0
        };
        if let Some(&t) = places.get(&(r.part, r.side, place)) {
            mapping.pairs.push((bone.name.clone(), target.bones[t].name.clone()));
        }
    }
    mapping
}

impl Mapping {
    /// Read a mapping file: one `source bone = target bone` per line; `#` starts a comment.
    pub fn parse(text: &str) -> Result<Self> {
        let mut pairs = Vec::new();
        for (number, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim().trim_start_matches('\u{feff}');
            if line.is_empty() {
                continue;
            }
            let (from, to) = line
                .split_once('=')
                .map(|(a, b)| (a.trim(), b.trim()))
                .filter(|(a, b)| !a.is_empty() && !b.is_empty())
                .ok_or_else(|| Error::new(number + 1, "a mapping line is not `source bone = target bone`"))?;
            pairs.push((from.to_string(), to.to_string()));
        }
        Ok(Self { pairs })
    }

    /// The mapping as a file, with the source bones it leaves out listed as comments.
    pub fn to_text(&self, source: &Skeleton) -> String {
        let mut out = String::from(
            "# Which bone of the target skeleton takes over for which bone of the source.\n\
             # One `source bone = target bone` per line. A source bone that is not listed\n\
             # follows its nearest listed ancestor, or the listed bone nearest the part of\n\
             # the mesh it holds when no listed bone above it fits.\n\n",
        );
        for (from, to) in &self.pairs {
            out.push_str(&format!("{from} = {to}\n"));
        }
        out.push_str("\n# Source bones without a mapping:\n");
        for bone in &source.bones {
            if !self.pairs.iter().any(|(from, _)| *from == bone.name) {
                out.push_str(&format!("# {}\n", bone.name));
            }
        }
        out
    }
}

/// A mesh moved onto another skeleton.
#[derive(Debug, Clone, PartialEq)]
pub struct Retargeted {
    pub mesh: Mesh,
    /// The target bones the mesh uses, with their ancestors; the mesh's bone numbers index it.
    pub skeleton: Skeleton,
    /// The factor the source was scaled by to match the target's bone lengths.
    pub scale: f32,
    /// How many source bones had a mapping that both skeletons know.
    pub mapped: usize,
    /// The largest and the mean difference, in metres, between a scaled source bone's
    /// length and its target bone's.
    pub worst_length_gap: f32,
    pub mean_length_gap: f32,
    pub warnings: Vec<String>,
    /// For each source bone, the turn that took it from its rest pose to the target's.
    pub turns: Vec<[f32; 4]>,
    /// For each source bone, the bone of the whole target skeleton it was mapped onto.
    pub onto: Vec<Option<usize>>,
    /// The turn between the two rest poses as wholes: which way each one faces.
    pub facing: [f32; 4],
}

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A direction at unit length; +Z for one too short to tell.
fn direction(a: V3) -> V3 {
    let l = length(a);
    if l > 1e-9 { a.map(|v| v / l) } else { [0.0, 0.0, 1.0] }
}

fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}

fn normal(a: V3) -> Option<V3> {
    let l = length(a);
    (l > 1e-6 && l.is_finite()).then(|| a.map(|v| v / l))
}

/// Move `mesh`, bound to `source`, onto `target`.
pub fn retarget(mesh: &Mesh, source: &Skeleton, target: &Skeleton, mapping: &Mapping) -> Result<Retargeted> {
    let count = mesh.positions.len();
    if mesh.joints.len() != count || mesh.weights.len() != count {
        return Err(Error::new(0, "the mesh has no bone weights on every vertex"));
    }
    let mut warnings = Vec::new();
    // The target bone of each source bone, by the mapping.
    let mut to: Vec<Option<usize>> = vec![None; source.bones.len()];
    for (from, into) in &mapping.pairs {
        let s = source.bones.iter().position(|b| b.name == *from);
        let t = target.bones.iter().position(|b| b.name == *into);
        match (s, t) {
            (Some(s), Some(t)) => to[s] = Some(t),
            (None, _) => warnings.push(format!("the mapping names {from}, which the source skeleton lacks")),
            (_, None) => warnings.push(format!("the mapping names {into}, which the target skeleton lacks")),
        }
    }
    let mapped = to.iter().flatten().count();
    if mapped == 0 {
        return Err(Error::new(0, "no bone of the source is mapped onto the target skeleton"));
    }
    // How much weight each source bone carries, and the middle of the vertices it holds.
    let bones = source.bones.len();
    let mut carried = vec![0.0f32; bones];
    let mut middle = vec![[0.0f32; 3]; bones];
    for v in 0..count {
        for k in 0..8 {
            let weight = mesh.weights[v][k] as f32;
            if weight == 0.0 {
                continue;
            }
            let bone = mesh.joints[v][k] as usize;
            if bone >= bones {
                return Err(Error::new(0, "a vertex is weighted to a bone the source skeleton lacks"));
            }
            carried[bone] += weight;
            for axis in 0..3 {
                middle[bone][axis] += mesh.positions[v][axis] * weight;
            }
        }
    }
    // Several source bones may map onto one target bone: a control bone and the bone it
    // steers, two rigs' bones for the same joint placed a little apart, the segments of a
    // twisting limb. Each keeps its own joint as the point its part of the mesh hangs
    // from; only a later segment of a chain mapped onto one target hangs from the chain's
    // first, which is the one at the joint.
    let parent_of = |i: usize| source.bones[i].parent.map(|p| p as usize);
    let mut hung: Vec<Option<usize>> = vec![None; bones];
    for i in 0..bones {
        if to[i].is_some() {
            hung[i] = Some(parent_of(i).filter(|&p| to[p] == to[i]).and_then(|p| hung[p]).unwrap_or(i));
        }
    }
    // For each target bone, the joint that holds the most weight stands for it where the
    // source's own hierarchy gives no answer.
    let mut stand: Vec<Option<usize>> = vec![None; target.bones.len()];
    for i in (0..bones).filter(|&i| hung[i] == Some(i)) {
        let t = to[i].expect("a hung bone is mapped");
        match stand[t] {
            Some(held) if carried[held] >= carried[i] => {}
            _ => stand[t] = Some(i),
        }
    }
    let target_depth = |mut t: usize| {
        let mut steps = 0;
        while let Some(p) = target.bones[t].parent {
            t = p as usize;
            steps += 1;
        }
        steps
    };
    let is_above = |high: usize, low: usize| {
        let mut up = target.bones[low].parent;
        while let Some(p) = up {
            if p as usize == high {
                return true;
            }
            up = target.bones[p as usize].parent;
        }
        false
    };
    // The joint above each joint: the nearest one up the source's hierarchy that is mapped
    // higher up the target, which keeps each rig's own bones together; failing that (a rig
    // whose bones hang on helpers, not on one another), the joint standing for the nearest
    // mapped bone up the target's hierarchy.
    let mut order: Vec<usize> = (0..bones).filter(|&i| hung[i] == Some(i)).collect();
    order.sort_by_key(|&i| target_depth(to[i].expect("a hung bone is mapped")));
    let mut above: Vec<Option<usize>> = vec![None; bones];
    for &i in &order {
        let t = to[i].expect("a hung bone is mapped");
        let mut up = parent_of(i);
        while let Some(p) = up {
            if let Some(found) = hung[p].filter(|&h| is_above(to[h].expect("a hung bone is mapped"), t)) {
                above[i] = Some(found);
                break;
            }
            up = parent_of(p);
        }
        let mut up = target.bones[t].parent;
        while above[i].is_none() {
            let Some(p) = up else { break };
            above[i] = stand[p as usize];
            up = target.bones[p as usize].parent;
        }
    }
    let first = order[0];
    let place_s = |i: usize| source.bones[i].world.position;
    let place_t = |i: usize| target.bones[to[i].expect("the bone is mapped")].world.position;

    // One scale for the whole source: the target's bone lengths over the source's. Joints
    // that all but coincide (a control bone beside the bone it steers) give no direction
    // and no length worth having, so such pairs are left out.
    let extent = order.iter().fold(0.0f32, |far, &i| far.max(length(sub(place_s(i), place_s(first)))));
    let extent_t = order.iter().fold(0.0f32, |far, &i| far.max(length(sub(place_t(i), place_t(first)))));
    let limbs: Vec<(usize, usize)> = order
        .iter()
        .filter_map(|&i| above[i].map(|a| (a, i)))
        .filter(|&(a, i)| length(sub(place_s(i), place_s(a))) > 0.01 * extent.max(1e-2) && length(sub(place_t(i), place_t(a))) > 0.01 * extent_t.max(1e-2))
        .collect();
    // A joint that one rig places elsewhere than the other (a spine that starts in front
    // of the pelvis, not above it) shows as a bone much longer or shorter than the rest
    // predict. Such bones are left out of the scale, and their direction hardly counts.
    let ratio_of = |a: usize, i: usize| length(sub(place_t(i), place_t(a))) / length(sub(place_s(i), place_s(a)));
    let sums = |keep: &dyn Fn(f32) -> bool| {
        limbs
            .iter()
            .filter(|&&(a, i)| keep(ratio_of(a, i)))
            .fold((0.0f32, 0.0f32), |sum, &(a, i)| (sum.0 + length(sub(place_s(i), place_s(a))), sum.1 + length(sub(place_t(i), place_t(a)))))
    };
    let (ours, theirs) = sums(&|_| true);
    let rough = if ours > 1e-6 { theirs / ours } else { 1.0 };
    let fits = |ratio: f32, scale: f32| (0.6..=1.6).contains(&(ratio / scale));
    let (ours, theirs) = sums(&|ratio| fits(ratio, rough));
    let scale = if ours > 1e-6 { theirs / ours } else { rough };
    let gaps: Vec<f32> = limbs.iter().map(|&(a, i)| (length(sub(place_s(i), place_s(a))) * scale - length(sub(place_t(i), place_t(a)))).abs()).collect();
    let worst_length_gap = gaps.iter().copied().fold(0.0, f32::max);
    let mean_length_gap = if gaps.is_empty() { 0.0 } else { gaps.iter().sum::<f32>() / gaps.len() as f32 };

    // Each joint's turn starts from the turn of the joint above it; a joint with none above
    // starts from the facing change between the two rest poses, worked out from where all
    // the mapped joints lie.
    let facing = best_turn(&order.iter().map(|&i| place_s(i)).collect::<Vec<_>>(), &order.iter().map(|&i| place_t(i)).collect::<Vec<_>>());
    let mut turns: Vec<[f32; 4]> = vec![facing; bones];
    // Each joint as a stretch from itself to its main child, for telling which bone a
    // part of the mesh lies along.
    let mut stretch: Vec<(V3, V3)> = (0..bones).map(|i| (place_s(i), place_s(i))).collect();
    for &i in &order {
        let base = above[i].map_or(facing, |a| turns[a]);
        let children: Vec<(usize, V3, V3)> = limbs
            .iter()
            .filter(|&&(a, _)| a == i)
            .map(|&(_, c)| (c, sub(place_s(c), place_s(i)), sub(place_t(c), place_t(i))))
            .collect();
        let Some(&(main, _, _)) = children.iter().max_by(|x, y| length(x.2).total_cmp(&length(y.2))) else {
            turns[i] = base;
            continue;
        };
        stretch[i].1 = place_s(main);
        // The turn that best lays all the children's directions over the target's, longer
        // bones counting for more. Left and right children count alike, so a pelvis is
        // not tipped toward one leg, and shoulders that start in front of the spine in one
        // rig and beside it in the other do not turn the chest. Where the children leave
        // the turn free (one child leaves the twist about it open), a light pull toward
        // the turn of the joint above settles it.
        let trust = |c: usize| if fits(ratio_of(i, c), scale) { 1.0 } else { 0.01 };
        let mut pairs: Vec<(V3, V3, f32)> =
            children.iter().filter_map(|&(c, s, t)| Some((normal(s)?, normal(t)?, length(t) * trust(c)))).collect();
        let total: f32 = pairs.iter().map(|p| p.2).sum();
        for axis in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            pairs.push((axis, rotate(base, axis), 1e-4 * total));
        }
        turns[i] = fitted_turn(&pairs);
    }

    // The joint each source bone moves with. A mapped bone moves with the joint it hangs
    // from. An unmapped bone that carries weight moves with its nearest mapped ancestor
    // when that bone lies near the part of the mesh it holds, and otherwise with whichever
    // joint lies nearest that part: control rigs hang rigid pieces on bones that are not
    // under the limb they sit on.
    let away = |p: V3, i: usize| {
        let (a, b) = stretch[i];
        let along = sub(b, a);
        let f = if dot(along, along) > 1e-12 { (dot(sub(p, a), along) / dot(along, along)).clamp(0.0, 1.0) } else { 0.0 };
        length(sub(p, [a[0] + along[0] * f, a[1] + along[1] * f, a[2] + along[2] * f]))
    };
    let mut anchor: Vec<Option<usize>> = vec![None; bones];
    let mut rehung: Vec<&str> = Vec::new();
    for i in 0..bones {
        if let Some(joint) = hung[i] {
            anchor[i] = Some(joint);
            turns[i] = turns[joint];
            continue;
        }
        if carried[i] == 0.0 {
            continue;
        }
        let held = middle[i].map(|v| v / carried[i]);
        let mut up = parent_of(i);
        let mut ancestor = None;
        while let Some(p) = up {
            if hung[p].is_some() {
                ancestor = hung[p];
                break;
            }
            up = parent_of(p);
        }
        // Of joints equally near, the one further down the target's hierarchy wins.
        let nearest = order.iter().copied().rev().min_by(|&a, &b| away(held, a).total_cmp(&away(held, b))).expect("a joint is mapped");
        anchor[i] = Some(match ancestor {
            Some(a) if away(held, a) <= 2.0 * away(held, nearest) + 0.03 * extent => a,
            _ => {
                rehung.push(&source.bones[i].name);
                nearest
            }
        });
    }
    if !rehung.is_empty() {
        let shown: Vec<&str> = rehung.iter().copied().take(6).collect();
        warnings.push(format!(
            "{} source bones that carry weight have no mapping and no fitting mapped bone above them; each follows the mapped bone nearest the part of the mesh it holds ({}{})",
            rehung.len(),
            shown.join(", "),
            if rehung.len() > shown.len() { ", ..." } else { "" }
        ));
    }

    // Pose every vertex with its bones' moves, blended by weight.
    let moved = |bone: usize, p: V3| -> V3 {
        let offset = sub(p, place_s(bone)).map(|v| v * scale);
        let turned = rotate(turns[bone], offset);
        let at = place_t(bone);
        [turned[0] + at[0], turned[1] + at[1], turned[2] + at[2]]
    };
    let mut out = Mesh { uvs: mesh.uvs.clone(), colors: mesh.colors.clone(), parts: mesh.parts.clone(), ..Mesh::default() };
    let has_normals = mesh.normals.len() == count;
    let mut used = vec![false; target.bones.len()];
    let mut influences: Vec<Vec<(usize, f32)>> = Vec::with_capacity(count);
    for v in 0..count {
        let (mut p, mut n, mut total) = ([0.0f32; 3], [0.0f32; 3], 0.0f32);
        let mut onto: Vec<(usize, f32)> = Vec::new();
        for k in 0..8 {
            let weight = mesh.weights[v][k] as f32;
            if weight == 0.0 {
                continue;
            }
            let bone = anchor[mesh.joints[v][k] as usize].unwrap_or(first);
            let q = moved(bone, mesh.positions[v]);
            for i in 0..3 {
                p[i] += q[i] * weight;
            }
            if has_normals {
                let r = rotate(turns[bone], mesh.normals[v]);
                for i in 0..3 {
                    n[i] += r[i] * weight;
                }
            }
            total += weight;
            let t = to[bone].expect("an anchor is mapped");
            match onto.iter_mut().find(|(b, _)| *b == t) {
                Some(entry) => entry.1 += weight,
                None => onto.push((t, weight)),
            }
        }
        if total == 0.0 {
            // A vertex without weights rides the first mapped bone.
            p = moved(first, mesh.positions[v]);
            n = if has_normals { rotate(turns[first], mesh.normals[v]) } else { n };
            total = 1.0;
            onto.push((to[first].expect("the first bone is mapped"), 1.0));
        }
        out.positions.push(p.map(|c| c / total));
        if has_normals {
            out.normals.push(normal(n).unwrap_or([0.0, 0.0, 1.0]));
        }
        for (t, _) in &onto {
            used[*t] = true;
        }
        influences.push(onto);
    }

    // Keep the target bones in use and their ancestors, in the target's order.
    for i in (0..target.bones.len()).rev() {
        if used[i] {
            if let Some(p) = target.bones[i].parent {
                used[p as usize] = true;
            }
        }
    }
    let mut number = vec![0u16; target.bones.len()];
    let mut skeleton = Skeleton { bones: Vec::new(), trailing_material: None };
    for (i, bone) in target.bones.iter().enumerate() {
        if used[i] {
            number[i] = skeleton.bones.len() as u16;
            let mut bone = bone.clone();
            bone.parent = bone.parent.map(|p| number[p as usize] as u32);
            skeleton.bones.push(bone);
        }
    }
    for onto in influences {
        let pairs: Vec<(u16, f32)> = onto.into_iter().map(|(t, w)| (number[t], w)).collect();
        let (joints, weights) = crate::encode::weights(&pairs);
        out.joints.push(joints);
        out.weights.push(weights);
    }
    Ok(Retargeted { mesh: out, skeleton, scale, mapped, worst_length_gap, mean_length_gap, warnings, turns, onto: to, facing })
}

/// The one rotation that best lays the points `from` over the points `to`, each set taken
/// about its own middle (Horn's closed form: the strongest direction of a 4 by 4 matrix
/// built from the sums of products, found by repeated multiplication).
fn best_turn(from: &[V3], to: &[V3]) -> [f32; 4] {
    let count = from.len().min(to.len());
    if count < 2 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let middle = |points: &[V3]| {
        let sum = points[..count].iter().fold([0.0f32; 3], |s, p| [s[0] + p[0], s[1] + p[1], s[2] + p[2]]);
        sum.map(|v| v / count as f32)
    };
    let (mf, mt) = (middle(from), middle(to));
    let mut s = [[0.0f64; 3]; 3];
    for (a, b) in from[..count].iter().zip(&to[..count]) {
        let (a, b) = (sub(*a, mf), sub(*b, mt));
        for i in 0..3 {
            for j in 0..3 {
                s[i][j] += a[i] as f64 * b[j] as f64;
            }
        }
    }
    turn_from_sums(s)
}

/// The rotation that best turns each `from` direction onto its `to` direction, each pair
/// counting by its weight. Unlike `best_turn`, the directions are taken as they are, from
/// one shared starting point.
fn fitted_turn(pairs: &[(V3, V3, f32)]) -> [f32; 4] {
    let mut s = [[0.0f64; 3]; 3];
    for (a, b, weight) in pairs {
        for i in 0..3 {
            for j in 0..3 {
                s[i][j] += (a[i] * b[j] * weight) as f64;
            }
        }
    }
    turn_from_sums(s)
}

/// Horn's closed form: the rotation is the strongest direction of a 4 by 4 matrix built
/// from the sums of products of the two sets, found by repeated multiplication.
fn turn_from_sums(s: [[f64; 3]; 3]) -> [f32; 4] {
    // Rows and columns in the order w, x, y, z.
    let mut n = [
        [s[0][0] + s[1][1] + s[2][2], s[1][2] - s[2][1], s[2][0] - s[0][2], s[0][1] - s[1][0]],
        [s[1][2] - s[2][1], s[0][0] - s[1][1] - s[2][2], s[0][1] + s[1][0], s[2][0] + s[0][2]],
        [s[2][0] - s[0][2], s[0][1] + s[1][0], s[1][1] - s[0][0] - s[2][2], s[1][2] + s[2][1]],
        [s[0][1] - s[1][0], s[2][0] + s[0][2], s[1][2] + s[2][1], s[2][2] - s[0][0] - s[1][1]],
    ];
    // Shifted so that the direction wanted is the strongest in size, not only in sign.
    let shift: f64 = n.iter().flatten().map(|v| v.abs()).sum::<f64>() + 1e-12;
    for (i, row) in n.iter_mut().enumerate() {
        row[i] += shift;
    }
    // Squaring the matrix a few times first makes each multiplication count for many.
    for _ in 0..30 {
        let squared: [[f64; 4]; 4] = std::array::from_fn(|i| std::array::from_fn(|j| (0..4).map(|k| n[i][k] * n[k][j]).sum()));
        let largest = squared.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs())).max(1e-300);
        n = squared.map(|row| row.map(|v| v / largest));
    }
    let mut q = [1.0f64, 0.1, 0.1, 0.1];
    for _ in 0..50 {
        let next: [f64; 4] = std::array::from_fn(|i| (0..4).map(|j| n[i][j] * q[j]).sum());
        let size = next.iter().map(|v| v * v).sum::<f64>().sqrt();
        if size == 0.0 {
            break;
        }
        q = next.map(|v| v / size);
    }
    unit([q[1] as f32, q[2] as f32, q[3] as f32, q[0] as f32])
}

/// A rotation track at a frame: the keys around it blended, the nearest held past the ends.
fn rotation_at(keys: &[(u16, [f32; 4])], frame: u16) -> Option<[f32; 4]> {
    let after = keys.iter().position(|k| k.0 >= frame);
    match after {
        None => keys.last().map(|k| k.1),
        Some(0) => Some(keys[0].1),
        Some(i) => {
            let (a, b) = (keys[i - 1], keys[i]);
            let f = (frame - a.0) as f32 / (b.0 - a.0).max(1) as f32;
            // The same turn has two signs; blend on the nearer side.
            let sign = if (0..4).map(|n| a.1[n] * b.1[n]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
            Some(unit(std::array::from_fn(|n| a.1[n] + (b.1[n] * sign - a.1[n]) * f)))
        }
    }
}

fn position_at(keys: &[(u16, V3)], frame: u16) -> Option<V3> {
    let after = keys.iter().position(|k| k.0 >= frame);
    match after {
        None => keys.last().map(|k| k.1),
        Some(0) => Some(keys[0].1),
        Some(i) => {
            let (a, b) = (keys[i - 1], keys[i]);
            let f = (frame - a.0) as f32 / (b.0 - a.0).max(1) as f32;
            Some(std::array::from_fn(|n| a.1[n] + (b.1[n] - a.1[n]) * f))
        }
    }
}

/// What `ground` did to a mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grounded {
    /// How far the soles were moved up (down when negative), in metres.
    pub lift: f32,
    /// How much shorter (longer when negative) the legs between ankle and hips became, as
    /// a share of their length.
    pub squeeze: f32,
    /// The largest angle, in degrees, a foot was turned about its ankle to lay its sole
    /// level.
    pub tilt: f32,
}

/// The plane z = a·x + b·y + c under a foot's sole: fitted to the lowest point of each
/// 2 cm cell, then twice more to the cells that lie on or under the plane found, which
/// leaves out the rims that curve up around a sole. `None` with fewer than six cells.
fn sole_plane(points: &[V3]) -> Option<(f32, f32)> {
    let mut cells: std::collections::HashMap<(i32, i32), V3> = std::collections::HashMap::new();
    for p in points {
        let key = ((p[0] / 0.02).floor() as i32, (p[1] / 0.02).floor() as i32);
        let lowest = cells.entry(key).or_insert(*p);
        if p[2] < lowest[2] {
            *lowest = *p;
        }
    }
    let mut kept: Vec<V3> = cells.into_values().collect();
    let mut plane = None;
    for _ in 0..3 {
        if kept.len() < 6 {
            return plane;
        }
        let n = kept.len() as f64;
        let mean: [f64; 3] = std::array::from_fn(|k| kept.iter().map(|p| p[k] as f64).sum::<f64>() / n);
        let (mut xx, mut xy, mut yy, mut xz, mut yz) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for p in &kept {
            let d: [f64; 3] = std::array::from_fn(|k| p[k] as f64 - mean[k]);
            xx += d[0] * d[0];
            xy += d[0] * d[1];
            yy += d[1] * d[1];
            xz += d[0] * d[2];
            yz += d[1] * d[2];
        }
        let det = xx * yy - xy * xy;
        if det.abs() < 1e-12 {
            return plane;
        }
        let (a, b) = ((xz * yy - yz * xy) / det, (yz * xx - xz * xy) / det);
        let c = mean[2] - a * mean[0] - b * mean[1];
        plane = Some((a as f32, b as f32));
        kept.retain(|p| (p[2] as f64) - (a * p[0] as f64 + b * p[1] as f64 + c) < 0.004);
    }
    plane
}

/// Stand a mesh's soles on the ground of the skeleton it was moved onto (z = 0, +Z up).
/// Animations made for the skeleton hold its ankle joints at their own height above the
/// ground, so a foot whose sole is thicker or thinner than that height would sink into
/// the ground or float. First each foot is turned about its ankle joint, as the foot
/// bone would turn it, until its sole lies level. Then everything below the ankle joints
/// is moved as it is, without changing its shape; the legs between ankle and hips take up
/// the difference evenly.
/// `None` when the skeleton has no two legs, the mesh has no feet, or the soles already
/// stand within a millimetre.
pub fn ground(mesh: &mut Mesh, skeleton: &Skeleton) -> Option<Grounded> {
    let count = skeleton.bones.len();
    let high = |b: usize| skeleton.bones[b].world.position[2];
    let top = (0..count).map(high).fold(f32::MIN, f32::max);
    if count == 0 || top < 1e-4 || mesh.joints.len() != mesh.positions.len() {
        return None;
    }
    let low: Vec<bool> = (0..count).map(|b| high(b) < 0.15 * top).collect();
    // For each bone, the child of `above` it sits under, when it sits under `above`.
    let under = |mut b: usize, above: usize| loop {
        let parent = skeleton.bones[b].parent? as usize;
        if parent == above {
            return Some(b);
        }
        b = parent;
    };
    let depth = |mut b: usize| {
        let mut n = 0;
        while let Some(p) = skeleton.bones[b].parent {
            (b, n) = (p as usize, n + 1);
        }
        n
    };
    // The hips: the deepest bone above the ground with low bones under two of its children.
    let mut hips: Option<(usize, usize, Vec<usize>)> = None;
    for b in (0..count).filter(|&b| !low[b]) {
        let mut legs: Vec<usize> = (0..count).filter(|&l| low[l]).filter_map(|l| under(l, b)).collect();
        legs.sort_unstable();
        legs.dedup();
        if legs.len() >= 2 && hips.as_ref().is_none_or(|h| depth(b) > h.1) {
            hips = Some((b, depth(b), legs));
        }
    }
    let (hips, _, legs) = hips?;
    let in_leg: Vec<bool> = (0..count).map(|b| legs.contains(&b) || under(b, hips).is_some_and(|child| legs.contains(&child))).collect();
    let ankle = (0..count).filter(|&b| low[b] && in_leg[b]).map(high).fold(f32::MIN, f32::max);
    let hip = high(hips);
    if hip - ankle < 1e-3 {
        return None;
    }
    let share = |v: usize| -> f32 {
        let (joints, weights) = (&mesh.joints[v], &mesh.weights[v]);
        let all: f32 = weights.iter().map(|w| *w as f32).sum();
        let leg: f32 = joints.iter().zip(weights).filter(|(j, _)| in_leg.get(**j as usize).copied().unwrap_or(false)).map(|(_, w)| *w as f32).sum();
        if all > 0.0 { leg / all } else { 0.0 }
    };
    let shares: Vec<f32> = (0..mesh.positions.len()).map(share).collect();
    // Lay each sole level: turn what the foot's bones hold about the ankle joint.
    let mut tilt = 0.0f32;
    for &leg in &legs {
        let foot: Vec<bool> = (0..count).map(|b| low[b] && (b == leg || under(b, hips) == Some(leg))).collect();
        let Some(joint) = (0..count).filter(|&b| foot[b]).max_by(|&a, &b| high(a).total_cmp(&high(b))) else { continue };
        let pivot = skeleton.bones[joint].world.position;
        let held = |v: usize| -> f32 {
            let (joints, weights) = (&mesh.joints[v], &mesh.weights[v]);
            let all: f32 = weights.iter().map(|w| *w as f32).sum();
            let on: f32 = joints.iter().zip(weights).filter(|(j, _)| foot.get(**j as usize).copied().unwrap_or(false)).map(|(_, w)| *w as f32).sum();
            if all > 0.0 { on / all } else { 0.0 }
        };
        let held: Vec<f32> = (0..mesh.positions.len()).map(held).collect();
        let under_foot: Vec<V3> = mesh.positions.iter().zip(&held).filter(|(_, h)| **h > 0.5).map(|(p, _)| *p).collect();
        let Some((a, b)) = sole_plane(&under_foot) else { continue };
        // The turn that takes the plane's upward direction onto +Z.
        let up = direction([-a, -b, 1.0]);
        let axis = [up[1], -up[0], 0.0];
        let sine = (axis[0] * axis[0] + axis[1] * axis[1]).sqrt();
        let angle = sine.atan2(up[2]);
        if !(0.0005..0.45).contains(&angle) {
            continue;
        }
        tilt = tilt.max(angle.to_degrees());
        let (s, c) = (angle / 2.0).sin_cos();
        let turn = [axis[0] / sine * s, axis[1] / sine * s, 0.0, c];
        for (v, h) in held.iter().enumerate().filter(|(_, h)| **h > 0.0) {
            let p = mesh.positions[v];
            let turned = rotate(turn, sub(p, pivot));
            mesh.positions[v] = std::array::from_fn(|k| p[k] + (pivot[k] + turned[k] - p[k]) * h);
            if let Some(n) = mesh.normals.get_mut(v) {
                let turned = rotate(turn, *n);
                *n = direction(std::array::from_fn(|k| n[k] + (turned[k] - n[k]) * h));
            }
        }
    }
    let sole = mesh.positions.iter().zip(&shares).filter(|(p, s)| **s > 0.5 && p[2] < ankle).map(|(p, _)| p[2]).fold(f32::MAX, f32::min);
    if sole == f32::MAX || sole.abs() > 0.5 * (hip - ankle) {
        return None;
    }
    if sole.abs() < 0.001 {
        return (tilt > 0.0).then_some(Grounded { lift: 0.0, squeeze: 0.0, tilt });
    }
    let lift = -sole;
    for (p, s) in mesh.positions.iter_mut().zip(&shares) {
        let ramp = ((hip - p[2]) / (hip - ankle)).clamp(0.0, 1.0);
        p[2] += lift * s * ramp;
    }
    Some(Grounded { lift, squeeze: lift / (hip - ankle), tilt })
}

/// How much longer the target's legs are than the source's: the height of the hips above
/// the lowest bone in one rest pose over the same in the other. The hips are found as the
/// deepest mapped bone with mapped bones near the ground under two of its children. The
/// target stands along +Z, as its file format has it. `None` when no such bone is found.
fn stride(source: &Skeleton, target: &Skeleton, mapped: &[Vec<usize>], facing: [f32; 4]) -> Option<f32> {
    let driven: Vec<usize> = (0..target.bones.len()).filter(|&t| !mapped[t].is_empty()).collect();
    let high = |t: usize| target.bones[t].world.position[2];
    let floor = driven.iter().map(|&t| high(t)).fold(f32::MAX, f32::min);
    let top = driven.iter().map(|&t| high(t)).fold(f32::MIN, f32::max);
    if top - floor < 1e-4 {
        return None;
    }
    let low: Vec<usize> = driven.iter().copied().filter(|&t| high(t) - floor < 0.15 * (top - floor)).collect();
    // For each low bone, the chain of bones above it, nearest first.
    let chain = |mut t: usize| {
        let mut list = Vec::new();
        while let Some(p) = target.bones[t].parent {
            list.push((p as usize, t));
            t = p as usize;
        }
        list
    };
    let mut hips: Option<(usize, usize)> = None;
    for &t in &driven {
        let mut under: Vec<usize> = low.iter().filter_map(|&l| chain(l).iter().find(|(above, _)| *above == t).map(|(_, child)| *child)).collect();
        under.sort_unstable();
        under.dedup();
        let depth = chain(t).len();
        if under.len() >= 2 && hips.is_none_or(|(_, best)| depth > best) {
            hips = Some((t, depth));
        }
    }
    let (hips, _) = hips?;
    let source_high = |i: usize| rotate(facing, source.bones[i].world.position)[2];
    let source_floor = mapped.iter().flatten().map(|&i| source_high(i)).fold(f32::MAX, f32::min);
    let (ours, theirs) = (high(hips) - floor, source_high(mapped[hips][0]) - source_floor);
    (ours > 0.05 * (top - floor) && theirs > 1e-4).then(|| (ours / theirs).clamp(0.2, 5.0))
}

/// Move animation clips made for the source skeleton onto the target skeleton, using the
/// bone mapping and turns that `retarget` worked out: at every key frame each target bone
/// points the way its source bone points, seen from the target's facing. A bone whose
/// source bone travels (the hips in a walk) follows that travel, scaled by how the two
/// skeletons' leg lengths compare, so that a step covers the ground the legs reach (or
/// scaled like the mesh, when no legs are found). Keys come back relative to each bone's
/// parent, for the bones of `moved.skeleton`.
pub fn motions(motions: &[Motion], source: &Skeleton, target: &Skeleton, moved: &Retargeted) -> Vec<Motion> {
    let identity = [0.0, 0.0, 0.0, 1.0];
    // The source bone that drives each target bone: of several mapped onto one, a bone
    // with keys in a clip is preferred there; this is the fallback.
    let mut mapped: Vec<Vec<usize>> = vec![Vec::new(); target.bones.len()];
    for (i, onto) in moved.onto.iter().enumerate() {
        if let Some(t) = onto.filter(|t| *t < target.bones.len()) {
            mapped[t].push(i);
        }
    }
    let facing = moved.facing;
    let step = stride(source, target, &mapped, facing).unwrap_or(moved.scale);
    let kept: std::collections::HashSet<u32> = moved.skeleton.bones.iter().map(|b| b.controller_id).collect();

    let mut out = Vec::new();
    for motion in motions {
        let keys_of: Vec<Option<&BoneKeys>> = source.bones.iter().map(|b| motion.bones.iter().find(|k| k.bone == b.controller_id)).collect();
        let driver: Vec<Option<usize>> = mapped
            .iter()
            .map(|list| list.iter().copied().find(|&i| keys_of[i].is_some_and(|k| !k.rotations.is_empty())).or(list.first().copied()))
            .collect();
        // A source bone travels when its place on its parent changes during the clip.
        let travels: Vec<bool> = keys_of
            .iter()
            .map(|keys| keys.is_some_and(|k| k.positions.iter().any(|p| length(sub(p.1, k.positions[0].1)) > 1e-5)))
            .collect();
        let mut frames: Vec<u16> = motion.bones.iter().flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0))).collect();
        frames.sort_unstable();
        frames.dedup();
        let mut tracks: Vec<BoneKeys> = target.bones.iter().map(|b| BoneKeys { bone: b.controller_id, ..BoneKeys::default() }).collect();
        for &frame in &frames {
            // The source pose at this frame, bone by bone from the root.
            let mut pose: Vec<([f32; 4], V3)> = Vec::with_capacity(source.bones.len());
            for (i, bone) in source.bones.iter().enumerate() {
                let turn = keys_of[i].and_then(|k| rotation_at(&k.rotations, frame)).unwrap_or(bone.local.rotation);
                let place = keys_of[i].and_then(|k| position_at(&k.positions, frame)).unwrap_or(bone.local.position);
                pose.push(match bone.parent {
                    Some(p) => {
                        let (above, at) = pose[p as usize];
                        let moved = rotate(above, place);
                        (unit(multiply(above, turn)), [at[0] + moved[0], at[1] + moved[1], at[2] + moved[2]])
                    }
                    None => (unit(turn), place),
                });
            }
            // The target pose: a driven bone takes its source bone's change since rest,
            // seen from the target's facing; any other keeps its rest place on its parent.
            let mut posed: Vec<([f32; 4], V3)> = Vec::with_capacity(target.bones.len());
            for (t, bone) in target.bones.iter().enumerate() {
                let above = bone.parent.map_or((identity, [0.0; 3]), |p| posed[p as usize]);
                let rest_place = {
                    let moved = rotate(above.0, bone.local.position);
                    [above.1[0] + moved[0], above.1[1] + moved[1], above.1[2] + moved[2]]
                };
                let Some(i) = driver[t] else {
                    posed.push((unit(multiply(above.0, bone.local.rotation)), rest_place));
                    continue;
                };
                let change = multiply(pose[i].0, conjugate(source.bones[i].world.rotation));
                let world = unit(multiply(multiply(multiply(facing, change), conjugate(moved.turns[i])), bone.world.rotation));
                let mut place = rest_place;
                if travels[i] {
                    let travel = rotate(facing, sub(pose[i].1, source.bones[i].world.position)).map(|v| v * step);
                    let rest = bone.world.position;
                    place = [rest[0] + travel[0], rest[1] + travel[1], rest[2] + travel[2]];
                    tracks[t].positions.push((frame, rotate(conjugate(above.0), sub(place, above.1))));
                }
                tracks[t].rotations.push((frame, unit(multiply(conjugate(above.0), world))));
                posed.push((world, place));
            }
        }
        let bones: Vec<BoneKeys> = tracks.into_iter().filter(|k| !k.rotations.is_empty() && kept.contains(&k.bone)).collect();
        if !bones.is_empty() {
            out.push(Motion { name: motion.name.clone(), fps: motion.fps, bones });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Part;
    use crate::skeleton::Transform;

    fn skeleton(bones: &[(&str, Option<u32>, V3)]) -> Skeleton {
        let list: Vec<(String, Option<u32>, Transform)> = bones
            .iter()
            .map(|(name, parent, position)| (name.to_string(), *parent, Transform { rotation: [0.0, 0.0, 0.0, 1.0], position: *position }))
            .collect();
        Skeleton::from_world(&list).unwrap()
    }

    /// Faces +Y, left at -X, like the skeletons this is aimed at.
    fn target() -> Skeleton {
        skeleton(&[
            ("World", None, [0.0, 0.0, 0.0]),
            ("Hips", Some(0), [0.0, 0.0, 1.0]),
            ("Spine", Some(1), [0.0, 0.0, 1.2]),
            ("Spine1", Some(2), [0.0, 0.0, 1.4]),
            ("Head", Some(3), [0.0, 0.0, 1.7]),
            ("LeftUpLeg", Some(1), [-0.1, 0.0, 1.0]),
            ("LeftLeg", Some(5), [-0.1, 0.0, 0.5]),
            ("LeftFoot", Some(6), [-0.1, 0.0, 0.1]),
            ("LeftToeBase", Some(7), [-0.1, 0.15, 0.0]),
            ("LeftToe", Some(8), [-0.1, 0.2, 0.0]),
            ("RightUpLeg", Some(1), [0.1, 0.0, 1.0]),
            ("RightLeg", Some(10), [0.1, 0.0, 0.5]),
            ("LeftLegCalf_def", Some(6), [-0.1, -0.05, 0.3]),
        ])
    }

    /// The same body twice the size, facing +X (left at +Y), with other names, a spine of
    /// one bone, a helper bone, and the left knee bent forward.
    fn source() -> Skeleton {
        skeleton(&[
            ("root", None, [0.0, 0.0, 0.0]),
            ("b_pelvis", Some(0), [0.0, 0.0, 2.0]),
            ("b_spine1", Some(1), [0.0, 0.0, 2.4]),
            ("b_head", Some(2), [0.0, 0.0, 3.4]),
            ("b_l_thigh", Some(1), [0.0, 0.2, 2.0]),
            ("b_l_calf", Some(4), [0.0, 0.2, 1.0]),
            ("b_l_foot", Some(5), [0.8, 0.2, 1.0]),
            ("b_l_thigh_helper", Some(4), [0.0, 0.2, 1.5]),
            ("b_r_thigh", Some(1), [0.0, -0.2, 2.0]),
            ("b_r_calf", Some(8), [0.0, -0.2, 1.0]),
        ])
    }

    #[test]
    fn names_from_several_rigs_are_recognised() {
        for (name, part, side, number) in [
            ("LeftForeArm", "forearm", b'L', None),
            ("mixamorig:RightHandIndex2", "index", b'R', Some(2)),
            ("b_l_upperarm", "arm", b'L', None),
            ("DEF-Armfor.R", "forearm", b'R', None),
            ("DEF-upper_arm.L", "arm", b'L', None),
            ("thigh_l", "upleg", b'L', None),
            ("spine_03", "spine", 0, Some(3)),
            ("Bip01 L Calf", "leg", b'L', None),
            ("LeftToeBase", "toe", b'L', None),
            ("b_neck0", "neck", 0, Some(0)),
            ("Hips", "hips", 0, None),
        ] {
            assert_eq!(role(name), Some(Role { part, side, number }), "{name}");
        }
        for name in ["b_l_forearm_helper4", "LeftArmBicep_def", "MCH-Neck", "LeftForeArm_CADIKTarget", "World", "b_l_hand_twist", "Head_LowPass"] {
            assert_eq!(role(name), None, "{name}");
        }
    }

    #[test]
    fn the_guess_matches_bones_by_what_they_are_for() {
        let mapping = guess(&source(), &target(), &Mesh::default());
        let find = |from: &str| mapping.pairs.iter().find(|(a, _)| a == from).map(|(_, b)| b.as_str());
        assert_eq!(find("b_pelvis"), Some("Hips"));
        assert_eq!(find("b_spine1"), Some("Spine"));
        assert_eq!(find("b_head"), Some("Head"));
        assert_eq!(find("b_l_thigh"), Some("LeftUpLeg"));
        assert_eq!(find("b_l_calf"), Some("LeftLeg"));
        assert_eq!(find("b_l_foot"), Some("LeftFoot"));
        assert_eq!(find("b_r_calf"), Some("RightLeg"));
        assert_eq!(find("b_l_thigh_helper"), None);
        assert_eq!(find("root"), None);
        // Of two toe bones the one nearer the root stands for the toe.
        let toes = skeleton(&[("toe_l", None, [0.0; 3])]);
        assert_eq!(guess(&toes, &target(), &Mesh::default()).pairs, vec![("toe_l".to_string(), "LeftToeBase".to_string())]);
        // The file form reads back.
        let text = mapping.to_text(&source());
        assert!(text.contains("# b_l_thigh_helper\n"));
        assert_eq!(Mapping::parse(&text).unwrap(), mapping);
        assert!(Mapping::parse("no equals sign").is_err());
    }

    #[test]
    fn a_mesh_lands_on_the_target_bones() {
        let (source, target) = (source(), target());
        // One vertex on each of: the pelvis, the middle of the left thigh (on the helper
        // bone), the middle of the bent left shin, and a point a little to the front of it.
        let mesh = Mesh {
            positions: vec![[0.0, 0.0, 2.0], [0.0, 0.2, 1.5], [0.4, 0.2, 1.0], [0.4, 0.2, 1.1]],
            normals: vec![[1.0, 0.0, 0.0]; 4],
            joints: vec![[1, 0, 0, 0, 0, 0, 0, 0], [7, 0, 0, 0, 0, 0, 0, 0], [5, 0, 0, 0, 0, 0, 0, 0], [5, 0, 0, 0, 0, 0, 0, 0]],
            weights: vec![[255, 0, 0, 0, 0, 0, 0, 0]; 4],
            parts: vec![Part { material: 0, node: 0, indices: vec![0, 1, 2, 1, 2, 3] }],
            ..Mesh::default()
        };
        let result = retarget(&mesh, &source, &target, &guess(&source, &target, &mesh)).unwrap();
        assert!((result.scale - 0.5).abs() < 0.03, "scale {}", result.scale);
        let near = |a: V3, b: V3, slack: f32| (0..3).all(|i| (a[i] - b[i]).abs() < slack);
        let p = &result.mesh.positions;
        assert!(near(p[0], [0.0, 0.0, 1.0], 1e-4), "{:?}", p[0]);
        // The thigh's middle, facing turned from +X to +Y: left is now at -X.
        assert!(near(p[1], [-0.1, 0.0, 0.75], 0.02), "{:?}", p[1]);
        // The shin was bent forward in the source and hangs straight down in the target.
        assert!(near(p[2], [-0.1, 0.0, 0.3], 0.03), "{:?}", p[2]);
        // What was in front of the bent shin (above it) is in front of the straight one (+Y).
        assert!(p[3][1] > p[2][1] + 0.02, "{:?} against {:?}", p[3], p[2]);
        // The front of the pelvis faced +X and now faces +Y.
        assert!(near(result.mesh.normals[0], [0.0, 1.0, 0.0], 1e-3), "{:?}", result.mesh.normals[0]);
        // Weights sit on the target bones; the helper's went to the thigh.
        let name = |v: usize| result.skeleton.bones[result.mesh.joints[v][0] as usize].name.as_str();
        assert_eq!((name(0), name(1), name(2)), ("Hips", "LeftUpLeg", "LeftLeg"));
        assert!(result.mesh.weights.iter().all(|w| w[0] == 255));
        // Only the bones in use and their ancestors are kept, parents first.
        let names: Vec<&str> = result.skeleton.bones.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["World", "Hips", "LeftUpLeg", "LeftLeg"]);
        assert!(result.skeleton.problems().is_empty());
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn mappings_that_cannot_work_are_refused_or_reported() {
        let (source, target) = (source(), target());
        let mesh = Mesh { positions: vec![[0.0; 3]], joints: vec![[0; 8]], weights: vec![[255, 0, 0, 0, 0, 0, 0, 0]], ..Mesh::default() };
        assert!(retarget(&mesh, &source, &target, &Mapping::default()).is_err());
        let odd = Mapping { pairs: vec![("b_pelvis".to_string(), "Hips".to_string()), ("nothing".to_string(), "Hips".to_string())] };
        let result = retarget(&mesh, &source, &target, &odd).unwrap();
        // One warning for the unknown name, one for the weighted root bone that has no mapping.
        assert_eq!((result.mapped, result.warnings.len()), (1, 2));
        // Everything follows the one mapped bone.
        assert_eq!(result.skeleton.bones.len(), 2);
    }

    #[test]
    fn the_best_turn_recovers_a_known_rotation() {
        let turn = unit([0.2, -0.3, 0.5, 0.7]);
        let from = [[1.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 3.0], [1.0, 1.0, 1.0], [-2.0, 0.5, 0.0]];
        let to: Vec<V3> = from.iter().map(|p| rotate(turn, *p).map(|v| v + 5.0)).collect();
        let found = best_turn(&from, &to);
        for p in from {
            let (a, b) = (rotate(found, p), rotate(turn, p));
            assert!(length(sub(a, b)) < 1e-4, "{a:?} {b:?}");
        }
    }

    #[test]
    fn thick_soles_are_stood_on_the_ground_without_changing_shape() {
        let skeleton = skeleton(&[
            ("Hips", None, [0.0, 0.0, 1.0]),
            ("Spine", Some(0), [0.0, 0.0, 1.4]),
            ("LeftUpLeg", Some(0), [-0.1, 0.0, 1.0]),
            ("LeftFoot", Some(2), [-0.1, 0.0, 0.1]),
            ("RightUpLeg", Some(0), [0.1, 0.0, 1.0]),
            ("RightFoot", Some(4), [0.1, 0.0, 0.1]),
        ]);
        // A sole 6 cm under the ground, the ankle, mid thigh, the hip line and the chest.
        let on = |bone: u16| [bone, 0, 0, 0, 0, 0, 0, 0];
        let mut mesh = Mesh {
            positions: vec![[-0.1, 0.1, -0.06], [-0.1, 0.0, 0.04], [-0.1, 0.0, 0.1], [-0.1, 0.0, 0.55], [-0.1, 0.0, 1.0], [0.0, 0.0, 1.4], [0.3, 0.0, 0.5]],
            joints: vec![on(3), on(3), on(3), on(2), on(2), on(1), on(1)],
            weights: vec![[255, 0, 0, 0, 0, 0, 0, 0]; 7],
            ..Mesh::default()
        };
        let done = ground(&mut mesh, &skeleton).unwrap();
        assert!((done.lift - 0.06).abs() < 1e-6 && (done.squeeze - 0.06 / 0.9).abs() < 1e-6, "{done:?}");
        let heights: Vec<f32> = mesh.positions.iter().map(|p| p[2]).collect();
        // Below the ankle everything rises together; the leg takes up the rest; the hip
        // line, the chest and a hand hanging at thigh height stay.
        for (got, want) in heights.iter().zip([0.0, 0.1, 0.16, 0.58, 1.0, 1.4, 0.5]) {
            assert!((got - want).abs() < 1e-5, "{heights:?}");
        }
        assert_eq!(ground(&mut mesh, &skeleton), None);
    }

    #[test]
    fn a_tilted_sole_is_laid_level_on_the_ground() {
        let skeleton = skeleton(&[
            ("Hips", None, [0.0, 0.0, 1.0]),
            ("Spine", Some(0), [0.0, 0.0, 1.4]),
            ("LeftUpLeg", Some(0), [-0.1, 0.0, 1.0]),
            ("LeftFoot", Some(2), [-0.1, 0.0, 0.1]),
            ("RightUpLeg", Some(0), [0.1, 0.0, 1.0]),
            ("RightFoot", Some(4), [0.1, 0.0, 0.1]),
        ]);
        // Two flat soles 30 cm long and 10 cm wide, toes down by a tenth, 5 cm too low.
        let mut mesh = Mesh::default();
        for (side, bone) in [(-0.1f32, 3u16), (0.1, 5)] {
            for i in 0..=15 {
                for j in 0..=5 {
                    let (x, y) = (side - 0.05 + j as f32 * 0.02, -0.08 + i as f32 * 0.02);
                    mesh.positions.push([x, y, -0.05 - 0.1 * y]);
                    mesh.joints.push([bone, 0, 0, 0, 0, 0, 0, 0]);
                    mesh.weights.push([255, 0, 0, 0, 0, 0, 0, 0]);
                }
            }
        }
        let done = ground(&mut mesh, &skeleton).unwrap();
        assert!((done.tilt - 0.1f32.atan().to_degrees()).abs() < 0.05, "{done:?}");
        let (low, high) = mesh.positions.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[2]), h.max(p[2])));
        assert!(low.abs() < 1e-5 && high < 5e-4, "the soles span {low} to {high}");
    }

    #[test]
    fn travel_is_scaled_by_the_legs_not_the_whole_body() {
        // The same body, but the source's legs are half as long again under the same trunk.
        let body = |leg: f32| {
            skeleton(&[
                ("Hips", None, [0.0, 0.0, leg]),
                ("Spine", Some(0), [0.0, 0.0, leg + 0.4]),
                ("Head", Some(1), [0.0, 0.0, leg + 0.8]),
                ("LeftUpLeg", Some(0), [-0.1, 0.0, leg]),
                ("LeftLeg", Some(3), [-0.1, 0.0, leg / 2.0]),
                ("LeftFoot", Some(4), [-0.1, 0.0, 0.0]),
                ("RightUpLeg", Some(0), [0.1, 0.0, leg]),
                ("RightLeg", Some(6), [0.1, 0.0, leg / 2.0]),
                ("RightFoot", Some(7), [0.1, 0.0, 0.0]),
            ])
        };
        let (source, target) = (body(1.2), body(0.8));
        let mapping = Mapping { pairs: target.bones.iter().map(|b| (b.name.clone(), b.name.clone())).collect() };
        let mesh = Mesh {
            positions: source.bones.iter().map(|b| b.world.position).collect(),
            joints: (0..source.bones.len()).map(|i| [i as u16, 0, 0, 0, 0, 0, 0, 0]).collect(),
            weights: vec![[255, 0, 0, 0, 0, 0, 0, 0]; source.bones.len()],
            parts: vec![Part { material: 0, node: 0, indices: vec![0, 1, 2] }],
            ..Mesh::default()
        };
        let moved = retarget(&mesh, &source, &target, &mapping).unwrap();
        assert!((moved.scale - 2.0 / 3.0).abs() > 0.05, "the whole-body scale {} is not the leg ratio", moved.scale);
        let still = [0.0, 0.0, 0.0, 1.0];
        let walk = Motion {
            name: "walk".to_string(),
            fps: 30.0,
            bones: vec![BoneKeys {
                bone: source.bones[0].controller_id,
                rotations: vec![(0, still), (10, still)],
                positions: vec![(0, [0.0, 0.0, 1.2]), (10, [0.0, 3.0, 0.9])],
            }],
        };
        let out = motions(&[walk], &source, &target, &moved);
        let hips = out[0].bones.iter().find(|k| k.bone == target.bones[0].controller_id).unwrap();
        let last = hips.positions.iter().find(|k| k.0 == 10).unwrap().1;
        assert!(length(sub(last, [0.0, 2.0, 0.6])) < 1e-3, "{last:?}");
    }

    #[test]
    fn a_clip_moves_with_the_mesh_onto_the_target() {
        use crate::skeleton::Transform;
        // The source is the target turned a quarter about Z, doubled, renamed. The same
        // clip, given in the source's terms, must come back as it was in the target's.
        let target = target();
        let quarter = [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2];
        let list: Vec<(String, Option<u32>, Transform)> = target
            .bones
            .iter()
            .map(|b| {
                let world = Transform {
                    rotation: unit(multiply(quarter, b.world.rotation)),
                    position: rotate(quarter, b.world.position).map(|v| v * 2.0),
                };
                (format!("src_{}", b.name), b.parent, world)
            })
            .collect();
        let source = Skeleton::from_world(&list).unwrap();
        let mapping = Mapping { pairs: target.bones.iter().map(|b| (format!("src_{}", b.name), b.name.clone())).collect() };
        let mesh = Mesh {
            positions: source.bones.iter().map(|b| b.world.position).collect(),
            joints: (0..source.bones.len()).map(|i| [i as u16, 0, 0, 0, 0, 0, 0, 0]).collect(),
            weights: vec![[255, 0, 0, 0, 0, 0, 0, 0]; source.bones.len()],
            parts: vec![Part { material: 0, node: 0, indices: vec![0, 1, 2] }],
            ..Mesh::default()
        };
        let moved = retarget(&mesh, &source, &target, &mapping).unwrap();

        // The clip in the target's terms: the left knee bends, the hips rise and turn.
        let about_x = |degrees: f32| {
            let (s, c) = (degrees.to_radians() / 2.0).sin_cos();
            [s, 0.0, 0.0, c]
        };
        let about_z = |degrees: f32| {
            let (s, c) = (degrees.to_radians() / 2.0).sin_cos();
            [0.0, 0.0, s, c]
        };
        let bone = |name: &str| target.bones.iter().position(|b| b.name == name).unwrap();
        let wanted: Vec<(usize, Vec<(u16, [f32; 4])>)> = vec![
            (bone("LeftLeg"), vec![(0, about_x(0.0)), (10, about_x(60.0))]),
            (bone("Hips"), vec![(0, about_z(0.0)), (10, about_z(30.0))]),
        ];
        let rise: Vec<(u16, V3)> = vec![(0, [0.0, 0.0, 1.0]), (10, [0.0, 0.5, 1.2])];
        // In the source's terms: a bone under a bone keeps its keys; the root's own keys
        // carry the quarter turn, and lengths are doubled.
        let mut clip = Motion { name: "bend".to_string(), fps: 30.0, bones: Vec::new() };
        for (t, keys) in &wanted {
            let mut track = BoneKeys { bone: source.bones[*t].controller_id, rotations: keys.clone(), positions: Vec::new() };
            if target.bones[*t].name == "Hips" {
                track.positions = rise.iter().map(|(f, p)| (*f, p.map(|v| v * 2.0))).collect();
            }
            clip.bones.push(track);
        }
        let out = motions(&[clip], &source, &target, &moved);
        assert_eq!(out.len(), 1);
        for (t, keys) in &wanted {
            let track = out[0].bones.iter().find(|k| k.bone == target.bones[*t].controller_id).expect("the bone has a track");
            for (frame, want) in keys {
                let got = track.rotations.iter().find(|k| k.0 == *frame).unwrap().1;
                let same = (0..4).map(|n| got[n] * want[n]).sum::<f32>().abs();
                assert!(same > 0.9999, "{} frame {frame}: {got:?} is not {want:?}", target.bones[*t].name);
            }
        }
        let hips = out[0].bones.iter().find(|k| k.bone == target.bones[bone("Hips")].controller_id).unwrap();
        for (frame, want) in &rise {
            let got = hips.positions.iter().find(|k| k.0 == *frame).unwrap().1;
            assert!(length(sub(got, *want)) < 1e-3, "frame {frame}: {got:?} is not {want:?}");
        }
        // A bone without keys of its own stays at rest on its parent.
        let spine = out[0].bones.iter().find(|k| k.bone == target.bones[bone("Spine")].controller_id).unwrap();
        assert!(spine.rotations.iter().all(|k| (k.1[3].abs() - 1.0).abs() < 1e-4));
    }

    #[test]
    fn a_spine_that_runs_on_into_the_neck_and_head_is_split_at_the_shoulders() {
        // Seven "spine" bones, as one common rig numbers them: four for the trunk, two for
        // the neck, one for the head, with a control bone named head at the same place.
        let rig = skeleton(&[
            ("root", None, [0.0, 0.0, 0.0]),
            ("DEF-spine", Some(0), [0.0, 0.0, 1.0]),
            ("DEF-spine.001", Some(1), [0.0, 0.0, 1.1]),
            ("DEF-spine.002", Some(2), [0.0, 0.0, 1.2]),
            ("DEF-spine.003", Some(3), [0.0, 0.0, 1.3]),
            ("DEF-spine.004", Some(4), [0.0, 0.0, 1.5]),
            ("DEF-spine.005", Some(5), [0.0, 0.0, 1.55]),
            ("DEF-spine.006", Some(6), [0.0, 0.0, 1.6]),
            ("head", Some(0), [0.0, 0.0, 1.6]),
            ("DEF-shoulder.L", Some(0), [0.02, 0.0, 1.45]),
            ("DEF-shoulder.R", Some(0), [-0.02, 0.0, 1.45]),
        ]);
        let parts: Vec<&str> = roles(&rig).iter().map(|r| r.map_or("-", |r| r.part)).collect();
        assert_eq!(parts, ["-", "spine", "spine", "spine", "spine", "neck", "neck", "head", "head", "shoulder", "shoulder"]);
        // A skeleton whose spine stops below the shoulders is left as its names say.
        let plain = target();
        assert_eq!(roles(&plain).iter().filter(|r| r.is_some_and(|r| r.part == "neck")).count(), 0);
    }

    #[test]
    fn bones_that_only_steer_are_left_out_and_a_spine_can_stand_in_for_hips() {
        // A control bone named hips sits mid-trunk and holds nothing; the trunk's own
        // bones are a spine of three, the first at the pelvis.
        let rig = skeleton(&[
            ("root", None, [0.0, 0.0, 0.0]),
            ("hips", Some(0), [0.0, 0.0, 1.3]),
            ("DEF-spine", Some(0), [0.0, 0.0, 1.0]),
            ("DEF-spine.001", Some(2), [0.0, 0.0, 1.2]),
            ("DEF-spine.002", Some(3), [0.0, 0.0, 1.4]),
            ("DEF-thigh.L", Some(2), [-0.1, 0.0, 1.0]),
        ]);
        let mesh = Mesh {
            positions: vec![[0.0; 3]; 4],
            joints: vec![[2, 0, 0, 0, 0, 0, 0, 0], [3, 0, 0, 0, 0, 0, 0, 0], [4, 0, 0, 0, 0, 0, 0, 0], [5, 0, 0, 0, 0, 0, 0, 0]],
            weights: vec![[255, 0, 0, 0, 0, 0, 0, 0]; 4],
            ..Mesh::default()
        };
        let mapping = guess(&rig, &target(), &mesh);
        let to = |name: &str| mapping.pairs.iter().find(|p| p.0 == name).map(|p| p.1.as_str());
        assert_eq!(to("hips"), None);
        assert_eq!(to("DEF-spine"), Some("Hips"));
        assert_eq!(to("DEF-spine.001"), Some("Spine"));
        assert_eq!(to("DEF-spine.002"), Some("Spine1"));
        assert_eq!(to("DEF-thigh.L"), Some("LeftUpLeg"));
        // Without weights to go by, names alone decide.
        assert_eq!(guess(&rig, &target(), &Mesh::default()).pairs.iter().find(|p| p.0 == "hips").map(|p| p.1.as_str()), Some("Hips"));
    }
}
