//! Drawing slides into the shared display list (then PDF, SVG or PNG).

use super::*;
use crate::render::font::{Family, FontId, Style};
use crate::render::{arc, Item, Output, Page, Seg, Stroke};

/// One positioned piece of text on a laid-out line.
struct Frag {
    x: f32,
    w: f32,
    font: FontId,
    text: String,
    size: f32,
    color: u32,
    underline: bool,
    strike: bool,
    link: Option<String>,
}

struct Line {
    frags: Vec<Frag>,
    /// Distance from the top of the line to the baseline, and line height.
    ascent: f32,
    height: f32,
    width: f32,
    /// Left edge available to this line and the space for alignment.
    left: f32,
    avail: f32,
    align: Align,
}

fn style_of(r: &TRun) -> Style {
    Style::new(Family::of(r.font.as_deref().unwrap_or("Arial")), r.bold, r.italic)
}

/// Lay out a text box's paragraphs within a width. Returns the lines (x
/// relative to the box's left text edge) and the total height.
fn layout(out: &mut Output, tb: &TextBox, width: f32) -> (Vec<(f32, Line)>, f32) {
    let wrap_w = if tb.wrap { width.max(1.0) } else { f32::INFINITY };
    let mut lines: Vec<(f32, Line)> = Vec::new();
    let mut y = 0.0f32;
    for (pi, p) in tb.paras.iter().enumerate() {
        if pi > 0 {
            y += p.space_before;
        }
        let first_size = p.runs.iter().find(|r| !r.br && !r.text.is_empty()).map(|r| r.size).unwrap_or(p.size);
        let first_color = p.runs.iter().find(|r| !r.br && !r.text.is_empty()).map(|r| r.color).unwrap_or(p.color);
        // Bullet text and where body text starts.
        let bullet = match &p.bullet {
            Bullet::None => None,
            Bullet::Char(c) => Some(c.clone()),
            Bullet::Number(n) => Some(format!("{n}.")),
        };
        let first_left = (p.mar_l + p.indent).max(0.0);
        let mut text_left_first = first_left;
        let mut bullet_frag = None;
        if let Some(b) = &bullet {
            let st = Style::new(Family::Sans, false, false);
            let bw = out.measure(b, first_size, st);
            let runs = out.fonts.runs(b, st);
            let (font, text) = runs.into_iter().next().unwrap_or((0, b.clone()));
            bullet_frag = Some(Frag { x: first_left, w: bw, font, text, size: first_size, color: first_color, underline: false, strike: false, link: None });
            text_left_first = if p.indent < 0.0 { p.mar_l.max(first_left + bw + first_size * 0.25) } else { first_left + bw + first_size * 0.4 };
        }
        let mut cur = Line { frags: Vec::new(), ascent: 0.0, height: 0.0, width: 0.0, left: text_left_first, avail: wrap_w - text_left_first, align: p.align };
        let mut first_line = true;
        if let Some(b) = bullet_frag.take() {
            cur.ascent = first_size * 0.905;
            cur.height = first_size * 1.2 * p.line;
            cur.frags.push(Frag { x: b.x - cur.left, ..b });
        }
        let mut x = 0.0f32;
        let finish = |cur: &mut Line, lines: &mut Vec<(f32, Line)>, y: &mut f32, x: f32, size: f32, line: f32| {
            if cur.height == 0.0 {
                cur.ascent = size * 0.905;
                cur.height = size * 1.2 * line;
            }
            // Trailing spaces do not count for alignment.
            let mut w = x;
            if let Some(last) = cur.frags.last() {
                let trimmed = last.text.trim_end_matches(' ');
                if trimmed.len() != last.text.len() {
                    let sp = (last.text.len() - trimmed.len()) as f32 * last.size * 0.278;
                    w = (w - sp).max(0.0);
                }
            }
            cur.width = w;
            let h = cur.height;
            let next = Line { frags: Vec::new(), ascent: 0.0, height: 0.0, width: 0.0, left: cur.left, avail: cur.avail, align: cur.align };
            lines.push((*y, std::mem::replace(cur, next)));
            *y += h;
        };
        for r in &p.runs {
            if r.br {
                finish(&mut cur, &mut lines, &mut y, x, r.size, p.line);
                x = 0.0;
                if first_line {
                    first_line = false;
                    cur.left = p.mar_l.max(0.0);
                    cur.avail = wrap_w - cur.left;
                }
                continue;
            }
            let st = style_of(r);
            let text = r.text.replace('\t', "    ");
            let color = if r.link.is_some() && r.color == TEXT { 0x0563C1 } else { r.color };
            let mut words: Vec<String> = text.split_inclusive(' ').map(String::from).collect();
            let mut wi = 0;
            while wi < words.len() {
                let word = words[wi].clone();
                let ww = out.measure(&word, r.size, st);
                let ww_trim = out.measure(word.trim_end_matches(' '), r.size, st);
                if x + ww_trim > cur.avail + 0.01 && x > 0.0 {
                    finish(&mut cur, &mut lines, &mut y, x, r.size, p.line);
                    x = 0.0;
                    if first_line {
                        first_line = false;
                        cur.left = p.mar_l.max(0.0);
                        cur.avail = wrap_w - cur.left;
                    }
                    if word.trim().is_empty() {
                        wi += 1;
                        continue;
                    }
                }
                if ww_trim > cur.avail && x == 0.0 && word.chars().count() > 1 {
                    // A word longer than the line: split it by characters.
                    let mut cut = 0;
                    let mut acc = String::new();
                    for (i, c) in word.char_indices() {
                        acc.push(c);
                        if out.measure(&acc, r.size, st) > cur.avail {
                            break;
                        }
                        cut = i + c.len_utf8();
                    }
                    let cut = cut.max(word.chars().next().map_or(1, |c| c.len_utf8()));
                    if cut < word.len() {
                        words[wi] = word[cut..].to_string();
                        words.insert(wi, word[..cut].to_string());
                        continue;
                    }
                }
                for (font, t) in out.fonts.runs(&word, st) {
                    let w = out.fonts.width(font, &t, r.size);
                    let (asc, _) = out.fonts.vmetrics(font);
                    cur.ascent = cur.ascent.max(r.size * asc.max(0.8));
                    cur.height = cur.height.max(r.size * 1.2 * p.line);
                    cur.frags.push(Frag { x, w, font, text: t, size: r.size, color, underline: r.underline, strike: r.strike, link: r.link.clone() });
                    x += w;
                }
                let _ = ww;
                wi += 1;
            }
        }
        finish(&mut cur, &mut lines, &mut y, x, p.size, p.line);
        y += p.space_after;
    }
    (lines, y)
}

