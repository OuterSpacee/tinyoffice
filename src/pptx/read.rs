//! Reading .pptx files into the slide model, resolving placeholder
//! positions and text styles through slide layouts, masters and themes.

use super::*;
use crate::chart::{Chart, Kind, Series};
use crate::opc::{self, Package};
use crate::sheet::styles::{hsl_to_rgb, rgb_to_hsl};
use crate::xml::{Document, Element, NS_A, NS_C, NS_P, NS_R};
use std::collections::HashMap;

const EMU: f32 = EMU_PER_PT;

/// Text properties at one outline level; `None` = inherit.
#[derive(Clone, Debug, Default)]
struct Lvl {
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    color: Option<u32>,
    font: Option<String>,
    bullet: Option<Option<String>>, // Some(None) = buNone, Some(Some(c)) = char, Some(Some("#")) = autonum
    mar_l: Option<f32>,
    indent: Option<f32>,
    align: Option<Align>,
    space_before: Option<f32>,
    space_after: Option<f32>,
    line: Option<f32>,
}

impl Lvl {
    fn over(&mut self, o: &Lvl) {
        macro_rules! m {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f.clone(); } )* };
        }
        m!(size, bold, italic, color, font, bullet, mar_l, indent, align, space_before, space_after, line);
    }
}

#[derive(Clone, Debug, Default)]
struct Theme {
    colors: HashMap<String, u32>,
    major: String,
    minor: String,
}

#[derive(Clone, Debug, Default)]
struct BodyProps {
    anchor: Option<Anchor>,
    insets: [Option<f32>; 4],
    wrap: Option<bool>,
}

#[derive(Clone, Debug)]
struct PhInfo {
    typ: String,
    idx: Option<String>,
    xfrm: Option<(f32, f32, f32, f32)>,
    lst: Vec<Lvl>,
    body: BodyProps,
}

struct Master {
    theme: Theme,
    clrmap: HashMap<String, String>,
    /// title, body, other
    styles: [Vec<Lvl>; 3],
    phs: Vec<PhInfo>,
    backdrop: Vec<Shape>,
    background: Option<u32>,
}

struct Layout {
    master: String,
    phs: Vec<PhInfo>,
    backdrop: Vec<Shape>,
    background: Option<u32>,
    show_master: bool,
}

struct Rd<'p> {
    pkg: &'p Package,
    masters: HashMap<String, Master>,
    layouts: HashMap<String, Layout>,
    media: BTreeMap<String, Vec<u8>>,
    warnings: Vec<String>,
    /// `ppt/tableStyles.xml`, when the deck has one.
    table_styles: Option<Document>,
}

/// Formatting a table style gives one part of a table (whole table, banded
/// rows, header row ...). `None` fields leave the lower layer's value.
#[derive(Clone, Copy, Default)]
struct TPart {
    fill: Option<Option<u32>>,
    text: Option<u32>,
    bold: Option<bool>,
    border: Option<u32>,
}

/// Parts in the order they are layered (later ones win).
const TPARTS: [&str; 9] = ["wholeTbl", "band1V", "band2V", "band1H", "band2H", "firstCol", "lastCol", "lastRow", "firstRow"];

/// Built-in "Medium Style 2" table styles by id, with their colour. The
/// PowerPoint default table style is "Medium Style 2 - Accent 1".
fn builtin_style(id: &str) -> Option<&'static str> {
    Some(match id {
        "{073A0DAA-6AF3-43AB-8588-CEC1D06C72B9}" => "dk1",
        "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}" => "accent1",
        "{21E4AEA4-8DFA-4A89-87EB-49C32662AFE8}" => "accent2",
        "{F5AB1C69-6EDB-4FF4-983F-18BD219EF322}" => "accent3",
        "{00A15C55-8517-42AA-B614-E9B94910E393}" => "accent4",
        "{7DF18680-E054-41AD-8BC1-D1AEF772440D}" => "accent5",
        "{93296810-A885-4BE3-A3E7-6D5BEEA58F35}" => "accent6",
        _ => return None,
    })
}

fn tint(c: u32, v: f64) -> u32 {
    let f = |x: u32| (x as f64 + (255.0 - x as f64) * (1.0 - v)).round() as u32;
    (f((c >> 16) & 255) << 16) | (f((c >> 8) & 255) << 8) | f(c & 255)
}

impl Master {
    /// The parts of table style `id` (from tableStyles.xml, or built in).
    fn table_style(&self, styles: Option<&Element>, id: Option<&str>) -> [TPart; 9] {
        let mut out = [TPart::default(); 9];
        let id = id.or_else(|| styles.and_then(|s| s.attr("def"))).unwrap_or("{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}");
        if let Some(st) = styles.and_then(|s| s.children_named(NS_A, "tblStyle").find(|t| t.attr("styleId") == Some(id))) {
            for (i, name) in TPARTS.iter().enumerate() {
                let Some(p) = st.child(NS_A, name) else { continue };
                let mut tp = TPart::default();
                if let Some(tx) = p.child(NS_A, "tcTxStyle") {
                    tp.text = self.color(tx).or_else(|| tx.child(NS_A, "fontRef").and_then(|f| self.color(f)));
                    tp.bold = tx.attr("b").map(|b| b == "on");
                }
                if let Some(tc) = p.child(NS_A, "tcStyle") {
                    if let Some(f) = tc.child(NS_A, "fill") {
                        tp.fill = Some(self.fill(Some(f)));
                    } else if let Some(f) = tc.child(NS_A, "fillRef") {
                        tp.fill = Some(self.color(f));
                    }
                    tp.border = tc.child(NS_A, "tcBdr").and_then(|b| {
                        b.elements().find_map(|side| {
                            side.child(NS_A, "ln")
                                .and_then(|l| if l.child(NS_A, "noFill").is_some() { None } else { l.child(NS_A, "solidFill") })
                                .and_then(|f| self.color(f))
                                .or_else(|| side.child(NS_A, "lnRef").and_then(|r| self.color(r)))
                        })
                    });
                }
                out[i] = tp;
            }
            return out;
        }
        match id {
            // No Style, No Grid / No Style, Table Grid.
            "{2D5ABB26-0587-4C30-8999-92F81FD0307C}" => {}
            "{5940675A-B579-460E-94D1-54222C63F5DA}" => out[0].border = self.scheme("tx1"),
            _ => {
                // Medium Style 2 (also used for styles not defined in the file).
                let base = builtin_style(id).and_then(|c| self.scheme(c)).or_else(|| self.scheme("accent1")).unwrap_or(0x4472C4);
                let light = self.scheme("lt1").unwrap_or(0xFFFFFF);
                out[0] = TPart { fill: Some(Some(tint(base, 0.2))), text: self.scheme("dk1"), bold: None, border: Some(light) };
                out[1].fill = Some(Some(tint(base, 0.4)));
                out[3].fill = Some(Some(tint(base, 0.4)));
                for i in 5..9 {
                    out[i] = TPart { fill: Some(Some(base)), text: Some(light), bold: Some(true), border: None };
                }
            }
        }
        out
    }
}

