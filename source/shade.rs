//! Working out a `.blend` material's pictures by running its shader nodes over the UV
//! square.
//!
//! A material's colour is often not one picture: masks pick between tinted layers, values
//! are remapped, detail patterns are tiled on top. This module follows the links back from
//! the surface shader's inputs, flattens node groups into one list of steps, and runs that
//! list once per pixel of the result. Steps whose inputs are all fixed are worked out once.
//!
//! The blend formulas and node behaviours follow Blender's documented ones, written here
//! from their descriptions.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use crate::blend::Blend;
use crate::dds::Image;
use crate::mesh::Images;

type Value = [f32; 4];
const ZERO: Value = [0.0, 0.0, 0.0, 1.0];
/// How many outputs of one step are kept.
const OUTS: usize = 3;
/// The longest side of a worked-out picture, and of a source picture kept in memory.
const BAKE_SIDE: usize = 1024;
const SOURCE_SIDE: usize = 2048;

/// The words that mark a note about a picture whose file is missing.
pub(crate) const NOT_FOUND: &str = "was not found";

/// Socket kinds, as the `type` field numbers them.
const SOCKET_VECTOR: i32 = 1;
const SOCKET_COLOUR: i32 = 2;

fn grey(v: f32) -> Value {
    [v, v, v, 1.0]
}

fn bad(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// A source picture, decoded.
pub(crate) struct Picture {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    /// Stored with the display curve, so read through its inverse.
    srgb: bool,
    /// The file as it was read.
    bytes: Vec<u8>,
}

/// The pictures read so far, by the address of their block, shared between materials.
#[derive(Default)]
pub(crate) struct Pictures(HashMap<u64, Option<Arc<Picture>>>);

#[derive(Clone, Copy)]
enum Src {
    Const(Value),
    Node(u32, u8),
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    /// A picture read at the first input, or at the UV when it has none.
    Picture { picture: u32, placed: bool },
    Uv,
    /// Factor, A, B. `kind` 0 number, 1 vector, 2 colour.
    Mix { kind: i32, blend: i32, clamp_factor: bool, clamp_result: bool },
    Math { op: i32, clamp: bool },
    VectorMath { op: i32 },
    Separate { hsv: bool },
    Combine { hsv: bool },
    Clamp { range: bool },
    Gamma,
    Invert,
    Ramp { ramp: u32 },
    Mapping { kind: i32 },
    /// A colour as one number: its brightness.
    Brightness,
    /// A vector as one number: the mean of its parts.
    Mean,
    Pass,
    /// A cloudy pattern. Inputs: place, W, scale, detail, roughness, lacunarity, distortion.
    /// The place is the UV when `placed` is false. Gives the pattern as a number, then as
    /// a colour; the colour, two more patterns, is worked out only when `colour` is set.
    Noise { placed: bool, dimensions: u8, normalize: bool, colour: bool },
    /// A height turned into a surface direction, kept as the colours of a normal picture.
    /// Inputs: strength, distance, height, the direction underneath, then the height's
    /// slope along U and along V, which the bake fills in. `span` is how many metres of
    /// the mesh one unit of the UV map covers.
    Bump { invert: bool, span: f32 },
}

struct Step {
    op: Op,
    inputs: Vec<Src>,
}

struct Ramp {
    /// (colour, place) in rising order of place.
    stops: Vec<(Value, f32)>,
    /// 0 straight, 1 eased, 4 stepped.
    kind: i32,
}

struct Socket {
    address: u64,
    name: String,
    identifier: String,
    kind: i32,
    default: u64,
}

struct Node {
    address: u64,
    kind: String,
    id: u64,
    custom1: i32,
    custom2: i32,
    storage: u64,
    flag: i32,
    inputs: Vec<Socket>,
    outputs: Vec<Socket>,
}

struct Link {
    from_node: u64,
    from_socket: u64,
}

#[derive(Default)]
struct Tree {
    nodes: Vec<Node>,
    by_address: HashMap<u64, usize>,
    /// The link that ends at each input socket.
    into: HashMap<u64, Link>,
}

/// One use of a node tree: the tree, and the group node it was entered through.
struct Place {
    tree: u64,
    parent: Option<(usize, u64)>,
}

enum Made {
    Step(u32),
    Fixed([Value; OUTS]),
}

struct Builder<'a> {
    /// How many metres of the mesh one unit of the UV map covers, for this material.
    span: f32,
    file: &'a Blend,
    pictures: &'a mut Pictures,
    trees: HashMap<u64, Rc<Tree>>,
    places: Vec<Place>,
    inner: HashMap<(usize, u64), usize>,
    made: HashMap<(usize, u64), Made>,
    steps: Vec<Step>,
    ramps: Vec<Ramp>,
    used: Vec<Arc<Picture>>,
    notes: BTreeSet<String>,
    depth: usize,
}

pub(crate) fn srgb_to_linear() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        })
    })
}

pub(crate) fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

fn rgb_to_hsv(c: Value) -> [f32; 3] {
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let d = max - min;
    let s = if max > 0.0 { d / max } else { 0.0 };
    let h = if d <= 0.0 || s == 0.0 {
        0.0
    } else if max == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if max == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    [h / 6.0, s, max]
}

fn hsv_to_rgb(h: [f32; 3], alpha: f32) -> Value {
    let part = |n: f32| {
        let k = (n + h[0] * 6.0).rem_euclid(6.0);
        h[2] - h[2] * h[1] * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [part(5.0), part(3.0), part(1.0), alpha]
}

/// Two colours mixed by one of the blend modes, as the mix node numbers them.
fn blend(mode: i32, t: f32, a: Value, b: Value) -> Value {
    let each = |f: &dyn Fn(f32, f32) -> f32| [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), a[3]];
    let s = 1.0 - t;
    match mode {
        1 => each(&|a, b| a + t * b),
        2 => each(&|a, b| a * (s + t * b)),
        3 => each(&|a, b| a - t * b),
        4 => each(&|a, b| 1.0 - (s + t * (1.0 - b)) * (1.0 - a)),
        5 => each(&|a, b| if b != 0.0 { s * a + t * a / b } else { a }),
        6 => each(&|a, b| s * a + t * (a - b).abs()),
        7 => each(&|a, b| s * a + t * a.min(b)),
        8 => each(&|a, b| s * a + t * a.max(b)),
        9 => each(&|a, b| if a < 0.5 { a * (s + 2.0 * t * b) } else { 1.0 - (s + 2.0 * t * (1.0 - b)) * (1.0 - a) }),
        10 => each(&|a, b| {
            if a == 0.0 {
                return 0.0;
            }
            let rest = 1.0 - t * b;
            if rest <= 0.0 { 1.0 } else { (a / rest).min(1.0) }
        }),
        11 => each(&|a, b| {
            let rest = s + t * b;
            if rest <= 0.0 { 0.0 } else { (1.0 - (1.0 - a) / rest).clamp(0.0, 1.0) }
        }),
        12..=15 => {
            let (mut ha, hb) = (rgb_to_hsv(a), rgb_to_hsv(b));
            match mode {
                12 | 15 if hb[1] != 0.0 => {
                    ha[0] = hb[0];
                    if mode == 15 {
                        ha[1] = hb[1];
                    }
                    let turned = hsv_to_rgb(ha, a[3]);
                    [s * a[0] + t * turned[0], s * a[1] + t * turned[1], s * a[2] + t * turned[2], a[3]]
                }
                13 if ha[1] != 0.0 => {
                    ha[1] = s * ha[1] + t * hb[1];
                    hsv_to_rgb(ha, a[3])
                }
                14 => {
                    ha[2] = s * ha[2] + t * hb[2];
                    hsv_to_rgb(ha, a[3])
                }
                _ => a,
            }
        }
        16 => each(&|a, b| {
            let screen = 1.0 - (1.0 - b) * (1.0 - a);
            s * a + t * ((1.0 - a) * b * a + a * screen)
        }),
        17 => each(&|a, b| if b > 0.5 { a + t * (2.0 * (b - 0.5)) } else { a + t * (2.0 * b - 1.0) }),
        18 => each(&|a, b| (s * a + t * (a + b - 2.0 * a * b)).max(0.0)),
        _ => each(&|a, b| s * a + t * b),
    }
}

