//! Reading `.blend` files without the program that writes them.
//!
//! A `.blend` file is a run of blocks, each a header and the bytes of one or more C structs
//! as they sat in memory, with pointers stored as the addresses they had. One block near the
//! end (`DNA1`) describes every struct: its fields, their types and sizes. Reading goes by
//! that description, so a field is found by name whatever the file's version put around it.
//!
//! Read so far: little-endian files with 64-bit pointers, in the block layout used up to
//! version 4.5 and in the wider one that follows it; collections, mesh objects (positions,
//! faces, first UV map, materials, vertex groups), armatures (bones in their rest place) and
//! the images a material's shader nodes use.
//! Not read: files compressed with Zstandard, big-endian or 32-bit files, modifiers other
//! than the armature (their effect is left out), shape keys, custom normals, animation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Where a file's bytes are read from: the file itself, or its decompressed bytes in memory.
/// Moving keeps the bytes already read ahead when the place is among them: a seek on a
/// buffered file throws them away, and a large file has millions of small blocks, so each
/// block would cost a fresh read of the whole buffer.
trait Source: Read + Seek {
    /// Move `count` bytes forward from here.
    fn skip(&mut self, count: u64) -> io::Result<()>;
    /// Move to `offset` from the start.
    fn goto(&mut self, offset: u64) -> io::Result<()>;
}

impl Source for io::Cursor<Vec<u8>> {
    fn skip(&mut self, count: u64) -> io::Result<()> {
        self.set_position(self.position() + count);
        Ok(())
    }

    fn goto(&mut self, offset: u64) -> io::Result<()> {
        self.set_position(offset);
        Ok(())
    }
}

impl Source for BufReader<File> {
    fn skip(&mut self, count: u64) -> io::Result<()> {
        let count = i64::try_from(count).map_err(|_| bad("a block is too long to skip"))?;
        self.seek_relative(count)
    }

    fn goto(&mut self, offset: u64) -> io::Result<()> {
        let here = self.stream_position()?;
        let step = i64::try_from(offset as i128 - here as i128).map_err(|_| bad("a block lies too far away"))?;
        self.seek_relative(step)
    }
}

/// The most a compressed file may grow to when decompressed.
const DECOMPRESSED_MAX: usize = 8 << 30;

