//! Reading JPEG pictures: baseline and progressive, 8 bits a sample, grey or colour, with
//! Huffman coding. Written from the format's specification (ITU-T T.81) and JFIF.
//!
//! Not read: arithmetic coding, lossless and hierarchical files, 12-bit samples, and
//! four-channel (CMYK) pictures.

use crate::bytes::{Error, Result};
use crate::dds::Image;

const MAX_SIDE: usize = 16384;

/// Where each coefficient of a block sits when they are stored in their zigzag order.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43,
    36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Read a picture file of either kind this program reads: PNG or JPEG.
pub fn picture(data: &[u8]) -> Result<Image> {
    if data.starts_with(&[0xFF, 0xD8]) {
        decode(data)
    } else {
        crate::png::decode(data)
    }
}

fn fail<T>(at: usize, message: &str) -> Result<T> {
    Err(Error::new(at, format!("JPEG picture: {message}")))
}

/// A Huffman code: codes of up to 9 bits are looked up directly, longer ones by length.
#[derive(Clone)]
struct Code {
    /// For each 9-bit run: (symbol, code length), length 0 when the code is longer.
    quick: Vec<(u8, u8)>,
    /// For each length: the largest code of that length, or -1.
    largest: [i32; 17],
    /// For each length: where its symbols start in `symbols`, less its smallest code.
    offset: [i32; 17],
    symbols: Vec<u8>,
}

impl Code {
    fn new(counts: &[u8; 16], symbols: &[u8]) -> Code {
        let mut code = Code { quick: vec![(0, 0); 512], largest: [-1; 17], offset: [0; 17], symbols: symbols.to_vec() };
        let (mut next, mut index) = (0i32, 0i32);
        for length in 1..=16usize {
            let count = counts[length - 1] as i32;
            code.offset[length] = index - next;
            if count > 0 {
                code.largest[length] = next + count - 1;
                if length <= 9 {
                    for n in 0..count {
                        let symbol = symbols[(index + n) as usize];
                        let first = ((next + n) as usize) << (9 - length);
                        for slot in first..first + (1 << (9 - length)) {
                            code.quick[slot] = (symbol, length as u8);
                        }
                    }
                }
            }
            index += count;
            next = (next + count) << 1;
        }
        code
    }
}

/// The entropy-coded bits of a scan: bytes with their stuffing removed, read highest bit
/// first. After a marker, or the end of the data, zeros follow.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u32,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 24 {
            let mut byte = 0;
            if let Some(&b) = self.data.get(self.at) {
                if b != 0xFF {
                    byte = b;
                    self.at += 1;
                } else if self.data.get(self.at + 1) == Some(&0) {
                    byte = 0xFF;
                    self.at += 2;
                }
                // Otherwise a marker: stay on it and feed zeros.
            }
            self.held |= (byte as u32) << (24 - self.count);
            self.count += 8;
        }
    }

    fn bits(&mut self, count: u32) -> i32 {
        if count == 0 {
            return 0;
        }
        self.fill();
        let value = self.held >> (32 - count);
        self.held <<= count;
        self.count -= count;
        value as i32
    }

    fn symbol(&mut self, code: &Code) -> Result<u8> {
        self.fill();
        let (symbol, length) = code.quick[(self.held >> 23) as usize];
        if length > 0 {
            self.held <<= length;
            self.count -= length as u32;
            return Ok(symbol);
        }
        let mut value = (self.held >> 22) as i32;
        for length in 10..=16usize {
            if value <= code.largest[length] {
                self.held <<= length;
                self.count -= length as u32;
                return match code.symbols.get((code.offset[length] + value) as usize) {
                    Some(&symbol) => Ok(symbol),
                    None => fail(self.at, "a code names a symbol outside its table"),
                };
            }
            value = (value << 1) | ((self.held >> (31 - length)) & 1) as i32;
        }
        fail(self.at, "the data holds a code that is in no table")
    }

    /// A value of `count` bits whose top bit says whether it is positive.
    fn signed(&mut self, count: u32) -> i32 {
        if count == 0 {
            return 0;
        }
        let value = self.bits(count);
        if value < 1 << (count - 1) { value - (1 << count) + 1 } else { value }
    }

    /// Start again after a restart marker: drop what is held and step over the marker.
    fn restart(&mut self) {
        self.held = 0;
        self.count = 0;
        while self.at + 1 < self.data.len() {
            if self.data[self.at] == 0xFF && (0xD0..=0xD7).contains(&self.data[self.at + 1]) {
                self.at += 2;
                return;
            }
            if self.data[self.at] == 0xFF && self.data[self.at + 1] != 0 && self.data[self.at + 1] != 0xFF {
                return;
            }
            self.at += 1;
        }
    }
}

