//! Markdown (CommonMark + GFM tables, strikethrough, autolinks, footnotes,
//! task lists) to the document model.

use super::write::{heading_style, list_indent, style_props, CODE_FONT};
use super::*;
use crate::image;

/// Settings for building a document from Markdown.
pub struct MdInput<'a> {
    /// Loads an image referenced by `![alt](path)`; `None` if unavailable.
    pub load_image: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    pub page: Page,
}

/// Shared builder state: list numbering, media parts, warnings.
pub struct Builder<'a> {
    pub input: &'a MdInput<'a>,
    pub next_num: u32,
    pub media: BTreeMap<String, MediaFile>,
    media_by_src: BTreeMap<String, String>,
    pub warnings: Vec<String>,
    pub notes: Vec<(String, String)>,
    /// Header/footer mode: `{PAGE}` and `{NUMPAGES}` become fields.
    pub fields: bool,
}

impl<'a> Builder<'a> {
    pub fn new(input: &'a MdInput<'a>) -> Builder<'a> {
        Builder { input, next_num: 1, media: BTreeMap::new(), media_by_src: BTreeMap::new(), warnings: Vec::new(), notes: Vec::new(), fields: false }
    }

    pub fn content_width(&self) -> f32 {
        (self.input.page.width - self.input.page.left - self.input.page.right).max(72.0)
    }

    /// Load an image into the media set, sized to fit the text width.
    pub fn image(&mut self, src: &str, alt: &str, width: Option<f32>) -> Option<Image> {
        let part = match self.media_by_src.get(src) {
            Some(p) => p.clone(),
            None => {
                let bytes = match (self.input.load_image)(src) {
                    Some(b) => b,
                    None => {
                        self.warnings.push(format!("image not found: {src}"));
                        return None;
                    }
                };
                let kind = image::sniff(&bytes);
                if !matches!(kind, image::Kind::Png | image::Kind::Jpeg | image::Kind::Gif) {
                    self.warnings.push(format!("unsupported image format: {src} (PNG, JPEG and GIF are supported)"));
                    return None;
                }
                let part = format!("word/media/image{}.{}", self.media.len() + 1, kind.ext());
                self.media.insert(part.clone(), MediaFile { bytes, content_type: kind.content_type().into() });
                self.media_by_src.insert(src.to_string(), part.clone());
                part
            }
        };
        let (pw, ph) = image::dimensions(&self.media[&part].bytes).unwrap_or((300, 200));
        let natural = pw as f32 * 0.75;
        let maxw = self.content_width();
        let w = width.unwrap_or(natural).min(maxw).max(1.0);
        let h = w * ph as f32 / pw.max(1) as f32;
        Some(Image { part, width: w, height: h, alt: alt.to_string() })
    }
}

/// Parse a Markdown document.
pub fn parse(md: &str, input: &MdInput) -> Doc {
    let mut b = Builder::new(input);
    let md = md.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = md.lines().map(expand_tabs).collect();
    let mut title = String::new();
    let mut header = None;
    let mut footer = None;
    // YAML front matter: `title:`, `header:` and `footer:` are used
    // ("left | centre | right" puts the parts at three tab stops).
    if lines.first().map(|l| l.trim() == "---").unwrap_or(false) {
        if let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---" || l.trim() == "...") {
            let value = |t: &str| {
                let t = t.trim();
                match t.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
                    Some(q) => q.replace("\\\"", "\"").replace("\\\\", "\\"),
                    None => t.trim_matches('\'').to_string(),
                }
            };
            for l in &lines[1..end + 1] {
                if let Some(t) = l.strip_prefix("title:") {
                    title = value(t);
                } else if let Some(t) = l.strip_prefix("header:") {
                    header = Some(value(t));
                } else if let Some(t) = l.strip_prefix("footer:") {
                    footer = Some(value(t));
                }
            }
            lines.drain(..end + 2);
        }
    }
    let lines = extract_footnotes(lines, &mut b);
    let blocks = parse_blocks(&lines, &mut b, 0);
    let mut blocks = blocks;
    // A front-matter title that is not also a heading in the text is shown
    // as the document's Title paragraph (as pandoc does).
    if !title.is_empty() && !blocks.iter().any(|b| matches!(b, Block::Para(p) if p.heading.is_some() && p.text().trim() == title)) {
        let mut p = para_of("Title", &mut b, "");
        p.inlines = vec![Inline::Text(Run::new(&title, p.mark.clone()))];
        p.heading = Some(0);
        blocks.insert(0, Block::Para(p));
    }
    let mut doc = Doc { page: input.page.clone(), title, ..Default::default() };
    doc.body = blocks;
    if let Some(h) = header {
        doc.header.default = super::spec::header_blocks(&crate::json::Json::Str(h), &mut b, "Header");
    }
    if let Some(f) = footer {
        doc.footer.default = super::spec::header_blocks(&crate::json::Json::Str(f), &mut b, "Footer");
    }
    let notes = std::mem::take(&mut b.notes);
    for (id, text) in notes {
        let (pp, rp) = style_props("FootnoteText");
        let mut p = Para::new(pp, rp.clone());
        p.style = Some("FootnoteText".into());
        p.inlines = inlines(&text, &rp, &mut b);
        doc.footnotes.push(Note { id, blocks: vec![Block::Para(p)] });
    }
    doc.media = std::mem::take(&mut b.media);
    doc.warnings = std::mem::take(&mut b.warnings);
    doc
}