fn bad(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// One field of a struct, as the file's type table describes it.
#[derive(Debug, Clone)]
pub struct Field {
    pub offset: usize,
    /// The size of the whole field: every element of an array.
    pub size: usize,
    pub kind: String,
    pub pointer: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Struct {
    pub size: usize,
    pub fields: HashMap<String, Field>,
}

#[derive(Debug, Clone, Copy)]
struct Block {
    /// The address the block had in memory: what pointers to it hold.
    address: u64,
    offset: u64,
    length: u64,
    /// The struct the block holds, as a number in the type table.
    kind: u32,
    code: [u8; 4],
}

pub struct Blend {
    file: RefCell<Box<dyn Source>>,
    /// Sorted by address.
    blocks: Vec<Block>,
    structs: HashMap<String, Struct>,
    names: Vec<String>,
    /// The folder the file is in, for paths that start with `//`.
    pub folder: PathBuf,
    /// The version in the header, for example 405.
    pub version: u32,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

/// The type table: every struct's name, size and fields.
fn parse_types(data: &[u8]) -> io::Result<(HashMap<String, Struct>, Vec<String>)> {
    let short = || bad("the type table is cut short");
    let mut pos = 4;
    let table = |tag: &[u8; 4], pos: &mut usize| -> io::Result<Vec<String>> {
        if data.get(*pos..*pos + 4) != Some(tag) {
            return Err(bad("the type table is not laid out as expected"));
        }
        let count = u32_at(data.get(*pos + 4..*pos + 8).ok_or_else(short)?, 0) as usize;
        *pos += 8;
        let mut out = Vec::with_capacity(count.min(1 << 20));
        for _ in 0..count {
            let end = data[*pos..].iter().position(|&b| b == 0).ok_or_else(short)?;
            out.push(String::from_utf8_lossy(&data[*pos..*pos + end]).to_string());
            *pos += end + 1;
        }
        *pos = (*pos + 3) & !3;
        Ok(out)
    };
    if data.get(..4) != Some(b"SDNA") {
        return Err(bad("the type table does not start with SDNA"));
    }
    let field_names = table(b"NAME", &mut pos)?;
    let type_names = table(b"TYPE", &mut pos)?;
    if data.get(pos..pos + 4) != Some(b"TLEN") {
        return Err(bad("the type table has no sizes"));
    }
    pos += 4;
    let sizes: Vec<usize> = (0..type_names.len())
        .map(|i| data.get(pos + i * 2..pos + i * 2 + 2).map(|b| u16_at(b, 0) as usize).ok_or_else(short))
        .collect::<io::Result<_>>()?;
    pos = (pos + type_names.len() * 2 + 3) & !3;
    if data.get(pos..pos + 4) != Some(b"STRC") {
        return Err(bad("the type table has no structs"));
    }
    let count = u32_at(data.get(pos + 4..pos + 8).ok_or_else(short)?, 0) as usize;
    pos += 8;
    let mut structs = HashMap::new();
    let mut order = Vec::with_capacity(count.min(1 << 20));
    for _ in 0..count {
        let head = data.get(pos..pos + 4).ok_or_else(short)?;
        let (kind, fields) = (u16_at(head, 0) as usize, u16_at(head, 2) as usize);
        pos += 4;
        let name = type_names.get(kind).ok_or_else(short)?.clone();
        let mut out = Struct { size: sizes[kind], fields: HashMap::new() };
        let mut offset = 0;
        for _ in 0..fields {
            let entry = data.get(pos..pos + 4).ok_or_else(short)?;
            let (field_kind, field_name) = (u16_at(entry, 0) as usize, u16_at(entry, 2) as usize);
            pos += 4;
            let text = field_names.get(field_name).ok_or_else(short)?;
            let pointer = text.starts_with('*') || text.starts_with("(*");
            // Array sizes multiply: name[4][4] holds 16.
            let mut elements = 1usize;
            for part in text.split('[').skip(1) {
                elements = elements.saturating_mul(part.trim_end_matches(']').parse().unwrap_or(1));
            }
            let size = if pointer { 8 } else { *sizes.get(field_kind).ok_or_else(short)? } * elements;
            let plain: String = text.split('[').next().unwrap_or("").trim_matches(|c| c == '*' || c == '(' || c == ')').to_string();
            out.fields.insert(plain, Field { offset, size, kind: type_names.get(field_kind).ok_or_else(short)?.clone(), pointer });
            offset += size;
        }
        order.push(name.clone());
        structs.insert(name, out);
    }
    Ok((structs, order))
}

impl Blend {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut opened = File::open(path)?;
        let mut mark = [0u8; 4];
        opened.read_exact(&mut mark)?;
        opened.seek(SeekFrom::Start(0))?;
        // A compressed file is decompressed whole into memory; any other is read in place.
        let mut file: Box<dyn Source> = if crate::zstd::is_compressed(&mark) {
            let mut packed = Vec::new();
            opened.read_to_end(&mut packed)?;
            let data = crate::zstd::decompress(&packed, DECOMPRESSED_MAX).map_err(|e| bad(format!("{}: {e}", path.display())))?;
            Box::new(io::Cursor::new(data))
        } else if mark[..2] == [0x1F, 0x8B] {
            return Err(bad(format!("{}: the file is compressed with gzip (saved before version 3.0), which is not read; save it again without compression", path.display())));
        } else {
            Box::new(BufReader::with_capacity(1 << 16, opened))
        };
        let mut head = [0u8; 12];
        file.read_exact(&mut head)?;
        if &head[..7] != b"BLENDER" {
            return Err(bad(format!("{}: not a .blend file", path.display())));
        }
        // The old header is BLENDER, a pointer size mark, a byte order mark and a version.
        // The new one is BLENDER, the header's size, a dash, a layout version, the byte
        // order mark and a longer version.
        let wide = head[7].is_ascii_digit();
        let version = if wide {
            let mut more = [0u8; 5];
            file.read_exact(&mut more)?;
            if more[0] != b'v' {
                return Err(bad(format!("{}: only little-endian files are read", path.display())));
            }
            std::str::from_utf8(&more[1..5]).ok().and_then(|v| v.parse().ok()).unwrap_or(0)
        } else {
            if head[7] != b'-' || head[8] != b'v' {
                return Err(bad(format!("{}: only little-endian files with 64-bit pointers are read", path.display())));
            }
            std::str::from_utf8(&head[9..12]).ok().and_then(|v| v.parse().ok()).unwrap_or(0)
        };
        let mut blocks = Vec::new();
        let mut types = None;
        let mut position = if wide { 17u64 } else { 12 };
        loop {
            let mut header = [0u8; 32];
            let size = if wide { 32 } else { 24 };
            if file.read_exact(&mut header[..size]).is_err() {
                break;
            }
            let code = [header[0], header[1], header[2], header[3]];
            let (length, address, kind) = if wide {
                (u64_at(&header, 16), u64_at(&header, 8), u32_at(&header, 4))
            } else {
                (u32_at(&header, 4) as u64, u64_at(&header, 8), u32_at(&header, 16))
            };
            position += size as u64;
            if &code == b"ENDB" {
                break;
            }
            if &code == b"DNA1" {
                let mut data = vec![0u8; length as usize];
                file.read_exact(&mut data)?;
                types = Some(parse_types(&data)?);
            } else {
                blocks.push(Block { address, offset: position, length, kind, code });
                file.skip(length)?;
            }
            position += length;
        }
        let (structs, names) = types.ok_or_else(|| bad(format!("{}: the file has no type table", path.display())))?;
        blocks.sort_by_key(|b| b.address);
        Ok(Self {
            file: RefCell::new(file),
            blocks,
            structs,
            names,
            folder: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
            version,
        })
    }

    pub fn structure(&self, name: &str) -> io::Result<&Struct> {
        self.structs.get(name).ok_or_else(|| bad(format!("the file has no struct named {name}")))
    }

    fn field(&self, structure: &str, name: &str) -> io::Result<&Field> {
        self.structure(structure)?.fields.get(name).ok_or_else(|| bad(format!("the file's {structure} has no field named {name}")))
    }

    pub fn has(&self, structure: &str, name: &str) -> bool {
        self.structs.get(structure).is_some_and(|s| s.fields.contains_key(name))
    }

    /// The bytes of the block a pointer names. `None` for a null pointer and for one that
    /// names no block.
    pub fn block(&self, address: u64) -> io::Result<Option<Vec<u8>>> {
        if address == 0 {
            return Ok(None);
        }
        let Ok(found) = self.blocks.binary_search_by_key(&address, |b| b.address) else { return Ok(None) };
        let block = self.blocks[found];
        let mut data = vec![0u8; block.length as usize];
        let mut file = self.file.borrow_mut();
        file.goto(block.offset)?;
        file.read_exact(&mut data)?;
        Ok(Some(data))
    }

    /// The name of the struct a pointer's block holds.
    pub fn kind_of(&self, address: u64) -> Option<&str> {
        let found = self.blocks.binary_search_by_key(&address, |b| b.address).ok()?;
        self.names.get(self.blocks[found].kind as usize).map(String::as_str)
    }

    /// Every block whose code starts with two letters, as (address, name): the file's
    /// objects (`OB`), meshes (`ME`), collections (`GR`) and so on. The name is the block's
    /// own, without those two letters.
    pub fn ids(&self, code: &[u8; 2]) -> io::Result<Vec<(u64, String)>> {
        let mut found: Vec<Block> = self.blocks.iter().filter(|b| b.code[..2] == code[..] && b.code[2] == 0).copied().collect();
        found.sort_by_key(|b| b.offset);
        let mut out = Vec::with_capacity(found.len());
        for block in found {
            let data = self.block(block.address)?.unwrap_or_default();
            out.push((block.address, self.id_name(&data)?));
        }
        Ok(out)
    }

    /// The name of a block that starts with an `ID`, without its two-letter prefix.
    pub fn id_name(&self, data: &[u8]) -> io::Result<String> {
        let field = self.field("ID", "name")?;
        let raw = data.get(field.offset..field.offset + field.size).ok_or_else(|| bad("a block is too short for its name"))?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        Ok(String::from_utf8_lossy(&raw[2.min(end)..end]).to_string())
    }

    pub(crate) fn bytes<'a>(&self, data: &'a [u8], structure: &str, name: &str) -> io::Result<&'a [u8]> {
        let field = self.field(structure, name)?;
        data.get(field.offset..field.offset + field.size).ok_or_else(|| bad(format!("a {structure} block is too short for {name}")))
    }

    pub fn pointer(&self, data: &[u8], structure: &str, name: &str) -> io::Result<u64> {
        Ok(u64_at(self.bytes(data, structure, name)?, 0))
    }

    pub fn int(&self, data: &[u8], structure: &str, name: &str) -> io::Result<i32> {
        let raw = self.bytes(data, structure, name)?;
        Ok(match raw.len() {
            1 => raw[0] as i8 as i32,
            2 => u16_at(raw, 0) as i16 as i32,
            _ => u32_at(raw, 0) as i32,
        })
    }

    pub fn floats<const N: usize>(&self, data: &[u8], structure: &str, name: &str) -> io::Result<[f32; N]> {
        let raw = self.bytes(data, structure, name)?;
        if raw.len() < N * 4 {
            return Err(bad(format!("{structure}.{name} holds fewer than {N} numbers")));
        }
        Ok(std::array::from_fn(|i| f32::from_bits(u32_at(raw, i * 4))))
    }

    pub fn text(&self, data: &[u8], structure: &str, name: &str) -> io::Result<String> {
        let raw = self.bytes(data, structure, name)?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        Ok(String::from_utf8_lossy(&raw[..end]).to_string())
    }

    /// The blocks of a linked list, from the list head stored in a field: each block's
    /// `next` field names the one after it.
    pub fn list(&self, data: &[u8], structure: &str, name: &str, element: &str) -> io::Result<Vec<(u64, Vec<u8>)>> {
        let mut at = self.pointer(data, structure, name)?;
        let mut out: Vec<(u64, Vec<u8>)> = Vec::new();
        while at != 0 && out.len() < 1 << 20 {
            if out.iter().rev().take(64).any(|(seen, _)| *seen == at) {
                break;
            }
            let Some(block) = self.block(at)? else { break };
            let next = self.pointer(&block, element, "next")?;
            out.push((at, block));
            at = next;
        }
        Ok(out)
    }

    /// Every collection's name with how many objects it holds, itself and with the
    /// collections inside it.
    pub fn collections(&self) -> io::Result<Vec<Collection>> {
        let all = self.ids(b"GR")?;
        let mut out = Vec::with_capacity(all.len());
        for (address, name) in &all {
            let data = self.block(*address)?.unwrap_or_default();
            let objects = self.list(&data, "Collection", "gobject", "CollectionObject")?.len();
            let mut children = Vec::new();
            for (_, child) in self.list(&data, "Collection", "children", "CollectionChild")? {
                children.push(self.pointer(&child, "CollectionChild", "collection")?);
            }
            out.push(Collection { address: *address, name: name.clone(), objects, children });
        }
        Ok(out)
    }
}

