//! Reading one file out of a large packed archive (`.p4k`): a ZIP64 archive whose entries are
//! stored as they are (method 0) or Zstandard compressed (method 100), some of them encrypted
//! with AES-128 in CBC mode. The archive is only read; nothing is written to it.
//!
//! The central directory is found from the ZIP64 end records at the end of the file. Each
//! entry's sizes and data offset are in its ZIP64 extra field (id 1) when the 32-bit fields
//! hold 0xFFFFFFFF. The fields after it, their order, the encryption flag (field 0x5002), and
//! the second local header mark `PK\x03\x14` follow the StarBreaker project's archive reader
//! (MIT licence, Diogo Trindade); this module is written from that description with the
//! standard library only. Entries that this reader cannot turn back into their bytes (another
//! method, or bytes that do not decompress to the stated size) are refused, never guessed.
//!
//! The key of the encrypted entries is not in this program. It is read from the user's copy
//! of StarBreaker's source, or from a file holding it, that the user names (`--key-from`,
//! `key_from`); a value found there is used only when its SHA-256 is the one below.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const END: &[u8; 4] = b"PK\x05\x06";
const END64_LOCATOR: &[u8; 4] = b"PK\x06\x07";
const END64: &[u8; 4] = b"PK\x06\x06";
const ENTRY: &[u8; 4] = b"PK\x01\x02";
const LOCAL: &[u8; 4] = b"PK\x03\x04";
/// The other local header mark the large archives use.
const LOCAL_OTHER: &[u8; 4] = b"PK\x03\x14";
/// The SHA-256 of the AES-128 key the encrypted entries are made with.
const KEY_SHA256: [u8; 32] = [
    0x8E, 0x07, 0x97, 0x18, 0x30, 0x31, 0x4D, 0xA3, 0x2A, 0x39, 0x16, 0x1F, 0xF1, 0x04, 0x0E, 0xF4, 0xA8, 0xDE, 0x22, 0x03, 0x22, 0x85, 0xAE, 0x7A, 0xC6, 0x7F, 0x26, 0xBF, 0x0C, 0x06, 0xF7, 0x5B,
];
/// Where StarBreaker's source keeps the key, below its top folder.
const STARBREAKER_KEY_FILE: &str = "crates/starbreaker-p4k/src/crypto.rs";
/// How to give the key, ending every message about it.
pub const KEY_HELP: &str = "Give the folder of StarBreaker's source (https://github.com/diogotr7/StarBreaker, cloned or downloaded and unpacked), or a file that holds the key, with --key-from <path> on the command line, or in the key_from field of the MCP tools and the window's forms (File… or Folder…).";
/// The key once found, for the rest of the run.
static KEY: Mutex<Option<[u8; 16]>> = Mutex::new(None);
/// A folder search reads at most this many files, each at most this large.
const SEARCH_FILES: usize = 50_000;
const SEARCH_FILE_SIZE: u64 = 4 << 20;

/// Find the key in `path` (StarBreaker's source folder, a folder holding it, or a file) and
/// use it for every encrypted entry read in the rest of the run. Says where it was found.
pub fn use_key_from(path: &Path) -> Result<PathBuf, String> {
    let (key, file) = find_key(path, &KEY_SHA256)?;
    *KEY.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
    Ok(file)
}

