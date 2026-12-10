//! Building a Word document from a JSON spec.
//!
//! ```json
//! {"title": "Report", "page": {"size": "A4", "landscape": false, "margin": 72},
//!  "header": "ACME Corp", "footer": "Page {PAGE} of {NUMPAGES}",
//!  "blocks": [
//!    "Any **Markdown** text (headings, lists, tables...)",
//!    {"heading": "Overview", "level": 1},
//!    {"paragraph": "Inline *Markdown*", "align": "center"},
//!    {"list": ["one", "two"], "ordered": true},
//!    {"table": [["Item", "Qty"], ["Widget", 2]], "widths": [300, 100], "align": ["left", "right"]},
//!    {"image": "chart.png", "width": "60%", "caption": "Figure 1"},
//!    {"pagebreak": true}
//!  ]}
//! ```

use super::md_parse::{self, Builder, MdInput};
use super::write::style_props;
use super::*;
use crate::Error;

fn json_cell(v: &Json) -> String {
    match v {
        Json::Null => String::new(),
        Json::Str(s) => s.clone(),
        Json::Num(n) => crate::json::fmt_num(*n),
        Json::Bool(b) => if *b { "Yes" } else { "No" }.into(),
        other => other.to_string(),
    }
}

/// Page from `{"size": "A4", "landscape": true, "margin": 54, "margins": [t, r, b, l]}`.
pub fn page_from_json(j: Option<&Json>, default: Page) -> Result<Page, Error> {
    let j = match j {
        Some(j) => j,
        None => return Ok(default),
    };
    if let Some(s) = j.str() {
        return Page::named(s, false).ok_or_else(|| Error::new(format!("unknown page size {s:?} (A3, A4, A5, Letter, Legal)")));
    }
    let landscape = j.get_bool("landscape").unwrap_or(false);
    let mut p = match j.get_str("size") {
        Some(s) => Page::named(s, landscape).ok_or_else(|| Error::new(format!("unknown page size {s:?} (A3, A4, A5, Letter, Legal)")))?,
        None => {
            let mut p = default;
            if landscape && p.width < p.height {
                std::mem::swap(&mut p.width, &mut p.height);
            }
            p
        }
    };
    if let (Some(w), Some(h)) = (j.get_num("width"), j.get_num("height")) {
        p.width = w as f32;
        p.height = h as f32;
    }
    if let Some(m) = j.get_num("margin") {
        let m = m as f32;
        p.top = m;
        p.right = m;
        p.bottom = m;
        p.left = m;
    }
    if let Some(ms) = j.get("margins").and_then(|m| m.arr()) {
        if ms.len() == 4 {
            let v: Vec<f32> = ms.iter().map(|x| x.num().unwrap_or(72.0) as f32).collect();
            p.top = v[0];
            p.right = v[1];
            p.bottom = v[2];
            p.left = v[3];
        }
    }
    Ok(p)
}

fn md_blocks(md: &str, b: &mut Builder) -> Vec<Block> {
    md_parse::parse_into(md, b)
}

pub(crate) fn header_blocks(v: &Json, b: &mut Builder, style: &str) -> Vec<Block> {
    let text = match v {
        Json::Str(s) => s.clone(),
        other => other.to_string(),
    };
    b.fields = true;
    let mut out = Vec::new();
    for line in text.split('\n') {
        // "a|b|c": left, centre and right on one line (tab stops at the
        // centre and right edge of the text column, as in Word's footers);
        // "a|b": left and right.
        let (pp, rp) = style_props(style);
        let mut p = Para::new(pp, rp.clone());
        p.style = Some(style.into());
        let parts: Vec<&str> = line.split('|').collect();
        if parts.len() == 1 {
            p.inlines = md_parse::inlines(line, &rp, b);
            p.props.align = if style == "Footer" { Align::Center } else { Align::Right };
        } else {
            let width = b.content_width();
            p.props.align = Align::Left;
            p.props.tabs = if parts.len() == 2 {
                vec![TabStop { pos: width, kind: TabKind::Right, leader: None }]
            } else {
                vec![TabStop { pos: width / 2.0, kind: TabKind::Center, leader: None }, TabStop { pos: width, kind: TabKind::Right, leader: None }]
            };
            let mut all = Vec::new();
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    all.push(Inline::Tab(rp.clone()));
                }
                all.extend(md_parse::inlines(part.trim(), &rp, b));
            }
            p.inlines = all;
        }
        out.push(Block::Para(p));
    }
    b.fields = false;
    out
}

