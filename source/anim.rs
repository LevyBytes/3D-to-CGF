//! Animation: the clip data chunk (kind 0x194FBC50) and the clip index chunk (kind 0xF7351608)
//! of an animation database.
//!
//! The block and key layouts were first worked out by the StarBreaker project (MIT licence,
//! Diogo Trindade); this module is written from that description and checked against a
//! shipped database, which it reads and writes back byte for byte.
//!
//! Clip data, all little-endian:
//!
//! ```text
//! 0   u32 size of everything after this word, up to the end of the key data
//! 4   one header per clip, back to back:
//!       "#dba", u16 controller count, u16 0xAA55, u32 size word
//!       count x u32 bone id (CRC-32 of the bone's name)
//!       count x 24-byte controller: rotation track, then position track, each
//!         u16 key count, u16 format, u32 offset of the key times, u32 offset of the key
//!         values; offsets count from the start of the controller, and a track without
//!         keys is all zero
//! ..  key blobs, back to back, in the order the controllers first name them; a blob that
//!     several tracks share is stored once
//! ..  zero bytes to a multiple of 8
//! ```
//!
//! Key times, by the low four bits of the format: 0 is one byte per key, 1 is a u16 per key,
//! 2 is a u16 first frame, a u16 last frame and one bit per frame from first to last, set
//! where there is a key, padded with zero bytes to an even length.
//!
//! Rotation values, by the high byte of the format: 0x80 is four floats (x, y, z, w); 0x82
//! is 48 bits holding the three smaller parts in 15 bits each and the number of the largest
//! part in the top two bits.
//!
//! Position values, by the high byte: 0xC0 is three floats; 0xC1 is a scale and an offset
//! (three floats each) and then three u16 per key; 0xC2 is the same header and then, for
//! each axis whose scale is a real number, every key's u16 for that axis.
//!
//! Not understood: the size word of each clip (it lies between the clip's stored bytes and
//! the bytes its tracks refer to), and bit 0x40 of the format, which every track sets.

use std::collections::BTreeMap;

use crate::bytes::{Error, Reader, Result, Writer};

const CLIP_MARK: &[u8; 4] = b"#dba";
const SINGLE_MARK: &[u8; 4] = b"#caf";
const HEADER: usize = 12;
const CONTROLLER: usize = 24;
/// A scale at or above this marks an axis that does not move.
const STILL: f32 = 3.0e38;
const SMALL_TREE_SCALE: f32 = 23170.0;
const SMALL_TREE_RANGE: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// The keys of one track: where its times and values are among the clip data's blobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Track {
    pub count: u16,
    pub format: u16,
    /// Index into `ClipData::blobs`.
    pub times: usize,
    pub values: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controller {
    /// The CRC-32 of the bone's name.
    pub bone: u32,
    pub rotation: Option<Track>,
    pub position: Option<Track>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub mark: u16,
    /// Kept as stored; its rule is not known.
    pub size: u32,
    pub controllers: Vec<Controller>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClipData {
    pub clips: Vec<Clip>,
    /// Key times and key values, in file order.
    pub blobs: Vec<Vec<u8>>,
    /// The chunk as it was read, kept when its blobs overlap (tracks sharing part of each
    /// other's keys), so that it is written back unchanged.
    pub whole: Option<Vec<u8>>,
}

/// One bone's keys in real values: frame numbers with rotations (x, y, z, w) and positions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BoneKeys {
    pub bone: u32,
    pub rotations: Vec<(u16, [f32; 4])>,
    pub positions: Vec<(u16, [f32; 3])>,
}

/// One animation clip in real values: each bone's keys, by the bone's id.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Motion {
    pub name: String,
    /// Frames per second; a key's time in seconds is its frame number divided by this.
    pub fps: f32,
    pub bones: Vec<BoneKeys>,
}