fn draw_text(out: &mut Output, pi: usize, tb: &TextBox, x: f32, y: f32, w: f32, h: f32) {
    let [li, ti, ri, bi] = tb.insets;
    let inner_w = (w - li - ri).max(1.0);
    let (lines, total) = layout(out, tb, inner_w);
    let inner_h = h - ti - bi;
    let top = y
        + ti
        + match tb.anchor {
            Anchor::Top => 0.0,
            Anchor::Middle => (inner_h - total) / 2.0,
            Anchor::Bottom => inner_h - total,
        };
    for (ly, line) in lines {
        let shift = match line.align {
            Align::Center => (line.avail.min(inner_w - line.left) - line.width) / 2.0,
            Align::Right => line.avail.min(inner_w - line.left) - line.width,
            _ => 0.0,
        }
        .max(if tb.wrap { 0.0 } else { f32::NEG_INFINITY });
        let base = top + ly + line.ascent;
        let x0 = x + li + line.left + shift;
        for f in line.frags {
            let fx = x0 + f.x;
            if !f.text.is_empty() {
                out.pages[pi].items.push(Item::Text { x: fx, y: base, size: f.size, font: f.font, text: f.text.clone(), color: f.color });
            }
            let tw = if f.text.ends_with(' ') { out.fonts.width(f.font, f.text.trim_end(), f.size) } else { f.w };
            if f.underline || f.link.is_some() {
                out.pages[pi].line(fx, base + f.size * 0.12, fx + tw, base + f.size * 0.12, Stroke::solid(f.color, (f.size * 0.06).max(0.4)));
            }
            if f.strike {
                out.pages[pi].line(fx, base - f.size * 0.3, fx + tw, base - f.size * 0.3, Stroke::solid(f.color, (f.size * 0.06).max(0.4)));
            }
            if let Some(url) = f.link {
                out.pages[pi].items.push(Item::Link { x: fx, y: base - f.size * 0.9, w: tw, h: f.size * 1.1, url });
            }
        }
    }
}

fn shape_path(sh: &Shape) -> Vec<Seg> {
    let (x, y, w, h) = (sh.x, sh.y, sh.w, sh.h);
    let mut segs = Vec::new();
    match sh.geom {
        Geom::Ellipse => {
            arc(&mut segs, x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0, 0.0, std::f32::consts::TAU, true);
            segs.push(Seg::Z);
        }
        Geom::RoundRect => {
            let r = (w.min(h) * 0.1667).max(0.0);
            use std::f32::consts::{FRAC_PI_2, PI};
            arc(&mut segs, x + w - r, y + r, r, r, -FRAC_PI_2, 0.0, true);
            arc(&mut segs, x + w - r, y + h - r, r, r, 0.0, FRAC_PI_2, false);
            arc(&mut segs, x + r, y + h - r, r, r, FRAC_PI_2, PI, false);
            arc(&mut segs, x + r, y + r, r, r, PI, PI + FRAC_PI_2, false);
            segs.push(Seg::Z);
        }
        _ => {
            segs.extend([Seg::M(x, y), Seg::L(x + w, y), Seg::L(x + w, y + h), Seg::L(x, y + h), Seg::Z]);
        }
    }
    segs
}

