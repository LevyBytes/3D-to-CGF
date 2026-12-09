//! Data packs: plain ZIP archives (`.pak`) of files laid out as the game's data is, which an
//! engine can mount beside its own large archive; and the checks and copies that make a
//! package safe to mount that way.
//!
//! A mounted pack can only add files: where the large archive already holds a name, its copy
//! is the one used. So every command that writes into a pack, or lays files out for one, can
//! be given that archive (`against`) and then refuses a name it already holds, instead of
//! writing a file that would be ignored. The large archive is only ever read.
//!
//! The packs written here store each file as it is (method 0), with a CRC-32 and no
//! encryption, in the ordinary 32-bit ZIP form.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::archive::{self, plain};
use crate::crc::crc32;

/// The data's path of a file in a folder laid out as the data is: its path below `root`,
/// with forward slashes.
fn data_name(root: &Path, file: &Path) -> Result<String, String> {
    let rel = file.strip_prefix(root).map_err(|_| format!("{} is not under {}", file.display(), root.display()))?;
    Ok(rel.to_string_lossy().replace('\\', "/"))
}

/// A data path with the system's own separator, for writing and for reports.
fn native(path: &str) -> PathBuf {
    path.split(['/', '\\']).filter(|p| !p.is_empty()).collect()
}

/// Every file under `root`, in name order.
fn files_under(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_dir() {
                todo.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The names a large archive (or a pack) holds, in the form they are compared in.
fn names_in(archive: &Path) -> Result<HashSet<String>, String> {
    let mut names = HashSet::new();
    archive::list(archive, &mut |n| {
        names.insert(plain(n));
        false
    })?;
    Ok(names)
}

/// Read a file of the game's data: from `source` when it is a data folder, otherwise from
/// the archive `source` (read only).
fn read_data(source: &Path, name: &str) -> Result<Vec<u8>, String> {
    if source.is_dir() {
        let path = source.join(name.trim_start_matches(['/', '\\']));
        fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
    } else {
        archive::read(source, name)
    }
}

/// Whether the data at `source` (an archive or a data folder) holds `name`.
fn data_has(source: &Path, name: &str) -> Result<bool, String> {
    if source.is_dir() {
        Ok(source.join(name.trim_start_matches(['/', '\\'])).exists())
    } else {
        match archive::find(source, name) {
            Ok(_) => Ok(true),
            Err(e) if e.ends_with("is not in the archive") => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// Write a pack holding `entries` (name, bytes) in the order given.
pub fn write_pack(out: &Path, entries: &[(String, Vec<u8>)]) -> Result<(), String> {
    if entries.len() >= 0xFFFF {
        return Err(format!("{} files are more than an ordinary ZIP holds; split them into packs", entries.len()));
    }
    let mut data = Vec::new();
    let mut directory = Vec::new();
    // 1980-01-01 00:00, the earliest ZIP date, so the same files make the same pack.
    let (time, date) = (0u16, 0x0021u16);
    for (name, bytes) in entries {
        let offset = u32::try_from(data.len()).map_err(|_| "the pack would pass 4 GiB; split it".to_string())?;
        let size = u32::try_from(bytes.len()).map_err(|_| format!("{name} is larger than 4 GiB"))?;
        let name_len = u16::try_from(name.len()).map_err(|_| format!("{name}: the name is too long"))?;
        let crc = crc32(bytes);
        data.extend_from_slice(b"PK\x03\x04");
        for v in [20u16, 0, 0, time, date] {
            data.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc, size, size] {
            data.extend_from_slice(&v.to_le_bytes());
        }
        data.extend_from_slice(&name_len.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(name.as_bytes());
        data.extend_from_slice(bytes);

        directory.extend_from_slice(b"PK\x01\x02");
        for v in [20u16, 20, 0, 0, time, date] {
            directory.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc, size, size] {
            directory.extend_from_slice(&v.to_le_bytes());
        }
        for v in [name_len, 0, 0, 0, 0] {
            directory.extend_from_slice(&v.to_le_bytes());
        }
        directory.extend_from_slice(&0u32.to_le_bytes());
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }
    let at = u32::try_from(data.len()).map_err(|_| "the pack would pass 4 GiB; split it".to_string())?;
    let count = entries.len() as u16;
    data.extend_from_slice(&directory);
    data.extend_from_slice(b"PK\x05\x06");
    for v in [0u16, 0, count, count] {
        data.extend_from_slice(&v.to_le_bytes());
    }
    data.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    data.extend_from_slice(&at.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    // Written beside the target and then moved over it, so a failure leaves the old pack.
    let temporary = out.with_extension("pak.partial");
    fs::write(&temporary, &data).map_err(|e| format!("{}: {e}", temporary.display()))?;
    fs::rename(&temporary, out).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(())
}

/// Read every entry of a pack back, checking each against its CRC-32.
fn read_pack(pack: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for entry in archive::list(pack, &mut |_| true)? {
        let bytes = archive::read_entry(pack, &entry)?;
        out.push((entry.name, bytes));
    }
    Ok(out)
}

/// Check a written pack: every entry reads back to the bytes it was given.
fn check_pack(pack: &Path, entries: &[(String, Vec<u8>)]) -> Result<(), String> {
    let back = read_pack(pack)?;
    if back.len() != entries.len() {
        return Err(format!("check failed: {} holds {} entries, {} were written", pack.display(), back.len(), entries.len()));
    }
    for ((name, bytes), (back_name, back_bytes)) in entries.iter().zip(&back) {
        if name != back_name || bytes != back_bytes {
            return Err(format!("check failed: {name} does not read back as written"));
        }
    }
    Ok(())
}

/// The names of `names` that `against` already holds, with whether its copy is the same.
fn clashes(against: &Path, names: &[(String, Vec<u8>)]) -> Result<Vec<(String, bool)>, String> {
    let held = names_in(against)?;
    let mut out = Vec::new();
    for (name, bytes) in names {
        if held.contains(&plain(name)) {
            let same = archive::read(against, name).map(|theirs| &theirs == bytes).unwrap_or(false);
            out.push((name.clone(), same));
        }
    }
    Ok(out)
}

fn clash_text(found: &[(String, bool)], against: &Path) -> String {
    let mut text = format!("{} of these names {} already holds; its copy is the one a mounted pack leaves in use:\n", found.len(), against.display());
    for (name, same) in found {
        text.push_str(&format!("  {name}{}\n", if *same { " (the same bytes)" } else { " (different bytes: ours would be ignored)" }));
    }
    text
}

/// `collisions`: which files of a data folder the archive already holds by name.
pub fn collisions(folder: &Path, against: &Path) -> Result<String, String> {
    let files = files_under(folder)?;
    let mut entries = Vec::new();
    for file in &files {
        entries.push((data_name(folder, file)?, fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?));
    }
    let found = clashes(against, &entries)?;
    if found.is_empty() {
        return Ok(format!("none of the {} files under {} is in {}; all of them would be used from a mounted pack\n", files.len(), folder.display(), against.display()));
    }
    Ok(format!("{} files under {}\n{}", files.len(), folder.display(), clash_text(&found, against)))
}

/// `pak_build`: a pack of every file under a data folder, named by their paths below it,
/// with `prefix` before each name. With `against`, a name that archive holds is refused, or
/// with `skip_held` left out of the pack and listed.
pub fn build(folder: &Path, out: &Path, prefix: Option<&str>, against: Option<&Path>, skip_held: bool) -> Result<String, String> {
    let prefix = prefix.map(|p| format!("{}/", p.trim_matches(['/', '\\']).replace('\\', "/"))).filter(|p| p != "/").unwrap_or_default();
    let mut entries = Vec::new();
    let mut bytes = 0u64;
    for file in files_under(folder)? {
        if file == out {
            continue;
        }
        let data = fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        bytes += data.len() as u64;
        entries.push((format!("{prefix}{}", data_name(folder, &file)?), data));
    }
    if entries.is_empty() {
        return Err(format!("{} holds no files", folder.display()));
    }
    let mut skipped = String::new();
    if let Some(against) = against {
        let found = clashes(against, &entries)?;
        if !found.is_empty() {
            if !skip_held {
                return Err(format!("nothing written. {}Give those files names of their own (own_skeleton does this for a skeleton), or leave them out with skip_held.", clash_text(&found, against)));
            }
            let held: HashSet<String> = found.iter().map(|(n, _)| plain(n)).collect();
            entries.retain(|(n, _)| !held.contains(&plain(n)));
            bytes = entries.iter().map(|(_, d)| d.len() as u64).sum();
            skipped = format!("left out: {}", clash_text(&found, against));
            if entries.is_empty() {
                return Err(format!("nothing written: every file is held by the archive. {skipped}"));
            }
        }
    }
    write_pack(out, &entries)?;
    check_pack(out, &entries)?;
    let size = fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    let mut text = format!("wrote {}: {} files, {bytes} bytes of data, {size} bytes in all; every entry read back as written\n", out.display(), entries.len());
    text.push_str(&skipped);
    if against.is_some() {
        text.push_str("none of its names is in the archive it was checked against\n");
    } else {
        text.push_str("not checked against the game's archive: give against to refuse names it already holds\n");
    }
    Ok(text)
}

/// `pak_add`: put a file into a pack under `name`, replacing an entry of that name.
pub fn add(pack: &Path, file: &Path, name: &str, against: Option<&Path>) -> Result<String, String> {
    let name = name.trim_start_matches(['/', '\\']).replace('\\', "/");
    if name.is_empty() {
        return Err("the name in the pack is empty".into());
    }
    let data = fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    if let Some(against) = against {
        let found = clashes(against, &[(name.clone(), data.clone())])?;
        if !found.is_empty() {
            return Err(format!("nothing written. {}", clash_text(&found, against)));
        }
    }
    let mut entries = if pack.exists() { read_pack(pack)? } else { Vec::new() };
    let replaced = match entries.iter().position(|(n, _)| plain(n) == plain(&name)) {
        Some(i) => {
            entries[i] = (name.clone(), data);
            true
        }
        None => {
            entries.push((name.clone(), data));
            false
        }
    };
    write_pack(pack, &entries)?;
    check_pack(pack, &entries)?;
    Ok(format!("{} {name} in {}; it holds {} files\n", if replaced { "replaced" } else { "added" }, pack.display(), entries.len()))
}

/// `pak_remove`: take an entry, or every entry under a folder name ending in '/', out of a pack.
pub fn remove(pack: &Path, name: &str) -> Result<String, String> {
    let want = plain(name);
    let folder = want.ends_with('/');
    let entries = read_pack(pack)?;
    let before = entries.len();
    let kept: Vec<_> = entries.into_iter().filter(|(n, _)| if folder { !plain(n).starts_with(&want) } else { plain(n) != want }).collect();
    if kept.len() == before {
        return Err(format!("{name} is not in {}", pack.display()));
    }
    write_pack(pack, &kept)?;
    check_pack(pack, &kept)?;
    Ok(format!("removed {} entries from {}; it holds {} files\n", before - kept.len(), pack.display(), kept.len()))
}

/// `archive_list`: the entries of an archive or pack whose names contain `filter` (case
/// ignored), with their sizes; at most `limit` lines.
pub fn list(archive_path: &Path, filter: Option<&str>, limit: usize) -> Result<String, String> {
    let want = filter.map(plain);
    let entries = archive::list(archive_path, &mut |n| want.as_ref().is_none_or(|w| plain(n).contains(w.as_str())))?;
    let mut text = String::new();
    for e in entries.iter().take(limit) {
        text.push_str(&format!("{:>12}  {}{}\n", e.size, e.name, if e.encrypted { "  (encrypted)" } else { "" }));
    }
    if entries.len() > limit {
        text.push_str(&format!("... and {} more; narrow the filter to see them\n", entries.len() - limit));
    }
    text.push_str(&format!("{} entries{}\n", entries.len(), want.map(|w| format!(" whose names contain {w:?}")).unwrap_or_default()));
    Ok(text)
}

/// `archive_extract`: write one entry, or every entry under a folder name ending in '/', out
/// of an archive or pack. One entry goes to `out` as a file; a folder's entries go under `out`
/// by their paths below that folder.
pub fn extract(archive_path: &Path, name: &str, out: &Path) -> Result<String, String> {
    let want = plain(name);
    if !want.ends_with('/') {
        let data = archive::read(archive_path, name)?;
        if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::write(out, &data).map_err(|e| format!("{}: {e}", out.display()))?;
        return Ok(format!("wrote {}: {} bytes\n", out.display(), data.len()));
    }
    let entries = archive::list(archive_path, &mut |n| plain(n).starts_with(&want))?;
    if entries.is_empty() {
        return Err(format!("nothing in {} is under {name}", archive_path.display()));
    }
    let mut bytes = 0;
    for e in &entries {
        let rel = &plain(&e.name)[want.len()..];
        if rel.is_empty() || rel.ends_with('/') {
            continue;
        }
        // The entry's own spelling of the part below the folder.
        let spelled = &e.name.replace('\\', "/")[e.name.len() - rel.len()..];
        let target = out.join(spelled);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let data = archive::read_entry(archive_path, e)?;
        bytes += data.len();
        fs::write(&target, &data).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    Ok(format!("wrote {} files, {bytes} bytes, under {}\n", entries.len(), out.display()))
}

/// The folder part of a data path, with its trailing '/', and the file's stem.
fn split(path: &str) -> (String, String) {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches('/');
    let (folder, file) = path.rsplit_once('/').map(|(f, n)| (format!("{f}/"), n)).unwrap_or((String::new(), path));
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    (folder, stem.to_string())
}

/// Swap the skeleton's file name in every attribute of a character definition that names the
/// skeleton, keeping each value's own spelling of the folder. Returns how many were swapped.
fn swap_skeleton(e: &mut crate::xmlb::Element, skeleton: &str, new_file: &str) -> usize {
    let mut swapped = 0;
    for (_, value) in &mut e.attributes {
        if plain(value) == plain(skeleton) {
            let cut = value.rfind(['/', '\\']).map_or(0, |i| i + 1);
            *value = format!("{}{new_file}", &value[..cut]);
            swapped += 1;
        }
    }
    for child in &mut e.children {
        swapped += swap_skeleton(child, skeleton, new_file);
    }
    swapped
}

/// What `own_skeleton` is told.
pub struct OwnSkeleton<'a> {
    /// The game's data: its large archive (read only) or a data folder.
    pub source: &'a Path,
    /// The stock skeleton's data path, such as `Objects/Characters/x/x_skeleton.chr`.
    pub skeleton: &'a str,
    /// The new skeleton's file name, without `.chr`.
    pub name: &'a str,
    /// The data folder to write into, laid out as the game's data is.
    pub out: &'a Path,
    /// The parameters file to use; without one the stock skeleton's own is copied.
    pub params: Option<&'a Path>,
    /// A stock character definition (`.cdf`) on the stock skeleton, to copy onto the new one.
    pub character: Option<&'a str>,
    /// The copied definition's file name, without `.cdf`.
    pub character_name: Option<&'a str>,
}

/// `own_skeleton`: give a stock character a skeleton of its own name, so files that change
/// its skeleton's parameters can be added beside the game's data instead of replacing them.
/// Writes `<name>.chr` (the stock skeleton's bytes), `<name>.chrparams` (the given parameters,
/// or the stock ones) beside it, and, with `character`, a copy of that definition whose
/// skeleton is the new one. Refuses any name the game's data already holds.
pub fn own_skeleton(o: &OwnSkeleton) -> Result<String, String> {
    let name = o.name.trim().trim_end_matches(".chr").trim_end_matches(".CHR");
    if name.is_empty() || name.contains(['/', '\\', '.']) {
        return Err("name is the new skeleton's file name alone, such as bvw_skeleton_mx".into());
    }
    let (folder, stock_stem) = split(o.skeleton);
    if !o.skeleton.to_ascii_lowercase().ends_with(".chr") {
        return Err(format!("{} is not a skeleton (.chr)", o.skeleton));
    }
    if name.eq_ignore_ascii_case(&stock_stem) {
        return Err("the new name is the stock skeleton's own".into());
    }
    let skeleton_bytes = read_data(o.source, o.skeleton)?;
    if !skeleton_bytes.starts_with(b"#ivo") && !skeleton_bytes.starts_with(b"CryTek") {
        return Err(format!("{} is not a skeleton file this program knows (no #ivo mark)", o.skeleton));
    }
    let params = match o.params {
        Some(p) => fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?,
        None => read_data(o.source, &format!("{folder}{stock_stem}.chrparams"))?,
    };
    if crate::xmlb::is_xmlb(&params) {
        crate::xmlb::parse(&params).map_err(|e| format!("the parameters file: {e}"))?;
    }
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files.insert(format!("{folder}{name}.chr"), skeleton_bytes);
    files.insert(format!("{folder}{name}.chrparams"), params);

    let mut swapped = 0;
    if let Some(character) = o.character {
        let (cdf_folder, cdf_stem) = split(character);
        let suffix = name.strip_prefix(&format!("{stock_stem}_")).unwrap_or(name);
        let cdf_name = o.character_name.map(|n| n.trim().trim_end_matches(".cdf").to_string()).unwrap_or(format!("{cdf_stem}_{suffix}"));
        if cdf_name.is_empty() || cdf_name.contains(['/', '\\']) || cdf_name.eq_ignore_ascii_case(&cdf_stem) {
            return Err("character_name is the new definition's file name alone, other than the stock one's".into());
        }
        let data = read_data(o.source, character)?;
        let new_file = format!("{name}.chr");
        let written = if crate::xmlb::is_xmlb(&data) {
            let mut tree = crate::xmlb::parse(&data).map_err(|e| format!("{character}: {e}"))?;
            swapped = swap_skeleton(&mut tree, o.skeleton, &new_file);
            crate::xmlb::write(&tree)
        } else {
            // A definition kept as text: the skeleton's path is swapped where it is written,
            // with either slash and any case.
            let text = String::from_utf8(data).map_err(|_| format!("{character} is neither binary XML nor text"))?;
            let lower = text.to_ascii_lowercase();
            let mut out = String::new();
            let mut at = 0;
            let wanted: Vec<String> = [plain(o.skeleton), plain(o.skeleton).replace('/', "\\")].into();
            while at < text.len() {
                let hit = wanted.iter().filter_map(|w| lower[at..].find(w.as_str()).map(|i| (at + i, w.len()))).min();
                let Some((start, len)) = hit else { break };
                let cut = text[start..start + len].rfind(['/', '\\']).map_or(0, |i| i + 1);
                out.push_str(&text[at..start + cut]);
                out.push_str(&new_file);
                at = start + len;
                swapped += 1;
            }
            out.push_str(&text[at..]);
            out.into_bytes()
        };
        if swapped == 0 {
            return Err(format!("{character} does not name {}; nothing written", o.skeleton));
        }
        files.insert(format!("{cdf_folder}{cdf_name}.cdf"), written);
    }

    let mut held = Vec::new();
    for path in files.keys() {
        if data_has(o.source, path)? {
            held.push(path.clone());
        }
    }
    if !held.is_empty() {
        return Err(format!("nothing written: the game's data already holds {}; choose another name", held.join(", ")));
    }
    let mut text = String::new();
    for (path, bytes) in &files {
        let target = o.out.join(native(path));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::write(&target, bytes).map_err(|e| format!("{}: {e}", target.display()))?;
        text.push_str(&format!("wrote {} ({} bytes)\n", target.display(), bytes.len()));
    }
    text.push_str(&format!("the skeleton is the stock {} byte for byte under the name {name}.chr; the parameters file beside it has the same name\n", o.skeleton));
    if o.character.is_some() {
        text.push_str(&format!("the character definition names the new skeleton in {swapped} place{}; everything else in it is as it was\n", if swapped == 1 { "" } else { "s" }));
    }
    text.push_str("none of these names is in the game's data, so a mounted pack adds them and changes nothing that is there\n");
    Ok(text)
}

/// What `character_definition` is told.
pub struct CharacterDefinition<'a> {
    /// The data folder to write into, laid out as the game's data is.
    pub out: &'a Path,
    /// The definition's path in the data, such as `Objects/Characters/x/x_mx.cdf`.
    pub path: &'a str,
    /// The skeleton's path in the data.
    pub skeleton: &'a str,
    /// The skinned meshes' paths in the data, each optionally `mesh=material`.
    pub skins: &'a [String],
    /// The game's data (its large archive, read only, or a data folder), to check that every
    /// file named exists there or under `out`, and that the definition's own name is new.
    pub source: Option<&'a Path>,
}

/// `character_definition`: write a character definition (`.cdf`) from scratch: a skeleton
/// and the skinned meshes attached to it, each with its material: the one given after '=',
/// or the `.mtl` of the mesh's name beside it when the data holds one.
pub fn character_definition(c: &CharacterDefinition) -> Result<String, String> {
    use crate::xmlb::Element;
    let normal = |p: &str| p.trim().trim_start_matches(['/', '\\']).replace('\\', "/");
    let path = normal(c.path);
    if !path.to_ascii_lowercase().ends_with(".cdf") {
        return Err(format!("{path}: a character definition's name ends in .cdf"));
    }
    let skeleton = normal(c.skeleton);
    if c.skins.is_empty() {
        return Err("give at least one skinned mesh".into());
    }
    // A file named in the definition exists in the game's data or among our own files.
    let exists = |name: &str| -> Result<bool, String> {
        if c.out.join(name).is_file() {
            return Ok(true);
        }
        match c.source {
            Some(source) => data_has(source, name),
            None => Ok(true),
        }
    };
    let mut missing = Vec::new();
    if !exists(&skeleton)? {
        missing.push(skeleton.clone());
    }
    let mut attachments = Vec::new();
    for entry in c.skins {
        let (skin, material) = match entry.split_once('=') {
            Some((s, m)) => (normal(s), Some(normal(m))),
            None => (normal(entry), None),
        };
        if skin.is_empty() {
            continue;
        }
        if !exists(&skin)? {
            missing.push(skin.clone());
        }
        let (folder, stem) = split(&skin);
        let material = match material {
            Some(m) => {
                if !exists(&m)? {
                    missing.push(m.clone());
                }
                Some(m)
            }
            None if c.source.is_some() && exists(&format!("{folder}{stem}.mtl"))? => Some(format!("{folder}{stem}.mtl")),
            None => None,
        };
        let mut attributes = vec![("Type".to_string(), "CA_SKIN".to_string()), ("AName".to_string(), stem.clone()), ("Binding".to_string(), skin.clone())];
        if let Some(m) = &material {
            attributes.push(("Material".to_string(), m.clone()));
        }
        attributes.push(("Flags".to_string(), "0".to_string()));
        attributes.push(("VisFlags".to_string(), "15".to_string()));
        attachments.push(Element { tag: "Attachment".to_string(), attributes, ..Default::default() });
    }
    if !missing.is_empty() {
        return Err(format!("nothing written: neither the game's data nor {} holds {}", c.out.display(), missing.join(", ")));
    }
    if let Some(source) = c.source {
        if data_has(source, &path)? {
            return Err(format!("nothing written: the game's data already holds {path}; a mounted pack would leave that one in use"));
        }
    }
    let count = attachments.len();
    let tree = Element {
        tag: "CharacterDefinition".to_string(),
        children: vec![
            Element { tag: "Model".to_string(), attributes: vec![("File".to_string(), skeleton.clone())], ..Default::default() },
            Element { tag: "AttachmentList".to_string(), children: attachments, ..Default::default() },
        ],
        ..Default::default()
    };
    let target = c.out.join(native(&path));
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let bytes = crate::xmlb::write(&tree);
    fs::write(&target, &bytes).map_err(|e| format!("{}: {e}", target.display()))?;
    let mut text = format!("wrote {} ({} bytes): skeleton {skeleton}, {count} skinned mesh{}\n", target.display(), bytes.len(), if count == 1 { "" } else { "es" });
    if c.source.is_none() {
        text.push_str("not checked against the game's data: give source to check that every file named exists\n");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("3dtocgf-pack-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_pack_reads_back_and_can_be_edited() {
        let dir = temp("edit");
        let data = dir.join("data");
        fs::create_dir_all(data.join("Objects/a")).unwrap();
        fs::write(data.join("Objects/a/one.txt"), b"one").unwrap();
        fs::write(data.join("Objects/a/two.txt"), b"second file").unwrap();
        let pak = dir.join("ours.pak");
        let report = build(&data, &pak, Some("Data"), None, false).unwrap();
        assert!(report.contains("2 files"), "{report}");
        assert_eq!(archive::read(&pak, "Data/Objects/a/two.txt").unwrap(), b"second file");
        // The names are found with or without the Data/ folder, as in the large archive.
        assert_eq!(archive::read(&pak, "objects/A/one.txt").unwrap(), b"one");

        fs::write(dir.join("three.txt"), b"3").unwrap();
        add(&pak, &dir.join("three.txt"), "Data/Objects/b/three.txt", None).unwrap();
        add(&pak, &dir.join("three.txt"), "Data/Objects/a/one.txt", None).unwrap();
        assert_eq!(archive::read(&pak, "Data/Objects/a/one.txt").unwrap(), b"3");
        assert!(list(&pak, None, 100).unwrap().contains("3 entries"));

        remove(&pak, "Data/Objects/a/").unwrap();
        let left = list(&pak, None, 100).unwrap();
        assert!(left.contains("1 entries") && left.contains("three.txt"), "{left}");
        assert!(remove(&pak, "Data/Objects/nothing.txt").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_the_game_holds_are_refused() {
        let dir = temp("clash");
        let game = dir.join("game");
        fs::create_dir_all(game.join("Objects/a")).unwrap();
        fs::write(game.join("Objects/a/stock.txt"), b"stock").unwrap();
        let game_pak = dir.join("game.pak");
        build(&game, &game_pak, Some("Data"), None, false).unwrap();

        let ours = dir.join("ours");
        fs::create_dir_all(ours.join("Objects/a")).unwrap();
        fs::write(ours.join("Objects/a/stock.txt"), b"changed").unwrap();
        fs::write(ours.join("Objects/a/new.txt"), b"new").unwrap();
        let found = collisions(&ours, &game_pak).unwrap();
        assert!(found.contains("Objects/a/stock.txt (different bytes"), "{found}");
        assert!(!found.contains("new.txt"), "{found}");
        let refused = build(&ours, &dir.join("ours.pak"), None, Some(&game_pak), false).unwrap_err();
        assert!(refused.starts_with("nothing written"), "{refused}");
        assert!(!dir.join("ours.pak").exists());
        // With skip_held the held name is left out and listed; the new one is packed.
        let skipped = build(&ours, &dir.join("ours.pak"), None, Some(&game_pak), true).unwrap();
        assert!(skipped.contains("1 files") && skipped.contains("left out"), "{skipped}");
        assert_eq!(archive::read(&dir.join("ours.pak"), "Objects/a/new.txt").unwrap(), b"new");
        assert!(archive::read(&dir.join("ours.pak"), "Objects/a/stock.txt").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stock_character_gets_a_skeleton_of_its_own() {
        let dir = temp("own");
        let game = dir.join("game");
        let folder = game.join("Objects/Characters/x");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("x_skeleton.chr"), b"#ivo skeleton bytes").unwrap();
        let params = crate::xmlb::Element { tag: "Params".into(), ..Default::default() };
        fs::write(folder.join("x_skeleton.chrparams"), crate::xmlb::write(&params)).unwrap();
        let cdf = crate::xmlb::Element {
            tag: "CharacterDefinition".into(),
            children: vec![
                crate::xmlb::Element { tag: "Model".into(), attributes: vec![("File".into(), "Objects/Characters/X/x_skeleton.chr".into())], ..Default::default() },
                crate::xmlb::Element { tag: "Attachment".into(), attributes: vec![("Binding".into(), "Objects/Characters/x/body.skin".into())], ..Default::default() },
            ],
            ..Default::default()
        };
        fs::write(folder.join("x.cdf"), crate::xmlb::write(&cdf)).unwrap();
        let ours_params = dir.join("ours.chrparams");
        fs::write(&ours_params, b"our parameters").unwrap();
        let out = dir.join("out");

        let report = own_skeleton(&OwnSkeleton {
            source: &game,
            skeleton: "Objects/Characters/x/x_skeleton.chr",
            name: "x_skeleton_mx",
            out: &out,
            params: Some(&ours_params),
            character: Some("Objects/Characters/x/x.cdf"),
            character_name: None,
        })
        .unwrap();
        assert!(report.contains("in 1 place"), "{report}");
        let written = out.join("Objects/Characters/x");
        assert_eq!(fs::read(written.join("x_skeleton_mx.chr")).unwrap(), b"#ivo skeleton bytes");
        assert_eq!(fs::read(written.join("x_skeleton_mx.chrparams")).unwrap(), b"our parameters");
        let copy = crate::xmlb::parse(&fs::read(written.join("x_mx.cdf")).unwrap()).unwrap();
        assert_eq!(copy.children[0].attribute("File"), Some("Objects/Characters/X/x_skeleton_mx.chr"));
        assert_eq!(copy.children[1].attribute("Binding"), Some("Objects/Characters/x/body.skin"));

        // A name the game already holds is refused, and nothing is written.
        fs::write(folder.join("x_skeleton_taken.chr"), b"#ivo").unwrap();
        let refused = own_skeleton(&OwnSkeleton { source: &game, skeleton: "Objects/Characters/x/x_skeleton.chr", name: "x_skeleton_taken", out: &dir.join("out2"), params: None, character: None, character_name: None }).unwrap_err();
        assert!(refused.contains("already holds"), "{refused}");
        assert!(!dir.join("out2").exists());

        // A definition from scratch on the new skeleton, the stock meshes on it; the mesh's
        // material beside it is found, and a file the data lacks is refused.
        fs::write(folder.join("body.skin"), b"#ivo").unwrap();
        fs::write(folder.join("body.mtl"), b"m").unwrap();
        let report = character_definition(&CharacterDefinition {
            out: &out,
            path: "Objects/Characters/x/x_built.cdf",
            skeleton: "Objects/Characters/x/x_skeleton_mx.chr",
            skins: &["Objects/Characters/x/body.skin".to_string()],
            source: Some(&game),
        })
        .unwrap();
        assert!(report.contains("1 skinned mesh"), "{report}");
        let built = crate::xmlb::parse(&fs::read(written.join("x_built.cdf")).unwrap()).unwrap();
        assert_eq!(built.child("Model").unwrap().attribute("File"), Some("Objects/Characters/x/x_skeleton_mx.chr"));
        let attachment = &built.child("AttachmentList").unwrap().children[0];
        assert_eq!(attachment.attribute("Binding"), Some("Objects/Characters/x/body.skin"));
        assert_eq!(attachment.attribute("Material"), Some("Objects/Characters/x/body.mtl"));
        let refused = character_definition(&CharacterDefinition {
            out: &out,
            path: "Objects/Characters/x/x_other.cdf",
            skeleton: "Objects/Characters/x/x_skeleton_mx.chr",
            skins: &["Objects/Characters/x/arms.skin".to_string()],
            source: Some(&game),
        })
        .unwrap_err();
        assert!(refused.contains("arms.skin"), "{refused}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