/// A collection as listed: its own objects and the addresses of the collections inside it.
#[derive(Debug, Clone)]
pub struct Collection {
    pub address: u64,
    pub name: String,
    pub objects: usize,
    pub children: Vec<u64>,
}

use crate::gltf::{IDENTITY, Matrix, determinant3, multiply, normal as turn_normal, point, scale_and_rotation};
use crate::mesh::Part;
use crate::obj::Model;
use crate::skeleton::{Skeleton, Transform};

/// Object kinds, as the `type` field numbers them.
const OBJECT_MESH: i32 = 1;
const OBJECT_ARMATURE: i32 = 25;
/// Parent kinds: a bone of the parent armature.
const PARENT_BONE: i32 = 7;
/// Modifier kinds.
const MODIFIER_ARMATURE: i32 = 8;
/// Attribute layer kinds.
const LAYER_WEIGHTS: i32 = 2;
const LAYER_FLOAT2: i32 = 49;
/// Colour attributes: four bytes, sRGB as painted, or four linear floats.
const LAYER_BYTE_COLOUR: i32 = 17;
const LAYER_FLOAT_COLOUR: i32 = 47;
/// The arrays of structs that meshes used before each part became a named layer.
const LAYER_OLD_VERTICES: i32 = 0;
const LAYER_OLD_UVS: i32 = 16;
const LAYER_OLD_FACES: i32 = 25;
const LAYER_OLD_CORNERS: i32 = 26;

/// One layer of per-vertex, per-corner or per-face values.
struct Layer {
    kind: i32,
    name: String,
    data: u64,
}

/// One bone as read: its place in the armature's own space.
struct RestBone {
    name: String,
    parent: Option<u32>,
    matrix: Matrix,
    length: f32,
}

/// A rotation (x, y, z, w), a scale and a place as a column-major matrix.
fn compose(q: [f32; 4], s: [f32; 3], t: [f32; 3]) -> Matrix {
    let [x, y, z, w] = q;
    [
        (1.0 - 2.0 * (y * y + z * z)) * s[0],
        (2.0 * (x * y + w * z)) * s[0],
        (2.0 * (x * z - w * y)) * s[0],
        0.0,
        (2.0 * (x * y - w * z)) * s[1],
        (1.0 - 2.0 * (x * x + z * z)) * s[1],
        (2.0 * (y * z + w * x)) * s[1],
        0.0,
        (2.0 * (x * z + w * y)) * s[2],
        (2.0 * (y * z - w * x)) * s[2],
        (1.0 - 2.0 * (x * x + y * y)) * s[2],
        0.0,
        t[0],
        t[1],
        t[2],
        1.0,
    ]
}

/// Three angles about X, Y and Z as one rotation, applied in the order `mode` names:
/// 1 is X then Y then Z, and so on as the object's rotation mode numbers them.
fn euler(angles: [f32; 3], mode: i32) -> [f32; 4] {
    let about = |axis: usize| {
        let (s, c) = (angles[axis] / 2.0).sin_cos();
        let mut q = [0.0, 0.0, 0.0, c];
        q[axis] = s;
        q
    };
    let order: [usize; 3] = match mode {
        2 => [0, 2, 1],
        3 => [1, 0, 2],
        4 => [1, 2, 0],
        5 => [2, 0, 1],
        6 => [2, 1, 0],
        _ => [0, 1, 2],
    };
    let mut q = about(order[0]);
    for axis in &order[1..] {
        q = crate::skeleton::multiply(about(*axis), q);
    }
    q
}

impl Blend {
    fn floats_at(&self, address: u64, width: usize, count: usize) -> io::Result<Vec<f32>> {
        let data = self.block(address)?.ok_or_else(|| bad("a mesh attribute's values are missing"))?;
        if data.len() < width * count * 4 {
            return Err(bad("a mesh attribute holds fewer values than the mesh needs"));
        }
        Ok(data[..width * count * 4].chunks_exact(4).map(|b| f32::from_bits(u32_at(b, 0))).collect())
    }

    fn ints_at(&self, address: u64, count: usize) -> io::Result<Vec<u32>> {
        let data = self.block(address)?.ok_or_else(|| bad("a mesh attribute's values are missing"))?;
        if data.len() < count * 4 {
            return Err(bad("a mesh attribute holds fewer values than the mesh needs"));
        }
        Ok(data[..count * 4].chunks_exact(4).map(|b| u32_at(b, 0)).collect())
    }

