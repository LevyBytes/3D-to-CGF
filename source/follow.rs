//! Helper bones that follow other bones.
//!
//! A skeleton can hold bones that no clip from another skeleton keys: muscle bones, say,
//! that the skeleton's own clips key on every frame. Their keys there follow rules of the
//! rig that made them: a bone sits at a fixed place under its parent, or slides with other
//! bones; it keeps one of its own lines pointed at another bone, with a second line held
//! toward lines fixed in nearby bones; or it stays as its parent has it. This module works
//! those rules out from the skeleton's own clips (`learn`), scores each against the frames
//! it came from, and keys the helper bones by them in a clip that lacks them (`apply`).
//!
//! Where no exact rule fits, a bone's place or turn is taken from the example frames whose
//! pose of a nearby joint is closest, when leaving each clip out in turn shows that this
//! predicts the clip left out better than keeping the bone still.

use crate::anim::{BoneKeys, Motion};
use crate::footing::{pose, tracks};
use crate::skeleton::{conjugate, multiply, rotate, rotation_from_axes, unit, Skeleton, Transform};

type V3 = [f32; 3];
type Quat = [f32; 4];

const IDENTITY: Quat = [0.0, 0.0, 0.0, 1.0];
/// How close in pose (radians) an example frame must be to count fully.
const NEAR: f32 = 0.436;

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
/// The angle between two rotations, in radians.
fn apart(a: Quat, b: Quat) -> f32 {
    let d: f32 = (0..4).map(|k| a[k] * b[k]).sum();
    2.0 * d.abs().min(1.0).acos()
}
fn between_lines(a: V3, b: V3) -> f32 {
    dot(a, b).clamp(-1.0, 1.0).acos()
}
/// The rotation whose x points along `aim` and whose y leans toward `up`.
fn basis(aim: V3, up: V3) -> Option<Quat> {
    let x = direction(aim)?;
    let z = direction(cross(x, up))?;
    Some(unit(rotation_from_axes(x, cross(z, x), z)))
}
/// The shortest turn that takes one direction onto another.
fn shortest(from: V3, to: V3) -> Quat {
    let (c, axis) = (dot(from, to), cross(from, to));
    if c < -0.999_999 {
        let other = if from[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let a = direction(cross(from, other)).unwrap_or([0.0, 0.0, 1.0]);
        return [a[0], a[1], a[2], 0.0];
    }
    unit([axis[0], axis[1], axis[2], 1.0 + c])
}
/// A weighted middle of rotations.
fn middle(turns: impl Iterator<Item = (Quat, f32)>) -> Quat {
    let mut sum = [0.0f32; 4];
    let mut first: Option<Quat> = None;
    for (q, w) in turns {
        let lead = *first.get_or_insert(q);
        let sign = if (0..4).map(|k| lead[k] * q[k]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
        for k in 0..4 {
            sum[k] += sign * w * q[k];
        }
    }
    if sum.iter().all(|v| v.abs() < 1e-9) {
        return IDENTITY;
    }
    unit(sum)
}
fn local_of(above: &Transform, at: &Transform) -> Transform {
    Transform { rotation: unit(multiply(conjugate(above.rotation), at.rotation)), position: rotate(conjugate(above.rotation), sub(at.position, above.position)) }
}
#[cfg(test)]
fn world_of(above: &Transform, local: &Transform) -> Transform {
    Transform { rotation: unit(multiply(above.rotation, local.rotation)), position: add(above.position, rotate(above.rotation, local.position)) }
}
/// The value below which `share` of the numbers lie.
fn percentile(values: &[f32], share: f32) -> f32 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.get(((sorted.len() as f32 - 1.0) * share).round() as usize).copied().unwrap_or(0.0)
}
/// Solve a small set of equations by elimination. `a` is n rows of n numbers.
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for col in 0..n {
        let pivot = (col..n).max_by(|&x, &y| a[x][col].abs().total_cmp(&a[y][col].abs()))?;
        if a[pivot][col].abs() < 1e-9 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        for row in 0..n {
            if row != col {
                let f = a[row][col] / a[col][col];
                for k in col..n {
                    a[row][k] -= f * a[col][k];
                }
                b[row] -= f * b[col];
            }
        }
    }
    Some((0..n).map(|k| b[k] / a[k][k]).collect())
}
/// The numbers that best fit rows of `x . row = y` (least squares).
fn fit(rows: &[(Vec<f64>, f64)]) -> Option<Vec<f64>> {
    let n = rows.first()?.0.len();
    let mut a = vec![vec![0.0f64; n]; n];
    let mut b = vec![0.0f64; n];
    for (row, y) in rows {
        for i in 0..n {
            b[i] += row[i] * y;
            for j in 0..n {
                a[i][j] += row[i] * row[j];
            }
        }
    }
    solve(a, b)
}