/// Every 16-byte value written in `text`: sixteen `0x` bytes in a row (as an array in Rust or
/// C# source writes them), or a run of exactly 32 hex digits.
fn key_candidates(text: &str) -> Vec<[u8; 16]> {
    let b = text.as_bytes();
    let hex = |c: u8| c.is_ascii_hexdigit();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = Vec::new();
    // Sixteen 0x bytes, separated only by spaces, commas and line breaks.
    let mut run: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts_word = i == 0 || !word(b[i - 1]);
        if starts_word && b[i] == b'0' && b.get(i + 1).is_some_and(|c| *c == b'x' || *c == b'X') {
            let digits = b[i + 2..].iter().take_while(|c| hex(**c)).count();
            let after = i + 2 + digits;
            if (1..=2).contains(&digits) && !b.get(after).is_some_and(|c| word(*c)) {
                run.push(u8::from_str_radix(&text[i + 2..after], 16).unwrap());
                if run.len() >= 16 {
                    out.push(run[run.len() - 16..].try_into().unwrap());
                }
                i = after;
                continue;
            }
        }
        if !(b[i].is_ascii_whitespace() || b[i] == b',') {
            run.clear();
        }
        i += 1;
    }
    // A run of exactly 32 hex digits.
    let mut i = 0;
    while i < b.len() {
        if hex(b[i]) && (i == 0 || !word(b[i - 1])) {
            let digits = b[i..].iter().take_while(|c| hex(**c)).count();
            if digits == 32 && !b.get(i + 32).is_some_and(|c| word(*c)) {
                let mut key = [0u8; 16];
                for (k, slot) in key.iter_mut().enumerate() {
                    *slot = u8::from_str_radix(&text[i + 2 * k..i + 2 * k + 2], 16).unwrap();
                }
                out.push(key);
            }
            i += digits.max(1);
        } else {
            i += 1;
        }
    }
    out
}

/// The text files a folder search reads, StarBreaker's key file first; build output and
/// version control folders are left out.
fn search_files(folder: &Path, out: &mut Vec<PathBuf>) {
    let mut todo = vec![folder.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if out.len() >= SEARCH_FILES {
                return;
            }
            let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if path.is_dir() {
                if !matches!(name.as_str(), ".git" | "target" | "node_modules" | "bin" | "obj" | ".vs" | "dist") {
                    todo.push(path);
                }
            } else if [".rs", ".cs", ".txt", ".key", ".hex"].iter().any(|e| name.ends_with(e)) {
                out.push(path);
            }
        }
    }
}

/// Find the key whose SHA-256 is `want` in `path`, and the file it was in.
fn find_key(path: &Path, want: &[u8; 32]) -> Result<([u8; 16], PathBuf), String> {
    let shown = path.display();
    let meta = std::fs::metadata(path).map_err(|e| format!("The archive key could not be read from {shown}: {e}. {KEY_HELP}"))?;
    let mut files = Vec::new();
    if meta.is_dir() {
        let known = path.join(STARBREAKER_KEY_FILE);
        if known.is_file() {
            files.push(known);
        }
        search_files(path, &mut files);
    } else {
        files.push(path.to_path_buf());
    }
    let (mut read, mut found, mut first) = (0usize, 0usize, None);
    let mut unreadable = Vec::new();
    for file in &files {
        let size = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        if size > SEARCH_FILE_SIZE {
            if !meta.is_dir() {
                return Err(format!("{shown} is {size} bytes, too large to be a file holding a key. {KEY_HELP}"));
            }
            continue;
        }
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) => {
                unreadable.push(format!("{}: {e}", file.display()));
                continue;
            }
        };
        read += 1;
        let mut candidates = key_candidates(&String::from_utf8_lossy(&bytes));
        // A file of the key's 16 bytes themselves.
        if !meta.is_dir() && bytes.len() == 16 {
            candidates.push(bytes[..].try_into().unwrap());
        }
        for key in candidates {
            if crate::sha256::digest(&key) == *want {
                return Ok((key, file.clone()));
            }
            found += 1;
            first.get_or_insert_with(|| file.clone());
        }
    }
    let skipped = if unreadable.is_empty() { String::new() } else { format!(" {} files could not be read ({}).", unreadable.len(), unreadable.join("; ")) };
    if found > 0 {
        let first = first.map(|f| f.display().to_string()).unwrap_or_default();
        return Err(format!(
            "{shown} holds {found} 16-byte values (the first in {first}), but none is the key the archives use: its SHA-256 is not the one this program checks for. If StarBreaker's key has changed because the archives have, this program needs a new version that knows it.{skipped} {KEY_HELP}"
        ));
    }
    let looked = if meta.is_dir() {
        format!("{STARBREAKER_KEY_FILE} is not there, and none of the {read} source and text files under it holds 16 bytes written as 0x values or as 32 hex digits")
    } else {
        "it holds no 16 bytes written as 0x values or as 32 hex digits, and is not the key's 16 bytes themselves".to_string()
    };
    Err(format!("No archive key was found in {shown}: {looked}.{skipped} {KEY_HELP}"))
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The form names are compared in: lower case, forward slashes, no leading `data/`.
pub fn plain(name: &str) -> String {
    let n = name.replace('\\', "/").to_ascii_lowercase();
    n.trim_start_matches('/').strip_prefix("data/").map(str::to_string).unwrap_or(n)
}