/// Parse Markdown blocks with a shared builder (lists keep numbering apart,
/// images and footnotes accumulate in the builder).
pub fn parse_into(md: &str, b: &mut Builder) -> Vec<Block> {
    let md = md.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<String> = md.lines().map(expand_tabs).collect();
    let lines = extract_footnotes(lines, b);
    parse_blocks(&lines, b, 0)
}

fn expand_tabs(l: &str) -> String {
    if !l.contains('\t') {
        return l.to_string();
    }
    let mut out = String::new();
    let mut col = 0;
    let mut leading = true;
    for c in l.chars() {
        if c == '\t' && leading {
            let n = 4 - col % 4;
            out.push_str(&" ".repeat(n));
            col += n;
        } else {
            if c != ' ' {
                leading = false;
            }
            out.push(c);
            col += 1;
        }
    }
    out
}

fn extract_footnotes(lines: Vec<String>, b: &mut Builder) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut in_fence = false;
    while i < lines.len() {
        let l = &lines[i];
        if is_fence(l).is_some() {
            in_fence = !in_fence;
        }
        if !in_fence {
            if let Some(rest) = l.trim_start().strip_prefix("[^") {
                if let Some(close) = rest.find("]:") {
                    let id = rest[..close].to_string();
                    let mut text = rest[close + 2..].trim().to_string();
                    i += 1;
                    while i < lines.len() && (lines[i].starts_with("    ") || lines[i].starts_with('\t')) {
                        text.push(' ');
                        text.push_str(lines[i].trim());
                        i += 1;
                    }
                    b.notes.push((id, text));
                    continue;
                }
            }
        }
        out.push(l.clone());
        i += 1;
    }
    out
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn is_blank(l: &str) -> bool {
    l.trim().is_empty()
}

fn is_fence(l: &str) -> Option<(char, usize)> {
    let t = l.trim_start();
    if indent_of(l) > 3 {
        return None;
    }
    for ch in ['`', '~'] {
        let n = t.chars().take_while(|c| *c == ch).count();
        if n >= 3 {
            return Some((ch, n));
        }
    }
    None
}

fn atx(l: &str) -> Option<(u8, String)> {
    if indent_of(l) > 3 {
        return None;
    }
    let t = l.trim_start();
    let n = t.chars().take_while(|c| *c == '#').count();
    if n == 0 || n > 6 {
        return None;
    }
    let rest = &t[n..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let mut text = rest.trim().to_string();
    // Closing sequence of #s.
    let trimmed = text.trim_end_matches('#');
    if trimmed.is_empty() || trimmed.ends_with(' ') {
        text = trimmed.trim_end().to_string();
    }
    Some((n as u8, text))
}

fn is_hr(l: &str) -> bool {
    if indent_of(l) > 3 {
        return false;
    }
    let t: String = l.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'))
}

fn is_pagebreak(l: &str) -> bool {
    let t = l.trim().to_ascii_lowercase();
    matches!(t.as_str(), "<!-- pagebreak -->" | "<!--pagebreak-->" | "\\pagebreak" | "\\newpage" | "<!-- page break -->")
}

/// List marker: (indent, ordered, number, content column).
fn list_item(l: &str) -> Option<(usize, bool, u32, usize)> {
    let ind = indent_of(l);
    let t = &l[ind..];
    let mut chars = t.chars();
    let c = chars.next()?;
    if matches!(c, '-' | '+' | '*') {
        let rest = &t[1..];
        if rest.is_empty() || rest.starts_with(' ') {
            let sp = rest.len() - rest.trim_start().len();
            let sp = if sp > 4 || rest.trim().is_empty() { 1 } else { sp.max(1) };
            return Some((ind, false, 0, ind + 1 + sp));
        }
        return None;
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let after = &t[digits..];
    if after.starts_with('.') || after.starts_with(')') {
        let rest = &after[1..];
        if rest.is_empty() || rest.starts_with(' ') {
            let n: u32 = t[..digits].parse().ok()?;
            let sp = rest.len() - rest.trim_start().len();
            let sp = if sp > 4 || rest.trim().is_empty() { 1 } else { sp.max(1) };
            return Some((ind, true, n, ind + digits + 1 + sp));
        }
    }
    None
}

fn table_delim(l: &str) -> Option<Vec<Align>> {
    let t = l.trim();
    if !t.contains('-') || !(t.contains('|') || t.contains(':')) {
        return None;
    }
    let cells = split_row(t);
    let mut out = Vec::new();
    for c in cells {
        let c = c.trim();
        if c.is_empty() || !c.trim_matches(':').chars().all(|x| x == '-') || !c.contains('-') {
            return None;
        }
        out.push(match (c.starts_with(':'), c.ends_with(':')) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        });
    }
    Some(out)
}

fn split_row(l: &str) -> Vec<String> {
    let t = l.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = if t.ends_with('|') && !t.ends_with("\\|") { &t[..t.len() - 1] } else { t };
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cur.push('|');
                chars.next();
            }
            '`' => {
                in_code = !in_code;
                cur.push(c);
            }
            '|' if !in_code => cells.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    cells.push(cur);
    cells.into_iter().map(|c| c.trim().to_string()).collect()
}

fn para_of(style: &str, b: &mut Builder, text: &str) -> Para {
    let (pp, rp) = style_props(style);
    let mut p = Para::new(pp, rp.clone());
    if style != "Normal" {
        p.style = Some(style.to_string());
    }
    p.inlines = inlines(text, &rp, b);
    p
}

