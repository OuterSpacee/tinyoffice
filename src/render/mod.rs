//! Rendering: documents, sheets, slides and charts become pages of
//! positioned drawing items, which are written as PDF, SVG or PNG.

pub mod afm;
pub mod doc;
pub mod font;
pub mod pdf;
pub mod raster;
pub mod sheet;
pub mod svg;

use crate::app::{Converted, Ctx};
use crate::{Error, Result};
use font::{FontId, FontSet};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub color: u32,
    pub width: f32,
    /// Dash length (gap is the same), if dashed.
    pub dash: Option<f32>,
}

impl Stroke {
    pub fn solid(color: u32, width: f32) -> Stroke {
        Stroke { color, width, dash: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    M(f32, f32),
    L(f32, f32),
    C(f32, f32, f32, f32, f32, f32),
    Z,
}

/// One drawing operation. Coordinates are points from the top-left corner.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// Text with its baseline at `y`. All characters are drawable by `font`.
    Text {
        x: f32,
        y: f32,
        size: f32,
        font: FontId,
        text: String,
        color: u32,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<u32>,
        stroke: Option<Stroke>,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        stroke: Stroke,
    },
    Path {
        segs: Vec<Seg>,
        fill: Option<u32>,
        stroke: Option<Stroke>,
    },
    /// An image from [`Output::images`].
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        key: String,
    },
    Link {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        url: String,
    },
    /// Clip following items (until `Unclip`) to a rectangle.
    Clip {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    Unclip,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub width: f32,
    pub height: f32,
    pub items: Vec<Item>,
}

impl Page {
    pub fn new(width: f32, height: f32) -> Page {
        Page { width, height, items: Vec::new() }
    }
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: Option<u32>, stroke: Option<Stroke>) {
        self.items.push(Item::Rect { x, y, w, h, fill, stroke });
    }
    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, stroke: Stroke) {
        self.items.push(Item::Line { x1, y1, x2, y2, stroke });
    }
}

/// Rendered pages plus the resources they use.
pub struct Output<'a> {
    pub pages: Vec<Page>,
    pub images: BTreeMap<String, Vec<u8>>,
    pub fonts: FontSet<'a>,
    pub title: String,
    pub warnings: Vec<String>,
}

impl<'a> Output<'a> {
    pub fn new(fonts: FontSet<'a>) -> Output<'a> {
        Output { pages: Vec::new(), images: BTreeMap::new(), fonts, title: String::new(), warnings: Vec::new() }
    }

    /// Draw text in a style at a baseline, splitting it over fonts as
    /// needed. Returns the advance width.
    pub fn text(&mut self, page: usize, x: f32, y: f32, size: f32, st: font::Style, color: u32, text: &str) -> f32 {
        let runs = self.fonts.runs(text, st);
        let mut cx = x;
        for (f, t) in runs {
            let w = self.fonts.width(f, &t, size);
            self.pages[page].items.push(Item::Text { x: cx, y, size, font: f, text: t, color });
            cx += w;
        }
        cx - x
    }

    pub fn measure(&mut self, text: &str, size: f32, st: font::Style) -> f32 {
        let runs = self.fonts.runs(text, st);
        runs.iter().map(|(f, t)| self.fonts.width(*f, t, size)).sum()
    }
}

/// Parse a page selection such as `1-3,5` (1-based) against `n` pages.
pub fn select_pages(sel: Option<&str>, n: usize) -> Result<Vec<usize>> {
    let sel = match sel {
        None => return Ok((0..n).collect()),
        Some(s) => s,
    };
    let mut out = Vec::new();
    for part in sel.split(',') {
        let part = part.trim();
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (part, part),
        };
        let a: usize = a.parse().map_err(|_| Error::new(format!("bad page selection {sel:?}")))?;
        let b: usize = if b.is_empty() { n } else { b.parse().map_err(|_| Error::new(format!("bad page selection {sel:?}")))? };
        if a == 0 || a > b {
            return Err(Error::new(format!("bad page range {part:?}")));
        }
        for p in a..=b.min(n) {
            if !out.contains(&(p - 1)) {
                out.push(p - 1);
            }
        }
    }
    if out.is_empty() {
        return Err(Error::new(format!("page selection {sel:?} is outside the {n} page(s)")));
    }
    Ok(out)
}

fn page_path(output: &str, page: usize, first: bool) -> String {
    if first {
        return output.to_string();
    }
    match output.rfind('.') {
        Some(i) if !output[i..].contains(['/', '\\']) => format!("{}-{}{}", &output[..i], page + 1, &output[i..]),
        _ => format!("{output}-{}", page + 1),
    }
}