/// The two chunks of a new animation database holding `motions`. Each clip is named
/// `<folder>/<clip name>.caf`, in lower case, as shipped databases name theirs.
///
/// Guesses, not confirmed by the game: the start rotation and position of each entry are
/// left at rest, and the flag word is the 2 every shipped entry has.
pub fn database(motions: &[Motion], folder: &str) -> Result<(ClipData, ClipIndex)> {
    let mut data = ClipData::default();
    let mut index = ClipIndex::default();
    for motion in motions {
        data.add(&motion.bones)?;
        let last = motion
            .bones
            .iter()
            .flat_map(|b| b.rotations.iter().map(|k| k.0).chain(b.positions.iter().map(|k| k.0)))
            .max()
            .unwrap_or(0);
        let name: String = motion
            .name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' })
            .collect();
        index.clips.push(ClipEntry {
            name: format!("{}/{name}.caf", folder.trim_end_matches('/').to_ascii_lowercase()),
            flags: 2,
            fps: motion.fps.round().clamp(1.0, 65535.0) as u16,
            controllers: motion.bones.len() as u16,
            version: 0x0009_0000,
            reserved: 0,
            end_frame: last as u32,
            start_rotation: [0.0, 0.0, 0.0, 1.0],
            start_position: [0.0; 3],
        });
    }
    Ok((data, index))
}

/// The two chunks of a single-clip file (`.caf`) holding `motion`: the clip's 48 bytes of
/// facts (chunk 0x4733C6ED, as an entry of a clip index without its name) and its block
/// (chunk 0xA9496CB5). The block is the clip's block in a database with `#caf` in place of
/// `#dba` and 0xFFFF in place of 0xAA55, as shipped single-clip files have it; the engine
/// streams such a clip from a loose file, where it registers a loose database for no one.
pub fn single(motion: &Motion) -> Result<(Vec<u8>, Vec<u8>)> {
    let (data, index) = database(std::slice::from_ref(motion), "single")?;
    let bytes = data.write()?;
    let total = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let mut block = bytes[4..4 + total].to_vec();
    if block.len() < HEADER || &block[..4] != CLIP_MARK {
        return Err(Error::new(0, "the clip block is not laid out as expected"));
    }
    block[..4].copy_from_slice(SINGLE_MARK);
    block[6..8].copy_from_slice(&0xFFFFu16.to_le_bytes());
    Ok((index.clips[0].facts(), block))
}

fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

/// The byte size of a key time blob that starts at `data[at..]`.
fn times_size(data: &[u8], at: usize, count: usize, format: u16) -> Result<usize> {
    match format & 0x0F {
        0 => Ok(count),
        1 => Ok(count * 2),
        2 => {
            let head = data.get(at..at + 4).ok_or_else(|| Error::new(at, "key times pass the end of the chunk"))?;
            let (first, last) = (u16_at(head, 0) as usize, u16_at(head, 2) as usize);
            if last < first {
                return Err(Error::new(at, "key times end before they start"));
            }
            let bytes = (last - first + 1).div_ceil(8);
            Ok(4 + bytes + bytes % 2)
        }
        other => Err(Error::new(at, format!("key time format {other} is not known"))),
    }
}

/// The byte size of a key value blob that starts at `data[at..]`.
fn values_size(data: &[u8], at: usize, count: usize, format: u16) -> Result<usize> {
    match format >> 8 {
        0x80 => Ok(count * 16),
        0x82 => Ok(count * 6),
        0xC0 => Ok(count * 12),
        0xC1 => Ok(24 + count * 6),
        0xC2 => {
            let head = data.get(at..at + 12).ok_or_else(|| Error::new(at, "key values pass the end of the chunk"))?;
            let moving = (0..3).filter(|&i| f32_at(head, i * 4).abs() < STILL).count();
            Ok(24 + count * moving * 2)
        }
        other => Err(Error::new(at, format!("key value format 0x{other:02X} is not known"))),
    }
}

