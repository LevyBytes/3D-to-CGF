//! The animation header image (`Animations/Animations.img`): one record per animation clip
//! the engine can know about, read whole when it starts. A clip in an animation database
//! that has no record here gets no id in a character's animation set, so a new database
//! needs a record for each of its clips.
//!
//! Layout, all little-endian, checked against a shipped image of 70,499 records:
//!
//! ```text
//! 0     "#ivo", u32 0x900, u32 1 (one chunk), u32 16 (where the chunk table is)
//! 16    the chunk: u32 kind 0x370275B7, u32 version 0x902, u64 offset (32)
//! 32    u32 record count, then the records, 308 bytes each, then bytes kept as they are
//!
//! record
//! 0x000 u32       flags, the clip index entry's flags (2; 3 for additive clips)
//! 0x004 char[256] the clip's path, lower case, ended and padded with zero bytes
//! 0x104 u32       CRC-32 of the path
//! 0x108 u32       CRC-32 of the database's path, lower case (0 for a clip in its own file)
//! 0x10C u16       frames per second
//! 0x10E u16       controller count
//! 0x110 u32       the clip index entry's reserved word
//! 0x114 f32       the last frame
//! 0x118 f32 x 4   start rotation (x, y, z, w)
//! 0x128 f32 x 3   start position
//! ```
//!
//! How the layout was checked: every one of the 189 records whose database CRC is that of a
//! shipped `locomotion/stand.dba` equals, field for field, the entry of the same name in that
//! database's clip index (flags, frames per second, controller count, reserved word, last
//! frame, start rotation and position); the path CRC is the CRC-32 of the path; the records
//! of one database are together and in the database's order.

use crate::anim::ClipIndex;
use crate::container::Container;
use crate::crc::crc32;
use crate::names::chunk;

const MARK: &[u8; 4] = b"#ivo";
pub const KIND: u32 = 0x3702_75B7;
const VERSION: u32 = 0x902;
pub const RECORD: usize = 0x134;
const PATH: usize = 256;
/// The engine makes room for this many records beyond the image's count.
pub const ROOM: usize = 0x800;

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub flags: u32,
    pub path: String,
    pub database: u32,
    pub fps: u16,
    pub controllers: u16,
    pub reserved: u32,
    pub end: f32,
    pub start_rotation: [f32; 4],
    pub start_position: [f32; 3],
}

impl Record {
    pub fn to_bytes(&self) -> Result<[u8; RECORD], String> {
        let path = self.path.as_bytes();
        if path.len() >= PATH {
            return Err(format!("{}: a path of {} bytes does not fit {PATH}", self.path, path.len()));
        }
        let mut out = [0u8; RECORD];
        let mut w = 0;
        let mut put = |bytes: &[u8]| {
            out[w..w + bytes.len()].copy_from_slice(bytes);
            w += bytes.len();
        };
        put(&self.flags.to_le_bytes());
        let mut name = [0u8; PATH];
        name[..path.len()].copy_from_slice(path);
        put(&name);
        put(&crc32(path).to_le_bytes());
        put(&self.database.to_le_bytes());
        put(&self.fps.to_le_bytes());
        put(&self.controllers.to_le_bytes());
        put(&self.reserved.to_le_bytes());
        put(&self.end.to_le_bytes());
        for v in self.start_rotation.iter().chain(&self.start_position) {
            put(&v.to_le_bytes());
        }
        Ok(out)
    }

    pub fn parse(b: &[u8]) -> Record {
        let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let f32_at = |at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let name = &b[4..4 + PATH];
        let len = name.iter().position(|&c| c == 0).unwrap_or(PATH);
        Record {
            flags: u32_at(0),
            path: String::from_utf8_lossy(&name[..len]).into_owned(),
            database: u32_at(0x108),
            fps: u16::from_le_bytes([b[0x10C], b[0x10D]]),
            controllers: u16::from_le_bytes([b[0x10E], b[0x10F]]),
            reserved: u32_at(0x110),
            end: f32_at(0x114),
            start_rotation: [f32_at(0x118), f32_at(0x11C), f32_at(0x120), f32_at(0x124)],
            start_position: [f32_at(0x128), f32_at(0x12C), f32_at(0x130)],
        }
    }
}

