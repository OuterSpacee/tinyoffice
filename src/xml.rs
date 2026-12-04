//! Small XML pull parser, namespace-aware DOM and writer.
//!
//! The pull parser reports byte offsets so callers can splice new XML into an
//! existing document and leave every other byte untouched. The DOM keeps
//! everything it does not understand (comments, processing instructions,
//! unknown elements and attributes) so that a parse/serialize cycle preserves
//! content. Custom DTD entities are never expanded.

use crate::Error;
use std::borrow::Cow;
use std::rc::Rc;

// ---------------------------------------------------------------- namespaces

pub const NS_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const NS_S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub const NS_P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
pub const NS_WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub const NS_PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
pub const NS_C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
pub const NS_MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
pub const NS_PKG_RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub const NS_CT: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
pub const NS_XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
pub const NS_V: &str = "urn:schemas-microsoft-com:vml";

/// Map ISO strict namespaces onto their transitional equivalents so the rest of
/// the code only has to know one URI per vocabulary.
pub fn canonical_ns(uri: &str) -> &str {
    match uri {
        "http://purl.oclc.org/ooxml/wordprocessingml/main" => NS_W,
        "http://purl.oclc.org/ooxml/spreadsheetml/main" => NS_S,
        "http://purl.oclc.org/ooxml/officeDocument/relationships" => NS_R,
        "http://purl.oclc.org/ooxml/drawingml/main" => NS_A,
        "http://purl.oclc.org/ooxml/presentationml/main" => NS_P,
        "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing" => NS_WP,
        "http://purl.oclc.org/ooxml/drawingml/picture" => NS_PIC,
        "http://purl.oclc.org/ooxml/drawingml/chart" => NS_C,
        "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing" => NS_XDR,
        other => other,
    }
}

// ---------------------------------------------------------------- escaping

pub fn unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = match rest.find(';') {
            Some(e) if e <= 12 => e,
            _ => {
                out.push('&');
                rest = &rest[1..];
                continue;
            }
        };
        let ent = &rest[1..end];
        let rep = match ent {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match rep {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Escape character data. Characters not allowed in XML 1.0 are dropped.
pub fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
}

/// Escape an attribute value (double-quoted).
pub fn escape_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    escape_attr(s, &mut o);
    o
}

/// Decode bytes into text: UTF-8 (with or without BOM) or UTF-16 with BOM.
pub fn decode(bytes: &[u8]) -> Result<Cow<'_, str>, Error> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(&bytes[3..]).map(Cow::Borrowed).map_err(|_| Error::new("xml: invalid UTF-8"));
    }
    if bytes.len() >= 2 && (bytes[..2] == [0xFF, 0xFE] || bytes[..2] == [0xFE, 0xFF]) {
        let le = bytes[0] == 0xFF;
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        let s = String::from_utf16(&units).map_err(|_| Error::new("xml: invalid UTF-16"))?;
        let s = s.replacen("encoding=\"UTF-16\"", "encoding=\"UTF-8\"", 1).replacen("encoding=\"utf-16\"", "encoding=\"UTF-8\"", 1);
        return Ok(Cow::Owned(s));
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Ok(Cow::Borrowed(s)),
        Err(_) => Ok(Cow::Owned(String::from_utf8_lossy(bytes).into_owned())),
    }
}

// ---------------------------------------------------------------- pull parser