/// The three smaller parts of a unit quaternion in 15 bits each, and the number of the
/// largest part in the top two bits of 48. The inverse of `unpack_rotation`.
pub fn pack_rotation(q: [f32; 4]) -> [u8; 6] {
    let mut largest = 0;
    for i in 1..4 {
        if q[i].abs() > q[largest].abs() {
            largest = i;
        }
    }
    let sign = if q[largest] < 0.0 { -1.0 } else { 1.0 };
    let mut bits = (largest as u64) << 46;
    let mut shift = 0;
    for i in (0..4).filter(|&i| i != largest) {
        let v = ((q[i] * sign + SMALL_TREE_RANGE) * SMALL_TREE_SCALE).round().clamp(0.0, 32767.0) as u64;
        bits |= v << shift;
        shift += 15;
    }
    let b = bits.to_le_bytes();
    [b[0], b[1], b[2], b[3], b[4], b[5]]
}

pub fn unpack_rotation(raw: &[u8]) -> [f32; 4] {
    let bits = u64::from_le_bytes([raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], 0, 0]);
    let largest = (bits >> 46) as usize;
    let mut q = [0.0f32; 4];
    let mut rest = 1.0f32;
    let mut shift = 0;
    for i in (0..4).filter(|&i| i != largest) {
        let v = ((bits >> shift) & 0x7FFF) as f32 / SMALL_TREE_SCALE - SMALL_TREE_RANGE;
        q[i] = v;
        rest -= v * v;
        shift += 15;
    }
    q[largest] = rest.max(0.0).sqrt();
    q
}

impl ClipData {
    /// The one clip of a single-clip file (`.caf`, chunk kind 0xA9496CB5): the same block
    /// as a clip of a database, under its own mark and without the size word before it.
    pub fn parse_single(data: &[u8]) -> Result<Self> {
        if data.len() < HEADER || &data[..4] != SINGLE_MARK {
            return Err(Error::new(0, "not a single clip block"));
        }
        let size = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
        if size < HEADER || size > data.len() {
            return Err(Error::new(8, "the clip's size passes the end of the chunk"));
        }
        let mut as_database = Vec::with_capacity(size + 12);
        as_database.extend_from_slice(&(size as u32).to_le_bytes());
        as_database.extend_from_slice(CLIP_MARK);
        as_database.extend_from_slice(&data[4..size]);
        as_database.resize(as_database.len().next_multiple_of(8), 0);
        // A single clip's key data is laid out with gaps of a byte or two.
        Self::parse_laid_out(&as_database, true)
    }

    pub fn parse(data: &[u8]) -> Result<Self> {
        Self::parse_laid_out(data, false)
    }