struct Component {
    id: u8,
    across: usize,
    down: usize,
    table: usize,
    /// How many blocks the stored plane is wide and high: whole coding units.
    blocks_wide: usize,
    blocks_high: usize,
    /// 64 coefficients a block, in natural order.
    coefficients: Vec<i16>,
}

struct ScanPart {
    component: usize,
    dc: usize,
    ac: usize,
    predicted: i32,
}

/// One block in a progressive scan, or a whole block in a sequential one.
#[allow(clippy::too_many_arguments)]
fn block(
    bits: &mut Bits,
    c: &mut [i16],
    part: &mut ScanPart,
    dc: Option<&Code>,
    ac: Option<&Code>,
    progressive: bool,
    (first, last, high, low): (usize, usize, u32, u32),
    run: &mut u32,
) -> Result<()> {
    let missing = || Error::new(bits.at, "JPEG picture: a scan uses a code table that was never given");
    if !progressive {
        let dc = dc.ok_or_else(missing)?;
        let ac = ac.ok_or_else(missing)?;
        let size = bits.symbol(dc)? as u32;
        part.predicted += bits.signed(size.min(16));
        c[0] = part.predicted as i16;
        let mut k = 1;
        while k < 64 {
            let rs = bits.symbol(ac)?;
            let (zeros, size) = ((rs >> 4) as usize, (rs & 15) as u32);
            if size == 0 {
                if zeros == 15 {
                    k += 16;
                    continue;
                }
                break;
            }
            k += zeros;
            if k > 63 {
                return fail(bits.at, "a block runs past its 64 values");
            }
            c[ZIGZAG[k]] = bits.signed(size) as i16;
            k += 1;
        }
        return Ok(());
    }
    if first == 0 {
        if high == 0 {
            let size = bits.symbol(dc.ok_or_else(missing)?)? as u32;
            part.predicted += bits.signed(size.min(16));
            c[0] = (part.predicted << low) as i16;
        } else if bits.bits(1) != 0 {
            c[0] |= 1 << low;
        }
        return Ok(());
    }
    let ac = ac.ok_or_else(missing)?;
    if high == 0 {
        // The first pass over these values: runs of zeros, then a value's top bits.
        if *run > 0 {
            *run -= 1;
            return Ok(());
        }
        let mut k = first;
        while k <= last {
            let rs = bits.symbol(ac)?;
            let (zeros, size) = ((rs >> 4) as u32, (rs & 15) as u32);
            if size == 0 {
                if zeros < 15 {
                    *run = (1 << zeros) - 1;
                    if zeros > 0 {
                        *run += bits.bits(zeros) as u32;
                    }
                    break;
                }
                k += 16;
            } else {
                k += zeros as usize;
                if k > 63 {
                    return fail(bits.at, "a block runs past its 64 values");
                }
                c[ZIGZAG[k]] = (bits.signed(size) << low) as i16;
                k += 1;
            }
        }
        return Ok(());
    }
    // A later pass: one more bit for every value already known, and new values of size one.
    let (plus, minus) = (1i16 << low, (-1i16) << low);
    let refine = |bits: &mut Bits, value: &mut i16| {
        if bits.bits(1) != 0 && *value & plus == 0 {
            *value += if *value >= 0 { plus } else { minus };
        }
    };
    let mut k = first;
    if *run == 0 {
        while k <= last {
            let rs = bits.symbol(ac)?;
            let (mut zeros, size) = ((rs >> 4) as u32, (rs & 15) as u32);
            let mut new = 0i16;
            if size == 0 {
                if zeros < 15 {
                    *run = 1 << zeros;
                    if zeros > 0 {
                        *run += bits.bits(zeros) as u32;
                    }
                    break;
                }
            } else {
                new = if bits.bits(1) != 0 { plus } else { minus };
            }
            while k <= last {
                let value = &mut c[ZIGZAG[k]];
                if *value != 0 {
                    refine(bits, value);
                } else {
                    if zeros == 0 {
                        if new != 0 {
                            *value = new;
                        }
                        k += 1;
                        break;
                    }
                    zeros -= 1;
                }
                k += 1;
            }
        }
    }
    if *run > 0 {
        while k <= last {
            let value = &mut c[ZIGZAG[k]];
            if *value != 0 {
                refine(bits, value);
            }
            k += 1;
        }
        *run -= 1;
    }
    Ok(())
}

