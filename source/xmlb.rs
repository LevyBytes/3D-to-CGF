//! Binary XML ("CryXmlB"), the form material files and character definitions are stored in.
//!
//! Layout, all little-endian:
//!
//! ```text
//! 0    magic "CryXmlB\0"
//! 8    u32 file size
//! 12   u32 node table offset (44), u32 node count
//! 20   u32 attribute table offset, u32 attribute count
//! 28   u32 child table offset, u32 child count
//! 36   u32 string data offset, u32 string data size
//! 44   nodes, 28 bytes each: u32 tag, u32 content, u16 attribute count, u16 child count,
//!      i32 parent, i32 first attribute, i32 first child, i32 reserved
//! ..   child table: one i32 node index per child
//! ..   attributes, 8 bytes each: u32 key, u32 value
//! ..   string data: each text once, ended by a zero byte, in order of first use
//! ```
//!
//! Tags, contents, keys and values are offsets into the string data.

use std::collections::HashMap;

use crate::bytes::{Error, Reader, Result, Writer};

pub const MAGIC: &[u8; 8] = b"CryXmlB\0";
const HEADER: usize = 44;
const NODE: usize = 28;
const MAX_DEPTH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Element {
    pub tag: String,
    pub content: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
}

impl Element {
    pub fn attribute(&self, key: &str) -> Option<&str> {
        self.attributes.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    }

    pub fn child(&self, tag: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.tag.eq_ignore_ascii_case(tag))
    }

    /// This element and everything under it, parents first.
    pub fn walk(&self) -> Vec<&Element> {
        let mut out = vec![self];
        let mut next = 0;
        while next < out.len() {
            let e = out[next];
            out.extend(e.children.iter());
            next += 1;
        }
        out
    }
}

struct RawNode {
    tag: u32,
    content: u32,
    attribute_count: usize,
    child_count: usize,
    first_attribute: usize,
    first_child: usize,
}

struct Tables<'a> {
    nodes: Vec<RawNode>,
    children: Vec<usize>,
    attributes: Vec<(u32, u32)>,
    strings: &'a [u8],
    used: Vec<bool>,
}

impl Tables<'_> {
    fn text(&self, offset: u32) -> Result<String> {
        let rest = self
            .strings
            .get(offset as usize..)
            .ok_or_else(|| Error::new(offset as usize, "text offset is outside the string data"))?;
        let len = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| Error::new(offset as usize, "text has no ending zero byte"))?;
        std::str::from_utf8(&rest[..len])
            .map(str::to_string)
            .map_err(|_| Error::new(offset as usize, "text is not UTF-8"))
    }

    fn build(&mut self, index: usize, depth: usize) -> Result<Element> {
        if depth > MAX_DEPTH {
            return Err(Error::new(index, "elements are nested too deeply"));
        }
        if std::mem::replace(&mut self.used[index], true) {
            return Err(Error::new(index, "an element appears twice in the tree"));
        }
        let (tag, content, first_attribute, attribute_count, first_child, child_count) = {
            let n = &self.nodes[index];
            (n.tag, n.content, n.first_attribute, n.attribute_count, n.first_child, n.child_count)
        };
        let mut element = Element { tag: self.text(tag)?, content: self.text(content)?, ..Element::default() };
        let attributes = self
            .attributes
            .get(first_attribute..first_attribute + attribute_count)
            .ok_or_else(|| Error::new(index, "attributes pass the attribute table"))?
            .to_vec();
        for (key, value) in attributes {
            element.attributes.push((self.text(key)?, self.text(value)?));
        }
        let children = self
            .children
            .get(first_child..first_child + child_count)
            .ok_or_else(|| Error::new(index, "children pass the child table"))?
            .to_vec();
        for child in children {
            if child >= self.nodes.len() {
                return Err(Error::new(index, "a child index is outside the node table"));
            }
            element.children.push(self.build(child, depth + 1)?);
        }
        Ok(element)
    }
}

pub fn is_xmlb(data: &[u8]) -> bool {
    data.starts_with(MAGIC)
}