/// One of the number operations, as the math node numbers them.
fn math(op: i32, a: f32, b: f32, c: f32) -> f32 {
    let safe = |v: f32| if v.is_finite() { v } else { 0.0 };
    safe(match op {
        0 => a + b,
        1 => a - b,
        2 => a * b,
        3 => {
            if b != 0.0 { a / b } else { 0.0 }
        }
        4 => a.sin(),
        5 => a.cos(),
        6 => a.tan(),
        7 => a.clamp(-1.0, 1.0).asin(),
        8 => a.clamp(-1.0, 1.0).acos(),
        9 => a.atan(),
        10 => {
            if a >= 0.0 || b.fract() == 0.0 { a.powf(b) } else { 0.0 }
        }
        11 => {
            if a > 0.0 && b > 0.0 { a.ln() / b.ln() } else { 0.0 }
        }
        12 => a.min(b),
        13 => a.max(b),
        14 => (a + 0.5).floor(),
        15 => (a < b) as i32 as f32,
        16 => (a > b) as i32 as f32,
        17 => {
            if b != 0.0 { a % b } else { 0.0 }
        }
        18 => a.abs(),
        19 => a.atan2(b),
        20 => a.floor(),
        21 => a.ceil(),
        22 => a - a.floor(),
        23 => {
            if a > 0.0 { a.sqrt() } else { 0.0 }
        }
        24 => {
            if a > 0.0 { 1.0 / a.sqrt() } else { 0.0 }
        }
        25 => {
            if a > 0.0 {
                1.0
            } else if a < 0.0 {
                -1.0
            } else {
                0.0
            }
        }
        26 => a.exp(),
        27 => a.to_radians(),
        28 => a.to_degrees(),
        29 => a.sinh(),
        30 => a.cosh(),
        31 => a.tanh(),
        32 => a.trunc(),
        33 => {
            if b != 0.0 { (a / b).floor() * b } else { 0.0 }
        }
        34 => {
            let range = b - c;
            if range != 0.0 { a - range * ((a - c) / range).floor() } else { c }
        }
        35 => ((a - b).abs() <= c.max(1e-5)) as i32 as f32,
        36 => a * b + c,
        37 => {
            if b != 0.0 { ((a - b).rem_euclid(b * 2.0) - b).abs() } else { 0.0 }
        }
        38 | 39 => {
            // Smooth minimum, and smooth maximum as its mirror.
            let (a, b) = if op == 39 { (-a, -b) } else { (a, b) };
            let low = if c != 0.0 {
                let h = (c - (a - b).abs()).max(0.0) / c;
                a.min(b) - h * h * h * c / 6.0
            } else {
                a.min(b)
            };
            if op == 39 { -low } else { low }
        }
        40 => {
            if b != 0.0 { a - (a / b).floor() * b } else { 0.0 }
        }
        _ => a,
    })
}

/// One of the vector operations: (vector result, number result).
fn vector_math(op: i32, a: Value, b: Value, c: Value, scale: f32) -> (Value, f32) {
    let each = |f: &dyn Fn(f32, f32, f32) -> f32| [f(a[0], b[0], c[0]), f(a[1], b[1], c[1]), f(a[2], b[2], c[2]), 1.0];
    let dot = |x: Value, y: Value| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let length = |x: Value| dot(x, x).sqrt();
    let times = |x: Value, f: f32| [x[0] * f, x[1] * f, x[2] * f, 1.0];
    let unit = |x: Value| {
        let l = length(x);
        if l > 0.0 { times(x, 1.0 / l) } else { ZERO }
    };
    match op {
        0 => (each(&|a, b, _| a + b), 0.0),
        1 => (each(&|a, b, _| a - b), 0.0),
        2 => (each(&|a, b, _| a * b), 0.0),
        3 => (each(&|a, b, _| if b != 0.0 { a / b } else { 0.0 }), 0.0),
        4 => ([a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0], 1.0], 0.0),
        5 => {
            let l = dot(b, b);
            (if l != 0.0 { times(b, dot(a, b) / l) } else { ZERO }, 0.0)
        }
        6 => {
            let n = unit(b);
            let d = 2.0 * dot(a, n);
            ([a[0] - d * n[0], a[1] - d * n[1], a[2] - d * n[2], 1.0], 0.0)
        }
        7 => (ZERO, dot(a, b)),
        8 => (ZERO, length([a[0] - b[0], a[1] - b[1], a[2] - b[2], 1.0])),
        9 => (ZERO, length(a)),
        10 => (times(a, scale), 0.0),
        11 => (unit(a), 0.0),
        12 => (each(&|a, b, _| if b != 0.0 { (a / b).floor() * b } else { 0.0 }), 0.0),
        13 => (each(&|a, _, _| a.floor()), 0.0),
        14 => (each(&|a, _, _| a.ceil()), 0.0),
        15 => (each(&|a, b, _| if b != 0.0 { a % b } else { 0.0 }), 0.0),
        16 => (each(&|a, _, _| a - a.floor()), 0.0),
        17 => (each(&|a, _, _| a.abs()), 0.0),
        18 => (each(&|a, b, _| a.min(b)), 0.0),
        19 => (each(&|a, b, _| a.max(b)), 0.0),
        20 => (each(&|a, b, c| math(34, a, b, c)), 0.0),
        21 => (each(&|a, _, _| a.sin()), 0.0),
        22 => (each(&|a, _, _| a.cos()), 0.0),
        23 => (each(&|a, _, _| a.tan()), 0.0),
        26 => (each(&|a, b, c| a * b + c), 0.0),
        _ => (a, 0.0),
    }
}

/// A point turned by three angles about X, then Y, then Z.
/// A smooth pattern of hills and hollows over space, between about -1 and 1 and zero at
/// every whole-numbered place: each corner of the unit cube around a place has a slope
/// picked by a hash of its position, and the eight are blended smoothly.
fn gradient_noise(p: [f32; 3]) -> f32 {
    let floor = p.map(f32::floor);
    let part: [f32; 3] = std::array::from_fn(|n| p[n] - floor[n]);
    let cell = floor.map(|v| v as i64 as u32);
    let ease = part.map(|t| t * t * t * (t * (t * 6.0 - 15.0) + 10.0));
    let corner = |dx: u32, dy: u32, dz: u32| {
        let mut h = cell[0].wrapping_add(dx).wrapping_mul(0x9E37_79B1)
            ^ cell[1].wrapping_add(dy).wrapping_mul(0x85EB_CA77)
            ^ cell[2].wrapping_add(dz).wrapping_mul(0xC2B2_AE3D);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        h = h.wrapping_mul(0x297A_2D39);
        h ^= h >> 15;
        // One of twelve slopes, each along two of the three axes.
        let (x, y, z) = (part[0] - dx as f32, part[1] - dy as f32, part[2] - dz as f32);
        let (a, b) = match (h >> 8) % 3 {
            0 => (x, y),
            1 => (y, z),
            _ => (z, x),
        };
        (if h & 1 == 0 { a } else { -a }) + (if h & 2 == 0 { b } else { -b })
    };
    let along = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let face = |dz: u32| {
        along(along(corner(0, 0, dz), corner(1, 0, dz), ease[0]), along(corner(0, 1, dz), corner(1, 1, dz), ease[0]), ease[1])
    };
    along(face(0), face(1), ease[2])
}

