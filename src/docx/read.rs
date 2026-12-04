//! Reading .docx into the document model.

use super::*;
use crate::opc::{self, Package, Rel};
use crate::xml::{Document, Element, NS_A, NS_MC, NS_R, NS_W, NS_WP};
use crate::Error;
use std::collections::{HashMap, HashSet};

const NS_M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const NS_WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const NS_V: &str = crate::xml::NS_V;

#[derive(Clone, Debug, Default)]
struct StyleDef {
    name: String,
    based_on: Option<String>,
    ppr: Option<Element>,
    rpr: Option<Element>,
    tblpr: Option<Element>,
    num: Option<(u32, u8)>,
    outline: Option<u8>,
}

#[derive(Clone, Debug, Default)]
struct Level {
    fmt: String,
    text: String,
    start: u32,
    ind_left: Option<f32>,
    hanging: Option<f32>,
}

#[derive(Default)]
struct Numbering {
    /// numId -> (abstractNumId, start overrides by level)
    nums: HashMap<u32, (u32, HashMap<u8, u32>)>,
    abstracts: HashMap<u32, Vec<Level>>,
}

impl Numbering {
    fn level(&self, num: u32, lvl: u8) -> Option<(Level, Option<u32>)> {
        let (abs, ov) = self.nums.get(&num)?;
        let levels = self.abstracts.get(abs)?;
        let l = levels.get(lvl as usize)?.clone();
        Some((l, ov.get(&lvl).copied()))
    }
}

struct Ctx<'a> {
    pkg: &'a Package,
    styles: HashMap<String, StyleDef>,
    default_ppr: Option<Element>,
    default_rpr: Option<Element>,
    default_para: Option<String>,
    numbering: Numbering,
    counters: HashMap<u32, [u32; 9]>,
    theme_minor: String,
    theme_major: String,
    media: BTreeMap<String, MediaFile>,
    warnings: Vec<String>,
    warned: HashSet<&'static str>,
}

/// Per-part state: relationship lookups resolve against the part being read.
struct PartCtx {
    part: String,
    rels: Vec<Rel>,
}

#[derive(Default)]
struct InlineState {
    link: Option<String>,
    change: Option<Change>,
    fields: Vec<FieldState>,
}

struct FieldState {
    instr: String,
    in_result: bool,
    /// Field kind once the instruction is known.
    kind: Option<FieldKind>,
    link: Option<String>,
    emitted: bool,
}

fn on(e: &Element) -> bool {
    match e.attr_any(NS_W, "val") {
        None => true,
        Some(v) => !matches!(v, "0" | "false" | "off" | "none"),
    }
}

fn twips(e: &Element, name: &str) -> Option<f32> {
    e.attr_any(NS_W, name).and_then(|v| v.parse::<f32>().ok()).map(|v| v * TWIP)
}

impl<'a> Ctx<'a> {
    fn warn(&mut self, key: &'static str, msg: &str) {
        if self.warned.insert(key) {
            self.warnings.push(msg.to_string());
        }
    }

    fn apply_rpr(&self, p: &mut RunProps, rpr: &Element) {
        for e in rpr.elements() {
            if e.ns.as_deref() != Some(NS_W) {
                continue;
            }
            match e.local() {
                "b" => p.bold = on(e),
                "i" => p.italic = on(e),
                "u" => p.underline = e.attr_any(NS_W, "val") != Some("none"),
                "strike" | "dstrike" => p.strike = on(e),
                "sz" => {
                    if let Some(v) = e.attr_any(NS_W, "val").and_then(|v| v.parse::<f32>().ok()) {
                        p.size = v / 2.0;
                    }
                }
                "color" => {
                    if let Some(v) = e.attr_any(NS_W, "val") {
                        p.color = parse_color(v);
                    }
                }
                "rFonts" => {
                    if let Some(f) = e.attr_any(NS_W, "ascii").or_else(|| e.attr_any(NS_W, "hAnsi")) {
                        p.font = Some(f.to_string());
                    } else if let Some(t) = e.attr_any(NS_W, "asciiTheme").or_else(|| e.attr_any(NS_W, "hAnsiTheme")) {
                        let f = if t.starts_with("major") { &self.theme_major } else { &self.theme_minor };
                        if !f.is_empty() {
                            p.font = Some(f.clone());
                        }
                    }
                }
                "highlight" => p.highlight = e.attr_any(NS_W, "val").and_then(highlight_color),
                "vertAlign" => {
                    p.valign = match e.attr_any(NS_W, "val") {
                        Some("superscript") => VAlign::Super,
                        Some("subscript") => VAlign::Sub,
                        _ => VAlign::Baseline,
                    }
                }
                "caps" => p.caps = on(e),
                "smallCaps" => p.small_caps = on(e),
                "vanish" => p.hidden = on(e),
                _ => {}
            }
        }
    }

