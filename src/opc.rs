//! Open Packaging Conventions: parts, content types and relationships.
//!
//! A [`Package`] keeps every ZIP entry of the source file. Parts that are not
//! modified are written back with their original compressed bytes, so opening
//! and saving a file never alters content we do not understand.

use crate::xml::{self, Document, Element, NS_CT, NS_PKG_RELS};
use crate::zip::{ZipReader, ZipWriter};
use crate::Error;

pub const RT_OFFICE_DOC: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
pub const RT_OFFICE_DOC_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument";
pub const RT_BASE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
pub const RT_CORE: &str = "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";

/// Normalise a relationship type: strict URIs become transitional, and the
/// common prefix is stripped so callers can compare with short names such as
/// `"styles"` or `"image"`.
pub fn rel_kind(t: &str) -> &str {
    if let Some(s) = t.strip_prefix(RT_BASE) {
        return s;
    }
    if let Some(s) = t.strip_prefix("http://purl.oclc.org/ooxml/officeDocument/relationships/") {
        return s;
    }
    if let Some(s) = t.strip_prefix("http://schemas.microsoft.com/office/2011/relationships/") {
        return s;
    }
    t
}

#[derive(Clone, Debug)]
enum Data {
    /// Compressed bytes copied from the source archive.
    Raw { method: u16, crc: u32, size: u64, raw: Vec<u8> },
    /// New or modified content.
    Bytes(Vec<u8>),
}

#[derive(Clone, Debug)]
struct Part {
    name: String,
    data: Data,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rel {
    pub id: String,
    pub rel_type: String,
    pub target: String,
    pub external: bool,
}

impl Rel {
    pub fn kind(&self) -> &str {
        rel_kind(&self.rel_type)
    }
}

#[derive(Clone, Debug, Default)]
pub struct ContentTypes {
    pub defaults: Vec<(String, String)>,
    pub overrides: Vec<(String, String)>,
}

impl ContentTypes {
    fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let doc = Document::parse_bytes(bytes)?;
        let mut ct = ContentTypes::default();
        for e in doc.root.elements() {
            match e.local() {
                "Default" => {
                    if let (Some(x), Some(c)) = (e.attr("Extension"), e.attr("ContentType")) {
                        ct.defaults.push((x.to_ascii_lowercase(), c.to_string()));
                    }
                }
                "Override" => {
                    if let (Some(p), Some(c)) = (e.attr("PartName"), e.attr("ContentType")) {
                        ct.overrides.push((p.trim_start_matches('/').to_string(), c.to_string()));
                    }
                }
                _ => {}
            }
        }
        Ok(ct)
    }

    fn to_xml(&self) -> Vec<u8> {
        let mut w = xml::Writer::new();
        w.open("Types", &[("xmlns", NS_CT)]);
        for (x, c) in &self.defaults {
            w.empty("Default", &[("Extension", x), ("ContentType", c)]);
        }
        for (p, c) in &self.overrides {
            let pn = format!("/{p}");
            w.empty("Override", &[("PartName", &pn), ("ContentType", c)]);
        }
        w.close("Types");
        w.finish()
    }

    pub fn get(&self, part: &str) -> Option<&str> {
        let part = part.trim_start_matches('/');
        if let Some((_, c)) = self.overrides.iter().find(|(p, _)| p.eq_ignore_ascii_case(part)) {
            return Some(c);
        }
        let ext = part.rsplit('.').next()?.to_ascii_lowercase();
        self.defaults.iter().find(|(x, _)| *x == ext).map(|(_, c)| c.as_str())
    }
}

#[derive(Clone, Debug)]
pub struct Package {
    parts: Vec<Part>,
    pub content_types: ContentTypes,
    ct_dirty: bool,
}

/// The directory of a part name (`word/document.xml` -> `word`).
pub fn part_dir(part: &str) -> &str {
    match part.rfind('/') {
        Some(i) => &part[..i],
        None => "",
    }
}

/// Resolve a relationship target relative to its source part.
pub fn resolve_target(source: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return normalize(abs);
    }
    let dir = part_dir(source);
    if dir.is_empty() {
        normalize(target)
    } else {
        normalize(&format!("{dir}/{target}"))
    }
}

