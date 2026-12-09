//! Reading and writing PNG images, with the decompression they need.
//!
//! Read: 8-bit and 16-bit images of every colour type, not interlaced. Written: 8-bit RGBA,
//! stored without compression, which every reader accepts.

use crate::bytes::{Error, Result};
use crate::crc::crc32;
use crate::dds::Image;

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// The most pixels along one side that will be read.
const MAX_SIDE: usize = 16384;

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
}

impl Bits<'_> {
    fn take(&mut self, count: u32) -> Result<u32> {
        let mut out = 0;
        for i in 0..count {
            let byte = *self.data.get(self.pos).ok_or_else(|| Error::new(self.pos, "the compressed data ends early"))?;
            out |= (((byte >> self.bit) & 1) as u32) << i;
            self.bit += 1;
            if self.bit == 8 {
                self.bit = 0;
                self.pos += 1;
            }
        }
        Ok(out)
    }

    fn to_byte(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
            self.pos += 1;
        }
    }
}

/// A prefix code, as the number of codes of each length and the symbols in code order.
struct Code {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            counts[len as usize] += 1;
        }
        counts[0] = 0;
        // More codes of a length than that length has room for is not a prefix code.
        let mut left = 1i32;
        for len in 1..16 {
            left = left * 2 - counts[len] as i32;
            if left < 0 {
                return Err(Error::new(0, "the compressed data holds an impossible code"));
            }
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[offsets[len as usize] as usize] = symbol as u16;
                offsets[len as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn read(&self, bits: &mut Bits) -> Result<u16> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.take(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Error::new(bits.pos, "the compressed data holds an unknown code"))
    }
}