    fn apply_ppr(&self, p: &mut ParaProps, ppr: &Element) {
        for e in ppr.elements() {
            if e.ns.as_deref() != Some(NS_W) {
                continue;
            }
            match e.local() {
                "jc" => p.align = Align::parse(e.attr_any(NS_W, "val").unwrap_or("left")),
                "spacing" => {
                    if let Some(v) = twips(e, "before") {
                        p.space_before = v;
                    }
                    if let Some(v) = twips(e, "after") {
                        p.space_after = v;
                    }
                    if let Some(l) = e.attr_any(NS_W, "line").and_then(|v| v.parse::<f32>().ok()) {
                        p.line = match e.attr_any(NS_W, "lineRule") {
                            Some("exact") => LineSpacing::Exact(l * TWIP),
                            Some("atLeast") => LineSpacing::AtLeast(l * TWIP),
                            _ => LineSpacing::Auto(l / 240.0),
                        };
                    }
                }
                "ind" => {
                    if let Some(v) = twips(e, "left").or_else(|| twips(e, "start")) {
                        p.ind_left = v;
                    }
                    if let Some(v) = twips(e, "right").or_else(|| twips(e, "end")) {
                        p.ind_right = v;
                    }
                    if let Some(v) = twips(e, "firstLine") {
                        p.ind_first = v;
                    }
                    if let Some(v) = twips(e, "hanging") {
                        p.ind_first = -v;
                    }
                }
                "tabs" => {
                    for t in e.children_named(NS_W, "tab") {
                        let Some(pos) = twips(t, "pos") else { continue };
                        // A stop given again (or cleared) replaces the inherited one.
                        p.tabs.retain(|s| (s.pos - pos).abs() > 0.5);
                        let kind = match t.attr_any(NS_W, "val").unwrap_or("left") {
                            "clear" | "bar" | "num" => continue,
                            "center" => TabKind::Center,
                            "right" | "end" => TabKind::Right,
                            "decimal" => TabKind::Decimal,
                            _ => TabKind::Left,
                        };
                        let leader = match t.attr_any(NS_W, "leader") {
                            Some("dot") => Some('.'),
                            Some("hyphen") => Some('-'),
                            Some("underscore" | "heavy") => Some('_'),
                            Some("middleDot") => Some('\u{b7}'),
                            _ => None,
                        };
                        p.tabs.push(TabStop { pos, kind, leader });
                    }
                    p.tabs.sort_by(|a, b| a.pos.total_cmp(&b.pos));
                }
                "keepNext" => p.keep_next = on(e),
                "pageBreakBefore" => p.page_break_before = on(e),
                "shd" => p.shading = e.attr_any(NS_W, "fill").and_then(parse_color),
                "pBdr" => p.border_bottom = e.child(NS_W, "bottom").is_some_and(|b| b.attr_any(NS_W, "val").is_some_and(|v| v != "nil" && v != "none")),
                _ => {}
            }
        }
    }

    /// Style chain from the most basic style to `id`.
    fn chain(&self, id: &str) -> Vec<&StyleDef> {
        let mut out = Vec::new();
        let mut cur = Some(id.to_string());
        let mut seen = HashSet::new();
        while let Some(c) = cur {
            if !seen.insert(c.clone()) || out.len() > 20 {
                break;
            }
            match self.styles.get(&c) {
                Some(s) => {
                    out.push(s);
                    cur = s.based_on.clone();
                }
                None => break,
            }
        }
        out.reverse();
        out
    }

    fn para_style_props(&self, style: Option<&str>) -> (ParaProps, RunProps) {
        let mut pp = ParaProps::default();
        let mut rp = RunProps::default();
        if let Some(d) = &self.default_ppr {
            self.apply_ppr(&mut pp, d);
        }
        if let Some(d) = &self.default_rpr {
            self.apply_rpr(&mut rp, d);
        }
        if let Some(id) = style {
            for s in self.chain(id) {
                if let Some(p) = &s.ppr {
                    self.apply_ppr(&mut pp, p);
                }
                if let Some(r) = &s.rpr {
                    self.apply_rpr(&mut rp, r);
                }
            }
        }
        (pp, rp)
    }

    fn heading_level(&self, style: Option<&str>, ppr: Option<&Element>) -> Option<u8> {
        if let Some(l) = ppr.and_then(|p| p.child(NS_W, "outlineLvl")).and_then(|e| e.attr_any(NS_W, "val")).and_then(|v| v.parse::<u8>().ok()) {
            if l < 9 {
                return Some(l + 1);
            }
        }
        let id = style?;
        for s in self.chain(id).iter().rev() {
            let n = s.name.to_ascii_lowercase();
            if n == "title" {
                return Some(0);
            }
            if let Some(rest) = n.strip_prefix("heading ") {
                if let Ok(l) = rest.trim().parse::<u8>() {
                    return Some(l.clamp(1, 9));
                }
            }
            if let Some(l) = s.outline {
                return Some(l + 1);
            }
        }
        None
    }

    fn style_num(&self, style: Option<&str>) -> Option<(u32, u8)> {
        let id = style?;
        self.chain(id).iter().rev().find_map(|s| s.num)
    }

    fn list_marker(&mut self, num: u32, lvl: u8) -> Option<(ListInfo, Option<(f32, f32)>)> {
        let (level, start_ov) = self.numbering.level(num, lvl)?;
        if level.fmt == "none" && level.text.is_empty() {
            return None;
        }
        // Counters per list instance; deeper levels restart after a shallower item.
        let starts: Vec<u32> = (0..9u8).map(|l| self.numbering.level(num, l).map(|(lv, o)| o.unwrap_or(lv.start)).unwrap_or(1)).collect();
        let c = self.counters.entry(num).or_insert([0; 9]);
        let li = lvl as usize;
        c[li] = if c[li] == 0 { start_ov.unwrap_or(level.start) } else { c[li] + 1 };
        for d in c.iter_mut().skip(li + 1) {
            *d = 0;
        }
        let counts = *c;
        let ordered = level.fmt != "bullet" && level.fmt != "none";
        let marker = if level.fmt == "bullet" {
            bullet_char(&level.text)
        } else {
            let mut s = level.text.clone();
            for k in (0..9usize).rev() {
                let pat = format!("%{}", k + 1);
                if s.contains(&pat) {
                    let fmt = self.numbering.level(num, k as u8).map(|(l, _)| l.fmt).unwrap_or_else(|| "decimal".into());
                    let n = if counts[k] == 0 { starts[k] } else { counts[k] };
                    s = s.replace(&pat, &format_number(n, &fmt));
                }
            }
            s
        };
        let ind = level.ind_left.map(|l| (l, level.hanging.unwrap_or(0.0)));
        Some((ListInfo { num_id: num, level: lvl, ordered, marker, number: counts[li] }, ind))
    }
}