/// Write rendered pages in a format. For SVG and PNG every page is its own
/// file: the first selected page uses `output`, later ones get `-N` before
/// the extension.
pub fn finish(cx: &mut Ctx, mut out: Output, to: &str, pages: Option<&str>, dpi: f32, output: &str) -> Result<Converted> {
    let sel = select_pages(pages, out.pages.len())?;
    let n = sel.len();
    let result = match to {
        "pdf" => {
            let keep: Vec<Page> = sel.iter().map(|&i| std::mem::take(&mut out.pages[i])).collect();
            out.pages = keep;
            let bytes = pdf::write(&mut out)?;
            Converted { main: bytes, extra: Vec::new(), pages: n }
        }
        "svg" | "png" => {
            let mut main = Vec::new();
            let mut extra = Vec::new();
            if output == "-" && n > 1 {
                return Err(Error::new("several pages: give an output file name, or --pages N"));
            }
            for (k, &i) in sel.iter().enumerate() {
                let bytes = if to == "svg" { svg::write(&mut out, i).into_bytes() } else { raster::png(&mut out, i, dpi)? };
                if k == 0 {
                    main = bytes;
                } else {
                    extra.push((page_path(output, i, false), bytes));
                }
            }
            if n > 1 {
                cx.host.eprint(&format!("note: {n} pages: {output} and {} more ({})\n", n - 1, page_path(output, sel[1], false)));
            }
            Converted { main, extra, pages: n }
        }
        _ => return Err(Error::new(format!("unsupported render format {to}"))),
    };
    cx.warnings.append(&mut out.warnings);
    cx.warnings.extend(out.fonts.warnings());
    Ok(result)
}

/// Font lookup through the host.
pub fn host_fonts<'a>(cx: &Ctx<'a>, read: &'a dyn Fn(&str) -> Option<Vec<u8>>, exists: &'a dyn Fn(&str) -> bool) -> FontSet<'a> {
    FontSet::new(cx.host.font_dirs(), cx.host.font_files(), read, exists)
}

pub fn doc_to(cx: &mut Ctx, d: &crate::docx::Doc, to: &str, pages: Option<&str>, dpi: f32, output: &str) -> Result<Converted> {
    let host = cx.host;
    let read = move |p: &str| host.read(p).ok();
    let exists = move |p: &str| host.exists(p);
    let fonts = host_fonts(cx, &read, &exists);
    let mut out = Output::new(fonts);
    doc::render(d, &mut out);
    finish(cx, out, to, pages, dpi, output)
}

pub fn sheet_to(
    cx: &mut Ctx,
    wb: &crate::sheet::Workbook,
    only: Option<usize>,
    to: &str,
    pages: Option<&str>,
    dpi: f32,
    output: &str,
    page: Option<crate::docx::Page>,
) -> Result<Converted> {
    let host = cx.host;
    let read = move |p: &str| host.read(p).ok();
    let exists = move |p: &str| host.exists(p);
    let fonts = host_fonts(cx, &read, &exists);
    let mut out = Output::new(fonts);
    sheet::render(wb, only, page, &mut out)?;
    finish(cx, out, to, pages, dpi, output)
}

pub fn deck_to(cx: &mut Ctx, d: &crate::pptx::Deck, to: &str, pages: Option<&str>, dpi: f32, output: &str) -> Result<Converted> {
    let host = cx.host;
    let read = move |p: &str| host.read(p).ok();
    let exists = move |p: &str| host.exists(p);
    let fonts = host_fonts(cx, &read, &exists);
    let mut out = Output::new(fonts);
    crate::pptx::render::render(d, &mut out);
    finish(cx, out, to, pages, dpi, output)
}

/// Bezier approximation of an ellipse arc from angle a0 to a1 (radians,
/// clockwise from 3 o'clock in page coordinates). Starts with a line or
/// move to the arc start depending on `mv`.
pub fn arc(segs: &mut Vec<Seg>, cx: f32, cy: f32, rx: f32, ry: f32, a0: f32, a1: f32, mv: bool) {
    let n = (((a1 - a0).abs() / (std::f32::consts::FRAC_PI_2)).ceil() as usize).max(1);
    let step = (a1 - a0) / n as f32;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let (mut x0, mut y0) = (cx + rx * a0.cos(), cy + ry * a0.sin());
    segs.push(if mv { Seg::M(x0, y0) } else { Seg::L(x0, y0) });
    let mut a = a0;
    for _ in 0..n {
        let b = a + step;
        let (x1, y1) = (cx + rx * b.cos(), cy + ry * b.sin());
        let c1 = (x0 - k * rx * a.sin(), y0 + k * ry * a.cos());
        let c2 = (x1 + k * rx * b.sin(), y1 - k * ry * b.cos());
        segs.push(Seg::C(c1.0, c1.1, c2.0, c2.1, x1, y1));
        x0 = x1;
        y0 = y1;
        a = b;
    }
}
