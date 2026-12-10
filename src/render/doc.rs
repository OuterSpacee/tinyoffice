//! Page layout for Word documents.
//!
//! Blocks are turned into "units" (a line of text, a table row, a rule)
//! with a height and drawing items; units are then placed on pages. Lines
//! break greedily at spaces (or anywhere inside words longer than a line,
//! which also covers CJK text). Headers, footers and page-number fields are
//! laid out per page once the page count is known; footnotes go to the
//! bottom of the page that references them.

use super::font::{Family, FontId, Style};
use super::{Item, Output, Page, Stroke};
use crate::docx::*;
use std::collections::HashMap;

const LINK_COLOR: u32 = 0x0563C1;
const INS_COLOR: u32 = 0x1B6E20;
const DEL_COLOR: u32 = 0xB3261E;
const COMMENT_BG: u32 = 0xFFF2A8;
const CELL_PAD: f32 = 5.4;

/// Layout settings.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Show tracked changes (coloured) and comment markers; otherwise show
    /// the text as if all changes were accepted.
    pub review: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { review: true }
    }
}

#[derive(Clone, Debug)]
struct Piece {
    font: FontId,
    size: f32,
    text: String,
    width: f32,
    color: u32,
    underline: bool,
    strike: bool,
    highlight: Option<u32>,
    link: Option<String>,
    /// Baseline shift (negative = up).
    rise: f32,
    /// Line-box ascent and descent in points.
    asc: f32,
    desc: f32,
    space: bool,
}

#[derive(Clone, Debug)]
enum Atom {
    Word(Vec<Piece>),
    Space(Piece),
    Tab(Piece),
    Break,
    PageBreak,
    Image { key: String, w: f32, h: f32 },
}

#[derive(Clone, Debug)]
enum LItem {
    P(f32, Piece),
    Img(f32, String, f32, f32),
}

/// A unit placed on pages as a whole.
#[derive(Clone, Debug, Default)]
struct Unit {
    h: f32,
    /// Items with x absolute and y relative to the unit top.
    items: Vec<Item>,
    before: f32,
    after: f32,
    keep_next: bool,
    break_before: bool,
    /// Footnote numbers referenced in this unit.
    notes: Vec<usize>,
    /// Table this row belongs to, for repeating header rows.
    table: Option<usize>,
    header_row: bool,
}

fn shift(items: &mut [Item], dx: f32, dy: f32) {
    for it in items {
        match it {
            Item::Text { x, y, .. } | Item::Rect { x, y, .. } | Item::Image { x, y, .. } | Item::Link { x, y, .. } | Item::Clip { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Item::Line { x1, y1, x2, y2, .. } => {
                *x1 += dx;
                *x2 += dx;
                *y1 += dy;
                *y2 += dy;
            }
            Item::Path { segs, .. } => {
                for s in segs {
                    match s {
                        super::Seg::M(x, y) | super::Seg::L(x, y) => {
                            *x += dx;
                            *y += dy;
                        }
                        super::Seg::C(a, b, c, d, e, f) => {
                            *a += dx;
                            *c += dx;
                            *e += dx;
                            *b += dy;
                            *d += dy;
                            *f += dy;
                        }
                        super::Seg::Z => {}
                    }
                }
            }
            Item::Unclip => {}
        }
    }
}

struct L<'o, 'a, 'd> {
    out: &'o mut Output<'a>,
    doc: &'d Doc,
    opts: Options,
    fn_num: HashMap<String, usize>,
    en_num: HashMap<String, usize>,
    cm_num: HashMap<String, usize>,
    /// Inside a commented range (for highlighting).
    in_comment: usize,
    /// (page number, total pages) while laying out headers and footers.
    fields: Option<(usize, usize)>,
    tables: Vec<Vec<Unit>>,
    image_keys: HashMap<String, String>,
}

fn style_of(p: &RunProps) -> Style {
    let fam = p.font.as_deref().map(Family::of).unwrap_or(Family::Sans);
    Style::new(fam, p.bold, p.italic)
}

/// Line-box metrics for a font size: (ascent, descent) in points, scaled
/// so that ascent + descent is the single line height.
fn line_metrics(out: &Output, font: FontId, size: f32) -> (f32, f32) {
    let (a, d) = out.fonts.vmetrics(font);
    let lh = if font < super::font::STD_COUNT {
        if font >= 8 {
            1.133
        } else {
            1.15
        }
    } else {
        (a + d).max(1.0) * 1.03
    };
    let gap = (lh - a - d).max(0.0) * size;
    (a * size + gap / 2.0, d * size + gap / 2.0)
}

impl<'o, 'a, 'd> L<'o, 'a, 'd> {
    fn piece(&mut self, text: &str, props: &RunProps, color: u32, link: Option<String>, change: Option<&ChangeKind>) -> Vec<Piece> {
        let mut size = props.size;
        let mut rise = 0.0;
        match props.valign {
            VAlign::Super => {
                rise = -0.33 * size;
                size *= 0.65;
            }
            VAlign::Sub => {
                rise = 0.14 * size;
                size *= 0.65;
            }
            VAlign::Baseline => {}
        }
        let text = if props.caps || props.small_caps { text.to_uppercase() } else { text.to_string() };
        if props.small_caps && !props.caps {
            size *= 0.85;
        }
        let st = style_of(props);
        let mut color = color;
        let mut underline = props.underline;
        let mut strike = props.strike;
        match change {
            Some(ChangeKind::Insert) => {
                color = INS_COLOR;
                underline = true;
            }
            Some(ChangeKind::Delete) => {
                color = DEL_COLOR;
                strike = true;
            }
            None => {}
        }
        let highlight = props.highlight.or(if self.in_comment > 0 && self.opts.review { Some(COMMENT_BG) } else { None });
        let mut out = Vec::new();
        for (font, t) in self.out.fonts.runs(&text, st) {
            let width = self.out.fonts.width(font, &t, size);
            let (asc, desc) = line_metrics(self.out, font, props.size);
            out.push(Piece { font, size, text: t, width, color, underline, strike, highlight, link: link.clone(), rise, asc, desc, space: false });
        }
        out
    }

    /// Break a run's text into words and spaces.
    fn push_text(
        &mut self,
        atoms: &mut Vec<Atom>,
        text: &str,
        props: &RunProps,
        color: u32,
        link: Option<String>,
        change: Option<&ChangeKind>,
        keep_spaces: bool,
    ) {
        let mut word = String::new();
        let flush_word = |me: &mut Self, atoms: &mut Vec<Atom>, word: &mut String| {
            if word.is_empty() {
                return;
            }
            let ps = me.piece(word, props, color, link.clone(), change);
            word.clear();
            match atoms.last_mut() {
                Some(Atom::Word(v)) => v.extend(ps),
                _ => atoms.push(Atom::Word(ps)),
            }
        };
        for c in text.chars() {
            if c == ' ' && !keep_spaces {
                flush_word(self, atoms, &mut word);
                let mut ps = self.piece(" ", props, color, link.clone(), change);
                if let Some(mut p) = ps.pop() {
                    p.space = true;
                    atoms.push(Atom::Space(p));
                }
            } else if c == '\n' {
                flush_word(self, atoms, &mut word);
                atoms.push(Atom::Break);
            } else if c == '\t' {
                flush_word(self, atoms, &mut word);
                if let Some(p) = self.piece(" ", props, color, None, None).pop() {
                    atoms.push(Atom::Tab(p));
                }
            } else {
                word.push(if c == ' ' { '\u{a0}' } else { c });
            }
        }
        flush_word(self, atoms, &mut word);
    }

