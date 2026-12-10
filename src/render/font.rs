//! Fonts for rendering.
//!
//! Text is laid out with the metrics of the standard PDF fonts (Helvetica,
//! Times, Courier), which every PDF viewer has, for every character in the
//! WinAnsi set. Other characters (Greek, Cyrillic, CJK, symbols...) are
//! taken from TrueType fonts found on the system and embedded in the PDF as
//! subsets. Characters no available font covers are reported, never
//! silently replaced.

use super::afm;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use ttf_parser::{Face, GlyphId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Family {
    Sans,
    Serif,
    Mono,
}

impl Family {
    /// Map a font name from a document to one of the standard families.
    pub fn of(name: &str) -> Family {
        let n = name.to_ascii_lowercase();
        let mono = ["courier", "consolas", "mono", "menlo", "monaco", "code", "lucida console", "fixed", "typewriter"];
        let serif = [
            "times",
            "roman",
            "serif",
            "georgia",
            "cambria",
            "garamond",
            "book antiqua",
            "palatino",
            "constantia",
            "baskerville",
            "bodoni",
            "century",
            "minion",
            "caslon",
            "didot",
            "charter",
            "rockwell",
            "bookman",
        ];
        if mono.iter().any(|m| n.contains(m)) {
            Family::Mono
        } else if serif.iter().any(|s| n.contains(s)) && !n.contains("sans") {
            Family::Serif
        } else {
            Family::Sans
        }
    }
}

/// A font request: family and style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Style {
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
}

impl Style {
    pub fn new(family: Family, bold: bool, italic: bool) -> Style {
        Style { family, bold, italic }
    }
}

/// Index of a font in a [`FontSet`]: 0-11 are the standard fonts,
/// higher numbers are loaded TrueType faces.
pub type FontId = usize;

pub const STD_COUNT: usize = 12;

pub fn std_id(s: Style) -> FontId {
    let f = match s.family {
        Family::Sans => 0,
        Family::Serif => 1,
        Family::Mono => 2,
    };
    f * 4 + s.bold as usize + 2 * s.italic as usize
}

pub fn std_style(id: FontId) -> Style {
    let family = match id / 4 {
        0 => Family::Sans,
        1 => Family::Serif,
        _ => Family::Mono,
    };
    Style { family, bold: id % 2 == 1, italic: (id / 2) % 2 == 1 }
}

/// PostScript name of a standard font.
pub fn std_name(id: FontId) -> &'static str {
    [
        "Helvetica",
        "Helvetica-Bold",
        "Helvetica-Oblique",
        "Helvetica-BoldOblique",
        "Times-Roman",
        "Times-Bold",
        "Times-Italic",
        "Times-BoldItalic",
        "Courier",
        "Courier-Bold",
        "Courier-Oblique",
        "Courier-BoldOblique",
    ][id]
}

fn std_widths(id: FontId) -> Option<&'static [u16; 224]> {
    Some(match id {
        0 => &afm::HELVETICA,
        1 => &afm::HELVETICA_BOLD,
        2 => &afm::HELVETICA_OBLIQUE,
        3 => &afm::HELVETICA_BOLDOBLIQUE,
        4 => &afm::TIMES_ROMAN,
        5 => &afm::TIMES_BOLD,
        6 => &afm::TIMES_ITALIC,
        7 => &afm::TIMES_BOLDITALIC,
        _ => return None,
    })
}

/// Ascent and descent (positive, in em) used for line placement, matching
/// the metric-compatible system fonts (Arial, Times New Roman, Courier New).
pub fn std_vmetrics(id: FontId) -> (f32, f32) {
    match id / 4 {
        0 => (0.905, 0.212),
        1 => (0.891, 0.216),
        _ => (0.833, 0.300),
    }
}

/// A TrueType face loaded from a file.
pub struct TtFace {
    pub path: String,
    pub data: Vec<u8>,
    pub index: u32,
    pub name: String,
    pub upem: f32,
    pub ascent: f32,
    pub descent: f32,
    /// The licence bits allow embedding (and subsetting).
    pub embeddable: bool,
    /// TrueType outlines (glyf), which the subsetter handles.
    pub has_glyf: bool,
    cache: HashMap<char, Option<(u16, f32)>>,
    /// Glyphs used in the output, with the text they stand for.
    pub used: BTreeMap<u16, char>,
}

