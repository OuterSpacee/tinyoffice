//! Document model to Markdown and plain text.
//!
//! Markdown follows CommonMark/GFM. Tracked changes and comments use
//! CriticMarkup (`{++inserted++}`, `{--deleted--}`, `{==anchor==}{>>note<<}`)
//! so they stay visible; footnotes use `[^id]`.

use super::*;

#[derive(Clone, Debug)]
pub struct MdOptions {
    /// Folder prefix for image links (`media` gives `![alt](media/image1.png)`).
    pub image_dir: String,
    /// Show tracked changes and comments (otherwise the accepted text is shown).
    pub review_marks: bool,
}

impl Default for MdOptions {
    fn default() -> Self {
        MdOptions { image_dir: "media".into(), review_marks: true }
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '|' | '~') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn image_name(part: &str) -> &str {
    part.rsplit('/').next().unwrap_or(part)
}

/// Wrap `text` in `mark`, keeping surrounding whitespace outside the markers.
fn wrap(text: &str, open: &str, close: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return text.to_string();
    }
    let lead = &text[..text.len() - text.trim_start().len()];
    let trail = &text[text.trim_end().len()..];
    format!("{lead}{open}{trimmed}{close}{trail}")
}

struct Writer<'a> {
    doc: &'a Doc,
    opts: &'a MdOptions,
    notes: Vec<(String, String)>,
    /// Emphasis implied by the context (headings are bold, quotes italic,
    /// header rows bold) is not repeated as Markdown markup.
    no_bold: bool,
    no_italic: bool,
}

impl<'a> Writer<'a> {
    fn comment_text(&self, id: &str) -> String {
        match self.doc.comments.iter().find(|c| c.id == id) {
            Some(c) => {
                let body: Vec<String> = c.blocks.iter().filter_map(|b| if let Block::Para(p) = b { Some(p.text()) } else { None }).collect();
                let body = body.join(" ").trim().to_string();
                if c.author.is_empty() {
                    body
                } else {
                    format!("{}: {}", c.author, body)
                }
            }
            None => String::new(),
        }
    }