    fn parse_laid_out(data: &[u8], gaps: bool) -> Result<Self> {
        let mut r = Reader::new(data);
        let total = r.u32()? as usize;
        if 4 + total > data.len() {
            return Err(Error::new(0, "the size word passes the end of the chunk"));
        }
        // First pass: the headers, with every track's absolute offsets.
        struct Raw {
            count: u16,
            format: u16,
            times: usize,
            values: usize,
        }
        let mut clips: Vec<(u16, u32, Vec<(u32, [Option<Raw>; 2])>)> = Vec::new();
        while r.remaining() >= HEADER && &data[r.pos()..r.pos() + 4] == CLIP_MARK {
            r.bytes(4)?;
            let count = r.u16()? as usize;
            let mark = r.u16()?;
            let size = r.u32()?;
            let mut bones = Vec::with_capacity(count);
            for _ in 0..count {
                bones.push(r.u32()?);
            }
            let mut controllers = Vec::with_capacity(count);
            for bone in bones {
                let at = r.pos();
                let mut tracks = [None, None];
                for slot in &mut tracks {
                    let (count, format, times, values) = (r.u16()?, r.u16()?, r.u32()? as usize, r.u32()? as usize);
                    if count == 0 {
                        if format != 0 || times != 0 || values != 0 {
                            return Err(Error::new(at, "a track without keys is not all zero"));
                        }
                        continue;
                    }
                    *slot = Some(Raw { count, format, times: at + times, values: at + values });
                }
                controllers.push((bone, tracks));
            }
            clips.push((mark, size, controllers));
        }
        let headers_end = r.pos();

        // Second pass: every blob the tracks name, with its size.
        let mut sizes: BTreeMap<usize, usize> = BTreeMap::new();
        let mut note = |at: usize, size: usize| -> Result<()> {
            // Two tracks may share a blob, one reading fewer keys of it than the other: the
            // blob is as long as its longest reader takes.
            let longest = sizes.get(&at).map_or(size, |old| (*old).max(size));
            sizes.insert(at, longest);
            Ok(())
        };
        for (_, _, controllers) in &clips {
            for (_, tracks) in controllers {
                for t in tracks.iter().flatten() {
                    note(t.times, times_size(data, t.times, t.count as usize, t.format)?)?;
                    note(t.values, values_size(data, t.values, t.count as usize, t.format)?)?;
                }
            }
        }
        let mut cursor = headers_end;
        let mut index: BTreeMap<usize, usize> = BTreeMap::new();
        let mut blobs = Vec::with_capacity(sizes.len());
        // Blobs lie back to back, or overlap where tracks share part of each other's keys.
        let mut overlap = false;
        for (&at, &size) in &sizes {
            if at > cursor && gaps {
                overlap = true;
            } else if at > cursor {
                return Err(Error::new(at, format!("key data does not follow the data before it, which ends at byte {cursor}")));
            }
            overlap |= at < cursor;
            let blob = data.get(at..at + size).ok_or_else(|| Error::new(at, "key data passes the end of the chunk"))?;
            index.insert(at, blobs.len());
            blobs.push(blob.to_vec());
            cursor = cursor.max(at + size);
        }
        if cursor != 4 + total {
            return Err(Error::new(cursor, format!("key data ends at byte {cursor}, the size word says {}", 4 + total)));
        }
        if data[cursor..].iter().any(|&b| b != 0) || data.len() != cursor.next_multiple_of(8) {
            return Err(Error::new(cursor, "the bytes after the key data are not padding to a multiple of 8"));
        }

        let clips = clips
            .into_iter()
            .map(|(mark, size, controllers)| Clip {
                mark,
                size,
                controllers: controllers
                    .into_iter()
                    .map(|(bone, tracks)| {
                        let [rotation, position] = tracks.map(|t| {
                            t.map(|t| Track { count: t.count, format: t.format, times: index[&t.times], values: index[&t.values] })
                        });
                        Controller { bone, rotation, position }
                    })
                    .collect(),
            })
            .collect();
        Ok(Self { clips, blobs, whole: overlap.then(|| data.to_vec()) })
    }

    pub fn write(&self) -> Result<Vec<u8>> {
        if let Some(whole) = &self.whole {
            return Ok(whole.clone());
        }
        let headers: usize = self.clips.iter().map(|c| HEADER + c.controllers.len() * (4 + CONTROLLER)).sum();
        let mut starts = Vec::with_capacity(self.blobs.len());
        let mut cursor = 4 + headers;
        for blob in &self.blobs {
            starts.push(cursor);
            cursor += blob.len();
        }
        let mut w = Writer::new();
        w.u32((cursor - 4) as u32);
        for clip in &self.clips {
            w.bytes(CLIP_MARK);
            w.u16(clip.controllers.len() as u16);
            w.u16(clip.mark);
            w.u32(clip.size);
            for c in &clip.controllers {
                w.u32(c.bone);
            }
            for c in &clip.controllers {
                let at = w.out.len();
                for track in [&c.rotation, &c.position] {
                    match track {
                        Some(t) => {
                            let place = |blob: usize| {
                                starts
                                    .get(blob)
                                    .map(|s| (s - at) as u32)
                                    .ok_or_else(|| Error::new(at, "a track names a blob the clip data lacks"))
                            };
                            w.u16(t.count);
                            w.u16(t.format);
                            w.u32(place(t.times)?);
                            w.u32(place(t.values)?);
                        }
                        None => w.bytes(&[0; 12]),
                    }
                }
            }
        }
        for blob in &self.blobs {
            w.bytes(blob);
        }
        w.align_zero(8);
        Ok(w.out)
    }