/// Layers of the pattern, each finer by `lacunarity` and weaker by `roughness`, summed and
/// brought back to between about -1 and 1. A part layer is blended in for a `detail`
/// that is not whole.
fn fractal(p: [f32; 3], detail: f32, roughness: f32, lacunarity: f32) -> f32 {
    let detail = detail.clamp(0.0, 15.0);
    let (mut sum, mut weight, mut most, mut fine) = (0.0, 1.0, 0.0, 1.0);
    for _ in 0..=detail as usize {
        sum += weight * gradient_noise(p.map(|v| v * fine));
        most += weight;
        weight *= roughness;
        fine *= lacunarity;
    }
    let rest = detail - detail.floor();
    if rest > 0.0 && most + weight > 0.0 {
        let more = (sum + weight * gradient_noise(p.map(|v| v * fine))) / (most + weight);
        return sum / most + (more - sum / most) * rest;
    }
    sum / most
}

fn turn(v: Value, angles: Value, back: bool) -> Value {
    let about = |v: [f32; 3], axis: usize, angle: f32| {
        let (s, c) = angle.sin_cos();
        let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut out = v;
        out[i] = v[i] * c - v[j] * s;
        out[j] = v[i] * s + v[j] * c;
        out
    };
    let mut p = [v[0], v[1], v[2]];
    if back {
        for axis in [2, 1, 0] {
            p = about(p, axis, -angles[axis]);
        }
    } else {
        for axis in 0..3 {
            p = about(p, axis, angles[axis]);
        }
    }
    [p[0], p[1], p[2], 1.0]
}

impl Picture {
    /// The picture at a UV place, repeated in both directions, blended between pixels.
    fn at(&self, u: f32, v: f32) -> Value {
        let x = u * self.width as f32 - 0.5;
        let y = (1.0 - v) * self.height as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let wrap = |v: f32, size: usize| (v as i64).rem_euclid(size as i64) as usize;
        let (xa, xb) = (wrap(x0, self.width), wrap(x0 + 1.0, self.width));
        let (ya, yb) = (wrap(y0, self.height), wrap(y0 + 1.0, self.height));
        let table = srgb_to_linear();
        let pixel = |x: usize, y: usize| -> Value {
            let p = &self.rgba[(y * self.width + x) * 4..][..4];
            if self.srgb {
                [table[p[0] as usize], table[p[1] as usize], table[p[2] as usize], p[3] as f32 / 255.0]
            } else {
                [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0]
            }
        };
        let (a, b, c, d) = (pixel(xa, ya), pixel(xb, ya), pixel(xa, yb), pixel(xb, yb));
        std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
    }
}

impl Ramp {
    fn at(&self, place: f32) -> Value {
        let Some(first) = self.stops.first() else { return ZERO };
        let last = self.stops[self.stops.len() - 1];
        if place <= first.1 {
            return first.0;
        }
        if place >= last.1 {
            return last.0;
        }
        let next = self.stops.iter().position(|s| s.1 > place).unwrap_or(self.stops.len() - 1).max(1);
        let (a, b) = (self.stops[next - 1], self.stops[next]);
        if self.kind == 4 {
            return a.0;
        }
        let mut f = if b.1 > a.1 { (place - a.1) / (b.1 - a.1) } else { 0.0 };
        if self.kind == 1 {
            f = f * f * (3.0 - 2.0 * f);
        }
        std::array::from_fn(|i| a.0[i] + (b.0[i] - a.0[i]) * f)
    }
}

/// The steps that give a material's pictures, and what they read.
struct Program {
    steps: Vec<Step>,
    ramps: Vec<Ramp>,
    pictures: Vec<Arc<Picture>>,
}

