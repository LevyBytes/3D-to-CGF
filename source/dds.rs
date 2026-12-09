//! DDS textures, stored split across files: the `.dds` file holds the header and the three
//! smallest mip levels; `.dds.1`, `.dds.2` and so on each hold one larger level, the highest
//! number being the largest. A normal map's gloss is a second texture in the same scheme with
//! an `a` added to each name (`.dds.a`, `.dds.1a`, ...), whose header file has no magic.
//!
//! This module joins and splits those files, and codes the block formats BC1, BC4 and BC5.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::bytes::{Error, Result};

const MAGIC: &[u8; 4] = b"DDS ";
const HEADER: usize = 124;
const DX10: usize = 20;
/// Mip levels kept in the header file.
const KEPT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// 8 bytes per block: colour, with one bit of alpha.
    Bc1,
    /// 16 bytes per block: BC4 alpha, then BC1 colour.
    Bc3,
    /// 8 bytes per block: one channel.
    Bc4,
    Bc4Signed,
    /// 16 bytes per block: two BC4 channels.
    Bc5,
    Bc5Signed,
    /// 16 bytes per block: colour and alpha, several modes. Carried, not coded here.
    Bc7,
    /// Anything else, by its four-character code or DXGI number. Carried, not coded here.
    Other(u32),
}

impl Format {
    /// Bytes per 4 x 4 block, for the formats whose mip sizes this module can work out.
    pub fn block_bytes(self) -> Option<usize> {
        match self {
            Format::Bc1 | Format::Bc4 | Format::Bc4Signed => Some(8),
            Format::Bc3 | Format::Bc5 | Format::Bc5Signed | Format::Bc7 => Some(16),
            Format::Other(_) => None,
        }
    }

    pub fn name(self) -> String {
        match self {
            Format::Bc1 => "BC1".to_string(),
            Format::Bc3 => "BC3".to_string(),
            Format::Bc4 => "BC4".to_string(),
            Format::Bc4Signed => "BC4 signed".to_string(),
            Format::Bc5 => "BC5".to_string(),
            Format::Bc5Signed => "BC5 signed".to_string(),
            Format::Bc7 => "BC7".to_string(),
            Format::Other(code) => format!("format 0x{code:08X}"),
        }
    }
}

/// A texture's header and mip levels, largest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    /// The 124-byte header as stored, so that files round-trip.
    pub header: [u8; HEADER],
    /// The 20-byte extension that follows the header when its format code is "DX10".
    pub extension: Option<[u8; DX10]>,
    pub mips: Vec<Vec<u8>>,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl Texture {
    pub fn width(&self) -> u32 {
        u32_at(&self.header, 12)
    }

    pub fn height(&self) -> u32 {
        u32_at(&self.header, 8)
    }

    pub fn mip_count(&self) -> usize {
        (u32_at(&self.header, 24) as usize).max(1)
    }

    pub fn format(&self) -> Format {
        let code = &self.header[80..84];
        if let Some(ext) = &self.extension {
            return match u32_at(ext, 0) {
                70..=72 => Format::Bc1,
                76..=78 => Format::Bc3,
                79 | 80 => Format::Bc4,
                81 => Format::Bc4Signed,
                82 | 83 => Format::Bc5,
                84 => Format::Bc5Signed,
                97..=99 => Format::Bc7,
                other => Format::Other(other),
            };
        }
        match code {
            b"DXT1" => Format::Bc1,
            b"DXT5" => Format::Bc3,
            b"ATI1" | b"BC4U" => Format::Bc4,
            b"BC4S" => Format::Bc4Signed,
            b"ATI2" | b"BC5U" => Format::Bc5,
            b"BC5S" => Format::Bc5Signed,
            _ => Format::Other(u32_at(code, 0)),
        }
    }

    /// The byte size of each mip level, largest first.
    pub fn mip_sizes(&self) -> Option<Vec<usize>> {
        let block = self.format().block_bytes()?;
        let (mut w, mut h) = (self.width() as usize, self.height() as usize);
        let mut out = Vec::with_capacity(self.mip_count());
        for _ in 0..self.mip_count() {
            out.push(w.div_ceil(4).max(1).checked_mul(h.div_ceil(4).max(1))?.checked_mul(block)?);
            (w, h) = ((w / 2).max(1), (h / 2).max(1));
        }
        Some(out)
    }

    /// Join the pieces of a split texture. `head` is the header file's bytes (with or
    /// without the magic); `parts` are the numbered files' bytes, part 1 first.
    pub fn join(head: &[u8], parts: &[Vec<u8>]) -> Result<Self> {
        let body = if head.starts_with(MAGIC) { &head[4..] } else { head };
        if body.len() < HEADER || u32_at(body, 0) as usize != HEADER {
            return Err(Error::new(0, "not a DDS header"));
        }
        let mut header = [0u8; HEADER];
        header.copy_from_slice(&body[..HEADER]);
        let mut rest = &body[HEADER..];
        let extension = if &header[80..84] == b"DX10" {
            let ext = rest.get(..DX10).ok_or_else(|| Error::new(HEADER, "the header extension is cut short"))?;
            rest = &rest[DX10..];
            Some(ext.try_into().expect("20 bytes"))
        } else {
            None
        };
        let mut texture = Texture { header, extension, mips: Vec::new() };
        let sizes = texture.mip_sizes().ok_or_else(|| Error::new(80, format!("{} is not read yet", texture.format().name())))?;
        if parts.len() > sizes.len() {
            return Err(Error::new(24, "more numbered files than mip levels"));
        }
        // Parts hold the largest levels, the highest number first in mip order.
        for (level, part) in parts.iter().rev().enumerate() {
            if part.len() != sizes[level] {
                return Err(Error::new(0, format!("mip level {level} is {} bytes, expected {}", part.len(), sizes[level])));
            }
            texture.mips.push(part.clone());
        }
        for &size in &sizes[parts.len()..] {
            let level = rest.get(..size).ok_or_else(|| Error::new(HEADER, "the header file's mip levels are cut short"))?;
            texture.mips.push(level.to_vec());
            rest = &rest[size..];
        }
        if !rest.is_empty() {
            return Err(Error::new(HEADER, format!("{} bytes after the last mip level", rest.len())));
        }
        Ok(texture)
    }

    /// Split into the header file's bytes and the numbered files' bytes, part 1 first.
    pub fn split(&self, magic: bool) -> (Vec<u8>, Vec<Vec<u8>>) {
        let in_parts = self.mips.len().saturating_sub(KEPT);
        let mut head = Vec::new();
        if magic {
            head.extend_from_slice(MAGIC);
        }
        head.extend_from_slice(&self.header);
        if let Some(ext) = &self.extension {
            head.extend_from_slice(ext);
        }
        for level in &self.mips[in_parts..] {
            head.extend_from_slice(level);
        }
        let parts = self.mips[..in_parts].iter().rev().cloned().collect();
        (head, parts)
    }
}