    /// The frame number of each key of a track.
    pub fn frames(&self, track: &Track) -> Result<Vec<u16>> {
        let blob = self.blobs.get(track.times).ok_or_else(|| Error::new(0, "a track names a blob the clip data lacks"))?;
        let count = track.count as usize;
        let short = || Error::new(0, "key times are cut short");
        match track.format & 0x0F {
            0 => Ok(blob.get(..count).ok_or_else(short)?.iter().map(|&b| b as u16).collect()),
            1 => Ok(blob.get(..count * 2).ok_or_else(short)?.chunks_exact(2).map(|b| u16_at(b, 0)).collect()),
            2 => {
                let first = u16_at(blob.get(..4).ok_or_else(short)?, 0);
                let mut out = Vec::with_capacity(count);
                for (i, byte) in blob[4..].iter().enumerate() {
                    for bit in 0..8 {
                        if byte >> bit & 1 == 1 {
                            out.push(first.wrapping_add((i * 8 + bit) as u16));
                        }
                    }
                }
                if out.len() != count {
                    return Err(Error::new(0, format!("{} frames are marked for {count} keys", out.len())));
                }
                Ok(out)
            }
            other => Err(Error::new(0, format!("key time format {other} is not known"))),
        }
    }

    pub fn rotations(&self, track: &Track) -> Result<Vec<[f32; 4]>> {
        let blob = self.blobs.get(track.values).ok_or_else(|| Error::new(0, "a track names a blob the clip data lacks"))?;
        match track.format >> 8 {
            0x80 => Ok(blob.chunks_exact(16).map(|b| [f32_at(b, 0), f32_at(b, 4), f32_at(b, 8), f32_at(b, 12)]).collect()),
            0x82 => Ok(blob.chunks_exact(6).map(unpack_rotation).collect()),
            other => Err(Error::new(0, format!("rotation format 0x{other:02X} is not known"))),
        }
    }

    pub fn positions(&self, track: &Track) -> Result<Vec<[f32; 3]>> {
        let blob = self.blobs.get(track.values).ok_or_else(|| Error::new(0, "a track names a blob the clip data lacks"))?;
        let count = track.count as usize;
        let vec3 = |b: &[u8], at: usize| [f32_at(b, at), f32_at(b, at + 4), f32_at(b, at + 8)];
        match track.format >> 8 {
            0xC0 => Ok(blob.chunks_exact(12).map(|b| vec3(b, 0)).collect()),
            0xC1 => {
                let (scale, offset) = (vec3(blob, 0), vec3(blob, 12));
                Ok(blob[24..]
                    .chunks_exact(6)
                    .map(|b| std::array::from_fn(|i| u16_at(b, i * 2) as f32 * scale[i] + offset[i]))
                    .collect())
            }
            0xC2 => {
                let (scale, offset) = (vec3(blob, 0), vec3(blob, 12));
                let mut out = vec![offset; count];
                let mut at = 24;
                for axis in (0..3).filter(|&i| scale[i].abs() < STILL) {
                    for key in out.iter_mut() {
                        key[axis] = u16_at(blob, at) as f32 * scale[axis] + offset[axis];
                        at += 2;
                    }
                }
                Ok(out)
            }
            other => Err(Error::new(0, format!("position format 0x{other:02X} is not known"))),
        }
    }

    /// One clip's keys in real values.
    pub fn keys(&self, clip: usize) -> Result<Vec<BoneKeys>> {
        let clip = self.clips.get(clip).ok_or_else(|| Error::new(0, "no such clip"))?;
        let mut out = Vec::with_capacity(clip.controllers.len());
        for c in &clip.controllers {
            let mut keys = BoneKeys { bone: c.bone, ..BoneKeys::default() };
            if let Some(t) = &c.rotation {
                keys.rotations = self.frames(t)?.into_iter().zip(self.rotations(t)?).collect();
            }
            if let Some(t) = &c.position {
                keys.positions = self.frames(t)?.into_iter().zip(self.positions(t)?).collect();
            }
            out.push(keys);
        }
        Ok(out)
    }