    /// The attribute layers stored in one of a mesh's layer sets.
    fn layers(&self, mesh: &[u8], new_name: &str, old_name: &str) -> io::Result<Vec<Layer>> {
        let set = self.bytes(mesh, "Mesh", if self.has("Mesh", new_name) { new_name } else { old_name })?;
        let count = self.int(set, "CustomData", "totlayer")?.max(0) as usize;
        let Some(data) = self.block(self.pointer(set, "CustomData", "layers")?)? else { return Ok(Vec::new()) };
        let size = self.structure("CustomDataLayer")?.size;
        let mut out = Vec::with_capacity(count);
        for layer in data.chunks_exact(size).take(count) {
            out.push(Layer {
                kind: self.int(layer, "CustomDataLayer", "type")?,
                name: self.text(layer, "CustomDataLayer", "name")?,
                data: self.pointer(layer, "CustomDataLayer", "data")?,
            });
        }
        Ok(out)
    }

    /// A mesh's vertex colours: the colour attribute it renders with (or, failing that, the
    /// active one, or the first), as `Mesh::colors` holds them, and whether there is one per
    /// face corner (true) or per vertex. `None` when the mesh has no colour attribute.
    fn colours(&self, mesh: &[u8], vertex_layers: &[Layer], corner_layers: &[Layer], vertices: usize, corners: usize) -> io::Result<Option<(bool, Vec<[u8; 4]>)>> {
        let named = |field: &str| -> io::Result<Option<String>> {
            if !self.has("Mesh", field) {
                return Ok(None);
            }
            Ok(self.block(self.pointer(mesh, "Mesh", field)?)?.map(|b| {
                let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
                String::from_utf8_lossy(&b[..end]).into_owned()
            }))
        };
        let wanted = match named("default_color_attribute")? {
            Some(name) => Some(name),
            None => named("active_color_attribute")?,
        };
        let candidates: Vec<(bool, &Layer)> = corner_layers
            .iter()
            .map(|l| (true, l))
            .chain(vertex_layers.iter().map(|l| (false, l)))
            .filter(|(_, l)| (l.kind == LAYER_BYTE_COLOUR || l.kind == LAYER_FLOAT_COLOUR) && !l.name.starts_with('.'))
            .collect();
        let Some(&(on_corners, layer)) = candidates.iter().find(|(_, l)| Some(&l.name) == wanted.as_ref()).or(candidates.first()) else {
            return Ok(None);
        };
        let count = if on_corners { corners } else { vertices };
        let list = if layer.kind == LAYER_BYTE_COLOUR {
            let data = self.block(layer.data)?.ok_or_else(|| bad("a mesh attribute's values are missing"))?;
            if data.len() < count * 4 {
                return Err(bad("a mesh attribute holds fewer values than the mesh needs"));
            }
            data[..count * 4].chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect()
        } else {
            self.floats_at(layer.data, 4, count)?.chunks_exact(4).map(|c| crate::mesh::colour_from_linear([c[0], c[1], c[2], c[3]])).collect()
        };
        Ok(Some((on_corners, list)))
    }

    /// An object's own matrix from its place, rotation and scale.
    fn local(&self, object: &[u8]) -> io::Result<Matrix> {
        let place: [f32; 3] = self.floats(object, "Object", "loc")?;
        let scale: [f32; 3] = self.floats(object, "Object", if self.has("Object", "scale") { "scale" } else { "size" })?;
        let mode = self.int(object, "Object", "rotmode")?;
        let rotation = match mode {
            0 => {
                // Stored w first.
                let q: [f32; 4] = self.floats(object, "Object", "quat")?;
                crate::skeleton::unit([q[1], q[2], q[3], q[0]])
            }
            -1 => {
                let axis: [f32; 3] = self.floats(object, "Object", "rotAxis")?;
                let angle: [f32; 1] = self.floats(object, "Object", "rotAngle")?;
                let length = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt().max(1e-12);
                let (s, c) = (angle[0] / 2.0).sin_cos();
                [axis[0] / length * s, axis[1] / length * s, axis[2] / length * s, c]
            }
            _ => euler(self.floats(object, "Object", "rot")?, mode),
        };
        Ok(compose(rotation, scale, place))
    }

    /// The bones of an armature, parents first, in the armature's own space.
    fn bones(&self, armature: u64) -> io::Result<Vec<RestBone>> {
        let data = self.block(armature)?.ok_or_else(|| bad("an armature's data is missing"))?;
        let mut out: Vec<RestBone> = Vec::new();
        // Each entry: the first bone of a run of siblings, and their parent.
        let mut todo = vec![(self.pointer(&data, "bArmature", "bonebase")?, None)];
        while let Some((mut at, parent)) = todo.pop() {
            let mut steps = 0;
            while at != 0 && steps < 100_000 {
                let Some(bone) = self.block(at)? else { break };
                let index = out.len() as u32;
                out.push(RestBone {
                    name: self.text(&bone, "Bone", "name")?,
                    parent,
                    matrix: self.floats(&bone, "Bone", "arm_mat")?,
                    length: self.floats::<1>(&bone, "Bone", "length")?[0],
                });
                todo.push((self.pointer(&bone, "Bone", "childbase")?, Some(index)));
                at = self.pointer(&bone, "Bone", "next")?;
                steps += 1;
            }
        }
        // Siblings were read before their children, but a later run of siblings may sit
        // after bones it is not the parent of; put parents first.
        let mut order: Vec<usize> = (0..out.len()).collect();
        let depth = |mut i: usize| {
            let mut d = 0;
            while let Some(p) = out[i].parent {
                i = p as usize;
                d += 1;
            }
            d
        };
        order.sort_by_key(|&i| depth(i));
        let mut number = vec![0u32; out.len()];
        for (new, &old) in order.iter().enumerate() {
            number[old] = new as u32;
        }
        let mut sorted: Vec<Option<RestBone>> = out.into_iter().map(Some).collect();
        Ok(order
            .iter()
            .map(|&old| {
                let mut bone = sorted[old].take().expect("each bone is moved once");
                bone.parent = bone.parent.map(|p| number[p as usize]);
                bone
            })
            .collect())
    }