fn read_at(file: &mut File, at: u64, count: usize) -> Result<Vec<u8>, String> {
    let mut out = vec![0; count];
    file.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
    file.read_exact(&mut out).map_err(|e| format!("reading {count} bytes at {at}: {e}"))?;
    Ok(out)
}

/// Where one entry's bytes are and how they are packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub packed: u64,
    pub size: u64,
    pub local: u64,
    pub encrypted: bool,
}

/// The ZIP64 field (id 1) and, when it follows, the encryption field (id 0x5002). The fields
/// are read in order: the ZIP64 field's stated length is not reliable in these archives (the
/// field after it begins inside it), so only the values it must hold are read from it.
fn extra_fields(extra: &[u8], unpacked: &mut u64, packed: &mut u64, local: &mut u64, disk_full: bool) -> bool {
    if extra.len() < 4 || u16_at(extra, 0) != 1 {
        return false;
    }
    let mut r = 4;
    for field in [unpacked, packed, local] {
        if *field == 0xFFFF_FFFF && r + 8 <= extra.len() {
            *field = u64_at(extra, r);
            r += 8;
        }
    }
    if disk_full {
        r += 4;
    }
    // 0x5000: its length counts its own four header bytes.
    if r + 4 > extra.len() || u16_at(extra, r) != 0x5000 {
        return false;
    }
    r += 4 + (u16_at(extra, r + 2) as usize).saturating_sub(4);
    r + 8 <= extra.len() && u16_at(extra, r) == 0x5002 && u16_at(extra, r + 2) == 6 && u16_at(extra, r + 4) == 1
}

/// Find `name` (case and slash direction ignored, with or without a leading `Data/`) in the
/// archive's central directory.
pub fn find(archive: &Path, name: &str) -> Result<Entry, String> {
    let want = plain(name);
    let mut found = None;
    walk(archive, &mut |n| plain(n) == want, &mut |e| found = Some(e))?;
    found.ok_or_else(|| format!("{name} is not in the archive"))
}

/// Every entry of the archive whose name `keep` accepts, in directory order.
pub fn list(archive: &Path, keep: &mut dyn FnMut(&str) -> bool) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    walk(archive, keep, &mut |e| out.push(e))?;
    Ok(out)
}