/// Parse lines into blocks. `level` is the list nesting depth.
fn parse_blocks(lines: &[String], b: &mut Builder, level: u8) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut i = 0;
    let mut para: Vec<String> = Vec::new();
    let flush = |para: &mut Vec<String>, out: &mut Vec<Block>, b: &mut Builder| {
        if para.is_empty() {
            return;
        }
        let text = para.join("\n");
        para.clear();
        let mut p = para_of("Normal", b, text.trim());
        if level > 0 {
            // Continuation paragraph inside a list item.
            let (left, _) = list_indent(level - 1);
            p.props.ind_left = left;
            p.props.space_after = 4.0;
        }
        out.push(Block::Para(p));
    };
    while i < lines.len() {
        let l = &lines[i];
        if is_blank(l) {
            flush(&mut para, &mut out, b);
            i += 1;
            continue;
        }
        if let Some((ch, n)) = is_fence(l) {
            flush(&mut para, &mut out, b);
            let ind = indent_of(l);
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() {
                if let Some((c2, n2)) = is_fence(&lines[i]) {
                    if c2 == ch && n2 >= n && lines[i].trim().chars().all(|c| c == ch) {
                        i += 1;
                        break;
                    }
                }
                let line = &lines[i];
                let strip = indent_of(line).min(ind);
                code.push(line[strip..].to_string());
                i += 1;
            }
            out.extend(code_block(&code));
            continue;
        }
        if para.is_empty() && indent_of(l) >= 4 && level == 0 {
            let mut code = Vec::new();
            while i < lines.len() && (indent_of(&lines[i]) >= 4 || is_blank(&lines[i])) {
                code.push(lines[i].get(4..).unwrap_or("").to_string());
                i += 1;
            }
            while code.last().is_some_and(|c| c.trim().is_empty()) {
                code.pop();
            }
            out.extend(code_block(&code));
            continue;
        }
        if let Some((n, text)) = atx(l) {
            flush(&mut para, &mut out, b);
            let mut p = para_of(&heading_style(n), b, &text);
            p.heading = Some(n);
            out.push(Block::Para(p));
            i += 1;
            continue;
        }
        if is_pagebreak(l) {
            flush(&mut para, &mut out, b);
            let (pp, rp) = style_props("Normal");
            let mut p = Para::new(pp, rp);
            p.inlines.push(Inline::Break(BreakKind::Page));
            out.push(Block::Para(p));
            i += 1;
            continue;
        }
        let t = l.trim();
        if t.starts_with("<!--") {
            flush(&mut para, &mut out, b);
            // Skip an HTML comment, possibly spanning lines.
            while i < lines.len() && !lines[i].contains("-->") {
                i += 1;
            }
            i += 1;
            continue;
        }
        // Setext heading underline.
        if !para.is_empty() && indent_of(l) <= 3 && !t.is_empty() && (t.chars().all(|c| c == '=') || (t.chars().all(|c| c == '-') && t.len() >= 2)) {
            let lvl = if t.starts_with('=') { 1 } else { 2 };
            let text = para.join(" ");
            para.clear();
            let mut p = para_of(&heading_style(lvl), b, text.trim());
            p.heading = Some(lvl);
            out.push(Block::Para(p));
            i += 1;
            continue;
        }
        if is_hr(l) {
            flush(&mut para, &mut out, b);
            let (mut pp, rp) = style_props("Normal");
            pp.border_bottom = true;
            pp.space_after = 12.0;
            out.push(Block::Para(Para::new(pp, rp)));
            i += 1;
            continue;
        }
        if t.starts_with('>') && indent_of(l) <= 3 {
            flush(&mut para, &mut out, b);
            let mut inner = Vec::new();
            while i < lines.len() && !is_blank(&lines[i]) {
                let s = lines[i].trim_start();
                let s = s.strip_prefix('>').map(|x| x.strip_prefix(' ').unwrap_or(x)).unwrap_or(s);
                inner.push(s.to_string());
                i += 1;
            }
            for blk in parse_blocks(&inner, b, 0) {
                match blk {
                    Block::Para(mut p) => {
                        if p.heading.is_none() && p.list.is_none() && !p.code_block {
                            let (pp, rp) = style_props("Quote");
                            p.props = pp;
                            p.style = Some("Quote".into());
                            for x in p.inlines.iter_mut() {
                                if let Inline::Text(r) = x {
                                    r.props.italic = !r.props.italic || rp.italic;
                                    r.props.color = r.props.color.or(rp.color);
                                }
                            }
                            p.mark = rp;
                        }
                        p.quote = true;
                        out.push(Block::Para(p));
                    }
                    other => out.push(other),
                }
            }
            continue;
        }
        if let Some((ind, ordered, _, _)) = list_item(l) {
            // A list may interrupt a paragraph only when it starts at 1 / is a bullet.
            let can_start = para.is_empty() || !ordered || list_item(l).is_some_and(|x| x.2 == 1);
            if can_start && ind <= 3 {
                flush(&mut para, &mut out, b);
                i = parse_list(lines, i, b, level, &mut out);
                continue;
            }
        }
        if i + 1 < lines.len() && l.contains('|') && para.is_empty() {
            if let Some(aligns) = table_delim(&lines[i + 1]) {
                let header = split_row(l);
                if header.len() == aligns.len() {
                    let mut rows = vec![header];
                    i += 2;
                    while i < lines.len() && !is_blank(&lines[i]) && lines[i].contains('|') {
                        rows.push(split_row(&lines[i]));
                        i += 1;
                    }
                    out.push(Block::Table(build_table(&rows, &aligns, b)));
                    continue;
                }
            }
        }
        para.push(l.trim_start().to_string());
        i += 1;
    }
    flush(&mut para, &mut out, b);
    out
}