/// The numbered files beside a header file: `<name>.1`, `<name>.2`, ... with `suffix` added.
fn part_paths(head: &Path, suffix: &str) -> Vec<PathBuf> {
    let base = head.to_string_lossy();
    let base = base.strip_suffix(".a").unwrap_or(&base).to_string();
    (1..)
        .map(|k| PathBuf::from(format!("{base}.{k}{suffix}")))
        .take_while(|p| p.is_file())
        .collect()
}

/// Read a split texture from its `.dds` file (or a gloss texture from its `.dds.a` file).
pub fn read_split(head: &Path) -> io::Result<Texture> {
    let suffix = if head.to_string_lossy().ends_with(".a") { "a" } else { "" };
    let parts = part_paths(head, suffix).iter().map(fs::read).collect::<io::Result<Vec<_>>>()?;
    Texture::join(&fs::read(head)?, &parts)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", head.display())))
}

/// An image as rows of red, green, blue, alpha bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, rgba: vec![0; width * height * 4] }
    }

    /// The 16 pixels of the block at block coordinates (bx, by), edge pixels repeated.
    fn block(&self, bx: usize, by: usize) -> [[u8; 4]; 16] {
        let mut out = [[0u8; 4]; 16];
        for y in 0..4 {
            for x in 0..4 {
                let px = (bx * 4 + x).min(self.width - 1);
                let py = (by * 4 + y).min(self.height - 1);
                let at = (py * self.width + px) * 4;
                out[y * 4 + x].copy_from_slice(&self.rgba[at..at + 4]);
            }
        }
        out
    }

    fn put_block(&mut self, bx: usize, by: usize, pixels: &[[u8; 4]; 16]) {
        for y in 0..4 {
            for x in 0..4 {
                let (px, py) = (bx * 4 + x, by * 4 + y);
                if px < self.width && py < self.height {
                    let at = (py * self.width + px) * 4;
                    self.rgba[at..at + 4].copy_from_slice(&pixels[y * 4 + x]);
                }
            }
        }
    }

    /// Half the size in each direction, each pixel the mean of four.
    pub fn half(&self) -> Image {
        let (w, h) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let mut out = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                for c in 0..4 {
                    let mut sum = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let px = (x * 2 + dx).min(self.width - 1);
                        let py = (y * 2 + dy).min(self.height - 1);
                        sum += self.rgba[(py * self.width + px) * 4 + c] as u32;
                    }
                    out.rgba[(y * w + x) * 4 + c] = ((sum + 2) / 4) as u8;
                }
            }
        }
        out
    }
}