/// Build a document from a JSON spec. Images are loaded through `input`.
pub fn from_json(spec: &Json, load_image: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<Doc, Error> {
    let page = page_from_json(spec.get("page"), Page::a4())?;
    let input = MdInput { load_image, page: page.clone() };
    let mut b = Builder::new(&input);
    let mut doc = Doc { page, title: spec.get_str("title").unwrap_or("").to_string(), ..Default::default() };
    let blocks = match spec.get("blocks") {
        Some(Json::Arr(a)) => a.clone(),
        Some(_) => return Err(Error::new("\"blocks\" must be an array")),
        None => match spec.get_str("markdown") {
            Some(md) => vec![Json::Str(md.to_string())],
            None => Vec::new(),
        },
    };
    for (bi, blk) in blocks.iter().enumerate() {
        let ctx = |m: &str| Error::new(format!("block {bi}: {m}"));
        match blk {
            Json::Str(md) => doc.body.extend(md_blocks(md, &mut b)),
            Json::Obj(_) => {
                if let Some(md) = blk.get_str("markdown") {
                    doc.body.extend(md_blocks(md, &mut b));
                } else if let Some(h) = blk.get("heading") {
                    let level = blk.get_num("level").unwrap_or(1.0).clamp(0.0, 6.0) as u8;
                    let text = json_cell(h);
                    let md = if level == 0 { format!("# {text}") } else { format!("{} {}", "#".repeat(level as usize), text) };
                    let mut bl = md_blocks(&md, &mut b);
                    if level == 0 {
                        if let Some(Block::Para(p)) = bl.first_mut() {
                            let (pp, rp) = style_props("Title");
                            p.props = pp;
                            p.style = Some("Title".into());
                            p.heading = Some(0);
                            for x in p.inlines.iter_mut() {
                                if let Inline::Text(r) = x {
                                    r.props.size = rp.size;
                                }
                            }
                            p.mark = rp;
                        }
                    }
                    doc.body.extend(bl);
                } else if let Some(t) = blk.get("paragraph").or_else(|| blk.get("text")) {
                    let text = json_cell(t);
                    let (pp, rp) = style_props("Normal");
                    let mut p = Para::new(pp, rp.clone());
                    p.inlines = md_parse::inlines(&text, &rp, &mut b);
                    if let Some(a) = blk.get_str("align") {
                        p.props.align = Align::parse(if a == "justify" { "both" } else { a });
                    }
                    if blk.get_bool("bold") == Some(true) {
                        for x in p.inlines.iter_mut() {
                            if let Inline::Text(r) = x {
                                r.props.bold = true;
                            }
                        }
                    }
                    if let Some(s) = blk.get_num("size") {
                        for x in p.inlines.iter_mut() {
                            if let Inline::Text(r) = x {
                                r.props.size = s as f32;
                            }
                        }
                        p.mark.size = s as f32;
                    }
                    if let Some(c) = blk.get_str("color").and_then(|c| parse_color(c.trim_start_matches('#'))) {
                        for x in p.inlines.iter_mut() {
                            if let Inline::Text(r) = x {
                                r.props.color = Some(c);
                            }
                        }
                    }
                    doc.body.push(Block::Para(p));
                } else if let Some(items) = blk.get("list") {
                    let items = items.arr().ok_or_else(|| ctx("\"list\" must be an array"))?;
                    let ordered = blk.get_bool("ordered").unwrap_or(false);
                    let mut md = String::new();
                    fn emit(items: &[Json], ordered: bool, depth: usize, md: &mut String) {
                        for (i, it) in items.iter().enumerate() {
                            match it {
                                Json::Arr(sub) => emit(sub, ordered, depth + 1, md),
                                other => {
                                    let marker = if ordered { format!("{}.", i + 1) } else { "-".into() };
                                    let pad = if ordered { "   " } else { "  " };
                                    md.push_str(&format!("{}{} {}\n", pad.repeat(depth), marker, json_cell(other).replace('\n', " ")));
                                }
                            }
                        }
                    }
                    emit(items, ordered, 0, &mut md);
                    doc.body.extend(md_blocks(&md, &mut b));
                } else if let Some(rows) = blk.get("table") {
                    let rows = rows.arr().ok_or_else(|| ctx("\"table\" must be an array of rows"))?;
                    let has_header = blk.get_bool("header").unwrap_or(true);
                    let ncols = rows.iter().map(|r| r.arr().map_or(1, |a| a.len())).max().unwrap_or(1);
                    let aligns: Vec<String> = match blk.get("align").and_then(|a| a.arr()) {
                        Some(a) => a.iter().map(|x| x.str().unwrap_or("left").to_string()).collect(),
                        None => {
                            // Right-align columns whose body cells are all numbers.
                            (0..ncols)
                                .map(|c| {
                                    let body: Vec<&Json> =
                                        rows.iter().skip(if has_header { 1 } else { 0 }).filter_map(|r| r.arr().and_then(|a| a.get(c))).collect();
                                    if !body.is_empty() && body.iter().all(|v| matches!(v, Json::Num(_))) {
                                        "right".to_string()
                                    } else {
                                        "left".to_string()
                                    }
                                })
                                .collect()
                        }
                    };
                    let esc = |s: String| s.replace('|', "\\|").replace('\n', "<br>");
                    let mut md = String::new();
                    let cells = |r: &Json| -> Vec<String> {
                        let mut v: Vec<String> = r.arr().map(|a| a.iter().map(|c| esc(json_cell(c))).collect()).unwrap_or_else(|| vec![esc(json_cell(r))]);
                        v.resize(ncols, String::new());
                        v
                    };
                    let mut it = rows.iter();
                    let head = if has_header { it.next().map(cells).unwrap_or_default() } else { vec![String::new(); ncols] };
                    md.push_str(&format!("| {} |\n|", head.join(" | ")));
                    for c in 0..ncols {
                        md.push_str(match aligns.get(c).map(String::as_str) {
                            Some("right") => " --: |",
                            Some("center") => " :-: |",
                            _ => " --- |",
                        });
                    }
                    md.push('\n');
                    for r in it {
                        md.push_str(&format!("| {} |\n", cells(r).join(" | ")));
                    }
                    let mut bl = md_blocks(&md, &mut b);
                    if let Some(Block::Table(t)) = bl.first_mut() {
                        if !has_header && !t.rows.is_empty() {
                            t.rows.remove(0);
                        }
                        if let Some(ws) = blk.get("widths").and_then(|w| w.arr()) {
                            let ws: Vec<f32> = ws.iter().map(|x| x.num().unwrap_or(72.0) as f32).collect();
                            if ws.len() == t.grid.len() {
                                let total: f32 = ws.iter().sum();
                                let avail = b.content_width();
                                let scale = if total > avail { avail / total } else { 1.0 };
                                t.grid = ws.iter().map(|w| w * scale).collect();
                            }
                        }
                        if blk.get_bool("borders") == Some(false) {
                            t.borders = false;
                        }
                    }
                    doc.body.extend(bl);
                } else if let Some(src) = blk.get_str("image") {
                    let width = match blk.get("width") {
                        Some(Json::Num(n)) => Some(*n as f32),
                        Some(Json::Str(s)) => {
                            let full = b.content_width();
                            if let Some(p) = s.strip_suffix('%') {
                                p.parse::<f32>().ok().map(|x| full * x / 100.0)
                            } else {
                                s.trim_end_matches("pt").parse::<f32>().ok()
                            }
                        }
                        _ => None,
                    };
                    let alt = blk.get_str("alt").or_else(|| blk.get_str("caption")).unwrap_or("");
                    let (mut pp, rp) = style_props("Normal");
                    pp.align = Align::parse(blk.get_str("align").unwrap_or("center"));
                    let mut p = Para::new(pp, rp.clone());
                    match b.image(src, alt, width) {
                        Some(img) => p.inlines.push(Inline::Image(img)),
                        None => return Err(ctx(&format!("image {src:?} could not be loaded"))),
                    }
                    doc.body.push(Block::Para(p));
                    if let Some(c) = blk.get_str("caption") {
                        let (mut cp, mut crp) = style_props("Normal");
                        cp.align = Align::Center;
                        crp.italic = true;
                        crp.size = 9.0;
                        crp.color = Some(0x595959);
                        let mut cpara = Para::new(cp, crp.clone());
                        cpara.inlines = md_parse::inlines(c, &crp, &mut b);
                        doc.body.push(Block::Para(cpara));
                    }
                } else if blk.get("pagebreak").is_some() {
                    let (pp, rp) = style_props("Normal");
                    let mut p = Para::new(pp, rp);
                    p.inlines.push(Inline::Break(BreakKind::Page));
                    doc.body.push(Block::Para(p));
                } else {
                    return Err(ctx("unknown block (use markdown, heading, paragraph, list, table, image or pagebreak)"));
                }
            }
            _ => return Err(ctx("blocks must be strings (Markdown) or objects")),
        }
    }
    if let Some(h) = spec.get("header") {
        doc.header.default = header_blocks(h, &mut b, "Header");
    }
    if let Some(f) = spec.get("footer") {
        doc.footer.default = header_blocks(f, &mut b, "Footer");
    }
    let notes = std::mem::take(&mut b.notes);
    for (id, text) in notes {
        let (pp, rp) = style_props("FootnoteText");
        let mut p = Para::new(pp, rp.clone());
        p.style = Some("FootnoteText".into());
        p.inlines = md_parse::inlines(&text, &rp, &mut b);
        doc.footnotes.push(Note { id, blocks: vec![Block::Para(p)] });
    }
    doc.media = std::mem::take(&mut b.media);
    doc.warnings = std::mem::take(&mut b.warnings);
    Ok(doc)
}