impl TtFace {
    pub fn load(path: &str, data: Vec<u8>, index: u32) -> Option<TtFace> {
        let (name, upem, ascent, descent, embeddable, has_glyf) = {
            let f = Face::parse(&data, index).ok()?;
            let upem = f.units_per_em() as f32;
            let name = f
                .names()
                .into_iter()
                .find(|n| n.name_id == ttf_parser::name_id::POST_SCRIPT_NAME && n.is_unicode())
                .and_then(|n| n.to_string())
                .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or("Font").to_string());
            let embeddable = !matches!(f.permissions(), Some(ttf_parser::Permissions::Restricted)) && f.is_subsetting_allowed();
            let has_glyf = f.raw_face().table(ttf_parser::Tag::from_bytes(b"glyf")).is_some();
            (name, upem, f.ascender() as f32 / upem, -(f.descender() as f32) / upem, embeddable, has_glyf)
        };
        Some(TtFace { path: path.to_string(), data, index, name, upem, ascent, descent, embeddable, has_glyf, cache: HashMap::new(), used: BTreeMap::new() })
    }

    pub fn face(&self) -> Face<'_> {
        Face::parse(&self.data, self.index).expect("face parsed before")
    }

    /// Glyph id and advance (em) for a character.
    pub fn glyph(&mut self, c: char) -> Option<(u16, f32)> {
        if let Some(v) = self.cache.get(&c) {
            return *v;
        }
        let v = {
            let f = Face::parse(&self.data, self.index).ok();
            f.and_then(|f| {
                let g = f.glyph_index(c)?;
                let adv = f.glyph_hor_advance(g).unwrap_or(0) as f32 / self.upem;
                Some((g.0, adv))
            })
        };
        self.cache.insert(c, v);
        v
    }

    pub fn has(&mut self, c: char) -> bool {
        self.glyph(c).is_some()
    }
}

/// Font files to try. `dirs` are searched for each file name.
const SANS: [[&str; 4]; 4] = [
    ["arial.ttf", "arialbd.ttf", "ariali.ttf", "arialbi.ttf"],
    ["LiberationSans-Regular.ttf", "LiberationSans-Bold.ttf", "LiberationSans-Italic.ttf", "LiberationSans-BoldItalic.ttf"],
    ["Arial.ttf", "Arial Bold.ttf", "Arial Italic.ttf", "Arial Bold Italic.ttf"],
    ["DejaVuSans.ttf", "DejaVuSans-Bold.ttf", "DejaVuSans-Oblique.ttf", "DejaVuSans-BoldOblique.ttf"],
];
const SERIF: [[&str; 4]; 4] = [
    ["times.ttf", "timesbd.ttf", "timesi.ttf", "timesbi.ttf"],
    ["LiberationSerif-Regular.ttf", "LiberationSerif-Bold.ttf", "LiberationSerif-Italic.ttf", "LiberationSerif-BoldItalic.ttf"],
    ["Times New Roman.ttf", "Times New Roman Bold.ttf", "Times New Roman Italic.ttf", "Times New Roman Bold Italic.ttf"],
    ["DejaVuSerif.ttf", "DejaVuSerif-Bold.ttf", "DejaVuSerif-Italic.ttf", "DejaVuSerif-BoldItalic.ttf"],
];
const MONO: [[&str; 4]; 4] = [
    ["cour.ttf", "courbd.ttf", "couri.ttf", "courbi.ttf"],
    ["LiberationMono-Regular.ttf", "LiberationMono-Bold.ttf", "LiberationMono-Italic.ttf", "LiberationMono-BoldItalic.ttf"],
    ["Courier New.ttf", "Courier New Bold.ttf", "Courier New Italic.ttf", "Courier New Bold Italic.ttf"],
    ["DejaVuSansMono.ttf", "DejaVuSansMono-Bold.ttf", "DejaVuSansMono-Oblique.ttf", "DejaVuSansMono-BoldOblique.ttf"],
];