fn emu(v: Option<&str>) -> f32 {
    v.and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0) as f32 / EMU
}

fn xfrm(sp_pr: Option<&Element>) -> Option<(f32, f32, f32, f32)> {
    let x = sp_pr?.child(NS_A, "xfrm")?;
    let off = x.child(NS_A, "off")?;
    let ext = x.child(NS_A, "ext")?;
    Some((emu(off.attr("x")), emu(off.attr("y")), emu(ext.attr("cx")), emu(ext.attr("cy"))))
}

fn preset_color(n: &str) -> Option<u32> {
    Some(match n {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "gray" | "grey" => 0x808080,
        "orange" => 0xFFA500,
        "darkBlue" => 0x00008B,
        "darkGray" => 0xA9A9A9,
        "lightGray" => 0xD3D3D3,
        _ => return None,
    })
}

fn modify(mut c: u32, el: &Element) -> u32 {
    for m in el.elements() {
        let v = m.attr("val").and_then(|v| v.parse::<f64>().ok()).unwrap_or(100000.0) / 100000.0;
        match m.local() {
            "lumMod" | "lumOff" => {
                let (h, s, l) = rgb_to_hsl(c);
                let l = if m.local() == "lumMod" { l * v } else { l + v };
                c = hsl_to_rgb(h, s, l.clamp(0.0, 1.0));
            }
            "tint" => {
                let f = |x: u32| (x as f64 + (255.0 - x as f64) * (1.0 - v)).round().clamp(0.0, 255.0) as u32;
                c = (f((c >> 16) & 255) << 16) | (f((c >> 8) & 255) << 8) | f(c & 255);
            }
            "shade" => {
                let f = |x: u32| (x as f64 * v).round().clamp(0.0, 255.0) as u32;
                c = (f((c >> 16) & 255) << 16) | (f((c >> 8) & 255) << 8) | f(c & 255);
            }
            _ => {}
        }
    }
    c
}

impl Master {
    fn scheme(&self, name: &str) -> Option<u32> {
        let mapped = self.clrmap.get(name).map(String::as_str).unwrap_or(name);
        let key = match mapped {
            "tx1" => "dk1",
            "bg1" => "lt1",
            "tx2" => "dk2",
            "bg2" => "lt2",
            o => o,
        };
        self.theme.colors.get(key).copied()
    }

    /// Colour of a fill-like element holding srgbClr/schemeClr/...
    fn color(&self, el: &Element) -> Option<u32> {
        for c in el.elements() {
            let base = match c.local() {
                "srgbClr" => c.attr("val").and_then(|v| u32::from_str_radix(v, 16).ok()),
                "schemeClr" => c.attr("val").and_then(|v| self.scheme(v)),
                "sysClr" => c.attr("lastClr").and_then(|v| u32::from_str_radix(v, 16).ok()),
                "prstClr" => c.attr("val").and_then(preset_color),
                "scrgbClr" => {
                    let p = |k: &str| c.attr(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) / 100000.0;
                    let g = |x: f64| (x.powf(1.0 / 2.2) * 255.0).round().clamp(0.0, 255.0) as u32;
                    Some((g(p("r")) << 16) | (g(p("g")) << 8) | g(p("b")))
                }
                _ => None,
            };
            if let Some(b) = base {
                return Some(modify(b, c));
            }
        }
        None
    }

    fn fill(&self, sp_pr: Option<&Element>) -> Option<u32> {
        let sp_pr = sp_pr?;
        if sp_pr.child(NS_A, "noFill").is_some() {
            return None;
        }
        sp_pr.child(NS_A, "solidFill").and_then(|f| self.color(f)).or_else(|| {
            // Gradient: use the first stop.
            sp_pr.child(NS_A, "gradFill").and_then(|g| g.find(NS_A, "gs")).and_then(|gs| self.color(gs))
        })
    }

    fn line(&self, sp_pr: Option<&Element>) -> Option<(u32, f32)> {
        let ln = sp_pr?.child(NS_A, "ln")?;
        if ln.child(NS_A, "noFill").is_some() {
            return None;
        }
        let c = ln.child(NS_A, "solidFill").and_then(|f| self.color(f))?;
        let w = ln.attr("w").map(|w| emu(Some(w))).unwrap_or(0.75);
        Some((c, w.max(0.25)))
    }

    fn font(&self, typeface: &str) -> String {
        match typeface {
            "+mj-lt" | "+mj-ea" | "+mj-cs" => self.theme.major.clone(),
            "+mn-lt" | "+mn-ea" | "+mn-cs" => self.theme.minor.clone(),
            o => o.to_string(),
        }
    }

    /// Run properties (`a:rPr`, `a:defRPr`, `a:endParaRPr`) into a level.
    fn rpr(&self, r: &Element, l: &mut Lvl) {
        if let Some(sz) = r.attr("sz").and_then(|v| v.parse::<f32>().ok()) {
            l.size = Some(sz / 100.0);
        }
        if let Some(b) = r.attr("b") {
            l.bold = Some(b == "1" || b == "true");
        }
        if let Some(i) = r.attr("i") {
            l.italic = Some(i == "1" || i == "true");
        }
        if let Some(c) = r.child(NS_A, "solidFill").and_then(|f| self.color(f)) {
            l.color = Some(c);
        }
        if let Some(t) = r.child(NS_A, "latin").and_then(|f| f.attr("typeface")) {
            l.font = Some(self.font(t));
        }
    }