/// Where the records of an image are: the count's place and the count.
fn layout(image: &[u8]) -> Result<(usize, usize), String> {
    let u32_at = |at: usize| image.get(at..at + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()));
    if image.get(..4) != Some(MARK) || u32_at(4) != Some(0x900) || u32_at(8) != Some(1) {
        return Err("not an animation header image: no #ivo mark, version 0x900 and one chunk".into());
    }
    let table = u32_at(12).ok_or("the image ends in its header")? as usize;
    if u32_at(table) != Some(KIND) || u32_at(table + 4) != Some(VERSION) {
        return Err(format!("the image's chunk is not kind 0x{KIND:08X} version 0x{VERSION:X}"));
    }
    let at = image.get(table + 8..table + 16).map(|s| u64::from_le_bytes(s.try_into().unwrap())).ok_or("the image ends in its chunk table")? as usize;
    let count = u32_at(at).ok_or("the image ends before its record count")? as usize;
    if at + 4 + count * RECORD > image.len() {
        return Err(format!("{count} records do not fit an image of {} bytes", image.len()));
    }
    Ok((at, count))
}

/// The image's records, in order.
pub fn records(image: &[u8]) -> Result<Vec<Record>, String> {
    let (at, count) = layout(image)?;
    Ok((0..count).map(|i| Record::parse(&image[at + 4 + i * RECORD..at + 4 + (i + 1) * RECORD])).collect())
}

/// One record for every clip of an animation database. `path` is where the database sits
/// under the data folder, such as `Animations/Characters/Some/stand.dba`.
pub fn database_records(database: &[u8], path: &str) -> Result<Vec<Record>, String> {
    let file = Container::parse(database).map_err(|e| format!("{path}: {e}"))?;
    let index = file.find(chunk::CLIP_INDEX).ok_or_else(|| format!("{path}: no clip index chunk"))?;
    let index = ClipIndex::parse(&index.data).map_err(|e| format!("{path}: {e}"))?;
    let id = crc32(path.replace('\\', "/").to_ascii_lowercase().as_bytes());
    Ok(index
        .clips
        .iter()
        .map(|c| Record {
            flags: c.flags,
            path: c.name.to_ascii_lowercase(),
            database: id,
            fps: c.fps,
            controllers: c.controllers,
            reserved: c.reserved,
            end: c.end_frame as f32,
            start_rotation: c.start_rotation,
            start_position: c.start_position,
        })
        .collect())
}

/// The record of a single-clip file (`.caf`): `path` is where it sits under the data folder,
/// which is the clip's own path, and its database CRC is 0, as shipped single-clip files
/// have it.
pub fn clip_record(file: &[u8], path: &str) -> Result<Record, String> {
    let container = Container::parse(file).map_err(|e| format!("{path}: {e}"))?;
    let facts = container.find(chunk::SINGLE_CLIP_INFO).ok_or_else(|| format!("{path}: no clip facts chunk"))?;
    let c = crate::anim::ClipEntry::from_facts(&facts.data, path).map_err(|e| format!("{path}: {e}"))?;
    Ok(Record {
        flags: c.flags,
        path: path.replace('\\', "/").to_ascii_lowercase(),
        database: 0,
        fps: c.fps,
        controllers: c.controllers,
        reserved: c.reserved,
        end: c.end_frame as f32,
        start_rotation: c.start_rotation,
        start_position: c.start_position,
    })
}

/// What `add` did.
#[derive(Debug, Default, PartialEq)]
pub struct Added {
    pub before: usize,
    pub added: usize,
    /// Paths already in the image, left as they were.
    pub already: Vec<String>,
}

