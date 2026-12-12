//! Pictures of a posed mesh: a front view and a side view drawn side by side, shaded by how
//! squarely each triangle faces the eye, with the ground (z = 0) drawn as a line.
//!
//! The figure faces +y, its right is +x and up is +z. The front view looks at its face (its
//! right on the picture's left); the side view looks at its right side (its front on the
//! picture's right). Both views use one scale, given by the box they are to hold, so pictures
//! of the frames of one clip line up.

use crate::dds::Image;

type V3 = [f32; 3];

/// The size of each view, in pixels.
pub const SIDE: usize = 512;

/// A box in the skeleton's space, to frame every picture of a clip the same.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub low: V3,
    pub high: V3,
}

impl Frame {
    /// The box around points, with the ground and a margin in it.
    pub fn around<'a>(points: impl Iterator<Item = &'a V3>) -> Frame {
        let (mut low, mut high) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in points {
            for k in 0..3 {
                low[k] = low[k].min(p[k]);
                high[k] = high[k].max(p[k]);
            }
        }
        low[2] = low[2].min(0.0);
        let margin = (0..3).map(|k| high[k] - low[k]).fold(0.0, f32::max) * 0.05 + 0.01;
        Frame { low: low.map(|v| v - margin), high: high.map(|v| v + margin) }
    }
}

/// Draw one view into `image` at column `left`: `across` maps a point to its distance
/// across the picture, `depth` to its nearness to the eye.
fn view(image: &mut Image, left: usize, positions: &[V3], triangles: &[[u32; 3]], frame: &Frame, across: &dyn Fn(V3) -> f32, depth: &dyn Fn(V3) -> f32, span: (f32, f32), eye: V3) {
    let (lo, hi) = span;
    // One scale for both views (the box's largest side), so heights and the ground line up.
    let size = (0..3).map(|k| frame.high[k] - frame.low[k]).fold(1e-6, f32::max);
    let lo = lo - ((size - (hi - lo)) * 0.5);
    let scale = (SIDE as f32 - 1.0) / size;
    let to_pixel = |p: V3| ((across(p) - lo) * scale, (frame.high[2] - p[2]) * scale);
    let mut nearest = vec![f32::NEG_INFINITY; SIDE * SIDE];
    for t in triangles {
        let c = t.map(|i| positions[i as usize]);
        let n = {
            let (a, b) = ([c[1][0] - c[0][0], c[1][1] - c[0][1], c[1][2] - c[0][2]], [c[2][0] - c[0][0], c[2][1] - c[0][1], c[2][2] - c[0][2]]);
            let n = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if l < 1e-12 {
                continue;
            }
            [n[0] / l, n[1] / l, n[2] / l]
        };
        let light = 0.25 + 0.75 * (n[0] * eye[0] + n[1] * eye[1] + n[2] * eye[2]).abs();
        let shade = (light * 220.0) as u8;
        let p = c.map(to_pixel);
        let d = c.map(depth);
        let (x0, x1) = (p.iter().map(|q| q.0).fold(f32::INFINITY, f32::min).max(0.0) as usize, p.iter().map(|q| q.0).fold(f32::NEG_INFINITY, f32::max).min(SIDE as f32 - 1.0));
        let (y0, y1) = (p.iter().map(|q| q.1).fold(f32::INFINITY, f32::min).max(0.0) as usize, p.iter().map(|q| q.1).fold(f32::NEG_INFINITY, f32::max).min(SIDE as f32 - 1.0));
        if x1 < 0.0 || y1 < 0.0 {
            continue;
        }
        let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
        if area.abs() < 1e-9 {
            continue;
        }
        for y in y0..=y1 as usize {
            for x in x0..=x1 as usize {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((p[1].0 - px) * (p[2].1 - py) - (p[2].0 - px) * (p[1].1 - py)) / area;
                let w1 = ((p[2].0 - px) * (p[0].1 - py) - (p[0].0 - px) * (p[2].1 - py)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * d[0] + w1 * d[1] + w2 * d[2];
                let at = y * SIDE + x;
                if z > nearest[at] {
                    nearest[at] = z;
                    let o = (y * image.width + left + x) * 4;
                    image.rgba[o..o + 4].copy_from_slice(&[shade, shade, shade.saturating_add(20), 255]);
                }
            }
        }
    }
    // The ground.
    let ground = ((frame.high[2] - 0.0) * scale).round();
    if ground >= 0.0 && (ground as usize) < SIDE {
        let y = ground as usize;
        for x in 0..SIDE {
            let o = (y * image.width + left + x) * 4;
            image.rgba[o..o + 4].copy_from_slice(&[200, 40, 40, 255]);
        }
    }
}

/// A front view and a side view of a posed mesh, side by side.
pub fn picture(positions: &[V3], triangles: &[[u32; 3]], frame: &Frame) -> Image {
    let mut image = Image { width: SIDE * 2, height: SIDE, rgba: [245u8, 245, 240, 255].repeat(SIDE * SIDE * 2) };
    // Front: the figure's right (+x) on the picture's left; nearer is larger y.
    view(&mut image, 0, positions, triangles, frame, &|p| -p[0], &|p| p[1], (-frame.high[0], -frame.low[0]), [0.0, 1.0, 0.0]);
    // Side: from the figure's right; its front (+y) on the picture's right; nearer is larger x.
    view(&mut image, SIDE, positions, triangles, frame, &|p| p[1], &|p| p[0], (frame.low[1], frame.high[1]), [1.0, 0.0, 0.0]);
    // A line between the views.
    for y in 0..SIDE {
        let o = (y * image.width + SIDE) * 4;
        image.rgba[o..o + 4].copy_from_slice(&[120, 120, 120, 255]);
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_above_the_ground_is_drawn_in_both_views_with_the_ground_below_it() {
        // A thin wall 1 m wide (x), 1 m high (z, from 0.5 to 1.5), facing +y.
        let positions = vec![[-0.5, 0.0, 0.5], [0.5, 0.0, 0.5], [0.5, 0.0, 1.5], [-0.5, 0.0, 1.5]];
        let triangles = vec![[0, 1, 2], [0, 2, 3]];
        let frame = Frame::around(positions.iter());
        assert_eq!(frame.low[2] < 0.0, true);
        let image = picture(&positions, &triangles, &frame);
        assert_eq!((image.width, image.height), (SIDE * 2, SIDE));
        let pixel = |x: usize, y: usize| &image.rgba[(y * image.width + x) * 4..(y * image.width + x) * 4 + 4];
        let row_of = |z: f32| (((frame.high[2] - z) / (frame.high[2] - frame.low[2])) * (SIDE as f32 - 1.0)) as usize;
        // The front view's middle at 1 m high is the wall, lit full on.
        assert_eq!(pixel(SIDE / 2, row_of(1.0)), [220, 220, 240, 255]);
        // Below the wall at 0.25 m: the background; the ground line is red.
        assert_eq!(pixel(SIDE / 2, row_of(0.25)), [245, 245, 240, 255]);
        let ground = (frame.high[2] * (SIDE as f32 - 1.0) / (frame.high[2] - frame.low[2])).round() as usize;
        assert_eq!(pixel(10, ground), [200, 40, 40, 255]);
    }
}