fn normalize(p: &str) -> String {
    let p = percent_decode(p);
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Relative path from the directory of `source` to `target` (both part names).
pub fn relative_target(source: &str, target: &str) -> String {
    let from: Vec<&str> = part_dir(source).split('/').filter(|s| !s.is_empty()).collect();
    let to: Vec<&str> = target.split('/').collect();
    let mut common = 0;
    while common < from.len() && common + 1 < to.len() && from[common] == to[common] {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from.len() {
        parts.push("..".into());
    }
    for t in &to[common..] {
        parts.push((*t).to_string());
    }
    parts.join("/")
}

/// The relationships part for a source part (`word/document.xml` -> `word/_rels/document.xml.rels`).
pub fn rels_name(source: &str) -> String {
    if source.is_empty() {
        return "_rels/.rels".into();
    }
    let dir = part_dir(source);
    let file = &source[dir.len()..].trim_start_matches('/');
    if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    }
}

pub fn parse_rels(bytes: &[u8]) -> Result<Vec<Rel>, Error> {
    let doc = Document::parse_bytes(bytes)?;
    let mut v = Vec::new();
    for e in doc.root.elements() {
        if e.local() == "Relationship" {
            v.push(Rel {
                id: e.attr("Id").unwrap_or("").to_string(),
                rel_type: e.attr("Type").unwrap_or("").to_string(),
                target: e.attr("Target").unwrap_or("").to_string(),
                external: e.attr("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External")),
            });
        }
    }
    Ok(v)
}

pub fn rels_xml(rels: &[Rel]) -> Vec<u8> {
    let mut w = xml::Writer::new();
    w.open("Relationships", &[("xmlns", NS_PKG_RELS)]);
    for r in rels {
        if r.external {
            w.empty("Relationship", &[("Id", &r.id), ("Type", &r.rel_type), ("Target", &r.target), ("TargetMode", "External")]);
        } else {
            w.empty("Relationship", &[("Id", &r.id), ("Type", &r.rel_type), ("Target", &r.target)]);
        }
    }
    w.close("Relationships");
    w.finish()
}

impl Package {
    /// An empty package (used when creating new documents).
    pub fn new() -> Package {
        let mut p = Package { parts: Vec::new(), content_types: ContentTypes::default(), ct_dirty: true };
        p.content_types.defaults.push(("rels".into(), "application/vnd.openxmlformats-package.relationships+xml".into()));
        p.content_types.defaults.push(("xml".into(), "application/xml".into()));
        p
    }

    pub fn open(bytes: &[u8]) -> Result<Package, Error> {
        let zip = ZipReader::new(bytes)?;
        let mut parts = Vec::with_capacity(zip.entries.len());
        let mut ct = None;
        for e in &zip.entries {
            if e.name == "[Content_Types].xml" {
                ct = Some(ContentTypes::parse(&zip.read(e)?)?);
                continue;
            }
            parts.push(Part {
                name: e.name.clone(),
                data: Data::Raw { method: e.method, crc: e.crc, size: e.size, raw: zip.raw(e).to_vec() },
            });
        }
        let content_types = ct.ok_or_else(|| Error::new("not an Office Open XML package: [Content_Types].xml is missing"))?;
        Ok(Package { parts, content_types, ct_dirty: false })
    }

    pub fn part_names(&self) -> impl Iterator<Item = &str> {
        self.parts.iter().map(|p| p.name.as_str())
    }

    fn index(&self, name: &str) -> Option<usize> {
        let name = name.trim_start_matches('/');
        self.parts.iter().position(|p| p.name == name)
            .or_else(|| self.parts.iter().position(|p| p.name.eq_ignore_ascii_case(name)))
    }

    pub fn has(&self, name: &str) -> bool {
        self.index(name).is_some()
    }

    /// Whether a part has been modified since the package was opened.
    pub fn is_modified(&self, name: &str) -> bool {
        self.index(name).is_some_and(|i| matches!(self.parts[i].data, Data::Bytes(_)))
    }

    pub fn read(&self, name: &str) -> Result<Vec<u8>, Error> {
        let i = self.index(name).ok_or_else(|| Error::new(format!("package part not found: {name}")))?;
        match &self.parts[i].data {
            Data::Bytes(b) => Ok(b.clone()),
            Data::Raw { method, crc, size, raw } => {
                let out = match method {
                    0 => raw.clone(),
                    8 => crate::zip::inflate(raw, (*size as usize).clamp(1, crate::zip::MAX_ENTRY))?,
                    m => return Err(Error::new(format!("unsupported zip method {m} in {name}"))),
                };
                if crate::zip::crc32(&out) != *crc {
                    return Err(Error::new(format!("CRC mismatch in part {name}")));
                }
                Ok(out)
            }
        }
    }

    pub fn read_xml(&self, name: &str) -> Result<Document, Error> {
        Document::parse_bytes(&self.read(name)?)
    }

    /// Insert or replace a part.
    pub fn write(&mut self, name: &str, data: Vec<u8>) {
        let name = name.trim_start_matches('/');
        match self.index(name) {
            Some(i) => self.parts[i].data = Data::Bytes(data),
            None => self.parts.push(Part { name: name.to_string(), data: Data::Bytes(data) }),
        }
    }

    pub fn write_xml(&mut self, name: &str, doc: &Document) {
        self.write(name, doc.to_bytes());
    }