/// A block of coefficients, scaled by its table, as 64 samples.
fn samples(coefficients: &[i16], table: &[u16; 64], basis: &[[f32; 8]; 8], out: &mut [u8; 64]) {
    let mut half = [0.0f32; 64];
    // Rows, then columns.
    for row in 0..8 {
        let f: [f32; 8] = std::array::from_fn(|u| coefficients[row * 8 + u] as f32 * table[row * 8 + u] as f32);
        if f[1..].iter().all(|v| *v == 0.0) {
            half[row * 8..row * 8 + 8].fill(f[0] * basis[0][0]);
            continue;
        }
        for x in 0..8 {
            half[row * 8 + x] = (0..8).map(|u| f[u] * basis[x][u]).sum();
        }
    }
    for column in 0..8 {
        for y in 0..8 {
            let value: f32 = (0..8).map(|v| half[v * 8 + column] * basis[y][v]).sum();
            out[y * 8 + column] = (value / 4.0 + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Decode a JPEG picture.
pub fn decode(data: &[u8]) -> Result<Image> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return fail(0, "the data does not start like one");
    }
    let mut tables: [Option<[u16; 64]>; 4] = [None; 4];
    let mut dc: [Option<Code>; 4] = [None, None, None, None];
    let mut ac: [Option<Code>; 4] = [None, None, None, None];
    let mut components: Vec<Component> = Vec::new();
    let (mut width, mut height, mut progressive, mut interval) = (0usize, 0usize, false, 0usize);
    let (mut widest, mut tallest) = (1usize, 1usize);
    // What an Adobe marker says about the colours: 0 as they are, 1 brightness and two colour differences.
    let mut transform: Option<u8> = None;
    let mut scans = 0;
    let mut at = 2;
    loop {
        // To the next marker, over any fill bytes.
        while at < data.len() && data[at] != 0xFF {
            at += 1;
        }
        while at < data.len() && data[at] == 0xFF {
            at += 1;
        }
        let Some(&marker) = data.get(at) else { break };
        at += 1;
        if marker == 0xD9 {
            break;
        }
        if marker == 0 || (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            continue;
        }
        let Some(size) = data.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize) else { return fail(at, "a part's size is cut off") };
        let Some(body) = data.get(at + 2..at + size.max(2)) else { return fail(at, "a part runs past the end") };
        let start = at;
        at += size.max(2);
        match marker {
            0xDB => {
                let mut rest = body;
                while let Some(&head) = rest.first() {
                    let (wide, slot) = (head >> 4 != 0, (head & 15) as usize);
                    let bytes = if wide { 128 } else { 64 };
                    if slot > 3 || rest.len() < 1 + bytes {
                        return fail(start, "a scaling table is cut off or misnumbered");
                    }
                    let mut table = [0u16; 64];
                    for k in 0..64 {
                        table[ZIGZAG[k]] = if wide { u16::from_be_bytes([rest[1 + k * 2], rest[2 + k * 2]]) } else { rest[1 + k] as u16 };
                    }
                    tables[slot] = Some(table);
                    rest = &rest[1 + bytes..];
                }
            }
            0xC4 => {
                let mut rest = body;
                while rest.len() >= 17 {
                    let (class, slot) = (rest[0] >> 4, (rest[0] & 15) as usize);
                    let counts: [u8; 16] = std::array::from_fn(|i| rest[1 + i]);
                    let total: usize = counts.iter().map(|c| *c as usize).sum();
                    if slot > 3 || class > 1 || rest.len() < 17 + total || total > 256 {
                        return fail(start, "a code table is cut off or misnumbered");
                    }
                    let code = Code::new(&counts, &rest[17..17 + total]);
                    if class == 0 {
                        dc[slot] = Some(code);
                    } else {
                        ac[slot] = Some(code);
                    }
                    rest = &rest[17 + total..];
                }
            }
            0xC0..=0xC2 => {
                if !components.is_empty() {
                    return fail(start, "more than one frame");
                }
                if body.len() < 6 || body[0] != 8 {
                    return fail(start, "only 8 bits a sample are read");
                }
                progressive = marker == 0xC2;
                height = u16::from_be_bytes([body[1], body[2]]) as usize;
                width = u16::from_be_bytes([body[3], body[4]]) as usize;
                let count = body[5] as usize;
                if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
                    return fail(start, "the size is zero or too large");
                }
                if count == 4 {
                    return fail(start, "four-channel (CMYK) pictures are not read");
                }
                if (count != 1 && count != 3) || body.len() < 6 + count * 3 {
                    return fail(start, "the frame names an unusual number of channels");
                }
                for n in 0..count {
                    let b = &body[6 + n * 3..];
                    let (across, down) = ((b[1] >> 4) as usize, (b[1] & 15) as usize);
                    if !(1..=4).contains(&across) || !(1..=4).contains(&down) || b[2] > 3 {
                        return fail(start, "a channel's sampling or table number is out of range");
                    }
                    components.push(Component { id: b[0], across, down, table: b[2] as usize, blocks_wide: 0, blocks_high: 0, coefficients: Vec::new() });
                }
                widest = components.iter().map(|c| c.across).max().unwrap_or(1);
                tallest = components.iter().map(|c| c.down).max().unwrap_or(1);
                let (units_wide, units_high) = (width.div_ceil(8 * widest), height.div_ceil(8 * tallest));
                for c in &mut components {
                    c.blocks_wide = units_wide * c.across;
                    c.blocks_high = units_high * c.down;
                    c.coefficients = vec![0; c.blocks_wide * c.blocks_high * 64];
                }
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return fail(start, "this kind of JPEG (lossless, hierarchical or arithmetic coded) is not read"),
            0xDD => {
                if body.len() < 2 {
                    return fail(start, "the restart setting is cut off");
                }
                interval = u16::from_be_bytes([body[0], body[1]]) as usize;
            }
            0xEE => {
                if body.len() >= 12 && body.starts_with(b"Adobe") {
                    transform = Some(body[11]);
                }
            }
            0xDA => {
                if components.is_empty() {
                    return fail(start, "a scan comes before the frame");
                }
                let count = *body.first().unwrap_or(&0) as usize;
                if count == 0 || count > components.len() || body.len() < 1 + count * 2 + 3 {
                    return fail(start, "a scan's header is cut off");
                }
                let mut parts = Vec::with_capacity(count);
                for n in 0..count {
                    let (id, pick) = (body[1 + n * 2], body[2 + n * 2]);
                    let Some(component) = components.iter().position(|c| c.id == id) else { return fail(start, "a scan names a channel the frame lacks") };
                    if pick >> 4 > 3 || pick & 15 > 3 {
                        return fail(start, "a scan names a code table that cannot exist");
                    }
                    parts.push(ScanPart { component, dc: (pick >> 4) as usize, ac: (pick & 15) as usize, predicted: 0 });
                }
                let tail = &body[1 + count * 2..];
                let (first, last, high, low) = (tail[0] as usize, tail[1] as usize, (tail[2] >> 4) as u32, (tail[2] & 15) as u32);
                let span = if progressive { (first, last, high, low) } else { (0, 63, 0, 0) };
                if span.0 > span.1 || span.1 > 63 || span.3 > 13 || (progressive && span.0 > 0 && count > 1) {
                    return fail(start, "a scan covers an impossible range of values");
                }
                let mut bits = Bits { data, at, held: 0, count: 0 };
                let mut run = 0u32;
                // With one channel, a scan goes block by block over that channel's own
                // size; with more, coding unit by coding unit.
                let (units_wide, units_high) = if count == 1 {
                    let c = &components[parts[0].component];
                    ((width * c.across).div_ceil(widest).div_ceil(8), (height * c.down).div_ceil(tallest).div_ceil(8))
                } else {
                    (width.div_ceil(8 * widest), height.div_ceil(8 * tallest))
                };
                let mut done = 0;
                for unit_y in 0..units_high {
                    for unit_x in 0..units_wide {
                        if interval > 0 && done > 0 && done % interval == 0 {
                            bits.restart();
                            run = 0;
                            for part in &mut parts {
                                part.predicted = 0;
                            }
                        }
                        done += 1;
                        for part in &mut parts {
                            let component = &mut components[part.component];
                            let (across, down) = if count == 1 { (1, 1) } else { (component.across, component.down) };
                            for y in 0..down {
                                for x in 0..across {
                                    let place = (unit_y * down + y) * component.blocks_wide + unit_x * across + x;
                                    let Some(c) = component.coefficients.get_mut(place * 64..place * 64 + 64) else { return fail(bits.at, "a scan covers more blocks than the picture has") };
                                    block(&mut bits, c, part, dc[part.dc].as_ref(), ac[part.ac].as_ref(), progressive, span, &mut run)?;
                                }
                            }
                        }
                    }
                }
                at = bits.at;
                scans += 1;
            }
            _ => {}
        }
    }
    if components.is_empty() || scans == 0 {
        return fail(at, "the data holds no picture");
    }

    // Each channel as a plane of samples, then every pixel from the planes.
    let basis: [[f32; 8]; 8] = std::array::from_fn(|x| {
        std::array::from_fn(|u| {
            let scale = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
            scale * ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0).cos()
        })
    });
    let mut planes: Vec<(Vec<u8>, usize, usize)> = Vec::with_capacity(components.len());
    for c in &components {
        let Some(table) = tables[c.table] else { return fail(at, "a channel uses a scaling table that was never given") };
        let (plane_wide, plane_high) = (c.blocks_wide * 8, c.blocks_high * 8);
        let mut plane = vec![0u8; plane_wide * plane_high];
        let mut out = [0u8; 64];
        for by in 0..c.blocks_high {
            for bx in 0..c.blocks_wide {
                let place = (by * c.blocks_wide + bx) * 64;
                samples(&c.coefficients[place..place + 64], &table, &basis, &mut out);
                for y in 0..8 {
                    plane[(by * 8 + y) * plane_wide + bx * 8..][..8].copy_from_slice(&out[y * 8..y * 8 + 8]);
                }
            }
        }
        planes.push((plane, plane_wide, plane_high));
    }
    // A channel stored smaller than the picture is spread by blending between its samples,
    // each of which sits at the middle of the pixels it stands for.
    let sample = |n: usize, x: usize, y: usize| -> f32 {
        let (plane, plane_wide, plane_high) = &planes[n];
        let c = &components[n];
        if c.across == widest && c.down == tallest {
            return plane[y * plane_wide + x] as f32;
        }
        let (limit_x, limit_y) = ((width * c.across).div_ceil(widest).min(*plane_wide) - 1, (height * c.down).div_ceil(tallest).min(*plane_high) - 1);
        let fx = ((x as f32 + 0.5) * c.across as f32 / widest as f32 - 0.5).clamp(0.0, limit_x as f32);
        let fy = ((y as f32 + 0.5) * c.down as f32 / tallest as f32 - 0.5).clamp(0.0, limit_y as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(limit_x), (y0 + 1).min(limit_y));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let at = |x: usize, y: usize| plane[y * plane_wide + x] as f32;
        (at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx) * (1.0 - ty) + (at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx) * ty
    };
    let as_they_are = transform == Some(0) || (transform.is_none() && components.iter().map(|c| c.id).eq([b'R', b'G', b'B']));
    let mut image = Image::new(width, height);
    let byte = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    for y in 0..height {
        for x in 0..width {
            let pixel = &mut image.rgba[(y * width + x) * 4..][..4];
            if components.len() == 1 {
                let grey = byte(sample(0, x, y));
                pixel.copy_from_slice(&[grey, grey, grey, 255]);
            } else {
                let (a, b, c) = (sample(0, x, y), sample(1, x, y), sample(2, x, y));
                if as_they_are {
                    pixel.copy_from_slice(&[byte(a), byte(b), byte(c), 255]);
                } else {
                    let (cb, cr) = (b - 128.0, c - 128.0);
                    pixel.copy_from_slice(&[byte(a + 1.402 * cr), byte(a - 0.344_136 * cb - 0.714_136 * cr), byte(a + 1.772 * cb), 255]);
                }
            }
        }
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An 8 by 8 grey picture of one flat value, built by hand: scaling of one, a code
    /// table with a single one-bit code each for the first value and the rest.
    fn flat(progressive: bool) -> Vec<u8> {
        let mut data = vec![0xFF, 0xD8];
        data.extend_from_slice(&[0xFF, 0xDB, 0, 67, 0]);
        data.extend_from_slice(&[1; 64]);
        data.extend_from_slice(&[0xFF, if progressive { 0xC2 } else { 0xC0 }, 0, 11, 8, 0, 8, 0, 8, 1, 1, 0x11, 0]);
        // First value: the one code "0" means "three more bits follow".
        data.extend_from_slice(&[0xFF, 0xC4, 0, 20, 0x00, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3]);
        // The rest: the one code "0" means "nothing more in this block".
        data.extend_from_slice(&[0xFF, 0xC4, 0, 20, 0x10, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        if progressive {
            // First pass: the first value alone, bits "0" then "101" (five), padded with ones.
            data.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 1, 0x00, 0, 0, 0x00, 0b0101_1111]);
            // Second pass: the other values, "0" for an empty block.
            data.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 1, 0x00, 1, 63, 0x00, 0b0111_1111]);
        } else {
            data.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 1, 0x00, 0, 63, 0, 0b0101_0111]);
        }
        data.extend_from_slice(&[0xFF, 0xD9]);
        data
    }

    #[test]
    fn a_flat_block_decodes_in_both_kinds_of_file() {
        for progressive in [false, true] {
            let image = decode(&flat(progressive)).unwrap();
            assert_eq!((image.width, image.height), (8, 8));
            // A first value of five over a scale of one lifts the middle grey by 5/8.
            assert!(image.rgba.chunks_exact(4).all(|p| p == [129, 129, 129, 255]), "{:?}", &image.rgba[..8]);
        }
    }

    #[test]
    fn broken_files_are_refused() {
        let good = flat(false);
        assert!(decode(b"not a picture").is_err());
        assert!(decode(&good[..40]).is_err());
        // A file that ends before any scan holds no picture.
        let cut = good.iter().position(|w| *w == 0xDA).unwrap() - 1;
        assert!(decode(&good[..cut]).is_err());
        // Four channels are named as not read.
        let mut four = good.clone();
        let frame = four.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        four[frame + 9] = 4;
        assert!(decode(&four).unwrap_err().message.contains("CMYK"));
    }
}