fn walk(archive: &Path, keep: &mut dyn FnMut(&str) -> bool, found: &mut dyn FnMut(Entry)) -> Result<(), String> {
    let mut file = File::open(archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    let length = file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let back = length.min(65_536 + 22);
    let tail = read_at(&mut file, length - back, back as usize)?;
    let end = tail.windows(4).rposition(|w| w == END).ok_or("no end of directory record: not a ZIP archive")?;
    if end + 22 > tail.len() {
        return Err("the end of directory record is cut short".into());
    }
    // The large archives are ZIP64; an ordinary ZIP (such as a .pak this program writes) keeps
    // its directory's count, size and place in the 32-bit end record.
    let (count, size, at) = match tail[..end].windows(4).rposition(|w| w == END64_LOCATOR) {
        Some(locator) => {
            let end64 = read_at(&mut file, u64_at(&tail, locator + 8), 56)?;
            if &end64[..4] != END64 {
                return Err("the ZIP64 end record is not where its locator says".into());
            }
            (u64_at(&end64, 32), u64_at(&end64, 40), u64_at(&end64, 48))
        }
        None => (u16_at(&tail, end + 10) as u64, u32_at(&tail, end + 12) as u64, u32_at(&tail, end + 16) as u64),
    };
    if size > 1 << 32 {
        return Err(format!("a central directory of {size} bytes is too large to read"));
    }
    let directory = read_at(&mut file, at, size as usize)?;
    let mut p = 0;
    for _ in 0..count {
        if directory.get(p..p + 46).is_none_or(|h| &h[..4] != ENTRY) {
            return Err(format!("directory entry at {p} is broken"));
        }
        let method = u16_at(&directory, p + 10);
        let (nlen, xlen, clen) = (u16_at(&directory, p + 28) as usize, u16_at(&directory, p + 30) as usize, u16_at(&directory, p + 32) as usize);
        let raw = &directory[p + 46..p + 46 + nlen];
        if keep(&String::from_utf8_lossy(raw)) {
            let mut packed = u32_at(&directory, p + 20) as u64;
            let mut unpacked = u32_at(&directory, p + 24) as u64;
            let mut local = u32_at(&directory, p + 42) as u64;
            let extra = &directory[p + 46 + nlen..p + 46 + nlen + xlen];
            let disk_full = u16_at(&directory, p + 34) == 0xFFFF;
            let encrypted = extra_fields(extra, &mut unpacked, &mut packed, &mut local, disk_full);
            found(Entry { name: String::from_utf8_lossy(raw).into_owned(), method, packed, size: unpacked, local, encrypted });
        }
        p += 46 + nlen + xlen + clen;
    }
    Ok(())
}

/// The bytes of `name` in the archive.
pub fn read(archive: &Path, name: &str) -> Result<Vec<u8>, String> {
    read_entry(archive, &find(archive, name)?)
}

/// The bytes of one entry, as `find` or `list` gave it.
pub fn read_entry(archive: &Path, entry: &Entry) -> Result<Vec<u8>, String> {
    let entry = entry.clone();
    let mut file = File::open(archive).map_err(|e| e.to_string())?;
    let head = read_at(&mut file, entry.local, 30)?;
    if &head[..4] != LOCAL && &head[..4] != LOCAL_OTHER {
        return Err(format!("{}: no local header where the directory points", entry.name));
    }
    let start = entry.local + 30 + u16_at(&head, 26) as u64 + u16_at(&head, 28) as u64;
    if entry.packed > 1 << 32 || entry.size > 1 << 32 {
        return Err(format!("{}: {} bytes is too large to read whole", entry.name, entry.size));
    }
    let mut packed = read_at(&mut file, start, entry.packed as usize)?;
    if entry.encrypted {
        if entry.method != 100 {
            return Err(format!("{}: encrypted with packing method {}, which is not read", entry.name, entry.method));
        }
        let key = KEY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ok_or_else(|| format!("{} is encrypted, and no key to read it has been given. {KEY_HELP}", entry.name))?;
        packed = crate::aes::decrypt_cbc(&key, &[0; 16], &packed).map_err(|e| format!("{}: {e}", entry.name))?;
        // The encrypted bytes are padded with zero bytes to whole blocks.
        let end = packed.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        packed.truncate(end);
    }
    let out = match entry.method {
        0 => packed,
        100 => crate::zstd::decompress(&packed, entry.size as usize).map_err(|e| format!("{}: {e}", entry.name))?,
        m => return Err(format!("{}: packing method {m} is not read", entry.name)),
    };
    if out.len() as u64 != entry.size {
        return Err(format!("{}: unpacked to {} bytes, the directory says {}", entry.name, out.len(), entry.size));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-entry ZIP64 archive holding `body` stored as it is, written the way the large
    /// archives are: 32-bit fields full and the real values in the ZIP64 extra field.
    fn archive(name: &str, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let extra = |v: &mut Vec<u8>| {
            v.extend_from_slice(&1u16.to_le_bytes());
            v.extend_from_slice(&24u16.to_le_bytes());
            for x in [body.len() as u64, body.len() as u64, 0] {
                v.extend_from_slice(&x.to_le_bytes());
            }
        };
        out.extend_from_slice(LOCAL);
        out.extend_from_slice(&[45, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&[0xFF; 8]);
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&28u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        extra(&mut out);
        out.extend_from_slice(body);
        let dir_at = out.len() as u64;
        out.extend_from_slice(ENTRY);
        out.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&[0xFF; 8]);
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&28u16.to_le_bytes());
        // Comment length, disk, inner and outer attributes, then the full local offset.
        out.extend_from_slice(&[0; 10]);
        out.extend_from_slice(&[0xFF; 4]);
        out.extend_from_slice(name.as_bytes());
        extra(&mut out);
        let dir_size = out.len() as u64 - dir_at;
        let end64_at = out.len() as u64;
        out.extend_from_slice(END64);
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        for x in [1u64, 1, dir_size, dir_at] {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.extend_from_slice(END64_LOCATOR);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&end64_at.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(END);
        out.extend_from_slice(&[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0]);
        out
    }

    /// A made-up key for the tests, and its SHA-256; the real key is never in this repository.
    const TEST_KEY: [u8; 16] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32, 0x10];

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("3dtocgf_key_{name}_{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_keys_written_as_arrays_or_hex() {
        let rust = "const AES_KEY: [u8; 16] = [\n    0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32, 0x10,\n];";
        assert!(key_candidates(rust).contains(&TEST_KEY));
        let csharp = "static readonly byte[] Key = new byte[] { 0x01,0x23,0x45,0x67,0x89,0xab,0xcd,0xef,0xfe,0xdc,0xba,0x98,0x76,0x54,0x32,0x10 };";
        assert!(key_candidates(csharp).contains(&TEST_KEY));
        assert_eq!(key_candidates("key = \"0123456789abcdeffedcba9876543210\"\n"), vec![TEST_KEY]);
        // Fifteen bytes, a 33-digit run, or bytes broken by other words are not a key.
        assert!(key_candidates("[0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32]").is_empty());
        assert!(key_candidates("0123456789abcdeffedcba98765432100").is_empty());
        assert!(key_candidates("0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF; let x = 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32, 0x10").is_empty());
    }

    #[test]
    fn finds_the_key_in_a_starbreaker_folder_and_reports_why_not() {
        let want = crate::sha256::digest(&TEST_KEY);
        let source = "const AES_KEY: [u8; 16] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32, 0x10];";
        // In StarBreaker's own place for it.
        let dir = temp("known");
        let file = dir.join(STARBREAKER_KEY_FILE);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, source).unwrap();
        assert_eq!(find_key(&dir, &want).unwrap(), (TEST_KEY, file.clone()));
        // Named as the file itself.
        assert_eq!(find_key(&file, &want).unwrap().0, TEST_KEY);
        // Moved elsewhere in the folder: the search still finds it.
        let moved = temp("moved");
        std::fs::create_dir_all(moved.join("src/archive")).unwrap();
        std::fs::write(moved.join("src/archive/keys.rs"), source).unwrap();
        assert_eq!(find_key(&moved, &want).unwrap().0, TEST_KEY);
        // A file of the 16 bytes themselves.
        let raw = moved.join("key.bin");
        std::fs::write(&raw, TEST_KEY).unwrap();
        assert_eq!(find_key(&raw, &want).unwrap().0, TEST_KEY);
        // Another key: found, but refused, and the message says so.
        let other = crate::sha256::digest(b"another key");
        let refused = find_key(&dir, &other).unwrap_err();
        assert!(refused.contains("none is the key the archives use") && refused.contains("--key-from"), "{refused}");
        // No key at all, and no such path.
        let empty = temp("empty");
        std::fs::write(empty.join("readme.txt"), "nothing here").unwrap();
        let none = find_key(&empty, &want).unwrap_err();
        assert!(none.contains("No archive key was found") && none.contains(STARBREAKER_KEY_FILE), "{none}");
        let missing = find_key(&empty.join("not-there"), &want).unwrap_err();
        assert!(missing.contains("could not be read") && missing.contains("key_from"), "{missing}");
        for d in [dir, moved, empty] {
            std::fs::remove_dir_all(d).ok();
        }
    }

    #[test]
    fn reads_a_stored_entry_by_any_spelling() {
        let dir = std::env::temp_dir().join(format!("3dtocgf_archive_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.p4k");
        std::fs::write(&path, archive("Data\\Animations\\Clips.img", b"hello archive")).unwrap();
        assert_eq!(read(&path, "animations/clips.img").unwrap(), b"hello archive");
        assert_eq!(read(&path, "Data/Animations/CLIPS.img").unwrap(), b"hello archive");
        assert!(read(&path, "animations/other.img").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