fn bullet_char(t: &str) -> String {
    match t.chars().next() {
        None => "•".into(),
        Some('\u{F0B7}') | Some('\u{B7}') => "•".into(),
        Some('\u{F0A7}') | Some('\u{F0A8}') => "▪".into(),
        Some('o') => "◦".into(),
        Some('\u{F0D8}') | Some('\u{F0E0}') => "➢".into(),
        Some('\u{F0FC}') => "✓".into(),
        Some(c) if ('\u{F000}'..='\u{F0FF}').contains(&c) => "•".into(),
        Some(_) => t.to_string(),
    }
}

pub fn roman(mut n: u32) -> String {
    const T: [(u32, &str); 13] = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
    let mut s = String::new();
    for (v, r) in T {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

fn letters(mut n: u32) -> String {
    // a..z, then aa, bb ... as Word does.
    if n == 0 {
        return String::new();
    }
    n -= 1;
    let c = (b'a' + (n % 26) as u8) as char;
    c.to_string().repeat((n / 26 + 1) as usize)
}

pub fn format_number(n: u32, fmt: &str) -> String {
    match fmt {
        "lowerLetter" => letters(n),
        "upperLetter" => letters(n).to_uppercase(),
        "lowerRoman" => roman(n),
        "upperRoman" => roman(n).to_uppercase(),
        "decimalZero" => format!("{n:02}"),
        "ordinal" => {
            let suf = match (n % 10, n % 100) {
                (1, x) if x != 11 => "st",
                (2, x) if x != 12 => "nd",
                (3, x) if x != 13 => "rd",
                _ => "th",
            };
            format!("{n}{suf}")
        }
        "none" => String::new(),
        _ => n.to_string(),
    }
}

fn parse_styles(doc: &Document, ctx: &mut Ctx) {
    if let Some(dd) = doc.root.child(NS_W, "docDefaults") {
        ctx.default_rpr = dd.child(NS_W, "rPrDefault").and_then(|e| e.child(NS_W, "rPr")).cloned();
        ctx.default_ppr = dd.child(NS_W, "pPrDefault").and_then(|e| e.child(NS_W, "pPr")).cloned();
    }
    for s in doc.root.children_named(NS_W, "style") {
        let id = match s.attr_any(NS_W, "styleId") {
            Some(i) => i.to_string(),
            None => continue,
        };
        let kind = s.attr_any(NS_W, "type").unwrap_or("paragraph").to_string();
        let ppr = s.child(NS_W, "pPr").cloned();
        let num = ppr.as_ref().and_then(|p| p.child(NS_W, "numPr")).and_then(|np| {
            let n = np.child(NS_W, "numId")?.attr_any(NS_W, "val")?.parse().ok()?;
            let l = np.child(NS_W, "ilvl").and_then(|e| e.attr_any(NS_W, "val")).and_then(|v| v.parse().ok()).unwrap_or(0);
            Some((n, l))
        });
        let outline = ppr.as_ref().and_then(|p| p.child(NS_W, "outlineLvl")).and_then(|e| e.attr_any(NS_W, "val")).and_then(|v| v.parse::<u8>().ok()).filter(|l| *l < 9);
        let def = StyleDef {
            name: s.child(NS_W, "name").and_then(|n| n.attr_any(NS_W, "val")).unwrap_or(&id).to_string(),
            based_on: s.child(NS_W, "basedOn").and_then(|n| n.attr_any(NS_W, "val")).map(String::from),
            rpr: s.child(NS_W, "rPr").cloned(),
            tblpr: s.child(NS_W, "tblPr").cloned(),
            ppr,
            num,
            outline,
        };
        if kind == "paragraph" && s.attr_any(NS_W, "default").is_some_and(|v| v == "1" || v == "true") {
            ctx.default_para = Some(id.clone());
        }
        ctx.styles.insert(id, def);
    }
}

fn parse_numbering(doc: &Document) -> Numbering {
    let mut n = Numbering::default();
    for a in doc.root.children_named(NS_W, "abstractNum") {
        let id: u32 = match a.attr_any(NS_W, "abstractNumId").and_then(|v| v.parse().ok()) {
            Some(i) => i,
            None => continue,
        };
        let mut levels = vec![Level { fmt: "decimal".into(), text: String::new(), start: 1, ind_left: None, hanging: None }; 9];
        for l in a.children_named(NS_W, "lvl") {
            let il: usize = l.attr_any(NS_W, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
            if il >= 9 {
                continue;
            }
            let ind = l.child(NS_W, "pPr").and_then(|p| p.child(NS_W, "ind"));
            levels[il] = Level {
                fmt: l.child(NS_W, "numFmt").and_then(|e| e.attr_any(NS_W, "val")).unwrap_or("decimal").to_string(),
                text: l.child(NS_W, "lvlText").and_then(|e| e.attr_any(NS_W, "val")).unwrap_or("").to_string(),
                start: l.child(NS_W, "start").and_then(|e| e.attr_any(NS_W, "val")).and_then(|v| v.parse().ok()).unwrap_or(1),
                ind_left: ind.and_then(|i| twips(i, "left").or_else(|| twips(i, "start"))),
                hanging: ind.and_then(|i| twips(i, "hanging")),
            };
        }
        n.abstracts.insert(id, levels);
    }
    for num in doc.root.children_named(NS_W, "num") {
        let id: u32 = match num.attr_any(NS_W, "numId").and_then(|v| v.parse().ok()) {
            Some(i) => i,
            None => continue,
        };
        let abs: u32 = num.child(NS_W, "abstractNumId").and_then(|e| e.attr_any(NS_W, "val")).and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut ov = HashMap::new();
        for o in num.children_named(NS_W, "lvlOverride") {
            let il: u8 = o.attr_any(NS_W, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
            if let Some(s) = o.child(NS_W, "startOverride").and_then(|e| e.attr_any(NS_W, "val")).and_then(|v| v.parse().ok()) {
                ov.insert(il, s);
            }
        }
        n.nums.insert(id, (abs, ov));
    }
    n
}

fn theme_fonts(doc: &Document) -> (String, String) {
    let get = |which: &str| -> String {
        doc.root
            .find(NS_A, which)
            .and_then(|f| f.child(NS_A, "latin"))
            .and_then(|l| l.attr("typeface"))
            .unwrap_or("")
            .to_string()
    };
    (get("minorFont"), get("majorFont"))
}

/// Read a .docx file.
pub fn read(bytes: &[u8]) -> Result<Doc, Error> {
    let pkg = Package::open(bytes)?;
    if pkg.kind() != Some(opc::Kind::Word) {
        return Err(Error::new("not a Word document: the package's main part is not WordprocessingML"));
    }
    let main = pkg.main_part().ok_or_else(|| Error::new("docx: no main document part"))?;
    let rels = pkg.rels(&main);
    let target = |kind: &str| rels.iter().find(|r| r.kind() == kind && !r.external).map(|r| opc::resolve_target(&main, &r.target));
    let mut ctx = Ctx {
        pkg: &pkg,
        styles: HashMap::new(),
        default_ppr: None,
        default_rpr: None,
        default_para: None,
        numbering: Numbering::default(),
        counters: HashMap::new(),
        theme_minor: String::new(),
        theme_major: String::new(),
        media: BTreeMap::new(),
        warnings: Vec::new(),
        warned: HashSet::new(),
    };
    if let Some(t) = target("theme") {
        if let Ok(d) = pkg.read_xml(&t) {
            let (a, b) = theme_fonts(&d);
            ctx.theme_minor = a;
            ctx.theme_major = b;
        }
    }
    if let Some(s) = target("styles") {
        match pkg.read_xml(&s) {
            Ok(d) => parse_styles(&d, &mut ctx),
            Err(e) => ctx.warnings.push(format!("styles could not be read: {e}")),
        }
    }
    if let Some(n) = target("numbering") {
        if let Ok(d) = pkg.read_xml(&n) {
            ctx.numbering = parse_numbering(&d);
        }
    }
    let mut doc = Doc { page: Page::letter(), ..Default::default() };
    let main_doc = pkg.read_xml(&main)?;
    let body = main_doc.root.child(NS_W, "body").ok_or_else(|| Error::new("docx: document has no body"))?;
    let pc = PartCtx { part: main.clone(), rels: rels.clone() };
    doc.body = blocks(body, &mut ctx, &pc);

    // Page setup and headers/footers from the final section.
    if let Some(sp) = body.child(NS_W, "sectPr") {
        if let Some(sz) = sp.child(NS_W, "pgSz") {
            if let (Some(w), Some(h)) = (twips(sz, "w"), twips(sz, "h")) {
                doc.page.width = w;
                doc.page.height = h;
            }
        }
        if let Some(m) = sp.child(NS_W, "pgMar") {
            let g = |n: &str, d: f32| twips(m, n).map(|v| v.abs()).unwrap_or(d);
            doc.page.top = g("top", 72.0);
            doc.page.right = g("right", 72.0);
            doc.page.bottom = g("bottom", 72.0);
            doc.page.left = g("left", 72.0);
            doc.page.header = g("header", 36.0);
            doc.page.footer = g("footer", 36.0);
        }
        doc.title_page = sp.child(NS_W, "titlePg").is_some_and(on);
        let even_used = target("settings").and_then(|s| pkg.read_xml(&s).ok()).is_some_and(|d| d.root.child(NS_W, "evenAndOddHeaders").is_some_and(on));
        for (kind, is_header) in [("headerReference", true), ("footerReference", false)] {
            for r in sp.children_named(NS_W, kind) {
                let ty = r.attr_any(NS_W, "type").unwrap_or("default");
                let rid = match r.attr_ns(NS_R, "id") {
                    Some(x) => x,
                    None => continue,
                };
                let part = match rels.iter().find(|x| x.id == rid) {
                    Some(rel) => opc::resolve_target(&main, &rel.target),
                    None => continue,
                };
                let d = match pkg.read_xml(&part) {
                    Ok(d) => d,
                    Err(_) => continue,
                };
                let pc = PartCtx { rels: pkg.rels(&part), part };
                let bl = blocks(&d.root, &mut ctx, &pc);
                let hf = if is_header { &mut doc.header } else { &mut doc.footer };
                match ty {
                    "first" => hf.first = Some(bl),
                    "even" if even_used => hf.even = Some(bl),
                    "even" => {}
                    _ => hf.default = bl,
                }
            }
        }
    }
    // Notes and comments.
    for (kind, el, is_foot) in [("footnotes", "footnote", true), ("endnotes", "endnote", false)] {
        if let Some(p) = target(kind) {
            if let Ok(d) = pkg.read_xml(&p) {
                let pc = PartCtx { rels: pkg.rels(&p), part: p };
                for n in d.root.children_named(NS_W, el) {
                    if n.attr_any(NS_W, "type").is_some_and(|t| t != "normal") {
                        continue;
                    }
                    let id = n.attr_any(NS_W, "id").unwrap_or("").to_string();
                    let note = Note { id, blocks: blocks(n, &mut ctx, &pc) };
                    if is_foot {
                        doc.footnotes.push(note);
                    } else {
                        doc.endnotes.push(note);
                    }
                }
            }
        }
    }
    if let Some(p) = target("comments") {
        if let Ok(d) = pkg.read_xml(&p) {
            let pc = PartCtx { rels: pkg.rels(&p), part: p };
            for c in d.root.children_named(NS_W, "comment") {
                doc.comments.push(Comment {
                    id: c.attr_any(NS_W, "id").unwrap_or("").to_string(),
                    author: c.attr_any(NS_W, "author").unwrap_or("").to_string(),
                    date: c.attr_any(NS_W, "date").unwrap_or("").to_string(),
                    blocks: blocks(c, &mut ctx, &pc),
                });
            }
        }
    }
    if let Some(core) = pkg.rel_by_kind("", "core-properties") {
        if let Ok(d) = pkg.read_xml(&core) {
            if let Some(t) = d.root.elements().find(|e| e.local() == "title") {
                doc.title = t.text();
            }
        }
    }
    doc.media = std::mem::take(&mut ctx.media);
    doc.warnings = std::mem::take(&mut ctx.warnings);
    Ok(doc)
}

fn blocks(parent: &Element, ctx: &mut Ctx, pc: &PartCtx) -> Vec<Block> {
    let mut out = Vec::new();
    for e in parent.elements() {
        block(e, ctx, pc, &mut out);
    }
    out
}

fn block(e: &Element, ctx: &mut Ctx, pc: &PartCtx, out: &mut Vec<Block>) {
    if e.ns.as_deref() == Some(NS_MC) && e.local() == "AlternateContent" {
        if let Some(c) = e.child(NS_MC, "Choice").or_else(|| e.child(NS_MC, "Fallback")) {
            for x in c.elements() {
                block(x, ctx, pc, out);
            }
        }
        return;
    }
    if e.ns.as_deref() != Some(NS_W) {
        return;
    }
    match e.local() {
        "p" => {
            let mut extra = Vec::new();
            out.push(Block::Para(paragraph(e, ctx, pc, &mut extra)));
            out.extend(extra);
        }
        "tbl" => out.push(Block::Table(table(e, ctx, pc))),
        "sdt" => {
            if let Some(c) = e.child(NS_W, "sdtContent") {
                for x in c.elements() {
                    block(x, ctx, pc, out);
                }
            }
        }
        "customXml" | "ins" | "moveTo" => {
            for x in e.elements() {
                block(x, ctx, pc, out);
            }
        }
        "altChunk" => ctx.warn("altchunk", "embedded alternative-format content (altChunk) is not read"),
        _ => {}
    }
}

fn table(e: &Element, ctx: &mut Ctx, pc: &PartCtx) -> Table {
    let mut t = Table::default();
    if let Some(g) = e.child(NS_W, "tblGrid") {
        t.grid = g.children_named(NS_W, "gridCol").map(|c| twips(c, "w").unwrap_or(72.0)).collect();
    }
    let tblpr = e.child(NS_W, "tblPr");
    let style = tblpr.and_then(|p| p.child(NS_W, "tblStyle")).and_then(|s| s.attr_any(NS_W, "val"));
    let has_borders = |b: Option<&Element>| b.is_some_and(|b| b.elements().any(|x| x.attr_any(NS_W, "val").is_some_and(|v| v != "nil" && v != "none")));
    t.borders = has_borders(tblpr.and_then(|p| p.child(NS_W, "tblBorders")))
        || style.is_some_and(|s| ctx.chain(s).iter().any(|d| has_borders(d.tblpr.as_ref().and_then(|p| p.child(NS_W, "tblBorders")))));
    {
        // Border colour and cell margins: the table's own, else its style's.
        let color = |p: Option<&Element>| -> Option<u32> {
            p?.child(NS_W, "tblBorders")?.elements().find_map(|x| {
                let v = x.attr_any(NS_W, "val")?;
                if v == "nil" || v == "none" {
                    return None;
                }
                Some(x.attr_any(NS_W, "color").and_then(parse_color).unwrap_or(0))
            })
        };
        let margin = |p: Option<&Element>, side: &str| -> Option<f32> { twips(p?.child(NS_W, "tblCellMar")?.child(NS_W, side)?, "w") };
        let chain = style.map(|s| ctx.chain(s)).unwrap_or_default();
        let find = |f: &dyn Fn(Option<&Element>) -> Option<f32>| f(tblpr).or_else(|| chain.iter().find_map(|d| f(d.tblpr.as_ref())));
        t.border_color = color(tblpr).or_else(|| chain.iter().find_map(|d| color(d.tblpr.as_ref()))).unwrap_or(0);
        t.cell_pad = (find(&|p| margin(p, "top")).unwrap_or(0.0), find(&|p| margin(p, "bottom")).unwrap_or(0.0));
    }
    if let Some(jc) = tblpr.and_then(|p| p.child(NS_W, "jc")).and_then(|j| j.attr_any(NS_W, "val")) {
        t.align = Align::parse(jc);
    }
    for tr in e.children_named(NS_W, "tr") {
        let mut row = Row::default();
        if let Some(trpr) = tr.child(NS_W, "trPr") {
            row.header = trpr.child(NS_W, "tblHeader").is_some_and(on);
            row.height = trpr.child(NS_W, "trHeight").and_then(|h| twips(h, "val"));
        }
        let mut cells: Vec<&Element> = Vec::new();
        for c in tr.elements() {
            if c.is(NS_W, "tc") {
                cells.push(c);
            } else if c.is(NS_W, "sdt") {
                if let Some(sc) = c.child(NS_W, "sdtContent") {
                    cells.extend(sc.children_named(NS_W, "tc"));
                }
            }
        }
        for tc in cells {
            let mut cell = Cell { span: 1, ..Default::default() };
            if let Some(tcpr) = tc.child(NS_W, "tcPr") {
                cell.span = tcpr.child(NS_W, "gridSpan").and_then(|g| g.attr_any(NS_W, "val")).and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
                cell.vmerge = match tcpr.child(NS_W, "vMerge") {
                    Some(v) => {
                        if v.attr_any(NS_W, "val") == Some("restart") {
                            VMerge::Restart
                        } else {
                            VMerge::Continue
                        }
                    }
                    None => VMerge::None,
                };
                cell.shading = tcpr.child(NS_W, "shd").and_then(|s| s.attr_any(NS_W, "fill")).and_then(parse_color);
            }
            cell.blocks = blocks(tc, ctx, pc);
            row.cells.push(cell);
        }
        t.rows.push(row);
    }
    if t.grid.is_empty() {
        let n = t.rows.iter().map(|r| r.cells.iter().map(|c| c.span as usize).sum::<usize>()).max().unwrap_or(1);
        t.grid = vec![468.0 / n as f32; n];
    }
    t
}

fn paragraph(e: &Element, ctx: &mut Ctx, pc: &PartCtx, extra: &mut Vec<Block>) -> Para {
    let ppr = e.child(NS_W, "pPr");
    let style = ppr.and_then(|p| p.child(NS_W, "pStyle")).and_then(|s| s.attr_any(NS_W, "val")).map(String::from).or_else(|| ctx.default_para.clone());
    let (mut props, mut mark) = ctx.para_style_props(style.as_deref());
    if let Some(p) = ppr {
        ctx.apply_ppr(&mut props, p);
        if let Some(r) = p.child(NS_W, "rPr") {
            let mut m = mark.clone();
            ctx.apply_rpr(&mut m, r);
            // The paragraph mark's size and font are what an empty paragraph shows.
            mark.size = m.size;
            mark.font = m.font.or(mark.font);
        }
    }
    let heading = ctx.heading_level(style.as_deref(), ppr);
    let num = ppr
        .and_then(|p| p.child(NS_W, "numPr"))
        .and_then(|np| {
            let n: u32 = np.child(NS_W, "numId")?.attr_any(NS_W, "val")?.parse().ok()?;
            let l: u8 = np.child(NS_W, "ilvl").and_then(|e| e.attr_any(NS_W, "val")).and_then(|v| v.parse().ok()).unwrap_or(0);
            Some((n, l))
        })
        .or_else(|| ctx.style_num(style.as_deref()));
    let mut list = None;
    if let Some((n, l)) = num {
        if n != 0 {
            if let Some((info, ind)) = ctx.list_marker(n, l.min(8)) {
                // Numbering indents apply unless the paragraph sets its own.
                let direct_ind = ppr.and_then(|p| p.child(NS_W, "ind")).is_some();
                if let (Some((left, hang)), false) = (ind, direct_ind) {
                    props.ind_left = left;
                    props.ind_first = -hang;
                }
                list = Some(info);
            }
        }
    }
    let style_name = style.as_ref().and_then(|s| ctx.styles.get(s)).map(|d| d.name.to_ascii_lowercase()).unwrap_or_default();
    let mut para = Para::new(props, mark.clone());
    para.heading = heading;
    para.list = list;
    para.quote = style_name.contains("quote");
    para.code_block = style_name.contains("code") || style_name.contains("source") || style_name == "html preformatted";
    para.style = style;
    let mut st = InlineState::default();
    let mut inl = Vec::new();
    for c in e.elements() {
        inline(c, ctx, pc, &mut st, &mark, &mut inl, extra);
    }
    para.inlines = inl;
    para
}

#[allow(clippy::too_many_arguments)]
fn inline(e: &Element, ctx: &mut Ctx, pc: &PartCtx, st: &mut InlineState, base: &RunProps, out: &mut Vec<Inline>, extra: &mut Vec<Block>) {
    let ns = e.ns.as_deref();
    if ns == Some(NS_MC) && e.local() == "AlternateContent" {
        if let Some(c) = e.child(NS_MC, "Choice").or_else(|| e.child(NS_MC, "Fallback")) {
            for x in c.elements() {
                inline(x, ctx, pc, st, base, out, extra);
            }
        }
        return;
    }
    if ns == Some(NS_M) {
        // Office Math: keep the text, flag that layout is not reproduced.
        ctx.warn("math", "equations are shown as plain text");
        let mut ts = Vec::new();
        e.find_all(NS_M, "t", &mut ts);
        let text: String = ts.iter().map(|t| t.text()).collect();
        if !text.is_empty() {
            out.push(Inline::Text(Run::new(&text, base.clone())));
        }
        return;
    }
    if ns != Some(NS_W) {
        return;
    }
    match e.local() {
        "r" => run(e, ctx, pc, st, base, out, extra),
        "hyperlink" => {
            let link = e
                .attr_ns(NS_R, "id")
                .and_then(|id| pc.rels.iter().find(|r| r.id == id))
                .map(|r| r.target.clone())
                .or_else(|| e.attr_any(NS_W, "anchor").map(|a| format!("#{a}")));
            let saved = std::mem::replace(&mut st.link, link);
            for c in e.elements() {
                inline(c, ctx, pc, st, base, out, extra);
            }
            st.link = saved;
        }
        "ins" | "del" | "moveTo" | "moveFrom" => {
            let kind = if matches!(e.local(), "ins" | "moveTo") { ChangeKind::Insert } else { ChangeKind::Delete };
            let ch = Change { kind, author: e.attr_any(NS_W, "author").unwrap_or("").to_string(), date: e.attr_any(NS_W, "date").unwrap_or("").to_string() };
            let saved = st.change.replace(ch);
            for c in e.elements() {
                inline(c, ctx, pc, st, base, out, extra);
            }
            st.change = saved;
        }
        "smartTag" | "customXml" | "dir" | "bdo" => {
            for c in e.elements() {
                inline(c, ctx, pc, st, base, out, extra);
            }
        }
        "sdt" => {
            if let Some(c) = e.child(NS_W, "sdtContent") {
                for x in c.elements() {
                    inline(x, ctx, pc, st, base, out, extra);
                }
            }
        }
        "fldSimple" => {
            let instr = e.attr_any(NS_W, "instr").unwrap_or("").trim().to_string();
            let mut f = FieldState { instr, in_result: true, kind: None, link: None, emitted: false };
            classify(&mut f);
            if let Some(k) = f.kind {
                let mut p = base.clone();
                if let Some(r) = e.find(NS_W, "rPr") {
                    ctx.apply_rpr(&mut p, r);
                }
                out.push(Inline::Field(k, p));
            } else {
                let new_link = f.link.or(st.link.clone());
                let saved = std::mem::replace(&mut st.link, new_link);
                for c in e.elements() {
                    inline(c, ctx, pc, st, base, out, extra);
                }
                st.link = saved;
            }
        }
        "commentRangeStart" => {
            if let Some(id) = e.attr_any(NS_W, "id") {
                out.push(Inline::CommentStart(id.to_string()));
            }
        }
        "commentRangeEnd" => {
            if let Some(id) = e.attr_any(NS_W, "id") {
                out.push(Inline::CommentEnd(id.to_string()));
            }
        }
        _ => {}
    }
}

fn classify(f: &mut FieldState) {
    let instr = f.instr.trim();
    let word = instr.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
    match word.as_str() {
        "PAGE" => f.kind = Some(FieldKind::Page),
        "NUMPAGES" | "SECTIONPAGES" => f.kind = Some(FieldKind::NumPages),
        "HYPERLINK" => {
            let rest = instr[9..].trim();
            let mut url = String::new();
            let mut anchor = false;
            let mut toks = rest.split('"').enumerate();
            for (i, t) in &mut toks {
                if i % 2 == 1 {
                    if url.is_empty() {
                        url = t.to_string();
                    }
                } else if t.contains("\\l") {
                    anchor = true;
                }
            }
            if url.is_empty() {
                url = rest.split_whitespace().next().unwrap_or("").to_string();
            }
            if !url.is_empty() {
                f.link = Some(if anchor && !url.contains("://") { format!("#{url}") } else { url });
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn run(e: &Element, ctx: &mut Ctx, pc: &PartCtx, st: &mut InlineState, base: &RunProps, out: &mut Vec<Inline>, extra: &mut Vec<Block>) {
    let mut props = base.clone();
    if let Some(rpr) = e.child(NS_W, "rPr") {
        if let Some(cs) = rpr.child(NS_W, "rStyle").and_then(|s| s.attr_any(NS_W, "val")) {
            let chain: Vec<Element> = ctx.chain(cs).iter().filter_map(|s| s.rpr.clone()).collect();
            for r in &chain {
                ctx.apply_rpr(&mut props, r);
            }
        }
        ctx.apply_rpr(&mut props, rpr);
    }
    let code = props.font.as_deref().is_some_and(is_mono);
    let in_instr = st.fields.last().is_some_and(|f| !f.in_result);
    let suppress = st.fields.iter().any(|f| f.in_result && f.kind.is_some());
    let link = st.fields.iter().rev().find_map(|f| f.link.clone()).or_else(|| st.link.clone());
    let push_text = |out: &mut Vec<Inline>, t: &str| {
        if t.is_empty() {
            return;
        }
        if let Some(Inline::Text(last)) = out.last_mut() {
            if last.props == props && last.link == link && last.change == st.change && last.code == code {
                last.text.push_str(t);
                return;
            }
        }
        out.push(Inline::Text(Run { text: t.to_string(), props: props.clone(), link: link.clone(), change: st.change.clone(), code }));
    };
    for c in e.elements() {
        let cns = c.ns.as_deref();
        if cns == Some(NS_MC) && c.local() == "AlternateContent" {
            if let Some(ch) = c.child(NS_MC, "Choice").or_else(|| c.child(NS_MC, "Fallback")) {
                for d in ch.elements() {
                    if d.is(NS_W, "drawing") {
                        drawing(d, ctx, pc, out, extra);
                    }
                }
            }
            continue;
        }
        if cns != Some(NS_W) {
            continue;
        }
        match c.local() {
            "t" | "delText" => {
                if in_instr || suppress {
                    continue;
                }
                let t = c.text();
                push_text(out, &t);
            }
            "instrText" => {
                if let Some(f) = st.fields.last_mut() {
                    f.instr.push_str(&c.text());
                }
            }
            "fldChar" => match c.attr_any(NS_W, "fldCharType") {
                Some("begin") => st.fields.push(FieldState { instr: String::new(), in_result: false, kind: None, link: None, emitted: false }),
                Some("separate") => {
                    if let Some(f) = st.fields.last_mut() {
                        classify(f);
                        f.in_result = true;
                        if let (Some(k), false) = (f.kind, f.emitted) {
                            out.push(Inline::Field(k, props.clone()));
                            f.emitted = true;
                        }
                    }
                }
                Some("end") => {
                    if let Some(mut f) = st.fields.pop() {
                        if !f.in_result {
                            classify(&mut f);
                            if let (Some(k), false) = (f.kind, f.emitted) {
                                out.push(Inline::Field(k, props.clone()));
                            }
                        }
                    }
                }
                _ => {}
            },
            "tab" | "ptab" => {
                if !in_instr && !suppress {
                    out.push(Inline::Tab(props.clone()));
                }
            }
            "br" => {
                let k = match c.attr_any(NS_W, "type") {
                    Some("page") => BreakKind::Page,
                    Some("column") => BreakKind::Column,
                    _ => BreakKind::Line,
                };
                out.push(Inline::Break(k));
            }
            "cr" => out.push(Inline::Break(BreakKind::Line)),
            "noBreakHyphen" => push_text(out, "\u{2011}"),
            "sym" => {
                if let Some(ch) = c.attr_any(NS_W, "char").and_then(|h| u32::from_str_radix(h, 16).ok()) {
                    let ch = if (0xF000..=0xF0FF).contains(&ch) { ch - 0xF000 } else { ch };
                    let s = match (c.attr_any(NS_W, "font").unwrap_or(""), ch) {
                        (f, 0xB7) if f.contains("Symbol") => "•".to_string(),
                        (f, 0xFC) if f.contains("Wingdings") => "✓".to_string(),
                        (_, x) => char::from_u32(x).map(String::from).unwrap_or_default(),
                    };
                    push_text(out, &s);
                }
            }
            "drawing" => drawing(c, ctx, pc, out, extra),
            "pict" | "object" => {
                let mut ims = Vec::new();
                c.find_all(NS_V, "imagedata", &mut ims);
                if let Some(im) = ims.first() {
                    if let Some(rid) = im.attr_ns(NS_R, "id") {
                        let (w, h) = vml_size(c);
                        if let Some(img) = load_image(ctx, pc, rid, w, h, "") {
                            out.push(Inline::Image(img));
                        }
                    }
                } else if c.local() == "object" {
                    ctx.warn("ole", "embedded OLE objects are not rendered");
                }
                txbx(c, ctx, pc, extra);
            }
            "footnoteReference" => {
                if let Some(id) = c.attr_any(NS_W, "id") {
                    out.push(Inline::FootnoteRef(id.to_string()));
                }
            }
            "endnoteReference" => {
                if let Some(id) = c.attr_any(NS_W, "id") {
                    out.push(Inline::EndnoteRef(id.to_string()));
                }
            }
            _ => {}
        }
    }
}

fn is_mono(font: &str) -> bool {
    let f = font.to_ascii_lowercase();
    ["courier", "consolas", "mono", "menlo", "monaco", "source code"].iter().any(|m| f.contains(m))
}

fn vml_size(e: &Element) -> (f32, f32) {
    let mut shapes = Vec::new();
    e.find_all(NS_V, "shape", &mut shapes);
    let style = shapes.first().and_then(|s| s.attr("style")).unwrap_or("");
    let mut w = 100.0;
    let mut h = 100.0;
    for part in style.split(';') {
        if let Some((k, v)) = part.split_once(':') {
            let v = v.trim();
            let num = |s: &str| -> Option<f32> {
                if let Some(x) = s.strip_suffix("pt") {
                    x.parse().ok()
                } else if let Some(x) = s.strip_suffix("in") {
                    x.parse::<f32>().ok().map(|v| v * 72.0)
                } else if let Some(x) = s.strip_suffix("px") {
                    x.parse::<f32>().ok().map(|v| v * 0.75)
                } else {
                    s.parse().ok()
                }
            };
            match k.trim() {
                "width" => w = num(v).unwrap_or(w),
                "height" => h = num(v).unwrap_or(h),
                _ => {}
            }
        }
    }
    (w, h)
}

fn txbx(e: &Element, ctx: &mut Ctx, pc: &PartCtx, extra: &mut Vec<Block>) {
    let mut boxes = Vec::new();
    e.find_all(NS_W, "txbxContent", &mut boxes);
    if !boxes.is_empty() {
        ctx.warn("textbox", "text boxes are not positioned; their text follows the paragraph that anchors them");
    }
    for b in boxes {
        extra.extend(blocks(b, ctx, pc));
    }
}

fn drawing(d: &Element, ctx: &mut Ctx, pc: &PartCtx, out: &mut Vec<Inline>, extra: &mut Vec<Block>) {
    let holder = match d.elements().find(|e| e.ns.as_deref() == Some(NS_WP)) {
        Some(h) => h,
        None => return,
    };
    let (w, h) = holder
        .child(NS_WP, "extent")
        .map(|x| {
            let cx = x.attr("cx").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let cy = x.attr("cy").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            (cx / EMU_PER_PT, cy / EMU_PER_PT)
        })
        .unwrap_or((100.0, 100.0));
    let alt = holder.child(NS_WP, "docPr").and_then(|p| p.attr("descr").or_else(|| p.attr("title"))).unwrap_or("").to_string();
    let mut blips = Vec::new();
    holder.find_all(NS_A, "blip", &mut blips);
    if let Some(b) = blips.first() {
        if let Some(rid) = b.attr_ns(NS_R, "embed").or_else(|| b.attr_ns(NS_R, "link")) {
            if let Some(img) = load_image(ctx, pc, rid, w, h, &alt) {
                out.push(Inline::Image(img));
            }
        }
        return;
    }
    let mut charts = Vec::new();
    holder.find_all(crate::xml::NS_C, "chart", &mut charts);
    if !charts.is_empty() {
        ctx.warn("chart", "charts embedded in Word documents are not rendered");
        return;
    }
    let mut shapes = Vec::new();
    holder.find_all(NS_WPS, "wsp", &mut shapes);
    if !shapes.is_empty() {
        txbx(holder, ctx, pc, extra);
        return;
    }
    ctx.warn("drawing", "some drawings (shapes, SmartArt) are not rendered");
}

fn load_image(ctx: &mut Ctx, pc: &PartCtx, rid: &str, w: f32, h: f32, alt: &str) -> Option<Image> {
    let rel = pc.rels.iter().find(|r| r.id == rid)?;
    if rel.external {
        ctx.warn("extimg", "linked (external) images are not loaded");
        return None;
    }
    let part = opc::resolve_target(&pc.part, &rel.target);
    if !ctx.media.contains_key(&part) {
        let bytes = ctx.pkg.read(&part).ok()?;
        let ct = ctx.pkg.content_type(&part).unwrap_or("application/octet-stream").to_string();
        ctx.media.insert(part.clone(), MediaFile { bytes, content_type: ct });
    }
    Some(Image { part, width: w, height: h, alt: alt.to_string() })
}