fn code_block(code: &[String]) -> Vec<Block> {
    let (pp, rp) = style_props("Code");
    let mut out = Vec::new();
    let lines: Vec<&String> = if code.is_empty() { Vec::new() } else { code.iter().collect() };
    let n = lines.len().max(1);
    for k in 0..n {
        let mut p = Para::new(pp.clone(), rp.clone());
        p.style = Some("Code".into());
        p.code_block = true;
        if k == 0 {
            p.props.space_before = 4.0;
        }
        if k == n - 1 {
            p.props.space_after = 8.0;
        }
        if let Some(text) = lines.get(k) {
            if !text.is_empty() {
                let mut r = Run::new(text, rp.clone());
                r.props.font = Some(CODE_FONT.into());
                p.inlines.push(Inline::Text(r));
            }
        }
        out.push(Block::Para(p));
    }
    out
}

fn parse_list(lines: &[String], mut i: usize, b: &mut Builder, level: u8, out: &mut Vec<Block>) -> usize {
    let (base_ind, ordered, first_num, _) = list_item(&lines[i]).expect("list item");
    let num_id = b.next_num;
    b.next_num += 1;
    // Task items use their own numbering (a box in place of the bullet):
    // one for open items, one for done items.
    let mut task_num: [Option<u32>; 2] = [None, None];
    let start = out.len();
    let mut count = first_num;
    let mut loose = false;
    let mut item_index = 0;
    while i < lines.len() {
        let (ind, ord, num, content_col) = match list_item(&lines[i]) {
            Some(x) if x.0 >= base_ind && x.0 <= base_ind + 3 && x.1 == ordered => x,
            _ => break,
        };
        let _ = ind;
        if item_index == 0 {
            count = if ord { num } else { 0 };
        } else if ord {
            count += 1;
        }
        // Item lines: the first line after the marker, then lines indented to the content column.
        let mut item: Vec<String> = vec![lines[i].get(content_col..).unwrap_or("").to_string()];
        i += 1;
        while i < lines.len() {
            let l = &lines[i];
            if is_blank(l) {
                // Blank line: continue only if the next non-blank line is indented into the item.
                let mut j = i + 1;
                while j < lines.len() && is_blank(&lines[j]) {
                    j += 1;
                }
                if j < lines.len() && indent_of(&lines[j]) >= content_col {
                    loose = true;
                    item.push(String::new());
                    i += 1;
                    continue;
                }
                break;
            }
            if indent_of(l) >= content_col {
                item.push(l[content_col..].to_string());
                i += 1;
                continue;
            }
            // A new item of this list, or the end of it.
            if list_item(l).is_some() || is_hr(l) || atx(l).is_some() || is_fence(l).is_some() {
                break;
            }
            // Lazy continuation of the paragraph.
            item.push(l.trim_start().to_string());
            i += 1;
        }
        // First paragraph is the item text; the rest are nested blocks.
        let mut first_end = item.iter().position(|l| is_blank(l) || list_item(l).is_some() || is_fence(l).is_some()).unwrap_or(item.len());
        if first_end == 0 && !item.is_empty() && list_item(&item[0]).is_some() {
            first_end = 0;
        }
        let first_text = item[..first_end].join("\n");
        let (mut text, task) = (first_text.trim().to_string(), None::<bool>);
        let mut task = task;
        if let Some(rest) = text.strip_prefix("[ ] ") {
            task = Some(false);
            text = rest.to_string();
        } else if let Some(rest) = text.strip_prefix("[x] ").or_else(|| text.strip_prefix("[X] ")) {
            task = Some(true);
            text = rest.to_string();
        }
        let mut p = para_of("ListParagraph", b, &text);
        let item_num = match task {
            Some(done) if !ordered => *task_num[done as usize].get_or_insert_with(|| {
                b.next_num += 1;
                b.next_num - 1
            }),
            _ => num_id,
        };
        let (left, hang) = list_indent(level);
        p.props.ind_left = left;
        p.props.ind_first = -hang;
        if loose {
            p.props.space_after = 6.0;
        }
        let marker = if ordered {
            let n = if count == 0 { 1 } else { count };
            match level % 3 {
                0 => format!("{n}."),
                1 => format!("{}.", read::format_number(n, "lowerLetter")),
                _ => format!("{}.", read::roman(n)),
            }
        } else if let Some(done) = task {
            (if done { TASK_DONE } else { TASK_OPEN }).to_string()
        } else {
            ["•", "◦", "▪"][level as usize % 3].to_string()
        };
        p.list = Some(ListInfo { num_id: item_num, level, ordered, marker, number: if ordered { count.max(1) } else { 0 } });
        out.push(Block::Para(p));
        if first_end < item.len() {
            let rest: Vec<String> = item[first_end..].to_vec();
            out.extend(parse_blocks(&rest, b, level + 1));
        }
        item_index += 1;
    }
    // The paragraph after a list keeps its usual gap (like Word's List
    // Paragraph style, whose spacing applies only next to other styles).
    if level == 0 {
        if let Some(Block::Para(p)) = out[start..].iter_mut().rev().find(|b| matches!(b, Block::Para(_))) {
            p.props.space_after = p.props.space_after.max(8.0);
        }
    }
    i
}

/// Markers of task list items (open and done).
pub const TASK_OPEN: &str = "\u{2610}";
pub const TASK_DONE: &str = "\u{2612}";