impl Image {
    /// The image at another size: halved while it is at least twice too large, then
    /// sampled between the four nearest pixels.
    pub fn resized(&self, width: usize, height: usize) -> Image {
        let (width, height) = (width.max(1), height.max(1));
        let mut src = self.clone();
        while src.width >= width * 2 && src.height >= height * 2 {
            src = src.half();
        }
        if (src.width, src.height) == (width, height) {
            return src;
        }
        let mut out = Image::new(width, height);
        let place = |i: usize, to: usize, from: usize| {
            let f = ((i as f32 + 0.5) * from as f32 / to as f32 - 0.5).clamp(0.0, (from - 1) as f32);
            let low = f as usize;
            (low, (low + 1).min(from - 1), f - low as f32)
        };
        for y in 0..height {
            let (y0, y1, ty) = place(y, height, src.height);
            for x in 0..width {
                let (x0, x1, tx) = place(x, width, src.width);
                for c in 0..4 {
                    let p = |px: usize, py: usize| src.rgba[(py * src.width + px) * 4 + c] as f32;
                    let v = (p(x0, y0) * (1.0 - tx) + p(x1, y0) * tx) * (1.0 - ty) + (p(x0, y1) * (1.0 - tx) + p(x1, y1) * tx) * ty;
                    out.rgba[(y * width + x) * 4 + c] = (v + 0.5) as u8;
                }
            }
        }
        out
    }

    /// Turn a normal map drawn as colours (128 is zero, more green leaning up the picture,
    /// as glTF and most modelling programs draw it) into the form the signed formats code:
    /// each of x, y and z as -127..127 lifted onto 1..255, at unit length. Y is turned
    /// over, because a stored mesh's frames have their third direction pointing down the
    /// picture (measured on stored meshes: the round trip's `uv_frames` count).
    pub fn colours_to_normals(&mut self) {
        for p in self.rgba.chunks_exact_mut(4) {
            let v: [f32; 3] = std::array::from_fn(|i| p[i] as f32 / 127.5 - 1.0);
            store_normal(p, [v[0], -v[1], v[2]]);
        }
    }

    /// Bring every normal back to unit length, which averaging shortens.
    fn renormalise(&mut self) {
        for p in self.rgba.chunks_exact_mut(4) {
            let v: [f32; 3] = std::array::from_fn(|i| (p[i] as f32 - 128.0) / 127.0);
            store_normal(p, v);
        }
    }

    /// The inverse of `colours_to_normals` for a decoded two-channel normal map: z is
    /// worked out from x and y, and the result is drawn as colours.
    pub fn normals_to_colours(&mut self) {
        for p in self.rgba.chunks_exact_mut(4) {
            let x = ((p[0] as f32 - 128.0) / 127.0).clamp(-1.0, 1.0);
            let y = ((p[1] as f32 - 128.0) / 127.0).clamp(-1.0, 1.0);
            let z = (1.0 - x * x - y * y).max(0.0).sqrt();
            for (i, v) in [x, -y, z].into_iter().enumerate() {
                p[i] = ((v * 0.5 + 0.5) * 255.0 + 0.5) as u8;
            }
            p[3] = 255;
        }
    }
}

fn store_normal(pixel: &mut [u8], v: [f32; 3]) {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let v = if length > 1e-6 { v.map(|c| c / length) } else { [0.0, 0.0, 1.0] };
    for i in 0..3 {
        pixel[i] = ((v[i] * 127.0).round() as i32 + 128).clamp(1, 255) as u8;
    }
}

/// What a new texture holds, which decides its format and header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Colour: BC1, or BC3 when any pixel is not opaque.
    Colour,
    /// Normals in the form `colours_to_normals` gives: BC5 signed. `gloss` says a gloss
    /// texture goes with it.
    Normal { gloss: bool },
    /// Gloss, taken from the red channel: BC4. Its header file is stored without the magic.
    Gloss,
}

/// The largest power of two that is not above `n`, kept between 4 and 16,384.
fn power_of_two(n: usize) -> usize {
    (1usize << n.max(1).ilog2()).clamp(4, 16384)
}

