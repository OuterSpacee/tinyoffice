//! PresentationML (.pptx): a slide model, reader, writer, Markdown/JSON
//! builders, text output and rendering.

pub mod read;
pub mod render;
pub mod slides;
pub mod write;

use crate::chart::Chart;
use crate::docx::{self, Align, Block, Inline};
use crate::json::Json;
use crate::{Error, Result};
use std::collections::BTreeMap;

pub use read::read;
pub use write::write;

pub const EMU_PER_PT: f32 = 12700.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Anchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub size: f32,
    pub color: u32,
    pub font: Option<String>,
    pub link: Option<String>,
    /// A line break (`a:br`) instead of text.
    pub br: bool,
}

impl TRun {
    pub fn new(text: &str, size: f32, color: u32) -> TRun {
        TRun { text: text.into(), bold: false, italic: false, underline: false, strike: false, size, color, font: None, link: None, br: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Bullet {
    None,
    Char(String),
    /// Auto-numbered, with the number of this item.
    Number(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TPara {
    pub runs: Vec<TRun>,
    pub level: u8,
    pub bullet: Bullet,
    pub align: Align,
    /// Size for an empty paragraph.
    pub size: f32,
    pub color: u32,
    /// Left margin and first-line indent (negative = hanging), points.
    pub mar_l: f32,
    pub indent: f32,
    pub space_before: f32,
    pub space_after: f32,
    /// Line spacing as a multiple.
    pub line: f32,
}

impl TPara {
    pub fn new(size: f32) -> TPara {
        TPara {
            runs: Vec::new(),
            level: 0,
            bullet: Bullet::None,
            align: Align::Left,
            size,
            color: 0,
            mar_l: 0.0,
            indent: 0.0,
            space_before: 0.0,
            space_after: 0.0,
            line: 1.0,
        }
    }
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| if r.br { "\n" } else { r.text.as_str() }).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    pub paras: Vec<TPara>,
    pub anchor: Anchor,
    /// Left, top, right, bottom insets in points.
    pub insets: [f32; 4],
    pub wrap: bool,
}

impl Default for TextBox {
    fn default() -> Self {
        TextBox { paras: Vec::new(), anchor: Anchor::Top, insets: [7.2, 3.6, 7.2, 3.6], wrap: true }
    }
}

impl TextBox {
    pub fn text(&self) -> String {
        self.paras.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableCell {
    pub text: TextBox,
    pub fill: Option<u32>,
    /// Border colour from the table style (None: thin grey).
    pub border: Option<u32>,
    pub span: u32,
    pub merged: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Placeholder {
    Title,
    CenterTitle,
    SubTitle,
    Body,
    Other(String),
}

impl Placeholder {
    pub fn parse(t: &str) -> Placeholder {
        match t {
            "title" => Placeholder::Title,
            "ctrTitle" => Placeholder::CenterTitle,
            "subTitle" => Placeholder::SubTitle,
            "body" | "obj" | "" => Placeholder::Body,
            o => Placeholder::Other(o.to_string()),
        }
    }
    pub fn is_title(&self) -> bool {
        matches!(self, Placeholder::Title | Placeholder::CenterTitle)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Geom {
    #[default]
    Rect,
    RoundRect,
    Ellipse,
    Line,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(TextBox),
    Picture { key: String, alt: String },
    Table { cols: Vec<f32>, rows: Vec<(f32, Vec<TableCell>)>, header: bool },
    Chart(Chart),
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub geom: Geom,
    pub fill: Option<u32>,
    pub line: Option<(u32, f32)>,
    pub placeholder: Option<Placeholder>,
    pub content: Content,
}

impl Shape {
    pub fn new(name: &str, x: f32, y: f32, w: f32, h: f32, content: Content) -> Shape {
        Shape { name: name.into(), x, y, w, h, geom: Geom::Rect, fill: None, line: None, placeholder: None, content }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Slide {
    pub shapes: Vec<Shape>,
    pub notes: String,
    pub background: Option<u32>,
    /// Shapes from the slide's layout and master (logos, decorations),
    /// drawn behind the slide's own shapes.
    pub backdrop: Vec<Shape>,
}

impl Slide {
    pub fn title(&self) -> Option<String> {
        self.shapes.iter().find(|s| s.placeholder.as_ref().is_some_and(|p| p.is_title())).and_then(|s| match &s.content {
            Content::Text(t) => Some(t.text().replace('\n', " ")),
            _ => None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Deck {
    /// Slide size in points.
    pub width: f32,
    pub height: f32,
    pub slides: Vec<Slide>,
    /// Image bytes by key (part name).
    pub media: BTreeMap<String, Vec<u8>>,
    pub title: String,
    pub warnings: Vec<String>,
}

// ------------------------------------------------------------------ building

pub const TEXT: u32 = 0x262626;
pub const ACCENT: u32 = 0x1F3A5F;
const MARGIN: f32 = 48.0;

struct Builder<'a> {
    load: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    deck: Deck,
    /// Images already loaded (by the Markdown parser), by name.
    preloaded: BTreeMap<String, Vec<u8>>,
}

fn runs_from(inlines: &[Inline], size: f32, color: u32) -> Vec<TRun> {
    let mut out = Vec::new();
    for i in inlines {
        match i {
            Inline::Text(r) => {
                let mut t = TRun::new(&r.text, size, r.props.color.filter(|_| r.link.is_some()).unwrap_or(color));
                t.bold = r.props.bold;
                t.italic = r.props.italic;
                t.strike = r.props.strike;
                t.underline = r.props.underline && r.link.is_none();
                if r.code {
                    t.font = Some("Courier New".into());
                }
                t.link = r.link.clone();
                out.push(t);
            }
            Inline::Break(_) => {
                let mut t = TRun::new("", size, color);
                t.br = true;
                out.push(t);
            }
            Inline::Tab(_) => out.push(TRun::new("\t", size, color)),
            _ => {}
        }
    }
    out
}

/// Estimated height of a text box's paragraphs at a size, for fitting.
fn text_height(paras: &[TPara], width: f32, scale: f32) -> f32 {
    let mut fs = crate::render::font::FontSet::standard_only();
    let mut h = 0.0;
    for p in paras {
        let size = p.size * scale;
        let avail = (width - p.mar_l * scale - 14.4).max(20.0);
        let mut lines = 1.0;
        let mut x = 0.0;
        for r in &p.runs {
            if r.br {
                lines += 1.0;
                x = 0.0;
                continue;
            }
            let st = crate::render::font::Style::new(crate::render::font::Family::of(r.font.as_deref().unwrap_or("Arial")), r.bold, r.italic);
            for word in r.text.split_inclusive(' ') {
                let rr = fs.runs(word, st);
                let w: f32 = rr.iter().map(|(f, t)| fs.width(*f, t, size)).sum();
                if x + w > avail && x > 0.0 {
                    lines += 1.0;
                    x = 0.0;
                }
                x += w;
            }
        }
        h += lines * size * 1.2 * p.line + (p.space_before + p.space_after) * scale;
    }
    h + 7.2
}

fn fit(paras: &mut [TPara], width: f32, height: f32) {
    let mut scale = 1.0;
    while scale > 0.45 && text_height(paras, width, scale) > height {
        scale -= 0.05;
    }
    if scale < 1.0 {
        for p in paras.iter_mut() {
            p.size = (p.size * scale).round().max(8.0);
            p.mar_l *= scale;
            p.indent *= scale;
            p.space_before *= scale;
            p.space_after *= scale;
            for r in p.runs.iter_mut() {
                r.size = (r.size * scale).round().max(8.0);
            }
        }
    }
}

fn text_shape(name: &str, x: f32, y: f32, w: f32, h: f32, paras: Vec<TPara>, ph: Option<Placeholder>, anchor: Anchor) -> Shape {
    let mut s = Shape::new(name, x, y, w, h, Content::Text(TextBox { paras, anchor, ..Default::default() }));
    s.placeholder = ph;
    s
}

impl<'a> Builder<'a> {
    fn image(&mut self, src: &str) -> Option<(String, f32, f32)> {
        let bytes = match self.preloaded.get(src) {
            Some(b) => b.clone(),
            None => (self.load)(src)?,
        };
        let kind = crate::image::sniff(&bytes);
        if !matches!(kind, crate::image::Kind::Png | crate::image::Kind::Jpeg | crate::image::Kind::Gif) {
            self.deck.warnings.push(format!("unsupported image format: {src}"));
            return None;
        }
        let (w, h) = crate::image::dimensions(&bytes).unwrap_or((400, 300));
        let key = format!("ppt/media/image{}.{}", self.deck.media.len() + 1, kind.ext());
        self.deck.media.insert(key.clone(), bytes);
        Some((key, w as f32 * 0.75, h as f32 * 0.75))
    }

    /// One slide from a title, body blocks, optional visuals and notes.
    #[allow(clippy::too_many_arguments)]
    fn slide(
        &mut self,
        title: &str,
        subtitle: Option<&str>,
        body: Vec<TPara>,
        images: Vec<(String, String)>,
        tables: Vec<(Vec<Vec<String>>, Vec<Align>)>,
        charts: Vec<Chart>,
        notes: String,
        title_slide: bool,
    ) {
        let (sw, sh) = (self.deck.width, self.deck.height);
        let mut s = Slide { notes, ..Default::default() };
        if title_slide {
            let mut tp = TPara::new(40.0);
            tp.align = Align::Center;
            tp.runs.push(TRun { bold: true, ..TRun::new(title, 40.0, ACCENT) });
            let mut tps = vec![tp];
            fit(&mut tps, sw - 2.0 * MARGIN, sh * 0.3);
            s.shapes.push(text_shape("Title 1", MARGIN, sh * 0.22, sw - 2.0 * MARGIN, sh * 0.3, tps, Some(Placeholder::CenterTitle), Anchor::Bottom));
            if let Some(sub) = subtitle {
                let mut paras = Vec::new();
                for line in sub.lines().filter(|l| !l.trim().is_empty()) {
                    let mut p = TPara::new(22.0);
                    p.align = Align::Center;
                    p.color = 0x595959;
                    p.runs.push(TRun::new(line.trim(), 22.0, 0x595959));
                    paras.push(p);
                }
                fit(&mut paras, sw - 2.0 * MARGIN, sh * 0.22);
                s.shapes.push(text_shape("Subtitle 2", MARGIN, sh * 0.56, sw - 2.0 * MARGIN, sh * 0.22, paras, Some(Placeholder::SubTitle), Anchor::Top));
            }
            self.deck.slides.push(s);
            return;
        }
        let title_h = 64.0;
        if !title.is_empty() {
            let mut tp = TPara::new(32.0);
            tp.runs.push(TRun { bold: true, ..TRun::new(title, 32.0, ACCENT) });
            let mut tps = vec![tp];
            fit(&mut tps, sw - 2.0 * MARGIN, title_h);
            s.shapes.push(text_shape("Title 1", MARGIN, 24.0, sw - 2.0 * MARGIN, title_h, tps, Some(Placeholder::Title), Anchor::Bottom));
        }
        let top = if title.is_empty() { 32.0 } else { 24.0 + title_h + 16.0 };
        let avail_h = sh - top - 32.0;
        let visuals = images.len() + tables.len() + charts.len();
        let full_w = sw - 2.0 * MARGIN;
        let (text_w, vis_x, vis_w) = if body.is_empty() {
            (0.0, MARGIN, full_w)
        } else if visuals > 0 {
            (full_w * 0.48, MARGIN + full_w * 0.52, full_w * 0.48)
        } else {
            (full_w, 0.0, 0.0)
        };
        if !body.is_empty() {
            let mut paras = body;
            fit(&mut paras, text_w, avail_h);
            s.shapes.push(text_shape("Content Placeholder 2", MARGIN, top, text_w, avail_h, paras, Some(Placeholder::Body), Anchor::Top));
        }
        if visuals > 0 {
            let each_h = (avail_h - 12.0 * (visuals as f32 - 1.0)) / visuals as f32;
            let mut y = top;
            let mut n = 0;
            for (src, alt) in images {
                n += 1;
                if let Some((key, iw, ih)) = self.image(&src) {
                    let k = (vis_w / iw).min(each_h / ih).min(1.5);
                    let (w, h) = (iw * k, ih * k);
                    s.shapes.push(Shape::new(
                        &format!("Picture {}", n + 2),
                        vis_x + (vis_w - w) / 2.0,
                        y + (each_h - h) / 2.0,
                        w,
                        h,
                        Content::Picture { key, alt },
                    ));
                } else {
                    self.deck.warnings.push(format!("image not found: {src}"));
                }
                y += each_h + 12.0;
            }
            for (t, aligns) in tables {
                n += 1;
                let ncols = t.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
                let row_h = (each_h / t.len().max(1) as f32).clamp(14.0, 36.0);
                let size = (row_h * 0.5).clamp(9.0, 16.0);
                let rows = t
                    .iter()
                    .enumerate()
                    .map(|(ri, r)| {
                        let cells = (0..ncols)
                            .map(|c| {
                                let text = r.get(c).cloned().unwrap_or_default();
                                let mut p = TPara::new(size);
                                let mut run = TRun::new(&text, size, if ri == 0 { 0xFFFFFF } else { TEXT });
                                run.bold = ri == 0;
                                p.runs.push(run);
                                match aligns.get(c) {
                                    Some(a) if *a != Align::Left => p.align = *a,
                                    _ => {
                                        let t = text.trim().trim_start_matches(['$', '€', '£', '-']).trim_end_matches(['%', 'k', 'K', 'M']).replace(',', "");
                                        if ri > 0 && !t.is_empty() && t.parse::<f64>().is_ok() {
                                            p.align = Align::Right;
                                        }
                                    }
                                }
                                TableCell {
                                    text: TextBox { paras: vec![p], anchor: Anchor::Middle, insets: [5.0, 2.0, 5.0, 2.0], wrap: true },
                                    fill: Some(if ri == 0 {
                                        ACCENT
                                    } else if ri % 2 == 0 {
                                        0xE9EDF3
                                    } else {
                                        0xFFFFFF
                                    }),
                                    border: None,
                                    span: 1,
                                    merged: false,
                                }
                            })
                            .collect();
                        (row_h, cells)
                    })
                    .collect::<Vec<_>>();
                let h = row_h * rows.len() as f32;
                s.shapes.push(Shape::new(
                    &format!("Table {}", n + 2),
                    vis_x,
                    y,
                    vis_w,
                    h,
                    Content::Table { cols: vec![vis_w / ncols as f32; ncols], rows, header: true },
                ));
                y += each_h + 12.0;
            }
            for c in charts {
                n += 1;
                s.shapes.push(Shape::new(&format!("Chart {}", n + 2), vis_x, y, vis_w, each_h, Content::Chart(c)));
                y += each_h + 12.0;
            }
        }
        self.deck.slides.push(s);
    }

    /// A slide from Markdown blocks (already split per slide).
    fn md_slide(&mut self, blocks: Vec<Block>, first: bool) {
        let mut title = String::new();
        let mut title_level = 9;
        let mut body = Vec::new();
        let mut images = Vec::new();
        let mut tables = Vec::new();
        let mut notes = String::new();
        let mut in_notes = false;
        let mut plain = Vec::new();
        let mut numbers: BTreeMap<(u32, u8), u32> = BTreeMap::new();
        for b in blocks {
            match b {
                Block::Para(p) => {
                    let text = p.text();
                    if in_notes {
                        if !notes.is_empty() {
                            notes.push('\n');
                        }
                        notes.push_str(text.trim());
                        continue;
                    }
                    let lower = text.trim_start().to_ascii_lowercase();
                    if p.heading.is_none() && (lower.starts_with("notes:") || lower.starts_with("note:")) {
                        in_notes = true;
                        notes = text.trim_start()[text.trim_start().find(':').map_or(0, |i| i + 1)..].trim().to_string();
                        continue;
                    }
                    if let Some(h) = p.heading {
                        if title.is_empty() {
                            title = text.trim().to_string();
                            title_level = h;
                            continue;
                        }
                        plain.push(text.trim().to_string());
                        // Later headings become bold lines in the body.
                        let mut tp = TPara::new(24.0);
                        tp.space_before = 6.0;
                        tp.runs.push(TRun { bold: true, ..TRun::new(text.trim(), 24.0, ACCENT) });
                        body.push(tp);
                        continue;
                    }
                    for i in &p.inlines {
                        if let Inline::Image(img) = i {
                            images.push((img.part.clone(), img.alt.clone()));
                        }
                    }
                    let runs = runs_from(&p.inlines, 22.0, TEXT);
                    if runs.iter().all(|r| r.text.trim().is_empty() && !r.br) {
                        continue;
                    }
                    let mut tp = TPara::new(22.0);
                    tp.color = TEXT;
                    tp.space_before = 6.0;
                    if let Some(l) = &p.list {
                        let lvl = l.level.min(4);
                        tp.level = lvl;
                        let size = [22.0, 20.0, 18.0, 16.0, 16.0][lvl as usize];
                        tp.size = size;
                        tp.mar_l = 27.0 + 27.0 * lvl as f32;
                        tp.indent = -27.0;
                        tp.bullet = if l.ordered {
                            let n = numbers.entry((l.num_id, lvl)).or_insert(0);
                            *n += 1;
                            Bullet::Number(*n)
                        } else if l.marker == docx::md_parse::TASK_OPEN || l.marker == docx::md_parse::TASK_DONE {
                            Bullet::Char(l.marker.clone())
                        } else {
                            Bullet::Char(["•", "–", "•", "–", "•"][lvl as usize].into())
                        };
                        tp.runs = runs_from(&p.inlines, size, TEXT);
                    } else {
                        tp.runs = runs;
                        if p.code_block {
                            tp.size = 16.0;
                            tp.space_before = 0.0;
                            for r in tp.runs.iter_mut() {
                                r.font = Some("Courier New".into());
                                r.size = 16.0;
                            }
                        }
                    }
                    if p.list.is_none() && !p.code_block {
                        plain.push(text.clone());
                    }
                    body.push(tp);
                }
                Block::Table(t) => {
                    let rows: Vec<Vec<String>> = t
                        .rows
                        .iter()
                        .map(|r| {
                            r.cells
                                .iter()
                                .map(|c| {
                                    c.blocks.iter().filter_map(|b| if let Block::Para(p) = b { Some(p.text()) } else { None }).collect::<Vec<_>>().join(" ")
                                })
                                .collect()
                        })
                        .collect();
                    let aligns: Vec<Align> = t
                        .rows
                        .get(1)
                        .or(t.rows.first())
                        .map(|r| {
                            r.cells
                                .iter()
                                .map(|c| c.blocks.iter().find_map(|b| if let Block::Para(p) = b { Some(p.props.align) } else { None }).unwrap_or(Align::Left))
                                .collect()
                        })
                        .unwrap_or_default();
                    tables.push((rows, aligns));
                }
            }
        }
        // Images inside paragraphs were added as body text too; drop empty ones.
        body.retain(|p| p.runs.iter().any(|r| !r.text.trim().is_empty() || r.br));
        let only_title = body.iter().all(|p| p.bullet == Bullet::None) && images.is_empty() && tables.is_empty() && title_level <= 1;
        if first && only_title && !title.is_empty() {
            let sub = plain.join("\n");
            self.slide(&title, if sub.is_empty() { None } else { Some(&sub) }, Vec::new(), Vec::new(), Vec::new(), Vec::new(), notes, true);
            return;
        }
        let imgs: Vec<(String, String)> = images;
        self.slide(&title, None, body, imgs, tables, Vec::new(), notes, false);
    }
}

fn split_slides(md: &str) -> Vec<String> {
    let mut slides = Vec::new();
    let mut cur = String::new();
    let mut fence = false;
    let has_rule = md.lines().any(|l| l.trim() == "---");
    let mut front = md.starts_with("---\n") || md.starts_with("---\r\n");
    for (i, line) in md.lines().enumerate() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
        }
        if front {
            // YAML front matter.
            if i > 0 && (t == "---" || t == "...") {
                front = false;
            }
            continue;
        }
        let new_slide = !fence && if has_rule { t == "---" } else { (t.starts_with("# ") || t.starts_with("## ")) && !cur.trim().is_empty() };
        if new_slide {
            if !cur.trim().is_empty() {
                slides.push(std::mem::take(&mut cur));
            }
            cur.clear();
            if has_rule {
                continue;
            }
        }
        cur.push_str(line);
        cur.push('\n');
    }
    if !cur.trim().is_empty() {
        slides.push(cur);
    }
    slides
}

fn new_deck(size: Option<&str>) -> Result<Deck> {
    let (w, h) = match size.unwrap_or("16:9") {
        "16:9" | "wide" | "widescreen" => (960.0, 540.0),
        "4:3" | "standard" => (720.0, 540.0),
        "16:10" => (720.0, 450.0),
        o => return Err(Error::new(format!("unknown slide size {o:?} (16:9, 4:3, 16:10)"))),
    };
    Ok(Deck { width: w, height: h, ..Default::default() })
}

/// Build a deck from Markdown: slides are separated by `---` lines, or
/// start at each `#`/`##` heading. A first slide holding only a `#`
/// heading (and plain lines) becomes a title slide. `Notes:` starts the
/// speaker notes of a slide.
pub fn from_markdown(md: &str, load: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<Deck> {
    let mut b = Builder { load, deck: new_deck(None)?, preloaded: BTreeMap::new() };
    let mut title = String::new();
    let input = docx::md_parse::MdInput { load_image: load, page: docx::Page { width: 100000.0, ..docx::Page::a4() } };
    for (i, chunk) in split_slides(md).iter().enumerate() {
        let d = docx::md_parse::parse(chunk, &input);
        b.deck.warnings.extend(d.warnings.iter().cloned());
        let blocks = d.body;
        // Images are keyed by their part names per chunk; make them unique.
        for blk in &blocks {
            if let Block::Para(p) = blk {
                for inl in &p.inlines {
                    if let Inline::Image(img) = inl {
                        if let Some(m) = d.media.get(&img.part) {
                            b.preloaded.insert(img.part.clone(), m.bytes.clone());
                        }
                    }
                }
            }
        }
        if i == 0 {
            if let Some(Block::Para(p)) = blocks.iter().find(|b| matches!(b, Block::Para(p) if p.heading.is_some())) {
                title = p.text();
            }
        }
        b.md_slide(blocks, i == 0);
    }
    if b.deck.slides.is_empty() {
        b.deck.slides.push(Slide::default());
    }
    b.deck.title = title;
    Ok(b.deck)
}

fn json_text(v: &Json) -> String {
    match v {
        Json::Str(s) => s.clone(),
        Json::Num(n) => crate::json::fmt_num(*n),
        Json::Null => String::new(),
        o => o.to_string(),
    }
}

fn bullets(items: &[Json], level: u8, out: &mut Vec<TPara>) {
    for it in items {
        match it {
            Json::Arr(sub) => bullets(sub, (level + 1).min(4), out),
            other => {
                let size = [22.0, 20.0, 18.0, 16.0, 16.0][level as usize];
                let mut p = TPara::new(size);
                p.level = level;
                p.mar_l = 27.0 + 27.0 * level as f32;
                p.indent = -27.0;
                p.space_before = 6.0;
                p.bullet = Bullet::Char(["•", "–", "•", "–", "•"][level as usize].into());
                let input = docx::md_parse::MdInput { load_image: &|_| None, page: docx::Page::a4() };
                let mut bld = docx::md_parse::Builder::new(&input);
                let inl = docx::md_parse::inlines(&json_text(other), &docx::RunProps::default(), &mut bld);
                p.runs = runs_from(&inl, size, TEXT);
                out.push(p);
            }
        }
    }
}

/// Build a deck from a JSON spec:
/// `{"title", "size": "16:9", "slides": [{"title", "subtitle", "bullets": [..], "text": "md",
///   "image": "a.png", "table": [[..]], "chart": {..}, "notes": ".."}]}`.
pub fn from_json(j: &Json, load: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<Deck> {
    let mut b = Builder { load, deck: new_deck(j.get_str("size"))?, preloaded: BTreeMap::new() };
    b.deck.title = j.get_str("title").unwrap_or("").to_string();
    let slides = j.get("slides").and_then(|s| s.arr()).ok_or_else(|| Error::new("\"slides\" must be an array"))?;
    for (i, s) in slides.iter().enumerate() {
        let ctx = |m: &str| Error::new(format!("slide {}: {m}", i + 1));
        let title = s.get_str("title").unwrap_or("");
        let notes = s.get_str("notes").unwrap_or("").to_string();
        let layout = s.get_str("layout").unwrap_or("");
        if layout == "title" || (s.get("subtitle").is_some() && s.get("bullets").is_none() && s.get("text").is_none()) {
            b.slide(title, s.get_str("subtitle"), Vec::new(), Vec::new(), Vec::new(), Vec::new(), notes, true);
            continue;
        }
        let mut body = Vec::new();
        if let Some(t) = s.get_str("text") {
            let input = docx::md_parse::MdInput { load_image: &|_| None, page: docx::Page::a4() };
            let d = docx::md_parse::parse(t, &input);
            for blk in d.body {
                if let Block::Para(p) = blk {
                    let mut tp = TPara::new(20.0);
                    tp.space_before = 6.0;
                    tp.runs = runs_from(&p.inlines, 20.0, TEXT);
                    if let Some(l) = &p.list {
                        tp.level = l.level.min(4);
                        tp.mar_l = 27.0 + 27.0 * tp.level as f32;
                        tp.indent = -27.0;
                        tp.bullet = Bullet::Char("•".into());
                    }
                    body.push(tp);
                }
            }
        }
        if let Some(items) = s.get("bullets") {
            let items = items.arr().ok_or_else(|| ctx("\"bullets\" must be an array"))?;
            bullets(items, 0, &mut body);
        }
        let images: Vec<(String, String)> = match s.get("image") {
            Some(Json::Str(p)) => vec![(p.clone(), s.get_str("alt").unwrap_or("").to_string())],
            Some(Json::Arr(a)) => a.iter().filter_map(|x| x.str().map(|p| (p.to_string(), String::new()))).collect(),
            _ => Vec::new(),
        };
        let tables: Vec<(Vec<Vec<String>>, Vec<Align>)> = match s.get("table") {
            Some(Json::Arr(rows)) => {
                vec![(rows.iter().map(|r| r.arr().map(|c| c.iter().map(json_text).collect()).unwrap_or_else(|| vec![json_text(r)])).collect(), Vec::new())]
            }
            Some(_) => return Err(ctx("\"table\" must be an array of rows")),
            None => Vec::new(),
        };
        let charts = match s.get("chart") {
            Some(c) => vec![Chart::from_json(c).map_err(|e| ctx(&e.0))?],
            None => Vec::new(),
        };
        for (src, _) in &images {
            if load(src).is_none() {
                return Err(ctx(&format!("image {src:?} could not be loaded")));
            }
        }
        b.slide(title, None, body, images, tables, charts, notes, false);
    }
    Ok(b.deck)
}

// ------------------------------------------------------------------ output

/// Paragraph text with Markdown emphasis and links.
fn para_md(p: &TPara) -> String {
    let mut s = String::new();
    for r in &p.runs {
        if r.br {
            s.push_str(" / ");
            continue;
        }
        let t = r.text.as_str();
        if t.trim().is_empty() {
            s.push_str(t);
            continue;
        }
        let lead = &t[..t.len() - t.trim_start().len()];
        let trail = &t[t.trim_end().len()..];
        let mut core = t.trim().to_string();
        if r.bold {
            core = format!("**{core}**");
        }
        if r.italic {
            core = format!("*{core}*");
        }
        if let Some(u) = &r.link {
            core = format!("[{core}]({u})");
        }
        s.push_str(lead);
        s.push_str(&core);
        s.push_str(trail);
    }
    s
}

fn shape_lines(s: &Shape, out: &mut Vec<String>) {
    match &s.content {
        Content::Text(t) => {
            for p in &t.paras {
                let text = para_md(p);
                if text.trim().is_empty() {
                    continue;
                }
                let indent = "  ".repeat(p.level as usize);
                match &p.bullet {
                    Bullet::Char(_) => out.push(format!("{indent}- {}", text.trim())),
                    Bullet::Number(n) => out.push(format!("{indent}{n}. {}", text.trim())),
                    Bullet::None => out.push(format!("{indent}{}", text.trim())),
                }
            }
        }
        Content::Table { rows, .. } => {
            for (ri, (_, cells)) in rows.iter().enumerate() {
                let cs: Vec<String> = cells.iter().map(|c| c.text.text().replace('\n', " ").replace('|', "\\|")).collect();
                out.push(format!("| {} |", cs.join(" | ")));
                if ri == 0 {
                    out.push(format!("|{}", " --- |".repeat(cs.len())));
                }
            }
        }
        Content::Picture { alt, .. } => out.push(format!("[image{}]", if alt.is_empty() { String::new() } else { format!(": {alt}") })),
        Content::Chart(c) => {
            out.push(format!("[{} chart{}]", c.kind.name(), if c.title.is_empty() { String::new() } else { format!(": {}", c.title) }));
            let mut head = vec![String::new()];
            head.extend(c.series.iter().map(|s| s.name.clone()));
            out.push(format!("| {} |", head.join(" | ")));
            out.push(format!("|{}", " --- |".repeat(head.len())));
            for (k, cat) in c.categories.iter().enumerate() {
                let mut row = vec![cat.clone()];
                row.extend(c.series.iter().map(|s| s.values.get(k).copied().flatten().map(crate::json::fmt_num).unwrap_or_default()));
                out.push(format!("| {} |", row.join(" | ")));
            }
        }
        Content::None => {}
    }
}

/// Lines of text per slide, used by `diff`.
pub fn lines(d: &Deck) -> Vec<String> {
    let mut out = Vec::new();
    for (i, s) in d.slides.iter().enumerate() {
        out.push(format!("## Slide {}: {}", i + 1, s.title().unwrap_or_default()));
        for sh in &s.shapes {
            if sh.placeholder.as_ref().is_some_and(|p| p.is_title()) {
                continue;
            }
            shape_lines(sh, &mut out);
        }
        if !s.notes.is_empty() {
            out.push(format!("Notes: {}", s.notes.replace('\n', " / ")));
        }
    }
    out
}

pub fn to_markdown(d: &Deck) -> String {
    let mut s = String::new();
    for (i, sl) in d.slides.iter().enumerate() {
        if i > 0 {
            while s.ends_with("\n\n") {
                s.pop();
            }
            s.push_str("\n---\n\n");
        }
        match sl.title() {
            Some(t) if !t.trim().is_empty() => s.push_str(&format!("{} {}\n\n", if i == 0 { "#" } else { "##" }, t.trim())),
            _ => s.push_str(&format!("<!-- slide {} -->\n\n", i + 1)),
        }
        let mut lines = Vec::new();
        for sh in &sl.shapes {
            if sh.placeholder.as_ref().is_some_and(|p| p.is_title()) {
                continue;
            }
            let before = lines.len();
            shape_lines(sh, &mut lines);
            if lines.len() > before {
                lines.push(String::new());
            }
        }
        for l in lines {
            s.push_str(&l);
            s.push('\n');
        }
        if !sl.notes.trim().is_empty() {
            s.push_str(&format!("Notes: {}\n", sl.notes.trim()));
        }
    }
    s
}

pub fn to_text(d: &Deck) -> String {
    let mut s = String::new();
    for (i, sl) in d.slides.iter().enumerate() {
        s.push_str(&format!("--- slide {} ---\n", i + 1));
        for sh in &sl.shapes {
            match &sh.content {
                Content::Text(t) => {
                    for p in &t.paras {
                        let txt = p.text();
                        if !txt.trim().is_empty() {
                            s.push_str(&"  ".repeat(p.level as usize));
                            s.push_str(&txt);
                            s.push('\n');
                        }
                    }
                }
                _ => {
                    let mut v = Vec::new();
                    shape_lines(sh, &mut v);
                    for l in v {
                        s.push_str(&l);
                        s.push('\n');
                    }
                }
            }
        }
        if !sl.notes.trim().is_empty() {
            s.push_str(&format!("[notes] {}\n", sl.notes.trim()));
        }
    }
    s
}

pub fn to_json(d: &Deck) -> Json {
    let slides = d
        .slides
        .iter()
        .map(|sl| {
            let shapes = sl
                .shapes
                .iter()
                .map(|sh| {
                    let mut j = Json::obj().with("name", sh.name.as_str());
                    if let Some(p) = &sh.placeholder {
                        j.set(
                            "placeholder",
                            match p {
                                Placeholder::Title => "title".to_string(),
                                Placeholder::CenterTitle => "ctrTitle".into(),
                                Placeholder::SubTitle => "subTitle".into(),
                                Placeholder::Body => "body".into(),
                                Placeholder::Other(o) => o.clone(),
                            },
                        );
                    }
                    j.set("box_pt", Json::Arr(vec![sh.x.into(), sh.y.into(), sh.w.into(), sh.h.into()]));
                    match &sh.content {
                        Content::Text(t) => {
                            let paras: Vec<Json> = t
                                .paras
                                .iter()
                                .map(|p| {
                                    let mut o = Json::obj().with("text", p.text());
                                    if p.level > 0 {
                                        o.set("level", p.level as usize);
                                    }
                                    if p.bullet != Bullet::None {
                                        o.set("bullet", true);
                                    }
                                    o
                                })
                                .collect();
                            j.set("paragraphs", Json::Arr(paras));
                        }
                        Content::Picture { alt, key } => {
                            j.set("picture", key.as_str());
                            if !alt.is_empty() {
                                j.set("alt", alt.as_str());
                            }
                        }
                        Content::Table { rows, .. } => {
                            j.set(
                                "table",
                                Json::Arr(rows.iter().map(|(_, cells)| Json::Arr(cells.iter().map(|c| Json::from(c.text.text())).collect())).collect()),
                            );
                        }
                        Content::Chart(c) => j.set("chart", c.to_json()),
                        Content::None => {}
                    }
                    j
                })
                .collect();
            let mut o = Json::obj().with("title", sl.title().unwrap_or_default()).with("shapes", Json::Arr(shapes));
            if !sl.notes.is_empty() {
                o.set("notes", sl.notes.as_str());
            }
            o
        })
        .collect();
    Json::obj().with("type", "presentation").with("size_pt", Json::Arr(vec![d.width.into(), d.height.into()])).with("slides", Json::Arr(slides))
}

pub fn outline(d: &Deck) -> Json {
    let slides = d
        .slides
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut words = 0;
            let (mut pics, mut tables, mut charts) = (0, 0, 0);
            for sh in &s.shapes {
                match &sh.content {
                    Content::Text(t) => words += t.text().split_whitespace().count(),
                    Content::Picture { .. } => pics += 1,
                    Content::Table { .. } => tables += 1,
                    Content::Chart(_) => charts += 1,
                    Content::None => {}
                }
            }
            let mut j = Json::obj().with("slide", i + 1).with("title", s.title().unwrap_or_default()).with("words", words);
            if pics > 0 {
                j.set("pictures", pics);
            }
            if tables > 0 {
                j.set("tables", tables);
            }
            if charts > 0 {
                j.set("charts", charts);
            }
            if !s.notes.is_empty() {
                j.set("notes", true);
            }
            j
        })
        .collect();
    Json::obj().with("type", "presentation").with("size_pt", Json::Arr(vec![d.width.into(), d.height.into()])).with("slides", Json::Arr(slides))
}

pub fn outline_text(j: &Json) -> String {
    let mut s = String::new();
    let size = j.get("size_pt").and_then(|x| x.arr()).map(|a| format!("{}x{} pt", a[0].num().unwrap_or(0.0), a[1].num().unwrap_or(0.0))).unwrap_or_default();
    let slides = j.get("slides").and_then(|x| x.arr()).unwrap_or(&[]);
    let plural = if slides.len() == 1 { "" } else { "s" };
    s.push_str(&format!("presentation: {} slide{plural}, {size}\n", slides.len()));
    for sl in slides {
        let mut extra = Vec::new();
        for k in ["pictures", "tables", "charts"] {
            if let Some(n) = sl.get_num(k) {
                let k = if n == 1.0 { &k[..k.len() - 1] } else { k };
                extra.push(format!("{n} {k}"));
            }
        }
        if sl.get_bool("notes") == Some(true) {
            extra.push("notes".into());
        }
        s.push_str(&format!(
            "  {:>3}. {} ({} word{}{}{})\n",
            sl.get_num("slide").unwrap_or(0.0),
            sl.get_str("title").filter(|t| !t.is_empty()).unwrap_or("(no title)"),
            sl.get_num("words").unwrap_or(0.0),
            if sl.get_num("words") == Some(1.0) { "" } else { "s" },
            if extra.is_empty() { "" } else { ", " },
            extra.join(", ")
        ));
    }
    s
}

/// Replace text and fill `{{placeholders}}` in slides and notes, keeping
/// formatting (same rules as for Word documents).
pub fn edit(bytes: &[u8], ops: &[docx::edit::EditOp]) -> Result<(Vec<u8>, docx::edit::EditReport)> {
    read::edit(bytes, ops)
}