fn draw_table(out: &mut Output, pi: usize, sh: &Shape, cols: &[f32], rows: &[(f32, Vec<TableCell>)]) {
    let total: f32 = cols.iter().sum();
    let k = if total > 0.0 { sh.w / total } else { 1.0 };
    let cw: Vec<f32> = cols.iter().map(|c| c * k).collect();
    let mut y = sh.y;
    for (rh, cells) in rows {
        // Row height grows to fit its text.
        let mut need = *rh;
        let mut ci = 0;
        for c in cells {
            let span = c.span.max(1) as usize;
            if !c.merged {
                let w: f32 = cw.iter().skip(ci).take(span).sum();
                let (_, th) = layout(out, &c.text, (w - c.text.insets[0] - c.text.insets[2]).max(1.0));
                need = need.max(th + c.text.insets[1] + c.text.insets[3]);
            }
            ci += if c.merged { 1 } else { span };
        }
        let mut x = sh.x;
        let mut ci = 0;
        for c in cells {
            if c.merged {
                x += cw.get(ci).copied().unwrap_or(0.0);
                ci += 1;
                continue;
            }
            let span = c.span.max(1) as usize;
            let w: f32 = cw.iter().skip(ci).take(span).sum();
            let border = match c.border {
                Some(b) => Stroke::solid(b, 1.0),
                None => Stroke::solid(0xBFBFBF, 0.75),
            };
            out.pages[pi].rect(x, y, w, need, c.fill, Some(border));
            draw_text(out, pi, &c.text, x, y, w, need);
            x += w;
            ci += span;
        }
        y += need;
    }
}

fn draw_shape(out: &mut Output, pi: usize, sh: &Shape) {
    if sh.geom == Geom::Line {
        if let Some((c, w)) = sh.line.or(Some((0x404040, 1.0))) {
            out.pages[pi].line(sh.x, sh.y, sh.x + sh.w, sh.y + sh.h, Stroke::solid(c, w));
        }
        return;
    }
    match &sh.content {
        Content::Table { cols, rows, .. } => {
            draw_table(out, pi, sh, cols, rows);
            return;
        }
        Content::Chart(c) => {
            if let Some(f) = sh.fill {
                out.pages[pi].rect(sh.x, sh.y, sh.w, sh.h, Some(f), None);
            }
            crate::chart::draw(c, out, pi, sh.x, sh.y, sh.w, sh.h);
            return;
        }
        _ => {}
    }
    if sh.fill.is_some() || sh.line.is_some() {
        let stroke = sh.line.map(|(c, w)| Stroke::solid(c, w));
        if sh.geom == Geom::Rect {
            out.pages[pi].rect(sh.x, sh.y, sh.w, sh.h, sh.fill, stroke);
        } else {
            out.pages[pi].items.push(Item::Path { segs: shape_path(sh), fill: sh.fill, stroke });
        }
    }
    match &sh.content {
        Content::Text(tb) => draw_text(out, pi, tb, sh.x, sh.y, sh.w, sh.h),
        Content::Picture { key, .. } => {
            if out.images.contains_key(key) {
                out.pages[pi].items.push(Item::Image { x: sh.x, y: sh.y, w: sh.w, h: sh.h, key: key.clone() });
            } else {
                out.pages[pi].rect(sh.x, sh.y, sh.w, sh.h, Some(0xEEEEEE), Some(Stroke::solid(0xBBBBBB, 0.5)));
            }
        }
        _ => {}
    }
}

/// Render every slide as one page.
pub fn render(deck: &Deck, out: &mut Output) {
    out.title = deck.title.clone();
    for (k, v) in &deck.media {
        out.images.insert(k.clone(), v.clone());
    }
    out.warnings.extend(deck.warnings.iter().cloned());
    let (w, h) = (deck.width.max(1.0), deck.height.max(1.0));
    for slide in &deck.slides {
        out.pages.push(Page::new(w, h));
        let pi = out.pages.len() - 1;
        out.pages[pi].rect(0.0, 0.0, w, h, Some(slide.background.unwrap_or(0xFFFFFF)), None);
        for sh in slide.backdrop.iter().chain(slide.shapes.iter()) {
            draw_shape(out, pi, sh);
        }
    }
    if deck.slides.is_empty() {
        out.pages.push(Page::new(w, h));
        out.pages[0].rect(0.0, 0.0, w, h, Some(0xFFFFFF), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::font::FontSet;

    #[test]
    fn wraps_and_centres() {
        let mut out = Output::new(FontSet::standard_only());
        out.pages.push(Page::new(720.0, 540.0));
        let mut p = TPara::new(20.0);
        p.align = Align::Center;
        p.runs.push(TRun::new("one two three four five six seven eight nine ten eleven twelve", 20.0, 0));
        let tb = TextBox { paras: vec![p], ..Default::default() };
        let (lines, h) = layout(&mut out, &tb, 200.0);
        assert!(lines.len() >= 3, "{}", lines.len());
        assert!((h - lines.len() as f32 * 24.0).abs() < 0.01);
        for (_, l) in &lines {
            assert!(l.width <= 200.0 + 0.01, "{}", l.width);
        }
        draw_text(&mut out, 0, &tb, 100.0, 100.0, 214.4, 200.0);
        let xs: Vec<f32> = out.pages[0].items.iter().filter_map(|i| if let Item::Text { x, .. } = i { Some(*x) } else { None }).collect();
        assert!(xs.iter().all(|x| *x >= 107.0), "{xs:?}");
    }
}