/// A copy of `image` with `new` records added after its own, which stay unchanged and in
/// order, as do any bytes after them. A record whose path the image already has is left
/// out.
pub fn add(image: &[u8], new: &[Record]) -> Result<(Vec<u8>, Added), String> {
    let (at, count) = layout(image)?;
    let start = at + 4;
    let end = start + count * RECORD;
    let mut known: std::collections::HashSet<u32> =
        (0..count).map(|i| u32::from_le_bytes(image[start + i * RECORD + 0x104..start + i * RECORD + 0x108].try_into().unwrap())).collect();
    let mut added = Added { before: count, ..Added::default() };
    let mut body = Vec::new();
    for r in new {
        if !known.insert(crc32(r.path.as_bytes())) {
            added.already.push(r.path.clone());
            continue;
        }
        body.extend_from_slice(&r.to_bytes()?);
        added.added += 1;
    }
    if added.added > ROOM {
        return Err(format!("{} new records pass the {ROOM} the engine makes room for", added.added));
    }
    let mut out = Vec::with_capacity(image.len() + body.len());
    out.extend_from_slice(&image[..at]);
    out.extend_from_slice(&((count + added.added) as u32).to_le_bytes());
    out.extend_from_slice(&image[start..end]);
    out.extend_from_slice(&body);
    out.extend_from_slice(&image[end..]);
    Ok((out, added))
}

/// Read a written image back and hold it to what `add` promises: the original's bytes
/// unchanged apart from the count, and every wanted clip with a record that says what its
/// database's clip index says.
pub fn check(original: &[u8], written: &[u8], wanted: &[Record]) -> Result<(), String> {
    let (at, before) = layout(original)?;
    let (at2, after) = layout(written)?;
    let (start, end) = (at + 4, at + 4 + before * RECORD);
    let tail = &original[end..];
    if at2 != at
        || written[..at] != original[..at]
        || written[start..end] != original[start..end]
        || !written.ends_with(tail)
        || written.len() != original.len() + (after - before) * RECORD
    {
        return Err("check failed: the written image does not keep the original's bytes".into());
    }
    let by_path: std::collections::HashMap<u32, usize> =
        (0..after).map(|i| (u32::from_le_bytes(written[start + i * RECORD + 0x104..start + i * RECORD + 0x108].try_into().unwrap()), i)).collect();
    for r in wanted {
        let i = by_path.get(&crc32(r.path.as_bytes())).ok_or_else(|| format!("check failed: no record for {}", r.path))?;
        if *i >= before && written[start + i * RECORD..start + (i + 1) * RECORD] != r.to_bytes()?[..] {
            return Err(format!("check failed: the record for {} does not read back as written", r.path));
        }
    }
    Ok(())
}

/// Where the original image is inside a packed archive.
pub const ARCHIVE_PATH: &str = "Data/Animations/Animations.img";

fn databases(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            databases(&p, out)?;
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dba") || e.eq_ignore_ascii_case("caf")) {
            out.push(p);
        }
    }
    Ok(())
}

/// What `build` read and wrote, for the report.
#[derive(Debug, Default)]
pub struct Built {
    pub added: Added,
    /// Each database read: its path under the data folder and its clip count.
    pub databases: Vec<(String, usize)>,
}