fn put_u32(header: &mut [u8], at: usize, value: u32) {
    header[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Build a texture with a full run of mip levels from an image. Sizes that are not powers
/// of two are brought down to the nearest one. The header follows the files this format
/// ships with: levels stop at 4 pixels on the longer side, and the reserved words carry
/// image flags, the mean brightness and the channels in use.
pub fn build(image: &Image, kind: Kind) -> Result<Texture> {
    if image.width == 0 || image.height == 0 || image.rgba.len() != image.width * image.height * 4 {
        return Err(Error::new(0, "the image is empty or its data does not match its size"));
    }
    let (width, height) = (power_of_two(image.width), power_of_two(image.height));
    let mut level = if (width, height) == (image.width, image.height) { image.clone() } else { image.resized(width, height) };
    let is_normal = matches!(kind, Kind::Normal { .. });
    if is_normal {
        level.renormalise();
    }
    let format = match kind {
        Kind::Colour if level.rgba.chunks_exact(4).any(|p| p[3] != 255) => Format::Bc3,
        Kind::Colour => Format::Bc1,
        Kind::Normal { .. } => Format::Bc5Signed,
        Kind::Gloss => Format::Bc4,
    };
    let total: f64 = level.rgba.chunks_exact(4).map(|p| p[0] as f64 + p[1] as f64 + p[2] as f64).sum();
    let mean = total / (level.width * level.height * 3) as f64;
    let (flags, brightness, channels) = match kind {
        Kind::Colour => (0x0020_0800u32, mean / 255.0, [1.0f32, 1.0, 1.0, 1.0]),
        Kind::Normal { gloss: false } => (0x0020_0040, (mean - 128.0) / 254.0 + 0.5, [1.0, 1.0, 1.0, 1.0]),
        Kind::Normal { gloss: true } => (0x0020_0400, (mean - 128.0) / 254.0 + 0.5, [1.0, 1.0, 1.0, 0.0]),
        Kind::Gloss => (0x0020_0000, 0.0, [1.0, 0.0, 0.0, 0.0]),
    };

    let count = (width.max(height).ilog2() as usize).saturating_sub(1).max(1);
    let mut mips = Vec::with_capacity(count);
    for i in 0..count {
        mips.push(encode(format, &level)?);
        if i + 1 < count {
            level = level.half();
            if is_normal {
                level.renormalise();
            }
        }
    }

    let mut header = [0u8; HEADER];
    put_u32(&mut header, 0, HEADER as u32);
    put_u32(&mut header, 4, 0x0002_1007);
    put_u32(&mut header, 8, height as u32);
    put_u32(&mut header, 12, width as u32);
    put_u32(&mut header, 24, count as u32);
    put_u32(&mut header, 32, flags);
    put_u32(&mut header, 36, (brightness as f32).to_bits());
    for (i, c) in channels.iter().enumerate() {
        put_u32(&mut header, 56 + i * 4, c.to_bits());
    }
    put_u32(&mut header, 72, 32);
    put_u32(&mut header, 76, 4);
    let (code, number): (&[u8; 4], Option<u32>) = match format {
        Format::Bc1 => (b"DXT1", None),
        Format::Bc3 => (b"DXT5", None),
        Format::Bc4 => (b"DX10", Some(80)),
        _ => (b"DX10", Some(84)),
    };
    header[80..84].copy_from_slice(code);
    put_u32(&mut header, 104, 0x0040_1008);
    header[120..124].copy_from_slice(b"FYRC");
    let extension = number.map(|n| {
        let mut ext = [0u8; DX10];
        put_u32(&mut ext, 0, n);
        put_u32(&mut ext, 4, 3);
        put_u32(&mut ext, 12, 1);
        ext
    });
    Ok(Texture { header, extension, mips })
}

/// Write a texture as split files: `head` (a `.dds`, or a `.dds.a` for gloss, which is
/// stored without the magic) and the numbered files beside it. Returns every path written.
pub fn write_split(texture: &Texture, head: &Path) -> io::Result<Vec<PathBuf>> {
    let text = head.to_string_lossy().to_string();
    let (base, suffix) = match text.strip_suffix(".a") {
        Some(base) => (base.to_string(), "a"),
        None => (text.clone(), ""),
    };
    let (head_bytes, parts) = texture.split(suffix.is_empty());
    fs::write(head, head_bytes)?;
    let mut written = vec![head.to_path_buf()];
    for (k, part) in parts.iter().enumerate() {
        let path = PathBuf::from(format!("{base}.{}{suffix}", k + 1));
        fs::write(&path, part)?;
        written.push(path);
    }
    Ok(written)
}

impl Texture {
    /// The largest mip level whose longer side is at most `side`, decoded.
    pub fn preview(&self, side: usize) -> Result<Image> {
        let (mut w, mut h) = (self.width() as usize, self.height() as usize);
        let mut level = 0;
        while w.max(h) > side && level + 1 < self.mips.len() {
            (w, h) = ((w / 2).max(1), (h / 2).max(1));
            level += 1;
        }
        let data = self.mips.get(level).ok_or_else(|| Error::new(0, "the texture has no mip levels"))?;
        decode(self.format(), w, h, data)
    }
}

fn to_565(c: [u8; 4]) -> u16 {
    let r = (c[0] as u16 * 31 + 127) / 255;
    let g = (c[1] as u16 * 63 + 127) / 255;
    let b = (c[2] as u16 * 31 + 127) / 255;
    (r << 11) | (g << 5) | b
}

fn from_565(v: u16) -> [u8; 3] {
    let (r, g, b) = ((v >> 11) & 31, (v >> 5) & 63, v & 31);
    [((r * 255 + 15) / 31) as u8, ((g * 255 + 31) / 63) as u8, ((b * 255 + 15) / 31) as u8]
}

/// The four colours a BC1 block's two endpoints stand for.
fn bc1_palette(c0: u16, c1: u16, always_four: bool) -> [[u8; 4]; 4] {
    let (a, b) = (from_565(c0), from_565(c1));
    let mix = |x: u8, y: u8, wx: u16, wy: u16| ((x as u16 * wx + y as u16 * wy + (wx + wy) / 2) / (wx + wy)) as u8;
    let rgb = |c: [u8; 3]| [c[0], c[1], c[2], 255];
    if c0 > c1 || always_four {
        [
            rgb(a),
            rgb(b),
            rgb([mix(a[0], b[0], 2, 1), mix(a[1], b[1], 2, 1), mix(a[2], b[2], 2, 1)]),
            rgb([mix(a[0], b[0], 1, 2), mix(a[1], b[1], 1, 2), mix(a[2], b[2], 1, 2)]),
        ]
    } else {
        [rgb(a), rgb(b), rgb([mix(a[0], b[0], 1, 1), mix(a[1], b[1], 1, 1), mix(a[2], b[2], 1, 1)]), [0, 0, 0, 0]]
    }
}

fn decode_bc1_block(block: &[u8], always_four: bool) -> [[u8; 4]; 16] {
    let palette = bc1_palette(u16::from_le_bytes([block[0], block[1]]), u16::from_le_bytes([block[2], block[3]]), always_four);
    let bits = u32_at(block, 4);
    std::array::from_fn(|i| palette[((bits >> (i * 2)) & 3) as usize])
}

/// Code 16 pixels' colour as a BC1 block in its four-colour mode. The endpoints are the
/// ends of the pixels' spread along their longest colour axis.
fn encode_bc1_block(pixels: &[[u8; 4]; 16]) -> [u8; 8] {
    let (mut lo, mut hi) = ([255u8; 3], [0u8; 3]);
    for p in pixels {
        for c in 0..3 {
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
        }
    }
    // Follow the diagonal of the colour box that the pixels actually lie along.
    let mean: [i32; 3] = std::array::from_fn(|c| pixels.iter().map(|p| p[c] as i32).sum::<i32>() / 16);
    let mut covariance = [0i64; 2];
    for p in pixels {
        let d: [i64; 3] = std::array::from_fn(|c| (p[c] as i32 - mean[c]) as i64);
        covariance[0] += d[0] * d[1];
        covariance[1] += d[1] * d[2];
    }
    let (mut a, mut b) = (hi, lo);
    if covariance[0] < 0 {
        std::mem::swap(&mut a[0], &mut b[0]);
    }
    if covariance[1] < 0 {
        std::mem::swap(&mut a[2], &mut b[2]);
    }
    let (mut c0, mut c1) = (to_565([a[0], a[1], a[2], 255]), to_565([b[0], b[1], b[2], 255]));
    if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let mut out = [0u8; 8];
    out[0..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    if c0 == c1 {
        // Equal endpoints mean the three-colour mode; index 0 is the colour itself.
        return out;
    }
    let palette = bc1_palette(c0, c1, false);
    let mut bits = 0u32;
    for (i, p) in pixels.iter().enumerate() {
        let best = (0..4)
            .min_by_key(|&k| (0..3).map(|c| (p[c] as i32 - palette[k][c] as i32).pow(2)).sum::<i32>())
            .expect("four candidates");
        bits |= (best as u32) << (i * 2);
    }
    out[4..8].copy_from_slice(&bits.to_le_bytes());
    out
}

/// The eight values a BC4 block's two endpoints stand for, as numbers in the channel's range.
fn bc4_palette(a0: i32, a1: i32, low: i32, high: i32) -> [i32; 8] {
    let mut out = [a0, a1, 0, 0, 0, 0, 0, 0];
    if a0 > a1 {
        for k in 1..7 {
            out[k + 1] = ((7 - k as i32) * a0 + k as i32 * a1).div_euclid(7);
        }
    } else {
        for k in 1..5 {
            out[k + 1] = ((5 - k as i32) * a0 + k as i32 * a1).div_euclid(5);
        }
        out[6] = low;
        out[7] = high;
    }
    out
}

fn decode_bc4_block(block: &[u8], signed: bool) -> [i32; 16] {
    let (a0, a1, low, high) = if signed {
        ((block[0] as i8 as i32).max(-127), (block[1] as i8 as i32).max(-127), -127, 127)
    } else {
        (block[0] as i32, block[1] as i32, 0, 255)
    };
    let palette = bc4_palette(a0, a1, low, high);
    let bits = u64::from_le_bytes([block[2], block[3], block[4], block[5], block[6], block[7], 0, 0]);
    std::array::from_fn(|i| palette[((bits >> (i * 3)) & 7) as usize])
}

/// Code 16 values as a BC4 block in its eight-value mode.
fn encode_bc4_block(values: &[i32; 16], signed: bool) -> [u8; 8] {
    let (lo, hi) = (*values.iter().min().expect("16 values"), *values.iter().max().expect("16 values"));
    let byte = |v: i32| if signed { v as i8 as u8 } else { v as u8 };
    let mut out = [byte(hi), byte(lo), 0, 0, 0, 0, 0, 0];
    if hi == lo {
        return out;
    }
    let palette = bc4_palette(hi, lo, if signed { -127 } else { 0 }, if signed { 127 } else { 255 });
    let mut bits = 0u64;
    for (i, v) in values.iter().enumerate() {
        let best = (0..8).min_by_key(|&k| (v - palette[k]).abs()).expect("eight candidates");
        bits |= (best as u64) << (i * 3);
    }
    out[2..8].copy_from_slice(&bits.to_le_bytes()[..6]);
    out
}

/// Decode one mip level into an image. For the two-channel formats the channels go to red
/// and green; for the one-channel formats the value fills red, green and blue. Signed
/// values are mapped from -127..127 onto 1..255.
pub fn decode(format: Format, width: usize, height: usize, data: &[u8]) -> Result<Image> {
    let block = format.block_bytes().ok_or_else(|| Error::new(0, format!("{} is not decoded yet", format.name())))?;
    let (bw, bh) = (width.div_ceil(4).max(1), height.div_ceil(4).max(1));
    if width == 0 || height == 0 || bw.checked_mul(bh).and_then(|n| n.checked_mul(block)) != Some(data.len()) {
        return Err(Error::new(0, "the data does not match the image size"));
    }
    let mut image = Image::new(width, height);
    let lift = |v: i32, signed: bool| if signed { (v + 128) as u8 } else { v as u8 };
    for by in 0..bh {
        for bx in 0..bw {
            let b = &data[(by * bw + bx) * block..][..block];
            let pixels: [[u8; 4]; 16] = match format {
                Format::Bc1 => decode_bc1_block(b, false),
                Format::Bc7 => crate::bc7::decode_block(b),
                Format::Bc3 => {
                    let alpha = decode_bc4_block(&b[..8], false);
                    let colour = decode_bc1_block(&b[8..], true);
                    std::array::from_fn(|i| [colour[i][0], colour[i][1], colour[i][2], alpha[i] as u8])
                }
                Format::Bc4 | Format::Bc4Signed => {
                    let signed = format == Format::Bc4Signed;
                    let v = decode_bc4_block(b, signed);
                    std::array::from_fn(|i| [lift(v[i], signed); 3]).map(|c| [c[0], c[1], c[2], 255])
                }
                _ => {
                    let signed = format == Format::Bc5Signed;
                    let (r, g) = (decode_bc4_block(&b[..8], signed), decode_bc4_block(&b[8..], signed));
                    std::array::from_fn(|i| [lift(r[i], signed), lift(g[i], signed), 0, 255])
                }
            };
            image.put_block(bx, by, &pixels);
        }
    }
    Ok(image)
}

/// Encode an image as one mip level. The inverse of `decode`, as far as the formats allow.
pub fn encode(format: Format, image: &Image) -> Result<Vec<u8>> {
    if image.width == 0 || image.height == 0 || image.rgba.len() != image.width * image.height * 4 {
        return Err(Error::new(0, "the image is empty or its data does not match its size"));
    }
    let (bw, bh) = (image.width.div_ceil(4), image.height.div_ceil(4));
    let mut out = Vec::with_capacity(bw * bh * 16);
    let drop = |v: u8, signed: bool| if signed { (v as i32 - 128).max(-127) } else { v as i32 };
    for by in 0..bh {
        for bx in 0..bw {
            let pixels = image.block(bx, by);
            match format {
                Format::Bc1 => out.extend_from_slice(&encode_bc1_block(&pixels)),
                Format::Bc3 => {
                    out.extend_from_slice(&encode_bc4_block(&std::array::from_fn(|i| pixels[i][3] as i32), false));
                    out.extend_from_slice(&encode_bc1_block(&pixels));
                }
                Format::Bc4 | Format::Bc4Signed => {
                    let signed = format == Format::Bc4Signed;
                    out.extend_from_slice(&encode_bc4_block(&std::array::from_fn(|i| drop(pixels[i][0], signed)), signed));
                }
                Format::Bc5 | Format::Bc5Signed => {
                    let signed = format == Format::Bc5Signed;
                    for c in 0..2 {
                        out.extend_from_slice(&encode_bc4_block(&std::array::from_fn(|i| drop(pixels[i][c], signed)), signed));
                    }
                }
                _ => return Err(Error::new(0, format!("{} is not encoded yet", format.name()))),
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(width: u32, height: u32, mips: u32, code: &[u8; 4]) -> [u8; HEADER] {
        let mut h = [0u8; HEADER];
        h[0..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
        h[8..12].copy_from_slice(&height.to_le_bytes());
        h[12..16].copy_from_slice(&width.to_le_bytes());
        h[24..28].copy_from_slice(&mips.to_le_bytes());
        h[80..84].copy_from_slice(code);
        h
    }

    fn sample() -> Texture {
        let mut t = Texture { header: header(64, 32, 5, b"DXT1"), extension: None, mips: Vec::new() };
        for (level, size) in t.mip_sizes().unwrap().into_iter().enumerate() {
            t.mips.push(vec![level as u8 + 1; size]);
        }
        t
    }

    #[test]
    fn mip_sizes_follow_the_block_grid() {
        assert_eq!(sample().mip_sizes().unwrap(), vec![16 * 8 * 8, 8 * 4 * 8, 4 * 2 * 8, 2 * 8, 8]);
    }

    #[test]
    fn split_keeps_three_levels_in_the_header_file() {
        let t = sample();
        let (head, parts) = t.split(true);
        assert_eq!(parts.len(), 2);
        // Part 1 is the smaller of the two large levels.
        assert_eq!(parts[0], t.mips[1]);
        assert_eq!(parts[1], t.mips[0]);
        assert_eq!(head.len(), 4 + HEADER + t.mips[2].len() + t.mips[3].len() + t.mips[4].len());
        assert_eq!(Texture::join(&head, &parts).unwrap(), t);
        let (bare, _) = t.split(false);
        assert_eq!(Texture::join(&bare, &parts).unwrap(), t);
    }

    #[test]
    fn wrong_pieces_are_refused() {
        let t = sample();
        let (head, mut parts) = t.split(true);
        assert!(Texture::join(&head[..head.len() - 1], &parts).is_err());
        parts[0].push(0);
        assert!(Texture::join(&head, &parts).is_err());
        assert!(Texture::join(b"DDS short", &[]).is_err());
        let mut huge = sample();
        huge.header[8..16].copy_from_slice(&[0xFF; 8]);
        assert!(Texture::join(&huge.split(true).0, &[]).is_err());
    }

    #[test]
    fn dx10_formats_are_recognised() {
        let mut t = Texture { header: header(8, 8, 1, b"DX10"), extension: Some([0; DX10]), mips: vec![vec![0; 64]] };
        t.extension.as_mut().unwrap()[0] = 84;
        assert_eq!(t.format(), Format::Bc5Signed);
        let (head, parts) = t.split(true);
        assert_eq!(head.len(), 4 + HEADER + DX10 + 64);
        assert_eq!(Texture::join(&head, &parts).unwrap(), t);
    }

    fn gradient(width: usize, height: usize) -> Image {
        let mut image = Image::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let at = (y * width + x) * 4;
                image.rgba[at..at + 4].copy_from_slice(&[(x * 255 / width) as u8, (y * 255 / height) as u8, 128, 255 - (x * 200 / width) as u8]);
            }
        }
        image
    }

    fn worst(a: &Image, b: &Image, channels: &[usize]) -> i32 {
        a.rgba
            .chunks_exact(4)
            .zip(b.rgba.chunks_exact(4))
            .flat_map(|(p, q)| channels.iter().map(move |&c| (p[c] as i32 - q[c] as i32).abs()))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn smooth_images_survive_every_format() {
        let image = gradient(32, 16);
        for (format, channels, limit) in [
            // Four colours on one line cannot follow red and green changing separately.
            (Format::Bc1, &[0usize, 1, 2][..], 40),
            (Format::Bc3, &[0, 1, 2, 3][..], 40),
            // Eight steps across a block whose green spans 64 levels are 9 apart.
            (Format::Bc4, &[0][..], 6),
            (Format::Bc4Signed, &[0][..], 6),
            (Format::Bc5, &[0, 1][..], 6),
            (Format::Bc5Signed, &[0, 1][..], 6),
        ] {
            let data = encode(format, &image).unwrap();
            assert_eq!(data.len(), 8 * 4 * format.block_bytes().unwrap());
            let back = decode(format, 32, 16, &data).unwrap();
            assert!(worst(&image, &back, channels) <= limit, "{} is off by {}", format.name(), worst(&image, &back, channels));
        }
    }

    #[test]
    fn flat_blocks_are_exact_where_the_format_allows() {
        let mut image = Image::new(4, 4);
        for p in image.rgba.chunks_exact_mut(4) {
            p.copy_from_slice(&[255, 0, 255, 200]);
        }
        let back = decode(Format::Bc3, 4, 4, &encode(Format::Bc3, &image).unwrap()).unwrap();
        assert_eq!(back, image);
        let back = decode(Format::Bc5, 4, 4, &encode(Format::Bc5, &image).unwrap()).unwrap();
        assert_eq!(&back.rgba[..2], &[255, 0]);
    }

    #[test]
    fn odd_sizes_and_bad_data_are_handled() {
        let image = gradient(6, 5);
        let data = encode(Format::Bc1, &image).unwrap();
        assert_eq!(data.len(), 2 * 2 * 8);
        assert_eq!(decode(Format::Bc1, 6, 5, &data).unwrap().rgba.len(), 6 * 5 * 4);
        assert!(decode(Format::Bc1, 6, 5, &data[..8]).is_err());
        assert!(encode(Format::Bc1, &Image::new(0, 4)).is_err());
    }

    #[test]
    fn built_textures_follow_the_shipped_header() {
        let mut opaque = gradient(64, 32);
        opaque.rgba.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        let t = build(&opaque, Kind::Colour).unwrap();
        assert_eq!((t.width(), t.height(), t.mip_count(), t.format()), (64, 32, 5, Format::Bc1));
        assert_eq!(t.mips.len(), 5);
        assert_eq!(u32_at(&t.header, 4), 0x21007);
        assert_eq!(u32_at(&t.header, 32), 0x200800);
        assert_eq!(u32_at(&t.header, 104), 0x401008);
        assert_eq!(&t.header[120..124], b"FYRC");
        let (head, parts) = t.split(true);
        assert_eq!(parts.len(), 2);
        assert_eq!(Texture::join(&head, &parts).unwrap(), t);

        opaque.rgba[3] = 0;
        assert_eq!(build(&opaque, Kind::Colour).unwrap().format(), Format::Bc3);

        let gloss = build(&gradient(16, 16), Kind::Gloss).unwrap();
        assert_eq!((gloss.format(), gloss.extension.map(|e| u32_at(&e, 0))), (Format::Bc4, Some(80)));
        assert_eq!(f32::from_bits(u32_at(&gloss.header, 56)), 1.0);
        assert_eq!(u32_at(&gloss.header, 60), 0);
    }

    #[test]
    fn sizes_come_down_to_powers_of_two() {
        let t = build(&gradient(100, 60), Kind::Colour).unwrap();
        assert_eq!((t.width(), t.height(), t.mip_count()), (64, 32, 5));
        let tiny = build(&gradient(3, 3), Kind::Colour).unwrap();
        assert_eq!((tiny.width(), tiny.height(), tiny.mip_count()), (4, 4, 1));
        assert!(build(&Image::new(0, 4), Kind::Colour).is_err());
        assert_eq!(gradient(64, 64).resized(16, 16).width, 16);
        assert_eq!(gradient(10, 10).resized(16, 4).rgba.len(), 16 * 4 * 4);
    }

    #[test]
    fn normals_survive_building_and_reading_back() {
        let mut flat = Image::new(16, 16);
        for (i, p) in flat.rgba.chunks_exact_mut(4).enumerate() {
            // Mostly straight up, with a tilt that grows across the image.
            p.copy_from_slice(&[128 + (i % 16) as u8 * 4, 128, 240, 255]);
        }
        let source = flat.clone();
        flat.colours_to_normals();
        let t = build(&flat, Kind::Normal { gloss: true }).unwrap();
        assert_eq!((t.format(), t.mip_count()), (Format::Bc5Signed, 3));
        assert_eq!(u32_at(&t.header, 32), 0x200400);
        let brightness = f32::from_bits(u32_at(&t.header, 36));
        assert!((0.6..0.75).contains(&brightness), "{brightness}");
        let mut back = t.preview(16).unwrap();
        back.normals_to_colours();
        // The source is not at unit length, so compare directions through the red channel.
        for (a, b) in back.rgba.chunks_exact(4).zip(source.rgba.chunks_exact(4)) {
            let length = ((b[0] as f32 - 127.5).powi(2) + (b[1] as f32 - 127.5).powi(2) + (b[2] as f32 - 127.5).powi(2)).sqrt();
            let expected = (b[0] as f32 - 127.5) / length * 127.5 + 127.5;
            assert!((a[0] as f32 - expected).abs() < 4.0, "{} against {expected}", a[0]);
        }
        assert_eq!(t.preview(4).unwrap().width, 4);
    }

    #[test]
    fn halving_averages_four_pixels() {
        let mut image = Image::new(2, 2);
        image.rgba = vec![0, 0, 0, 255, 100, 0, 0, 255, 0, 200, 0, 255, 100, 200, 40, 255];
        assert_eq!(image.half().rgba, vec![50, 100, 10, 255]);
    }
}
