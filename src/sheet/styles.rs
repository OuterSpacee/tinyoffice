//! Cell formats from `styles.xml`: number formats, fonts, fills, borders,
//! alignment. New formats are appended so existing indexes stay valid.

use crate::xml::{self, Document, Element, NS_A, NS_S};

/// An sRGB colour 0xRRGGBB.
pub type Rgb = u32;

#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    pub name: String,
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<Rgb>,
}

impl Default for Font {
    fn default() -> Self {
        Font { name: "Calibri".into(), size: 11.0, bold: false, italic: false, underline: false, strike: false, color: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fill {
    /// Solid fill colour (pattern fills other than solid are approximated by their foreground).
    pub color: Option<Rgb>,
    pub pattern: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    pub style: String,
    pub color: Rgb,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Border {
    pub left: Option<Side>,
    pub right: Option<Side>,
    pub top: Option<Side>,
    pub bottom: Option<Side>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Xf {
    pub num_fmt: u32,
    pub font: u32,
    pub fill: u32,
    pub border: u32,
    pub halign: Option<String>,
    pub valign: Option<String>,
    pub wrap: bool,
    pub indent: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Styles {
    pub num_fmts: Vec<(u32, String)>,
    pub fonts: Vec<Font>,
    pub fills: Vec<Fill>,
    pub borders: Vec<Border>,
    pub xfs: Vec<Xf>,
    pub theme: Vec<Rgb>,
    /// Counts present in the source file; entries beyond these are new.
    pub(crate) orig: [usize; 5],
}

/// What a caller wants a cell to look like; turned into an xf index by [`Styles::intern`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleSpec {
    pub num_fmt: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub size: Option<f64>,
    pub font: Option<String>,
    pub color: Option<Rgb>,
    pub fill: Option<Rgb>,
    pub border: bool,
    pub halign: Option<String>,
    pub wrap: bool,
}

pub const DEFAULT_THEME: [Rgb; 12] = [
    0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47, 0x0563C1,
    0x954F72,
];

const INDEXED: [Rgb; 64] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000, 0xFFFFFF, 0xFF0000,
    0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080,
    0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080,
    0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99,
    0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699,
    0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
];

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#');
    let s = if s.len() == 8 { &s[2..] } else { s };
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

pub fn hex(c: Rgb) -> String {
    format!("{:06X}", c & 0xFF_FFFF)
}

/// Apply an Excel/DrawingML tint (-1..1) by adjusting HSL luminance.
pub fn apply_tint(c: Rgb, tint: f64) -> Rgb {
    if tint == 0.0 {
        return c;
    }
    let (h, s, l) = rgb_to_hsl(c);
    let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
    hsl_to_rgb(h, s, l.clamp(0.0, 1.0))
}

pub fn rgb_to_hsl(c: Rgb) -> (f64, f64, f64) {
    let r = ((c >> 16) & 255) as f64 / 255.0;
    let g = ((c >> 8) & 255) as f64 / 255.0;
    let b = (c & 255) as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> Rgb {
    let to = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u32;
    if s == 0.0 {
        let v = to(l);
        return (v << 16) | (v << 8) | v;
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (to(hue(h + 1.0 / 3.0)) << 16) | (to(hue(h)) << 8) | to(hue(h - 1.0 / 3.0))
}

/// Read theme colours (in Excel's theme index order) from a theme part.
pub fn theme_colors(doc: &Document) -> Vec<Rgb> {
    let mut out = DEFAULT_THEME.to_vec();
    let scheme = match doc.root.find(NS_A, "clrScheme") {
        Some(s) => s,
        None => return out,
    };
    let get = |name: &str| -> Option<Rgb> {
        let e = scheme.child(NS_A, name)?;
        for c in e.elements() {
            match c.local() {
                "srgbClr" => return c.attr("val").and_then(parse_hex),
                "sysClr" => return c.attr("lastClr").and_then(parse_hex),
                _ => {}
            }
        }
        None
    };
    let order = ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];
    for (i, n) in order.iter().enumerate() {
        if let Some(c) = get(n) {
            out[i] = c;
        }
    }
    out
}

impl Styles {
    /// Styles for a brand-new workbook (one default font, the two required fills).
    pub fn default_new() -> Styles {
        Styles {
            num_fmts: Vec::new(),
            fonts: vec![Font::default()],
            fills: vec![Fill { color: None, pattern: "none".into() }, Fill { color: None, pattern: "gray125".into() }],
            borders: vec![Border::default()],
            xfs: vec![Xf::default()],
            theme: DEFAULT_THEME.to_vec(),
            orig: [0; 5],
        }
    }

    fn color(&self, e: &Element) -> Option<Rgb> {
        let tint = e.attr("tint").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0);
        let base = if let Some(rgb) = e.attr("rgb") {
            parse_hex(rgb)?
        } else if let Some(t) = e.attr("theme") {
            let i: usize = t.parse().ok()?;
            *self.theme.get(i)?
        } else {
            let ix = e.attr("indexed")?;
            let i: usize = ix.parse().ok()?;
            match i {
                64 => 0x000000,
                65 => 0xFFFFFF,
                _ => *INDEXED.get(i)?,
            }
        };
        Some(apply_tint(base, tint))
    }

    pub fn parse(doc: &Document, theme: Vec<Rgb>) -> Styles {
        let mut st = Styles { theme, ..Default::default() };
        let root = &doc.root;
        if let Some(nf) = root.child(NS_S, "numFmts") {
            for e in nf.children_named(NS_S, "numFmt") {
                if let (Some(id), Some(code)) = (e.attr("numFmtId").and_then(|v| v.parse().ok()), e.attr("formatCode")) {
                    st.num_fmts.push((id, code.to_string()));
                }
            }
        }
        if let Some(fs) = root.child(NS_S, "fonts") {
            for f in fs.children_named(NS_S, "font") {
                let mut font = Font { name: String::new(), size: 11.0, ..Default::default() };
                for p in f.elements() {
                    let val = p.attr("val");
                    let on = val.map_or(true, |v| v != "0" && v != "false");
                    match p.local() {
                        "name" => font.name = val.unwrap_or("").to_string(),
                        "sz" => font.size = val.and_then(|v| v.parse().ok()).unwrap_or(11.0),
                        "b" => font.bold = on,
                        "i" => font.italic = on,
                        "u" => font.underline = val != Some("none"),
                        "strike" => font.strike = on,
                        "color" => font.color = st.color(p),
                        _ => {}
                    }
                }
                if font.name.is_empty() {
                    font.name = "Calibri".into();
                }
                st.fonts.push(font);
            }
        }
        if let Some(fs) = root.child(NS_S, "fills") {
            for f in fs.children_named(NS_S, "fill") {
                let mut fill = Fill::default();
                if let Some(p) = f.child(NS_S, "patternFill") {
                    fill.pattern = p.attr("patternType").unwrap_or("none").to_string();
                    if fill.pattern != "none" {
                        fill.color = p.child(NS_S, "fgColor").and_then(|c| st.color(c));
                        if fill.color.is_none() {
                            fill.color = p.child(NS_S, "bgColor").and_then(|c| st.color(c));
                        }
                        if fill.pattern == "gray125" || fill.pattern == "gray0625" {
                            fill.color = None;
                        }
                    }
                } else if let Some(g) = f.child(NS_S, "gradientFill") {
                    // Approximate a gradient by its first stop.
                    fill.pattern = "solid".into();
                    fill.color = g.find(NS_S, "color").and_then(|c| st.color(c));
                }
                st.fills.push(fill);
            }
        }
        if let Some(bs) = root.child(NS_S, "borders") {
            for b in bs.children_named(NS_S, "border") {
                let side = |name: &str| -> Option<Side> {
                    let e = b.child(NS_S, name)?;
                    let style = e.attr("style")?.to_string();
                    if style == "none" {
                        return None;
                    }
                    let color = e.child(NS_S, "color").and_then(|c| st.color(c)).unwrap_or(0);
                    Some(Side { style, color })
                };
                st.borders.push(Border {
                    left: side("left").or_else(|| side("start")),
                    right: side("right").or_else(|| side("end")),
                    top: side("top"),
                    bottom: side("bottom"),
                });
            }
        }
        if let Some(xs) = root.child(NS_S, "cellXfs") {
            for x in xs.children_named(NS_S, "xf") {
                let num = |n: &str| x.attr(n).and_then(|v| v.parse().ok()).unwrap_or(0);
                let mut xf = Xf { num_fmt: num("numFmtId"), font: num("fontId"), fill: num("fillId"), border: num("borderId"), ..Default::default() };
                if let Some(a) = x.child(NS_S, "alignment") {
                    xf.halign = a.attr("horizontal").map(|s| s.to_string());
                    xf.valign = a.attr("vertical").map(|s| s.to_string());
                    xf.wrap = a.attr("wrapText").is_some_and(|v| v == "1" || v == "true");
                    xf.indent = a.attr("indent").and_then(|v| v.parse().ok()).unwrap_or(0);
                }
                st.xfs.push(xf);
            }
        }
        if st.fonts.is_empty() {
            st.fonts.push(Font::default());
        }
        if st.xfs.is_empty() {
            st.xfs.push(Xf::default());
        }
        st.orig = [st.num_fmts.len(), st.fonts.len(), st.fills.len(), st.borders.len(), st.xfs.len()];
        st
    }

    pub fn xf(&self, style: u32) -> &Xf {
        static DEF: Xf = Xf { num_fmt: 0, font: 0, fill: 0, border: 0, halign: None, valign: None, wrap: false, indent: 0 };
        self.xfs.get(style as usize).unwrap_or(&DEF)
    }

    pub fn font(&self, style: u32) -> Font {
        self.fonts.get(self.xf(style).font as usize).cloned().unwrap_or_default()
    }

    pub fn fill(&self, style: u32) -> Option<Rgb> {
        self.fills.get(self.xf(style).fill as usize).and_then(|f| f.color)
    }

    pub fn border(&self, style: u32) -> Border {
        self.borders.get(self.xf(style).border as usize).cloned().unwrap_or_default()
    }

    /// Number format code for a cell format.
    pub fn num_fmt_code(&self, style: u32) -> String {
        let id = self.xf(style).num_fmt;
        if let Some((_, c)) = self.num_fmts.iter().find(|(i, _)| *i == id) {
            return c.clone();
        }
        super::numfmt::builtin(id).unwrap_or("General").to_string()
    }

    fn num_fmt_id(&mut self, code: &str) -> u32 {
        for id in 0..50 {
            if super::numfmt::builtin(id) == Some(code) {
                return id;
            }
        }
        if let Some((id, _)) = self.num_fmts.iter().find(|(_, c)| c == code) {
            return *id;
        }
        let id = self.num_fmts.iter().map(|(i, _)| *i + 1).max().unwrap_or(164).max(164);
        self.num_fmts.push((id, code.to_string()));
        id
    }

    /// Find or create a cell format matching the spec, based on `base`.
    pub fn intern(&mut self, spec: &StyleSpec, base: u32) -> u32 {
        let mut xf = self.xf(base).clone();
        if let Some(code) = &spec.num_fmt {
            xf.num_fmt = self.num_fmt_id(code);
        }
        let mut font = self.fonts.get(xf.font as usize).cloned().unwrap_or_default();
        let before = font.clone();
        if spec.bold {
            font.bold = true;
        }
        if spec.italic {
            font.italic = true;
        }
        if spec.underline {
            font.underline = true;
        }
        if let Some(s) = spec.size {
            font.size = s;
        }
        if let Some(n) = &spec.font {
            font.name = n.clone();
        }
        if spec.color.is_some() {
            font.color = spec.color;
        }
        if font != before {
            xf.font = match self.fonts.iter().position(|f| *f == font) {
                Some(i) => i as u32,
                None => {
                    self.fonts.push(font);
                    (self.fonts.len() - 1) as u32
                }
            };
        }
        if let Some(c) = spec.fill {
            let fill = Fill { color: Some(c), pattern: "solid".into() };
            xf.fill = match self.fills.iter().position(|f| *f == fill) {
                Some(i) => i as u32,
                None => {
                    self.fills.push(fill);
                    (self.fills.len() - 1) as u32
                }
            };
        }
        if spec.border {
            let s = Some(Side { style: "thin".into(), color: 0x000000 });
            let b = Border { left: s.clone(), right: s.clone(), top: s.clone(), bottom: s };
            xf.border = match self.borders.iter().position(|x| *x == b) {
                Some(i) => i as u32,
                None => {
                    self.borders.push(b);
                    (self.borders.len() - 1) as u32
                }
            };
        }
        if spec.halign.is_some() {
            xf.halign = spec.halign.clone();
        }
        if spec.wrap {
            xf.wrap = true;
        }
        match self.xfs.iter().position(|x| *x == xf) {
            Some(i) => i as u32,
            None => {
                self.xfs.push(xf);
                (self.xfs.len() - 1) as u32
            }
        }
    }

    pub fn has_new(&self) -> bool {
        self.num_fmts.len() > self.orig[0]
            || self.fonts.len() > self.orig[1]
            || self.fills.len() > self.orig[2]
            || self.borders.len() > self.orig[3]
            || self.xfs.len() > self.orig[4]
    }

    fn font_xml(f: &Font, p: &str) -> String {
        let q = |n: &str| xml::qn(p, n);
        let mut s = format!("<{}>", q("font"));
        if f.bold {
            s.push_str(&format!("<{}/>", q("b")));
        }
        if f.italic {
            s.push_str(&format!("<{}/>", q("i")));
        }
        if f.strike {
            s.push_str(&format!("<{}/>", q("strike")));
        }
        if f.underline {
            s.push_str(&format!("<{}/>", q("u")));
        }
        s.push_str(&format!("<{} val=\"{}\"/>", q("sz"), crate::json::fmt_num(f.size)));
        match f.color {
            Some(c) => s.push_str(&format!("<{} rgb=\"FF{}\"/>", q("color"), hex(c))),
            None => s.push_str(&format!("<{} theme=\"1\"/>", q("color"))),
        }
        s.push_str(&format!("<{} val=\"{}\"/>", q("name"), xml::esc(&f.name)));
        s.push_str(&format!("<{} val=\"2\"/>", q("family")));
        s.push_str(&format!("</{}>", q("font")));
        s
    }

    fn fill_xml(f: &Fill, p: &str) -> String {
        let q = |n: &str| xml::qn(p, n);
        match f.color {
            Some(c) => format!(
                "<{0}><{1} patternType=\"solid\"><{2} rgb=\"FF{3}\"/><{4} indexed=\"64\"/></{1}></{0}>",
                q("fill"),
                q("patternFill"),
                q("fgColor"),
                hex(c),
                q("bgColor")
            ),
            None => format!("<{}><{} patternType=\"{}\"/></{}>", q("fill"), q("patternFill"), xml::esc(if f.pattern.is_empty() { "none" } else { &f.pattern }), q("fill")),
        }
    }

    fn border_xml(b: &Border, p: &str) -> String {
        let q = |n: &str| xml::qn(p, n);
        let side = |name: &str, s: &Option<Side>| match s {
            Some(s) => format!("<{0} style=\"{1}\"><{2} rgb=\"FF{3}\"/></{0}>", q(name), xml::esc(&s.style), q("color"), hex(s.color)),
            None => format!("<{}/>", q(name)),
        };
        format!(
            "<{0}>{1}{2}{3}{4}<{5}/></{0}>",
            q("border"),
            side("left", &b.left),
            side("right", &b.right),
            side("top", &b.top),
            side("bottom", &b.bottom),
            q("diagonal")
        )
    }

    fn xf_xml(x: &Xf, p: &str) -> String {
        let q = |n: &str| xml::qn(p, n);
        let mut s = format!(
            "<{} numFmtId=\"{}\" fontId=\"{}\" fillId=\"{}\" borderId=\"{}\" xfId=\"0\"",
            q("xf"),
            x.num_fmt,
            x.font,
            x.fill,
            x.border
        );
        if x.num_fmt != 0 {
            s.push_str(" applyNumberFormat=\"1\"");
        }
        if x.font != 0 {
            s.push_str(" applyFont=\"1\"");
        }
        if x.fill != 0 {
            s.push_str(" applyFill=\"1\"");
        }
        if x.border != 0 {
            s.push_str(" applyBorder=\"1\"");
        }
        if x.halign.is_some() || x.valign.is_some() || x.wrap || x.indent > 0 {
            s.push_str(&format!(" applyAlignment=\"1\"><{}", q("alignment")));
            if let Some(h) = &x.halign {
                s.push_str(&format!(" horizontal=\"{}\"", xml::esc(h)));
            }
            if let Some(v) = &x.valign {
                s.push_str(&format!(" vertical=\"{}\"", xml::esc(v)));
            }
            if x.wrap {
                s.push_str(" wrapText=\"1\"");
            }
            if x.indent > 0 {
                s.push_str(&format!(" indent=\"{}\"", x.indent));
            }
            s.push_str(&format!("/></{}>", q("xf")));
        } else {
            s.push_str("/>");
        }
        s
    }

    /// A complete styles.xml for a new workbook.
    pub fn to_xml(&self) -> Vec<u8> {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        s.push_str(&format!("<styleSheet xmlns=\"{NS_S}\">"));
        if !self.num_fmts.is_empty() {
            s.push_str(&format!("<numFmts count=\"{}\">", self.num_fmts.len()));
            for (id, code) in &self.num_fmts {
                s.push_str(&format!("<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>", id, xml::esc(code)));
            }
            s.push_str("</numFmts>");
        }
        s.push_str(&format!("<fonts count=\"{}\">", self.fonts.len()));
        for f in &self.fonts {
            s.push_str(&Self::font_xml(f, ""));
        }
        s.push_str("</fonts>");
        s.push_str(&format!("<fills count=\"{}\">", self.fills.len()));
        for f in &self.fills {
            s.push_str(&Self::fill_xml(f, ""));
        }
        s.push_str("</fills>");
        s.push_str(&format!("<borders count=\"{}\">", self.borders.len()));
        for b in &self.borders {
            s.push_str(&Self::border_xml(b, ""));
        }
        s.push_str("</borders>");
        s.push_str("<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>");
        s.push_str(&format!("<cellXfs count=\"{}\">", self.xfs.len()));
        for x in &self.xfs {
            s.push_str(&Self::xf_xml(x, ""));
        }
        s.push_str("</cellXfs>");
        s.push_str("<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>");
        s.push_str("<dxfs count=\"0\"/><tableStyles count=\"0\" defaultTableStyle=\"TableStyleMedium2\" defaultPivotStyle=\"PivotStyleLight16\"/>");
        s.push_str("</styleSheet>");
        s.into_bytes()
    }

    /// Append entries created since loading to an existing styles.xml document.
    pub fn append_to(&self, doc: &mut Document) -> Result<(), crate::Error> {
        let p = doc.root.prefix_for(NS_S).unwrap_or_default();
        let ns = NS_S;
        fn section<'a>(root: &'a mut Element, name: &str, p: &str, ns: &str, before: &[&str]) -> &'a mut Element {
            if root.child(ns, name).is_none() {
                // Insert before the first following section that exists, else append.
                let pos = root.children.iter().position(|n| matches!(n, xml::Node::Element(e) if before.contains(&e.local())));
                let el = Element::new_ns(&xml::qn(p, name), ns);
                match pos {
                    Some(i) => root.children.insert(i, xml::Node::Element(el)),
                    None => root.children.push(xml::Node::Element(el)),
                }
            }
            root.child_mut(ns, name).expect("section just ensured")
        }
        let parse_frag = |s: &str| -> Result<Element, crate::Error> {
            let wrapped = format!("<r xmlns{}=\"{}\">{}</r>", if p.is_empty() { String::new() } else { format!(":{p}") }, ns, s);
            let d = Document::parse(&wrapped)?;
            let el = d.root.elements().next().cloned();
            el.ok_or_else(|| crate::Error::new("styles: bad fragment"))
        };
        let order_after_numfmts = ["fonts", "fills", "borders", "cellStyleXfs", "cellXfs", "cellStyles", "dxfs", "tableStyles", "colors", "extLst"];
        if self.num_fmts.len() > self.orig[0] {
            let sec = section(&mut doc.root, "numFmts", &p, ns, &order_after_numfmts);
            for (id, code) in &self.num_fmts[self.orig[0]..] {
                let el = parse_frag(&format!("<{} numFmtId=\"{}\" formatCode=\"{}\"/>", xml::qn(&p, "numFmt"), id, xml::esc(code)))?;
                sec.push(el);
            }
            let n = sec.elements().count().to_string();
            sec.set_attr("count", &n);
        }
        let groups: [(&str, usize, Vec<String>); 4] = [
            ("fonts", self.orig[1], self.fonts[self.orig[1]..].iter().map(|f| Self::font_xml(f, &p)).collect()),
            ("fills", self.orig[2], self.fills[self.orig[2]..].iter().map(|f| Self::fill_xml(f, &p)).collect()),
            ("borders", self.orig[3], self.borders[self.orig[3]..].iter().map(|b| Self::border_xml(b, &p)).collect()),
            ("cellXfs", self.orig[4], self.xfs[self.orig[4]..].iter().map(|x| Self::xf_xml(x, &p)).collect()),
        ];
        for (name, _, items) in groups.iter() {
            if items.is_empty() {
                continue;
            }
            let idx = order_after_numfmts.iter().position(|n| n == name).unwrap_or(0);
            let sec = section(&mut doc.root, name, &p, ns, &order_after_numfmts[idx + 1..]);
            for it in items {
                sec.push(parse_frag(it)?);
            }
            let n = sec.elements().count().to_string();
            sec.set_attr("count", &n);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_and_hsl() {
        assert_eq!(apply_tint(0x4472C4, 0.0), 0x4472C4);
        assert_eq!(apply_tint(0x000000, 0.5), 0x808080);
        let (h, s, l) = rgb_to_hsl(0x4472C4);
        assert_eq!(hsl_to_rgb(h, s, l), 0x4472C4);
    }

    #[test]
    fn intern_and_roundtrip() {
        let mut st = Styles::default_new();
        let a = st.intern(&StyleSpec { num_fmt: Some("0.00%".into()), ..Default::default() }, 0);
        let b = st.intern(&StyleSpec { num_fmt: Some("0.00%".into()), ..Default::default() }, 0);
        assert_eq!(a, b);
        assert_eq!(st.num_fmt_code(a), "0.00%");
        let c = st.intern(&StyleSpec { num_fmt: Some("yyyy-mm-dd".into()), bold: true, fill: Some(0xFFFF00), border: true, ..Default::default() }, 0);
        assert_eq!(st.num_fmt_code(c), "yyyy-mm-dd");
        let doc = Document::parse_bytes(&st.to_xml()).unwrap();
        let back = Styles::parse(&doc, DEFAULT_THEME.to_vec());
        assert_eq!(back.num_fmt_code(c), "yyyy-mm-dd");
        assert!(back.font(c).bold);
        assert_eq!(back.fill(c), Some(0xFFFF00));
        assert!(back.border(c).top.is_some());
    }

    #[test]
    fn append_keeps_existing() {
        let mut st = Styles::default_new();
        st.intern(&StyleSpec { bold: true, ..Default::default() }, 0);
        let bytes = st.to_xml();
        let mut doc = Document::parse_bytes(&bytes).unwrap();
        let mut loaded = Styles::parse(&doc, DEFAULT_THEME.to_vec());
        let n = loaded.intern(&StyleSpec { num_fmt: Some("0.000".into()), ..Default::default() }, 1);
        assert!(loaded.has_new());
        loaded.append_to(&mut doc).unwrap();
        let again = Styles::parse(&doc, DEFAULT_THEME.to_vec());
        assert_eq!(again.num_fmt_code(n), "0.000");
        assert!(again.font(n).bold);
        assert!(again.font(1).bold);
    }
}
