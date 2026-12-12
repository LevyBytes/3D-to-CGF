//! Collision for swinging strands: proxies on the body's bones, sized from its flesh, and a
//! check of where a strand can still get into the body.
//!
//! A proxy is a lozenge: a box of half extents `half` along three axes, rounded by `radius`.
//! A swinging bone is a capsule from its joint along its x axis, as long as the bone, of
//! radius `capsule`. Each frame the bone is pushed out of the proxies it is listed with, with
//! one exception: a proxy is skipped for a bone whose joint (its pivot) lies within the two
//! radii and a millimetre of it. A strand whose root starts inside a proxy is therefore never
//! pushed out of it.

use crate::mesh::Mesh;
use crate::skeleton::{conjugate, multiply, rotate, rotation_from_axes, unit, Skeleton};

type V3 = [f32; 3];

/// How far a pivot may come to a proxy, past the two radii, before the proxy is skipped.
pub const PIVOT_SKIP: f32 = 0.001;
/// The share of a bone's flesh left out at each end of each axis when a proxy is fitted.
const FIT_SHARE: f32 = 0.02;
/// The most rounding a fitted proxy gets, before its margin.
const ROUND: f32 = 0.04;
/// Added round each fitted proxy.
pub const MARGIN: f32 = 0.01;
/// The gap kept between a swinging bone's capsule and the nearest proxy at rest.
pub const REST_GAP: f32 = 0.005;
/// A capsule thinner than this is not worth colliding.
pub const LEAST_CAPSULE: f32 = 0.005;
/// Flesh farther than this outside every proxy is reported as open to a strand.
pub const OPEN: f32 = 0.01;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A rounded box on a bone, in the skeleton's space at rest.
#[derive(Debug, Clone, PartialEq)]
pub struct Proxy {
    pub name: String,
    pub bone: usize,
    pub centre: V3,
    /// Unit axes, right-handed.
    pub axes: [V3; 3],
    pub half: V3,
    pub radius: f32,
}

impl Proxy {
    /// How far `p` is outside the proxy's surface; negative inside.
    pub fn gap(&self, p: V3) -> f32 {
        let d = sub(p, self.centre);
        let local = self.axes.map(|a| dot(a, d));
        let outside: V3 = [0, 1, 2].map(|i| (local[i].abs() - self.half[i]).max(0.0));
        let out = length(outside);
        if out > 0.0 {
            out - self.radius
        } else {
            // Inside the box itself: out through the nearest face.
            (0..3).map(|i| local[i].abs() - self.half[i]).fold(f32::MIN, f32::max) - self.radius
        }
    }

    /// The least gap along the segment from `a` to `b`, sampled finely.
    pub fn segment_gap(&self, a: V3, b: V3) -> f32 {
        (0..=32).map(|i| self.gap([0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * i as f32 / 32.0))).fold(f32::MAX, f32::min)
    }

    /// Its place and turn on its bone, as a character definition gives them: the turn as
    /// w, x, y, z.
    pub fn on_bone(&self, skeleton: &Skeleton) -> (V3, [f32; 4]) {
        let bone = skeleton.bones[self.bone].world;
        let back = conjugate(bone.rotation);
        let place = rotate(back, sub(self.centre, bone.position));
        let q = unit(multiply(back, rotation_from_axes(self.axes[0], self.axes[1], self.axes[2])));
        (place, [q[3], q[0], q[1], q[2]])
    }
}