#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    /// Start tag. `attrs` is the raw attribute text; iterate it with [`attrs`].
    Start { name: &'a str, attrs: &'a str, empty: bool },
    End { name: &'a str },
    Text(&'a str),
    CData(&'a str),
    Comment(&'a str),
    Pi(&'a str),
    Doctype(&'a str),
    Eof,
}

pub struct Reader<'a> {
    src: &'a str,
    pub pos: usize,
    /// Byte offset where the most recent event started.
    pub start: usize,
}

impl<'a> Reader<'a> {
    pub fn new(src: &'a str) -> Self {
        Reader { src, pos: 0, start: 0 }
    }

    pub fn src(&self) -> &'a str {
        self.src
    }

    fn err(&self, msg: &str) -> Error {
        Error::new(format!("xml: {msg} at byte {}", self.pos))
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Event<'a>, Error> {
        let s = self.src;
        let b = s.as_bytes();
        self.start = self.pos;
        if self.pos >= b.len() {
            return Ok(Event::Eof);
        }
        if b[self.pos] != b'<' {
            let end = memchr(b'<', &b[self.pos..]).map(|i| self.pos + i).unwrap_or(b.len());
            let t = &s[self.pos..end];
            self.pos = end;
            return Ok(Event::Text(t));
        }
        let rest = &s[self.pos..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").ok_or_else(|| self.err("unterminated comment"))?;
            self.pos += end + 3;
            return Ok(Event::Comment(&rest[4..end]));
        }
        if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>").ok_or_else(|| self.err("unterminated CDATA"))?;
            self.pos += end + 3;
            return Ok(Event::CData(&rest[9..end]));
        }
        if rest.starts_with("<?") {
            let end = rest.find("?>").ok_or_else(|| self.err("unterminated processing instruction"))?;
            self.pos += end + 2;
            return Ok(Event::Pi(&rest[2..end]));
        }
        if rest.starts_with("<!") {
            // DOCTYPE, possibly with an internal subset in brackets.
            let mut depth = 0i32;
            let mut end = None;
            for (i, c) in rest.bytes().enumerate().skip(2) {
                match c {
                    b'[' => depth += 1,
                    b']' => depth -= 1,
                    b'>' if depth <= 0 => {
                        end = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
            let end = end.ok_or_else(|| self.err("unterminated DOCTYPE"))?;
            self.pos += end + 1;
            return Ok(Event::Doctype(&rest[2..end]));
        }
        if rest.starts_with("</") {
            let end = rest.find('>').ok_or_else(|| self.err("unterminated end tag"))?;
            let name = rest[2..end].trim();
            self.pos += end + 1;
            return Ok(Event::End { name });
        }
        // Start tag: find the closing '>' outside quoted attribute values.
        let rb = rest.as_bytes();
        let mut i = 1;
        let mut quote = 0u8;
        let mut end = None;
        while i < rb.len() {
            let c = rb[i];
            if quote != 0 {
                if c == quote {
                    quote = 0;
                }
            } else if c == b'"' || c == b'\'' {
                quote = c;
            } else if c == b'>' {
                end = Some(i);
                break;
            }
            i += 1;
        }
        let end = end.ok_or_else(|| self.err("unterminated start tag"))?;
        let mut inner = &rest[1..end];
        let empty = inner.ends_with('/');
        if empty {
            inner = &inner[..inner.len() - 1];
        }
        let name_end = inner.find(|c: char| c.is_ascii_whitespace()).unwrap_or(inner.len());
        let name = &inner[..name_end];
        if name.is_empty() {
            return Err(self.err("empty element name"));
        }
        self.pos += end + 1;
        Ok(Event::Start { name, attrs: &inner[name_end..], empty })
    }

    /// Skip to the end of the element whose start tag was just read.
    pub fn skip_element(&mut self) -> Result<(), Error> {
        let mut depth = 1usize;
        loop {
            match self.next()? {
                Event::Start { empty: false, .. } => depth += 1,
                Event::End { .. } => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                Event::Eof => return Err(self.err("unexpected end of document")),
                _ => {}
            }
        }
    }

    /// Collect the text content of the element whose start tag was just read.
    pub fn read_text(&mut self) -> Result<String, Error> {
        let mut out = String::new();
        let mut depth = 1usize;
        loop {
            match self.next()? {
                Event::Start { empty: false, .. } => depth += 1,
                Event::End { .. } => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                }
                Event::Text(t) => out.push_str(&unescape(t)),
                Event::CData(t) => out.push_str(t),
                Event::Eof => return Err(self.err("unexpected end of document")),
                _ => {}
            }
        }
    }
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}

/// Iterate `(raw_name, unescaped_value)` pairs of a raw attribute string.
pub fn attrs(raw: &str) -> AttrIter<'_> {
    AttrIter { s: raw }
}

pub struct AttrIter<'a> {
    s: &'a str,
}

impl<'a> Iterator for AttrIter<'a> {
    type Item = (&'a str, Cow<'a, str>);
    fn next(&mut self) -> Option<Self::Item> {
        let s = self.s.trim_start();
        if s.is_empty() {
            return None;
        }
        let eq = s.find('=')?;
        let name = s[..eq].trim();
        let after = s[eq + 1..].trim_start();
        let q = after.chars().next()?;
        if q != '"' && q != '\'' {
            self.s = "";
            return None;
        }
        let close = after[1..].find(q)?;
        let val = &after[1..1 + close];
        self.s = &after[close + 2..];
        Some((name, unescape(val)))
    }
}

/// Find one attribute by raw name (e.g. `r:id`) or by local name when `name` has no prefix.
pub fn attr<'a>(raw: &'a str, name: &str) -> Option<Cow<'a, str>> {
    attrs(raw).find(|(n, _)| *n == name).map(|(_, v)| v)
}