fn build_table(rows: &[Vec<String>], aligns: &[Align], b: &mut Builder) -> Table {
    let ncols = aligns.len();
    let width = b.content_width();
    // Column widths proportional to content length, within limits.
    let mut lens = vec![3usize; ncols];
    for r in rows {
        for (c, t) in r.iter().enumerate().take(ncols) {
            lens[c] = lens[c].max(t.chars().count().min(60));
        }
    }
    let total: usize = lens.iter().sum();
    let mut grid: Vec<f32> = lens.iter().map(|l| width * *l as f32 / total as f32).collect();
    let min = (width / ncols as f32).min(54.0);
    let deficit: f32 = grid.iter().map(|g| (min - g).max(0.0)).sum();
    if deficit > 0.0 {
        let spare: f32 = grid.iter().map(|g| (g - min).max(0.0)).sum();
        for g in grid.iter_mut() {
            if *g < min {
                *g = min;
            } else if spare > 0.0 {
                *g -= deficit * (*g - min) / spare;
            }
        }
    }
    let mut t = Table { grid, borders: true, border_color: super::GRID_COLOR, ..Default::default() };
    for (ri, r) in rows.iter().enumerate() {
        let mut row = Row { header: ri == 0, ..Default::default() };
        for c in 0..ncols {
            let text = r.get(c).cloned().unwrap_or_default();
            let text = text.replace("<br>", "\n").replace("<br/>", "\n");
            let mut p = para_of("TableText", b, &text);
            p.props.align = aligns[c];
            if ri == 0 {
                for x in p.inlines.iter_mut() {
                    if let Inline::Text(run) = x {
                        run.props.bold = true;
                    }
                }
                p.mark.bold = true;
            }
            let cell = Cell { blocks: vec![Block::Para(p)], span: 1, vmerge: VMerge::None, shading: if ri == 0 { Some(0xE8ECF1) } else { None } };
            row.cells.push(cell);
        }
        t.rows.push(row);
    }
    t
}

// ------------------------------------------------------------------ inlines

#[derive(Clone, Copy, Default, PartialEq)]
struct Fmt {
    bold: u8,
    italic: u8,
    strike: u8,
}

enum Node {
    Text(String, Fmt),
    Delim { ch: char, count: usize, open: bool, close: bool },
    Ready(Vec<Inline>, Fmt),
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_whitespace() && c != '\0')
}