/// The axes of a cloud of points, largest spread first, right-handed, and its middle.
fn principal_axes(points: &[V3]) -> (V3, [V3; 3]) {
    let n = points.len() as f32;
    let mean = points.iter().fold([0.0; 3], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n, s[2] + p[2] / n]);
    let mut a = [[0.0f32; 3]; 3];
    for p in points {
        let d = sub(*p, mean);
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += d[i] * d[j] / n;
            }
        }
    }
    // Jacobi rotations until the spread is diagonal.
    let mut v = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..60 {
        let (i, j) = [(0, 1), (0, 2), (1, 2)].into_iter().max_by(|&(a1, b1), &(a2, b2)| a[a1][b1].abs().total_cmp(&a[a2][b2].abs())).unwrap();
        if a[i][j].abs() < 1e-12 {
            break;
        }
        let th = 0.5 * (2.0 * a[i][j]).atan2(a[j][j] - a[i][i]);
        let (s, c) = th.sin_cos();
        for k in 0..3 {
            let (aki, akj) = (a[k][i], a[k][j]);
            a[k][i] = c * aki - s * akj;
            a[k][j] = s * aki + c * akj;
        }
        for k in 0..3 {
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
    let mut order = [0usize, 1, 2];
    order.sort_by(|&x, &y| a[y][y].total_cmp(&a[x][x]));
    let column = |k: usize| [v[0][k], v[1][k], v[2][k]];
    let (e0, e1) = (column(order[0]), column(order[1]));
    (mean, [e0, e1, cross(e0, e1)])
}

/// A proxy round the points: a box along their principal axes from the `FIT_SHARE` to the
/// `1 - FIT_SHARE` share of them on each axis, a little rounded, with `MARGIN` added.
pub fn fit(name: &str, bone: usize, points: &[V3]) -> Option<Proxy> {
    if points.len() < 8 {
        return None;
    }
    let (mean, axes) = principal_axes(points);
    let mut low = [0.0; 3];
    let mut high = [0.0; 3];
    for i in 0..3 {
        let mut t: Vec<f32> = points.iter().map(|p| dot(sub(*p, mean), axes[i])).collect();
        t.sort_by(f32::total_cmp);
        let cut = (t.len() as f32 * FIT_SHARE) as usize;
        low[i] = t[cut];
        high[i] = t[t.len() - 1 - cut];
    }
    let mut centre = mean;
    for i in 0..3 {
        for k in 0..3 {
            centre[k] += axes[i][k] * (low[i] + high[i]) / 2.0;
        }
    }
    let half: V3 = [0, 1, 2].map(|i| (high[i] - low[i]) / 2.0);
    let round = half.iter().copied().fold(f32::MAX, f32::min).min(ROUND);
    Some(Proxy { name: name.to_string(), bone, centre, axes, half: half.map(|h| h - round), radius: round + MARGIN })
}

/// The heaviest bone of each vertex, as a bone of `skeleton` by name.
pub fn heaviest(mesh: &Mesh, own: &Skeleton, skeleton: &Skeleton) -> Vec<Option<usize>> {
    let map: Vec<Option<usize>> = own.bones.iter().map(|b| skeleton.bones.iter().position(|s| s.name.eq_ignore_ascii_case(&b.name))).collect();
    (0..mesh.positions.len())
        .map(|v| {
            let (j, w) = (mesh.joints.get(v)?, mesh.weights.get(v)?);
            let k = (0..8).filter(|&k| w[k] > 0).max_by_key(|&k| w[k])?;
            map.get(j[k] as usize).copied().flatten()
        })
        .collect()
}

/// A swinging bone's collision, and what the check found for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Swing {
    pub bone: usize,
    /// The capsule's radius; 0 when the bone does not collide.
    pub capsule: f32,
    pub length: f32,
}

/// What `check` finds.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Findings {
    /// A bone's pivot lies so near a proxy that the proxy is skipped for it.
    pub skipped: Vec<(String, String, f32)>,
    /// A bone's capsule overlaps a proxy at rest, by so much: it is pushed every frame.
    pub overlapping: Vec<(String, String, f32)>,
    /// Flesh within reach of the strands and outside every proxy: how many vertices of how
    /// many in reach, the farthest outside, and the bone it hangs on most there.
    pub open: (usize, usize, f32, String),
}