const LENGTH_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// Decompress raw deflate data, refusing to produce more than `limit` bytes.
pub fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut bits = Bits { data, pos: 0, bit: 0 };
    let mut out: Vec<u8> = Vec::new();
    let too_big = |pos: usize| Error::new(pos, "the data decompresses to more than its image needs");
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                bits.to_byte();
                let head = data.get(bits.pos..bits.pos + 4).ok_or_else(|| Error::new(bits.pos, "the compressed data ends early"))?;
                let len = u16::from_le_bytes([head[0], head[1]]);
                if len != !u16::from_le_bytes([head[2], head[3]]) {
                    return Err(Error::new(bits.pos, "a stored block's length check fails"));
                }
                let start = bits.pos + 4;
                let block = data.get(start..start + len as usize).ok_or_else(|| Error::new(start, "the compressed data ends early"))?;
                if out.len() + block.len() > limit {
                    return Err(too_big(start));
                }
                out.extend_from_slice(block);
                bits.pos = start + len as usize;
            }
            kind @ (1 | 2) => {
                let (literals, distances) = if kind == 1 {
                    let mut lengths = [8u8; 288];
                    lengths[144..256].fill(9);
                    lengths[256..280].fill(7);
                    (Code::new(&lengths)?, Code::new(&[5u8; 30])?)
                } else {
                    let literal_count = bits.take(5)? as usize + 257;
                    let distance_count = bits.take(5)? as usize + 1;
                    let order_count = bits.take(4)? as usize + 4;
                    if literal_count > 286 || distance_count > 30 {
                        return Err(Error::new(bits.pos, "the compressed data names too many codes"));
                    }
                    let mut order_lengths = [0u8; 19];
                    for &slot in &ORDER[..order_count] {
                        order_lengths[slot] = bits.take(3)? as u8;
                    }
                    let order = Code::new(&order_lengths)?;
                    let mut lengths = vec![0u8; literal_count + distance_count];
                    let mut at = 0;
                    while at < lengths.len() {
                        let symbol = order.read(&mut bits)?;
                        let (value, repeat) = match symbol {
                            0..=15 => (symbol as u8, 1),
                            16 => {
                                let previous = *lengths.get(at.wrapping_sub(1)).ok_or_else(|| Error::new(bits.pos, "a repeat has nothing to repeat"))?;
                                (previous, 3 + bits.take(2)? as usize)
                            }
                            17 => (0, 3 + bits.take(3)? as usize),
                            _ => (0, 11 + bits.take(7)? as usize),
                        };
                        if at + repeat > lengths.len() {
                            return Err(Error::new(bits.pos, "a repeat runs past the code lengths"));
                        }
                        lengths[at..at + repeat].fill(value);
                        at += repeat;
                    }
                    (Code::new(&lengths[..literal_count])?, Code::new(&lengths[literal_count..])?)
                };
                loop {
                    let symbol = literals.read(&mut bits)? as usize;
                    match symbol {
                        0..=255 => {
                            if out.len() >= limit {
                                return Err(too_big(bits.pos));
                            }
                            out.push(symbol as u8);
                        }
                        256 => break,
                        257..=285 => {
                            let length = LENGTH_BASE[symbol - 257] as usize + bits.take(LENGTH_EXTRA[symbol - 257] as u32)? as usize;
                            let code = distances.read(&mut bits)? as usize;
                            if code >= 30 {
                                return Err(Error::new(bits.pos, "the compressed data holds an unknown distance"));
                            }
                            let distance = DISTANCE_BASE[code] as usize + bits.take(DISTANCE_EXTRA[code] as u32)? as usize;
                            if distance > out.len() {
                                return Err(Error::new(bits.pos, "a copy reaches before the start of the data"));
                            }
                            if out.len() + length > limit {
                                return Err(too_big(bits.pos));
                            }
                            for _ in 0..length {
                                out.push(out[out.len() - distance]);
                            }
                        }
                        _ => return Err(Error::new(bits.pos, "the compressed data holds an unknown length")),
                    }
                }
            }
            _ => return Err(Error::new(bits.pos, "the compressed data holds an unknown block type")),
        }
        if last {
            return Ok(out);
        }
    }
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += byte as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i32 + b as i32 - c as i32;
    let (pa, pb, pc) = ((p - a as i32).abs(), (p - b as i32).abs(), (p - c as i32).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Read a PNG file.
pub fn decode(data: &[u8]) -> Result<Image> {
    if !data.starts_with(&SIGNATURE) {
        return Err(Error::new(0, "not a PNG file"));
    }
    let mut pos = 8;
    let (mut header, mut palette, mut transparency) = (None, Vec::new(), Vec::new());
    let mut compressed = Vec::new();
    loop {
        let head = data.get(pos..pos + 8).ok_or_else(|| Error::new(pos, "the file ends inside a chunk"))?;
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind = &head[4..8];
        let body = data.get(pos + 8..pos + 8 + len).ok_or_else(|| Error::new(pos, "the file ends inside a chunk"))?;
        match kind {
            b"IHDR" if len == 13 => header = Some(body.to_vec()),
            b"PLTE" => palette = body.to_vec(),
            b"tRNS" => transparency = body.to_vec(),
            b"IDAT" => compressed.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        pos += 12 + len;
    }
    let header = header.ok_or_else(|| Error::new(8, "the file has no header chunk"))?;
    let width = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let height = u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let (depth, colour, interlace) = (header[8], header[9], header[12]);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(Error::new(16, format!("an image of {width} by {height} is not read")));
    }
    if interlace != 0 {
        return Err(Error::new(28, "interlaced images are not read yet"));
    }
    let channels = match colour {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Err(Error::new(25, "unknown colour type")),
    };
    if !(depth == 8 || depth == 16 && colour != 3 || colour == 3 && matches!(depth, 1 | 2 | 4) || colour == 0 && matches!(depth, 1 | 2 | 4)) {
        return Err(Error::new(24, format!("bit depth {depth} with colour type {colour} is not read")));
    }
    let bits_per_pixel = channels * depth as usize;
    let stride = (width * bits_per_pixel).div_ceil(8);
    let step = bits_per_pixel.div_ceil(8);
    let expected = (stride + 1) * height;
    if compressed.len() < 6 {
        return Err(Error::new(pos, "the file has no image data"));
    }
    let raw = inflate(&compressed[2..], expected)?;
    if raw.len() != expected {
        return Err(Error::new(pos, "the image data is the wrong size"));
    }

    // Undo each row's filter in place.
    let mut rows = vec![0u8; stride * height];
    for y in 0..height {
        let filter = raw[y * (stride + 1)];
        let line = &raw[y * (stride + 1) + 1..][..stride];
        for x in 0..stride {
            let left = if x >= step { rows[y * stride + x - step] } else { 0 };
            let up = if y > 0 { rows[(y - 1) * stride + x] } else { 0 };
            let corner = if y > 0 && x >= step { rows[(y - 1) * stride + x - step] } else { 0 };
            rows[y * stride + x] = line[x].wrapping_add(match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((left as u16 + up as u16) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => return Err(Error::new(pos, "unknown row filter")),
            });
        }
    }

    let mut image = Image::new(width, height);
    for y in 0..height {
        let row = &rows[y * stride..][..stride];
        // One sample as 8 bits, whatever the stored depth.
        let sample = |index: usize| -> u8 {
            match depth {
                8 => row[index],
                16 => row[index * 2],
                _ => {
                    let bit = index * depth as usize;
                    let value = (row[bit / 8] >> (8 - depth as usize - bit % 8)) & ((1 << depth) - 1);
                    if colour == 3 { value } else { (value as u16 * 255 / ((1 << depth) - 1)) as u8 }
                }
            }
        };
        for x in 0..width {
            let pixel = match colour {
                0 => {
                    let v = sample(x);
                    [v, v, v, 255]
                }
                2 => [sample(x * 3), sample(x * 3 + 1), sample(x * 3 + 2), 255],
                3 => {
                    let i = sample(x) as usize;
                    let rgb = palette.get(i * 3..i * 3 + 3).ok_or_else(|| Error::new(pos, "a pixel names a colour past the palette"))?;
                    [rgb[0], rgb[1], rgb[2], transparency.get(i).copied().unwrap_or(255)]
                }
                4 => {
                    let v = sample(x * 2);
                    [v, v, v, sample(x * 2 + 1)]
                }
                _ => [sample(x * 4), sample(x * 4 + 1), sample(x * 4 + 2), sample(x * 4 + 3)],
            };
            image.rgba[(y * width + x) * 4..][..4].copy_from_slice(&pixel);
        }
    }
    Ok(image)
}

/// Write an image as an 8-bit RGBA PNG, stored without compression.
/// Bits written least significant first, as deflate packs them.
struct BitWriter {
    out: Vec<u8>,
    held: u64,
    count: u32,
}

impl BitWriter {
    fn bits(&mut self, value: u32, count: u32) {
        self.held |= (value as u64) << self.count;
        self.count += count;
        while self.count >= 8 {
            self.out.push(self.held as u8);
            self.held >>= 8;
            self.count -= 8;
        }
    }

    /// A Huffman code, which goes in most significant bit first.
    fn code(&mut self, code: u32, count: u32) {
        self.bits(code.reverse_bits() >> (32 - count), count);
    }

    /// A literal byte or a length symbol, in the fixed code.
    fn symbol(&mut self, symbol: u32) {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(0xC0 + symbol - 280, 8),
        }
    }
}