impl Program {
    fn run(&self, op: Op, i: &[Value], uv: [f32; 2]) -> [Value; OUTS] {
        let one = |v: Value| [v, ZERO, ZERO];
        let get = |n: usize| i.get(n).copied().unwrap_or(ZERO);
        match op {
            Op::Picture { picture, placed } => {
                let at = if placed { [get(0)[0], get(0)[1]] } else { uv };
                let c = self.pictures[picture as usize].at(at[0], at[1]);
                [c, grey(c[3]), ZERO]
            }
            Op::Uv => one([uv[0], uv[1], 0.0, 1.0]),
            Op::Mix { kind, blend: mode, clamp_factor, clamp_result } => {
                let (f, a, b) = (get(0), get(1), get(2));
                let t = if clamp_factor { f[0].clamp(0.0, 1.0) } else { f[0] };
                let mut out = match kind {
                    SOCKET_COLOUR => blend(mode, t, a, b),
                    SOCKET_VECTOR => std::array::from_fn(|n| if n < 3 { a[n] + (b[n] - a[n]) * f[n] } else { 1.0 }),
                    _ => grey(a[0] + (b[0] - a[0]) * t),
                };
                if clamp_result && kind == SOCKET_COLOUR {
                    out = [out[0].clamp(0.0, 1.0), out[1].clamp(0.0, 1.0), out[2].clamp(0.0, 1.0), out[3]];
                }
                one(out)
            }
            Op::Math { op, clamp } => {
                let v = math(op, get(0)[0], get(1)[0], get(2)[0]);
                one(grey(if clamp { v.clamp(0.0, 1.0) } else { v }))
            }
            Op::VectorMath { op } => {
                let (v, n) = vector_math(op, get(0), get(1), get(2), get(3)[0]);
                [v, grey(n), ZERO]
            }
            Op::Separate { hsv } => {
                let c = get(0);
                let parts = if hsv { rgb_to_hsv(c) } else { [c[0], c[1], c[2]] };
                [grey(parts[0]), grey(parts[1]), grey(parts[2])]
            }
            Op::Combine { hsv } => {
                let parts = [get(0)[0], get(1)[0], get(2)[0]];
                one(if hsv { hsv_to_rgb(parts, 1.0) } else { [parts[0], parts[1], parts[2], 1.0] })
            }
            Op::Clamp { range } => {
                let (v, mut low, mut high) = (get(0)[0], get(1)[0], get(2)[0]);
                if range && low > high {
                    std::mem::swap(&mut low, &mut high);
                }
                one(grey(v.max(low).min(high)))
            }
            Op::Gamma => {
                let (c, g) = (get(0), get(1)[0]);
                let part = |v: f32| if v > 0.0 { v.powf(g) } else { v };
                one([part(c[0]), part(c[1]), part(c[2]), c[3]])
            }
            Op::Invert => {
                let (f, c) = (get(0)[0], get(1));
                let part = |v: f32| v + ((1.0 - v) - v) * f;
                one([part(c[0]), part(c[1]), part(c[2]), c[3]])
            }
            Op::Ramp { ramp } => {
                let c = self.ramps[ramp as usize].at(get(0)[0]);
                [c, grey(c[3]), ZERO]
            }
            Op::Mapping { kind } => {
                let (v, place, angles, scale) = (get(0), get(1), get(2), get(3));
                let scaled = |v: Value| [v[0] * scale[0], v[1] * scale[1], v[2] * scale[2], 1.0];
                let part = |v: f32, s: f32| if s != 0.0 { v / s } else { 0.0 };
                one(match kind {
                    // A texture placement: the opposite of moving a point.
                    1 => {
                        let p = turn([v[0] - place[0], v[1] - place[1], v[2] - place[2], 1.0], angles, true);
                        [part(p[0], scale[0]), part(p[1], scale[1]), part(p[2], scale[2]), 1.0]
                    }
                    2 | 3 => turn(scaled(v), angles, false),
                    _ => {
                        let p = turn(scaled(v), angles, false);
                        [p[0] + place[0], p[1] + place[1], p[2] + place[2], 1.0]
                    }
                })
            }
            Op::Brightness => {
                let c = get(0);
                one(grey(0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]))
            }
            Op::Mean => {
                let c = get(0);
                one(grey((c[0] + c[1] + c[2]) / 3.0))
            }
            Op::Pass => one(get(0)),
            Op::Noise { placed, dimensions, normalize, colour } => {
                let v = if placed { get(0) } else { [uv[0], uv[1], 0.0, 1.0] };
                let scale = get(2)[0];
                let mut at = match dimensions {
                    1 => [get(1)[0] * scale, 0.0, 0.0],
                    2 => [v[0] * scale, v[1] * scale, 0.0],
                    _ => [v[0] * scale, v[1] * scale, v[2] * scale],
                };
                let (detail, roughness, distortion) = (get(3)[0], get(4)[0].max(0.0), get(6)[0]);
                let lacunarity = if get(5)[0] > 0.0 { get(5)[0] } else { 2.0 };
                if distortion != 0.0 {
                    let push = |n: f32| gradient_noise([at[0] + n, at[1] + n * 0.7, at[2] - n * 1.3]) * distortion;
                    at = [at[0] + push(13.5), at[1] + push(47.25), at[2] + push(91.75)];
                }
                let cloud = |shift: f32| {
                    let sum = fractal([at[0] + shift, at[1] + shift * 1.7, at[2] - shift * 0.6], detail, roughness, lacunarity);
                    if normalize { sum * 0.5 + 0.5 } else { sum }
                };
                let first = cloud(0.0);
                let tinted = if colour { [first, cloud(31.4), cloud(73.9), 1.0] } else { ZERO };
                [grey(first), tinted, ZERO]
            }
            Op::Bump { invert, span } => {
                let (strength, distance, under) = (get(0)[0].clamp(0.0, 1.0), get(1)[0], get(3));
                let reach = if invert { -distance } else { distance } * strength / span;
                // The direction underneath, with the height's slope taken off its level part.
                let base = [under[0] * 2.0 - 1.0, under[1] * 2.0 - 1.0, (under[2] * 2.0 - 1.0).max(1e-3)];
                let n = [base[0] - reach * get(4)[0] * base[2], base[1] - reach * get(5)[0] * base[2], base[2]];
                let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
                one([n[0] / length * 0.5 + 0.5, n[1] / length * 0.5 + 0.5, n[2] / length * 0.5 + 0.5, 1.0])
            }
        }
    }

    /// Work out every needed step at one place. `near` holds the steps' results one pixel
    /// along U and one along V, `step` apart, for the steps that need a slope.
    /// `ops` is each step's work as this bake runs it.
    fn pixel(&self, ops: &[Op], needed: &[bool], uv: [f32; 2], values: &mut [[Value; OUTS]], near: Option<(&[Vec<[Value; OUTS]>; 2], f32)>) {
        let mut inputs = [ZERO; 8];
        for (n, (step, &op)) in self.steps.iter().zip(ops).enumerate() {
            if !needed[n] {
                continue;
            }
            for (slot, input) in inputs.iter_mut().zip(&step.inputs) {
                *slot = match *input {
                    Src::Const(v) => v,
                    Src::Node(from, out) => values[from as usize][out as usize],
                };
            }
            if let (Op::Bump { .. }, Some((near, apart)), Some(Src::Node(from, out))) = (op, near, step.inputs.get(2)) {
                let here = inputs[2][0];
                inputs[4] = grey((near[0][*from as usize][*out as usize][0] - here) / apart);
                inputs[5] = grey((near[1][*from as usize][*out as usize][0] - here) / apart);
            }
            values[n] = self.run(op, &inputs[..step.inputs.len().min(8)], uv);
        }
    }

    /// Run the steps for every pixel of a `side` by `side` square and return, for each
    /// target, its picture. A target marked as colour is stored with the display curve.
    fn bake(&self, targets: &[(Src, bool)], side: usize) -> Vec<Image> {
        // Only the steps the targets depend on are run.
        let mut needed = vec![false; self.steps.len()];
        for (target, _) in targets {
            if let Src::Node(n, _) = target {
                needed[*n as usize] = true;
            }
        }
        for n in (0..self.steps.len()).rev() {
            if needed[n] {
                for input in &self.steps[n].inputs {
                    if let Src::Node(from, _) = input {
                        needed[*from as usize] = true;
                    }
                }
            }
        }
        // A height's slope needs the height worked out one pixel further each way too: only
        // the steps the bumps' heights come from, not the whole material.
        let mut for_height = vec![false; self.steps.len()];
        for (n, step) in self.steps.iter().enumerate() {
            if needed[n] && matches!(step.op, Op::Bump { .. }) {
                if let Some(Src::Node(from, _)) = step.inputs.get(2) {
                    for_height[*from as usize] = true;
                }
            }
        }
        for n in (0..self.steps.len()).rev() {
            if for_height[n] {
                for input in &self.steps[n].inputs {
                    if let Src::Node(from, _) = input {
                        for_height[*from as usize] = true;
                    }
                }
            }
        }
        let sloped = for_height.iter().any(|&h| h);
        // A noise pattern's colour costs two more patterns; it is worked out only when a
        // step or a target reads it.
        let mut colour_read = vec![false; self.steps.len()];
        for src in self.steps.iter().flat_map(|s| s.inputs.iter()).chain(targets.iter().map(|(t, _)| t)) {
            if let Src::Node(from, 1) = *src {
                colour_read[from as usize] = true;
            }
        }
        let ops: Vec<Op> = self
            .steps
            .iter()
            .zip(&colour_read)
            .map(|(step, &read)| match step.op {
                Op::Noise { placed, dimensions, normalize, .. } => Op::Noise { placed, dimensions, normalize, colour: read },
                op => op,
            })
            .collect();
        let ops = &ops[..];
        let rows = |from: usize, to: usize| -> Vec<Vec<u8>> {
            let mut out: Vec<Vec<u8>> = targets.iter().map(|_| Vec::with_capacity((to - from) * side * 4)).collect();
            let mut values = vec![[ZERO; OUTS]; self.steps.len()];
            let mut near = [values.clone(), values.clone()];
            let apart = 1.0 / side as f32;
            for y in from..to {
                for x in 0..side {
                    let uv = [(x as f32 + 0.5) / side as f32, 1.0 - (y as f32 + 0.5) / side as f32];
                    if sloped {
                        self.pixel(ops, &for_height, [uv[0] + apart, uv[1]], &mut near[0], None);
                        self.pixel(ops, &for_height, [uv[0], uv[1] + apart], &mut near[1], None);
                        self.pixel(ops, &needed, uv, &mut values, Some((&near, apart)));
                    } else {
                        self.pixel(ops, &needed, uv, &mut values, None);
                    }
                    for ((target, colour), out) in targets.iter().zip(&mut out) {
                        let v = match *target {
                            Src::Const(v) => v,
                            Src::Node(from, slot) => values[from as usize][slot as usize],
                        };
                        let byte = |c: f32| ((if *colour { linear_to_srgb(c) } else { c.clamp(0.0, 1.0) }) * 255.0 + 0.5) as u8;
                        out.extend_from_slice(&[byte(v[0]), byte(v[1]), byte(v[2]), 255]);
                    }
                }
            }
            out
        };
        // The rows are handed out a few at a time, each to the next worker free, so cores of
        // different speeds all stay busy to the end; each pixel is worked out on its own, so
        // the result does not depend on who works out which rows.
        const ROWS: usize = 8;
        let pieces = side.div_ceil(ROWS);
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(pieces).max(1);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let mut done: Vec<(usize, Vec<Vec<u8>>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let (rows, next) = (&rows, &next);
                    scope.spawn(move || {
                        let mut mine = Vec::new();
                        loop {
                            let piece = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if piece >= pieces {
                                break mine;
                            }
                            mine.push((piece, rows(piece * ROWS, ((piece + 1) * ROWS).min(side))));
                        }
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().expect("a picture worker stopped")).collect()
        });
        done.sort_by_key(|(piece, _)| *piece);
        (0..targets.len())
            .map(|t| Image { width: side, height: side, rgba: done.iter().flat_map(|(_, piece)| piece[t].iter().copied()).collect() })
            .collect()
    }
}