/// Local part of a qualified name.
pub fn local(name: &str) -> &str {
    match name.rfind(':') {
        Some(i) => &name[i + 1..],
        None => name,
    }
}

pub fn prefix(name: &str) -> &str {
    match name.find(':') {
        Some(i) => &name[..i],
        None => "",
    }
}

// ---------------------------------------------------------------- DOM

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Element(Element),
    Text(String),
    CData(String),
    Comment(String),
    Pi(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attr {
    pub name: String,
    pub ns: Option<Rc<str>>,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// Raw qualified name as written in the document.
    pub name: String,
    /// Resolved (canonical) namespace URI.
    pub ns: Option<Rc<str>>,
    pub attrs: Vec<Attr>,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug)]
pub struct Document {
    /// Everything before the root element, verbatim (XML declaration etc.).
    pub prolog: String,
    pub root: Element,
}

type Scope = Vec<(String, Rc<str>)>;

fn resolve(scope: &Scope, prefix: &str) -> Option<Rc<str>> {
    scope.iter().rev().find(|(p, _)| p == prefix).map(|(_, u)| u.clone())
}

impl Document {
    pub fn parse(src: &str) -> Result<Document, Error> {
        let mut r = Reader::new(src);
        let mut prolog = String::new();
        let mut scope: Scope = vec![
            ("xml".into(), Rc::from("http://www.w3.org/XML/1998/namespace")),
        ];
        loop {
            let start = r.pos;
            match r.next()? {
                Event::Start { name, attrs, empty } => {
                    let root = parse_element(&mut r, &mut scope, name, attrs, empty)?;
                    return Ok(Document { prolog, root });
                }
                Event::Eof => return Err(Error::new("xml: no root element")),
                Event::End { .. } => return Err(Error::new("xml: unexpected end tag before root")),
                _ => prolog.push_str(&src[start..r.pos]),
            }
        }
    }

    pub fn parse_bytes(bytes: &[u8]) -> Result<Document, Error> {
        let s = decode(bytes)?;
        Document::parse(&s)
    }

    #[allow(clippy::inherent_to_string)]
    pub fn to_string(&self) -> String {
        let mut out = String::with_capacity(4096);
        if self.prolog.is_empty() {
            out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        } else {
            out.push_str(&self.prolog);
        }
        self.root.write(&mut out);
        out
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.to_string().into_bytes()
    }
}