    fn atoms(&mut self, p: &Para) -> Vec<Atom> {
        let mut atoms = Vec::new();
        let review = self.opts.review;
        for inl in &p.inlines {
            match inl {
                Inline::Text(r) => {
                    if r.props.hidden {
                        continue;
                    }
                    let kind = r.change.as_ref().map(|c| &c.kind);
                    if !review && kind == Some(&ChangeKind::Delete) {
                        continue;
                    }
                    let kind = if review { kind } else { None };
                    let color = if r.link.is_some() && r.props.color.is_none() { LINK_COLOR } else { r.props.color.unwrap_or(0) };
                    let link = r.link.clone().filter(|l| l.starts_with("http") || l.starts_with("mailto:"));
                    self.push_text(&mut atoms, &r.text, &r.props, color, link, kind, p.code_block);
                }
                Inline::Tab(props) => {
                    if let Some(pc) = self.piece(" ", props, 0, None, None).pop() {
                        atoms.push(Atom::Tab(pc));
                    }
                }
                Inline::Break(BreakKind::Page) => atoms.push(Atom::PageBreak),
                Inline::Break(_) => atoms.push(Atom::Break),
                Inline::Image(img) => {
                    let key = self.image_key(&img.part);
                    if let Some(k) = key {
                        atoms.push(Atom::Image { key: k, w: img.width.max(1.0), h: img.height.max(1.0) });
                    } else {
                        let mut props = p.mark.clone();
                        props.italic = true;
                        self.push_text(&mut atoms, &format!("[image: {}]", img.alt), &props, 0x777777, None, None, false);
                    }
                }
                Inline::FootnoteRef(id) | Inline::EndnoteRef(id) => {
                    let is_fn = matches!(inl, Inline::FootnoteRef(_));
                    let n = if is_fn { self.fn_num.get(id).copied() } else { self.en_num.get(id).copied() };
                    if let Some(n) = n {
                        let label = if is_fn { n.to_string() } else { read::roman(n as u32).to_lowercase() };
                        let mut props = p.mark.clone();
                        props.valign = VAlign::Super;
                        let ps = self.piece(&label, &props, 0, None, None);
                        match atoms.last_mut() {
                            Some(Atom::Word(v)) => v.extend(ps),
                            _ => atoms.push(Atom::Word(ps)),
                        }
                    }
                }
                Inline::CommentStart(_) => self.in_comment += 1,
                Inline::CommentEnd(id) => {
                    self.in_comment = self.in_comment.saturating_sub(1);
                    if review {
                        if let Some(n) = self.cm_num.get(id) {
                            let mut props = p.mark.clone();
                            props.valign = VAlign::Super;
                            props.bold = true;
                            let ps = self.piece(&format!("[C{n}]"), &props, 0x8A6D00, None, None);
                            match atoms.last_mut() {
                                Some(Atom::Word(v)) => v.extend(ps),
                                _ => atoms.push(Atom::Word(ps)),
                            }
                        }
                    }
                }
                Inline::Field(kind, props) => {
                    let text = match (kind, self.fields) {
                        (FieldKind::Page, Some((p, _))) => p.to_string(),
                        (FieldKind::NumPages, Some((_, t))) => t.to_string(),
                        (FieldKind::Page, None) => "1".into(),
                        (FieldKind::NumPages, None) => "1".into(),
                    };
                    let color = props.color.unwrap_or(0);
                    self.push_text(&mut atoms, &text, props, color, None, None, false);
                }
            }
        }
        atoms
    }

    fn image_key(&mut self, part: &str) -> Option<String> {
        if let Some(k) = self.image_keys.get(part) {
            return Some(k.clone());
        }
        let m = self.doc.media.get(part)?;
        self.out.images.insert(part.to_string(), m.bytes.clone());
        self.image_keys.insert(part.to_string(), part.to_string());
        Some(part.to_string())
    }