/// Fallback fonts for characters outside WinAnsi, in order of preference.
const FALLBACK: &[&str] = &[
    "arial.ttf",
    "LiberationSans-Regular.ttf",
    "Arial.ttf",
    "DejaVuSans.ttf",
    "NotoSans-Regular.ttf",
    "segoeui.ttf",
    "seguisym.ttf",
    "Arial Unicode.ttf",
    "arialuni.ttf",
    "NotoSansSymbols-Regular.ttf",
    "NotoSansSymbols2-Regular.ttf",
    "DejaVuSans-Bold.ttf",
    "msyh.ttc",
    "simsun.ttc",
    "msgothic.ttc",
    "YuGothR.ttc",
    "malgun.ttf",
    "Nirmala.ttc",
    "Nirmala.ttf",
    "DroidSansFallbackFull.ttf",
    "DroidSansFallback.ttf",
    "wqy-microhei.ttc",
    "wqy-zenhei.ttc",
    "NotoSansHebrew-Regular.ttf",
    "NotoSansArabic-Regular.ttf",
    "NotoSansDevanagari-Regular.ttf",
    "NotoSansThai-Regular.ttf",
    "tahoma.ttf",
    "seguiemj.ttf",
];

/// Characters that need a script-aware shaper (joining, reordering); they
/// are drawn, but not shaped.
fn needs_shaping(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0x0900..=0x0DFF | 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

pub struct FontSet<'a> {
    pub faces: Vec<TtFace>,
    dirs: Vec<String>,
    extra: Vec<String>,
    read: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    exists: &'a dyn Fn(&str) -> bool,
    fallback_next: usize,
    extra_next: usize,
    tried: BTreeSet<String>,
    /// Standard font id -> face index used to draw it in raster output.
    raster: HashMap<FontId, Option<usize>>,
    /// Characters no font could draw.
    pub missing: BTreeSet<char>,
    pub unshaped: bool,
    pub not_embeddable: BTreeSet<String>,
}