/// Parse inline Markdown into runs based on `base` formatting.
pub fn inlines(text: &str, base: &RunProps, b: &mut Builder) -> Vec<Inline> {
    let chars: Vec<char> = text.chars().collect();
    let mut nodes: Vec<Node> = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    let mut sup = 0i32;
    let mut sub = 0i32;
    let mut underline = 0i32;
    let cur_props = |sup: i32, sub: i32, u: i32| -> RunProps {
        let mut p = base.clone();
        if sup > 0 {
            p.valign = VAlign::Super;
        } else if sub > 0 {
            p.valign = VAlign::Sub;
        }
        if u > 0 {
            p.underline = true;
        }
        p
    };
    macro_rules! flush {
        () => {
            if !buf.is_empty() {
                nodes.push(Node::Text(std::mem::take(&mut buf), Fmt::default()));
            }
        };
    }
    let starts = |i: usize, s: &str| -> bool {
        let sc: Vec<char> = s.chars().collect();
        chars.len() >= i + sc.len() && chars[i..i + sc.len()] == sc[..]
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if i + 1 < chars.len() && chars[i + 1] == '\n' => {
                flush!();
                nodes.push(Node::Ready(vec![Inline::Break(BreakKind::Line)], Fmt::default()));
                i += 2;
            }
            '\\' if i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() => {
                buf.push(chars[i + 1]);
                i += 2;
            }
            '\n' => {
                // Hard break after two trailing spaces, otherwise a soft break (space).
                if buf.ends_with("  ") {
                    let t = buf.trim_end().to_string();
                    buf = t;
                    flush!();
                    nodes.push(Node::Ready(vec![Inline::Break(BreakKind::Line)], Fmt::default()));
                } else {
                    let t = buf.trim_end().to_string();
                    buf = t;
                    buf.push(' ');
                }
                i += 1;
                while i < chars.len() && chars[i] == ' ' {
                    i += 1;
                }
            }
            '`' => {
                let n = chars[i..].iter().take_while(|c| **c == '`').count();
                // Find a closing run of exactly n backticks.
                let mut j = i + n;
                let mut found = None;
                while j < chars.len() {
                    if chars[j] == '`' {
                        let m = chars[j..].iter().take_while(|c| **c == '`').count();
                        if m == n {
                            found = Some(j);
                            break;
                        }
                        j += m;
                    } else {
                        j += 1;
                    }
                }
                match found {
                    Some(j) => {
                        flush!();
                        let mut code: String = chars[i + n..j].iter().collect::<String>().replace('\n', " ");
                        if code.len() >= 2 && code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty() {
                            code = code[1..code.len() - 1].to_string();
                        }
                        let mut p = cur_props(sup, sub, underline);
                        p.font = Some(CODE_FONT.into());
                        p.size = (base.size - 1.0).max(6.0);
                        let mut r = Run::new(&code, p);
                        r.code = true;
                        nodes.push(Node::Ready(vec![Inline::Text(r)], Fmt::default()));
                        i = j + n;
                    }
                    None => {
                        buf.extend(std::iter::repeat('`').take(n));
                        i += n;
                    }
                }
            }
            '*' | '_' | '~' => {
                let n = chars[i..].iter().take_while(|x| **x == c).count();
                if c == '~' && n != 2 {
                    buf.extend(std::iter::repeat('~').take(n));
                    i += n;
                    continue;
                }
                let prev = if i == 0 { ' ' } else { chars[i - 1] };
                let next = chars.get(i + n).copied().unwrap_or(' ');
                let left = !next.is_whitespace() && (!is_punct(next) || prev.is_whitespace() || is_punct(prev));
                let right = !prev.is_whitespace() && (!is_punct(prev) || next.is_whitespace() || is_punct(next));
                let (open, close) = if c == '_' { (left && (!right || is_punct(prev)), right && (!left || is_punct(next))) } else { (left, right) };
                flush!();
                nodes.push(Node::Delim { ch: c, count: n, open, close });
                i += n;
            }
            '!' if starts(i, "![") => {
                if let Some((alt, url, end)) = link_at(&chars, i + 1) {
                    flush!();
                    let mut j = end;
                    let mut width = None;
                    // Optional attributes: {width=50%} / {width=300px} / {width=3in}
                    if j < chars.len() && chars[j] == '{' {
                        if let Some(k) = chars[j..].iter().position(|c| *c == '}') {
                            let attrs: String = chars[j + 1..j + k].iter().collect();
                            width = parse_width(&attrs, b.content_width());
                            j += k + 1;
                        }
                    }
                    match b.image(&url, &alt, width) {
                        Some(img) => nodes.push(Node::Ready(vec![Inline::Image(img)], Fmt::default())),
                        None => buf.push_str(&format!("[image: {alt}]")),
                    }
                    i = j;
                } else {
                    buf.push('!');
                    i += 1;
                }
            }
            '[' => {
                if starts(i, "[^") {
                    if let Some(k) = chars[i..].iter().position(|c| *c == ']') {
                        let id: String = chars[i + 2..i + k].iter().collect();
                        if !id.is_empty() && !id.contains(' ') {
                            flush!();
                            nodes.push(Node::Ready(vec![Inline::FootnoteRef(id)], Fmt::default()));
                            i += k + 1;
                            continue;
                        }
                    }
                }
                if let Some((label, url, end)) = link_at(&chars, i) {
                    flush!();
                    let mut lp = cur_props(sup, sub, underline);
                    lp.color = Some(0x0563C1);
                    lp.underline = true;
                    let mut inner = inlines(&label, &lp, b);
                    for x in inner.iter_mut() {
                        if let Inline::Text(r) = x {
                            r.link = Some(url.clone());
                        }
                    }
                    nodes.push(Node::Ready(inner, Fmt::default()));
                    i = end;
                } else {
                    buf.push('[');
                    i += 1;
                }
            }
            '<' => {
                let rest: String = chars[i..chars.len().min(i + 8)].iter().collect::<String>().to_ascii_lowercase();
                let tag_len = |t: &str| t.chars().count();
                let mut handled = true;
                if rest.starts_with("<br>") || rest.starts_with("<br/>") || rest.starts_with("<br />") {
                    flush!();
                    nodes.push(Node::Ready(vec![Inline::Break(BreakKind::Line)], Fmt::default()));
                    i += chars[i..].iter().position(|c| *c == '>').unwrap_or(0) + 1;
                } else if rest.starts_with("<sup>") {
                    flush!();
                    sup += 1;
                    i += tag_len("<sup>");
                } else if rest.starts_with("</sup>") {
                    flush_props(&mut buf, &mut nodes, &cur_props(sup, sub, underline));
                    sup -= 1;
                    i += tag_len("</sup>");
                } else if rest.starts_with("<sub>") {
                    flush!();
                    sub += 1;
                    i += tag_len("<sub>");
                } else if rest.starts_with("</sub>") {
                    flush_props(&mut buf, &mut nodes, &cur_props(sup, sub, underline));
                    sub -= 1;
                    i += tag_len("</sub>");
                } else if rest.starts_with("<u>") {
                    flush!();
                    underline += 1;
                    i += tag_len("<u>");
                } else if rest.starts_with("</u>") {
                    flush_props(&mut buf, &mut nodes, &cur_props(sup, sub, underline));
                    underline -= 1;
                    i += tag_len("</u>");
                } else if let Some(k) = chars[i..].iter().position(|c| *c == '>') {
                    let inner: String = chars[i + 1..i + k].iter().collect();
                    if (inner.starts_with("http://") || inner.starts_with("https://") || inner.starts_with("mailto:")) && !inner.contains(' ') {
                        flush!();
                        let mut lp = cur_props(sup, sub, underline);
                        lp.color = Some(0x0563C1);
                        lp.underline = true;
                        let mut r = Run::new(inner.trim_start_matches("mailto:"), lp);
                        r.link = Some(inner.clone());
                        nodes.push(Node::Ready(vec![Inline::Text(r)], Fmt::default()));
                        i += k + 1;
                    } else {
                        handled = false;
                    }
                } else {
                    handled = false;
                }
                if !handled {
                    buf.push('<');
                    i += 1;
                }
            }
            'h' if (starts(i, "https://") || starts(i, "http://")) && (i == 0 || chars[i - 1].is_whitespace() || chars[i - 1] == '(') => {
                let mut j = i;
                while j < chars.len() && !chars[j].is_whitespace() && chars[j] != '<' {
                    j += 1;
                }
                while j > i && matches!(chars[j - 1], '.' | ',' | ';' | ':' | '!' | '?' | ')' | '\'' | '"') {
                    j -= 1;
                }
                let url: String = chars[i..j].iter().collect();
                flush!();
                let mut lp = cur_props(sup, sub, underline);
                lp.color = Some(0x0563C1);
                lp.underline = true;
                let mut r = Run::new(&url, lp);
                r.link = Some(url.clone());
                nodes.push(Node::Ready(vec![Inline::Text(r)], Fmt::default()));
                i = j;
            }
            '{' if b.fields && (starts(i, "{PAGE}") || starts(i, "{NUMPAGES}")) => {
                flush!();
                let k = if starts(i, "{PAGE}") { FieldKind::Page } else { FieldKind::NumPages };
                nodes.push(Node::Ready(vec![Inline::Field(k, cur_props(sup, sub, underline))], Fmt::default()));
                i += if k == FieldKind::Page { 6 } else { 10 };
            }
            _ => {
                buf.push(c);
                i += 1;
            }
        }
        // Text accumulated under <sup>/<sub>/<u> needs those props: keep them as ready runs.
        if (sup > 0 || sub > 0 || underline > 0) && !buf.is_empty() && !matches!(chars.get(i), Some('*' | '_' | '`' | '[' | '<' | '!' | '\\' | '\n' | '~')) {
            continue;
        }
        if sup > 0 || sub > 0 || underline > 0 {
            flush_props(&mut buf, &mut nodes, &cur_props(sup, sub, underline));
        }
    }
    if !buf.is_empty() {
        nodes.push(Node::Text(std::mem::take(&mut buf), Fmt::default()));
    }
    process_emphasis(&mut nodes);
    // Convert to runs.
    let mut out: Vec<Inline> = Vec::new();
    let push_run = |out: &mut Vec<Inline>, r: Run| {
        if let Some(Inline::Text(last)) = out.last_mut() {
            if last.props == r.props && last.link == r.link && last.code == r.code && last.change == r.change {
                last.text.push_str(&r.text);
                return;
            }
        }
        out.push(Inline::Text(r));
    };
    let apply = |p: &mut RunProps, f: Fmt| {
        if f.bold > 0 {
            p.bold = true;
        }
        if f.italic > 0 {
            p.italic = !p.italic || f.italic > 0;
        }
        if f.strike > 0 {
            p.strike = true;
        }
    };
    for n in nodes {
        match n {
            Node::Text(t, f) => {
                if t.is_empty() {
                    continue;
                }
                let mut p = base.clone();
                apply(&mut p, f);
                push_run(&mut out, Run::new(&t, p));
            }
            Node::Delim { ch, count, .. } => {
                if count > 0 {
                    push_run(&mut out, Run::new(&ch.to_string().repeat(count), base.clone()));
                }
            }
            Node::Ready(items, f) => {
                for mut x in items {
                    match &mut x {
                        Inline::Text(r) => {
                            apply(&mut r.props, f);
                            push_run(&mut out, r.clone());
                        }
                        _ => out.push(x),
                    }
                }
            }
        }
    }
    // Trim a trailing soft space.
    if let Some(Inline::Text(r)) = out.last_mut() {
        let t = r.text.trim_end().to_string();
        r.text = t;
        if r.text.is_empty() {
            out.pop();
        }
    }
    out
}