    /// Lay out a paragraph into line units, `x0`..`x0 + width`.
    fn para(&mut self, p: &Para, x0: f32, width: f32) -> Vec<Unit> {
        let atoms = self.atoms(p);
        let pp = &p.props;
        let left = x0 + pp.ind_left;
        let right = x0 + width - pp.ind_right;
        let first_x = left + pp.ind_first;
        let mut marker: Vec<Piece> = Vec::new();
        let mut text_first = first_x;
        if let Some(l) = &p.list {
            let mut props = p.mark.clone();
            props.underline = false;
            props.strike = false;
            let color = props.color.unwrap_or(0);
            marker = self.piece(&l.marker, &props, color, None, None);
            let mw: f32 = marker.iter().map(|m| m.width).sum();
            text_first = (first_x + mw + 4.0).max(left);
            if first_x + mw + 4.0 > left {
                // Marker overflows the hanging indent: Word moves to the next tab stop.
                text_first = ((first_x + mw + 4.0 - x0) / 36.0).ceil() * 36.0 + x0;
            }
        }
        // Break into lines.
        let mut lines: Vec<(Vec<LItem>, bool, bool)> = Vec::new(); // (items, ends with break, page break after)
        let mut cur: Vec<LItem> = Vec::new();
        let mut x = text_first;
        let mut line_start = text_first;
        // Right limit of the current line: a tab stop past the right indent extends it.
        let mut line_right = right;
        let mut i = 0;
        let mut atoms = atoms;
        let new_line = |cur: &mut Vec<LItem>, lines: &mut Vec<(Vec<LItem>, bool, bool)>, brk: bool, pb: bool| {
            // Drop trailing spaces.
            while matches!(cur.last(), Some(LItem::P(_, p)) if p.space) {
                cur.pop();
            }
            lines.push((std::mem::take(cur), brk, pb));
        };
        while i < atoms.len() {
            let avail = line_right - x;
            match &atoms[i] {
                Atom::Word(ps) => {
                    let w: f32 = ps.iter().map(|p| p.width).sum();
                    if w <= avail + 0.01 || (cur.is_empty() && w <= right - line_start + 0.01) {
                        if w > avail + 0.01 {
                            // Only possible at line start: fits the full line.
                        }
                        for pc in ps.clone() {
                            let pw = pc.width;
                            cur.push(LItem::P(x, pc));
                            x += pw;
                        }
                        i += 1;
                    } else if w > right - line_start + 0.01 || (cur.is_empty() && w > avail) {
                        // Longer than a whole line: split by characters.
                        let mut rest: Vec<Piece> = Vec::new();
                        let mut placed_any = false;
                        let mut done = false;
                        for pc in ps.clone() {
                            if done {
                                rest.push(pc);
                                continue;
                            }
                            let mut head = String::new();
                            let mut hw = 0.0;
                            let mut tail = String::new();
                            for c in pc.text.chars() {
                                if !tail.is_empty() {
                                    tail.push(c);
                                    continue;
                                }
                                let mut b = [0u8; 4];
                                let cw = self.out.fonts.width(pc.font, c.encode_utf8(&mut b), pc.size);
                                if x + hw + cw > right + 0.01 && (placed_any || !head.is_empty()) {
                                    tail.push(c);
                                } else {
                                    head.push(c);
                                    hw += cw;
                                }
                            }
                            if !head.is_empty() {
                                let mut h = pc.clone();
                                h.text = head;
                                h.width = hw;
                                cur.push(LItem::P(x, h));
                                x += hw;
                                placed_any = true;
                            }
                            if !tail.is_empty() {
                                let mut t = pc.clone();
                                t.width = self.out.fonts.width(t.font, &tail, t.size);
                                t.text = tail;
                                rest.push(t);
                                done = true;
                            }
                        }
                        if rest.is_empty() {
                            i += 1;
                        } else {
                            atoms[i] = Atom::Word(rest);
                            new_line(&mut cur, &mut lines, false, false);
                            line_start = left;
                            line_right = right;
                            x = left;
                        }
                    } else {
                        new_line(&mut cur, &mut lines, false, false);
                        line_start = left;
                        line_right = right;
                        x = left;
                    }
                }
                Atom::Space(pc) => {
                    if !cur.is_empty() {
                        let pw = pc.width;
                        cur.push(LItem::P(x, pc.clone()));
                        x += pw;
                    }
                    i += 1;
                }
                Atom::Tab(pc) => {
                    let rel = x - x0;
                    // The next stop: a custom one, the hanging indent, or a
                    // default stop every half inch.
                    let custom = pp.tabs.iter().find(|t| t.pos > rel + 0.5);
                    let hanging = (pp.ind_first < 0.0 && x < left - 0.5).then_some(left - x0);
                    let (pos, kind, leader) = match (custom, hanging) {
                        (Some(t), h) if h.map_or(true, |h| t.pos <= h) => (t.pos, t.kind, t.leader),
                        (_, Some(h)) => (h, TabKind::Left, None),
                        _ => {
                            let mut next = ((rel / 36.0).floor() + 1.0) * 36.0;
                            if next - rel < 2.0 {
                                next += 36.0;
                            }
                            (next, TabKind::Left, None)
                        }
                    };
                    let target = x0 + pos;
                    if custom.is_some() {
                        line_right = line_right.max(target);
                    }
                    if custom.is_none() && target > right {
                        new_line(&mut cur, &mut lines, false, false);
                        line_start = left;
                        line_right = right;
                        x = left;
                    } else {
                        // Right, centre and decimal stops align the text up
                        // to the next tab or line break.
                        let (seg, before_point) = segment_width(self.out, &atoms[i + 1..]);
                        let nx = match kind {
                            TabKind::Left => target,
                            TabKind::Right => target - seg,
                            TabKind::Center => target - seg / 2.0,
                            TabKind::Decimal => target - before_point,
                        }
                        .max(x);
                        let mut t = pc.clone();
                        t.text = String::new();
                        t.width = nx - x;
                        t.underline = false;
                        t.strike = false;
                        let lead = leader.map(|c| {
                            let mut l = pc.clone();
                            let mut b = [0u8; 4];
                            let cw = self.out.fonts.width(l.font, c.encode_utf8(&mut b), l.size).max(0.1);
                            let n = ((nx - x - cw) / cw).floor().max(0.0) as usize;
                            l.text = std::iter::repeat(c).take(n).collect();
                            l.width = n as f32 * cw;
                            l.underline = false;
                            l.strike = false;
                            l
                        });
                        match lead {
                            Some(l) if !l.text.is_empty() => {
                                // Gap, then the leader ending at the text.
                                t.width -= l.width;
                                let lw = l.width;
                                cur.push(LItem::P(x, t));
                                cur.push(LItem::P(nx - lw, l));
                            }
                            _ => cur.push(LItem::P(x, t)),
                        }
                        x = nx;
                    }
                    i += 1;
                }
                Atom::Break => {
                    new_line(&mut cur, &mut lines, true, false);
                    line_start = left;
                    line_right = right;
                    x = left;
                    i += 1;
                }
                Atom::PageBreak => {
                    new_line(&mut cur, &mut lines, true, true);
                    line_start = left;
                    line_right = right;
                    x = left;
                    i += 1;
                }
                Atom::Image { key, w, h } => {
                    let maxw = (right - line_start).max(10.0);
                    let (iw, ih) = if *w > maxw { (maxw, h * maxw / w) } else { (*w, *h) };
                    if iw > avail + 0.01 && !cur.is_empty() {
                        new_line(&mut cur, &mut lines, false, false);
                        line_start = left;
                        line_right = right;
                        x = left;
                        continue;
                    }
                    cur.push(LItem::Img(x, key.clone(), iw, ih));
                    x += iw;
                    i += 1;
                }
            }
        }
        if !cur.is_empty() || lines.is_empty() || lines.last().is_some_and(|l| l.1 && !l.2) {
            new_line(&mut cur, &mut lines, true, false);
        }
        // Mark font metrics for empty lines.
        let mark_st = style_of(&p.mark);
        let mark_font = super::font::std_id(mark_st);
        let (mark_asc, mark_desc) = line_metrics(self.out, mark_font, p.mark.size);
        let n = lines.len();
        let mut units = Vec::new();
        for (li, (items, brk, pb)) in lines.into_iter().enumerate() {
            let mut asc: f32 = 0.0;
            let mut desc: f32 = 0.0;
            let mut img_h: f32 = 0.0;
            let mut has_text = false;
            for it in &items {
                match it {
                    LItem::P(_, pc) => {
                        // Superscripts and subscripts (raised or lowered
                        // smaller text) keep the line's spacing.
                        asc = asc.max(pc.asc);
                        desc = desc.max(pc.desc);
                        has_text = true;
                    }
                    LItem::Img(_, _, _, h) => img_h = img_h.max(*h),
                }
            }
            // A line that holds only a picture is as tall as the picture:
            // Word adds nothing below it for the paragraph mark (measured:
            // a 100 pt picture gives a 100.5 pt line at single spacing).
            let image_only = !has_text && img_h > 0.0;
            if !has_text {
                asc = asc.max(mark_asc);
                desc = desc.max(mark_desc);
            }
            if li == 0 && !marker.is_empty() {
                // The marker sits on the line without making it taller,
                // even when its glyph comes from a fallback font.
                for m in &marker {
                    asc = asc.max(m.asc.min(mark_asc));
                    desc = desc.max(m.desc.min(mark_desc));
                }
            }
            let text_h = asc + desc;
            let above = asc.max(img_h);
            let natural = if image_only { img_h.max(text_h) } else { above + desc };
            let (h, baseline) = match pp.line {
                LineSpacing::Auto(m) => {
                    let extra = text_h * (m - 1.0).max(0.0);
                    (natural + extra, above)
                }
                LineSpacing::Exact(v) => (v, (v * asc / text_h.max(0.01)).min(v)),
                LineSpacing::AtLeast(v) => (natural.max(v), above + (v - natural).max(0.0) * 0.0),
            };
            let mut u = Unit { h, ..Default::default() };
            let last = li == n - 1;
            // Justification.
            let mut items = items;
            let line_w = items.iter().map(|it| match it {
                LItem::P(x, p) => x + p.width,
                LItem::Img(x, _, w, _) => x + w,
            });
            let end = line_w.fold(0.0f32, f32::max);
            let start = if li == 0 { text_first } else { left };
            let extra = (right - end.max(start)).max(0.0);
            let has_tab = items.iter().any(|it| matches!(it, LItem::P(_, p) if p.text.is_empty() && !p.space));
            match pp.align {
                Align::Center if !has_tab => shift_items(&mut items, extra / 2.0),
                Align::Right if !has_tab => shift_items(&mut items, extra),
                Align::Justify if !last && !brk && !has_tab => {
                    let spaces = items.iter().filter(|it| matches!(it, LItem::P(_, p) if p.space)).count();
                    if spaces > 0 {
                        let add = extra / spaces as f32;
                        let mut acc = 0.0;
                        for it in items.iter_mut() {
                            match it {
                                LItem::P(x, p) => {
                                    *x += acc;
                                    if p.space {
                                        acc += add;
                                    }
                                }
                                LItem::Img(x, ..) => *x += acc,
                            }
                        }
                    }
                }
                _ => {}
            }
            // Paragraph shading behind the line.
            if let Some(bg) = pp.shading {
                u.items.push(Item::Rect { x: left - 2.0, y: 0.0, w: right - left + 4.0, h, fill: Some(bg), stroke: None });
            }
            if li == 0 && !marker.is_empty() {
                let mut mx = first_x;
                for m in &marker {
                    u.items.push(Item::Text { x: mx, y: baseline + m.rise, size: m.size, font: m.font, text: m.text.clone(), color: m.color });
                    mx += m.width;
                }
            }
            for it in &items {
                match it {
                    LItem::P(x, pc) => {
                        let y = baseline + pc.rise;
                        if let Some(hl) = pc.highlight {
                            u.items.insert(0, Item::Rect { x: *x, y: baseline - pc.asc, w: pc.width, h: pc.asc + pc.desc, fill: Some(hl), stroke: None });
                        }
                        if !pc.text.is_empty() {
                            u.items.push(Item::Text { x: *x, y, size: pc.size, font: pc.font, text: pc.text.clone(), color: pc.color });
                        }
                        let thick = (pc.size * 0.05).max(0.5);
                        if pc.underline && !pc.text.is_empty() {
                            u.items.push(Item::Line {
                                x1: *x,
                                y1: y + pc.size * 0.12,
                                x2: x + pc.width,
                                y2: y + pc.size * 0.12,
                                stroke: Stroke::solid(pc.color, thick),
                            });
                        }
                        if pc.strike && !pc.text.is_empty() {
                            u.items.push(Item::Line {
                                x1: *x,
                                y1: y - pc.size * 0.28,
                                x2: x + pc.width,
                                y2: y - pc.size * 0.28,
                                stroke: Stroke::solid(pc.color, thick),
                            });
                        }
                        if let Some(url) = &pc.link {
                            u.items.push(Item::Link { x: *x, y: y - pc.asc, w: pc.width, h: pc.asc + pc.desc, url: url.clone() });
                        }
                    }
                    LItem::Img(x, key, w, ih) => {
                        u.items.push(Item::Image { x: *x, y: baseline - ih, w: *w, h: *ih, key: key.clone() });
                    }
                }
            }
            if li == 0 {
                u.before = pp.space_before;
                u.break_before = pp.page_break_before;
            }
            if last {
                u.after = pp.space_after;
                if pp.border_bottom {
                    let yb = h + pp.space_after / 2.0;
                    u.items.push(Item::Line { x1: left, y1: yb, x2: right, y2: yb, stroke: Stroke::solid(0xA6A6A6, 0.75) });
                }
            }
            // Keep paragraphs marked keep-next (headings) with what follows;
            // keep the first two lines together (no orphans).
            // A paragraph of two lines stays whole for the same reason.
            u.keep_next = (pp.keep_next && last) || (li == 0 && n > 1) || (li == n.saturating_sub(2) && n > 2 && li > 0);
            // Footnote references in this line.
            let _ = &items;
            units.push(u);
            if pb {
                units.push(Unit { break_before: true, ..Default::default() });
            }
        }
        // Footnote numbers: attach to the line holding the reference (by text search is
        // unreliable; attach all of the paragraph's notes to its first line).
        let mut notes = Vec::new();
        for inl in &p.inlines {
            if let Inline::FootnoteRef(id) = inl {
                if let Some(n) = self.fn_num.get(id) {
                    notes.push(*n);
                }
            }
        }
        if let Some(u) = units.first_mut() {
            u.notes = notes;
        }
        units
    }