fn parse_element(r: &mut Reader, scope: &mut Scope, name: &str, raw_attrs: &str, empty: bool) -> Result<Element, Error> {
    let scope_len = scope.len();
    let mut attrs_v = Vec::new();
    for (n, v) in attrs(raw_attrs) {
        if n == "xmlns" {
            scope.push((String::new(), Rc::from(canonical_ns(&v))));
        } else if let Some(p) = n.strip_prefix("xmlns:") {
            scope.push((p.to_string(), Rc::from(canonical_ns(&v))));
        }
        attrs_v.push(Attr { name: n.to_string(), ns: None, value: v.into_owned() });
    }
    for a in attrs_v.iter_mut() {
        let p = prefix(&a.name);
        if !p.is_empty() && p != "xmlns" {
            a.ns = resolve(scope, p);
        }
    }
    let ns = resolve(scope, prefix(name));
    let mut el = Element { name: name.to_string(), ns, attrs: attrs_v, children: Vec::new() };
    if !empty {
        loop {
            match r.next()? {
                Event::Start { name, attrs, empty } => {
                    let child = parse_element(r, scope, name, attrs, empty)?;
                    el.children.push(Node::Element(child));
                }
                Event::End { name: end } => {
                    if end != el.name {
                        return Err(Error::new(format!("xml: mismatched end tag </{end}> for <{}>", el.name)));
                    }
                    break;
                }
                Event::Text(t) => el.children.push(Node::Text(unescape(t).into_owned())),
                Event::CData(t) => el.children.push(Node::CData(t.to_string())),
                Event::Comment(t) => el.children.push(Node::Comment(t.to_string())),
                Event::Pi(t) => el.children.push(Node::Pi(t.to_string())),
                Event::Doctype(_) => {}
                Event::Eof => return Err(Error::new(format!("xml: unexpected end of document inside <{}>", el.name))),
            }
        }
    }
    scope.truncate(scope_len);
    Ok(el)
}

impl Element {
    /// Create an element. Its namespace is inherited from `like` when given.
    pub fn new(name: &str) -> Element {
        Element { name: name.to_string(), ns: None, attrs: Vec::new(), children: Vec::new() }
    }

    /// Create an element with a namespace (used when inserting into an existing tree).
    pub fn new_ns(name: &str, ns: &str) -> Element {
        Element { name: name.to_string(), ns: Some(Rc::from(ns)), attrs: Vec::new(), children: Vec::new() }
    }

    pub fn local(&self) -> &str {
        local(&self.name)
    }

    pub fn is(&self, ns: &str, local_name: &str) -> bool {
        self.local() == local_name && self.ns.as_deref() == Some(ns)
    }