    pub fn remove(&mut self, name: &str) {
        if let Some(i) = self.index(name) {
            self.parts.remove(i);
        }
        let n = name.trim_start_matches('/').to_string();
        let before = self.content_types.overrides.len();
        self.content_types.overrides.retain(|(p, _)| !p.eq_ignore_ascii_case(&n));
        if before != self.content_types.overrides.len() {
            self.ct_dirty = true;
        }
    }

    pub fn content_type(&self, name: &str) -> Option<&str> {
        self.content_types.get(name)
    }

    pub fn set_content_type(&mut self, name: &str, ct: &str) {
        let n = name.trim_start_matches('/').to_string();
        if let Some(o) = self.content_types.overrides.iter_mut().find(|(p, _)| p.eq_ignore_ascii_case(&n)) {
            if o.1 != ct {
                o.1 = ct.to_string();
                self.ct_dirty = true;
            }
        } else {
            self.content_types.overrides.push((n, ct.to_string()));
            self.ct_dirty = true;
        }
    }

    pub fn ensure_default(&mut self, ext: &str, ct: &str) {
        let ext = ext.to_ascii_lowercase();
        if !self.content_types.defaults.iter().any(|(x, _)| *x == ext) {
            self.content_types.defaults.push((ext, ct.to_string()));
            self.ct_dirty = true;
        }
    }

    /// Relationships of a source part ("" for the package root).
    pub fn rels(&self, source: &str) -> Vec<Rel> {
        let rn = rels_name(source);
        match self.read(&rn) {
            Ok(b) => parse_rels(&b).unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }

    pub fn set_rels(&mut self, source: &str, rels: &[Rel]) {
        self.write(&rels_name(source), rels_xml(rels));
    }

    /// Add a relationship and return its id. Reuses an identical existing one.
    pub fn add_rel(&mut self, source: &str, rel_type: &str, target: &str, external: bool) -> String {
        let mut rels = self.rels(source);
        if let Some(r) = rels.iter().find(|r| r.rel_type == rel_type && r.target == target && r.external == external) {
            return r.id.clone();
        }
        let mut n = rels.len() + 1;
        let id = loop {
            let id = format!("rId{n}");
            if !rels.iter().any(|r| r.id == id) {
                break id;
            }
            n += 1;
        };
        rels.push(Rel { id: id.clone(), rel_type: rel_type.to_string(), target: target.to_string(), external });
        self.set_rels(source, &rels);
        id
    }

    /// Resolved part name of the target of relationship `id` from `source`.
    pub fn rel_target(&self, source: &str, id: &str) -> Option<String> {
        self.rels(source).into_iter().find(|r| r.id == id).map(|r| {
            if r.external {
                r.target
            } else {
                resolve_target(source, &r.target)
            }
        })
    }

    /// First relationship of the given kind (short name such as `"styles"`).
    pub fn rel_by_kind(&self, source: &str, kind: &str) -> Option<String> {
        self.rels(source)
            .into_iter()
            .find(|r| r.kind() == kind && !r.external)
            .map(|r| resolve_target(source, &r.target))
    }

    /// The main document part (target of the root officeDocument relationship).
    pub fn main_part(&self) -> Option<String> {
        self.rels("")
            .into_iter()
            .find(|r| r.rel_type == RT_OFFICE_DOC || r.rel_type == RT_OFFICE_DOC_STRICT)
            .map(|r| resolve_target("", &r.target))
    }

    /// A free part name like `word/media/image{n}.png`.
    pub fn unique_name(&self, prefix: &str, ext: &str) -> String {
        let mut n = 1;
        loop {
            let name = format!("{prefix}{n}.{ext}");
            if !self.has(&name) {
                return name;
            }
            n += 1;
        }
    }

    /// Serialise. Unmodified parts keep their original compressed bytes.
    pub fn save(&self) -> Vec<u8> {
        let mut w = ZipWriter::new();
        w.add("[Content_Types].xml", &self.content_types.to_xml());
        for p in &self.parts {
            match &p.data {
                Data::Raw { method, crc, size, raw } => w.add_raw(&p.name, *method, *crc, *size, raw),
                Data::Bytes(b) => {
                    if is_precompressed(&p.name) {
                        w.add_stored(&p.name, b)
                    } else {
                        w.add(&p.name, b)
                    }
                }
            }
        }
        w.finish()
    }

    /// True when [Content_Types].xml changed (the rest is tracked per part).
    pub fn content_types_dirty(&self) -> bool {
        self.ct_dirty
    }
}

impl Default for Package {
    fn default() -> Self {
        Package::new()
    }
}

fn is_precompressed(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".zip", ".docx", ".xlsx", ".pptx", ".mp4", ".mp3"].iter().any(|x| n.ends_with(x))
}

/// What kind of OOXML document a package holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Word,
    Excel,
    PowerPoint,
}