    /// Everything a collection holds that this program converts, as one model: its mesh
    /// objects merged in their places, the armature they are bound to as bones in their
    /// rest place, materials and their pictures. Also what was left out.
    pub fn model(&self, collection: &str) -> io::Result<(Model, Vec<String>)> {
        let mut warnings = Vec::new();
        crate::progress::set(format!("Reading the meshes of {collection}"));
        let all = self.collections()?;
        let root = all
            .iter()
            .find(|c| c.name == collection)
            .or_else(|| all.iter().find(|c| c.name.eq_ignore_ascii_case(collection)))
            .ok_or_else(|| bad(format!("the file has no collection named {collection:?}")))?;
        // The objects of the collection and of every collection inside it.
        let mut objects: Vec<u64> = Vec::new();
        let (mut todo, mut seen) = (vec![root.address], std::collections::HashSet::new());
        while let Some(address) = todo.pop() {
            if !seen.insert(address) {
                continue;
            }
            let Some(data) = self.block(address)? else { continue };
            for (_, entry) in self.list(&data, "Collection", "gobject", "CollectionObject")? {
                let object = self.pointer(&entry, "CollectionObject", "ob")?;
                if object != 0 && !objects.contains(&object) {
                    objects.push(object);
                }
            }
            for (_, child) in self.list(&data, "Collection", "children", "CollectionChild")? {
                todo.push(self.pointer(&child, "CollectionChild", "collection")?);
            }
        }

        // Armatures by object address, read once.
        let mut armatures: HashMap<u64, Vec<RestBone>> = HashMap::new();
        let mut worlds: HashMap<u64, Matrix> = HashMap::new();
        let mut blocks: HashMap<u64, Vec<u8>> = HashMap::new();
        // An object's matrix in the scene: its parent's, the parent inverse, then its own.
        // Parents are walked from the object up, then placed from the top down.
        let place = |this: &Self, start: u64, worlds: &mut HashMap<u64, Matrix>, blocks: &mut HashMap<u64, Vec<u8>>, armatures: &mut HashMap<u64, Vec<RestBone>>| -> io::Result<Matrix> {
            let mut chain = Vec::new();
            let mut at = start;
            while at != 0 && !worlds.contains_key(&at) && chain.len() < 256 {
                if !blocks.contains_key(&at) {
                    let Some(data) = this.block(at)? else { break };
                    blocks.insert(at, data);
                }
                chain.push(at);
                at = this.pointer(&blocks[&at], "Object", "parent")?;
            }
            for &address in chain.iter().rev() {
                let data = &blocks[&address];
                let mut matrix = this.local(data)?;
                let parent = this.pointer(data, "Object", "parent")?;
                if let Some(above) = worlds.get(&parent).copied() {
                    let inverse: Matrix = this.floats(data, "Object", "parentinv")?;
                    let mut base = above;
                    if this.int(data, "Object", "partype")? == PARENT_BONE {
                        // A bone parent adds the bone's rest matrix, moved to the bone's tip.
                        if !armatures.contains_key(&parent) {
                            let parent_data = this.block(parent)?.unwrap_or_default();
                            armatures.insert(parent, this.bones(this.pointer(&parent_data, "Object", "data")?)?);
                        }
                        let name = this.text(data, "Object", "parsubstr")?;
                        if let Some(bone) = armatures[&parent].iter().find(|b| b.name == name) {
                            let mut tip = bone.matrix;
                            for i in 0..3 {
                                tip[12 + i] += bone.matrix[4 + i] * bone.length;
                            }
                            base = multiply(&above, &tip);
                        }
                    }
                    matrix = multiply(&multiply(&base, &inverse), &matrix);
                }
                worlds.insert(address, matrix);
            }
            Ok(worlds.get(&start).copied().unwrap_or(IDENTITY))
        };

        // First pass: the mesh objects, and the armature each is bound to.
        struct Bound {
            object: u64,
            armature: Option<u64>,
            /// The bone a mesh hangs from whole, when its parent is a bone.
            rigid: Option<String>,
        }
        let mut meshes: Vec<Bound> = Vec::new();
        for &object in &objects {
            let Some(data) = self.block(object)? else { continue };
            if self.int(&data, "Object", "type")? != OBJECT_MESH {
                continue;
            }
            let mut armature = None;
            for (_, modifier) in self.list(&data, "Object", "modifiers", "ModifierData")? {
                let kind = self.int(&modifier, "ModifierData", "type")?;
                if kind == MODIFIER_ARMATURE {
                    armature = Some(self.pointer(&modifier, "ArmatureModifierData", "object")?).filter(|a| *a != 0);
                }
            }
            let parent = self.pointer(&data, "Object", "parent")?;
            let parent_is_armature = match self.block(parent)? {
                Some(p) => self.int(&p, "Object", "type")? == OBJECT_ARMATURE,
                None => false,
            };
            let mut rigid = None;
            if parent_is_armature && self.int(&data, "Object", "partype")? == PARENT_BONE {
                rigid = Some(self.text(&data, "Object", "parsubstr")?);
                armature = Some(parent);
            } else if armature.is_none() && parent_is_armature {
                armature = Some(parent);
            }
            meshes.push(Bound { object, armature, rigid });
        }
        if meshes.is_empty() {
            return Err(bad(format!("the collection {collection:?} holds no mesh objects")));
        }
        // One armature for the whole model: the one most meshes are bound to.
        let mut votes: HashMap<u64, usize> = HashMap::new();
        for m in &meshes {
            if let Some(a) = m.armature {
                *votes.entry(a).or_default() += 1;
            }
        }
        let armature = votes.iter().max_by_key(|(address, count)| (**count, std::cmp::Reverse(**address))).map(|(a, _)| *a);
        let mut skeleton = None;
        let mut bone_names: Vec<String> = Vec::new();
        if let Some(address) = armature {
            let world = place(self, address, &mut worlds, &mut blocks, &mut armatures)?;
            if !armatures.contains_key(&address) {
                let data = self.block(address)?.unwrap_or_default();
                armatures.insert(address, self.bones(self.pointer(&data, "Object", "data")?)?);
            }
            let list: Vec<(String, Option<u32>, Transform)> = armatures[&address]
                .iter()
                .map(|bone| {
                    let matrix = multiply(&world, &bone.matrix);
                    let (_, rotation) = scale_and_rotation(&matrix);
                    (bone.name.clone(), bone.parent, Transform { rotation, position: [matrix[12], matrix[13], matrix[14]] })
                })
                .collect();
            bone_names = list.iter().map(|b| b.0.clone()).collect();
            if !list.is_empty() {
                skeleton = Some(Skeleton::from_world(&list).map_err(|e| bad(e.message))?);
            }
        }
        let skinned = skeleton.is_some();

        // Second pass: the geometry.
        let mut model = Model::default();
        let mut material_addresses: Vec<u64> = Vec::new();
        let mut any_colour = false;
        let (mut unbound, mut loose, mut ignored_modifiers) = (0usize, 0usize, 0usize);
        for bound in &meshes {
            let world = place(self, bound.object, &mut worlds, &mut blocks, &mut armatures)?;
            let object = &blocks[&bound.object];
            let object_name = self.id_name(object)?;
            ignored_modifiers += self
                .list(object, "Object", "modifiers", "ModifierData")?
                .iter()
                .filter(|(_, m)| self.int(m, "ModifierData", "type").is_ok_and(|k| k != MODIFIER_ARMATURE))
                .count();
            let Some(mesh) = self.block(self.pointer(object, "Object", "data")?)? else { continue };
            let count = |new: &str, old: &str| self.int(&mesh, "Mesh", if self.has("Mesh", new) { new } else { old }).map(|v| v.max(0) as usize);
            let (vertices, faces, corners) = (count("verts_num", "totvert")?, count("faces_num", "totpoly")?, count("corners_num", "totloop")?);
            if vertices == 0 || faces == 0 {
                continue;
            }
            let vertex_layers = self.layers(&mesh, "vert_data", "vdata")?;
            let corner_layers = self.layers(&mesh, "corner_data", "ldata")?;
            let face_layers = self.layers(&mesh, "face_data", "pdata")?;
            // Each part of a mesh moved to a named layer in its own version; where a layer
            // is missing, the older array of structs it replaced is read instead.
            let broken = |what: &str| bad(format!("{object_name}: the mesh has no {what} this program reads"));
            let old = |layers: &[Layer], kind: i32, structure: &str, count: usize| -> io::Result<Option<(Vec<u8>, usize)>> {
                let Some(layer) = layers.iter().find(|l| l.kind == kind) else { return Ok(None) };
                let Some(data) = self.block(layer.data)? else { return Ok(None) };
                let size = self.structure(structure)?.size;
                Ok(if size > 0 && data.len() >= size * count { Some((data, size)) } else { None })
            };
            let old_faces = old(&face_layers, LAYER_OLD_FACES, "MPoly", faces)?;
            let positions = match vertex_layers.iter().find(|l| l.name == "position") {
                Some(layer) => self.floats_at(layer.data, 3, vertices)?,
                None => {
                    let (data, size) = old(&vertex_layers, LAYER_OLD_VERTICES, "MVert", vertices)?.ok_or_else(|| broken("vertex positions"))?;
                    let mut out = Vec::with_capacity(vertices * 3);
                    for vertex in data.chunks_exact(size).take(vertices) {
                        out.extend(self.floats::<3>(vertex, "MVert", "co")?);
                    }
                    out
                }
            };
            let corner_vertices = match corner_layers.iter().find(|l| l.name == ".corner_vert") {
                Some(layer) => self.ints_at(layer.data, corners)?,
                None => {
                    let (data, size) = old(&corner_layers, LAYER_OLD_CORNERS, "MLoop", corners)?.ok_or_else(|| broken("face corners"))?;
                    data.chunks_exact(size).take(corners).map(|c| self.int(c, "MLoop", "v").map(|v| v as u32)).collect::<io::Result<_>>()?
                }
            };
            // The field keeps its older name in files, whatever the program calls it.
            let offsets_at = match ["face_offset_indices", "poly_offset_indices"].into_iter().find(|f| self.has("Mesh", f)) {
                Some(field) => self.pointer(&mesh, "Mesh", field)?,
                None => 0,
            };
            let offsets = if offsets_at != 0 {
                self.ints_at(offsets_at, faces + 1)?
            } else {
                let (data, size) = old_faces.as_ref().ok_or_else(|| broken("faces"))?;
                let mut out = Vec::with_capacity(faces + 1);
                let mut end = 0;
                for face in data.chunks_exact(*size).take(faces) {
                    let first = self.int(face, "MPoly", "loopstart")?.max(0) as u32;
                    if first != end {
                        return Err(bad(format!("{object_name}: the mesh's faces are not stored one after another")));
                    }
                    out.push(first);
                    end = first + self.int(face, "MPoly", "totloop")?.max(0) as u32;
                }
                out.push(end);
                out
            };
            let uvs = match corner_layers.iter().find(|l| l.kind == LAYER_FLOAT2) {
                Some(layer) => Some(self.floats_at(layer.data, 2, corners)?),
                None => match old(&corner_layers, LAYER_OLD_UVS, "MLoopUV", corners)? {
                    Some((data, size)) => {
                        let mut out = Vec::with_capacity(corners * 2);
                        for corner in data.chunks_exact(size).take(corners) {
                            out.extend(self.floats::<2>(corner, "MLoopUV", "uv")?);
                        }
                        Some(out)
                    }
                    None => None,
                },
            };
            let colours = self.colours(&mesh, &vertex_layers, &corner_layers, vertices, corners)?;
            any_colour |= colours.is_some();
            let old_field = |name: &str| -> io::Result<Option<Vec<i32>>> {
                match &old_faces {
                    Some((data, size)) if self.has("MPoly", name) => {
                        Ok(Some(data.chunks_exact(*size).take(faces).map(|f| self.int(f, "MPoly", name)).collect::<io::Result<_>>()?))
                    }
                    _ => Ok(None),
                }
            };
            let material_of = match face_layers.iter().find(|l| l.name == "material_index") {
                Some(layer) => self.ints_at(layer.data, faces)?,
                None => old_field("mat_nr")?.map_or(vec![0; faces], |list| list.into_iter().map(|m| m.max(0) as u32).collect()),
            };
            // In the old layout a face says when it is smooth; in the new one, when it is not.
            let sharp = match face_layers.iter().find(|l| l.name == "sharp_face") {
                Some(layer) => self.block(layer.data)?.unwrap_or_default(),
                None => old_field("flag")?.map_or(Vec::new(), |list| list.into_iter().map(|f| (f & 1 == 0) as u8).collect()),
            };

            // This mesh's material slots, as numbers among the model's materials.
            let slots = self.int(&mesh, "Mesh", "totcol")?.max(0) as usize;
            let slot_addresses = self.block(self.pointer(&mesh, "Mesh", "mat")?)?.unwrap_or_default();
            let mut slot_numbers = Vec::with_capacity(slots.max(1));
            for slot in 0..slots.max(1) {
                let address = slot_addresses.get(slot * 8..slot * 8 + 8).map_or(0, |b| u64_at(b, 0));
                let number = match material_addresses.iter().position(|a| *a == address) {
                    Some(n) => n,
                    None => {
                        let name = match self.block(address)? {
                            Some(data) => self.id_name(&data)?,
                            None => "default".to_string(),
                        };
                        material_addresses.push(address);
                        model.materials.push(name);
                        material_addresses.len() - 1
                    }
                };
                slot_numbers.push(number as u16);
            }

            // Bone weights per source vertex.
            let mut weights: Vec<([u16; 8], [u8; 8])> = Vec::new();
            if skinned {
                let whole = bound.rigid.as_ref().and_then(|name| bone_names.iter().position(|b| b == name));
                if let (Some(bone), true) = (whole, bound.armature == armature) {
                    weights = vec![crate::encode::weights(&[(bone as u16, 1.0)]); vertices];
                } else if bound.armature == armature {
                    // The group names moved from the object to its mesh in version 3.0.
                    let named = if self.has("Mesh", "vertex_group_names") {
                        self.list(&mesh, "Mesh", "vertex_group_names", "bDeformGroup")?
                    } else {
                        self.list(object, "Object", "defbase", "bDeformGroup")?
                    };
                    let groups: Vec<Option<u16>> = named
                        .iter()
                        .map(|(_, g)| self.text(g, "bDeformGroup", "name").map(|name| bone_names.iter().position(|b| *b == name).map(|i| i as u16)))
                        .collect::<io::Result<_>>()?;
                    let stored = match vertex_layers.iter().find(|l| l.kind == LAYER_WEIGHTS) {
                        Some(layer) => self.block(layer.data)?.unwrap_or_default(),
                        None => Vec::new(),
                    };
                    let size = self.structure("MDeformVert")?.size;
                    for v in 0..vertices {
                        let mut pairs: Vec<(u16, f32)> = Vec::new();
                        if let Some(entry) = stored.get(v * size..(v + 1) * size) {
                            let total = self.int(entry, "MDeformVert", "totweight")?.max(0) as usize;
                            if let Some(list) = self.block(self.pointer(entry, "MDeformVert", "dw")?)? {
                                for pair in list.chunks_exact(8).take(total) {
                                    let weight = f32::from_bits(u32_at(pair, 4));
                                    if let Some(Some(bone)) = groups.get(u32_at(pair, 0) as usize) {
                                        if weight > 0.0 {
                                            pairs.push((*bone, weight));
                                        }
                                    }
                                }
                            }
                        }
                        if pairs.is_empty() {
                            loose += 1;
                        }
                        weights.push(crate::encode::weights(&pairs));
                    }
                } else {
                    unbound += 1;
                    weights = vec![crate::encode::weights(&[]); vertices];
                }
            }

            // Smooth normals per source vertex: the faces around it, weighted by area.
            let at = |v: u32| point(&world, [positions[v as usize * 3], positions[v as usize * 3 + 1], positions[v as usize * 3 + 2]]);
            let mirrored = determinant3(&world) < 0.0;
            let mut smooth = vec![[0.0f32; 3]; vertices];
            let mut face_normals = Vec::with_capacity(faces);
            for f in 0..faces {
                let (first, end) = (offsets[f] as usize, offsets[f + 1] as usize);
                let mut n = [0.0f32; 3];
                if end > first + 2 && end <= corners {
                    let a = at(corner_vertices[first]);
                    for c in first + 1..end - 1 {
                        let (b, d) = (at(corner_vertices[c]), at(corner_vertices[c + 1]));
                        let (u, w) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [d[0] - a[0], d[1] - a[1], d[2] - a[2]]);
                        n[0] += u[1] * w[2] - u[2] * w[1];
                        n[1] += u[2] * w[0] - u[0] * w[2];
                        n[2] += u[0] * w[1] - u[1] * w[0];
                    }
                    if mirrored {
                        n = n.map(|v| -v);
                    }
                    for c in first..end {
                        let v = corner_vertices[c] as usize;
                        if v < vertices {
                            for i in 0..3 {
                                smooth[v][i] += n[i];
                            }
                        }
                    }
                }
                face_normals.push(n);
            }
            let unit = |n: [f32; 3]| {
                let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                if length > 1e-20 { n.map(|v| v / length) } else { [0.0, 0.0, 1.0] }
            };

            // One output vertex per distinct (source vertex, UV, normal, colour) among the corners.
            let mut made: HashMap<(u32, [u32; 2], [u32; 3], [u8; 4]), u32> = HashMap::new();
            for f in 0..faces {
                let (first, end) = (offsets[f] as usize, offsets[f + 1] as usize);
                if end < first + 3 || end > corners {
                    continue;
                }
                let flat = sharp.get(f).is_some_and(|s| *s != 0);
                let material = slot_numbers[(material_of[f] as usize).min(slot_numbers.len() - 1)];
                let mut face = Vec::with_capacity(end - first);
                for c in first..end {
                    let v = corner_vertices[c];
                    if v as usize >= vertices {
                        return Err(bad(format!("{object_name}: a face names a vertex the mesh lacks")));
                    }
                    // UVs are stored from the bottom; the files want them from the top.
                    let uv = uvs.as_ref().map_or([0.0, 0.0], |u| [u[c * 2], 1.0 - u[c * 2 + 1]]);
                    let n = unit(if flat { face_normals[f] } else { smooth[v as usize] });
                    let colour = match &colours {
                        Some((on_corners, list)) => list[if *on_corners { c } else { v as usize }],
                        None => [255; 4],
                    };
                    let key = (v, uv.map(f32::to_bits), n.map(f32::to_bits), colour);
                    let index = *made.entry(key).or_insert_with(|| {
                        model.mesh.positions.push(at(v));
                        model.mesh.normals.push(n);
                        model.mesh.uvs.push(uv);
                        model.mesh.colors.push(colour);
                        if skinned {
                            model.mesh.joints.push(weights[v as usize].0);
                            model.mesh.weights.push(weights[v as usize].1);
                        }
                        (model.mesh.positions.len() - 1) as u32
                    });
                    face.push(index);
                }
                let mut indices = Vec::with_capacity((face.len() - 2) * 3);
                for i in 1..face.len() - 1 {
                    indices.extend(if mirrored { [face[0], face[i + 1], face[i]] } else { [face[0], face[i], face[i + 1]] });
                }
                match model.mesh.parts.iter_mut().find(|p| p.material == material) {
                    Some(part) => part.indices.extend(indices),
                    None => model.mesh.parts.push(Part { material, node: 0, indices }),
                }
            }
            // The normal helper is for directions under a matrix; smooth normals were made
            // in the scene's space already.
            let _ = turn_normal;
        }
        if model.mesh.positions.is_empty() {
            return Err(bad(format!("the collection {collection:?} holds no mesh with faces")));
        }
        if model.mesh.uvs.iter().all(|uv| *uv == [0.0, 1.0]) {
            model.mesh.uvs.clear();
        }
        // Meshes without colours are white beside those with them.
        if !any_colour {
            model.mesh.colors.clear();
        }
        model.skeleton = skeleton;
        if unbound > 0 {
            warnings.push(format!("{unbound} mesh objects are not bound to the armature the others use; they ride its first bone"));
        }
        if loose > 0 {
            warnings.push(format!("{loose} vertices have no weight on any bone; they ride the first bone"));
        }
        if ignored_modifiers > 0 {
            warnings.push(format!("{ignored_modifiers} modifiers other than the armature were left out (subdivision, weighted normals and the like)"));
        }