    /// Add a clip from real values. Rotations are packed in 48 bits and positions stored
    /// as floats; key times are one byte each, or two when a frame number passes 255.
    /// Keys must be in frame order. A blob equal to one already stored is shared.
    pub fn add(&mut self, bones: &[BoneKeys]) -> Result<()> {
        let mut stored = 0usize;
        let mut controllers = Vec::with_capacity(bones.len());
        for keys in bones {
            let mut track = |frames: Vec<u16>, values: Vec<u8>, kind: u16, blobs: &mut Vec<Vec<u8>>| -> Result<Option<Track>> {
                if frames.is_empty() {
                    return Ok(None);
                }
                if frames.len() > u16::MAX as usize || frames.windows(2).any(|w| w[0] >= w[1]) {
                    return Err(Error::new(0, "a track's keys are not in frame order, or there are too many"));
                }
                let wide = frames.iter().any(|&f| f > 255);
                let times: Vec<u8> = if wide { frames.iter().flat_map(|f| f.to_le_bytes()).collect() } else { frames.iter().map(|&f| f as u8).collect() };
                let mut place = |blob: Vec<u8>| match blobs.iter().position(|b| *b == blob) {
                    Some(i) => i,
                    None => {
                        stored += blob.len();
                        blobs.push(blob);
                        blobs.len() - 1
                    }
                };
                let (times, values) = (place(times), place(values));
                Ok(Some(Track { count: frames.len() as u16, format: kind << 8 | 0x40 | wide as u16, times, values }))
            };
            let rotation = track(
                keys.rotations.iter().map(|k| k.0).collect(),
                keys.rotations.iter().flat_map(|k| pack_rotation(k.1)).collect(),
                0x82,
                &mut self.blobs,
            )?;
            let position = track(
                keys.positions.iter().map(|k| k.0).collect(),
                keys.positions.iter().flat_map(|k| k.1.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).collect(),
                0xC0,
                &mut self.blobs,
            )?;
            controllers.push(Controller { bone: keys.bone, rotation, position });
        }
        // The size word's rule is not known; the header plus the bytes this clip added is
        // the lower of the two bounds seen in shipped files.
        let size = (HEADER + controllers.len() * (4 + CONTROLLER) + stored) as u32;
        self.clips.push(Clip { mark: 0xAA55, size, controllers });
        Ok(())
    }

    /// Things that would stop a reader: a blob index out of range.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, clip) in self.clips.iter().enumerate() {
            for c in &clip.controllers {
                for t in [&c.rotation, &c.position].into_iter().flatten() {
                    if t.times >= self.blobs.len() || t.values >= self.blobs.len() {
                        out.push(format!("clip {i}: bone 0x{:08X} names a blob the clip data lacks", c.bone));
                    } else if let Err(e) = self.frames(t) {
                        out.push(format!("clip {i}: bone 0x{:08X}: {}", c.bone, e.message));
                    }
                }
            }
        }
        out
    }
}

/// One clip's entry in the clip index: 48 bytes, then its name among the names that follow.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipEntry {
    pub name: String,
    pub flags: u32,
    pub fps: u16,
    pub controllers: u16,
    pub version: u32,
    pub reserved: u32,
    pub end_frame: u32,
    /// The rotation (x, y, z, w) and position the clip starts from.
    pub start_rotation: [f32; 4],
    pub start_position: [f32; 3],
}

impl ClipEntry {
    /// The entry's 48 bytes, without its name.
    pub fn facts(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u32(self.flags);
        w.u16(self.fps);
        w.u16(self.controllers);
        w.u32(self.version);
        w.u32(self.reserved);
        w.u32(self.end_frame);
        for v in self.start_rotation {
            w.f32(v);
        }
        w.vec3(self.start_position);
        w.out
    }

    /// An entry from its 48 bytes, named `name`.
    pub fn from_facts(b: &[u8], name: &str) -> Result<Self> {
        if b.len() < 48 {
            return Err(Error::new(0, "a clip's facts are 48 bytes"));
        }
        let mut r = Reader::new(b);
        Ok(Self {
            name: name.to_string(),
            flags: r.u32()?,
            fps: r.u16()?,
            controllers: r.u16()?,
            version: r.u32()?,
            reserved: r.u32()?,
            end_frame: r.u32()?,
            start_rotation: [r.f32()?, r.f32()?, r.f32()?, r.f32()?],
            start_position: r.vec3()?,
        })
    }
}

