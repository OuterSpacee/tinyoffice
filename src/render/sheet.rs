//! Page layout for spreadsheets: the print area (or the used range) split
//! into pages down, then across; cell fills, borders, light gridlines,
//! number formats, fonts, alignment, merged cells and text overflow.

use super::font::{Family, Style};
use super::{Item, Output, Page, Stroke};
use crate::sheet::refs::Rect;
use crate::sheet::styles::Side;
use crate::sheet::{Value, Visibility, Workbook};
use crate::Result;

const GRID: u32 = 0xD0D0D0;
const PAD: f32 = 2.5;

/// Column width (characters) to points, as Excel converts it for the
/// default 11pt font (7 px per character plus 5 px padding, 96 dpi).
pub fn col_points(chars: f64) -> f32 {
    if chars <= 0.0 {
        return 0.0;
    }
    let px = (chars * 7.0 + 5.0).floor();
    (px * 0.75) as f32
}

fn named_color(n: &str) -> Option<u32> {
    Some(match n.to_ascii_lowercase().as_str() {
        "red" => 0xFF0000,
        "blue" => 0x0000FF,
        "green" => 0x00A000,
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "yellow" => 0xC0C000,
        "magenta" => 0xFF00FF,
        "cyan" => 0x00C0C0,
        _ => return None,
    })
}

fn side_stroke(s: &Option<Side>) -> Option<Stroke> {
    let s = s.as_ref()?;
    let (w, dash) = match s.style.as_str() {
        "" | "none" => return None,
        "hair" => (0.25, None),
        "thin" => (0.5, None),
        "medium" => (1.0, None),
        "thick" => (1.75, None),
        "double" => (1.5, None),
        "dashed" | "mediumDashed" => (if s.style == "dashed" { 0.5 } else { 1.0 }, Some(2.5)),
        "dotted" => (0.5, Some(0.8)),
        "dashDot" | "dashDotDot" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => (0.75, Some(2.0)),
        _ => (0.5, None),
    };
    Some(Stroke { color: s.color, width: w, dash })
}

struct CellText {
    text: String,
    style: Style,
    size: f32,
    color: u32,
    align: char,
    wrap: bool,
    underline: bool,
    indent: f32,
}

fn cell_text(wb: &Workbook, si: usize, r: u32, c: u32) -> Option<CellText> {
    let sh = &wb.sheets[si];
    let cell = sh.get(r, c)?;
    if cell.value.is_empty() {
        return None;
    }
    let st = &wb.styles;
    let font = st.font(cell.style);
    let xf = st.xf(cell.style);
    let mut color = font.color.unwrap_or(0);
    let text = match &cell.value {
        Value::Number(n) => {
            let f = crate::sheet::numfmt::cached(&st.num_fmt_code(cell.style)).format(*n, wb.date1904);
            if let Some(c) = f.color.as_deref().and_then(named_color) {
                color = c;
            }
            f.text
        }
        v => wb.format_value(v, cell.style),
    };
    let mut size = font.size as f32;
    let lname = font.name.to_ascii_lowercase();
    if lname.contains("calibri") || lname.contains("aptos") {
        // Column widths assume Calibri's narrow digits; Helvetica is about
        // 9% wider, so scale to keep numbers from overflowing their cells.
        size *= 0.91;
    }
    let align = match xf.halign.as_deref() {
        Some("left") => 'l',
        Some("center") | Some("centerContinuous") => 'c',
        Some("right") => 'r',
        Some("fill") | Some("justify") | Some("distributed") => 'l',
        _ => match cell.value {
            Value::Number(_) => 'r',
            Value::Bool(_) | Value::Error(_) => 'c',
            _ => 'l',
        },
    };
    Some(CellText {
        text,
        style: Style::new(Family::of(&font.name), font.bold, font.italic),
        size,
        color,
        align,
        wrap: xf.wrap,
        underline: font.underline,
        indent: xf.indent as f32 * 7.5,
    })
}