/// Write to `out` the original image (an image file, or the one inside a packed archive)
/// with a record added for every clip of every animation database and every single-clip file
/// under each data folder (a path the image already has is left as it is).
pub fn build(original: &std::path::Path, out: &std::path::Path, data: &[std::path::PathBuf]) -> Result<Built, String> {
    let image = if original.extension().is_some_and(|e| e.eq_ignore_ascii_case("p4k")) {
        crate::archive::read(original, ARCHIVE_PATH)?
    } else {
        std::fs::read(original).map_err(|e| format!("{}: {e}", original.display()))?
    };
    let mut built = Built::default();
    let mut new = Vec::new();
    for folder in data {
        let mut found = Vec::new();
        databases(folder, &mut found)?;
        for file in found {
            let rel = file.strip_prefix(folder).unwrap_or(&file).to_string_lossy().replace('\\', "/");
            let rel = match rel.get(..5) {
                Some(head) if head.eq_ignore_ascii_case("data/") => rel[5..].to_string(),
                _ => rel,
            };
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let is_clip = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("caf"));
            let records = if is_clip { vec![clip_record(&bytes, &rel)?] } else { database_records(&bytes, &rel)? };
            built.databases.push((rel, records.len()));
            new.extend(records);
        }
    }
    let (bytes, added) = add(&image, &new)?;
    check(&image, &bytes, &new)?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(out, bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    built.added = added;
    Ok(built)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &str) -> Record {
        Record {
            flags: 2,
            path: path.into(),
            database: crc32(b"animations/x/stand.dba"),
            fps: 30,
            controllers: 146,
            reserved: 0,
            end: 98.0,
            start_rotation: [0.0, 0.0, 0.707_106_8, 0.707_106_8],
            start_position: [0.0, -0.4, 0.0],
        }
    }

    fn image(records: &[Record], tail: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MARK);
        for v in [0x900u32, 1, 16, KIND, VERSION] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&32u64.to_le_bytes());
        out.extend_from_slice(&(records.len() as u32).to_le_bytes());
        for r in records {
            out.extend_from_slice(&r.to_bytes().unwrap());
        }
        out.extend_from_slice(tail);
        out
    }

    #[test]
    fn record_layout() {
        let r = record("animations/x/stand/getupleft.caf");
        let b = r.to_bytes().unwrap();
        assert_eq!(&b[4..37], b"animations/x/stand/getupleft.caf\0");
        assert_eq!(u32::from_le_bytes(b[0x104..0x108].try_into().unwrap()), crc32(r.path.as_bytes()));
        assert_eq!(u16::from_le_bytes([b[0x10C], b[0x10D]]), 30);
        assert_eq!(f32::from_le_bytes(b[0x114..0x118].try_into().unwrap()), 98.0);
        assert_eq!(Record::parse(&b), r);
        assert!(record(&"a".repeat(256)).to_bytes().is_err());
    }

    #[test]
    fn adding_keeps_the_old_records_and_the_tail() {
        let tail = [0, 2, 0, 0, 0, 0x80, 0, 2, 0, 0, 0, 0x80];
        let old = image(&[record("animations/a.caf"), record("animations/b.caf")], &tail);
        let (new, added) = add(&old, &[record("animations/c.caf"), record("animations/a.caf")]).unwrap();
        assert_eq!(added, Added { before: 2, added: 1, already: vec!["animations/a.caf".into()] });
        assert_eq!(new.len(), old.len() + RECORD);
        assert_eq!(&new[..32], &old[..32]);
        assert_eq!(&new[36..36 + 2 * RECORD], &old[36..36 + 2 * RECORD]);
        assert!(new.ends_with(&tail));
        assert!(check(&old, &new, &[record("animations/c.caf"), record("animations/a.caf")]).is_ok());
        let mut broken = new.clone();
        broken[36 + 2 * RECORD + 0x10C] = 60;
        assert!(check(&old, &broken, &[record("animations/c.caf")]).is_err());
        assert!(check(&old, &new, &[record("animations/d.caf")]).is_err());
        let paths: Vec<String> = records(&new).unwrap().into_iter().map(|r| r.path).collect();
        assert_eq!(paths, ["animations/a.caf", "animations/b.caf", "animations/c.caf"]);
        assert!(add(&old[..40], &[]).is_err());
    }

    #[test]
    fn a_single_clip_file_gets_a_record_with_no_database() {
        let keys = vec![crate::anim::BoneKeys { bone: 7, rotations: vec![(0, [0.0, 0.0, 0.0, 1.0]), (12, [0.0, 0.0, 0.0, 1.0])], positions: Vec::new() }];
        let motion = crate::anim::Motion { name: "wave".into(), fps: 30.0, bones: keys };
        let file = crate::build::clip_file(&motion).unwrap();
        let r = clip_record(&file, "Animations\\Characters\\X\\Wave.caf").unwrap();
        assert_eq!((r.path.as_str(), r.database, r.end, r.fps, r.controllers), ("animations/characters/x/wave.caf", 0, 12.0, 30, 1));
    }
}