impl Package {
    pub fn kind(&self) -> Option<Kind> {
        let main = self.main_part()?;
        let ct = self.content_type(&main).unwrap_or("");
        if ct.contains("wordprocessingml") {
            Some(Kind::Word)
        } else if ct.contains("spreadsheetml") || ct.contains("ms-excel") {
            Some(Kind::Excel)
        } else if ct.contains("presentationml") {
            Some(Kind::PowerPoint)
        } else {
            None
        }
    }
}

/// Fixed core properties so generated files are reproducible.
pub fn core_props_xml(title: &str, creator: &str) -> Vec<u8> {
    let mut w = xml::Writer::new();
    w.open(
        "cp:coreProperties",
        &[
            ("xmlns:cp", "http://schemas.openxmlformats.org/package/2006/metadata/core-properties"),
            ("xmlns:dc", "http://purl.org/dc/elements/1.1/"),
            ("xmlns:dcterms", "http://purl.org/dc/terms/"),
            ("xmlns:dcmitype", "http://purl.org/dc/dcmitype/"),
            ("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance"),
        ],
    );
    if !title.is_empty() {
        w.leaf("dc:title", &[], title);
    }
    if !creator.is_empty() {
        w.leaf("dc:creator", &[], creator);
    }
    w.leaf("dcterms:created", &[("xsi:type", "dcterms:W3CDTF")], "2000-01-01T00:00:00Z");
    w.leaf("dcterms:modified", &[("xsi:type", "dcterms:W3CDTF")], "2000-01-01T00:00:00Z");
    w.close("cp:coreProperties");
    w.finish()
}

/// Find the first element with the given local name in an element's subtree,
/// ignoring namespaces (helper for loosely structured parts).
pub fn find_local<'a>(e: &'a Element, name: &str) -> Option<&'a Element> {
    for c in e.elements() {
        if c.local() == name {
            return Some(c);
        }
        if let Some(f) = find_local(c, name) {
            return Some(f);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_resolution() {
        assert_eq!(resolve_target("word/document.xml", "media/image1.png"), "word/media/image1.png");
        assert_eq!(resolve_target("xl/worksheets/sheet1.xml", "../drawings/drawing1.xml"), "xl/drawings/drawing1.xml");
        assert_eq!(resolve_target("", "word/document.xml"), "word/document.xml");
        assert_eq!(resolve_target("ppt/slides/slide1.xml", "/ppt/media/a%20b.png"), "ppt/media/a b.png");
        assert_eq!(relative_target("xl/worksheets/sheet1.xml", "xl/drawings/drawing1.xml"), "../drawings/drawing1.xml");
        assert_eq!(relative_target("word/document.xml", "word/media/image1.png"), "media/image1.png");
        assert_eq!(relative_target("", "word/document.xml"), "word/document.xml");
        assert_eq!(rels_name("word/document.xml"), "word/_rels/document.xml.rels");
        assert_eq!(rels_name(""), "_rels/.rels");
    }

    #[test]
    fn untouched_parts_survive_byte_for_byte() {
        let mut p = Package::new();
        p.write("a/unknown.bin", vec![1, 2, 3, 4, 5]);
        p.write("a/b.xml", b"<x/>".to_vec());
        p.set_content_type("a/b.xml", "application/x-test+xml");
        let bytes = p.save();
        let mut q = Package::open(&bytes).unwrap();
        q.write("a/b.xml", b"<y/>".to_vec());
        let bytes2 = q.save();
        let r = Package::open(&bytes2).unwrap();
        assert_eq!(r.read("a/unknown.bin").unwrap(), vec![1, 2, 3, 4, 5]);
        assert_eq!(r.read("a/b.xml").unwrap(), b"<y/>".to_vec());
        assert_eq!(r.content_type("a/b.xml"), Some("application/x-test+xml"));
        // The raw zip bytes of the untouched entry are identical.
        let z1 = ZipReader::new(&bytes).unwrap();
        let z2 = ZipReader::new(&bytes2).unwrap();
        let e1 = z1.find("a/unknown.bin").unwrap();
        let e2 = z2.find("a/unknown.bin").unwrap();
        assert_eq!(z1.raw(e1), z2.raw(e2));
    }

    #[test]
    fn rels_add_and_lookup() {
        let mut p = Package::new();
        let id = p.add_rel("", RT_OFFICE_DOC, "word/document.xml", false);
        assert_eq!(id, "rId1");
        assert_eq!(p.add_rel("", RT_OFFICE_DOC, "word/document.xml", false), "rId1");
        assert_eq!(p.main_part().as_deref(), Some("word/document.xml"));
        let id2 = p.add_rel("word/document.xml", &format!("{RT_BASE}hyperlink"), "https://x.y", true);
        assert_eq!(p.rel_target("word/document.xml", &id2).as_deref(), Some("https://x.y"));
    }
}