        // Pictures: what each material's shader nodes lead to.
        // The same note from many materials is given once, with how many it holds for.
        let mut pictures = crate::shade::Pictures::default();
        let mut notes: Vec<(String, usize)> = Vec::new();
        // How many metres of the mesh one unit of the UV map covers, for each material:
        // the square root of its faces' area over their area in the map.
        let mut areas = vec![(0.0f64, 0.0f64); material_addresses.len()];
        if model.mesh.uvs.len() == model.mesh.positions.len() {
            for part in &model.mesh.parts {
                let Some(sum) = areas.get_mut(part.material as usize) else { continue };
                for tri in part.indices.chunks_exact(3) {
                    let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
                    let (p, q) = (model.mesh.positions[a], model.mesh.uvs[a]);
                    let e: [[f64; 3]; 2] = [b, c].map(|v| std::array::from_fn(|k| (model.mesh.positions[v][k] - p[k]) as f64));
                    let f: [[f64; 2]; 2] = [b, c].map(|v| std::array::from_fn(|k| (model.mesh.uvs[v][k] - q[k]) as f64));
                    let cross = [e[0][1] * e[1][2] - e[0][2] * e[1][1], e[0][2] * e[1][0] - e[0][0] * e[1][2], e[0][0] * e[1][1] - e[0][1] * e[1][0]];
                    sum.0 += (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
                    sum.1 += (f[0][0] * f[1][1] - f[0][1] * f[1][0]).abs();
                }
            }
        }
        for (number, (&address, area)) in material_addresses.iter().zip(&areas).enumerate() {
            crate::progress::set(format!("Working out material {} of {}", number + 1, material_addresses.len()));
            let span = if area.1 > 1e-12 { (area.0 / area.1).sqrt() as f32 } else { 1.0 };
            let (images, found) = crate::shade::material_images(self, address, &mut pictures, span)?;
            for note in found {
                match notes.iter_mut().find(|n| n.0 == note) {
                    Some(entry) => entry.1 += 1,
                    None => notes.push((note, 1)),
                }
            }
            model.images.push(images);
        }
        // Missing pictures are counted together; the first is named as an example.
        let missing: Vec<&(String, usize)> = notes.iter().filter(|n| n.0.contains(crate::shade::NOT_FOUND)).collect();
        if let Some(first) = missing.first() {
            let more = if missing.len() > 1 { format!(", and {} more", missing.len() - 1) } else { String::new() };
            warnings.push(format!("{}{more}; their materials are worked out as if those pictures were black", first.0));
        }
        for (note, count) in notes.iter().filter(|n| !n.0.contains(crate::shade::NOT_FOUND)) {
            warnings.push(format!("{count} of {} materials: {note}", model.materials.len()));
        }
        Ok((model, warnings))
    }
}