    /// Attribute by local name with no namespace (the common unprefixed case).
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.name == name).map(|a| a.value.as_str())
    }

    /// Attribute by namespace and local name (`w:val`, `r:id` ...).
    pub fn attr_ns(&self, ns: &str, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.ns.as_deref() == Some(ns) && local(&a.name) == name)
            .map(|a| a.value.as_str())
    }

    /// `w:val`-style lookup that also accepts an unprefixed attribute.
    pub fn attr_any(&self, ns: &str, name: &str) -> Option<&str> {
        self.attr_ns(ns, name).or_else(|| self.attr(name))
    }

    pub fn set_attr(&mut self, name: &str, value: &str) {
        if let Some(a) = self.attrs.iter_mut().find(|a| a.name == name) {
            a.value = value.to_string();
        } else {
            self.attrs.push(Attr { name: name.to_string(), ns: None, value: value.to_string() });
        }
    }

    pub fn remove_attr(&mut self, name: &str) {
        self.attrs.retain(|a| a.name != name);
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
    }

    pub fn elements_mut(&mut self) -> impl Iterator<Item = &mut Element> {
        self.children.iter_mut().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
    }

    pub fn child(&self, ns: &str, local_name: &str) -> Option<&Element> {
        self.elements().find(|e| e.is(ns, local_name))
    }

    pub fn child_mut(&mut self, ns: &str, local_name: &str) -> Option<&mut Element> {
        self.elements_mut().find(|e| e.is(ns, local_name))
    }

    pub fn children_named<'s>(&'s self, ns: &'s str, local_name: &'s str) -> impl Iterator<Item = &'s Element> + 's {
        self.elements().filter(move |e| e.is(ns, local_name))
    }

    /// First descendant (depth-first) with the given name.
    pub fn find(&self, ns: &str, local_name: &str) -> Option<&Element> {
        for e in self.elements() {
            if e.is(ns, local_name) {
                return Some(e);
            }
            if let Some(f) = e.find(ns, local_name) {
                return Some(f);
            }
        }
        None
    }

    /// All descendants with the given name, in document order.
    pub fn find_all<'s>(&'s self, ns: &str, local_name: &str, out: &mut Vec<&'s Element>) {
        for e in self.elements() {
            if e.is(ns, local_name) {
                out.push(e);
            }
            e.find_all(ns, local_name, out);
        }
    }

    /// Concatenated text of all descendant text nodes.
    pub fn text(&self) -> String {
        let mut s = String::new();
        self.collect_text(&mut s);
        s
    }

    fn collect_text(&self, s: &mut String) {
        for c in &self.children {
            match c {
                Node::Text(t) | Node::CData(t) => s.push_str(t),
                Node::Element(e) => e.collect_text(s),
                _ => {}
            }
        }
    }

    /// Replace all children with a single text node.
    pub fn set_text(&mut self, t: &str) {
        self.children = vec![Node::Text(t.to_string())];
    }

    pub fn push(&mut self, e: Element) {
        self.children.push(Node::Element(e));
    }

    pub fn write(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.name);
        for a in &self.attrs {
            out.push(' ');
            out.push_str(&a.name);
            out.push_str("=\"");
            escape_attr(&a.value, out);
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        for c in &self.children {
            match c {
                Node::Element(e) => e.write(out),
                Node::Text(t) => escape_text(t, out),
                Node::CData(t) => {
                    out.push_str("<![CDATA[");
                    out.push_str(t);
                    out.push_str("]]>");
                }
                Node::Comment(t) => {
                    out.push_str("<!--");
                    out.push_str(t);
                    out.push_str("-->");
                }
                Node::Pi(t) => {
                    out.push_str("<?");
                    out.push_str(t);
                    out.push_str("?>");
                }
            }
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }

    pub fn to_xml(&self) -> String {
        let mut s = String::new();
        self.write(&mut s);
        s
    }

    /// The prefix this element's subtree uses for `ns`, looking at xmlns declarations.
    pub fn prefix_for(&self, ns: &str) -> Option<String> {
        for a in &self.attrs {
            if let Some(p) = a.name.strip_prefix("xmlns:") {
                if canonical_ns(&a.value) == ns {
                    return Some(p.to_string());
                }
            } else if a.name == "xmlns" && canonical_ns(&a.value) == ns {
                return Some(String::new());
            }
        }
        None
    }
}

/// Qualified name helper: `qn("w", "p")` -> `w:p`, `qn("", "p")` -> `p`.
pub fn qn(prefix: &str, local: &str) -> String {
    if prefix.is_empty() {
        local.to_string()
    } else {
        format!("{prefix}:{local}")
    }
}

/// Small string builder for generating XML by hand.
pub struct Writer {
    pub out: String,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

impl Writer {
    pub fn new() -> Self {
        let mut out = String::with_capacity(4096);
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        Writer { out }
    }

    pub fn open(&mut self, name: &str, attrs: &[(&str, &str)]) -> &mut Self {
        self.tag(name, attrs, false)
    }

    pub fn empty(&mut self, name: &str, attrs: &[(&str, &str)]) -> &mut Self {
        self.tag(name, attrs, true)
    }

    fn tag(&mut self, name: &str, attrs: &[(&str, &str)], empty: bool) -> &mut Self {
        self.out.push('<');
        self.out.push_str(name);
        for (k, v) in attrs {
            self.out.push(' ');
            self.out.push_str(k);
            self.out.push_str("=\"");
            escape_attr(v, &mut self.out);
            self.out.push('"');
        }
        self.out.push_str(if empty { "/>" } else { ">" });
        self
    }