pub fn parse(data: &[u8]) -> Result<Element> {
    if !is_xmlb(data) {
        return Err(Error::new(0, "not a binary XML file"));
    }
    let mut r = Reader::new(data);
    r.bytes(8)?;
    let _size = r.u32()?;
    let node_at = r.u32()? as usize;
    let node_count = r.u32()? as usize;
    let attribute_at = r.u32()? as usize;
    let attribute_count = r.u32()? as usize;
    let child_at = r.u32()? as usize;
    let child_count = r.u32()? as usize;
    let string_at = r.u32()? as usize;
    let string_size = r.u32()? as usize;

    let table = |at: usize, count: usize, size: usize| -> Result<&[u8]> {
        count
            .checked_mul(size)
            .and_then(|len| at.checked_add(len).map(|end| (at, end)))
            .and_then(|(start, end)| data.get(start..end))
            .ok_or_else(|| Error::new(at, "a table is outside the file"))
    };
    let node_bytes = table(node_at, node_count, NODE)?;
    let child_bytes = table(child_at, child_count, 4)?;
    let attribute_bytes = table(attribute_at, attribute_count, 8)?;
    let strings = table(string_at, string_size, 1)?;
    if node_count == 0 {
        return Err(Error::new(16, "the file has no elements"));
    }

    let mut nodes = Vec::with_capacity(node_count);
    let mut r = Reader::new(node_bytes);
    for _ in 0..node_count {
        let tag = r.u32()?;
        let content = r.u32()?;
        let attribute_count = r.u16()? as usize;
        let child_count = r.u16()? as usize;
        let _parent = r.u32()?;
        let first_attribute = r.u32()? as usize;
        let first_child = r.u32()? as usize;
        let _reserved = r.u32()?;
        nodes.push(RawNode { tag, content, attribute_count, child_count, first_attribute, first_child });
    }
    let mut r = Reader::new(child_bytes);
    let mut children = Vec::with_capacity(child_count);
    for _ in 0..child_count {
        children.push(r.u32()? as usize);
    }
    let mut r = Reader::new(attribute_bytes);
    let mut attributes = Vec::with_capacity(attribute_count);
    for _ in 0..attribute_count {
        attributes.push((r.u32()?, r.u32()?));
    }
    let mut tables = Tables { used: vec![false; nodes.len()], nodes, children, attributes, strings };
    tables.build(0, 0)
}

#[derive(Default)]
struct Strings {
    data: Vec<u8>,
    seen: HashMap<String, u32>,
}

impl Strings {
    fn add(&mut self, text: &str) -> u32 {
        if let Some(&at) = self.seen.get(text) {
            return at;
        }
        let at = self.data.len() as u32;
        self.data.extend_from_slice(text.as_bytes());
        self.data.push(0);
        self.seen.insert(text.to_string(), at);
        at
    }
}

/// Write a tree as binary XML. Elements are numbered depth first, parents before children; texts are stored once, in the order they are first met.
pub fn write(root: &Element) -> Vec<u8> {
    // Number the elements depth first, each parent before its children.
    fn number<'a>(e: &'a Element, parent: i32, order: &mut Vec<(&'a Element, i32)>, kids: &mut Vec<Vec<u32>>) {
        let index = order.len();
        order.push((e, parent));
        kids.push(Vec::new());
        for c in &e.children {
            kids[index].push(order.len() as u32);
            number(c, index as i32, order, kids);
        }
    }
    let mut order: Vec<(&Element, i32)> = Vec::new();
    let mut kids: Vec<Vec<u32>> = Vec::new();
    number(root, -1, &mut order, &mut kids);

    let mut strings = Strings::default();
    let mut nodes = Writer::new();
    let mut children = Writer::new();
    let mut attributes = Writer::new();
    let (mut attribute_total, mut child_total) = (0u32, 0u32);
    for (i, (e, parent)) in order.iter().enumerate() {
        nodes.u32(strings.add(&e.tag));
        nodes.u32(strings.add(&e.content));
        nodes.u16(e.attributes.len() as u16);
        nodes.u16(e.children.len() as u16);
        nodes.u32(*parent as u32);
        nodes.u32(attribute_total);
        nodes.u32(child_total);
        nodes.u32(0);
        for (key, value) in &e.attributes {
            attributes.u32(strings.add(key));
            attributes.u32(strings.add(value));
        }
        for &c in &kids[i] {
            children.u32(c);
        }
        attribute_total += e.attributes.len() as u32;
        child_total += e.children.len() as u32;
    }

    let child_at = HEADER + nodes.out.len();
    let attribute_at = child_at + children.out.len();
    let string_at = attribute_at + attributes.out.len();
    let mut w = Writer::new();
    w.bytes(MAGIC);
    w.u32((string_at + strings.data.len()) as u32);
    w.u32(HEADER as u32);
    w.u32(order.len() as u32);
    w.u32(attribute_at as u32);
    w.u32(attribute_total);
    w.u32(child_at as u32);
    w.u32(child_total);
    w.u32(string_at as u32);
    w.u32(strings.data.len() as u32);
    w.bytes(&nodes.out);
    w.bytes(&children.out);
    w.bytes(&attributes.out);
    w.bytes(&strings.data);
    w.out
}