fn find(node: &Node, key: &str) -> usize {
    node.inputs
        .iter()
        .position(|s| s.identifier == key)
        .or_else(|| node.inputs.iter().position(|s| s.name == key))
        .unwrap_or(usize::MAX)
}

impl Builder<'_> {
    fn tree(&mut self, address: u64) -> io::Result<Rc<Tree>> {
        if let Some(tree) = self.trees.get(&address) {
            return Ok(tree.clone());
        }
        let file = self.file;
        let mut tree = Tree::default();
        if let Some(data) = file.block(address)? {
            for (node_address, node) in file.list(&data, "bNodeTree", "nodes", "bNode")? {
                let sockets = |name: &str| -> io::Result<Vec<Socket>> {
                    file.list(&node, "bNode", name, "bNodeSocket")?
                        .into_iter()
                        .map(|(address, s)| {
                            Ok(Socket {
                                address,
                                name: file.text(&s, "bNodeSocket", "name")?,
                                identifier: file.text(&s, "bNodeSocket", "identifier")?,
                                kind: file.int(&s, "bNodeSocket", "type")?,
                                default: file.pointer(&s, "bNodeSocket", "default_value")?,
                            })
                        })
                        .collect()
                };
                tree.by_address.insert(node_address, tree.nodes.len());
                tree.nodes.push(Node {
                    address: node_address,
                    kind: file.text(&node, "bNode", "idname")?,
                    id: file.pointer(&node, "bNode", "id")?,
                    custom1: file.int(&node, "bNode", "custom1")?,
                    custom2: file.int(&node, "bNode", "custom2")?,
                    storage: file.pointer(&node, "bNode", "storage")?,
                    flag: file.int(&node, "bNode", "flag")?,
                    inputs: sockets("inputs")?,
                    outputs: sockets("outputs")?,
                });
            }
            for (_, link) in file.list(&data, "bNodeTree", "links", "bNodeLink")? {
                let (from_node, to_socket) = (file.pointer(&link, "bNodeLink", "fromnode")?, file.pointer(&link, "bNodeLink", "tosock")?);
                if from_node != 0 && to_socket != 0 {
                    tree.into.insert(to_socket, Link { from_node, from_socket: file.pointer(&link, "bNodeLink", "fromsock")? });
                }
            }
        }
        let tree = Rc::new(tree);
        self.trees.insert(address, tree.clone());
        Ok(tree)
    }

    /// The value a socket holds when nothing is linked to it.
    fn default(&self, socket: &Socket) -> io::Result<Value> {
        let file = self.file;
        let Some(data) = file.block(socket.default)? else { return Ok(ZERO) };
        Ok(match socket.kind {
            0 => grey(file.floats::<1>(&data, "bNodeSocketValueFloat", "value")?[0]),
            SOCKET_VECTOR => {
                let v: [f32; 3] = file.floats(&data, "bNodeSocketValueVector", "value")?;
                [v[0], v[1], v[2], 1.0]
            }
            SOCKET_COLOUR => file.floats(&data, "bNodeSocketValueRGBA", "value")?,
            4 => grey(file.int(&data, "bNodeSocketValueBoolean", "value")? as f32),
            6 => grey(file.int(&data, "bNodeSocketValueInt", "value")? as f32),
            _ => ZERO,
        })
    }

    fn push(&mut self, op: Op, inputs: Vec<Src>) -> u32 {
        self.steps.push(Step { op, inputs });
        (self.steps.len() - 1) as u32
    }

    /// A value as the kind of socket it arrives at wants it.
    fn convert(&mut self, src: Src, from: i32, to: i32) -> Src {
        let number = |kind: i32| matches!(kind, 0 | 4 | 6);
        let op = match from {
            SOCKET_COLOUR if number(to) => Op::Brightness,
            SOCKET_VECTOR if number(to) => Op::Mean,
            _ => return src,
        };
        match src {
            Src::Const(v) => Src::Const(self.program_run(op, &[v])[0]),
            Src::Node(..) => Src::Node(self.push(op, vec![src]), 0),
        }
    }

    /// Run one step that reads no picture, while building.
    fn program_run(&self, op: Op, inputs: &[Value]) -> [Value; OUTS] {
        // A throwaway program: picture steps never come here.
        let empty = Program { steps: Vec::new(), ramps: Vec::new(), pictures: Vec::new() };
        match op {
            Op::Ramp { ramp } => {
                let c = self.ramps[ramp as usize].at(inputs.first().map_or(0.0, |v| v[0]));
                [c, grey(c[3]), ZERO]
            }
            _ => empty.run(op, inputs, [0.0, 0.0]),
        }
    }

    /// What feeds one input of a node: a link's far end, or the socket's own value.
    fn input(&mut self, place: usize, tree: &Rc<Tree>, node: &Node, index: usize) -> io::Result<Src> {
        let Some(socket) = node.inputs.get(index) else { return Ok(Src::Const(ZERO)) };
        if let Some(link) = tree.into.get(&socket.address) {
            if let Some(&from) = tree.by_address.get(&link.from_node) {
                let from = &tree.nodes[from];
                let kind = from.outputs.iter().find(|s| s.address == link.from_socket).map_or(socket.kind, |s| s.kind);
                let src = self.output(place, link.from_node, link.from_socket)?;
                // A reroute passes whatever arrives; the kind is settled where it lands.
                return Ok(if node.kind == "NodeReroute" || from.kind == "NodeReroute" { src } else { self.convert(src, kind, socket.kind) });
            }
        }
        Ok(Src::Const(self.default(socket)?))
    }

    /// What one output socket of a node gives.
    fn output(&mut self, place: usize, node_address: u64, socket: u64) -> io::Result<Src> {
        self.depth += 1;
        if self.depth > 3000 {
            return Err(bad("the shader's nodes are linked too deeply to follow"));
        }
        let result = self.output_inner(place, node_address, socket);
        self.depth -= 1;
        result
    }

    fn output_inner(&mut self, place: usize, node_address: u64, socket: u64) -> io::Result<Src> {
        let zero = Ok(Src::Const(ZERO));
        let tree = self.tree(self.places[place].tree)?;
        let Some(&at) = tree.by_address.get(&node_address) else { return zero };
        let node = &tree.nodes[at];
        let out = node.outputs.iter().position(|s| s.address == socket).unwrap_or(0);
        match node.kind.as_str() {
            "NodeReroute" => self.input(place, &tree, node, 0),
            "ShaderNodeGroup" => {
                if node.id == 0 {
                    return zero;
                }
                let inner = match self.inner.get(&(place, node.address)) {
                    Some(&inner) => inner,
                    None => {
                        self.places.push(Place { tree: node.id, parent: Some((place, node.address)) });
                        self.inner.insert((place, node.address), self.places.len() - 1);
                        self.places.len() - 1
                    }
                };
                let inside = self.tree(node.id)?;
                let wanted = node.outputs.get(out).map_or("", |s| s.identifier.as_str());
                // The output node in use is flagged; without a flag the first one counts.
                let ends: Vec<&Node> = inside.nodes.iter().filter(|n| n.kind == "NodeGroupOutput").collect();
                let Some(end) = ends.iter().find(|n| n.flag & 64 != 0).or(ends.first()) else { return zero };
                match end.inputs.iter().position(|s| s.identifier == wanted) {
                    Some(index) => self.input(inner, &inside, end, index),
                    None => zero,
                }
            }
            "NodeGroupInput" => {
                let Some((above, group)) = self.places[place].parent else { return zero };
                let outer = self.tree(self.places[above].tree)?;
                let Some(&g) = outer.by_address.get(&group) else { return zero };
                let wanted = node.outputs.get(out).map_or("", |s| s.identifier.as_str());
                match outer.nodes[g].inputs.iter().position(|s| s.identifier == wanted) {
                    Some(index) => self.input(above, &outer, &outer.nodes[g], index),
                    None => zero,
                }
            }
            "ShaderNodeTexCoord" | "ShaderNodeUVMap" => {
                if node.outputs.get(out).is_some_and(|s| s.name == "UV") {
                    Ok(Src::Node(self.push(Op::Uv, Vec::new()), 0))
                } else {
                    zero
                }
            }
            "ShaderNodeRGB" | "ShaderNodeValue" => match node.outputs.get(out) {
                Some(socket) => Ok(Src::Const(self.default(socket)?)),
                None => zero,
            },
            _ => {
                // A mix node has one result socket per kind; they all give its one result.
                let slot = if node.kind == "ShaderNodeMix" { 0 } else { out.min(OUTS - 1) };
                if !self.made.contains_key(&(place, node.address)) {
                    let made = self.make(place, &tree, node)?;
                    self.made.insert((place, node.address), made);
                }
                Ok(match &self.made[&(place, node.address)] {
                    Made::Step(n) => Src::Node(*n, slot as u8),
                    Made::Fixed(values) => Src::Const(values[slot]),
                })
            }
        }
    }

    fn picture(&mut self, address: u64) -> io::Result<Option<Arc<Picture>>> {
        if let Some(found) = self.pictures.0.get(&address) {
            return Ok(found.clone());
        }
        let file = self.file;
        let mut found = None;
        match file.image_bytes(address)? {
            Ok(bytes) => match crate::jpeg::picture(&bytes) {
                Ok(mut image) => {
                    let longest = image.width.max(image.height);
                    if longest > SOURCE_SIDE {
                        let side = |v: usize| (v * SOURCE_SIDE / longest).max(1);
                        image = image.resized(side(image.width), side(image.height));
                    }
                    let space = file.image_space(address)?;
                    let srgb = space.is_empty() || space.to_ascii_lowercase().starts_with("srgb");
                    found = Some(Arc::new(Picture { width: image.width, height: image.height, rgba: image.rgba, srgb, bytes }));
                }
                Err(e) => {
                    self.notes.insert(format!("a picture could not be read ({}); it counts as black", e.message));
                }
            },
            Err(why) => {
                self.notes.insert(why);
            }
        }
        self.pictures.0.insert(address, found.clone());
        Ok(found)
    }

    /// Turn one node into a step, or into fixed values when nothing it reads can change.
    fn make(&mut self, place: usize, tree: &Rc<Tree>, node: &Node) -> io::Result<Made> {
        let file = self.file;
        let fixed = |v: Value| Ok(Made::Fixed([v; OUTS]));
        let storage = file.block(node.storage)?;
        let stored = |structure: &str, field: &str| -> io::Result<i32> {
            match &storage {
                Some(data) => file.int(data, structure, field),
                None => Ok(0),
            }
        };
        let (op, keys): (Op, Vec<usize>) = match node.kind.as_str() {
            "ShaderNodeTexImage" => {
                let Some(picture) = self.picture(node.id)? else { return fixed([0.0, 0.0, 0.0, 1.0]) };
                let index = match self.used.iter().position(|p| Arc::ptr_eq(p, &picture)) {
                    Some(index) => index,
                    None => {
                        self.used.push(picture);
                        self.used.len() - 1
                    }
                };
                let vector = find(node, "Vector");
                let placed = node.inputs.get(vector).is_some_and(|s| tree.into.contains_key(&s.address));
                (Op::Picture { picture: index as u32, placed }, if placed { vec![vector] } else { Vec::new() })
            }
            "ShaderNodeMix" => {
                let kind = stored("NodeShaderMix", "data_type")?;
                let blend = stored("NodeShaderMix", "blend_type")?;
                let op = Op::Mix {
                    kind,
                    blend,
                    clamp_factor: stored("NodeShaderMix", "clamp_factor")? != 0,
                    clamp_result: stored("NodeShaderMix", "clamp_result")? != 0,
                };
                let each = kind == SOCKET_VECTOR && stored("NodeShaderMix", "factor_mode")? == 1;
                let names = match kind {
                    SOCKET_COLOUR => ["Factor_Float", "A_Color", "B_Color"],
                    SOCKET_VECTOR => [if each { "Factor_Vector" } else { "Factor_Float" }, "A_Vector", "B_Vector"],
                    _ => ["Factor_Float", "A_Float", "B_Float"],
                };
                (op, names.iter().map(|n| find(node, n)).collect())
            }
            "ShaderNodeMixRGB" => (
                Op::Mix { kind: SOCKET_COLOUR, blend: node.custom1, clamp_factor: true, clamp_result: node.custom2 & 2 != 0 },
                vec![find(node, "Fac"), find(node, "Color1"), find(node, "Color2")],
            ),
            "ShaderNodeMath" => (Op::Math { op: node.custom1, clamp: node.custom2 & 1 != 0 }, vec![0, 1, 2]),
            "ShaderNodeVectorMath" => (
                Op::VectorMath { op: node.custom1 },
                vec![find(node, "Vector"), find(node, "Vector_001"), find(node, "Vector_002"), find(node, "Scale")],
            ),
            "ShaderNodeSeparateColor" | "ShaderNodeCombineColor" => {
                let mode = stored("NodeCombSepColor", "mode")?;
                if mode == 2 {
                    self.notes.insert("a colour is split or joined as hue, saturation and lightness, which is not worked out; it is taken as red, green and blue".to_string());
                }
                if node.kind == "ShaderNodeSeparateColor" {
                    (Op::Separate { hsv: mode == 1 }, vec![find(node, "Color")])
                } else {
                    (Op::Combine { hsv: mode == 1 }, vec![find(node, "Red"), find(node, "Green"), find(node, "Blue")])
                }
            }
            "ShaderNodeSeparateRGB" => (Op::Separate { hsv: false }, vec![find(node, "Image")]),
            "ShaderNodeSeparateXYZ" => (Op::Separate { hsv: false }, vec![find(node, "Vector")]),
            "ShaderNodeCombineRGB" => (Op::Combine { hsv: false }, vec![find(node, "R"), find(node, "G"), find(node, "B")]),
            "ShaderNodeCombineXYZ" => (Op::Combine { hsv: false }, vec![find(node, "X"), find(node, "Y"), find(node, "Z")]),
            "ShaderNodeClamp" => (Op::Clamp { range: node.custom1 == 1 }, vec![find(node, "Value"), find(node, "Min"), find(node, "Max")]),
            "ShaderNodeGamma" => (Op::Gamma, vec![find(node, "Color"), find(node, "Gamma")]),
            "ShaderNodeInvert" => (Op::Invert, vec![find(node, "Fac"), find(node, "Color")]),
            "ShaderNodeValToRGB" => {
                let Some(band) = &storage else { return fixed(ZERO) };
                let count = file.int(band, "ColorBand", "tot")?.clamp(0, 32) as usize;
                let stops = file.bytes(band, "ColorBand", "data")?;
                let size = file.structure("CBData")?.size;
                let mut list = Vec::with_capacity(count);
                for stop in stops.chunks_exact(size).take(count) {
                    let part = |name: &str| file.floats::<1>(stop, "CBData", name).map(|v| v[0]);
                    list.push(([part("r")?, part("g")?, part("b")?, part("a")?], part("pos")?));
                }
                list.sort_by(|a, b| a.1.total_cmp(&b.1));
                let kind = file.int(band, "ColorBand", "ipotype")?;
                if matches!(kind, 2 | 3) {
                    self.notes.insert("a colour ramp is curved between its stops; it is taken as straight".to_string());
                }
                self.ramps.push(Ramp { stops: list, kind });
                (Op::Ramp { ramp: (self.ramps.len() - 1) as u32 }, vec![find(node, "Fac")])
            }
            "ShaderNodeMapping" => (
                Op::Mapping { kind: node.custom1 },
                vec![find(node, "Vector"), find(node, "Location"), find(node, "Rotation"), find(node, "Scale")],
            ),
            // The surface direction is kept as the colours of a normal picture: a normal
            // map node passes its colours on, and a bump node passes what arrives.
            "ShaderNodeNormalMap" => (Op::Pass, vec![find(node, "Color")]),
            "ShaderNodeBump" => {
                let normal = find(node, "Normal");
                let height = find(node, "Height");
                let linked = |index: usize| node.inputs.get(index).is_some_and(|s| tree.into.contains_key(&s.address));
                if !linked(height) {
                    if !linked(normal) {
                        return fixed([0.5, 0.5, 1.0, 1.0]);
                    }
                    (Op::Pass, vec![normal])
                } else {
                    self.notes.insert(
                        "height bumps take one size for the whole material (the mesh's mean width across its UV map), so their depth differs a little where the map is stretched".to_string(),
                    );
                    let mut inputs = Vec::with_capacity(6);
                    for key in [find(node, "Strength"), find(node, "Distance"), height] {
                        inputs.push(self.input(place, tree, node, key)?);
                    }
                    inputs.push(if linked(normal) { self.input(place, tree, node, normal)? } else { Src::Const([0.5, 0.5, 1.0, 1.0]) });
                    inputs.extend([Src::Const(ZERO); 2]);
                    let fixed_inputs: Option<Vec<Value>> = inputs.iter().map(|s| if let Src::Const(v) = s { Some(*v) } else { None }).collect();
                    let op = Op::Bump { invert: node.custom1 != 0, span: self.span };
                    return Ok(match fixed_inputs {
                        Some(values) => Made::Fixed(self.program_run(op, &values)),
                        None => Made::Step(self.push(op, inputs)),
                    });
                }
            }
            "ShaderNodeTexNoise" => {
                let vector = find(node, "Vector");
                let placed = node.inputs.get(vector).is_some_and(|s| tree.into.contains_key(&s.address));
                let dimensions = stored("NodeTexNoise", "dimensions").unwrap_or(3);
                if !placed && dimensions != 1 {
                    self.notes.insert(
                        "a noise pattern is laid over the UV map instead of over the object, and its grain is this program's own, so it differs from the source in detail".to_string(),
                    );
                } else {
                    self.notes.insert("a noise pattern's grain is this program's own, so it differs from the source in detail".to_string());
                }
                if stored("NodeTexNoise", "type").unwrap_or(1) != 1 {
                    self.notes.insert("a noise pattern of a special kind is taken as the plain kind".to_string());
                }
                let normalize = stored("NodeTexNoise", "normalize").unwrap_or(1) != 0;
                let keys = ["W", "Scale", "Detail", "Roughness", "Lacunarity", "Distortion"].map(|key| find(node, key));
                // The colour is left out in `bake` when nothing reads it.
                (Op::Noise { placed, dimensions: dimensions.clamp(1, 4) as u8, normalize, colour: true }, std::iter::once(vector).chain(keys).collect())
            }
            other => {
                self.notes.insert(format!("the node {other} is not worked out; it counts as black"));
                return fixed(ZERO);
            }
        };
        let mut inputs = Vec::with_capacity(keys.len());
        for key in keys {
            inputs.push(self.input(place, tree, node, key)?);
        }
        // With nothing that changes from pixel to pixel, the result is worked out now.
        let fixed_inputs: Option<Vec<Value>> = inputs.iter().map(|s| if let Src::Const(v) = s { Some(*v) } else { None }).collect();
        match (fixed_inputs, op) {
            (_, Op::Picture { .. } | Op::Uv | Op::Noise { placed: false, .. }) | (None, _) => Ok(Made::Step(self.push(op, inputs))),
            (Some(values), _) => Ok(Made::Fixed(self.program_run(op, &values))),
        }
    }

    /// The first surface shader node, in the material's own tree or inside its groups.
    fn shader(&mut self, place: usize, depth: usize) -> io::Result<Option<(usize, u64)>> {
        let tree = self.tree(self.places[place].tree)?;
        if let Some(node) = tree.nodes.iter().find(|n| n.kind == "ShaderNodeBsdfPrincipled") {
            return Ok(Some((place, node.address)));
        }
        if depth == 0 {
            return Ok(None);
        }
        for node in tree.nodes.iter().filter(|n| n.kind == "ShaderNodeGroup" && n.id != 0) {
            self.places.push(Place { tree: node.id, parent: Some((place, node.address)) });
            let inner = self.places.len() - 1;
            self.inner.insert((place, node.address), inner);
            if let Some(found) = self.shader(inner, depth - 1)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
}

/// The colour, normal and roughness pictures of a material, worked out from its shader
/// nodes, and what could not be worked out. A picture linked straight to the shader is
/// passed on as the file it came from.
pub(crate) fn material_images(file: &Blend, material: u64, pictures: &mut Pictures, span: f32) -> io::Result<(Images, Vec<String>)> {
    let mut images = Images::default();
    let Some(data) = file.block(material)? else { return Ok((images, Vec::new())) };
    let root = file.pointer(&data, "Material", "nodetree")?;
    if root == 0 {
        return Ok((images, Vec::new()));
    }
    let mut builder = Builder {
        file,
        pictures,
        trees: HashMap::new(),
        places: vec![Place { tree: root, parent: None }],
        inner: HashMap::new(),
        made: HashMap::new(),
        steps: Vec::new(),
        ramps: Vec::new(),
        used: Vec::new(),
        notes: BTreeSet::new(),
        depth: 0,
        span: if span > 1e-6 { span } else { 1.0 },
    };
    let Some((place, shader)) = builder.shader(0, 4)? else {
        return Ok((images, vec!["no surface shader node this program follows; it gets no pictures".to_string()]));
    };
    let tree = builder.tree(builder.places[place].tree)?;
    let node = &tree.nodes[tree.by_address[&shader]];
    let linked = |name: &str| node.inputs.get(find(node, name)).is_some_and(|s| tree.into.contains_key(&s.address));
    // (input, stored with the display curve, wanted even when it is one fixed value)
    let wanted = [("Base Color", true, true), ("Normal", false, false), ("Roughness", false, false), ("Metallic", false, true)];
    let mut sources = Vec::new();
    for (name, colour, always) in wanted {
        let src = if linked(name) || always { Some(builder.input(place, &tree, node, find(node, name))?) } else { None };
        sources.push((src, colour));
    }
    let notes: Vec<String> = builder.notes.iter().cloned().collect();
    let program = Program { steps: builder.steps, ramps: builder.ramps, pictures: builder.used };

    // What each input needs: nothing, the file of the one picture it is, or working out.
    let mut direct: Vec<Option<Vec<u8>>> = vec![None; sources.len()];
    let mut targets = Vec::new();
    for (i, (src, colour)) in sources.iter().enumerate() {
        match src {
            Some(Src::Node(n, 0)) => match program.steps[*n as usize].op {
                Op::Picture { picture, placed: false } => direct[i] = Some(program.pictures[picture as usize].bytes.clone()),
                _ => targets.push((i, src.expect("matched above"), *colour)),
            },
            Some(Src::Node(..)) => targets.push((i, src.expect("matched above"), *colour)),
            // One fixed colour is still a picture; a fixed roughness or normal is not.
            Some(Src::Const(v)) if i == 0 => {
                let byte = |c: f32| (linear_to_srgb(c) * 255.0 + 0.5) as u8;
                let pixel = [byte(v[0]), byte(v[1]), byte(v[2]), 255];
                direct[i] = Some(crate::png::encode(&Image { width: 4, height: 4, rgba: pixel.repeat(16) }));
            }
            Some(Src::Const(v)) if i == 3 => images.metal_fixed = (v[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            _ => {}
        }
    }
    if !targets.is_empty() {
        let longest = program.pictures.iter().map(|p| p.width.max(p.height)).max().unwrap_or(BAKE_SIDE);
        let side = longest.clamp(64, BAKE_SIDE).next_power_of_two().min(BAKE_SIDE);
        let list: Vec<(Src, bool)> = targets.iter().map(|t| (t.1, t.2)).collect();
        let baked = program.bake(&list, side);
        // Each picture is compressed on its own thread.
        let encoded: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let handles: Vec<_> = baked.iter().map(|image| scope.spawn(move || crate::png::encode(image))).collect();
            handles.into_iter().map(|h| h.join().expect("a picture worker stopped")).collect()
        });
        for ((i, _, _), bytes) in targets.iter().zip(encoded) {
            direct[*i] = Some(bytes);
        }
    }
    let mut direct = direct.into_iter();
    images.colour = direct.next().flatten();
    images.normal = direct.next().flatten();
    images.roughness = direct.next().flatten();
    images.metal = direct.next().flatten();
    Ok((images, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Value, b: Value) -> bool {
        a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn blend_modes_follow_their_formulas() {
        let (a, b) = ([0.2, 0.5, 0.8, 1.0], [0.5, 0.5, 0.25, 1.0]);
        assert!(close(blend(0, 0.25, a, b), [0.275, 0.5, 0.6625, 1.0]));
        assert!(close(blend(1, 1.0, a, b), [0.7, 1.0, 1.05, 1.0]));
        assert!(close(blend(2, 1.0, a, b), [0.1, 0.25, 0.2, 1.0]));
        assert!(close(blend(2, 0.0, a, b), a));
        assert!(close(blend(4, 1.0, a, b), [0.6, 0.75, 0.85, 1.0]));
        assert!(close(blend(9, 1.0, a, b), [0.2, 0.5, 0.7, 1.0]));
        // A hue taken from another colour keeps the first one's brightness.
        let hue = blend(12, 1.0, [1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.5, 1.0]);
        assert!(close(hue, [0.0, 0.0, 1.0, 1.0]));
    }

    #[test]
    fn colours_survive_a_trip_through_hue_saturation_and_value() {
        for c in [[0.2, 0.5, 0.8, 1.0], [0.9, 0.1, 0.1, 1.0], [0.3, 0.3, 0.3, 1.0], [0.0, 1.0, 0.5, 1.0]] {
            assert!(close(hsv_to_rgb(rgb_to_hsv(c), 1.0), c), "{c:?}");
        }
    }

    #[test]
    fn number_and_vector_operations() {
        assert_eq!(math(3, 1.0, 0.0, 0.0), 0.0);
        assert_eq!(math(15, 1.0, 2.0, 0.0), 1.0);
        assert!((math(34, 1.25, 1.0, 0.0) - 0.25).abs() < 1e-6);
        assert!((math(36, 2.0, 3.0, 1.0) - 7.0).abs() < 1e-6);
        let (cross, _) = vector_math(4, [1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], ZERO, 0.0);
        assert!(close(cross, [0.0, 0.0, 1.0, 1.0]));
        assert!((vector_math(7, [1.0, 2.0, 3.0, 1.0], [4.0, 5.0, 6.0, 1.0], ZERO, 0.0).1 - 32.0).abs() < 1e-5);
    }

    #[test]
    fn noise_is_smooth_bounded_and_varied() {
        let (mut low, mut high, mut sum) = (f32::MAX, f32::MIN, 0.0);
        let mut last = gradient_noise([0.0, 0.3, 0.7]);
        for n in 0..4000 {
            let x = n as f32 * 0.01;
            let v = gradient_noise([x, 0.3 + x * 0.37, 0.7 - x * 0.21]);
            assert!((v - last).abs() < 0.08, "a jump of {} at {x}", (v - last).abs());
            (low, high, sum, last) = (low.min(v), high.max(v), sum + v, v);
        }
        assert!(low > -1.2 && high < 1.2 && low < -0.5 && high > 0.5, "{low} to {high}");
        assert!((sum / 4000.0).abs() < 0.1);
        assert_eq!(gradient_noise([3.0, -2.0, 7.0]), 0.0);
        // More layers add finer grain without leaving the range.
        let rough = fractal([0.4, 1.3, 2.2], 4.5, 0.5, 2.0);
        assert!(rough.abs() < 1.2 && rough != fractal([0.4, 1.3, 2.2], 0.0, 0.5, 2.0));
    }

    #[test]
    fn a_height_that_rises_along_u_leans_the_surface_back_along_u() {
        // The height is the U coordinate, so its slope is one each metre along U.
        let steps = vec![
            Step { op: Op::Uv, inputs: Vec::new() },
            Step { op: Op::Separate { hsv: false }, inputs: vec![Src::Node(0, 0)] },
            Step {
                op: Op::Bump { invert: false, span: 1.0 },
                inputs: vec![Src::Const(grey(1.0)), Src::Const(grey(1.0)), Src::Node(1, 0), Src::Const([0.5, 0.5, 1.0, 1.0]), Src::Const(ZERO), Src::Const(ZERO)],
            },
        ];
        let program = Program { steps, ramps: Vec::new(), pictures: Vec::new() };
        let image = &program.bake(&[(Src::Node(2, 0), false)], 8)[0];
        let want = (0.5 - 0.5 / 2f32.sqrt(), 0.5 + 0.5 / 2f32.sqrt());
        for pixel in image.rgba.chunks_exact(4) {
            assert!((pixel[0] as f32 / 255.0 - want.0).abs() < 0.01, "{pixel:?}");
            assert_eq!(pixel[1], 128);
            assert!((pixel[2] as f32 / 255.0 - want.1).abs() < 0.01, "{pixel:?}");
        }
    }

    #[test]
    fn a_ramp_blends_between_its_stops() {
        let ramp = Ramp { stops: vec![([0.0, 0.0, 0.0, 1.0], 0.25), ([1.0, 0.5, 0.0, 1.0], 0.75)], kind: 0 };
        assert!(close(ramp.at(0.0), [0.0, 0.0, 0.0, 1.0]));
        assert!(close(ramp.at(0.5), [0.5, 0.25, 0.0, 1.0]));
        assert!(close(ramp.at(1.0), [1.0, 0.5, 0.0, 1.0]));
        let stepped = Ramp { stops: ramp.stops.clone(), kind: 4 };
        assert!(close(stepped.at(0.5), [0.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn a_program_mixes_two_pictures_by_a_third() {
        let flat = |r: u8, g: u8, b: u8| Arc::new(Picture { width: 2, height: 2, rgba: [r, g, b, 255].repeat(4), srgb: false, bytes: Vec::new() });
        // The mask is black on the left half and white on the right.
        let mask = Arc::new(Picture { width: 2, height: 1, rgba: vec![0, 0, 0, 255, 255, 255, 255, 255], srgb: false, bytes: Vec::new() });
        let program = Program {
            steps: vec![
                Step { op: Op::Picture { picture: 0, placed: false }, inputs: Vec::new() },
                Step { op: Op::Picture { picture: 1, placed: false }, inputs: Vec::new() },
                Step { op: Op::Picture { picture: 2, placed: false }, inputs: Vec::new() },
                Step { op: Op::Brightness, inputs: vec![Src::Node(2, 0)] },
                Step {
                    op: Op::Mix { kind: SOCKET_COLOUR, blend: 0, clamp_factor: true, clamp_result: false },
                    inputs: vec![Src::Node(3, 0), Src::Node(0, 0), Src::Node(1, 0)],
                },
            ],
            ramps: Vec::new(),
            pictures: vec![flat(255, 0, 0), flat(0, 0, 255), mask],
        };
        let out = &program.bake(&[(Src::Node(4, 0), false)], 64)[0];
        // Pixels are blended with their neighbours, so the halves are close, not exact.
        let near = |x: usize, y: usize, want: [u8; 3]| out.rgba[(y * 64 + x) * 4..][..3].iter().zip(want).all(|(a, b)| a.abs_diff(b) < 12);
        assert!(near(16, 10, [255, 0, 0]));
        assert!(near(48, 50, [0, 0, 255]));
    }
}