    fn table(&mut self, t: &Table, x0: f32, width: f32) -> Vec<Unit> {
        let ncols = t.rows.iter().map(|r| r.cells.iter().map(|c| c.span.max(1) as usize).sum::<usize>()).max().unwrap_or(0);
        if ncols == 0 {
            return Vec::new();
        }
        let mut grid: Vec<f32> = t.grid.clone();
        if grid.len() < ncols {
            let known: f32 = grid.iter().sum();
            let rest = ((width - known) / (ncols - grid.len()) as f32).max(20.0);
            grid.resize(ncols, rest);
        }
        let total: f32 = grid.iter().sum();
        if total > width && total > 0.0 {
            let k = width / total;
            for g in grid.iter_mut() {
                *g *= k;
            }
        }
        let total: f32 = grid.iter().sum();
        let tx = match t.align {
            Align::Center => x0 + (width - total) / 2.0,
            Align::Right => x0 + width - total,
            _ => x0,
        };
        let mut colx = vec![tx];
        for g in &grid {
            colx.push(colx.last().unwrap() + g);
        }
        let tid = self.tables.len();
        self.tables.push(Vec::new());
        // Lay out cell contents.
        struct C {
            col: usize,
            span: usize,
            units: Vec<Unit>,
            h: f32,
            vmerge: VMerge,
            shading: Option<u32>,
            rows: usize,
        }
        // Word's row is as tall as its content plus the table's top and
        // bottom cell margins plus one border width (measured: a line of
        // 11.5 pt gives a 12 pt row with half-point borders). The table's
        // outer borders lie inside it, so the first and last rows get the
        // other half of theirs.
        let edge = if t.borders { 0.25 } else { 0.0 };
        let last_row = t.rows.len().saturating_sub(1);
        let pads = |ri: usize| (t.cell_pad.0 + edge + if ri == 0 { edge } else { 0.0 }, t.cell_pad.1 + edge + if ri == last_row { edge } else { 0.0 });
        let mut rows: Vec<Vec<C>> = Vec::new();
        for (ri, r) in t.rows.iter().enumerate() {
            let (pad_top, pad_bottom) = pads(ri);
            let mut cells = Vec::new();
            let mut col = 0;
            for c in &r.cells {
                let span = c.span.max(1) as usize;
                let x = colx[col.min(ncols)];
                let w = colx[(col + span).min(ncols)] - x;
                let units = if c.vmerge == VMerge::Continue { Vec::new() } else { self.blocks(&c.blocks, x + CELL_PAD, (w - 2.0 * CELL_PAD).max(4.0)) };
                // In a cell the space before the first paragraph and after
                // the last one count, as in Word.
                let h = units_height(&units) + units.first().map_or(0.0, |u| u.before) + units.last().map_or(0.0, |u| u.after);
                cells.push(C { col, span, units, h: h + pad_top + pad_bottom, vmerge: c.vmerge, shading: c.shading, rows: 1 });
                col += span;
            }
            rows.push(cells);
        }
        // Vertical merges: count rows each restart spans.
        for ri in 0..rows.len() {
            for ci in 0..rows[ri].len() {
                if rows[ri][ci].vmerge == VMerge::Restart {
                    let col = rows[ri][ci].col;
                    let mut k = 1;
                    while ri + k < rows.len() && rows[ri + k].iter().any(|c| c.col == col && c.vmerge == VMerge::Continue) {
                        k += 1;
                    }
                    rows[ri][ci].rows = k;
                }
            }
        }
        let mut heights: Vec<f32> = rows
            .iter()
            .zip(&t.rows)
            .map(|(cells, r)| {
                let h = cells.iter().filter(|c| c.rows == 1 && c.vmerge != VMerge::Continue).map(|c| c.h).fold(0.0f32, f32::max);
                // No minimum for a row with content: Word's row is as tall
                // as its lines (11.5 pt for one line of 10 pt Arial).
                h.max(r.height.unwrap_or(0.0)).max(if h > 1.0 { 0.0 } else { 12.0 })
            })
            .collect();
        for ri in 0..rows.len() {
            for c in &rows[ri] {
                if c.rows > 1 {
                    let span_h: f32 = heights[ri..ri + c.rows].iter().sum();
                    if c.h > span_h {
                        heights[ri + c.rows - 1] += c.h - span_h;
                    }
                }
            }
        }
        let mut units = Vec::new();
        for (ri, cells) in rows.into_iter().enumerate() {
            let h = heights[ri];
            let mut u = Unit { h, table: Some(tid), header_row: t.rows[ri].header && ri < 3, ..Default::default() };
            let mut fills = Vec::new();
            let mut content = Vec::new();
            let mut borders = Vec::new();
            for c in cells {
                if c.vmerge == VMerge::Continue {
                    continue;
                }
                let x = colx[c.col.min(ncols)];
                let w = colx[(c.col + c.span).min(ncols)] - x;
                let ch: f32 = heights[ri..(ri + c.rows).min(heights.len())].iter().sum();
                if let Some(s) = c.shading {
                    fills.push(Item::Rect { x, y: 0.0, w, h: ch, fill: Some(s), stroke: None });
                }
                if t.borders {
                    borders.push(Item::Rect { x, y: 0.0, w, h: ch, fill: None, stroke: Some(Stroke::solid(t.border_color, 0.5)) });
                }
                let mut y = pads(ri).0;
                let mut after = 0.0f32;
                for (k, mut cu) in c.units.into_iter().enumerate() {
                    y += if k > 0 { after.max(cu.before) } else { cu.before };
                    shift(&mut cu.items, 0.0, y);
                    content.extend(cu.items);
                    u.notes.extend(cu.notes);
                    y += cu.h;
                    after = cu.after;
                }
            }
            u.items.extend(fills);
            u.items.extend(content);
            u.items.extend(borders);
            if u.header_row {
                self.tables[tid].push(u.clone());
            }
            units.push(u);
        }
        // A table has no space after it in Word: the next paragraph's
        // space before is all there is.
        // A header row should not end a page on its own.
        for u in units.iter_mut() {
            if u.header_row {
                u.keep_next = true;
            }
        }
        units
    }