/// Where a helper bone sits under its parent.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    Fixed(V3),
    /// A fixed point plus shares of other bones' places, all seen under the parent.
    Mix { base: V3, shares: Vec<(usize, f32)> },
    /// From example frames: how a joint is turned under the parent, and the place then.
    Examples { driver: usize, frames: Vec<(Quat, V3)> },
}

/// How a helper bone is turned.
#[derive(Debug, Clone, PartialEq)]
pub enum Turn {
    /// As its parent has it.
    Fixed(Quat),
    /// Its own `line` points at `target`; its own `second` line leans toward the sum of
    /// lines fixed in other bones.
    Aim { target: usize, line: V3, second: V3, up: Vec<(usize, V3)>, rest: Quat },
    /// Its own `line` points at `target`, by the shortest turn from `rest` under the parent.
    AimShortest { target: usize, line: V3, rest: Quat },
    Examples { driver: usize, frames: Vec<(Quat, Quat)> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub bone: usize,
    pub place: Place,
    pub turn: Turn,
}

/// The rules worked out for a skeleton's helper bones, and a line of text on each.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Learned {
    pub rules: Vec<Rule>,
    pub notes: Vec<String>,
}

struct Frame {
    clip: usize,
    world: Vec<Transform>,
}

/// Work out rules for the bones of `own` that are not `real` (bones a clip from elsewhere
/// keys) from the skeleton's own clips, which key them. A bone that only swings on its own
/// joint (it points at a bone under it, as a toe does) is left alone, with the bones under it.
pub fn learn(own: &Skeleton, real: &[bool], clips: &[Motion]) -> Learned {
    let count = own.bones.len();
    let parent = |b: usize| own.bones[b].parent.map(|p| p as usize);
    let under = |mut b: usize, above: usize| loop {
        match parent(b) {
            Some(p) if p == above => return true,
            Some(p) => b = p,
            None => return false,
        }
    };
    // Example frames, and for each bone the frames of clips that key it.
    let mut frames: Vec<Frame> = Vec::new();
    let mut keyed: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (clip, motion) in clips.iter().enumerate() {
        let tr = tracks(own, motion);
        let Some(last) = motion.bones.iter().flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0))).max() else { continue };
        let step = (last / 24).max(1);
        for f in (0..=last).step_by(step as usize) {
            for b in (0..count).filter(|&b| tr[b].is_some_and(|k| !k.rotations.is_empty() || !k.positions.is_empty())) {
                keyed[b].push(frames.len());
            }
            frames.push(Frame { clip, world: pose(own, &tr, f as f32) });
        }
    }
    let has_real_under = |b: usize| (0..count).any(|c| real[c] && under(c, b));
    let helper: Vec<bool> = (0..count).map(|b| !real[b] && parent(b).is_some() && keyed[b].len() >= 8 && !has_real_under(b)).collect();
    let real_above = |mut b: usize, most: usize| {
        let mut out = Vec::new();
        loop {
            if real[b] && !out.contains(&b) {
                out.push(b);
            }
            match parent(b) {
                Some(p) if out.len() < most => b = p,
                _ => return out,
            }
        }
    };

    // How many bones hang under each bone.
    let mut below = vec![0usize; count];
    for b in 0..count {
        let mut up = parent(b);
        while let Some(p) = up {
            below[p] += 1;
            up = parent(p);
        }
    }
    let mut out = Learned::default();
    let mut joint = vec![false; count];
    for h in (0..count).filter(|&h| helper[h]) {
        let p = parent(h).expect("helpers have parents");
        if joint[p] {
            joint[h] = true;
            continue;
        }
        let used = &keyed[h];
        let locals: Vec<Transform> = used.iter().map(|&f| local_of(&frames[f].world[p], &frames[f].world[h])).collect();
        let centre = scale(locals.iter().fold([0.0; 3], |s, l| add(s, l.position)), 1.0 / locals.len() as f32);
        let slide = locals.iter().map(|l| length(sub(l.position, centre))).fold(0.0, f32::max);
        let rest = middle(locals.iter().map(|l| (l.rotation, 1.0)));
        let free = locals.iter().map(|l| apart(l.rotation, rest)).fold(0.0, f32::max);
        // Score of a guess against a frame: how far a point 10 cm out on the bone is off.
        let off = |place: V3, turn: Quat, l: &Transform| length(sub(place, l.position)) + 0.1 * apart(turn, l.rotation);
        let still: Vec<f32> = locals.iter().map(|l| off(centre, rest, l)).collect();
        // Joints near the bone, to look for what drives it.
        let mut near = real_above(h, 3);
        // Not a bone that hangs off the body alone (a camera, a weapon mount), and not one
        // on the body's other side.
        let side = |b: usize| own.bones[b].world.position[0];
        let other_side = |b: usize| side(b) * side(h) < 0.0 && side(b).abs() > 0.05 && side(h).abs() > 0.05;
        for b in (0..count).filter(|&b| real[b] && !other_side(b)) {
            if near.iter().take(3).any(|&a| parent(b) == Some(a) || parent(b).and_then(parent) == Some(a)) && !near.contains(&b) {
                near.push(b);
            }
        }
        // From example frames, leaving each clip out in turn.
        let examples = |driver: usize| -> Option<(Vec<Quat>, f32)> {
            let keys: Vec<Quat> = used.iter().map(|&f| unit(multiply(conjugate(frames[f].world[p].rotation), frames[f].world[driver].rotation))).collect();
            if keys.iter().map(|k| apart(*k, keys[0])).fold(0.0, f32::max) < 0.05 {
                return None;
            }
            let mut errors = Vec::with_capacity(keys.len());
            for i in 0..keys.len() {
                let others: Vec<(usize, f32)> = (0..keys.len()).filter(|&j| frames[used[j]].clip != frames[used[i]].clip).map(|j| (j, (-(apart(keys[i], keys[j]) / NEAR).powi(2)).exp() + 1e-9)).collect();
                if others.is_empty() {
                    return None;
                }
                let all: f32 = others.iter().map(|o| o.1).sum();
                let place = scale(others.iter().fold([0.0; 3], |s, (j, w)| add(s, scale(locals[*j].position, *w))), 1.0 / all);
                let turn = middle(others.iter().map(|(j, w)| (locals[*j].rotation, *w)));
                errors.push(off(place, turn, &locals[i]));
            }
            Some((keys, errors.iter().sum::<f32>() / errors.len() as f32))
        };
        let still_mean = still.iter().sum::<f32>() / still.len() as f32;
        // A driver is a joint of a chain near the bone: not one that hangs off the body
        // alone (a camera, a weapon mount), nor one far away that happens to move in step.
        let close = |d: usize| length(sub(own.bones[d].world.position, own.bones[h].world.position)) < 0.6;
        let mut tried: Vec<(usize, Vec<Quat>, f32)> = near.iter().filter(|&&d| d != p && below[d] >= 3 && close(d)).filter_map(|&d| examples(d).map(|(keys, e)| (d, keys, e))).collect();
        // Of drivers that predict about as well, the one with most bones under it.
        let least = tried.iter().map(|t| t.2).fold(f32::MAX, f32::min);
        tried.retain(|t| t.2 <= least * 1.2 && t.2 < 0.7 * still_mean);
        let best_examples = tried.into_iter().max_by_key(|t| below[t.0]);

        // Turn.
        let mut note = format!("{}: ", own.bones[h].name);
        let mut turn = Turn::Fixed(rest);
        let mut turn_note = format!("turn fixed ({:.1} deg)", free.to_degrees());
        if free > 0.0175 {
            // The bone the helper points one of its own lines at most steadily.
            let mut aim: Option<(f32, usize, V3)> = None;
            for t in (0..count).filter(|&t| t != h && t != p && (real[t] || helper[t])) {
                let mut lines = Vec::with_capacity(used.len());
                for &f in used {
                    let w = &frames[f].world;
                    match direction(sub(w[t].position, w[h].position)).filter(|_| length(sub(w[t].position, w[h].position)) > 0.02) {
                        Some(d) => lines.push(rotate(conjugate(w[h].rotation), d)),
                        None => break,
                    }
                }
                if lines.len() < used.len() {
                    continue;
                }
                let Some(mean) = direction(lines.iter().fold([0.0; 3], |s, l| add(s, *l))) else { continue };
                let spread = lines.iter().map(|l| between_lines(*l, mean)).fold(0.0, f32::max);
                // Bones that share a place are pointed at equally well: the joint with the
                // most bones under it is the one meant.
                let better = match &aim {
                    None => true,
                    Some(a) if (spread - a.0).abs() < 0.004 => below[t] > below[a.1],
                    Some(a) => spread < a.0,
                };
                if better {
                    aim = Some((spread, t, mean));
                }
            }
            match aim {
                Some((_, t, _)) if under(t, h) => {
                    joint[h] = true;
                    continue;
                }
                Some((spread, t, line)) if spread < 0.122 => {
                    // Roll: a second own line toward lines fixed in nearby joints.
                    let axis = (0..3).min_by(|&a, &b| line[a].abs().total_cmp(&line[b].abs())).unwrap_or(1);
                    let mut second = [0.0; 3];
                    second[axis] = 1.0;
                    let second = direction(sub(second, scale(line, dot(second, line)))).unwrap_or(second);
                    let own_basis = basis(line, second).unwrap_or(IDENTITY);
                    let mut ups = real_above(h, 3);
                    for b in real_above(if real[t] { t } else { parent(t).unwrap_or(t) }, 3) {
                        if !ups.contains(&b) {
                            ups.push(b);
                        }
                    }
                    let mut best: Option<(f32, f32, Turn)> = None;
                    let mut consider = |errors: Vec<f32>, turn: Turn| {
                        let (most, worst) = (percentile(&errors, 0.9), errors.iter().cloned().fold(0.0, f32::max));
                        if best.as_ref().is_none_or(|b| most < b.0 - 0.005) {
                            best = Some((most, worst, turn));
                        }
                    };
                    // The shortest turn from the middle direction under the parent.
                    let rest_line = rotate(rest, line);
                    let errors = used
                        .iter()
                        .zip(&locals)
                        .map(|(&f, l)| {
                            let w = &frames[f].world;
                            let to = direction(rotate(conjugate(w[p].rotation), sub(w[t].position, w[h].position))).unwrap_or(rest_line);
                            apart(unit(multiply(shortest(rest_line, to), rest)), l.rotation)
                        })
                        .collect();
                    consider(errors, Turn::AimShortest { target: t, line, rest });
                    for (n, &a) in ups.iter().enumerate() {
                        for &b in &ups[n..] {
                            let pair: Vec<usize> = if a == b { vec![a] } else { vec![a, b] };
                            let mut rows = Vec::with_capacity(used.len() * 3);
                            for &f in used {
                                let w = &frames[f].world;
                                let up = rotate(w[h].rotation, second);
                                for k in 0..3 {
                                    let mut row = Vec::with_capacity(pair.len() * 3);
                                    for &bone in &pair {
                                        for c in 0..3 {
                                            let mut e = [0.0; 3];
                                            e[c] = 1.0;
                                            row.push(rotate(w[bone].rotation, e)[k] as f64);
                                        }
                                    }
                                    rows.push((row, up[k] as f64));
                                }
                            }
                            let Some(found) = fit(&rows) else { continue };
                            let up: Vec<(usize, V3)> = pair.iter().enumerate().map(|(i, &bone)| (bone, [found[i * 3] as f32, found[i * 3 + 1] as f32, found[i * 3 + 2] as f32])).collect();
                            let errors = used
                                .iter()
                                .map(|&f| {
                                    let w = &frames[f].world;
                                    let toward = up.iter().fold([0.0; 3], |s, (bone, v)| add(s, rotate(w[*bone].rotation, *v)));
                                    match basis(sub(w[t].position, w[h].position), toward) {
                                        Some(b) => apart(unit(multiply(b, conjugate(own_basis))), w[h].rotation),
                                        None => std::f32::consts::PI,
                                    }
                                })
                                .collect();
                            consider(errors, Turn::Aim { target: t, line, second, up, rest });
                        }
                    }
                    if best.as_ref().is_some_and(|b| b.0 > 0.5) {
                        // Its own clips flip it about its line: no roll rule holds. Take
                        // the shortest turn from where the mesh was bound to it.
                        turn = Turn::AimShortest { target: t, line, rest: own.bones[h].local.rotation };
                        turn_note = format!("points at {} (within {:.1} deg), roll by the shortest turn from its rest (its own clips flip it about its line)", own.bones[t].name, spread.to_degrees());
                    } else if let Some((most, worst, found)) = best {
                        turn_note = format!(
                            "points at {} (within {:.1} deg), roll {} leaves {:.1} deg in 9 of 10 frames, {:.1} at worst",
                            own.bones[t].name,
                            spread.to_degrees(),
                            match &found {
                                Turn::Aim { up, .. } => format!("toward {}", up.iter().map(|u| own.bones[u.0].name.as_str()).collect::<Vec<_>>().join(" and ")),
                                _ => "by the shortest turn".to_string(),
                            },
                            most.to_degrees(),
                            worst.to_degrees()
                        );
                        turn = found;
                    }
                }
                _ => {
                    if let Some((driver, keys, e)) = &best_examples {
                        turn = Turn::Examples { driver: *driver, frames: keys.iter().zip(&locals).map(|(k, l)| (*k, l.rotation)).collect() };
                        turn_note = format!("turn from example frames by {} ({:.1} mm off a clip left out, {:.1} mm kept still)", own.bones[*driver].name, e * 1000.0, still_mean * 1000.0);
                    } else {
                        turn_note = format!("turn kept still: no rule found (turns up to {:.1} deg in its own clips)", free.to_degrees());
                    }
                }
            }
        }

        // Place.
        let mut place = Place::Fixed(centre);
        let mut place_note = "place fixed".to_string();
        if slide > 0.001 {
            let mut others = near.clone();
            if let Turn::Aim { target, .. } | Turn::AimShortest { target, .. } = &turn {
                if !others.contains(target) && real[*target] {
                    others.push(*target);
                }
            }
            others.retain(|&b| b != p);
            let seen = |b: usize, f: usize| rotate(conjugate(frames[f].world[p].rotation), sub(frames[f].world[b].position, frames[f].world[p].position));
            let mut best: Option<(f32, V3, Vec<(usize, f32)>)> = None;
            for (n, &a) in others.iter().enumerate() {
                for &b in &others[n..] {
                    let pair: Vec<usize> = if a == b { vec![a] } else { vec![a, b] };
                    let mut rows = Vec::with_capacity(used.len() * 3);
                    for (&f, l) in used.iter().zip(&locals) {
                        for k in 0..3 {
                            let mut row = vec![0.0f64; 3];
                            row[k] = 1.0;
                            row.extend(pair.iter().map(|&bone| seen(bone, f)[k] as f64));
                            rows.push((row, l.position[k] as f64));
                        }
                    }
                    let Some(found) = fit(&rows) else { continue };
                    let base = [found[0] as f32, found[1] as f32, found[2] as f32];
                    let shares: Vec<(usize, f32)> = pair.iter().enumerate().map(|(i, &bone)| (bone, found[3 + i] as f32)).collect();
                    let worst = used.iter().zip(&locals).map(|(&f, l)| length(sub(shares.iter().fold(base, |s, (bone, share)| add(s, scale(seen(*bone, f), *share))), l.position))).fold(0.0, f32::max);
                    if best.as_ref().is_none_or(|x| worst < x.0 - 0.0002) {
                        best = Some((worst, base, shares));
                    }
                }
            }
            match (best, &best_examples) {
                (Some((worst, base, shares)), _) if worst < 0.0015 => {
                    place_note = format!("place slides {:.0} mm with {} (within {:.1} mm)", slide * 1000.0, shares.iter().map(|s| format!("{:.2} of {}", s.1, own.bones[s.0].name)).collect::<Vec<_>>().join(" and "), worst * 1000.0);
                    place = Place::Mix { base, shares };
                }
                (_, Some((driver, keys, e))) => {
                    place_note = format!("place slides {:.0} mm, from example frames by {} ({:.1} mm off a clip left out, {:.1} mm kept still)", slide * 1000.0, own.bones[*driver].name, e * 1000.0, still_mean * 1000.0);
                    place = Place::Examples { driver: *driver, frames: keys.iter().zip(&locals).map(|(k, l)| (*k, l.position)).collect() };
                }
                _ => place_note = format!("place kept still: no rule found (slides {:.0} mm in its own clips)", slide * 1000.0),
            }
        }
        note.push_str(&place_note);
        note.push_str("; ");
        note.push_str(&turn_note);
        out.notes.push(note);
        out.rules.push(Rule { bone: h, place, turn });
    }
    out
}