impl<'a> FontSet<'a> {
    /// `dirs`: font folders to search; `extra`: extra font files to use
    /// first for fallback.
    pub fn new(dirs: Vec<String>, extra: Vec<String>, read: &'a dyn Fn(&str) -> Option<Vec<u8>>, exists: &'a dyn Fn(&str) -> bool) -> FontSet<'a> {
        FontSet {
            faces: Vec::new(),
            dirs,
            extra,
            read,
            exists,
            fallback_next: 0,
            extra_next: 0,
            tried: BTreeSet::new(),
            raster: HashMap::new(),
            missing: BTreeSet::new(),
            unshaped: false,
            not_embeddable: BTreeSet::new(),
        }
    }

    /// A font set with no system fonts (standard fonts only).
    pub fn standard_only() -> FontSet<'static> {
        FontSet::new(Vec::new(), Vec::new(), &|_| None, &|_| false)
    }

    fn find(&self, name: &str) -> Option<String> {
        for d in &self.dirs {
            let sep = if d.ends_with('/') || d.ends_with('\\') { "" } else { "/" };
            let p = format!("{d}{sep}{name}");
            if (self.exists)(&p) {
                return Some(p);
            }
        }
        None
    }

    fn load_path(&mut self, path: &str) -> Vec<usize> {
        if !self.tried.insert(path.to_string()) {
            return self.faces.iter().enumerate().filter(|(_, f)| f.path == path).map(|(i, _)| i).collect();
        }
        let data = match (self.read)(path) {
            Some(d) => d,
            None => return Vec::new(),
        };
        let n = ttf_parser::fonts_in_collection(&data).unwrap_or(1).min(4);
        let mut out = Vec::new();
        for i in 0..n {
            if let Some(f) = TtFace::load(path, data.clone(), i) {
                out.push(self.faces.len());
                self.faces.push(f);
            }
        }
        out
    }

    /// The TrueType face used to draw a font in raster output (for
    /// standard fonts: the metric-compatible system font).
    pub fn raster_face(&mut self, id: FontId) -> Option<usize> {
        if id >= STD_COUNT {
            return Some(id - STD_COUNT);
        }
        if let Some(v) = self.raster.get(&id) {
            return *v;
        }
        let st = std_style(id);
        let table = match st.family {
            Family::Sans => &SANS,
            Family::Serif => &SERIF,
            Family::Mono => &MONO,
        };
        let k = st.bold as usize + 2 * st.italic as usize;
        let mut found = None;
        'outer: for set in table.iter() {
            for name in [set[k], set[0]] {
                if let Some(p) = self.find(name) {
                    if let Some(&i) = self.load_path(&p).first() {
                        found = Some(i);
                        break 'outer;
                    }
                }
            }
        }
        if found.is_none() && st.family != Family::Sans {
            found = self.raster_face(std_id(Style::new(Family::Sans, st.bold, st.italic)));
        }
        self.raster.insert(id, found);
        found
    }

    fn usable(&mut self, i: usize) -> bool {
        let f = &self.faces[i];
        if f.has_glyf && !f.embeddable {
            self.not_embeddable.insert(f.name.clone());
        }
        f.has_glyf && f.embeddable
    }

    /// The font that draws `c` in style `st`.
    pub fn font_for(&mut self, c: char, st: Style) -> Option<FontId> {
        if crate::winansi::from_char(c).is_some() && c >= ' ' && c != '\u{7f}' {
            return Some(std_id(st));
        }
        if needs_shaping(c) {
            self.unshaped = true;
        }
        for (i, f) in self.faces.iter_mut().enumerate() {
            if f.has_glyf && f.embeddable && f.has(c) {
                return Some(STD_COUNT + i);
            }
        }
        // Load more fonts until one has the character.
        while self.extra_next < self.extra.len() {
            let p = self.extra[self.extra_next].clone();
            self.extra_next += 1;
            for i in self.load_path(&p) {
                if self.faces[i].has(c) && self.usable(i) {
                    return Some(STD_COUNT + i);
                }
            }
        }
        while self.fallback_next < FALLBACK.len() {
            let name = FALLBACK[self.fallback_next];
            self.fallback_next += 1;
            if let Some(p) = self.find(name) {
                for i in self.load_path(&p) {
                    if self.faces[i].has(c) && self.usable(i) {
                        return Some(STD_COUNT + i);
                    }
                }
            }
        }
        None
    }

    /// Split text into runs that one font can draw. Characters without any
    /// font are recorded in `missing` and drawn as '?'.
    pub fn runs(&mut self, text: &str, st: Style) -> Vec<(FontId, String)> {
        let mut out: Vec<(FontId, String)> = Vec::new();
        for c in text.chars() {
            let c = match c {
                '\u{2011}' => '-',
                '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}' | '\u{2060}' => continue,
                '\t' | '\n' | '\r' => ' ',
                c => c,
            };
            let (id, c) = match self.font_for(c, st) {
                Some(id) => (id, c),
                None => {
                    if !c.is_control() {
                        self.missing.insert(c);
                    }
                    (std_id(st), '?')
                }
            };
            match out.last_mut() {
                Some((f, s)) if *f == id => s.push(c),
                _ => out.push((id, c.to_string())),
            }
        }
        out
    }

    /// Advance width of a run in points.
    pub fn width(&mut self, id: FontId, text: &str, size: f32) -> f32 {
        let mut w = 0.0;
        if id < STD_COUNT {
            match std_widths(id) {
                Some(tab) => {
                    for c in text.chars() {
                        if let Some(b) = crate::winansi::from_char(c) {
                            if b >= afm::FIRST {
                                w += tab[(b - afm::FIRST) as usize] as f32;
                            }
                        }
                    }
                }
                None => w = 600.0 * text.chars().count() as f32,
            }
            return w * size / 1000.0;
        }
        let f = &mut self.faces[id - STD_COUNT];
        for c in text.chars() {
            if let Some((_, adv)) = f.glyph(c) {
                w += adv;
            }
        }
        w * size
    }

    /// Ascent and descent in em for a font.
    pub fn vmetrics(&self, id: FontId) -> (f32, f32) {
        if id < STD_COUNT {
            std_vmetrics(id)
        } else {
            let f = &self.faces[id - STD_COUNT];
            (f.ascent, f.descent)
        }
    }

    /// Mark glyphs of a run as used (for PDF subsetting); returns glyph ids.
    pub fn use_glyphs(&mut self, id: FontId, text: &str) -> Vec<u16> {
        let f = &mut self.faces[id - STD_COUNT];
        let mut out = Vec::new();
        for c in text.chars() {
            let g = f.glyph(c).map(|x| x.0).unwrap_or(0);
            f.used.entry(g).or_insert(c);
            out.push(g);
        }
        out
    }

    /// Human-readable warnings about font coverage.
    pub fn warnings(&self) -> Vec<String> {
        let mut w = Vec::new();
        if !self.missing.is_empty() {
            let list: String = self.missing.iter().take(40).collect();
            let codes: Vec<String> = self.missing.iter().take(8).map(|c| format!("U+{:04X}", *c as u32)).collect();
            w.push(format!(
                "{} character(s) have no font on this system and were drawn as '?': {list} ({}{}). Install a font that covers them (or set TINYOFFICE_FONTS).",
                self.missing.len(),
                codes.join(" "),
                if self.missing.len() > 8 { " ..." } else { "" }
            ));
        }
        if self.unshaped {
            w.push(
                "right-to-left or complex-script text (Arabic, Hebrew, Indic, Thai...) is drawn without shaping or reordering and may read incorrectly".into(),
            );
        }
        for n in &self.not_embeddable {
            w.push(format!("font {n} does not allow embedding and was not used"));
        }
        w
    }

    pub fn glyph_of(&self, face: usize, c: char) -> Option<GlyphId> {
        self.faces[face].face().glyph_index(c)
    }
}