    pub fn close(&mut self, name: &str) -> &mut Self {
        self.out.push_str("</");
        self.out.push_str(name);
        self.out.push('>');
        self
    }

    pub fn text(&mut self, t: &str) -> &mut Self {
        escape_text(t, &mut self.out);
        self
    }

    /// `<name attrs>text</name>`
    pub fn leaf(&mut self, name: &str, attrs: &[(&str, &str)], text: &str) -> &mut Self {
        self.open(name, attrs);
        self.text(text);
        self.close(name)
    }

    pub fn raw(&mut self, s: &str) -> &mut Self {
        self.out.push_str(s);
        self
    }

    pub fn finish(self) -> Vec<u8> {
        self.out.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape_entities() {
        assert_eq!(unescape("a &lt; b &amp;&amp; c &gt; d"), "a < b && c > d");
        assert_eq!(unescape("&#65;&#x42;&quot;&apos;"), "AB\"'");
        assert_eq!(unescape("&unknown; & alone"), "&unknown; & alone");
    }

    #[test]
    fn dom_roundtrip_preserves_unknown() {
        let src = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:x="urn:x"><!-- keep me --><w:body><x:custom a="1 &amp; 2">t&lt;</x:custom><?pi data?><w:p/></w:body></w:document>"#;
        let d = Document::parse(src).unwrap();
        let out = d.to_string();
        assert_eq!(out, src);
        let body = d.root.child(NS_W, "body").unwrap();
        assert!(body.child(NS_W, "p").is_some());
        assert_eq!(body.child("urn:x", "custom").unwrap().attr("a"), Some("1 & 2"));
    }

    #[test]
    fn default_and_strict_namespaces() {
        let src = r#"<worksheet xmlns="http://purl.oclc.org/ooxml/spreadsheetml/main"><sheetData/></worksheet>"#;
        let d = Document::parse(src).unwrap();
        assert!(d.root.is(NS_S, "worksheet"));
        assert!(d.root.child(NS_S, "sheetData").is_some());
    }

    #[test]
    fn attr_namespaces() {
        let src = r#"<a:blip xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:rr="http://schemas.openxmlformats.org/officeDocument/2006/relationships" rr:embed="rId5"/>"#;
        let d = Document::parse(src).unwrap();
        assert_eq!(d.root.attr_ns(NS_R, "embed"), Some("rId5"));
    }

    #[test]
    fn mismatched_tags_error() {
        assert!(Document::parse("<a><b></a></b>").is_err());
        assert!(Document::parse("<a>").is_err());
        assert!(Document::parse("").is_err());
    }

    #[test]
    fn doctype_entities_not_expanded() {
        let src = r#"<!DOCTYPE x [<!ENTITY e "boom">]><x>&e;</x>"#;
        let d = Document::parse(src).unwrap();
        assert_eq!(d.root.text(), "&e;");
    }

    #[test]
    fn attribute_with_gt_inside_quotes() {
        let mut r = Reader::new(r#"<a f="x>y" g='1'/>"#);
        match r.next().unwrap() {
            Event::Start { name, attrs: raw, empty } => {
                assert_eq!(name, "a");
                assert!(empty);
                assert_eq!(attr(raw, "f").unwrap(), "x>y");
                assert_eq!(attr(raw, "g").unwrap(), "1");
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn utf16_input() {
        let s = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><a>é</a>";
        let mut bytes = vec![0xFF, 0xFE];
        for u in s.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let d = Document::parse_bytes(&bytes).unwrap();
        assert_eq!(d.root.text(), "é");
        assert!(d.prolog.contains("UTF-8"));
    }

    #[test]
    fn escaping_control_chars() {
        let mut s = String::new();
        escape_text("a\u{1}b<", &mut s);
        assert_eq!(s, "ab&lt;");
    }
}