/// Split `sizes` into groups that fit `avail` (at least one per group).
fn groups(sizes: &[(u32, f32)], avail: f32) -> Vec<Vec<(u32, f32)>> {
    let mut out: Vec<Vec<(u32, f32)>> = Vec::new();
    let mut cur: Vec<(u32, f32)> = Vec::new();
    let mut used = 0.0;
    for &(i, s) in sizes {
        if !cur.is_empty() && used + s > avail + 0.01 {
            out.push(std::mem::take(&mut cur));
            used = 0.0;
        }
        cur.push((i, s));
        used += s;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn wrap_lines(out: &mut Output, text: &str, st: Style, size: f32, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut cur = String::new();
        for word in para.split(' ') {
            let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if out.measure(&cand, size, st) > width && !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                cur = word.to_string();
            } else {
                cur = cand;
            }
        }
        lines.push(cur);
    }
    lines
}

/// Render sheets (one, or every visible sheet with content).
pub fn render(wb: &Workbook, only: Option<usize>, page: Option<crate::docx::Page>, out: &mut Output) -> Result<()> {
    let sheets: Vec<usize> = match only {
        Some(i) => vec![i],
        None => (0..wb.sheets.len()).filter(|&i| wb.sheets[i].visibility == Visibility::Visible).collect(),
    };
    let first_page = out.pages.len();
    for si in sheets {
        let sh = &wb.sheets[si];
        let area = match wb.print_area(si).or_else(|| sh.data_range()) {
            Some(a) => a,
            None => continue,
        };
        let mut pg = page.clone().unwrap_or_else(crate::docx::Page::a4);
        if sh.landscape && pg.width < pg.height {
            std::mem::swap(&mut pg.width, &mut pg.height);
        }
        let (ml, mr, mt, mb) = (50.4f32, 50.4f32, 54.0f32, 54.0f32);
        let cw = pg.width - ml - mr;
        let ch = pg.height - mt - mb;
        let cols: Vec<(u32, f32)> = (area.c0..=area.c1).map(|c| (c, col_points(sh.col_width(c)))).filter(|x| x.1 > 0.0).collect();
        let rows: Vec<(u32, f32)> = (area.r0..=area.r1).map(|r| (r, sh.row_height(r) as f32)).filter(|x| x.1 > 0.0).collect();
        let col_groups = groups(&cols, cw);
        let row_groups = groups(&rows, ch);
        for cg in &col_groups {
            for rg in &row_groups {
                let pi = out.pages.len();
                out.pages.push(Page::new(pg.width, pg.height));
                draw_block(wb, si, &area, cg, rg, ml, mt, pi, out);
            }
        }
    }
    let n = out.pages.len() - first_page;
    if n == 0 {
        out.pages.push(Page::new(595.3, 841.9));
        out.warnings.push("the workbook has no cells with content; rendered one empty page".into());
        return Ok(());
    }
    // Footer: sheet name and page number.
    let mut k = 0;
    let only_one = only.is_some() || wb.sheets.iter().filter(|s| s.visibility == Visibility::Visible).count() == 1;
    let total = n;
    let names: Vec<String> = out.pages[first_page..]
        .iter()
        .map(|p| p.items.iter().find_map(|i| if let Item::Link { url, .. } = i { Some(url.clone()) } else { None }).unwrap_or_default())
        .collect();
    for (off, name) in names.into_iter().enumerate() {
        let pi = first_page + off;
        k += 1;
        // The sheet name was stashed as a zero-size link marker; remove it.
        out.pages[pi].items.retain(|i| !matches!(i, Item::Link { w, .. } if *w == 0.0));
        let label = if only_one { format!("Page {k} of {total}") } else { format!("{name} \u{2014} page {k} of {total}") };
        let st = Style::new(Family::Sans, false, false);
        let w = out.measure(&label, 8.0, st);
        let (pw, ph) = (out.pages[pi].width, out.pages[pi].height);
        out.text(pi, (pw - w) / 2.0, ph - 28.0, 8.0, st, 0x808080, &label);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_block(wb: &Workbook, si: usize, area: &Rect, cg: &[(u32, f32)], rg: &[(u32, f32)], x0: f32, y0: f32, pi: usize, out: &mut Output) {
    let sh = &wb.sheets[si];
    out.pages[pi].items.push(Item::Link { x: 0.0, y: 0.0, w: 0.0, h: 0.0, url: sh.name.clone() });
    let mut xs = vec![x0];
    for (_, w) in cg {
        xs.push(xs.last().unwrap() + w);
    }
    let mut ys = vec![y0];
    for (_, h) in rg {
        ys.push(ys.last().unwrap() + h);
    }
    let col_idx = |c: u32| cg.iter().position(|x| x.0 == c);
    let row_idx = |r: u32| rg.iter().position(|x| x.0 == r);
    let (c_first, c_last) = (cg[0].0, cg[cg.len() - 1].0);
    let (r_first, r_last) = (rg[0].0, rg[rg.len() - 1].0);
    // Rectangle of a cell or merge, clipped to this block (in block indices).
    let span = |r: u32, c: u32| -> (usize, usize, usize, usize) {
        if let Some(m) = sh.merge_at(r, c) {
            let r0 = m.r0.max(r_first);
            let r1 = m.r1.min(r_last);
            let c0 = m.c0.max(c_first);
            let c1 = m.c1.min(c_last);
            let ri0 = (r0..=r1).find_map(row_idx).unwrap_or(0);
            let ri1 = (r0..=r1).rev().find_map(row_idx).unwrap_or(ri0);
            let ci0 = (c0..=c1).find_map(col_idx).unwrap_or(0);
            let ci1 = (c0..=c1).rev().find_map(col_idx).unwrap_or(ci0);
            (ri0, ci0, ri1, ci1)
        } else {
            let ri = row_idx(r).unwrap_or(0);
            let ci = col_idx(c).unwrap_or(0);
            (ri, ci, ri, ci)
        }
    };
    let mut fills = Vec::new();
    let mut grid = Vec::new();
    let mut borders = Vec::new();
    // Fills and gridlines.
    for (ri, &(r, _)) in rg.iter().enumerate() {
        for (ci, &(c, _)) in cg.iter().enumerate() {
            let merged = sh.merge_at(r, c);
            if let Some(m) = merged {
                let anchor_r = m.r0.max(r_first);
                let anchor_c = m.c0.max(c_first);
                if (r, c) != (anchor_r, anchor_c) {
                    continue;
                }
            }
            let (ri0, ci0, ri1, ci1) = if merged.is_some() { span(r, c) } else { (ri, ci, ri, ci) };
            let (x, y, w, h) = (xs[ci0], ys[ri0], xs[ci1 + 1] - xs[ci0], ys[ri1 + 1] - ys[ri0]);
            let style = merged.map(|m| sh.get(m.r0, m.c0).map_or(0, |x| x.style)).unwrap_or_else(|| sh.get(r, c).map_or(0, |x| x.style));
            if let Some(f) = wb.styles.fill(style) {
                fills.push(Item::Rect { x, y, w, h, fill: Some(f), stroke: None });
            }
            grid.push(Item::Rect { x, y, w, h, fill: None, stroke: Some(Stroke::solid(GRID, 0.25)) });
            let b = wb.styles.border(style);
            if let Some(s) = side_stroke(&b.top) {
                borders.push(Item::Line { x1: x, y1: y, x2: x + w, y2: y, stroke: s });
            }
            if let Some(s) = side_stroke(&b.bottom) {
                borders.push(Item::Line { x1: x, y1: y + h, x2: x + w, y2: y + h, stroke: s });
            }
            if let Some(s) = side_stroke(&b.left) {
                borders.push(Item::Line { x1: x, y1: y, x2: x, y2: y + h, stroke: s });
            }
            if let Some(s) = side_stroke(&b.right) {
                borders.push(Item::Line { x1: x + w, y1: y, x2: x + w, y2: y + h, stroke: s });
            }
        }
    }
    let page = &mut out.pages[pi];
    page.items.extend(fills);
    page.items.extend(grid);
    // Text.
    for (ri, &(r, _)) in rg.iter().enumerate() {
        for (ci, &(c, _)) in cg.iter().enumerate() {
            let merged = sh.merge_at(r, c).copied();
            let (src_r, src_c) = match merged {
                Some(m) => {
                    if (r, c) != (m.r0.max(r_first), m.c0.max(c_first)) {
                        continue;
                    }
                    (m.r0, m.c0)
                }
                None => (r, c),
            };
            let t = match cell_text(wb, si, src_r, src_c) {
                Some(t) => t,
                None => continue,
            };
            let (ri0, ci0, ri1, ci1) = if merged.is_some() { span(r, c) } else { (ri, ci, ri, ci) };
            let (x, y, w, h) = (xs[ci0], ys[ri0], xs[ci1 + 1] - xs[ci0], ys[ri1 + 1] - ys[ri0]);
            let numeric = matches!(sh.value(src_r, src_c), Value::Number(_));
            let mut text = t.text.clone();
            let tw = out.measure(&text, t.size, t.style);
            // Overflow area for text that does not fit.
            let (mut cx0, mut cx1) = (x, x + w);
            if !numeric && !t.wrap && merged.is_none() && tw + 2.0 * PAD > w {
                let empty = |cc: u32| sh.get(r, cc).map_or(true, |x| x.value.is_empty()) && sh.merge_at(r, cc).is_none();
                if t.align == 'l' || t.align == 'c' {
                    let mut k = ci + 1;
                    while k < cg.len() && empty(cg[k].0) && cx1 - x < tw + 2.0 * PAD + t.indent {
                        cx1 = xs[k + 1];
                        k += 1;
                    }
                }
                if t.align == 'r' || t.align == 'c' {
                    let mut k = ci;
                    while k > 0 && empty(cg[k - 1].0) && (x + w) - cx0 < tw + 2.0 * PAD {
                        cx0 = xs[k - 1];
                        k -= 1;
                    }
                }
            }
            if numeric && tw + 2.0 * PAD > w {
                // Excel shows #### when a number does not fit.
                let hw = out.measure("#", t.size, t.style).max(1.0);
                let n = ((w - 2.0 * PAD) / hw).floor().max(1.0) as usize;
                text = "#".repeat(n);
            }
            let lines = if t.wrap { wrap_lines(out, &text, t.style, t.size, (w - 2.0 * PAD).max(5.0)) } else { vec![text.replace('\n', " ")] };
            let line_h = t.size * 1.2;
            let block_h = line_h * lines.len() as f32;
            let xf = wb.styles.xf(sh.get(src_r, src_c).map_or(0, |x| x.style));
            let top = match xf.valign.as_deref() {
                Some("top") => y + 1.0,
                Some("center") => y + (h - block_h) / 2.0,
                _ => y + h - block_h - 1.0,
            };
            out.pages[pi].items.push(Item::Clip { x: cx0, y, w: cx1 - cx0, h });
            for (li, line) in lines.iter().enumerate() {
                let lw = out.measure(line, t.size, t.style);
                let baseline = top + line_h * li as f32 + t.size * 0.95;
                let tx = match t.align {
                    'r' => x + w - PAD - lw,
                    'c' => x + (w - lw) / 2.0,
                    _ => x + PAD + t.indent,
                };
                out.text(pi, tx, baseline, t.size, t.style, t.color, line);
                if t.underline {
                    out.pages[pi].items.push(Item::Line {
                        x1: tx,
                        y1: baseline + t.size * 0.12,
                        x2: tx + lw,
                        y2: baseline + t.size * 0.12,
                        stroke: Stroke::solid(t.color, 0.5),
                    });
                }
            }
            out.pages[pi].items.push(Item::Unclip);
        }
    }
    out.pages[pi].items.extend(borders);
    let _ = area;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Json;
    use crate::render::font::FontSet;

    #[test]
    fn sheet_pages_and_hashes() {
        let j = Json::parse(r#"{"sheets":[{"name":"S","rows":[["Name","Amount"],["Widget",1234567890123],["Gadget",2.5]],"widths":{"B":5}}]}"#).unwrap();
        let wb = crate::sheet::spec::from_json(&j).unwrap();
        let mut out = Output::new(FontSet::standard_only());
        render(&wb, None, None, &mut out).unwrap();
        assert_eq!(out.pages.len(), 1);
        let texts: Vec<String> = out.pages[0].items.iter().filter_map(|i| if let Item::Text { text, .. } = i { Some(text.clone()) } else { None }).collect();
        assert!(texts.contains(&"Widget".to_string()));
        assert!(texts.iter().any(|t| t.chars().all(|c| c == '#')), "{texts:?}");
        assert!(texts.contains(&"2.5".to_string()));
        assert!((col_points(8.43) - 48.0).abs() < 0.01);
    }
}