/// Compress into one deflate block with the fixed codes, inside a zlib wrapper. Repeats
/// are found through a table of where each run of three bytes was last seen.
pub fn deflate(raw: &[u8]) -> Vec<u8> {
    const WINDOW: usize = 32768;
    const TRIES: usize = 8;
    let mut w = BitWriter { out: vec![0x78, 0x01], held: 0, count: 0 };
    w.bits(1, 1);
    w.bits(1, 2);
    let hash = |at: usize| ((raw[at] as usize) << 10 ^ (raw[at + 1] as usize) << 5 ^ raw[at + 2] as usize) & 0x7FFF;
    // The last place each hash was seen, and for each place the one before it.
    let mut head = vec![usize::MAX; 0x8000];
    let mut before = vec![usize::MAX; raw.len()];
    let mut at = 0;
    while at < raw.len() {
        let (mut best, mut best_at) = (0, 0);
        if at + 3 <= raw.len() {
            let limit = (raw.len() - at).min(258);
            let mut candidate = head[hash(at)];
            for _ in 0..TRIES {
                if candidate == usize::MAX || at - candidate > WINDOW {
                    break;
                }
                let length = raw[candidate..].iter().zip(&raw[at..at + limit]).take_while(|(a, b)| a == b).count();
                if length > best {
                    (best, best_at) = (length, candidate);
                    if length == limit {
                        break;
                    }
                }
                candidate = before[candidate];
            }
        }
        let step = if best >= 3 {
            let code = LENGTH_BASE.iter().rposition(|&b| b as usize <= best).expect("lengths start at 3");
            w.symbol(257 + code as u32);
            w.bits((best - LENGTH_BASE[code] as usize) as u32, LENGTH_EXTRA[code] as u32);
            let distance = at - best_at;
            let code = DISTANCE_BASE.iter().rposition(|&b| b as usize <= distance).expect("distances start at 1");
            w.code(code as u32, 5);
            w.bits((distance - DISTANCE_BASE[code] as usize) as u32, DISTANCE_EXTRA[code] as u32);
            best
        } else {
            w.symbol(raw[at] as u32);
            1
        };
        for place in at..at + step {
            if place + 3 <= raw.len() {
                let h = hash(place);
                before[place] = head[h];
                head[h] = place;
            }
        }
        at += step;
    }
    w.symbol(256);
    w.bits(0, 7);
    let mut out = w.out;
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

pub fn encode(image: &Image) -> Vec<u8> {
    // Each row is stored as its difference from the pixel to the left, which compresses
    // smooth pictures better.
    let mut raw = Vec::with_capacity((image.width * 4 + 1) * image.height);
    for row in image.rgba.chunks_exact(image.width * 4) {
        raw.push(1);
        raw.extend(row.iter().enumerate().map(|(i, &b)| b.wrapping_sub(if i >= 4 { row[i - 4] } else { 0 })));
    }
    let stream = deflate(&raw);

    let mut out = SIGNATURE.to_vec();
    let mut chunk = |kind: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut checked = kind.to_vec();
        checked.extend_from_slice(body);
        out.extend_from_slice(&checked);
        out.extend_from_slice(&crc32(&checked).to_be_bytes());
    };
    let mut header = Vec::new();
    header.extend_from_slice(&(image.width as u32).to_be_bytes());
    header.extend_from_slice(&(image.height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &header);
    chunk(b"IDAT", &stream);
    chunk(b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Image {
        let mut image = Image::new(5, 3);
        for (i, byte) in image.rgba.iter_mut().enumerate() {
            *byte = (i * 37 % 251) as u8;
        }
        image
    }

    #[test]
    fn written_images_read_back() {
        let source = image();
        assert_eq!(decode(&encode(&source)).unwrap(), source);
        // Larger than one stored block.
        let mut big = Image::new(200, 100);
        for (i, byte) in big.rgba.iter_mut().enumerate() {
            *byte = (i % 253) as u8;
        }
        assert_eq!(decode(&encode(&big)).unwrap(), big);
    }

    #[test]
    fn fixed_and_dynamic_blocks_inflate() {
        // "hello hello hello hello\n" as a reference implementation compresses it, with the fixed codes.
        let fixed = [0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x57, 0xC8, 0x40, 0x27, 0xB9, 0x00];
        assert_eq!(inflate(&fixed, 100).unwrap(), b"hello hello hello hello\n");
        assert!(inflate(&fixed, 10).is_err());
        assert!(inflate(&fixed[..5], 100).is_err());
        // 160 letters as a reference implementation compresses them, with codes of its own.
        let dynamic = [
            0x0D, 0x8E, 0xD1, 0x09, 0x40, 0x31, 0x0C, 0x02, 0x57, 0xC9, 0x00, 0xA5, 0x3B, 0x05, 0x7A, 0xD0, 0x42, 0x68, 0xA0, 0xF1, 0xED, 0xFF, 0x82, 0x1F, 0xC2, 0x89,
            0xA8, 0xE4, 0x28, 0x37, 0x8B, 0x48, 0xEA, 0x4D, 0x43, 0x03, 0x7F, 0xD2, 0xB0, 0xB3, 0xC7, 0x76, 0xB0, 0x47, 0xCD, 0xB1, 0xEA, 0x86, 0x55, 0xB1, 0x9A, 0x90,
            0xB4, 0x27, 0x11, 0x99, 0xD8, 0xC7, 0x95, 0x5C, 0x9C, 0xED, 0x4A, 0xF9, 0xF0, 0xDB, 0xB9, 0x92, 0xCD, 0x5B, 0xE0, 0x71, 0xA1, 0x3C, 0xF0, 0xCF, 0x8A, 0x7B,
            0x7D, 0x4C, 0xBE, 0xD2, 0xA1, 0xAB, 0xA8, 0xE5, 0xBD, 0xC7, 0xAA, 0xAD, 0x59, 0x58, 0xBE, 0xBC, 0xA7, 0xE1, 0x24, 0xAC, 0x8F, 0x95, 0xF8, 0x01,
        ];
        let letters = "ttaetohedeloesr. et,eartt, ih,haee res.,dsnl ssedaeeeoeedaoellooe uenttateihatota,aneoetoeherdeealneesaleau senna,.eustieooeeteteat,eedsht.se oroniete.el taeste";
        assert_eq!(inflate(&dynamic, 1000).unwrap(), letters.as_bytes());
        // A stored block.
        let stored = [0x01, 0x03, 0x00, 0xFC, 0xFF, b'a', b'b', b'c'];
        assert_eq!(inflate(&stored, 100).unwrap(), b"abc");
        assert!(inflate(&[0x01, 0x03, 0x00, 0x00, 0x00, b'a', b'b', b'c'], 100).is_err());
        // An unknown block type.
        assert!(inflate(&[0x07], 100).is_err());
    }

    #[test]
    fn filters_are_undone() {
        // A 2 x 2 RGB image whose second row uses the "up" filter with all zeros: it repeats the first.
        let raw = [0u8, 10, 20, 30, 40, 50, 60, 2, 0, 0, 0, 0, 0, 0];
        let mut stream = vec![0x78, 0x01, 1, raw.len() as u8, 0, !(raw.len() as u8), 0xFF];
        stream.extend_from_slice(&raw);
        stream.extend_from_slice(&adler32(&raw).to_be_bytes());
        let mut file = SIGNATURE.to_vec();
        for (kind, body) in [(b"IHDR", vec![0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]), (b"IDAT", stream), (b"IEND", Vec::new())] {
            file.extend_from_slice(&(body.len() as u32).to_be_bytes());
            file.extend_from_slice(kind);
            file.extend_from_slice(&body);
            file.extend_from_slice(&[0; 4]);
        }
        let image = decode(&file).unwrap();
        assert_eq!(image.rgba, vec![10, 20, 30, 255, 40, 50, 60, 255, 10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn bad_files_are_refused() {
        assert!(decode(b"not a png").is_err());
        let good = encode(&image());
        assert!(decode(&good[..good.len() - 20]).is_err());
        let mut huge = good.clone();
        huge[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode(&huge).is_err());
        let mut interlaced = good;
        interlaced[28] = 1;
        assert!(decode(&interlaced).is_err());
    }

    #[test]
    fn adler_matches_a_known_value() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn compressed_data_reads_back() {
        let mut data = Vec::new();
        for i in 0..40_000u32 {
            data.push((i % 251) as u8 ^ (i / 977) as u8);
            if i % 7 == 0 {
                data.extend_from_slice(b"repeat repeat repeat");
            }
        }
        for sample in [&data[..], &data[..1], &data[..0], &[7u8; 5000][..]] {
            let packed = deflate(sample);
            assert_eq!(inflate(&packed[2..], 1 << 24).unwrap(), sample);
        }
        assert!(deflate(&data).len() < data.len() / 2);
    }
}