/// A copy of a clip with the helper bones keyed by their rules on every `step`th frame and
/// the last. Keys the clip already has for those bones are replaced.
pub fn apply(own: &Skeleton, learned: &Learned, motion: &Motion, step: u16) -> Motion {
    let Some(last) = motion.bones.iter().flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0))).max() else { return motion.clone() };
    if learned.rules.is_empty() {
        return motion.clone();
    }
    let tr = tracks(own, motion);
    let rule_of: Vec<Option<usize>> = {
        let mut map = vec![None; own.bones.len()];
        for (n, rule) in learned.rules.iter().enumerate() {
            map[rule.bone] = Some(n);
        }
        map
    };
    let mut keys: Vec<BoneKeys> = learned.rules.iter().map(|r| BoneKeys { bone: own.bones[r.bone].controller_id, rotations: Vec::new(), positions: Vec::new() }).collect();
    let mut at: Vec<u16> = (0..=last).step_by(step.max(1) as usize).collect();
    if at.last() != Some(&last) {
        at.push(last);
    }

    struct Solver<'a> {
        own: &'a Skeleton,
        rules: &'a [Rule],
        rule_of: &'a [Option<usize>],
        world: Vec<Transform>,
        places: Vec<Option<V3>>,
        done: Vec<Option<Transform>>,
        depth: usize,
    }
    impl Solver<'_> {
        fn above(&mut self, bone: usize) -> Transform {
            match self.own.bones[bone].parent {
                Some(p) => self.bone(p as usize),
                None => Transform { rotation: IDENTITY, position: [0.0; 3] },
            }
        }
        fn bone(&mut self, bone: usize) -> Transform {
            match self.rule_of[bone] {
                Some(n) => self.solve(n),
                None => self.world[bone].clone(),
            }
        }
        fn weighted<T: Copy>(frames: &[(Quat, T)], key: Quat) -> Vec<(T, f32)> {
            frames.iter().map(|(k, v)| (*v, (-(apart(key, *k) / NEAR).powi(2)).exp() + 1e-9)).collect()
        }
        /// Where a bone is, without needing how it is turned.
        fn place(&mut self, bone: usize) -> V3 {
            let Some(n) = self.rule_of[bone] else { return self.world[bone].position };
            if let Some(known) = self.places[n] {
                return known;
            }
            if self.depth > 12 {
                return self.world[bone].position;
            }
            self.depth += 1;
            let above = self.above(bone);
            let rules = self.rules;
            let local = match &rules[n].place {
                Place::Fixed(at) => *at,
                Place::Mix { base, shares } => shares.iter().fold(*base, |s, (other, share)| {
                    let seen = rotate(conjugate(above.rotation), sub(self.place(*other), above.position));
                    add(s, scale(seen, *share))
                }),
                Place::Examples { driver, frames } => {
                    let key = unit(multiply(conjugate(above.rotation), self.bone(*driver).rotation));
                    let near = Self::weighted(frames, key);
                    let all: f32 = near.iter().map(|n| n.1).sum();
                    scale(near.iter().fold([0.0; 3], |s, (v, w)| add(s, scale(*v, *w))), 1.0 / all)
                }
            };
            self.depth -= 1;
            let found = add(above.position, rotate(above.rotation, local));
            self.places[n] = Some(found);
            found
        }
        fn solve(&mut self, n: usize) -> Transform {
            if let Some(known) = &self.done[n] {
                return known.clone();
            }
            let rules = self.rules;
            let bone = rules[n].bone;
            let above = self.above(bone);
            let position = self.place(bone);
            let rotation = match &rules[n].turn {
                Turn::Fixed(rest) => unit(multiply(above.rotation, *rest)),
                Turn::Aim { target, line, second, up, rest } => {
                    let toward = up.iter().fold([0.0; 3], |s, (other, v)| add(s, rotate(self.world[*other].rotation, *v)));
                    let aim = sub(self.place(*target), position);
                    match (basis(aim, toward), basis(*line, *second)) {
                        (Some(a), Some(b)) => unit(multiply(a, conjugate(b))),
                        _ => unit(multiply(above.rotation, *rest)),
                    }
                }
                Turn::AimShortest { target, line, rest } => {
                    let rest_line = rotate(*rest, *line);
                    let to = direction(rotate(conjugate(above.rotation), sub(self.place(*target), position))).unwrap_or(rest_line);
                    unit(multiply(above.rotation, multiply(shortest(rest_line, to), *rest)))
                }
                Turn::Examples { driver, frames } => {
                    let key = unit(multiply(conjugate(above.rotation), self.bone(*driver).rotation));
                    unit(multiply(above.rotation, middle(Self::weighted(frames, key).into_iter())))
                }
            };
            let found = Transform { rotation, position };
            self.done[n] = Some(found.clone());
            found
        }
    }

    for &frame in &at {
        let mut solver = Solver { own, rules: &learned.rules, rule_of: &rule_of, world: pose(own, &tr, frame as f32), places: vec![None; learned.rules.len()], done: vec![None; learned.rules.len()], depth: 0 };
        for n in 0..learned.rules.len() {
            let found = solver.solve(n);
            let above = solver.above(learned.rules[n].bone);
            let local = local_of(&above, &found);
            keys[n].rotations.push((frame, local.rotation));
            if frame == 0 || !matches!(learned.rules[n].place, Place::Fixed(_)) {
                keys[n].positions.push((frame, local.position));
            }
        }
    }
    let mut out = motion.clone();
    out.bones.retain(|b| !keys.iter().any(|k| k.bone == b.bone));
    out.bones.extend(keys);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn_x(degrees: f32) -> Quat {
        let (s, c) = (degrees.to_radians() * 0.5).sin_cos();
        [s, 0.0, 0.0, c]
    }

    /// A leg of two joints with a muscle between them: a top bone under the thigh and a
    /// bottom bone under the shin that point at each other, and a marker under the root
    /// that slides to stay half way out to the knee.
    fn leg() -> Skeleton {
        let at = |position: V3| Transform { rotation: IDENTITY, position };
        Skeleton::from_world(&[
            ("root".to_string(), None, at([0.0; 3])),
            ("thigh".to_string(), Some(0), at([0.0, 0.0, 1.0])),
            ("shin".to_string(), Some(1), at([0.0, 0.0, 0.5])),
            ("muscle_top".to_string(), Some(1), at([0.0, -0.1, 0.8])),
            ("muscle_bottom".to_string(), Some(2), at([0.0, -0.1, 0.3])),
            ("belly".to_string(), Some(0), at([0.0, -0.1, 0.55])),
        ])
        .unwrap()
    }

    /// The leg's own clip: the knee bends, and the muscle bones are keyed as their rig has them.
    fn own_clip(own: &Skeleton, name: &str, bends: &[f32], thigh: f32) -> Motion {
        let id = |n: usize| own.bones[n].controller_id;
        let mut keys: Vec<BoneKeys> = (1..6).map(|n| BoneKeys { bone: id(n), rotations: Vec::new(), positions: Vec::new() }).collect();
        let ground = Transform { rotation: IDENTITY, position: [0.0; 3] };
        for (f, bend) in bends.iter().enumerate() {
            let thigh_w = Transform { rotation: turn_x(thigh + f as f32 * 2.0), position: [0.0, 0.0, 1.0] };
            let f = f as u16;
            let shin_w = world_of(&thigh_w, &Transform { rotation: turn_x(*bend), position: own.bones[2].local.position });
            let top = add(thigh_w.position, rotate(thigh_w.rotation, own.bones[3].local.position));
            let bottom = add(shin_w.position, rotate(shin_w.rotation, own.bones[4].local.position));
            // Top and bottom share a turn: x along the muscle, y toward the thigh's y.
            let along = basis(sub(bottom, top), rotate(thigh_w.rotation, [0.0, 1.0, 0.0])).unwrap();
            let back = unit(multiply(along, [0.0, 0.0, 1.0, 0.0]));
            let belly = add(scale(shin_w.position, 0.5), [0.0, -0.1, 0.3]);
            keys[0].rotations.push((f, thigh_w.rotation));
            keys[1].rotations.push((f, turn_x(*bend)));
            for (slot, above, world) in [(2, &thigh_w, Transform { rotation: along, position: top }), (3, &shin_w, Transform { rotation: back, position: bottom }), (4, &ground, Transform { rotation: IDENTITY, position: belly })] {
                let local = local_of(above, &world);
                keys[slot].rotations.push((f, local.rotation));
                keys[slot].positions.push((f, local.position));
            }
        }
        Motion { name: name.to_string(), fps: 30.0, bones: keys }
    }

    #[test]
    fn muscle_bones_are_keyed_as_the_skeletons_own_clips_key_them() {
        let own = leg();
        let real = [true, true, true, false, false, false];
        let bends: Vec<f32> = (0..12).map(|f| -(f as f32) * 7.0).collect();
        let clips = [own_clip(&own, "bend", &bends, 0.0), own_clip(&own, "swing", &bends, 25.0)];
        let learned = learn(&own, &real, &clips);
        assert_eq!(learned.rules.len(), 3, "{:#?}", learned.notes);
        let rule = |name: &str| learned.rules.iter().find(|r| own.bones[r.bone].name == name).unwrap();
        assert!(matches!(&rule("muscle_top").turn, Turn::Aim { target: 4, .. } | Turn::AimShortest { target: 4, .. }), "{:?}", learned.notes);
        assert!(matches!(&rule("muscle_bottom").turn, Turn::Aim { target: 3, .. } | Turn::AimShortest { target: 3, .. }), "{:?}", learned.notes);
        assert!(matches!(rule("muscle_top").place, Place::Fixed(_)));
        assert!(matches!(rule("belly").place, Place::Mix { .. }), "{:?}", learned.notes);

        // A clip from elsewhere keys only the joints, at a bend and swing no own clip has.
        let wanted = own_clip(&own, "other", &[-33.0, -61.0], 12.0);
        let bare = Motion { name: "other".to_string(), fps: 30.0, bones: wanted.bones[..2].to_vec() };
        let filled = apply(&own, &learned, &bare, 1);
        let (ours, theirs) = (tracks(&own, &filled), tracks(&own, &wanted));
        for f in 0..2 {
            let (a, b) = (pose(&own, &ours, f as f32), pose(&own, &theirs, f as f32));
            for n in 3..6 {
                assert!(length(sub(a[n].position, b[n].position)) < 2e-3, "{} at {:?}, wanted {:?}", own.bones[n].name, a[n].position, b[n].position);
                assert!(apart(a[n].rotation, b[n].rotation) < 0.03, "{} turned {:?}, wanted {:?}", own.bones[n].name, a[n].rotation, b[n].rotation);
            }
        }
    }

    #[test]
    fn a_bone_that_swings_on_its_own_joint_is_left_alone() {
        // A toe under the shin with a tip under it: its own clips swing it, no rule drives it.
        let at = |position: V3| Transform { rotation: IDENTITY, position };
        let own = Skeleton::from_world(&[("root".to_string(), None, at([0.0; 3])), ("shin".to_string(), Some(0), at([0.0, 0.0, 0.5])), ("toe".to_string(), Some(1), at([0.0, 0.1, 0.0])), ("tip".to_string(), Some(2), at([0.0, 0.2, 0.0]))]).unwrap();
        let id = |n: usize| own.bones[n].controller_id;
        let clip = Motion {
            name: "wiggle".to_string(),
            fps: 30.0,
            bones: vec![
                BoneKeys { bone: id(1), rotations: (0..12).map(|f| (f, turn_x(f as f32 * 3.0))).collect(), positions: Vec::new() },
                BoneKeys { bone: id(2), rotations: (0..12).map(|f| (f, turn_x(f as f32 * -5.0))).collect(), positions: Vec::new() },
                BoneKeys { bone: id(3), rotations: (0..12).map(|f| (f, turn_x(f as f32 * 2.0))).collect(), positions: Vec::new() },
            ],
        };
        let learned = learn(&own, &[true, true, false, false], &[clip]);
        assert!(learned.rules.is_empty(), "{:?}", learned.notes);
    }

    #[test]
    fn small_sets_of_equations_are_solved() {
        let rows = vec![(vec![1.0, 0.0], 2.0), (vec![0.0, 1.0], 3.0), (vec![1.0, 1.0], 5.0)];
        let found = fit(&rows).unwrap();
        assert!((found[0] - 2.0).abs() < 1e-9 && (found[1] - 3.0).abs() < 1e-9);
        assert!(solve(vec![vec![1.0, 2.0], vec![2.0, 4.0]], vec![1.0, 2.0]).is_none());
    }
}