fn flush_props(buf: &mut String, nodes: &mut Vec<Node>, props: &RunProps) {
    if !buf.is_empty() {
        let r = Run::new(&std::mem::take(buf), props.clone());
        nodes.push(Node::Ready(vec![Inline::Text(r)], Fmt::default()));
    }
}

fn parse_width(attrs: &str, full: f32) -> Option<f32> {
    for a in attrs.split_whitespace() {
        if let Some(v) = a.strip_prefix("width=") {
            let v = v.trim_matches('"');
            if let Some(p) = v.strip_suffix('%') {
                return p.parse::<f32>().ok().map(|x| full * x / 100.0);
            }
            if let Some(p) = v.strip_suffix("px") {
                return p.parse::<f32>().ok().map(|x| x * 0.75);
            }
            if let Some(p) = v.strip_suffix("in") {
                return p.parse::<f32>().ok().map(|x| x * 72.0);
            }
            if let Some(p) = v.strip_suffix("cm") {
                return p.parse::<f32>().ok().map(|x| x * 72.0 / 2.54);
            }
            if let Some(p) = v.strip_suffix("pt") {
                return p.parse::<f32>().ok();
            }
            return v.parse::<f32>().ok().map(|x| x * 0.75);
        }
    }
    None
}

/// `[label](url "title")` starting at `chars[i] == '['`: (label, url, index after).
fn link_at(chars: &[char], i: usize) -> Option<(String, String, usize)> {
    if chars.get(i) != Some(&'[') {
        return None;
    }
    let mut depth = 0;
    let mut j = i;
    let mut close = None;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 1,
            '`' => {
                // Skip code spans inside the label.
                if let Some(k) = chars[j + 1..].iter().position(|c| *c == '`') {
                    j += k + 1;
                }
            }
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(j);
                    break;
                }
            }
            _ => {}
        }
        j += 1;
    }
    let close = close?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut k = close + 2;
    let mut paren = 1;
    let start = k;
    while k < chars.len() {
        match chars[k] {
            '\\' => k += 1,
            '(' => paren += 1,
            ')' => {
                paren -= 1;
                if paren == 0 {
                    break;
                }
            }
            _ => {}
        }
        k += 1;
    }
    if k >= chars.len() {
        return None;
    }
    let inside: String = chars[start..k].iter().collect();
    let inside = inside.trim();
    let url = if let Some(rest) = inside.strip_prefix('<') {
        rest.split('>').next().unwrap_or("").to_string()
    } else {
        // Drop an optional "title".
        match inside.find(" \"").or_else(|| inside.find(" '")) {
            Some(p) => inside[..p].to_string(),
            None => inside.to_string(),
        }
    };
    let label: String = chars[i + 1..close].iter().collect();
    Some((label, url, k + 1))
}