impl Blend {
    /// The bytes of a picture: packed inside the file, or read from the path it names.
    pub(crate) fn image_bytes(&self, address: u64) -> io::Result<Result<Vec<u8>, String>> {
        let Some(data) = self.block(address)? else { return Ok(Err("a picture's block is missing".to_string())) };
        let mut packed = if self.has("Image", "packedfile") { self.pointer(&data, "Image", "packedfile")? } else { 0 };
        if packed == 0 && self.has("Image", "packedfiles") {
            if let Some((_, first)) = self.list(&data, "Image", "packedfiles", "ImagePackedFile")?.first() {
                packed = self.pointer(first, "ImagePackedFile", "packedfile")?;
            }
        }
        if let Some(file) = self.block(packed)? {
            let size = self.int(&file, "PackedFile", "size")?.max(0) as usize;
            if let Some(bytes) = self.block(self.pointer(&file, "PackedFile", "data")?)? {
                return Ok(Ok(bytes[..size.min(bytes.len())].to_vec()));
            }
        }
        let stored = self.text(&data, "Image", if self.has("Image", "filepath") { "filepath" } else { "name" })?;
        if stored.is_empty() {
            return Ok(Err(format!("picture {} has no file", self.id_name(&data)?)));
        }
        // Two slashes at the start mean "beside this file".
        let path = match stored.strip_prefix("//") {
            Some(rest) => self.folder.join(rest.replace('\\', "/")),
            None => PathBuf::from(&stored),
        };
        let name = stored.rsplit(['/', '\\']).next().unwrap_or("");
        let tries = [path, self.folder.join("textures").join(name), self.folder.join(name)];
        for path in &tries {
            if let Ok(bytes) = std::fs::read(path) {
                return Ok(Ok(bytes));
            }
        }
        Ok(Err(format!("picture {stored} {}, also not in a textures folder beside the file", crate::shade::NOT_FOUND)))
    }