    /// Paragraph properties (`a:pPr`, `a:lvlNpPr`).
    fn ppr(&self, p: &Element) -> Lvl {
        let mut l = Lvl::default();
        if let Some(v) = p.attr("marL") {
            l.mar_l = Some(emu(Some(v)));
        }
        if let Some(v) = p.attr("indent") {
            l.indent = Some(emu(Some(v)));
        }
        if let Some(a) = p.attr("algn") {
            l.align = Some(match a {
                "ctr" => Align::Center,
                "r" => Align::Right,
                "just" | "dist" => Align::Justify,
                _ => Align::Left,
            });
        }
        for c in p.elements() {
            match c.local() {
                "defRPr" => self.rpr(c, &mut l),
                "buNone" => l.bullet = Some(None),
                "buChar" => l.bullet = Some(Some(c.attr("char").unwrap_or("•").to_string())),
                "buAutoNum" => l.bullet = Some(Some("#".into())),
                "spcBef" => l.space_before = spacing(c),
                "spcAft" => l.space_after = spacing(c),
                "lnSpc" => {
                    if let Some(p) = c.child(NS_A, "spcPct").and_then(|x| x.attr("val")).and_then(|v| v.parse::<f32>().ok()) {
                        l.line = Some(p / 100000.0);
                    }
                }
                _ => {}
            }
        }
        l
    }

    fn lst(&self, lst: Option<&Element>) -> Vec<Lvl> {
        let mut v = vec![Lvl::default(); 9];
        if let Some(lst) = lst {
            for (i, slot) in v.iter_mut().enumerate() {
                if let Some(p) = lst.child(NS_A, &format!("lvl{}pPr", i + 1)) {
                    *slot = self.ppr(p);
                }
            }
        }
        v
    }
}

fn spacing(c: &Element) -> Option<f32> {
    if let Some(p) = c.child(NS_A, "spcPts").and_then(|x| x.attr("val")).and_then(|v| v.parse::<f32>().ok()) {
        return Some(p / 100.0);
    }
    // Percent of the line: approximate with an 18pt line.
    c.child(NS_A, "spcPct").and_then(|x| x.attr("val")).and_then(|v| v.parse::<f32>().ok()).map(|p| p / 100000.0 * 18.0)
}

fn body_props(bp: Option<&Element>) -> BodyProps {
    let mut b = BodyProps::default();
    if let Some(bp) = bp {
        b.anchor = bp.attr("anchor").map(|a| match a {
            "ctr" => Anchor::Middle,
            "b" => Anchor::Bottom,
            _ => Anchor::Top,
        });
        for (i, k) in ["lIns", "tIns", "rIns", "bIns"].iter().enumerate() {
            if let Some(v) = bp.attr(k) {
                b.insets[i] = Some(emu(Some(v)));
            }
        }
        if let Some(w) = bp.attr("wrap") {
            b.wrap = Some(w != "none");
        }
    }
    b
}

fn ph_of(el: &Element) -> Option<(String, Option<String>)> {
    let nv = el.elements().find(|e| e.local().starts_with("nv"))?;
    let ph = nv.child(NS_P, "nvPr")?.child(NS_P, "ph")?;
    Some((ph.attr("type").unwrap_or("body").to_string(), ph.attr("idx").map(String::from)))
}

fn ph_infos(m: &Master, tree: Option<&Element>) -> Vec<PhInfo> {
    let mut v = Vec::new();
    if let Some(tree) = tree {
        for sp in tree.children_named(NS_P, "sp") {
            if let Some((typ, idx)) = ph_of(sp) {
                let sp_pr = sp.child(NS_P, "spPr");
                let tx = sp.child(NS_P, "txBody");
                v.push(PhInfo {
                    typ,
                    idx,
                    xfrm: xfrm(sp_pr),
                    lst: m.lst(tx.and_then(|t| t.child(NS_A, "lstStyle"))),
                    body: body_props(tx.and_then(|t| t.child(NS_A, "bodyPr"))),
                });
            }
        }
    }
    v
}

fn find_ph<'a>(phs: &'a [PhInfo], typ: &str, idx: Option<&str>) -> Option<&'a PhInfo> {
    let norm = |t: &str| {
        match t {
            "ctrTitle" => "title",
            "subTitle" | "obj" => "body",
            o => o,
        }
        .to_string()
    };
    if let Some(i) = idx {
        if let Some(p) = phs.iter().find(|p| p.idx.as_deref() == Some(i)) {
            return Some(p);
        }
    }
    phs.iter().find(|p| p.typ == typ).or_else(|| phs.iter().find(|p| norm(&p.typ) == norm(typ)))
}

fn category(typ: &str) -> usize {
    match typ {
        "title" | "ctrTitle" => 0,
        "body" | "subTitle" | "obj" => 1,
        _ => 2,
    }
}

impl<'p> Rd<'p> {
    fn theme(&self, part: &str) -> Theme {
        let mut t = Theme { major: "Calibri Light".into(), minor: "Calibri".into(), ..Default::default() };
        let tp = match self.pkg.rel_by_kind(part, "theme") {
            Some(p) => p,
            None => return t,
        };
        let doc = match self.pkg.read_xml(&tp) {
            Ok(d) => d,
            Err(_) => return t,
        };
        if let Some(cs) = doc.root.find(NS_A, "clrScheme") {
            for c in cs.elements() {
                let dummy = Master {
                    theme: Theme::default(),
                    clrmap: HashMap::new(),
                    styles: Default::default(),
                    phs: Vec::new(),
                    backdrop: Vec::new(),
                    background: None,
                };
                if let Some(v) = dummy.color(c) {
                    t.colors.insert(c.local().to_string(), v);
                }
            }
        }
        if let Some(f) = doc.root.find(NS_A, "majorFont").and_then(|f| f.child(NS_A, "latin")).and_then(|l| l.attr("typeface")) {
            t.major = f.to_string();
        }
        if let Some(f) = doc.root.find(NS_A, "minorFont").and_then(|f| f.child(NS_A, "latin")).and_then(|l| l.attr("typeface")) {
            t.minor = f.to_string();
        }
        t
    }