/// Each swinging bone's capsule: the radius its own strand has round it (the 90th share of
/// its vertices' distance from the bone's line), cut back to leave `REST_GAP` to the
/// nearest proxy at rest. The first bone of each chain (`roots`) sits in the scalp and does
/// not collide; nor does a bone left thinner than `LEAST_CAPSULE`.
pub fn capsules(skeleton: &Skeleton, swung: &[(usize, f32)], roots: &[usize], strand: &[(V3, usize)], proxies: &[Proxy]) -> Vec<Swing> {
    swung
        .iter()
        .map(|&(bone, length)| {
            if roots.contains(&bone) {
                return Swing { bone, capsule: 0.0, length };
            }
            let w = skeleton.bones[bone].world;
            let a = w.position;
            let b = [0, 1, 2].map(|k| a[k] + rotate(w.rotation, [length, 0.0, 0.0])[k]);
            let mut d: Vec<f32> = strand.iter().filter(|(_, on)| *on == bone).map(|(p, _)| to_segment(*p, a, b)).collect();
            d.sort_by(f32::total_cmp);
            let own = if d.is_empty() { 0.0 } else { d[(d.len() * 9 / 10).min(d.len() - 1)] };
            let clear = proxies.iter().map(|p| p.segment_gap(a, b)).fold(f32::MAX, f32::min);
            let capsule = own.min(clear - REST_GAP);
            Swing { bone, capsule: if capsule >= LEAST_CAPSULE { capsule } else { 0.0 }, length }
        })
        .collect()
}

fn to_segment(p: V3, a: V3, b: V3) -> f32 {
    let ab = sub(b, a);
    let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-12)).clamp(0.0, 1.0);
    length(sub(p, [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t]))
}