    fn inlines(&mut self, p: &Para, in_table: bool) -> String {
        let mut out = String::new();
        let mut i = 0;
        let items = &p.inlines;
        while i < items.len() {
            match &items[i] {
                Inline::Text(r) => {
                    // Group consecutive runs sharing a link.
                    if let Some(link) = &r.link {
                        let mut label = String::new();
                        let mut j = i;
                        while j < items.len() {
                            match &items[j] {
                                Inline::Text(x) if x.link.as_ref() == Some(link) => {
                                    label.push_str(&self.run(x, p.code_block));
                                    j += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push_str(&format!("[{}]({})", label.trim(), link.replace(' ', "%20").replace(')', "%29")));
                        i = j;
                        continue;
                    }
                    out.push_str(&self.run(r, p.code_block));
                }
                Inline::Tab(_) => out.push('\t'),
                Inline::Break(BreakKind::Page) => {
                    if !in_table {
                        out.push_str("\n\n<!-- pagebreak -->\n\n");
                    }
                }
                Inline::Break(_) => out.push_str(if in_table {
                    "<br>"
                } else if p.code_block {
                    "\n"
                } else {
                    "\\\n"
                }),
                Inline::Image(im) => {
                    let path = if self.opts.image_dir.is_empty() {
                        image_name(&im.part).to_string()
                    } else {
                        format!("{}/{}", self.opts.image_dir.trim_end_matches('/'), image_name(&im.part))
                    };
                    out.push_str(&format!("![{}]({})", escape(&im.alt), path));
                }
                Inline::FootnoteRef(id) => out.push_str(&format!("[^{id}]")),
                Inline::EndnoteRef(id) => out.push_str(&format!("[^e{id}]")),
                Inline::CommentStart(_) => {
                    if self.opts.review_marks {
                        out.push_str("{==");
                    }
                }
                Inline::CommentEnd(id) => {
                    if self.opts.review_marks {
                        out.push_str(&format!("==}}{{>>{}<<}}", self.comment_text(id)));
                    }
                }
                Inline::Field(FieldKind::Page, _) => out.push_str("{PAGE}"),
                Inline::Field(FieldKind::NumPages, _) => out.push_str("{NUMPAGES}"),
            }
            i += 1;
        }
        out
    }

    fn run(&self, r: &Run, code_block: bool) -> String {
        if r.props.hidden {
            return String::new();
        }
        if let Some(c) = &r.change {
            if !self.opts.review_marks {
                return if c.kind == ChangeKind::Delete { String::new() } else { escape(&r.text) };
            }
        }
        if code_block {
            return r.text.clone();
        }
        let mut t = if r.code {
            let ticks = if r.text.contains('`') { "``" } else { "`" };
            format!("{ticks}{}{ticks}", r.text)
        } else {
            escape(&r.text)
        };
        if !r.code {
            let bold = r.props.bold && !self.no_bold;
            let italic = r.props.italic && !self.no_italic;
            if bold && italic {
                t = wrap(&t, "***", "***");
            } else if bold {
                t = wrap(&t, "**", "**");
            } else if italic {
                t = wrap(&t, "*", "*");
            }
            if r.props.strike {
                t = wrap(&t, "~~", "~~");
            }
            match r.props.valign {
                VAlign::Super => t = format!("<sup>{t}</sup>"),
                VAlign::Sub => t = format!("<sub>{t}</sub>"),
                VAlign::Baseline => {}
            }
        }
        if let Some(c) = &r.change {
            t = match c.kind {
                ChangeKind::Insert => format!("{{++{t}++}}"),
                ChangeKind::Delete => format!("{{--{t}--}}"),
            };
        }
        t
    }

    fn blocks(&mut self, blocks: &[Block], out: &mut String) {
        let mut prev_list = false;
        for (bi, b) in blocks.iter().enumerate() {
            match b {
                Block::Para(p) => {
                    let all = |f: &dyn Fn(&RunProps) -> bool| {
                        let mut any = false;
                        for i in &p.inlines {
                            if let Inline::Text(r) = i {
                                if !r.text.trim().is_empty() {
                                    any = true;
                                    if !f(&r.props) {
                                        return false;
                                    }
                                }
                            }
                        }
                        any
                    };
                    self.no_bold = p.heading.is_some() && all(&|r| r.bold);
                    self.no_italic = p.quote && all(&|r| r.italic);
                    let text = self.inlines(p, false);
                    self.no_bold = false;
                    self.no_italic = false;
                    let is_list = p.list.is_some();
                    if bi > 0 && !(is_list && prev_list) {
                        out.push('\n');
                    }
                    prev_list = is_list;
                    if p.code_block {
                        // Merge consecutive code paragraphs into one fence.
                        let prev_code = bi > 0 && matches!(&blocks[bi - 1], Block::Para(q) if q.code_block);
                        let next_code = matches!(blocks.get(bi + 1), Some(Block::Para(q)) if q.code_block);
                        if prev_code {
                            out.pop();
                        } else {
                            out.push_str("```\n");
                        }
                        out.push_str(&text);
                        out.push('\n');
                        if !next_code {
                            out.push_str("```\n");
                        }
                        continue;
                    }
                    if let Some(h) = p.heading {
                        let n = h.clamp(1, 6) as usize;
                        out.push_str(&"#".repeat(n));
                        out.push(' ');
                        out.push_str(text.trim());
                        out.push('\n');
                        continue;
                    }
                    if let Some(l) = &p.list {
                        out.push_str(&"   ".repeat(l.level as usize));
                        if l.ordered {
                            out.push_str(&format!("{}. ", l.number));
                        } else if l.marker == super::md_parse::TASK_OPEN {
                            out.push_str("- [ ] ");
                        } else if l.marker == super::md_parse::TASK_DONE {
                            out.push_str("- [x] ");
                        } else {
                            out.push_str("- ");
                        }
                        out.push_str(text.trim());
                        out.push('\n');
                        continue;
                    }
                    if text.trim().is_empty() {
                        // Empty paragraphs carry no Markdown meaning.
                        if out.ends_with("\n\n") || out.is_empty() {
                            continue;
                        }
                        continue;
                    }
                    if p.quote {
                        for line in text.trim().lines() {
                            out.push_str("> ");
                            out.push_str(line);
                            out.push('\n');
                        }
                        continue;
                    }
                    let mut t = text.trim().to_string();
                    // A paragraph that would read as other Markdown syntax is escaped.
                    if t.starts_with('#') || t.starts_with("- ") || t.starts_with("+ ") || t.starts_with("---") || starts_with_ordered(&t) {
                        t.insert(0, '\\');
                    }
                    out.push_str(&t);
                    out.push('\n');
                }
                Block::Table(t) => {
                    prev_list = false;
                    if bi > 0 {
                        out.push('\n');
                    }
                    self.table(t, out);
                }
            }
        }
    }

    fn cell_text(&mut self, c: &Cell) -> String {
        let mut parts = Vec::new();
        for b in &c.blocks {
            match b {
                Block::Para(p) => {
                    let mut t = self.inlines(p, true).trim().to_string();
                    if let Some(l) = &p.list {
                        t = format!("{} {}", if l.ordered { format!("{}.", l.number) } else { "•".into() }, t);
                    }
                    if !t.is_empty() {
                        parts.push(t);
                    }
                }
                Block::Table(inner) => {
                    for r in &inner.rows {
                        let cells: Vec<String> = r.cells.iter().map(|c| self.cell_text(c)).collect();
                        parts.push(cells.join(" / "));
                    }
                }
            }
        }
        parts.join("<br>").replace('|', "\\|").replace('\n', " ")
    }

    fn table(&mut self, t: &Table, out: &mut String) {
        let ncols = t.rows.iter().map(|r| r.cells.iter().map(|c| c.span.max(1) as usize).sum::<usize>()).max().unwrap_or(0);
        if ncols == 0 {
            return;
        }
        let mut grid: Vec<Vec<String>> = Vec::new();
        // Column alignment from the body cells' paragraphs.
        let mut aligns: Vec<Option<Align>> = vec![None; ncols];
        let mut mixed = vec![false; ncols];
        for r in t.rows.iter().skip(1) {
            let mut col = 0;
            for c in &r.cells {
                if let Some(Block::Para(p)) = c.blocks.first() {
                    if col < ncols && !p.text().trim().is_empty() {
                        match aligns[col] {
                            None => aligns[col] = Some(p.props.align),
                            Some(a) if a != p.props.align => mixed[col] = true,
                            _ => {}
                        }
                    }
                }
                col += c.span.max(1) as usize;
            }
        }
        // A header row that is entirely bold is bold by being a header.
        let header_bold = t.rows.first().is_some_and(|r| {
            let mut any = false;
            let ok = r.cells.iter().all(|c| {
                c.blocks.iter().all(|b| match b {
                    Block::Para(p) => p.inlines.iter().all(|i| match i {
                        Inline::Text(x) if !x.text.trim().is_empty() => {
                            any = true;
                            x.props.bold
                        }
                        _ => true,
                    }),
                    _ => true,
                })
            });
            ok && any
        });
        for (ri, r) in t.rows.iter().enumerate() {
            let mut row = Vec::new();
            self.no_bold = ri == 0 && header_bold;
            for c in &r.cells {
                let text = if c.vmerge == VMerge::Continue { String::new() } else { self.cell_text(c) };
                row.push(text);
                for _ in 1..c.span.max(1) {
                    row.push(String::new());
                }
            }
            while row.len() < ncols {
                row.push(String::new());
            }
            grid.push(row);
        }
        self.no_bold = false;
        for (i, row) in grid.iter().enumerate() {
            out.push('|');
            for c in row {
                out.push(' ');
                out.push_str(c);
                out.push_str(" |");
            }
            out.push('\n');
            if i == 0 {
                out.push('|');
                for c in 0..ncols {
                    out.push_str(match (aligns[c], mixed[c]) {
                        (Some(Align::Right), false) => " --: |",
                        (Some(Align::Center), false) => " :-: |",
                        _ => " --- |",
                    });
                }
                out.push('\n');
            }
        }
    }
}

fn starts_with_ordered(t: &str) -> bool {
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && (t[digits..].starts_with(". ") || t[digits..].starts_with(") "))
}

/// Convert a document to Markdown.
pub fn to_markdown(doc: &Doc, opts: &MdOptions) -> String {
    let mut w = Writer { doc, opts, notes: Vec::new(), no_bold: false, no_italic: false };
    let mut out = String::new();
    // Word's Title style goes to the front matter (`title:`), as pandoc
    // does, so it does not collide with Heading 1 (`#`). Reading the
    // Markdown back makes it a Title paragraph again.
    let title_at = doc
        .body
        .iter()
        .take_while(|b| !matches!(b, Block::Para(p) if p.heading.is_some_and(|h| h > 0)))
        .position(|b| matches!(b, Block::Para(p) if p.heading == Some(0) && !p.text().trim().is_empty()));
    let mut body: Vec<Block> = doc.body.clone();
    if let Some(i) = title_at {
        if let Block::Para(p) = body.remove(i) {
            let t = p.text().split_whitespace().collect::<Vec<_>>().join(" ");
            let needs_quotes = t.contains(": ") || t.contains(" #") || t.starts_with(|c: char| "\"'#&*!|>%@`[{-?:".contains(c));
            if needs_quotes {
                out.push_str(&format!("---\ntitle: \"{}\"\n---\n\n", t.replace('\\', "\\\\").replace('"', "\\\"")));
            } else {
                out.push_str(&format!("---\ntitle: {t}\n---\n\n"));
            }
        }
    }
    w.blocks(&body, &mut out);
    let mut notes = Vec::new();
    for n in &doc.footnotes {
        let mut s = String::new();
        w.blocks(&n.blocks, &mut s);
        notes.push((n.id.clone(), s.trim().replace('\n', " ")));
    }
    for n in &doc.endnotes {
        let mut s = String::new();
        w.blocks(&n.blocks, &mut s);
        notes.push((format!("e{}", n.id), s.trim().replace('\n', " ")));
    }
    w.notes = notes;
    if !w.notes.is_empty() {
        out.push('\n');
        for (id, text) in &w.notes {
            out.push_str(&format!("[^{id}]: {text}\n"));
        }
    }
    // Collapse runs of blank lines.
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    out.trim_start().to_string()
}

/// Plain text: the accepted text of the document, lists with their markers,
/// table cells separated by tabs, footnotes at the end.
pub fn to_text(doc: &Doc) -> String {
    fn para_text(p: &Para) -> String {
        let mut s = String::new();
        for i in &p.inlines {
            match i {
                Inline::Text(r) => {
                    if r.props.hidden || matches!(r.change, Some(Change { kind: ChangeKind::Delete, .. })) {
                        continue;
                    }
                    s.push_str(&r.text);
                }
                Inline::Tab(_) => s.push('\t'),
                Inline::Break(_) => s.push('\n'),
                Inline::FootnoteRef(id) => s.push_str(&format!("[{id}]")),
                Inline::EndnoteRef(id) => s.push_str(&format!("[e{id}]")),
                Inline::Image(im) => {
                    if !im.alt.is_empty() {
                        s.push_str(&format!("[image: {}]", im.alt));
                    }
                }
                Inline::Field(FieldKind::Page, _) => s.push_str("{PAGE}"),
                Inline::Field(FieldKind::NumPages, _) => s.push_str("{NUMPAGES}"),
                _ => {}
            }
        }
        match &p.list {
            Some(l) => format!("{}{} {}", "  ".repeat(l.level as usize), l.marker, s),
            None => s,
        }
    }
    fn blocks(bs: &[Block], out: &mut String) {
        for b in bs {
            match b {
                Block::Para(p) => {
                    out.push_str(&para_text(p));
                    out.push('\n');
                }
                Block::Table(t) => {
                    for r in &t.rows {
                        let cells: Vec<String> = r
                            .cells
                            .iter()
                            .map(|c| {
                                let mut s = String::new();
                                blocks(&c.blocks, &mut s);
                                s.trim().replace('\n', " ")
                            })
                            .collect();
                        out.push_str(&cells.join("\t"));
                        out.push('\n');
                    }
                }
            }
        }
    }
    let mut out = String::new();
    blocks(&doc.body, &mut out);
    for n in &doc.footnotes {
        let mut s = String::new();
        blocks(&n.blocks, &mut s);
        out.push_str(&format!("[{}] {}\n", n.id, s.trim()));
    }
    for n in &doc.endnotes {
        let mut s = String::new();
        blocks(&n.blocks, &mut s);
        out.push_str(&format!("[e{}] {}\n", n.id, s.trim()));
    }
    out
}