/// The clip index chunk: a count, a zero word, the entries, then the names, each ended by
/// a zero byte, and zero bytes to a multiple of 8.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClipIndex {
    pub unknown: u32,
    pub clips: Vec<ClipEntry>,
}

impl ClipIndex {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let count = r.u32()? as usize;
        let unknown = r.u32()?;
        if count > r.remaining() / 48 {
            return Err(Error::new(0, format!("clip count {count} does not fit the chunk")));
        }
        let mut clips = Vec::with_capacity(count);
        for _ in 0..count {
            clips.push(ClipEntry {
                name: String::new(),
                flags: r.u32()?,
                fps: r.u16()?,
                controllers: r.u16()?,
                version: r.u32()?,
                reserved: r.u32()?,
                end_frame: r.u32()?,
                start_rotation: [r.f32()?, r.f32()?, r.f32()?, r.f32()?],
                start_position: r.vec3()?,
            });
        }
        for clip in &mut clips {
            let at = r.pos();
            clip.name = std::str::from_utf8(r.cstr()?).map_err(|_| Error::new(at, "clip name is not UTF-8"))?.to_string();
        }
        r.align_zero(8)?;
        if r.remaining() != 0 {
            return Err(Error::new(r.pos(), format!("{} bytes after the clip names", r.remaining())));
        }
        Ok(Self { unknown, clips })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u32(self.clips.len() as u32);
        w.u32(self.unknown);
        for c in &self.clips {
            w.u32(c.flags);
            w.u16(c.fps);
            w.u16(c.controllers);
            w.u32(c.version);
            w.u32(c.reserved);
            w.u32(c.end_frame);
            for v in c.start_rotation {
                w.f32(v);
            }
            w.vec3(c.start_position);
        }
        for c in &self.clips {
            w.bytes(c.name.as_bytes());
            w.bytes(&[0]);
        }
        w.align_zero(8);
        w.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Vec<BoneKeys> {
        let turn = [0.0, 0.0, 0.38268343, 0.9238795];
        vec![
            BoneKeys {
                bone: 0x1111_1111,
                rotations: vec![(0, [0.0, 0.0, 0.0, 1.0]), (10, turn), (20, [0.0, 0.0, 0.0, 1.0])],
                positions: vec![(0, [0.0, 0.0, 1.0]), (20, [0.5, -0.25, 1.0])],
            },
            BoneKeys { bone: 0x2222_2222, rotations: vec![(0, [0.0, 0.0, 0.0, 1.0]), (10, turn), (20, [0.0, 0.0, 0.0, 1.0])], positions: Vec::new() },
            BoneKeys { bone: 0x3333_3333, rotations: Vec::new(), positions: vec![(0, [1.0, 2.0, 3.0]), (300, [4.0, 5.0, 6.0])] },
        ]
    }

    #[test]
    fn a_built_clip_reads_back() {
        let mut data = ClipData::default();
        data.add(&keys()).unwrap();
        // The second bone's rotation shares both blobs with the first.
        assert_eq!(data.clips[0].controllers[1].rotation, data.clips[0].controllers[0].rotation);
        assert_eq!(data.blobs.len(), 6);
        let bytes = data.write().unwrap();
        assert_eq!(bytes.len() % 8, 0);
        let back = ClipData::parse(&bytes).unwrap();
        assert_eq!(back, data);
        assert!(back.problems().is_empty());
        let decoded = back.keys(0).unwrap();
        for (a, b) in decoded.iter().zip(&keys()) {
            assert_eq!(a.bone, b.bone);
            assert_eq!(a.positions, b.positions);
            assert_eq!(a.rotations.len(), b.rotations.len());
            for (x, y) in a.rotations.iter().zip(&b.rotations) {
                assert_eq!(x.0, y.0);
                for i in 0..4 {
                    assert!((x.1[i] - y.1[i]).abs() < 1e-4, "{:?} against {:?}", x.1, y.1);
                }
            }
        }
        // Frame 300 needs two-byte key times.
        assert_eq!(back.clips[0].controllers[2].position.unwrap().format, 0xC041);
        assert_eq!(back.clips[0].controllers[0].rotation.unwrap().format, 0x8240);
    }