/// Check the swinging bones against the proxies at rest, and the body's flesh (`body`,
/// each point with the bone it hangs on most) for places a strand can reach that no proxy
/// covers. A strand reaches as far from its first joint as its chain is long.
pub fn check(skeleton: &Skeleton, swings: &[Swing], chains: &[(usize, f32)], proxies: &[Proxy], body: &[(V3, Option<usize>)]) -> Findings {
    let mut found = Findings::default();
    for s in swings.iter().filter(|s| s.capsule > 0.0) {
        let w = skeleton.bones[s.bone].world;
        let a = w.position;
        let b = [0, 1, 2].map(|k| a[k] + rotate(w.rotation, [s.length, 0.0, 0.0])[k]);
        let name = &skeleton.bones[s.bone].name;
        for p in proxies {
            let pivot = p.gap(a) - s.capsule;
            if pivot < PIVOT_SKIP {
                found.skipped.push((name.clone(), p.name.clone(), pivot));
            } else {
                let rest = p.segment_gap(a, b) - s.capsule;
                if rest < 0.0 {
                    found.overlapping.push((name.clone(), p.name.clone(), -rest));
                }
            }
        }
    }
    let reach: Vec<(V3, f32)> = chains.iter().map(|&(root, long)| (skeleton.bones[root].world.position, long)).collect();
    let mut within = 0;
    let mut open = 0;
    let mut worst = (0.0f32, String::new());
    for (p, on) in body {
        if !reach.iter().any(|(r, long)| length(sub(*p, *r)) <= *long) {
            continue;
        }
        within += 1;
        let gap = proxies.iter().map(|x| x.gap(*p)).fold(f32::MAX, f32::min);
        if gap > OPEN {
            open += 1;
            if gap > worst.0 {
                worst = (gap, on.map(|b| skeleton.bones[b].name.clone()).unwrap_or_default());
            }
        }
    }
    found.open = (open, within, worst.0, worst.1);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skeleton::Transform;

    #[test]
    fn a_fitted_proxy_covers_its_points_and_reads_back_on_its_bone() {
        // A slab 0.4 x 0.2 x 0.1 m, turned 30 degrees about z, round (0, 0.1, 1.3).
        let (s, c) = 30f32.to_radians().sin_cos();
        let mut points = Vec::new();
        for i in 0..=20 {
            for j in 0..=10 {
                for k in 0..=5 {
                    let (x, y, z) = (-0.2 + 0.02 * i as f32, -0.1 + 0.02 * j as f32, -0.05 + 0.02 * k as f32);
                    points.push([c * x - s * y, 0.1 + s * x + c * y, 1.3 + z]);
                }
            }
        }
        let p = fit("prox_Spine", 1, &points).unwrap();
        assert!(length(sub(p.centre, [0.0, 0.1, 1.3])) < 0.01, "{:?}", p.centre);
        assert!(dot(p.axes[0], [c, s, 0.0]).abs() > 0.99, "{:?}", p.axes);
        // The rounding leaves a sharp box's edges and corners out by at most 2 cm.
        let worst = points.iter().map(|q| p.gap(*q)).fold(f32::MIN, f32::max);
        assert!(worst < 0.02, "{worst}");
        assert!(p.gap([0.0, 0.1, 1.3]) < -0.05);
        assert!(p.gap([0.0, 0.1, 1.6]) > 0.1);
        let at = |position: V3| Transform { rotation: [0.0, 0.0, 0.0, 1.0], position };
        let skeleton = Skeleton::from_world(&[("Root".to_string(), None, at([0.0, 0.0, 0.0])), ("Spine".to_string(), Some(0), at([0.0, 0.0, 1.0]))]).unwrap();
        let (place, turn) = p.on_bone(&skeleton);
        assert!(length(sub(place, [0.0, 0.1, 0.3])) < 0.01, "{place:?}");
        // Written w, x, y, z: it turns x onto the proxy's first axis.
        let x = rotate([turn[1], turn[2], turn[3], turn[0]], [1.0, 0.0, 0.0]);
        assert!(length(sub(x, p.axes[0])) < 1e-4, "{turn:?}");
    }

    #[test]
    fn a_strand_starting_inside_a_proxy_is_named_and_open_flesh_is_counted() {
        // A chest proxy, and a strand of three bones hanging down the back from (0, -0.2, 1.6),
        // x pointing down.
        let down = crate::skeleton::rotation_from_axes([0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
        let bone = |name: &str, parent, p: V3, r| (name.to_string(), parent, Transform { rotation: r, position: p });
        let skeleton = Skeleton::from_world(&[
            bone("Root", None, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
            bone("Chest", Some(0), [0.0, 0.0, 1.3], [0.0, 0.0, 0.0, 1.0]),
            bone("S_00", Some(1), [0.0, -0.2, 1.6], down),
            bone("S_01", Some(2), [0.0, -0.2, 1.5], down),
            bone("S_02", Some(3), [0.0, -0.135, 1.4], down),
        ])
        .unwrap();
        let chest = Proxy { name: "prox_Chest".into(), bone: 1, centre: [0.0, 0.0, 1.3], axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], half: [0.15, 0.1, 0.2], radius: 0.02 };
        let strand: Vec<(V3, usize)> = [2usize, 3, 4].iter().flat_map(|&b| { let p = skeleton.bones[b].world.position; [([p[0] + 0.02, p[1], p[2] - 0.05], b), ([p[0] - 0.02, p[1], p[2] - 0.05], b)] }).collect();
        let swings = capsules(&skeleton, &[(2, 0.1), (3, 0.1), (4, 0.1)], &[2], &strand, &[chest.clone()]);
        assert_eq!(swings[0].capsule, 0.0, "the root does not collide");
        assert!((swings[1].capsule - 0.02).abs() < 0.002, "{swings:?}");
        // S_02's pivot is 1.5 cm from the proxy's surface, so its capsule was thinned to keep
        // clear; given its strand's 2 cm, its pivot is inside and the proxy is skipped.
        assert!((swings[2].capsule - 0.01).abs() < 1e-3, "{swings:?}");
        assert_eq!(check(&skeleton, &swings, &[(2, 0.3)], &[chest.clone()], &[]).skipped, []);
        let mut fat = swings.clone();
        fat[2].capsule = 0.02;
        let found = check(&skeleton, &fat, &[(2, 0.3)], &[chest.clone()], &[]);
        assert_eq!(found.skipped.iter().map(|s| (s.0.as_str(), s.1.as_str())).collect::<Vec<_>>(), [("S_02", "prox_Chest")], "{found:?}");
        // Flesh at the back of the chest within reach and 5 cm outside the proxy is open.
        let body = vec![([0.0, -0.17, 1.4], Some(1)), ([0.0, -0.1, 1.3], Some(1)), ([0.0, 0.5, 1.3], Some(1))];
        let found = check(&skeleton, &swings, &[(2, 0.4)], &[chest], &body);
        assert_eq!((found.open.0, found.open.1, found.open.3.as_str()), (1, 2, "Chest"), "{found:?}");
        assert!((found.open.2 - 0.05).abs() < 0.005, "{found:?}");
    }
}