/// The tree as indented XML text, for reading.
pub fn to_text(root: &Element) -> String {
    fn escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }
    fn go(e: &Element, depth: usize, out: &mut String) {
        let pad = "  ".repeat(depth);
        out.push_str(&format!("{pad}<{}", e.tag));
        for (k, v) in &e.attributes {
            out.push_str(&format!(" {k}=\"{}\"", escape(v)));
        }
        if e.children.is_empty() && e.content.is_empty() {
            out.push_str(" />\n");
            return;
        }
        out.push('>');
        out.push_str(&escape(&e.content));
        if !e.children.is_empty() {
            out.push('\n');
            for c in &e.children {
                go(c, depth + 1, out);
            }
            out.push_str(&pad);
        }
        out.push_str(&format!("</{}>\n", e.tag));
    }
    let mut out = String::new();
    go(root, 0, &mut out);
    out
}

/// A tree from binary XML, or from XML text (as a material file written by hand or by a
/// script may be).
pub fn parse_any(data: &[u8]) -> Result<Element> {
    if is_xmlb(data) { parse(data) } else { parse_text(std::str::from_utf8(data).map_err(|_| Error::new(0, "neither binary XML nor UTF-8 text"))?) }
}

/// A tree from XML text: elements, attributes, text, comments, a declaration and the five
/// named entities, which is what material files and character definitions use.
pub fn parse_text(text: &str) -> Result<Element> {
    fn unescape(s: &str) -> String {
        s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
    }
    let text = text.trim_start_matches('\u{feff}');
    let b = text.as_bytes();
    let mut at = 0;
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    let bad = |at: usize, m: &str| Error::new(at, m.to_string());
    while at < b.len() {
        if b[at] != b'<' {
            let end = text[at..].find('<').map_or(b.len(), |n| at + n);
            let content = text[at..end].trim();
            if !content.is_empty() {
                let top = stack.last_mut().ok_or_else(|| bad(at, "text outside the root element"))?;
                top.content.push_str(&unescape(content));
            }
            at = end;
            continue;
        }
        if text[at..].starts_with("<!--") {
            at = text[at..].find("-->").map(|n| at + n + 3).ok_or_else(|| bad(at, "a comment is not closed"))?;
            continue;
        }
        if text[at..].starts_with("<?") || text[at..].starts_with("<!") {
            at = text[at..].find('>').map(|n| at + n + 1).ok_or_else(|| bad(at, "a declaration is not closed"))?;
            continue;
        }
        if text[at..].starts_with("</") {
            let end = text[at..].find('>').map(|n| at + n).ok_or_else(|| bad(at, "a closing tag is not closed"))?;
            let tag = text[at + 2..end].trim();
            let done = stack.pop().ok_or_else(|| bad(at, "a closing tag with nothing open"))?;
            if done.tag != tag {
                return Err(bad(at, &format!("</{tag}> closes <{}>", done.tag)));
            }
            match stack.last_mut() {
                Some(parent) => parent.children.push(done),
                None => root = Some(done),
            }
            at = end + 1;
            continue;
        }
        // An opening tag: its name, its attributes, and whether it closes itself.
        let mut p = at + 1;
        let name_end = text[p..].find(|c: char| c.is_whitespace() || c == '>' || c == '/').map_or(b.len(), |n| p + n);
        let mut element = Element { tag: text[p..name_end].to_string(), ..Element::default() };
        p = name_end;
        let closed = loop {
            while p < b.len() && (b[p] as char).is_whitespace() {
                p += 1;
            }
            match b.get(p) {
                None => return Err(bad(at, "a tag is not closed")),
                Some(b'>') => {
                    p += 1;
                    break false;
                }
                Some(b'/') if b.get(p + 1) == Some(&b'>') => {
                    p += 2;
                    break true;
                }
                _ => {
                    let eq = text[p..].find('=').map(|n| p + n).ok_or_else(|| bad(p, "an attribute has no value"))?;
                    let key = text[p..eq].trim().to_string();
                    let mut q = eq + 1;
                    while q < b.len() && (b[q] as char).is_whitespace() {
                        q += 1;
                    }
                    let quote = *b.get(q).ok_or_else(|| bad(q, "an attribute has no value"))?;
                    if quote != b'"' && quote != b'\'' {
                        return Err(bad(q, "an attribute value is not quoted"));
                    }
                    let close = text[q + 1..].find(quote as char).map(|n| q + 1 + n).ok_or_else(|| bad(q, "an attribute value is not closed"))?;
                    element.attributes.push((key, unescape(&text[q + 1..close])));
                    p = close + 1;
                }
            }
        };
        if closed {
            match stack.last_mut() {
                Some(parent) => parent.children.push(element),
                None => root = Some(element),
            }
        } else {
            stack.push(element);
        }
        at = p;
    }
    if let Some(open) = stack.last() {
        return Err(bad(b.len(), &format!("<{}> is not closed", open.tag)));
    }
    root.ok_or_else(|| bad(0, "no element"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Element {
        let leaf = |tag: &str, key: &str, value: &str| Element {
            tag: tag.to_string(),
            attributes: vec![(key.to_string(), value.to_string())],
            ..Element::default()
        };
        Element {
            tag: "Material".to_string(),
            attributes: vec![("Name".to_string(), "crate".to_string())],
            children: vec![
                Element { tag: "Textures".to_string(), children: vec![leaf("Texture", "File", "a.tif")], ..Element::default() },
                leaf("PublicParams", "Gloss", "0.5"),
            ],
            ..Element::default()
        }
    }

    #[test]
    fn written_tree_reads_back_the_same() {
        let tree = sample();
        let bytes = write(&tree);
        assert_eq!(parse(&bytes).unwrap(), tree);
        assert_eq!(u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize, bytes.len());
    }

    #[test]
    fn lookups_ignore_case() {
        let tree = sample();
        assert_eq!(tree.attribute("name"), Some("crate"));
        assert_eq!(tree.child("textures").unwrap().children[0].attribute("File"), Some("a.tif"));
        assert_eq!(tree.walk().len(), 4);
    }

    #[test]
    fn wrong_magic_is_refused() {
        assert!(parse(b"<Material />").is_err());
    }

    #[test]
    fn table_outside_the_file_is_refused() {
        let mut bytes = write(&sample());
        bytes[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn element_that_is_its_own_child_is_refused() {
        let mut bytes = write(&sample());
        let child_at = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]) as usize;
        bytes[child_at..child_at + 4].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn text_form_escapes_values() {
        let mut tree = sample();
        tree.attributes[0].1 = "a<b".to_string();
        assert!(to_text(&tree).contains("Name=\"a&lt;b\""));
    }

    #[test]
    fn xml_text_reads_as_the_same_tree() {
        let mut tree = sample();
        tree.attributes[0].1 = "a<b & 'c'".to_string();
        let text = format!("\u{feff}<?xml version=\"1.0\"?>\n<!-- made by hand -->\n{}", to_text(&tree));
        assert_eq!(parse_text(&text).unwrap(), tree);
        assert_eq!(parse_any(text.as_bytes()).unwrap(), tree);
        assert_eq!(parse_any(&write(&tree)).unwrap(), tree);
        assert_eq!(parse_text("<a x='1'><b>hi</b></a>").unwrap().children[0].content, "hi");
        assert!(parse_text("<a><b></a>").is_err());
        assert!(parse_text("<a>").is_err());
    }
}