    /// The name of the colour space a picture is stored in, such as `sRGB` or `Non-Color`.
    pub(crate) fn image_space(&self, address: u64) -> io::Result<String> {
        let Some(data) = self.block(address)? else { return Ok(String::new()) };
        if !self.has("Image", "colorspace_settings") {
            return Ok(String::new());
        }
        let settings = self.bytes(&data, "Image", "colorspace_settings")?;
        self.text(settings, "ColorManagedColorspaceSettings", "name")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn a_matrix_scales_then_turns_then_moves() {
        // A quarter turn about Z, doubled along X, moved up by 3.
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let m = compose([0.0, 0.0, half, half], [2.0, 1.0, 1.0], [0.0, 0.0, 3.0]);
        assert!(close(point(&m, [1.0, 0.0, 0.0]), [0.0, 2.0, 3.0]));
        assert!(close(point(&m, [0.0, 1.0, 0.0]), [-1.0, 0.0, 3.0]));
    }

    #[test]
    fn angles_are_applied_in_the_order_the_mode_names() {
        let quarter = std::f32::consts::FRAC_PI_2;
        let turned = |mode: i32, v: [f32; 3]| point(&compose(euler([quarter, 0.0, quarter], mode), [1.0; 3], [0.0; 3]), v);
        // X first, then Z: +Y goes to +Z, which the turn about Z leaves alone.
        assert!(close(turned(1, [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]));
        // Z first, then X: +Y goes to -X, which the turn about X leaves alone.
        assert!(close(turned(6, [0.0, 1.0, 0.0]), [-1.0, 0.0, 0.0]));
    }

    #[test]
    fn a_file_that_is_not_a_blend_file_is_refused() {
        let path = std::env::temp_dir().join(format!("3dtocgf_not_blend_{}.blend", std::process::id()));
        std::fs::write(&path, b"not a blend file at all, just some text").unwrap();
        let result = Blend::open(&path);
        std::fs::remove_file(&path).unwrap();
        assert!(result.is_err());
    }
}