    fn master(&mut self, part: &str) {
        if self.masters.contains_key(part) {
            return;
        }
        let doc = self
            .pkg
            .read_xml(part)
            .unwrap_or_else(|_| Document::parse("<p:sldMaster xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"/>").expect("static xml"));
        let theme = self.theme(part);
        let mut clrmap = HashMap::new();
        if let Some(cm) = doc.root.child(NS_P, "clrMap") {
            for a in &cm.attrs {
                clrmap.insert(crate::xml::local(&a.name).to_string(), a.value.clone());
            }
        }
        let mut m = Master { theme, clrmap, styles: Default::default(), phs: Vec::new(), backdrop: Vec::new(), background: None };
        if let Some(tx) = doc.root.child(NS_P, "txStyles") {
            for (i, k) in ["titleStyle", "bodyStyle", "otherStyle"].iter().enumerate() {
                m.styles[i] = m.lst(tx.child(NS_P, k));
            }
        } else {
            m.styles = [m.lst(None), m.lst(None), m.lst(None)];
        }
        let csld = doc.root.child(NS_P, "cSld");
        m.background = csld.and_then(|c| c.child(NS_P, "bg")).and_then(|bg| bg.find(NS_A, "solidFill")).and_then(|f| m.color(f));
        let tree = csld.and_then(|c| c.child(NS_P, "spTree"));
        m.phs = ph_infos(&m, tree);
        self.masters.insert(part.to_string(), m);
        if let Some(tree) = tree {
            let mut shapes = Vec::new();
            self.tree(tree, part, part, None, None, &mut shapes, true);
            if let Some(m) = self.masters.get_mut(part) {
                m.backdrop = shapes;
            }
        }
    }

    fn layout(&mut self, part: &str) {
        if self.layouts.contains_key(part) {
            return;
        }
        let master = self.pkg.rel_by_kind(part, "slideMaster").unwrap_or_default();
        self.master(&master);
        let doc = match self.pkg.read_xml(part) {
            Ok(d) => d,
            Err(_) => {
                self.layouts.insert(part.to_string(), Layout { master, phs: Vec::new(), backdrop: Vec::new(), background: None, show_master: true });
                return;
            }
        };
        let csld = doc.root.child(NS_P, "cSld");
        let tree = csld.and_then(|c| c.child(NS_P, "spTree"));
        let (phs, background) = {
            let m = &self.masters[&master];
            (ph_infos(m, tree), csld.and_then(|c| c.child(NS_P, "bg")).and_then(|bg| bg.find(NS_A, "solidFill")).and_then(|f| m.color(f)))
        };
        let show_master = doc.root.attr("showMasterSp") != Some("0");
        self.layouts.insert(part.to_string(), Layout { master: master.clone(), phs, backdrop: Vec::new(), background, show_master });
        if let Some(tree) = tree {
            let mut shapes = Vec::new();
            self.tree(tree, part, &master, Some(part), None, &mut shapes, true);
            if let Some(l) = self.layouts.get_mut(part) {
                l.backdrop = shapes;
            }
        }
    }

    /// Walk a shape tree. `layout` is the layout part for placeholder lookup;
    /// `backdrop` skips placeholders (for master/layout decorations).
    #[allow(clippy::too_many_arguments)]
    fn tree(&mut self, tree: &Element, part: &str, master: &str, layout: Option<&str>, group: Option<[f32; 8]>, out: &mut Vec<Shape>, backdrop: bool) {
        let tf = |x: f32, y: f32, w: f32, h: f32| -> (f32, f32, f32, f32) {
            match group {
                Some([ox, oy, cx, cy, chx, chy, chw, chh]) => {
                    let sx = if chw > 0.0 { cx / chw } else { 1.0 };
                    let sy = if chh > 0.0 { cy / chh } else { 1.0 };
                    (ox + (x - chx) * sx, oy + (y - chy) * sy, w * sx, h * sy)
                }
                None => (x, y, w, h),
            }
        };
        for el in tree.elements() {
            let name =
                el.elements().find(|e| e.local().starts_with("nv")).and_then(|nv| nv.elements().next()).and_then(|c| c.attr("name")).unwrap_or("").to_string();
            match el.local() {
                "sp" | "cxnSp" => {
                    let ph = ph_of(el);
                    if backdrop && ph.is_some() {
                        continue;
                    }
                    let sp_pr = el.child(NS_P, "spPr");
                    let (lph, mph) = match &ph {
                        Some((t, i)) => {
                            let l = layout.and_then(|l| self.layouts.get(l)).and_then(|l| find_ph(&l.phs, t, i.as_deref())).cloned();
                            let m = self.masters.get(master).and_then(|m| find_ph(&m.phs, t, i.as_deref())).cloned();
                            (l, m)
                        }
                        None => (None, None),
                    };
                    let pos = xfrm(sp_pr).or_else(|| lph.as_ref().and_then(|p| p.xfrm)).or_else(|| mph.as_ref().and_then(|p| p.xfrm));
                    let (x, y, w, h) = match pos {
                        Some(p) => tf(p.0, p.1, p.2, p.3),
                        None => continue,
                    };
                    let m = match self.masters.get(master) {
                        Some(m) => m,
                        None => continue,
                    };
                    let geom = match sp_pr.and_then(|s| s.child(NS_A, "prstGeom")).and_then(|g| g.attr("prst")) {
                        Some("ellipse") => Geom::Ellipse,
                        Some("roundRect") => Geom::RoundRect,
                        Some("line") | Some("straightConnector1") => Geom::Line,
                        _ if el.local() == "cxnSp" => Geom::Line,
                        _ => Geom::Rect,
                    };
                    // Style references (p:style) give default fill/line colours.
                    let style = el.child(NS_P, "style");
                    let fill = m.fill(sp_pr).or_else(|| {
                        if sp_pr.is_some_and(|s| s.child(NS_A, "noFill").is_some()) {
                            None
                        } else {
                            style.and_then(|s| s.child(NS_A, "fillRef")).filter(|f| f.attr("idx") != Some("0")).and_then(|f| m.color(f))
                        }
                    });
                    let line = m.line(sp_pr).or_else(|| {
                        let no_line = sp_pr.and_then(|s| s.child(NS_A, "ln")).is_some_and(|l| l.child(NS_A, "noFill").is_some());
                        if no_line {
                            None
                        } else {
                            style.and_then(|s| s.child(NS_A, "lnRef")).filter(|f| f.attr("idx") != Some("0")).and_then(|f| m.color(f)).map(|c| (c, 0.75))
                        }
                    });
                    let typ = ph.as_ref().map(|p| p.0.clone());
                    let content = match el.child(NS_P, "txBody") {
                        Some(tx) => {
                            let cat = typ.as_deref().map(category).unwrap_or(2);
                            let mut chain: Vec<Vec<Lvl>> = vec![m.styles[cat].clone()];
                            if let Some(p) = &mph {
                                chain.push(p.lst.clone());
                            }
                            if let Some(p) = &lph {
                                chain.push(p.lst.clone());
                            }
                            chain.push(m.lst(tx.child(NS_A, "lstStyle")));
                            let mut bp = BodyProps::default();
                            for b in [mph.as_ref().map(|p| p.body.clone()), lph.as_ref().map(|p| p.body.clone()), Some(body_props(tx.child(NS_A, "bodyPr")))]
                                .into_iter()
                                .flatten()
                            {
                                if b.anchor.is_some() {
                                    bp.anchor = b.anchor;
                                }
                                for i in 0..4 {
                                    if b.insets[i].is_some() {
                                        bp.insets[i] = b.insets[i];
                                    }
                                }
                                if b.wrap.is_some() {
                                    bp.wrap = b.wrap;
                                }
                            }
                            let default_anchor = if matches!(typ.as_deref(), Some("title")) || matches!(typ.as_deref(), Some("ctrTitle")) {
                                Anchor::Middle
                            } else {
                                Anchor::Top
                            };
                            let font_scale = tx
                                .child(NS_A, "bodyPr")
                                .and_then(|b| b.child(NS_A, "normAutofit"))
                                .and_then(|n| n.attr("fontScale"))
                                .and_then(|v| v.parse::<f32>().ok())
                                .map(|v| v / 100000.0)
                                .unwrap_or(1.0);
                            let mut tb = text_box(m, tx, &chain, part, self.pkg, font_scale);
                            tb.anchor = bp.anchor.unwrap_or(default_anchor);
                            for i in 0..4 {
                                if let Some(v) = bp.insets[i] {
                                    tb.insets[i] = v;
                                }
                            }
                            tb.wrap = bp.wrap.unwrap_or(true);
                            Content::Text(tb)
                        }
                        None => Content::None,
                    };
                    let mut s = Shape::new(&name, x, y, w, h, content);
                    s.geom = geom;
                    s.fill = fill;
                    s.line = line;
                    s.placeholder = typ.map(|t| Placeholder::parse(&t));
                    out.push(s);
                }
                "pic" => {
                    let sp_pr = el.child(NS_P, "spPr");
                    let (x, y, w, h) = match xfrm(sp_pr) {
                        Some(p) => tf(p.0, p.1, p.2, p.3),
                        None => continue,
                    };
                    let rid = el.find(NS_A, "blip").and_then(|b| b.attr_ns(NS_R, "embed"));
                    let alt = el
                        .elements()
                        .find(|e| e.local() == "nvPicPr")
                        .and_then(|n| n.child(NS_P, "cNvPr"))
                        .and_then(|c| c.attr("descr"))
                        .unwrap_or("")
                        .to_string();
                    let target = rid.and_then(|r| self.pkg.rel_target(part, r));
                    let key = match target {
                        Some(t) => {
                            if !self.media.contains_key(&t) {
                                match self.pkg.read(&t) {
                                    Ok(b) => {
                                        self.media.insert(t.clone(), b);
                                    }
                                    Err(_) => continue,
                                }
                            }
                            t
                        }
                        None => continue,
                    };
                    out.push(Shape::new(&name, x, y, w, h, Content::Picture { key, alt }));
                }
                "graphicFrame" => {
                    let pos = el.child(NS_P, "xfrm").and_then(|x| {
                        let off = x.child(NS_A, "off")?;
                        let ext = x.child(NS_A, "ext")?;
                        Some((emu(off.attr("x")), emu(off.attr("y")), emu(ext.attr("cx")), emu(ext.attr("cy"))))
                    });
                    let (x, y, w, h) = match pos {
                        Some(p) => tf(p.0, p.1, p.2, p.3),
                        None => continue,
                    };
                    if let Some(tbl) = el.find(NS_A, "tbl") {
                        let m = match self.masters.get(master) {
                            Some(m) => m,
                            None => continue,
                        };
                        let cols: Vec<f32> =
                            tbl.child(NS_A, "tblGrid").map(|g| g.children_named(NS_A, "gridCol").map(|c| emu(c.attr("w"))).collect()).unwrap_or_default();
                        let tpr = tbl.child(NS_A, "tblPr");
                        let flag = |k: &str| tpr.and_then(|p| p.attr(k)).is_some_and(|v| v == "1" || v == "true");
                        let header = flag("firstRow");
                        let style_id = tpr.and_then(|p| p.child(NS_A, "tableStyleId")).map(|s| s.text());
                        let parts = m.table_style(self.table_styles.as_ref().map(|d| &d.root), style_id.as_deref().map(str::trim));
                        let nrows = tbl.children_named(NS_A, "tr").count();
                        let mut rows = Vec::new();
                        for (ri, tr) in tbl.children_named(NS_A, "tr").enumerate() {
                            let ncols = tr.children_named(NS_A, "tc").count();
                            let rh = emu(tr.attr("h"));
                            let mut cells = Vec::new();
                            for (ci, tc) in tr.children_named(NS_A, "tc").enumerate() {
                                // Layer the table style parts that apply to this cell.
                                let mut st = TPart::default();
                                let body_row = ri.wrapping_sub(header as usize);
                                let body_col = ci.wrapping_sub(flag("firstCol") as usize);
                                let on = [
                                    true,
                                    flag("bandCol") && body_col % 2 == 0,
                                    flag("bandCol") && body_col % 2 == 1,
                                    flag("bandRow") && body_row % 2 == 0,
                                    flag("bandRow") && body_row % 2 == 1,
                                    flag("firstCol") && ci == 0,
                                    flag("lastCol") && ci + 1 == ncols,
                                    flag("lastRow") && ri + 1 == nrows,
                                    header && ri == 0,
                                ];
                                for (p, _) in parts.iter().zip(on).filter(|x| x.1) {
                                    st.fill = p.fill.or(st.fill);
                                    st.text = p.text.or(st.text);
                                    st.bold = p.bold.or(st.bold);
                                    st.border = p.border.or(st.border);
                                }
                                let chain = vec![m.styles[2].clone()];
                                let mut tb = match tc.child(NS_A, "txBody") {
                                    Some(tx) => text_box(m, tx, &chain, part, self.pkg, 1.0),
                                    None => TextBox::default(),
                                };
                                tb.insets = [7.2, 3.6, 7.2, 3.6];
                                let tcpr = tc.child(NS_A, "tcPr");
                                if let Some(tp) = tcpr {
                                    tb.anchor = match tp.attr("anchor") {
                                        Some("ctr") => Anchor::Middle,
                                        Some("b") => Anchor::Bottom,
                                        _ => Anchor::Top,
                                    };
                                    for (i, k) in ["marL", "marT", "marR", "marB"].iter().enumerate() {
                                        if let Some(v) = tp.attr(k) {
                                            tb.insets[i] = emu(Some(v));
                                        }
                                    }
                                }
                                let own_fill = tcpr.is_some_and(|t| {
                                    t.child(NS_A, "solidFill").is_some() || t.child(NS_A, "noFill").is_some() || t.child(NS_A, "gradFill").is_some()
                                });
                                let fill = if own_fill { m.fill(tcpr) } else { st.fill.flatten() };
                                // Style text colour, unless the runs set their own.
                                let own_color = tc.child(NS_A, "txBody").and_then(|t| t.find(NS_A, "solidFill")).is_some();
                                for p in tb.paras.iter_mut() {
                                    for r in p.runs.iter_mut() {
                                        if let (Some(c), false, false) = (st.text, own_color, own_fill) {
                                            r.color = c;
                                        }
                                        if st.bold == Some(true) {
                                            r.bold = true;
                                        }
                                    }
                                }
                                let span = tc.attr("gridSpan").and_then(|v| v.parse().ok()).unwrap_or(1);
                                let merged = tc.attr("hMerge") == Some("1") || tc.attr("vMerge") == Some("1");
                                cells.push(TableCell { text: tb, fill, border: st.border, span, merged });
                            }
                            rows.push((rh, cells));
                        }
                        out.push(Shape::new(&name, x, y, w, h, Content::Table { cols, rows, header }));
                    } else if let Some(ch) = el.find(NS_C, "chart") {
                        let target = ch.attr_ns(NS_R, "id").and_then(|r| self.pkg.rel_target(part, r));
                        match target.and_then(|t| self.pkg.read_xml(&t).ok()).and_then(|d| read_chart(&d.root)) {
                            Some(c) => out.push(Shape::new(&name, x, y, w, h, Content::Chart(c))),
                            None => self.warnings.push(format!("chart \"{name}\" could not be read; left out")),
                        }
                    } else {
                        let uri = el.find(NS_A, "graphicData").and_then(|g| g.attr("uri")).unwrap_or("");
                        let what = if uri.contains("diagram") {
                            "SmartArt"
                        } else if uri.contains("ole") {
                            "embedded object"
                        } else {
                            "graphic"
                        };
                        self.warnings.push(format!("{what} \"{name}\" is not supported; left out"));
                    }
                }
                "grpSp" => {
                    let gp = el.child(NS_P, "grpSpPr").and_then(|g| g.child(NS_A, "xfrm"));
                    let g = gp.and_then(|x| {
                        let off = x.child(NS_A, "off")?;
                        let ext = x.child(NS_A, "ext")?;
                        let choff = x.child(NS_A, "chOff")?;
                        let chext = x.child(NS_A, "chExt")?;
                        let (ox, oy, cx, cy) = tf(emu(off.attr("x")), emu(off.attr("y")), emu(ext.attr("cx")), emu(ext.attr("cy")));
                        Some([ox, oy, cx, cy, emu(choff.attr("x")), emu(choff.attr("y")), emu(chext.attr("cx")), emu(chext.attr("cy"))])
                    });
                    self.tree(el, part, master, layout, g.or(group), out, backdrop);
                }
                "AlternateContent" => {
                    if let Some(fb) = el.elements().find(|e| e.local() == "Fallback") {
                        self.tree(fb, part, master, layout, group, out, backdrop);
                    }
                }
                _ => {}
            }
        }
    }
}

fn text_box(m: &Master, tx: &Element, chain: &[Vec<Lvl>], part: &str, pkg: &Package, scale: f32) -> TextBox {
    let mut tb = TextBox::default();
    let mut counters = [0u32; 9];
    for p in tx.children_named(NS_A, "p") {
        let ppr = p.child(NS_A, "pPr");
        let level = ppr.and_then(|x| x.attr("lvl")).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).min(8);
        let mut eff = Lvl::default();
        for c in chain {
            eff.over(&c[level]);
        }
        if let Some(pp) = ppr {
            eff.over(&m.ppr(pp));
        }
        let size = eff.size.unwrap_or(18.0) * scale;
        let base_color = eff.color.or_else(|| m.scheme("tx1")).unwrap_or(0);
        let mut tp = TPara::new(size);
        tp.level = level as u8;
        tp.color = base_color;
        tp.align = eff.align.unwrap_or(Align::Left);
        tp.mar_l = eff.mar_l.unwrap_or(0.0);
        tp.indent = eff.indent.unwrap_or(0.0);
        tp.space_before = eff.space_before.unwrap_or(0.0) * scale;
        tp.space_after = eff.space_after.unwrap_or(0.0) * scale;
        tp.line = eff.line.unwrap_or(1.0);
        for r in p.elements() {
            match r.local() {
                "r" | "fld" => {
                    let mut l = eff.clone();
                    if let Some(rp) = r.child(NS_A, "rPr") {
                        m.rpr(rp, &mut l);
                    }
                    let rpr = r.child(NS_A, "rPr");
                    let mut t =
                        TRun::new(&r.child(NS_A, "t").map(|t| t.text()).unwrap_or_default(), l.size.unwrap_or(18.0) * scale, l.color.unwrap_or(base_color));
                    t.bold = l.bold.unwrap_or(false);
                    t.italic = l.italic.unwrap_or(false);
                    t.underline = rpr.and_then(|x| x.attr("u")).is_some_and(|u| u != "none");
                    t.strike = rpr.and_then(|x| x.attr("strike")).is_some_and(|s| s != "noStrike");
                    t.font = l.font.clone();
                    if let Some(cap) = rpr.and_then(|x| x.attr("cap")) {
                        if cap == "all" {
                            t.text = t.text.to_uppercase();
                        }
                    }
                    if let Some(h) = rpr.and_then(|x| x.child(NS_A, "hlinkClick")).and_then(|h| h.attr_ns(NS_R, "id")) {
                        t.link = pkg.rels(part).into_iter().find(|x| x.id == h && x.external).map(|x| x.target);
                    }
                    tp.runs.push(t);
                }
                "br" => {
                    let mut t = TRun::new("", size, base_color);
                    t.br = true;
                    tp.runs.push(t);
                }
                _ => {}
            }
        }
        let has_text = tp.runs.iter().any(|r| !r.text.is_empty());
        match eff.bullet.clone().flatten() {
            Some(c) if has_text => {
                if c == "#" {
                    counters[level] += 1;
                    for x in counters.iter_mut().skip(level + 1) {
                        *x = 0;
                    }
                    tp.bullet = Bullet::Number(counters[level]);
                } else {
                    tp.bullet = Bullet::Char(c);
                }
            }
            _ => {}
        }
        tb.paras.push(tp);
    }
    tb
}

/// Cached values of a chart part (`c:chartSpace`).
pub fn read_chart(root: &Element) -> Option<Chart> {
    let plot = root.find(NS_C, "plotArea")?;
    let (kind, el) = plot.elements().find_map(|e| {
        let k = match e.local() {
            "barChart" | "bar3DChart" => {
                if e.child(NS_C, "barDir").and_then(|d| d.attr("val")) == Some("bar") {
                    Kind::Bar
                } else {
                    Kind::Column
                }
            }
            "lineChart" | "line3DChart" | "areaChart" | "radarChart" => Kind::Line,
            "pieChart" | "pie3DChart" | "doughnutChart" => Kind::Pie,
            "scatterChart" | "bubbleChart" => Kind::Scatter,
            _ => return None,
        };
        Some((k, e))
    })?;
    let pts = |e: Option<&Element>| -> Vec<(usize, String)> {
        let mut v = Vec::new();
        if let Some(e) = e {
            let cache = e.find(NS_C, "strCache").or_else(|| e.find(NS_C, "numCache")).or_else(|| e.find(NS_C, "strLit")).or_else(|| e.find(NS_C, "numLit"));
            if let Some(c) = cache {
                for pt in c.children_named(NS_C, "pt") {
                    let idx = pt.attr("idx").and_then(|i| i.parse().ok()).unwrap_or(v.len());
                    v.push((idx, pt.child(NS_C, "v").map(|x| x.text()).unwrap_or_default()));
                }
            }
        }
        v
    };
    let mut categories: Vec<String> = Vec::new();
    let mut xs = Vec::new();
    let mut series = Vec::new();
    for ser in el.children_named(NS_C, "ser") {
        let name = ser
            .child(NS_C, "tx")
            .map(|t| pts(Some(t)).into_iter().map(|p| p.1).collect::<Vec<_>>().join(" "))
            .filter(|s| !s.is_empty())
            .or_else(|| ser.child(NS_C, "tx").and_then(|t| t.find(NS_C, "v")).map(|v| v.text()))
            .unwrap_or_default();
        let cat = pts(ser.child(NS_C, "cat").or_else(|| ser.child(NS_C, "xVal")));
        let val = pts(ser.child(NS_C, "val").or_else(|| ser.child(NS_C, "yVal")));
        let n = val.iter().map(|p| p.0 + 1).max().unwrap_or(0).max(cat.iter().map(|p| p.0 + 1).max().unwrap_or(0));
        if categories.is_empty() && !cat.is_empty() {
            categories = vec![String::new(); n];
            for (i, t) in &cat {
                if *i < n {
                    categories[*i] = t.clone();
                }
            }
            if kind == Kind::Scatter {
                xs = categories.iter().filter_map(|c| c.parse::<f64>().ok()).collect();
            }
        }
        let mut values = vec![None; n];
        for (i, t) in val {
            if i < n {
                values[i] = t.parse::<f64>().ok();
            }
        }
        series.push(Series { name, values });
    }
    if series.is_empty() {
        return None;
    }
    let title = root.find(NS_C, "title").map(|t| {
        let mut v = Vec::new();
        t.find_all(NS_A, "t", &mut v);
        v.iter().map(|x| x.text()).collect::<String>()
    });
    Some(Chart { kind, title: title.unwrap_or_default(), categories, xs, series, x_title: String::new(), y_title: String::new() })
}

pub fn read(bytes: &[u8]) -> Result<Deck> {
    let pkg = Package::open(bytes)?;
    if pkg.kind() != Some(opc::Kind::PowerPoint) {
        return Err(Error::new("not a PowerPoint presentation"));
    }
    let main = pkg.main_part().ok_or_else(|| Error::new("pptx: no main part"))?;
    let pres = pkg.read_xml(&main)?;
    let mut deck = Deck { width: 720.0, height: 540.0, ..Default::default() };
    if let Some(sz) = pres.root.child(NS_P, "sldSz") {
        deck.width = emu(sz.attr("cx"));
        deck.height = emu(sz.attr("cy"));
    }
    let table_styles = pkg.rel_by_kind(&main, "tableStyles").and_then(|p| pkg.read_xml(&p).ok());
    let mut rd = Rd { pkg: &pkg, masters: HashMap::new(), layouts: HashMap::new(), media: BTreeMap::new(), warnings: Vec::new(), table_styles };
    let ids: Vec<String> = pres
        .root
        .child(NS_P, "sldIdLst")
        .map(|l| l.children_named(NS_P, "sldId").filter_map(|s| s.attr_ns(NS_R, "id").map(String::from)).collect())
        .unwrap_or_default();
    for rid in ids {
        let part = match pkg.rel_target(&main, &rid) {
            Some(p) => p,
            None => continue,
        };
        let doc = match pkg.read_xml(&part) {
            Ok(d) => d,
            Err(e) => {
                rd.warnings.push(format!("{part}: {}", e.0));
                continue;
            }
        };
        let layout = pkg.rel_by_kind(&part, "slideLayout").unwrap_or_default();
        rd.layout(&layout);
        let master = rd.layouts.get(&layout).map(|l| l.master.clone()).unwrap_or_default();
        rd.master(&master);
        let mut slide = Slide::default();
        let csld = doc.root.child(NS_P, "cSld");
        if let Some(tree) = csld.and_then(|c| c.child(NS_P, "spTree")) {
            let mut shapes = Vec::new();
            rd.tree(tree, &part, &master, Some(&layout), None, &mut shapes, false);
            slide.shapes = shapes;
        }
        let m = rd.masters.get(&master);
        let l = rd.layouts.get(&layout);
        slide.background = csld
            .and_then(|c| c.child(NS_P, "bg"))
            .and_then(|bg| bg.find(NS_A, "solidFill"))
            .and_then(|f| m.and_then(|m| m.color(f)))
            .or(l.and_then(|l| l.background))
            .or(m.and_then(|m| m.background));
        let show_master = doc.root.attr("showMasterSp") != Some("0");
        if show_master {
            if l.map_or(true, |l| l.show_master) {
                if let Some(m) = m {
                    slide.backdrop.extend(m.backdrop.iter().cloned());
                }
            }
            if let Some(l) = l {
                slide.backdrop.extend(l.backdrop.iter().cloned());
            }
        }
        // Speaker notes.
        if let Some(np) = pkg.rel_by_kind(&part, "notesSlide") {
            if let Ok(nd) = pkg.read_xml(&np) {
                if let Some(tree) = nd.root.find(NS_P, "spTree") {
                    for sp in tree.children_named(NS_P, "sp") {
                        if ph_of(sp).is_some_and(|(t, _)| t == "body") {
                            if let Some(tx) = sp.child(NS_P, "txBody") {
                                let paras: Vec<String> = tx
                                    .children_named(NS_A, "p")
                                    .map(|p| {
                                        let mut v = Vec::new();
                                        p.find_all(NS_A, "t", &mut v);
                                        v.iter().map(|t| t.text()).collect::<String>()
                                    })
                                    .collect();
                                slide.notes = paras.join("\n").trim().to_string();
                            }
                        }
                    }
                }
            }
        }
        deck.slides.push(slide);
    }
    deck.media = std::mem::take(&mut rd.media);
    deck.warnings = std::mem::take(&mut rd.warnings);
    deck.warnings.dedup();
    if let Some(cp) = pkg.rel_by_kind("", "core-properties") {
        if let Ok(d) = pkg.read_xml(&cp) {
            if let Some(t) = d.root.elements().find(|e| e.local() == "title") {
                deck.title = t.text();
            }
        }
    }
    Ok(deck)
}

/// Text edits on slides and notes.
pub fn edit(bytes: &[u8], ops: &[crate::docx::edit::EditOp]) -> Result<(Vec<u8>, crate::docx::edit::EditReport)> {
    use crate::docx::edit::{EditOp, EditReport};
    let mut pkg = Package::open(bytes)?;
    if pkg.kind() != Some(opc::Kind::PowerPoint) {
        return Err(Error::new("not a PowerPoint presentation"));
    }
    let main = pkg.main_part().ok_or_else(|| Error::new("pptx: no main part"))?;
    let load = |pkg: &Package| -> Vec<(String, Document, bool)> {
        let mut parts = Vec::new();
        for r in pkg.rels(&main) {
            if r.kind() == "slide" && !r.external {
                let sp = opc::resolve_target(&main, &r.target);
                let notes = pkg.rel_by_kind(&sp, "notesSlide");
                parts.push(sp);
                parts.extend(notes);
            }
        }
        parts.into_iter().filter_map(|p| pkg.read_xml(&p).ok().map(|d| (p, d, false))).collect()
    };
    let mut docs = load(&pkg);
    let mut report = EditReport::default();
    for op in ops {
        match op {
            EditOp::Slide(s) => {
                for (p, d, dirty) in &docs {
                    if *dirty {
                        pkg.write_xml(p, d);
                    }
                }
                super::slides::apply(&mut pkg, &main, s, &mut report)?;
                docs = load(&pkg);
            }
            EditOp::Replace { find, replace } => {
                let mut n = 0;
                for (_, d, dirty) in docs.iter_mut() {
                    let k = crate::docx::edit::replace_all(&mut d.root, find, replace);
                    if k > 0 {
                        *dirty = true;
                    }
                    n += k;
                }
                report.changes.push(format!("replaced {n} occurrence(s) of {find:?}"));
            }
            EditOp::Fill(data) => {
                for (_, d, dirty) in docs.iter_mut() {
                    let mut r = EditReport::default();
                    crate::docx::edit::fill(&mut d.root, data, &mut r);
                    if !r.changes.is_empty() {
                        *dirty = true;
                    }
                    report.changes.extend(r.changes);
                    for m in r.missing {
                        if !report.missing.contains(&m) {
                            report.missing.push(m);
                        }
                    }
                }
            }
            _ => {
                return Err(Error::new("for presentations, edit supports replace, fill and slide edits (add_slide, delete_slide, duplicate_slide, move_slide)"))
            }
        }
    }
    for (p, d, dirty) in &docs {
        if *dirty {
            pkg.write_xml(p, d);
        }
    }
    let out = pkg.save();
    read(&out).map_err(|e| Error::new(format!("edit produced an unreadable presentation: {e}")))?;
    Ok((out, report))
}