    #[test]
    fn a_clip_written_on_its_own_reads_back() {
        let motion = Motion { name: "walk".into(), fps: 30.0, bones: keys() };
        let (facts, block) = single(&motion).unwrap();
        assert_eq!(facts.len(), 48);
        assert_eq!((&block[..4], &block[6..8]), (&b"#caf"[..], &[0xFF, 0xFF][..]));
        let back = ClipData::parse_single(&block).unwrap().keys(0).unwrap();
        let (whole, _) = database(std::slice::from_ref(&motion), "x").unwrap();
        assert_eq!(back, whole.keys(0).unwrap());
        let entry = ClipEntry::from_facts(&facts, "animations/x/walk.caf").unwrap();
        assert_eq!((entry.end_frame, entry.fps, entry.controllers), (300, 30, 3));
        assert_eq!(entry.facts(), facts);
    }

    #[test]
    fn packed_rotations_keep_the_largest_part_positive() {
        for q in [[0.5, -0.5, 0.5, -0.5], [-0.9, 0.1, 0.3, 0.3], [0.0, 1.0, 0.0, 0.0], [0.1, 0.2, -0.95, 0.2]] {
            let length = (q.iter().map(|v| v * v).sum::<f32>()).sqrt();
            let q = q.map(|v| v / length);
            let back = unpack_rotation(&pack_rotation(q));
            // A rotation and its negative are the same rotation.
            let same = (0..4).map(|i| q[i] * back[i]).sum::<f32>().abs();
            assert!(same > 0.99999, "{q:?} came back {back:?}");
        }
    }

    #[test]
    fn frame_marks_and_packed_positions_decode() {
        // Frames 3..=20 with keys at 3, 4 and 20: 18 bits in 3 bytes, padded to 4.
        let times = vec![3, 0, 20, 0, 0b0000_0011, 0, 0b0000_0010, 0];
        let mut values = Vec::new();
        for v in [0.5f32, f32::MAX, 2.0, 1.0, 7.0, -1.0] {
            values.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0u16, 2, 4, 1, 1, 3] {
            values.extend_from_slice(&v.to_le_bytes());
        }
        let data = ClipData {
            clips: vec![Clip {
                mark: 0xAA55,
                size: 0,
                controllers: vec![Controller { bone: 9, rotation: None, position: Some(Track { count: 3, format: 0xC242, times: 0, values: 1 }) }],
            }],
            blobs: vec![times, values],
            whole: None,
        };
        let keys = data.keys(0).unwrap();
        assert_eq!(keys[0].positions, vec![(3, [1.0, 7.0, 1.0]), (4, [2.0, 7.0, 1.0]), (20, [3.0, 7.0, 5.0])]);
        let back = ClipData::parse(&data.write().unwrap()).unwrap();
        assert_eq!(back, data);
    }

    #[test]
    fn bad_clip_data_is_refused() {
        let mut data = ClipData::default();
        data.add(&keys()).unwrap();
        let bytes = data.write().unwrap();
        assert!(ClipData::parse(&bytes[..bytes.len() - 8]).is_err());
        let mut gap = bytes.clone();
        gap[0] = gap[0].wrapping_add(1);
        assert!(ClipData::parse(&gap).is_err());
        let mut unsorted = keys();
        unsorted[0].rotations.swap(0, 1);
        assert!(ClipData::default().add(&unsorted).is_err());
    }

    #[test]
    fn the_index_round_trips() {
        let index = ClipIndex {
            unknown: 0,
            clips: vec![ClipEntry {
                name: "animations/walk.caf".to_string(),
                flags: 2,
                fps: 30,
                controllers: 105,
                version: 0x0009_0000,
                reserved: 0,
                end_frame: 130,
                start_rotation: [0.0, 0.0, 0.0, 1.0],
                start_position: [0.0, 0.0, -0.025],
            }],
        };
        let bytes = index.write();
        assert_eq!(bytes.len() % 8, 0);
        assert_eq!(ClipIndex::parse(&bytes).unwrap(), index);
        assert!(ClipIndex::parse(&bytes[..40]).is_err());
    }
}