    fn blocks(&mut self, blocks: &[Block], x0: f32, width: f32) -> Vec<Unit> {
        let mut out = Vec::new();
        for b in blocks {
            match b {
                Block::Para(p) => out.extend(self.para(p, x0, width)),
                Block::Table(t) => out.extend(self.table(t, x0, width)),
            }
        }
        out
    }
}

/// Width of the text after a tab, up to the next tab or line break, and
/// the width of its part before the first '.' (for decimal stops).
fn segment_width(out: &mut Output, atoms: &[Atom]) -> (f32, f32) {
    let mut w = 0.0;
    let mut point: Option<f32> = None;
    for a in atoms {
        match a {
            Atom::Word(ps) => {
                for p in ps {
                    if point.is_none() {
                        if let Some(k) = p.text.find('.') {
                            point = Some(w + out.fonts.width(p.font, &p.text[..k], p.size));
                        }
                    }
                    w += p.width;
                }
            }
            Atom::Space(p) => w += p.width,
            Atom::Image { w: iw, .. } => w += iw,
            Atom::Tab(_) | Atom::Break | Atom::PageBreak => break,
        }
    }
    (w, point.unwrap_or(w))
}

fn shift_items(items: &mut [LItem], dx: f32) {
    for it in items {
        match it {
            LItem::P(x, _) | LItem::Img(x, ..) => *x += dx,
        }
    }
}

fn number_notes(blocks: &[Block], fns: &mut HashMap<String, usize>, ens: &mut HashMap<String, usize>, cms: &mut HashMap<String, usize>) {
    for b in blocks {
        match b {
            Block::Para(p) => {
                for i in &p.inlines {
                    match i {
                        Inline::FootnoteRef(id) if !fns.contains_key(id) => {
                            let n = fns.len() + 1;
                            fns.insert(id.clone(), n);
                        }
                        Inline::EndnoteRef(id) if !ens.contains_key(id) => {
                            let n = ens.len() + 1;
                            ens.insert(id.clone(), n);
                        }
                        Inline::CommentStart(id) | Inline::CommentEnd(id) if !cms.contains_key(id) => {
                            let n = cms.len() + 1;
                            cms.insert(id.clone(), n);
                        }
                        _ => {}
                    }
                }
            }
            Block::Table(t) => {
                for r in &t.rows {
                    for c in &r.cells {
                        number_notes(&c.blocks, fns, ens, cms);
                    }
                }
            }
        }
    }
}