fn process_emphasis(nodes: &mut [Node]) {
    let mut c = 0;
    while c < nodes.len() {
        let (cch, ccount, cclose) = match &nodes[c] {
            Node::Delim { ch, count, close, .. } => (*ch, *count, *close),
            _ => {
                c += 1;
                continue;
            }
        };
        if !cclose || ccount == 0 {
            c += 1;
            continue;
        }
        // Find the nearest opener.
        let mut o = c;
        let mut found = None;
        while o > 0 {
            o -= 1;
            if let Node::Delim { ch, count, open, .. } = &nodes[o] {
                if *ch == cch && *open && *count > 0 && (cch != '~' || *count >= 2) {
                    found = Some(o);
                    break;
                }
            }
        }
        let o = match found {
            Some(o) => o,
            None => {
                c += 1;
                continue;
            }
        };
        let ocount = if let Node::Delim { count, .. } = &nodes[o] { *count } else { 0 };
        let used = if cch == '~' || (ocount >= 2 && ccount >= 2) { 2 } else { 1 };
        for n in nodes.iter_mut().take(c).skip(o + 1) {
            let f = match n {
                Node::Text(_, f) | Node::Ready(_, f) => f,
                Node::Delim { .. } => continue,
            };
            match (cch, used) {
                ('~', _) => f.strike += 1,
                (_, 2) => f.bold += 1,
                _ => f.italic += 1,
            }
        }
        // Delimiters between opener and closer can no longer match.
        for n in nodes.iter_mut().take(c).skip(o + 1) {
            if let Node::Delim { open, close, .. } = n {
                *open = false;
                *close = false;
            }
        }
        if let Node::Delim { count, .. } = &mut nodes[o] {
            *count -= used;
        }
        if let Node::Delim { count, .. } = &mut nodes[c] {
            *count -= used;
            if *count == 0 {
                c += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(md: &str) -> Doc {
        let input = MdInput { load_image: &|_| None, page: Page::a4() };
        parse(md, &input)
    }

    fn runs(p: &Block) -> Vec<(String, bool, bool)> {
        match p {
            Block::Para(p) => {
                p.inlines.iter().filter_map(|i| if let Inline::Text(r) = i { Some((r.text.clone(), r.props.bold, r.props.italic)) } else { None }).collect()
            }
            _ => vec![],
        }
    }

    #[test]
    fn emphasis() {
        let d = doc("a **b** *c* ***d*** __e__ snake_case_word");
        let r = runs(&d.body[0]);
        assert_eq!(
            r,
            vec![
                ("a ".into(), false, false),
                ("b".into(), true, false),
                (" ".into(), false, false),
                ("c".into(), false, true),
                (" ".into(), false, false),
                ("d".into(), true, true),
                (" ".into(), false, false),
                ("e".into(), true, false),
                (" snake_case_word".into(), false, false)
            ]
        );
    }

    #[test]
    fn blocks() {
        let d = doc("# Title\n\nPara one\ncontinues.\n\n- a\n- b\n  - nested\n\n1. one\n2. two\n\n| x | y |\n|---|--:|\n| 1 | 2 |\n\n```\ncode\n```\n> quote");
        let kinds: Vec<String> = d
            .body
            .iter()
            .map(|b| match b {
                Block::Para(p) if p.heading.is_some() => format!("h{}", p.heading.unwrap()),
                Block::Para(p) if p.list.is_some() => format!("li{}{}", p.list.as_ref().unwrap().level, p.list.as_ref().unwrap().marker),
                Block::Para(p) if p.code_block => "code".into(),
                Block::Para(p) if p.quote => "quote".into(),
                Block::Para(p) => format!("p:{}", p.text()),
                Block::Table(t) => format!("table{}x{}", t.rows.len(), t.grid.len()),
            })
            .collect();
        assert_eq!(kinds, vec!["h1", "p:Para one continues.", "li0•", "li0•", "li1◦", "li01.", "li02.", "table2x2", "code", "quote"]);
    }

    #[test]
    fn links_and_code() {
        let d = doc("See [the *docs*](https://x.org/a_b) and `a*b*c`, <https://y.org>.");
        let Block::Para(p) = &d.body[0] else { panic!() };
        let texts: Vec<(String, Option<String>, bool)> =
            p.inlines.iter().filter_map(|i| if let Inline::Text(r) = i { Some((r.text.clone(), r.link.clone(), r.code)) } else { None }).collect();
        assert_eq!(texts[1], ("the ".into(), Some("https://x.org/a_b".into()), false));
        assert_eq!(texts[2], ("docs".into(), Some("https://x.org/a_b".into()), false));
        assert!(texts.iter().any(|t| t.0 == "a*b*c" && t.2));
        assert!(texts.iter().any(|t| t.0 == "https://y.org" && t.1.is_some()));
    }

    #[test]
    fn footnotes() {
        let d = doc("Text[^1].\n\n[^1]: The note.");
        assert_eq!(d.footnotes.len(), 1);
        let Block::Para(p) = &d.body[0] else { panic!() };
        assert!(p.inlines.iter().any(|i| matches!(i, Inline::FootnoteRef(id) if id == "1")));
    }
}
