//! WordprocessingML (.docx): a document model, reader, writer, Markdown
//! conversion and in-place editing.
//!
//! The model is what tinyoffice understands of a document: paragraphs with
//! resolved formatting, runs, lists, tables, images, notes, comments and
//! tracked changes. Editing works on the original XML instead (see [`edit`]),
//! so formatting the model does not capture is never lost.

pub mod edit;
pub mod markdown;
pub mod md_parse;
pub mod read;
pub mod spec;
pub mod write;

use crate::json::Json;
use std::collections::BTreeMap;

pub use read::read;
pub use write::write;

/// Points per twip (1/20 pt).
pub const TWIP: f32 = 1.0 / 20.0;
/// EMUs per point.
pub const EMU_PER_PT: f32 = 12700.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

impl Align {
    pub fn parse(s: &str) -> Align {
        match s {
            "center" => Align::Center,
            "right" | "end" => Align::Right,
            "both" | "distribute" | "justify" => Align::Justify,
            _ => Align::Left,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
            Align::Justify => "justify",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VAlign {
    #[default]
    Baseline,
    Super,
    Sub,
}

/// Character formatting, fully resolved (styles applied).
#[derive(Clone, Debug, PartialEq)]
pub struct RunProps {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Font size in points.
    pub size: f32,
    pub color: Option<u32>,
    pub font: Option<String>,
    pub highlight: Option<u32>,
    pub valign: VAlign,
    pub caps: bool,
    pub small_caps: bool,
    pub hidden: bool,
}

impl Default for RunProps {
    fn default() -> Self {
        RunProps {
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            size: 11.0,
            color: None,
            font: None,
            highlight: None,
            valign: VAlign::Baseline,
            caps: false,
            small_caps: false,
            hidden: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineSpacing {
    /// Multiple of single spacing.
    Auto(f32),
    Exact(f32),
    AtLeast(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabKind {
    Left,
    Center,
    Right,
    /// Aligns the decimal point (the text before the first '.').
    Decimal,
}

/// A tab stop: position from the left edge of the text column, in points.
#[derive(Clone, Debug, PartialEq)]
pub struct TabStop {
    pub pos: f32,
    pub kind: TabKind,
    /// Character repeated across the gap ('.', '-', '_').
    pub leader: Option<char>,
}

/// Paragraph formatting, fully resolved. Lengths are in points.
#[derive(Clone, Debug, PartialEq)]
pub struct ParaProps {
    pub align: Align,
    pub space_before: f32,
    pub space_after: f32,
    pub line: LineSpacing,
    pub ind_left: f32,
    pub ind_right: f32,
    /// First-line indent; negative for a hanging indent.
    pub ind_first: f32,
    pub keep_next: bool,
    pub page_break_before: bool,
    pub shading: Option<u32>,
    pub border_bottom: bool,
    /// Custom tab stops, sorted by position (default stops every half inch
    /// follow them).
    pub tabs: Vec<TabStop>,
}

impl Default for ParaProps {
    fn default() -> Self {
        ParaProps {
            align: Align::Left,
            space_before: 0.0,
            space_after: 0.0,
            line: LineSpacing::Auto(1.0),
            ind_left: 0.0,
            ind_right: 0.0,
            ind_first: 0.0,
            keep_next: false,
            page_break_before: false,
            shading: None,
            border_bottom: false,
            tabs: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Insert,
    Delete,
}

/// A tracked change wrapping a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    pub author: String,
    pub date: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub props: RunProps,
    pub link: Option<String>,
    pub change: Option<Change>,
    /// Inline code (from Markdown, or a run in a monospace font).
    pub code: bool,
}

impl Run {
    pub fn new(text: &str, props: RunProps) -> Run {
        Run { text: text.to_string(), props, link: None, change: None, code: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakKind {
    Line,
    Page,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Page,
    NumPages,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    /// Package part holding the image bytes (key into [`Doc::media`]).
    pub part: String,
    pub width: f32,
    pub height: f32,
    pub alt: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(Run),
    Tab(RunProps),
    Break(BreakKind),
    Image(Image),
    FootnoteRef(String),
    EndnoteRef(String),
    CommentStart(String),
    CommentEnd(String),
    Field(FieldKind, RunProps),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListInfo {
    pub num_id: u32,
    pub level: u8,
    pub ordered: bool,
    /// The marker as Word would show it ("1.", "a)", "•").
    pub marker: String,
    /// This item's counter at its own level (1 for the first item).
    pub number: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Para {
    pub style: Option<String>,
    pub props: ParaProps,
    /// Default run formatting of the paragraph (style + paragraph mark), used
    /// for empty paragraphs and list markers.
    pub mark: RunProps,
    /// Heading level 1-9 (0 for a document title).
    pub heading: Option<u8>,
    pub list: Option<ListInfo>,
    pub inlines: Vec<Inline>,
    /// Block quote depth from Markdown or a "Quote" style.
    pub quote: bool,
    /// Code block (monospace, keeps whitespace).
    pub code_block: bool,
}

impl Para {
    pub fn new(props: ParaProps, mark: RunProps) -> Para {
        Para { style: None, props, mark, heading: None, list: None, inlines: Vec::new(), quote: false, code_block: false }
    }

    /// Visible text of the paragraph (deleted text excluded).
    pub fn text(&self) -> String {
        let mut s = String::new();
        for i in &self.inlines {
            match i {
                Inline::Text(r) if !matches!(r.change, Some(Change { kind: ChangeKind::Delete, .. })) => s.push_str(&r.text),
                Inline::Tab(_) => s.push('\t'),
                Inline::Break(_) => s.push('\n'),
                _ => {}
            }
        }
        s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VMerge {
    #[default]
    None,
    Restart,
    Continue,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Cell {
    pub blocks: Vec<Block>,
    pub span: u32,
    pub vmerge: VMerge,
    pub shading: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub header: bool,
    pub height: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Table {
    pub rows: Vec<Row>,
    /// Column widths in points.
    pub grid: Vec<f32>,
    pub borders: bool,
    /// Colour of the border lines (0 is Word's "auto", black).
    pub border_color: u32,
    /// Space above and below the content of every cell, in points: the
    /// table's top and bottom cell margins. Word's default is 0.
    pub cell_pad: (f32, f32),
    pub align: Align,
}

/// Border colour of the "Table Grid" style tinyoffice writes.
pub const GRID_COLOR: u32 = 0xA6A6A6;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(Para),
    Table(Table),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: String,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub date: String,
    pub blocks: Vec<Block>,
}

/// Page geometry in points.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub width: f32,
    pub height: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
    pub header: f32,
    pub footer: f32,
}

impl Page {
    pub fn a4() -> Page {
        Page { width: 595.3, height: 841.9, top: 72.0, right: 72.0, bottom: 72.0, left: 72.0, header: 35.4, footer: 35.4 }
    }
    pub fn letter() -> Page {
        Page { width: 612.0, height: 792.0, top: 72.0, right: 72.0, bottom: 72.0, left: 72.0, header: 36.0, footer: 36.0 }
    }
    /// Named size ("A4", "Letter", "Legal", "A3", "A5"), optionally landscape.
    pub fn named(name: &str, landscape: bool) -> Option<Page> {
        let (w, h) = match name.to_ascii_lowercase().as_str() {
            "a4" => (595.3, 841.9),
            "letter" => (612.0, 792.0),
            "legal" => (612.0, 1008.0),
            "a3" => (841.9, 1190.6),
            "a5" => (419.5, 595.3),
            _ => return None,
        };
        let mut p = Page::a4();
        if landscape {
            p.width = h;
            p.height = w;
        } else {
            p.width = w;
            p.height = h;
        }
        Some(p)
    }
}

impl Default for Page {
    fn default() -> Self {
        Page::letter()
    }
}

/// Header or footer variants.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct HeaderFooter {
    pub default: Vec<Block>,
    pub first: Option<Vec<Block>>,
    pub even: Option<Vec<Block>>,
}

impl HeaderFooter {
    pub fn is_empty(&self) -> bool {
        self.default.is_empty() && self.first.is_none() && self.even.is_none()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaFile {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Doc {
    pub body: Vec<Block>,
    pub footnotes: Vec<Note>,
    pub endnotes: Vec<Note>,
    pub comments: Vec<Comment>,
    pub page: Page,
    pub header: HeaderFooter,
    pub footer: HeaderFooter,
    /// Different first page header/footer.
    pub title_page: bool,
    /// Image bytes by part name.
    pub media: BTreeMap<String, MediaFile>,
    pub title: String,
    pub warnings: Vec<String>,
}

impl Doc {
    /// Every paragraph in the body, including inside tables, in order.
    pub fn paragraphs(&self) -> Vec<&Para> {
        fn walk<'a>(blocks: &'a [Block], out: &mut Vec<&'a Para>) {
            for b in blocks {
                match b {
                    Block::Para(p) => out.push(p),
                    Block::Table(t) => {
                        for r in &t.rows {
                            for c in &r.cells {
                                walk(&c.blocks, out);
                            }
                        }
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.body, &mut out);
        out
    }

    pub fn text(&self) -> String {
        markdown::to_text(self)
    }
}

/// Colour as `RRGGBB`.
pub fn hex(c: u32) -> String {
    format!("{c:06X}")
}

pub fn parse_color(s: &str) -> Option<u32> {
    if s.eq_ignore_ascii_case("auto") {
        return None;
    }
    crate::sheet::styles::parse_hex(s)
}

/// Highlight names Word uses for `w:highlight`.
pub fn highlight_color(name: &str) -> Option<u32> {
    Some(match name {
        "yellow" => 0xFFFF00,
        "green" => 0x00FF00,
        "cyan" => 0x00FFFF,
        "magenta" => 0xFF00FF,
        "blue" => 0x0000FF,
        "red" => 0xFF0000,
        "darkBlue" => 0x000080,
        "darkCyan" => 0x008080,
        "darkGreen" => 0x008000,
        "darkMagenta" => 0x800080,
        "darkRed" => 0x800000,
        "darkYellow" => 0x808000,
        "darkGray" => 0x808080,
        "lightGray" => 0xC0C0C0,
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        _ => return None,
    })
}

/// JSON view of the document structure.
pub fn to_json(doc: &Doc) -> Json {
    fn runs(p: &Para) -> Json {
        let mut arr = Json::Arr(Vec::new());
        for i in &p.inlines {
            let j = match i {
                Inline::Text(r) => {
                    let mut o = Json::obj().with("text", r.text.as_str());
                    if r.props.bold {
                        o.set("bold", true);
                    }
                    if r.props.italic {
                        o.set("italic", true);
                    }
                    if r.props.underline {
                        o.set("underline", true);
                    }
                    if r.code {
                        o.set("code", true);
                    }
                    if let Some(l) = &r.link {
                        o.set("link", l.as_str());
                    }
                    if let Some(c) = &r.change {
                        o.set(if c.kind == ChangeKind::Insert { "inserted_by" } else { "deleted_by" }, c.author.as_str());
                    }
                    o
                }
                Inline::Tab(_) => Json::obj().with("tab", true),
                Inline::Break(k) => Json::obj().with(
                    "break",
                    match k {
                        BreakKind::Line => "line",
                        BreakKind::Page => "page",
                        BreakKind::Column => "column",
                    },
                ),
                Inline::Image(im) => Json::obj()
                    .with("image", im.part.as_str())
                    .with("width_pt", im.width as f64)
                    .with("height_pt", im.height as f64)
                    .with("alt", im.alt.as_str()),
                Inline::FootnoteRef(id) => Json::obj().with("footnote", id.as_str()),
                Inline::EndnoteRef(id) => Json::obj().with("endnote", id.as_str()),
                Inline::CommentStart(id) => Json::obj().with("comment_start", id.as_str()),
                Inline::CommentEnd(id) => Json::obj().with("comment_end", id.as_str()),
                Inline::Field(k, _) => Json::obj().with("field", if *k == FieldKind::Page { "PAGE" } else { "NUMPAGES" }),
            };
            arr.push(j);
        }
        arr
    }
    fn blocks(bs: &[Block]) -> Json {
        let mut arr = Json::Arr(Vec::new());
        for b in bs {
            match b {
                Block::Para(p) => {
                    let mut o = Json::obj().with("type", if p.heading.is_some() { "heading" } else { "paragraph" });
                    if let Some(h) = p.heading {
                        o.set("level", h as f64);
                    }
                    if let Some(s) = &p.style {
                        o.set("style", s.as_str());
                    }
                    if let Some(l) = &p.list {
                        o.set("list", Json::obj().with("level", l.level as f64).with("ordered", l.ordered).with("marker", l.marker.as_str()));
                    }
                    if p.props.align != Align::Left {
                        o.set("align", p.props.align.as_str());
                    }
                    o.set("text", p.text());
                    o.set("runs", runs(p));
                    arr.push(o);
                }
                Block::Table(t) => {
                    let mut rows = Json::Arr(Vec::new());
                    for r in &t.rows {
                        let mut cells = Json::Arr(Vec::new());
                        for c in &r.cells {
                            let text: Vec<String> = c
                                .blocks
                                .iter()
                                .filter_map(|b| match b {
                                    Block::Para(p) => Some(p.text()),
                                    Block::Table(_) => None,
                                })
                                .collect();
                            let mut cj = Json::obj().with("text", text.join("\n"));
                            if c.span > 1 {
                                cj.set("span", c.span as f64);
                            }
                            if c.vmerge == VMerge::Continue {
                                cj.set("merged", true);
                            }
                            cells.push(cj);
                        }
                        rows.push(cells);
                    }
                    arr.push(Json::obj().with("type", "table").with("rows", rows));
                }
            }
        }
        arr
    }
    let mut o = Json::obj();
    if !doc.title.is_empty() {
        o.set("title", doc.title.as_str());
    }
    o.set(
        "page",
        Json::obj()
            .with("width_pt", (doc.page.width as f64 * 10.0).round() / 10.0)
            .with("height_pt", (doc.page.height as f64 * 10.0).round() / 10.0)
            .with("margins_pt", Json::Arr(vec![doc.page.top.into(), doc.page.right.into(), doc.page.bottom.into(), doc.page.left.into()])),
    );
    o.set("blocks", blocks(&doc.body));
    if !doc.header.default.is_empty() {
        o.set("header", blocks(&doc.header.default));
    }
    if !doc.footer.default.is_empty() {
        o.set("footer", blocks(&doc.footer.default));
    }
    if !doc.footnotes.is_empty() {
        o.set("footnotes", Json::Arr(doc.footnotes.iter().map(|n| Json::obj().with("id", n.id.as_str()).with("blocks", blocks(&n.blocks))).collect()));
    }
    if !doc.endnotes.is_empty() {
        o.set("endnotes", Json::Arr(doc.endnotes.iter().map(|n| Json::obj().with("id", n.id.as_str()).with("blocks", blocks(&n.blocks))).collect()));
    }
    if !doc.comments.is_empty() {
        o.set(
            "comments",
            Json::Arr(
                doc.comments
                    .iter()
                    .map(|c| {
                        Json::obj().with("id", c.id.as_str()).with("author", c.author.as_str()).with("date", c.date.as_str()).with("blocks", blocks(&c.blocks))
                    })
                    .collect(),
            ),
        );
    }
    if !doc.warnings.is_empty() {
        o.set("warnings", Json::Arr(doc.warnings.iter().map(|w| Json::from(w.as_str())).collect()));
    }
    o
}