/// Space between two paragraphs: the larger of the space after the first
/// and the space before the second, not their sum. Measured in Word
/// (after 20 pt, before 30 pt: 30 pt apart; after 30, before 20: 30).
fn gap(after: f32, before: f32) -> f32 {
    after.max(before)
}

fn units_height(units: &[Unit]) -> f32 {
    let mut h = 0.0;
    for (k, u) in units.iter().enumerate() {
        if k > 0 {
            h += gap(units[k - 1].after, u.before);
        }
        h += u.h;
    }
    h
}

fn place(page: &mut Page, units: Vec<Unit>, y0: f32) {
    let mut y = y0;
    let mut after = 0.0f32;
    for (k, mut u) in units.into_iter().enumerate() {
        if k > 0 {
            y += gap(after, u.before);
        }
        shift(&mut u.items, 0.0, y);
        page.items.extend(u.items);
        y += u.h;
        after = u.after;
    }
}

/// Render a document into `out`.
pub fn render(doc: &Doc, out: &mut Output) {
    render_with(doc, out, Options::default())
}

pub fn render_with(doc: &Doc, out: &mut Output, opts: Options) {
    let pg = doc.page.clone();
    let x0 = pg.left;
    let width = (pg.width - pg.left - pg.right).max(72.0);
    let top = pg.top;
    let bottom = pg.height - pg.bottom;
    out.title = doc.title.clone();
    let mut l = L {
        out,
        doc,
        opts,
        fn_num: HashMap::new(),
        en_num: HashMap::new(),
        cm_num: HashMap::new(),
        in_comment: 0,
        fields: None,
        tables: Vec::new(),
        image_keys: HashMap::new(),
    };
    number_notes(&doc.body, &mut l.fn_num, &mut l.en_num, &mut l.cm_num);
    let mut units = l.blocks(&doc.body, x0, width);
    // Endnotes and comments go at the end.
    let tail_section = |l: &mut L, title: &str, entries: Vec<(String, Vec<Block>)>| -> Vec<Unit> {
        if entries.is_empty() {
            return Vec::new();
        }
        let (mut hp, mut hr) = write::style_props("Heading3");
        hp.space_before = 18.0;
        hr.color = Some(0x404040);
        let mut head = Para::new(hp, hr.clone());
        head.inlines.push(Inline::Text(Run::new(title, hr)));
        let mut v = l.para(&head, x0, width);
        for (label, blocks) in entries {
            let mut first = true;
            for b in &blocks {
                let mut b = b.clone();
                if let (true, Block::Para(p)) = (first, &mut b) {
                    let mut rp = p.mark.clone();
                    rp.bold = true;
                    p.inlines.insert(0, Inline::Text(Run::new(&format!("{label} "), rp)));
                    first = false;
                }
                v.extend(l.blocks(std::slice::from_ref(&b), x0, width));
            }
        }
        v
    };
    let mut ens: Vec<(usize, &Note)> = doc.endnotes.iter().filter_map(|n| l.en_num.get(&n.id).map(|k| (*k, n))).collect();
    ens.sort_by_key(|x| x.0);
    let en_entries = ens.iter().map(|(k, n)| (format!("{}.", read::roman(*k as u32).to_lowercase()), n.blocks.clone())).collect();
    units.extend(tail_section(&mut l, "Notes", en_entries));
    if opts.review {
        let mut cms: Vec<(usize, &Comment)> = doc.comments.iter().filter_map(|c| l.cm_num.get(&c.id).map(|k| (*k, c))).collect();
        cms.sort_by_key(|x| x.0);
        let entries = cms
            .iter()
            .map(|(k, c)| {
                let mut blocks = c.blocks.clone();
                if let Some(Block::Para(p)) = blocks.first_mut() {
                    let mut rp = p.mark.clone();
                    rp.italic = true;
                    rp.color = Some(0x595959);
                    let who = if c.author.is_empty() { String::new() } else { format!("({}) ", c.author) };
                    p.inlines.insert(0, Inline::Text(Run::new(&who, rp)));
                }
                (format!("[C{k}]"), blocks)
            })
            .collect();
        units.extend(tail_section(&mut l, "Comments", entries));
    }
    // Footnote bodies by number.
    let mut fn_units: HashMap<usize, Vec<Unit>> = HashMap::new();
    for n in &doc.footnotes {
        if let Some(&k) = l.fn_num.get(&n.id) {
            let mut blocks = n.blocks.clone();
            if let Some(Block::Para(p)) = blocks.first_mut() {
                let mut rp = p.mark.clone();
                rp.valign = VAlign::Super;
                p.inlines.retain(|i| !matches!(i, Inline::FootnoteRef(_)));
                p.inlines.insert(0, Inline::Text(Run::new(&format!("{k} "), rp)));
            }
            fn_units.insert(k, l.blocks(&blocks, x0, width));
        }
    }
    // Paginate.
    let mut pages: Vec<Page> = vec![Page::new(pg.width, pg.height)];
    let mut page_notes: Vec<Vec<usize>> = vec![Vec::new()];
    let mut y = top;
    let mut at_top = true;
    // Not the first page. Word drops the space before the first paragraph
    // of every page except the first one of the document (measured: 18 pt
    // before moves the first line of page 1 down by 18 pt; 30 pt before
    // moves nothing at the top of a later page, after a page break or not).
    let mut flowed = false;
    // Space after the unit above.
    let mut after = 0.0f32;
    // Nothing but repeated header rows on the page yet.
    let mut fresh = true;
    let mut fn_h = 0.0f32;
    let mut cur_table: Option<usize> = None;
    let n = units.len();
    let mut i = 0;
    while i < n {
        let u = &units[i];
        if u.break_before && !fresh {
            pages.push(Page::new(pg.width, pg.height));
            page_notes.push(Vec::new());
            y = top;
            at_top = true;
            flowed = true;
            after = 0.0;
            fresh = true;
            fn_h = 0.0;
        }
        if u.h == 0.0 && u.items.is_empty() {
            i += 1;
            continue;
        }
        let before = if !at_top {
            gap(after, u.before)
        } else if flowed {
            0.0
        } else {
            u.before
        };
        let note_h: f32 = u.notes.iter().filter_map(|k| fn_units.get(k)).map(|v| units_height(v) + 2.0).sum::<f32>()
            + if fn_h == 0.0 && !u.notes.is_empty() { 10.0 } else { 0.0 };
        // Keep-with-next chains: the next unit must fit too.
        let mut chain_h = before + u.h;
        let mut j = i;
        while units[j].keep_next && j + 1 < n && chain_h < (bottom - top) * 0.5 {
            j += 1;
            chain_h += gap(units[j - 1].after, units[j].before) + units[j].h;
        }
        let fits = y + chain_h + fn_h + note_h <= bottom + 0.01;
        if !fits && !fresh {
            pages.push(Page::new(pg.width, pg.height));
            page_notes.push(Vec::new());
            y = top;
            at_top = true;
            flowed = true;
            after = 0.0;
            fresh = true;
            fn_h = 0.0;
            // Repeat table header rows.
            if let (Some(t), false) = (u.table, u.header_row) {
                if cur_table == Some(t) {
                    for hu in l.tables[t].clone() {
                        let mut items = hu.items.clone();
                        shift(&mut items, 0.0, y);
                        pages.last_mut().unwrap().items.extend(items);
                        y += hu.h;
                        at_top = false;
                    }
                }
            }
            continue;
        }
        let u = &units[i];
        y += before;
        let mut items = u.items.clone();
        shift(&mut items, 0.0, y);
        pages.last_mut().unwrap().items.extend(items);
        y += u.h;
        after = u.after;
        if !u.notes.is_empty() {
            fn_h += note_h;
            page_notes.last_mut().unwrap().extend(u.notes.iter().copied());
        }
        cur_table = u.table;
        at_top = false;
        fresh = false;
        i += 1;
    }
    let total = pages.len();
    // Footnotes at the bottom of each page.
    for (pi, notes) in page_notes.iter().enumerate() {
        if notes.is_empty() {
            continue;
        }
        let mut list: Vec<Unit> = Vec::new();
        for k in notes {
            if let Some(v) = fn_units.get(k) {
                list.extend(v.iter().cloned());
            }
        }
        let h = units_height(&list);
        let y0 = bottom - h;
        pages[pi].items.push(Item::Line { x1: x0, y1: y0 - 6.0, x2: x0 + 144.0, y2: y0 - 6.0, stroke: Stroke::solid(0x000000, 0.5) });
        place(&mut pages[pi], list, y0);
    }
    // Headers and footers.
    for (pi, page) in pages.iter_mut().enumerate() {
        let num = pi + 1;
        let pick = |hf: &HeaderFooter| -> Vec<Block> {
            if num == 1 && doc.title_page {
                return hf.first.clone().unwrap_or_default();
            }
            if num % 2 == 0 {
                if let Some(e) = &hf.even {
                    return e.clone();
                }
            }
            hf.default.clone()
        };
        l.fields = Some((num, total));
        let hb = pick(&doc.header);
        if !hb.is_empty() {
            let us = l.blocks(&hb, x0, width);
            place(page, us, pg.header);
        }
        let fb = pick(&doc.footer);
        if !fb.is_empty() {
            let us = l.blocks(&fb, x0, width);
            let h = units_height(&us);
            place(page, us, pg.height - pg.footer - h);
        }
    }
    l.out.pages.extend(pages);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::font::FontSet;

    fn doc_from(md: &str) -> Doc {
        let input = md_parse::MdInput { load_image: &|_| None, page: crate::docx::Page::a4() };
        md_parse::parse(md, &input)
    }

    /// Baseline of the first line on page 0 whose text contains `start`
    /// (spaces ignored: a line is drawn as several text items).
    fn baseline(out: &Output, start: &str) -> f32 {
        let mut items: Vec<(f32, f32, &str)> = out.pages[0]
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { x, y, text, .. } => Some((*y, *x, text.as_str())),
                _ => None,
            })
            .collect();
        items.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let want: String = start.split_whitespace().collect();
        let mut i = 0;
        while i < items.len() {
            let y = items[i].0;
            let mut line = String::new();
            while i < items.len() && (items[i].0 - y).abs() < 0.01 {
                line.extend(items[i].2.split_whitespace());
                i += 1;
            }
            if line.contains(&want) {
                return y;
            }
        }
        panic!("no line with {start:?}")
    }

    /// The positions here were read from the PDF that Microsoft Word 2021
    /// exported for the same document (bench/office_check.py keeps it).
    /// They pin down four rules: the first paragraph of the document keeps
    /// its space before; between paragraphs the larger of space after and
    /// space before applies; a table row is one line plus a border; there
    /// is no space after a table.
    #[test]
    fn spacing_matches_word() {
        let md = "# Benchmark report

## Section 1

This paragraph has **bold**, *italic* and `code` text, and it is long enough to wrap over two or three lines on an A4 page with normal margins. Section 1 repeats it.

- first point
- second point
  - nested point

| Item | Qty | Price |
|---|--:|--:|
| Item 1 | 1 | 1.50 |
| Item 2 | 2 | 3.00 |
| Item 3 | 3 | 4.50 |
| Item 4 | 4 | 6.00 |
| Item 5 | 5 | 7.50 |

## Section 2

End.
";
        let d = doc_from(md);
        let mut out = Output::new(FontSet::standard_only());
        render(&d, &mut out);
        let word = [
            ("Benchmark report", 106.9),
            ("Section 1", 137.8),
            ("This paragraph", 155.2),
            ("first point", 192.9),
            ("second point", 209.4),
            ("nested point", 226.0),
            ("Item 1", 259.9),
            ("Item 2", 272.0),
            ("Item 5", 308.0),
            ("Section 2", 337.7),
        ];
        for (text, y) in word {
            let ours = baseline(&out, text);
            assert!((ours - y).abs() <= 1.0, "{text}: {ours} here, {y} in Word");
        }
    }

    #[test]
    fn table_border_colour_and_cell_margins_round_trip() {
        let mut d = doc_from(
            "| A | B |
|---|---|
| 1 | 2 |
",
        );
        let Block::Table(t) = &mut d.body[0] else { panic!("expected a table") };
        assert_eq!(t.border_color, crate::docx::GRID_COLOR);
        assert_eq!(t.cell_pad, (0.0, 0.0));
        // As written by default.
        let back = crate::docx::read(&crate::docx::write(&d).unwrap()).unwrap();
        let Block::Table(b) = &back.body[0] else { panic!("expected a table") };
        assert_eq!((b.borders, b.border_color, b.cell_pad), (true, crate::docx::GRID_COLOR, (0.0, 0.0)));
        // Another colour and margins are kept.
        let Block::Table(t) = &mut d.body[0] else { unreachable!() };
        t.border_color = 0x1F3A5F;
        t.cell_pad = (3.0, 4.5);
        let back = crate::docx::read(&crate::docx::write(&d).unwrap()).unwrap();
        let Block::Table(b) = &back.body[0] else { panic!("expected a table") };
        assert_eq!((b.border_color, b.cell_pad), (0x1F3A5F, (3.0, 4.5)));
        // The rows get taller by the margins.
        let row_step = |doc: &Doc| {
            let mut out = Output::new(FontSet::standard_only());
            render(doc, &mut out);
            baseline(&out, "1") - baseline(&out, "A")
        };
        let mut plain = d.clone();
        let Block::Table(p) = &mut plain.body[0] else { unreachable!() };
        p.cell_pad = (0.0, 0.0);
        assert!((row_step(&d) - row_step(&plain) - 7.5).abs() < 0.01);
    }

    #[test]
    fn paginates_and_numbers() {
        let mut md = String::from("# Title\n\n");
        for i in 0..120 {
            md.push_str(&format!("Paragraph number {i} with some words to fill the line and wrap around nicely when it is long enough to need it.\n\n"));
        }
        let mut d = doc_from(&md);
        let (pp, rp) = write::style_props("Footer");
        let mut f = Para::new(pp, rp.clone());
        f.inlines.push(Inline::Field(FieldKind::Page, rp.clone()));
        f.inlines.push(Inline::Text(Run::new(" of ", rp.clone())));
        f.inlines.push(Inline::Field(FieldKind::NumPages, rp));
        d.footer.default = vec![Block::Para(f)];
        let mut out = Output::new(FontSet::standard_only());
        render(&d, &mut out);
        let n = out.pages.len();
        assert!(n >= 5, "{n}");
        // Page 2 footer says "2 of N".
        let texts: Vec<String> = out.pages[1].items.iter().filter_map(|i| if let Item::Text { text, .. } = i { Some(text.clone()) } else { None }).collect();
        let joined = texts.join("");
        assert!(joined.contains(&format!("2 of {n}")), "{joined}");
        // Nothing below the bottom margin except the footer.
        for p in &out.pages {
            for it in &p.items {
                if let Item::Text { y, size, .. } = it {
                    assert!(*y <= 841.9 - 35.0 && *y >= 30.0, "{y} {size}");
                }
            }
        }
    }

    /// Baselines of the body text lines (size 11) on page 1.
    fn baselines(out: &Output) -> Vec<f32> {
        let mut ys: Vec<f32> =
            out.pages[0].items.iter().filter_map(|i| if let Item::Text { y, size, .. } = i { (*size == 11.0).then_some(*y) } else { None }).collect();
        ys.sort_by(f32::total_cmp);
        ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        ys
    }

    #[test]
    fn superscripts_keep_line_spacing() {
        let text = "Words that fill the line and wrap around a few times so that the paragraph has several lines in it, and the last one ends with a note.[^1]\n\n[^1]: The note.";
        let mut out = Output::new(FontSet::standard_only());
        render(&doc_from(text), &mut out);
        let ys = baselines(&out);
        assert!(ys.len() >= 2, "{ys:?}");
        let gaps: Vec<f32> = ys.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.iter().all(|g| (g - gaps[0]).abs() < 0.01), "{gaps:?}");
        // The same paragraph without the note has the same lines.
        let mut plain = Output::new(FontSet::standard_only());
        render(&doc_from(&text.replace("[^1]\n\n[^1]: The note.", "")), &mut plain);
        assert_eq!(baselines(&plain), ys);
    }

    #[test]
    fn task_lists_use_a_box_marker_and_list_spacing() {
        let mut out = Output::new(FontSet::standard_only());
        render(&doc_from("- one\n- two\n\nAfter.\n\n- [x] one\n- [ ] two\n\nAfter."), &mut out);
        let items: Vec<(String, f32)> =
            out.pages[0].items.iter().filter_map(|i| if let Item::Text { text, y, .. } = i { Some((text.clone(), *y)) } else { None }).collect();
        let y = |t: &str, n: usize| items.iter().filter(|i| i.0 == t).nth(n).map(|i| i.1).unwrap();
        // A box (or the missing-glyph mark without system fonts) in place of the bullet.
        assert_eq!(items.len(), 10, "{items:?}");
        assert_eq!(items.iter().filter(|i| i.0 == "\u{2022}").count(), 2, "{items:?}");
        // Same item spacing, and the same gap before the next paragraph.
        assert!(((y("two", 0) - y("one", 0)) - (y("two", 1) - y("one", 1))).abs() < 0.01);
        assert!(((y("After.", 0) - y("two", 0)) - (y("After.", 1) - y("two", 1))).abs() < 0.01);
        assert!(y("After.", 0) - y("two", 0) > y("two", 0) - y("one", 0) + 4.0);
    }

    #[test]
    fn tab_stops_place_footer_parts_left_centre_and_right() {
        let d = doc_from("---\nfooter: \"Left | Middle | Right\"\n---\nBody.\n\nName:\tAda\n");
        // Written to .docx and read back, the stops survive.
        let bytes = write::write(&d).unwrap();
        let back = crate::docx::read(&bytes).unwrap();
        let tabs = |doc: &Doc| match &doc.footer.default[0] {
            Block::Para(p) => p.props.tabs.iter().map(|t| (t.pos.round(), t.kind)).collect::<Vec<_>>(),
            _ => vec![],
        };
        assert_eq!(tabs(&back), tabs(&d));
        assert_eq!(tabs(&d), vec![(226.0, TabKind::Center), (451.0, TabKind::Right)]);
        let mut out = Output::new(FontSet::standard_only());
        render(&back, &mut out);
        let texts: Vec<(String, f32, FontId, f32)> = out.pages[0]
            .items
            .iter()
            .filter_map(|i| if let Item::Text { text, x, size, font, .. } = i { Some((text.clone(), *x, *font, *size)) } else { None })
            .collect();
        let mut at = |t: &str| texts.iter().find(|i| i.0 == t).map(|i| (i.1, out.fonts.width(i.2, &i.0, i.3)));
        let (l, _) = at("Left").unwrap();
        let (m, mw) = at("Middle").unwrap();
        let (r, rw) = at("Right").unwrap();
        let (x0, x1) = (72.0, 595.3 - 72.0);
        assert!((l - x0).abs() < 0.1, "{l}");
        assert!((m + mw / 2.0 - (x0 + x1) / 2.0).abs() < 0.5, "{m} {mw}");
        assert!((r + rw - x1).abs() < 0.5, "{r} {rw}");
        // A body tab goes to the next default stop (half an inch).
        let (a, _) = at("Ada").unwrap();
        assert!((a - (x0 + 36.0)).abs() < 0.1, "{a}");
    }

    #[test]
    fn wraps_within_margins() {
        let d = doc_from(
            "A long line of text that certainly does not fit into one line of an A4 page with one inch margins, so it must wrap at least once or twice.",
        );
        let mut out = Output::new(FontSet::standard_only());
        render(&d, &mut out);
        let mut maxx: f32 = 0.0;
        let mut ys = std::collections::BTreeSet::new();
        for it in &out.pages[0].items {
            if let Item::Text { x, y, text, size, font, .. } = it {
                let w = out.fonts.width(*font, text, *size);
                maxx = maxx.max(x + w);
                ys.insert((*y * 10.0) as i32);
            }
        }
        assert!(maxx <= 595.3 - 72.0 + 0.1, "{maxx}");
        assert!(ys.len() >= 2);
    }
}