/// Build a TrueType subset that keeps glyph ids (unused glyphs become
/// empty), for embedding as a CIDFontType2 with an identity CID map.
pub fn subset(face: &TtFace, used: &BTreeSet<u16>) -> Option<Vec<u8>> {
    let f = face.face();
    let raw = f.raw_face();
    let tag = |s: &[u8; 4]| ttf_parser::Tag::from_bytes(s);
    let head = raw.table(tag(b"head"))?;
    let loca = raw.table(tag(b"loca"))?;
    let glyf = raw.table(tag(b"glyf"))?;
    let maxp = raw.table(tag(b"maxp"))?;
    if head.len() < 54 || maxp.len() < 6 {
        return None;
    }
    let long = i16::from_be_bytes([head[50], head[51]]) == 1;
    let n = u16::from_be_bytes([maxp[4], maxp[5]]) as usize;
    let off = |i: usize| -> Option<usize> {
        if long {
            let p = i * 4;
            loca.get(p..p + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
        } else {
            let p = i * 2;
            loca.get(p..p + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize * 2)
        }
    };
    // Close over composite glyph components.
    let mut keep: BTreeSet<u16> = used.clone();
    keep.insert(0);
    let mut stack: Vec<u16> = keep.iter().copied().collect();
    while let Some(g) = stack.pop() {
        let (a, b) = match (off(g as usize), off(g as usize + 1)) {
            (Some(a), Some(b)) if b > a && b <= glyf.len() => (a, b),
            _ => continue,
        };
        let d = &glyf[a..b];
        if d.len() < 10 || i16::from_be_bytes([d[0], d[1]]) >= 0 {
            continue;
        }
        let mut p = 10;
        loop {
            if p + 4 > d.len() {
                break;
            }
            let flags = u16::from_be_bytes([d[p], d[p + 1]]);
            let comp = u16::from_be_bytes([d[p + 2], d[p + 3]]);
            if keep.insert(comp) {
                stack.push(comp);
            }
            p += 4;
            p += if flags & 1 != 0 { 4 } else { 2 };
            if flags & 8 != 0 {
                p += 2;
            } else if flags & 0x40 != 0 {
                p += 4;
            } else if flags & 0x80 != 0 {
                p += 8;
            }
            if flags & 0x20 == 0 {
                break;
            }
        }
    }
    let mut new_glyf = Vec::new();
    let mut new_loca = Vec::with_capacity((n + 1) * 4);
    for g in 0..n {
        new_loca.extend_from_slice(&(new_glyf.len() as u32).to_be_bytes());
        if keep.contains(&(g as u16)) {
            if let (Some(a), Some(b)) = (off(g), off(g + 1)) {
                if b > a && b <= glyf.len() {
                    new_glyf.extend_from_slice(&glyf[a..b]);
                    while new_glyf.len() % 4 != 0 {
                        new_glyf.push(0);
                    }
                }
            }
        }
    }
    new_loca.extend_from_slice(&(new_glyf.len() as u32).to_be_bytes());
    let mut new_head = head.to_vec();
    new_head[50] = 0;
    new_head[51] = 1;
    new_head[8..12].copy_from_slice(&[0, 0, 0, 0]);
    let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for t in [b"cvt ", b"fpgm", b"hhea", b"hmtx", b"maxp", b"prep", b"OS/2"] {
        if let Some(d) = raw.table(tag(t)) {
            tables.push((*t, d.to_vec()));
        }
    }
    tables.push((*b"glyf", new_glyf));
    tables.push((*b"head", new_head));
    tables.push((*b"loca", new_loca));
    tables.sort_by_key(|a| a.0);
    Some(build_sfnt(&tables))
}

fn checksum(d: &[u8]) -> u32 {
    let mut s: u32 = 0;
    for ch in d.chunks(4) {
        let mut b = [0u8; 4];
        b[..ch.len()].copy_from_slice(ch);
        s = s.wrapping_add(u32::from_be_bytes(b));
    }
    s
}

fn build_sfnt(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let n = tables.len() as u16;
    let mut es = 0u16;
    while (1u16 << (es + 1)) <= n {
        es += 1;
    }
    let sr = (1u16 << es) * 16;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&sr.to_be_bytes());
    out.extend_from_slice(&es.to_be_bytes());
    out.extend_from_slice(&(n * 16 - sr).to_be_bytes());
    let mut offset = 12 + 16 * tables.len();
    let mut body = Vec::new();
    for (t, d) in tables {
        out.extend_from_slice(t);
        out.extend_from_slice(&checksum(d).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(d.len() as u32).to_be_bytes());
        body.extend_from_slice(d);
        while body.len() % 4 != 0 {
            body.push(0);
        }
        offset = 12 + 16 * tables.len() + body.len();
    }
    out.extend_from_slice(&body);
    // head.checkSumAdjustment
    let total = checksum(&out);
    if let Some(pos) = tables.iter().position(|(t, _)| t == b"head") {
        let rec = 12 + pos * 16;
        let toff = u32::from_be_bytes([out[rec + 8], out[rec + 9], out[rec + 10], out[rec + 11]]) as usize;
        let adj = 0xB1B0_AFBAu32.wrapping_sub(total);
        out[toff + 8..toff + 12].copy_from_slice(&adj.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn std_metrics() {
        let mut fs = FontSet::standard_only();
        // "Hello" in Helvetica: H722 e556 l222 l222 o556 = 2278
        assert!((fs.width(0, "Hello", 10.0) - 22.78).abs() < 1e-4);
        assert!((fs.width(8, "abc", 10.0) - 18.0).abs() < 1e-4);
        assert_eq!(Family::of("Calibri"), Family::Sans);
        assert_eq!(Family::of("Times New Roman"), Family::Serif);
        assert_eq!(Family::of("Consolas"), Family::Mono);
        let r = fs.runs("a\u{4E2D}b", Style::new(Family::Sans, false, false));
        assert_eq!(r, vec![(0, "a?b".to_string())]);
        assert!(fs.missing.contains(&'\u{4E2D}'));
    }
}
