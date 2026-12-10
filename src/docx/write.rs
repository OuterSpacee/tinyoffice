//! Writing the document model as a new .docx package.
//!
//! Used for documents created from Markdown or a JSON spec. Output is
//! deterministic: fixed timestamps, sequential ids, sorted parts.

use super::*;
use crate::opc::{self, Package, RT_BASE};
use crate::xml::{esc, NS_W};
use crate::Error;
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub const BODY_FONT: &str = "Arial";
pub const CODE_FONT: &str = "Courier New";
const HEADING_COLOR: u32 = 0x1F3A5F;

/// The paragraph and run formatting of each built-in style tinyoffice writes.
/// The Markdown/JSON builders use the same table, so the model they produce
/// matches what Word shows for the written file.
pub fn style_props(style: &str) -> (ParaProps, RunProps) {
    let mut p = ParaProps { space_after: 8.0, line: LineSpacing::Auto(1.15), ..Default::default() };
    let mut r = RunProps { font: Some(BODY_FONT.into()), size: 11.0, ..Default::default() };
    let heading = |p: &mut ParaProps, r: &mut RunProps, before: f32, after: f32, size: f32| {
        p.space_before = before;
        p.space_after = after;
        p.keep_next = true;
        p.line = LineSpacing::Auto(1.0);
        r.size = size;
        r.bold = true;
        r.color = Some(HEADING_COLOR);
    };
    match style {
        "Title" => {
            heading(&mut p, &mut r, 0.0, 12.0, 26.0);
        }
        "Heading1" => heading(&mut p, &mut r, 18.0, 6.0, 18.0),
        "Heading2" => heading(&mut p, &mut r, 14.0, 4.0, 14.0),
        "Heading3" => heading(&mut p, &mut r, 12.0, 4.0, 12.0),
        "Heading4" => {
            heading(&mut p, &mut r, 10.0, 2.0, 11.0);
            r.italic = true;
        }
        "Heading5" | "Heading6" => {
            heading(&mut p, &mut r, 10.0, 2.0, 11.0);
            r.bold = false;
            r.italic = style == "Heading6";
        }
        "Quote" => {
            p.space_before = 6.0;
            p.ind_left = 28.8;
            p.ind_right = 28.8;
            r.italic = true;
            r.color = Some(0x404040);
        }
        "Code" => {
            p.space_after = 0.0;
            p.line = LineSpacing::Auto(1.0);
            p.shading = Some(0xF2F2F2);
            r.font = Some(CODE_FONT.into());
            r.size = 9.5;
        }
        "ListParagraph" => {
            p.space_after = 2.0;
        }
        "FootnoteText" => {
            p.space_after = 0.0;
            p.line = LineSpacing::Auto(1.0);
            r.size = 9.0;
        }
        "Header" | "Footer" => {
            p.space_after = 0.0;
            p.line = LineSpacing::Auto(1.0);
            r.size = 9.0;
            r.color = Some(0x595959);
        }
        "TableText" => {
            p.space_after = 0.0;
            p.line = LineSpacing::Auto(1.0);
            r.size = 10.0;
        }
        _ => {}
    }
    (p, r)
}

/// Built-in style name for a heading level.
pub fn heading_style(level: u8) -> String {
    if level == 0 {
        "Title".into()
    } else {
        format!("Heading{}", level.clamp(1, 6))
    }
}

/// List indents for a level: (left, hanging) in points.
pub fn list_indent(level: u8) -> (f32, f32) {
    (18.0 * (level as f32 + 1.0) + 0.0, 18.0)
}

fn tw(pt: f32) -> i64 {
    (pt * 20.0).round() as i64
}

fn emu(pt: f32) -> i64 {
    (pt * EMU_PER_PT).round() as i64
}

const BULLETS: [&str; 3] = ["•", "◦", "▪"];
const ORDERED: [(&str, &str); 3] = [("decimal", "%{}."), ("lowerLetter", "%{}."), ("lowerRoman", "%{}.")];

struct W<'a> {
    doc: &'a Doc,
    /// Relationships of the part being written.
    rels: Vec<(String, String, String, bool)>,
    /// media part name -> relationship id within the current part
    media_rel: BTreeMap<String, String>,
    next_pic: u32,
    note_ids: BTreeMap<String, u32>,
    endnote_ids: BTreeMap<String, u32>,
    comment_ids: BTreeMap<String, u32>,
}

impl<'a> W<'a> {
    fn rel(&mut self, rel_type: &str, target: &str, external: bool) -> String {
        if let Some((id, ..)) = self.rels.iter().find(|(_, t, tg, ext)| t == rel_type && tg == target && *ext == external) {
            return id.clone();
        }
        let id = format!("rId{}", self.rels.len() + 1);
        self.rels.push((id.clone(), rel_type.to_string(), target.to_string(), external));
        id
    }

    fn rpr(&self, r: &RunProps, base: &RunProps, extra: &str) -> String {
        let mut s = String::new();
        s.push_str(extra);
        if r.font != base.font {
            if let Some(f) = &r.font {
                let _ = write!(s, "<w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:cs=\"{0}\"/>", esc(f));
            }
        }
        if r.bold != base.bold {
            s.push_str(if r.bold { "<w:b/>" } else { "<w:b w:val=\"0\"/>" });
        }
        if r.italic != base.italic {
            s.push_str(if r.italic { "<w:i/>" } else { "<w:i w:val=\"0\"/>" });
        }
        if r.caps {
            s.push_str("<w:caps/>");
        }
        if r.strike {
            s.push_str("<w:strike/>");
        }
        if r.hidden {
            s.push_str("<w:vanish/>");
        }
        if r.color != base.color {
            let _ = write!(s, "<w:color w:val=\"{}\"/>", r.color.map(hex).unwrap_or_else(|| "auto".into()));
        }
        if (r.size - base.size).abs() > 0.01 {
            let _ = write!(s, "<w:sz w:val=\"{0}\"/><w:szCs w:val=\"{0}\"/>", (r.size * 2.0).round() as i64);
        }
        if r.highlight.is_some() {
            let _ = write!(s, "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>", hex(r.highlight.unwrap_or(0xFFFF00)));
        }
        if r.underline != base.underline {
            s.push_str(if r.underline { "<w:u w:val=\"single\"/>" } else { "<w:u w:val=\"none\"/>" });
        }
        match r.valign {
            VAlign::Super => s.push_str("<w:vertAlign w:val=\"superscript\"/>"),
            VAlign::Sub => s.push_str("<w:vertAlign w:val=\"subscript\"/>"),
            VAlign::Baseline => {}
        }
        if s.is_empty() {
            s
        } else {
            format!("<w:rPr>{s}</w:rPr>")
        }
    }

    fn text_run(&self, text: &str, rpr: &str, deleted: bool) -> String {
        let mut s = String::from("<w:r>");
        s.push_str(rpr);
        let tag = if deleted { "w:delText" } else { "w:t" };
        // Tabs and newlines inside run text become their own elements.
        let mut first = true;
        for (li, line) in text.split('\n').enumerate() {
            if li > 0 {
                s.push_str("<w:br/>");
            }
            for (ti, seg) in line.split('\t').enumerate() {
                if ti > 0 {
                    s.push_str("<w:tab/>");
                }
                if !seg.is_empty() {
                    let _ = write!(s, "<{tag} xml:space=\"preserve\">{}</{tag}>", esc(seg));
                }
                first = false;
            }
        }
        let _ = first;
        s.push_str("</w:r>");
        s
    }

    fn image(&mut self, im: &Image) -> String {
        let rid = match self.media_rel.get(&im.part) {
            Some(r) => r.clone(),
            None => {
                let target = im.part.strip_prefix("word/").unwrap_or(&im.part).to_string();
                let r = self.rel(&format!("{RT_BASE}image"), &target, false);
                self.media_rel.insert(im.part.clone(), r.clone());
                r
            }
        };
        self.next_pic += 1;
        let n = self.next_pic;
        let (cx, cy) = (emu(im.width), emu(im.height));
        format!(
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/><wp:docPr id=\"{n}\" name=\"Picture {n}\" descr=\"{alt}\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"{n}\" name=\"Picture {n}\" descr=\"{alt}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>",
            alt = esc(&im.alt)
        )
    }

    fn para(&mut self, p: &Para, style_override: Option<&str>, note_ref: Option<&str>) -> String {
        let style = style_override.map(String::from).or_else(|| p.style.clone()).unwrap_or_else(|| "Normal".into());
        let (sp, base) = style_props(&style);
        let mut s = String::from("<w:p>");
        let mut ppr = String::new();
        if style != "Normal" {
            let _ = write!(ppr, "<w:pStyle w:val=\"{}\"/>", esc(&style));
        }
        if p.props.keep_next && !sp.keep_next {
            ppr.push_str("<w:keepNext/>");
        }
        if p.props.page_break_before {
            ppr.push_str("<w:pageBreakBefore/>");
        }
        if let Some(l) = &p.list {
            let _ = write!(ppr, "<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{}\"/></w:numPr>", l.level, l.num_id);
        }
        if p.props.border_bottom {
            ppr.push_str("<w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"A6A6A6\"/></w:pBdr>");
        }
        if p.props.shading != sp.shading {
            if let Some(c) = p.props.shading {
                let _ = write!(ppr, "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>", hex(c));
            }
        }
        if !p.props.tabs.is_empty() && p.props.tabs != sp.tabs {
            ppr.push_str("<w:tabs>");
            for t in &p.props.tabs {
                let val = match t.kind {
                    TabKind::Left => "left",
                    TabKind::Center => "center",
                    TabKind::Right => "right",
                    TabKind::Decimal => "decimal",
                };
                let leader = match t.leader {
                    Some('.') => " w:leader=\"dot\"",
                    Some('-') => " w:leader=\"hyphen\"",
                    Some('_') => " w:leader=\"underscore\"",
                    Some('\u{b7}') => " w:leader=\"middleDot\"",
                    _ => "",
                };
                let _ = write!(ppr, "<w:tab w:val=\"{val}\"{leader} w:pos=\"{}\"/>", tw(t.pos));
            }
            ppr.push_str("</w:tabs>");
        }
        if (p.props.space_before - sp.space_before).abs() > 0.01 || (p.props.space_after - sp.space_after).abs() > 0.01 {
            let _ = write!(ppr, "<w:spacing w:before=\"{}\" w:after=\"{}\"/>", tw(p.props.space_before), tw(p.props.space_after));
        }
        if p.list.is_none() && (p.props.ind_left != sp.ind_left || p.props.ind_first != sp.ind_first || p.props.ind_right != sp.ind_right) {
            let _ = write!(ppr, "<w:ind w:left=\"{}\" w:right=\"{}\"", tw(p.props.ind_left), tw(p.props.ind_right));
            if p.props.ind_first < 0.0 {
                let _ = write!(ppr, " w:hanging=\"{}\"", tw(-p.props.ind_first));
            } else if p.props.ind_first > 0.0 {
                let _ = write!(ppr, " w:firstLine=\"{}\"", tw(p.props.ind_first));
            }
            ppr.push_str("/>");
        }
        if p.props.align != sp.align {
            let jc = match p.props.align {
                Align::Left => "left",
                Align::Center => "center",
                Align::Right => "right",
                Align::Justify => "both",
            };
            let _ = write!(ppr, "<w:jc w:val=\"{jc}\"/>");
        }
        if !ppr.is_empty() {
            let _ = write!(s, "<w:pPr>{ppr}</w:pPr>");
        }
        if let Some(kind) = note_ref {
            let (st, el) = if kind == "end" { ("EndnoteReference", "w:endnoteRef") } else { ("FootnoteReference", "w:footnoteRef") };
            let _ = write!(s, "<w:r><w:rPr><w:rStyle w:val=\"{st}\"/></w:rPr><{el}/></w:r><w:r><w:t xml:space=\"preserve\"> </w:t></w:r>");
        }
        let mut i = 0;
        while i < p.inlines.len() {
            match &p.inlines[i] {
                Inline::Text(r) => {
                    // Consecutive runs with one link become one hyperlink.
                    if let Some(link) = &r.link {
                        let mut inner = String::new();
                        let mut j = i;
                        while j < p.inlines.len() {
                            match &p.inlines[j] {
                                Inline::Text(x) if x.link.as_ref() == Some(link) => {
                                    let rpr = self.rpr(&x.props, &base, "<w:rStyle w:val=\"Hyperlink\"/>");
                                    inner.push_str(&self.text_run(&x.text, &rpr, false));
                                    j += 1;
                                }
                                _ => break,
                            }
                        }
                        if let Some(anchor) = link.strip_prefix('#') {
                            let _ = write!(s, "<w:hyperlink w:anchor=\"{}\">{inner}</w:hyperlink>", esc(anchor));
                        } else {
                            let rid = self.rel(&format!("{RT_BASE}hyperlink"), link, true);
                            let _ = write!(s, "<w:hyperlink r:id=\"{rid}\" w:history=\"1\">{inner}</w:hyperlink>");
                        }
                        i = j;
                        continue;
                    }
                    let extra = if r.code { "<w:rStyle w:val=\"CodeChar\"/>" } else { "" };
                    let mut props = r.props.clone();
                    if r.code {
                        // The character style supplies font and size.
                        props.font = base.font.clone();
                        props.size = base.size;
                    }
                    let rpr = self.rpr(&props, &base, extra);
                    let deleted = matches!(r.change, Some(Change { kind: ChangeKind::Delete, .. }));
                    let run = self.text_run(&r.text, &rpr, deleted);
                    match &r.change {
                        Some(c) => {
                            let tag = if c.kind == ChangeKind::Insert { "w:ins" } else { "w:del" };
                            let _ = write!(s, "<{tag} w:id=\"{}\" w:author=\"{}\" w:date=\"{}\">{run}</{tag}>", 900 + i, esc(&c.author), esc(&c.date));
                        }
                        None => s.push_str(&run),
                    }
                }
                Inline::Tab(_) => s.push_str("<w:r><w:tab/></w:r>"),
                Inline::Break(k) => s.push_str(match k {
                    BreakKind::Line => "<w:r><w:br/></w:r>",
                    BreakKind::Page => "<w:r><w:br w:type=\"page\"/></w:r>",
                    BreakKind::Column => "<w:r><w:br w:type=\"column\"/></w:r>",
                }),
                Inline::Image(im) => {
                    let x = self.image(im);
                    s.push_str(&x);
                }
                Inline::FootnoteRef(id) => {
                    if let Some(n) = self.note_ids.get(id) {
                        let _ = write!(s, "<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"{n}\"/></w:r>");
                    }
                }
                Inline::EndnoteRef(id) => {
                    if let Some(n) = self.endnote_ids.get(id) {
                        let _ = write!(s, "<w:r><w:rPr><w:rStyle w:val=\"EndnoteReference\"/></w:rPr><w:endnoteReference w:id=\"{n}\"/></w:r>");
                    }
                }
                Inline::CommentStart(id) => {
                    if let Some(n) = self.comment_ids.get(id) {
                        let _ = write!(s, "<w:commentRangeStart w:id=\"{n}\"/>");
                    }
                }
                Inline::CommentEnd(id) => {
                    if let Some(n) = self.comment_ids.get(id) {
                        let _ = write!(s, "<w:commentRangeEnd w:id=\"{n}\"/><w:r><w:commentReference w:id=\"{n}\"/></w:r>");
                    }
                }
                Inline::Field(k, props) => {
                    let instr = if *k == FieldKind::Page { "PAGE" } else { "NUMPAGES" };
                    let rpr = self.rpr(props, &base, "");
                    let _ = write!(s, "<w:fldSimple w:instr=\" {instr} \"><w:r>{rpr}<w:t>1</w:t></w:r></w:fldSimple>");
                }
            }
            i += 1;
        }
        s.push_str("</w:p>");
        s
    }

    fn table(&mut self, t: &Table) -> String {
        let total: f32 = t.grid.iter().sum();
        let mut s = String::from("<w:tbl><w:tblPr>");
        if t.borders {
            s.push_str("<w:tblStyle w:val=\"TableGrid\"/>");
        }
        let _ = write!(s, "<w:tblW w:w=\"{}\" w:type=\"dxa\"/>", tw(total));
        if t.align != Align::Left {
            let _ = write!(s, "<w:jc w:val=\"{}\"/>", if t.align == Align::Center { "center" } else { "right" });
        }
        if t.borders && t.border_color != GRID_COLOR {
            // Not the colour of the Table Grid style: say it on the table.
            let color = if t.border_color == 0 { "auto".to_string() } else { hex(t.border_color) };
            s.push_str("<w:tblBorders>");
            for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
                let _ = write!(s, "<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"{color}\"/>");
            }
            s.push_str("</w:tblBorders>");
        }
        s.push_str("<w:tblLayout w:type=\"fixed\"/>");
        if t.cell_pad != (0.0, 0.0) {
            let _ = write!(
                s,
                "<w:tblCellMar><w:top w:w=\"{}\" w:type=\"dxa\"/><w:bottom w:w=\"{}\" w:type=\"dxa\"/></w:tblCellMar>",
                tw(t.cell_pad.0),
                tw(t.cell_pad.1)
            );
        }
        s.push_str("<w:tblLook w:val=\"04A0\" w:firstRow=\"1\" w:lastRow=\"0\" w:firstColumn=\"1\" w:lastColumn=\"0\" w:noHBand=\"0\" w:noVBand=\"1\"/></w:tblPr><w:tblGrid>");
        for g in &t.grid {
            let _ = write!(s, "<w:gridCol w:w=\"{}\"/>", tw(*g));
        }
        s.push_str("</w:tblGrid>");
        for r in &t.rows {
            s.push_str("<w:tr>");
            if r.header || r.height.is_some() {
                s.push_str("<w:trPr>");
                if let Some(h) = r.height {
                    let _ = write!(s, "<w:trHeight w:val=\"{}\"/>", tw(h));
                }
                if r.header {
                    s.push_str("<w:tblHeader/>");
                }
                s.push_str("</w:trPr>");
            }
            let mut col = 0usize;
            for c in &r.cells {
                let span = c.span.max(1) as usize;
                let w: f32 = t.grid.iter().skip(col).take(span).sum();
                col += span;
                let _ = write!(s, "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/>", tw(w));
                if span > 1 {
                    let _ = write!(s, "<w:gridSpan w:val=\"{span}\"/>");
                }
                match c.vmerge {
                    VMerge::Restart => s.push_str("<w:vMerge w:val=\"restart\"/>"),
                    VMerge::Continue => s.push_str("<w:vMerge/>"),
                    VMerge::None => {}
                }
                if let Some(f) = c.shading {
                    let _ = write!(s, "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>", hex(f));
                }
                s.push_str("</w:tcPr>");
                if c.blocks.is_empty() {
                    s.push_str("<w:p><w:pPr><w:pStyle w:val=\"TableText\"/></w:pPr></w:p>");
                } else {
                    let inner = self.blocks(&c.blocks);
                    s.push_str(&inner);
                    // A cell must end with a paragraph.
                    if matches!(c.blocks.last(), Some(Block::Table(_))) {
                        s.push_str("<w:p/>");
                    }
                }
                s.push_str("</w:tc>");
            }
            s.push_str("</w:tr>");
        }
        s.push_str("</w:tbl>");
        s
    }

    fn blocks(&mut self, blocks: &[Block]) -> String {
        let mut s = String::new();
        for b in blocks {
            match b {
                Block::Para(p) => {
                    let x = self.para(p, None, None);
                    s.push_str(&x);
                }
                Block::Table(t) => {
                    let x = self.table(t);
                    s.push_str(&x);
                }
            }
        }
        s
    }

    fn take_rels(&mut self) -> Vec<opc::Rel> {
        let rels = std::mem::take(&mut self.rels);
        self.media_rel.clear();
        rels.into_iter().map(|(id, t, target, external)| opc::Rel { id, rel_type: t, target, external }).collect()
    }
}

const NS_DECL: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\"";

fn styles_xml() -> String {
    let (np, nr) = style_props("Normal");
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:styles xmlns:w=\"{NS_W}\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:eastAsia=\"{f}\" w:cs=\"{f}\"/><w:sz w:val=\"{sz}\"/><w:szCs w:val=\"{sz}\"/><w:lang w:val=\"en-US\" w:eastAsia=\"en-US\" w:bidi=\"ar-SA\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"{after}\" w:line=\"{line}\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>",
        f = BODY_FONT,
        sz = (nr.size * 2.0) as i64,
        after = tw(np.space_after),
        line = 276
    );
    s.push_str("<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>");
    s.push_str("<w:style w:type=\"character\" w:default=\"1\" w:styleId=\"DefaultParagraphFont\"><w:name w:val=\"Default Paragraph Font\"/><w:uiPriority w:val=\"1\"/><w:semiHidden/><w:unhideWhenUsed/></w:style>");
    s.push_str("<w:style w:type=\"table\" w:default=\"1\" w:styleId=\"TableNormal\"><w:name w:val=\"Normal Table\"/><w:uiPriority w:val=\"99\"/><w:semiHidden/><w:unhideWhenUsed/><w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/><w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"108\" w:type=\"dxa\"/><w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>");
    s.push_str("<w:style w:type=\"numbering\" w:default=\"1\" w:styleId=\"NoList\"><w:name w:val=\"No List\"/><w:uiPriority w:val=\"99\"/><w:semiHidden/><w:unhideWhenUsed/></w:style>");
    let para_style = |id: &str, name: &str, outline: Option<u8>| -> String {
        let (p, r) = style_props(id);
        let mut x = format!("<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{name}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr>");
        if p.keep_next {
            x.push_str("<w:keepNext/>");
        }
        if let Some(c) = p.shading {
            let _ = write!(x, "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>", hex(c));
        }
        let line = match p.line {
            LineSpacing::Auto(f) => (f * 240.0).round() as i64,
            _ => 240,
        };
        let _ = write!(x, "<w:spacing w:before=\"{}\" w:after=\"{}\" w:line=\"{line}\" w:lineRule=\"auto\"/>", tw(p.space_before), tw(p.space_after));
        if p.ind_left != 0.0 || p.ind_right != 0.0 {
            let _ = write!(x, "<w:ind w:left=\"{}\" w:right=\"{}\"/>", tw(p.ind_left), tw(p.ind_right));
        }
        if let Some(o) = outline {
            let _ = write!(x, "<w:outlineLvl w:val=\"{o}\"/>");
        }
        x.push_str("</w:pPr><w:rPr>");
        if r.font != nr.font {
            if let Some(f) = &r.font {
                let _ = write!(x, "<w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:cs=\"{0}\"/>", f);
            }
        }
        if r.bold {
            x.push_str("<w:b/><w:bCs/>");
        }
        if r.italic {
            x.push_str("<w:i/><w:iCs/>");
        }
        if let Some(c) = r.color {
            let _ = write!(x, "<w:color w:val=\"{}\"/>", hex(c));
        }
        let _ = write!(x, "<w:sz w:val=\"{0}\"/><w:szCs w:val=\"{0}\"/></w:rPr></w:style>", (r.size * 2.0).round() as i64);
        x
    };
    s.push_str(&para_style("Title", "Title", None));
    for l in 1..=6u8 {
        s.push_str(&para_style(&format!("Heading{l}"), &format!("heading {l}"), Some(l - 1)));
    }
    s.push_str(&para_style("Quote", "Quote", None));
    s.push_str(&para_style("Code", "Code", None));
    s.push_str(&para_style("ListParagraph", "List Paragraph", None));
    s.push_str(&para_style("FootnoteText", "footnote text", None));
    s.push_str(&para_style("Header", "header", None));
    s.push_str(&para_style("Footer", "footer", None));
    s.push_str(&para_style("TableText", "Table Text", None));
    let _ = write!(s, "<w:style w:type=\"character\" w:styleId=\"CodeChar\"><w:name w:val=\"Code Char\"/><w:rPr><w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:cs=\"{0}\"/><w:sz w:val=\"19\"/><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/></w:rPr></w:style>", CODE_FONT);
    s.push_str("<w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"character\" w:styleId=\"FootnoteReference\"><w:name w:val=\"footnote reference\"/><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"character\" w:styleId=\"EndnoteReference\"><w:name w:val=\"endnote reference\"/><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"table\" w:styleId=\"TableGrid\"><w:name w:val=\"Table Grid\"/><w:basedOn w:val=\"TableNormal\"/><w:tblPr><w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A6A6A6\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A6A6A6\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A6A6A6\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A6A6A6\"/><w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A6A6A6\"/><w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A6A6A6\"/></w:tblBorders></w:tblPr></w:style>");
    s.push_str("</w:styles>");
    s
}

fn numbering_xml(doc: &Doc) -> Option<String> {
    // num_id -> (abstract numbering, level of its first item, start number);
    // abstract 1: bullets, 2: numbers, 3: open tasks, 4: done tasks.
    let mut nums: BTreeMap<u32, (u32, u8, u32)> = BTreeMap::new();
    fn walk(bs: &[Block], nums: &mut BTreeMap<u32, (u32, u8, u32)>) {
        for b in bs {
            match b {
                Block::Para(p) => {
                    if let Some(l) = &p.list {
                        let abs = if l.ordered {
                            2
                        } else if l.marker == super::md_parse::TASK_OPEN {
                            3
                        } else if l.marker == super::md_parse::TASK_DONE {
                            4
                        } else {
                            1
                        };
                        nums.entry(l.num_id).or_insert((abs, l.level, l.number.max(1)));
                    }
                }
                Block::Table(t) => {
                    for r in &t.rows {
                        for c in &r.cells {
                            walk(&c.blocks, nums);
                        }
                    }
                }
            }
        }
    }
    walk(&doc.body, &mut nums);
    if nums.is_empty() {
        return None;
    }
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:numbering xmlns:w=\"{NS_W}\">");
    for abs in 1..=4u32 {
        let ordered = abs == 2;
        if abs > 2 && !nums.values().any(|n| n.0 == abs) {
            continue;
        }
        let _ = write!(s, "<w:abstractNum w:abstractNumId=\"{abs}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>");
        for l in 0..9u8 {
            let (left, hang) = list_indent(l);
            let (fmt, text) = if ordered {
                let (f, t) = ORDERED[l as usize % 3];
                (f, t.replace("{}", &(l + 1).to_string()))
            } else if abs == 3 {
                ("bullet", super::md_parse::TASK_OPEN.to_string())
            } else if abs == 4 {
                ("bullet", super::md_parse::TASK_DONE.to_string())
            } else {
                ("bullet", BULLETS[l as usize % 3].to_string())
            };
            let _ = write!(
                s,
                "<w:lvl w:ilvl=\"{l}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"{}\"/></w:pPr>{}</w:lvl>",
                esc(&text),
                tw(left),
                tw(hang),
                if ordered { String::new() } else { format!("<w:rPr><w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\"/></w:rPr>", BODY_FONT) }
            );
        }
        s.push_str("</w:abstractNum>");
    }
    for (id, (abs, level, start)) in &nums {
        let _ = write!(s, "<w:num w:numId=\"{id}\"><w:abstractNumId w:val=\"{abs}\"/>");
        if *abs == 2 {
            // Each list restarts its numbering (Word otherwise continues
            // numbering across lists that share a definition).
            let _ = write!(s, "<w:lvlOverride w:ilvl=\"{level}\"><w:startOverride w:val=\"{start}\"/></w:lvlOverride>");
        }
        s.push_str("</w:num>");
    }
    s.push_str("</w:numbering>");
    Some(s)
}

/// `footnotes` / `endnotes`: whether the package has those parts. The
/// separator references must only be written when it does: Word refuses a
/// file whose settings point at notes that are not there.
fn settings_xml(even: bool, footnotes: bool, endnotes: bool) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:settings xmlns:w=\"{NS_W}\"><w:zoom w:percent=\"100\"/>{}<w:defaultTabStop w:val=\"720\"/><w:characterSpacingControl w:val=\"doNotCompress\"/>{}{}<w:compat><w:compatSetting w:name=\"compatibilityMode\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat></w:settings>",
        if even { "<w:evenAndOddHeaders/>" } else { "" },
        if footnotes { "<w:footnotePr><w:footnote w:id=\"-1\"/><w:footnote w:id=\"0\"/></w:footnotePr>" } else { "" },
        if endnotes { "<w:endnotePr><w:endnote w:id=\"-1\"/><w:endnote w:id=\"0\"/></w:endnotePr>" } else { "" }
    )
}

fn notes_xml(w: &mut W, notes: &[Note], ids: &BTreeMap<String, u32>, end: bool) -> String {
    let (root, el, style) = if end { ("w:endnotes", "w:endnote", "FootnoteText") } else { ("w:footnotes", "w:footnote", "FootnoteText") };
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<{root} {NS_DECL}>");
    let _ = write!(s, "<{el} w:type=\"separator\" w:id=\"-1\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r><w:separator/></w:r></w:p></{el}>");
    let _ = write!(s, "<{el} w:type=\"continuationSeparator\" w:id=\"0\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></{el}>");
    for n in notes {
        let id = match ids.get(&n.id) {
            Some(i) => *i,
            None => continue,
        };
        let _ = write!(s, "<{el} w:id=\"{id}\">");
        let mut first = true;
        for b in &n.blocks {
            match b {
                Block::Para(p) => {
                    let x = w.para(p, Some(style), if first { Some(if end { "end" } else { "foot" }) } else { None });
                    s.push_str(&x);
                    first = false;
                }
                Block::Table(t) => {
                    let x = w.table(t);
                    s.push_str(&x);
                }
            }
        }
        if first {
            let empty = Para::new(ParaProps::default(), RunProps::default());
            let x = w.para(&empty, Some(style), Some(if end { "end" } else { "foot" }));
            s.push_str(&x);
        }
        let _ = write!(s, "</{el}>");
    }
    let _ = write!(s, "</{root}>");
    s
}

fn hf_xml(w: &mut W, blocks: &[Block], header: bool) -> String {
    let root = if header { "w:hdr" } else { "w:ftr" };
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<{root} {NS_DECL}>");
    let style = if header { "Header" } else { "Footer" };
    if blocks.is_empty() {
        let _ = write!(s, "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr></w:p>");
    }
    for b in blocks {
        match b {
            Block::Para(p) => {
                let st = if p.style.is_none() || p.style.as_deref() == Some("Normal") { Some(style) } else { None };
                let x = w.para(p, st, None);
                s.push_str(&x);
            }
            Block::Table(t) => {
                let x = w.table(t);
                s.push_str(&x);
            }
        }
    }
    let _ = write!(s, "</{root}>");
    s
}

/// Write a document as a new .docx package.
pub fn write(doc: &Doc) -> Result<Vec<u8>, Error> {
    let mut pkg = Package::new();
    pkg.ensure_default("png", "image/png");
    pkg.ensure_default("jpeg", "image/jpeg");
    pkg.add_rel("", opc::RT_OFFICE_DOC, "word/document.xml", false);
    pkg.add_rel("", opc::RT_CORE, "docProps/core.xml", false);
    pkg.add_rel("", &format!("{RT_BASE}extended-properties"), "docProps/app.xml", false);
    pkg.write("docProps/core.xml", opc::core_props_xml(&doc.title, ""));
    pkg.set_content_type("docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml");
    pkg.write(
        "docProps/app.xml",
        b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>tinyoffice</Application></Properties>".to_vec(),
    );
    pkg.set_content_type("docProps/app.xml", "application/vnd.openxmlformats-officedocument.extended-properties+xml");

    let note_ids: BTreeMap<String, u32> = doc.footnotes.iter().enumerate().map(|(i, n)| (n.id.clone(), i as u32 + 1)).collect();
    let endnote_ids: BTreeMap<String, u32> = doc.endnotes.iter().enumerate().map(|(i, n)| (n.id.clone(), i as u32 + 1)).collect();
    let comment_ids: BTreeMap<String, u32> = doc.comments.iter().enumerate().map(|(i, c)| (c.id.clone(), i as u32)).collect();
    let mut w = W { doc, rels: Vec::new(), media_rel: BTreeMap::new(), next_pic: 0, note_ids, endnote_ids, comment_ids };
    let _ = w.doc;

    // Fixed relationships of the main part first, so ids are stable.
    let wb = "word/document.xml";
    w.rel(&format!("{RT_BASE}styles"), "styles.xml", false);
    w.rel(&format!("{RT_BASE}settings"), "settings.xml", false);
    if let Some(n) = numbering_xml(doc) {
        w.rel(&format!("{RT_BASE}numbering"), "numbering.xml", false);
        pkg.write("word/numbering.xml", n.into_bytes());
        pkg.set_content_type("word/numbering.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml");
    }
    pkg.write("word/styles.xml", styles_xml().into_bytes());
    pkg.set_content_type("word/styles.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml");
    let even = doc.header.even.is_some() || doc.footer.even.is_some();
    pkg.write("word/settings.xml", settings_xml(even, !doc.footnotes.is_empty(), !doc.endnotes.is_empty()).into_bytes());
    pkg.set_content_type("word/settings.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml");

    // Headers and footers (each part has its own relationships).
    let mut sect_refs = String::new();
    let mut hf_count = 0;
    let mut main_rels_saved = w.take_rels();
    for (hf, header) in [(&doc.header, true), (&doc.footer, false)] {
        let variants: Vec<(&str, &Vec<Block>)> = [("default", Some(&hf.default)), ("first", hf.first.as_ref()), ("even", hf.even.as_ref())]
            .into_iter()
            .filter_map(|(k, v)| v.map(|b| (k, b)))
            .filter(|(k, b)| *k != "default" || !b.is_empty())
            .collect();
        for (kind, blocks) in variants {
            hf_count += 1;
            let name = format!("{}{}.xml", if header { "header" } else { "footer" }, hf_count);
            let part = format!("word/{name}");
            let xml = hf_xml(&mut w, blocks, header);
            let rels = w.take_rels();
            if !rels.is_empty() {
                pkg.set_rels(&part, &rels);
            }
            pkg.write(&part, xml.into_bytes());
            pkg.set_content_type(
                &part,
                &format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{}+xml", if header { "header" } else { "footer" }),
            );
            let id = format!("rId{}", main_rels_saved.len() + 1);
            main_rels_saved.push(opc::Rel {
                id: id.clone(),
                rel_type: format!("{RT_BASE}{}", if header { "header" } else { "footer" }),
                target: name,
                external: false,
            });
            let _ = write!(sect_refs, "<w:{}Reference w:type=\"{kind}\" r:id=\"{id}\"/>", if header { "header" } else { "footer" });
        }
    }
    // Restore the main part's relationships and continue numbering after them.
    w.rels = main_rels_saved.into_iter().map(|r| (r.id, r.rel_type, r.target, r.external)).collect();

    if !doc.footnotes.is_empty() {
        let rels_before = std::mem::take(&mut w.rels);
        let ids = w.note_ids.clone();
        let xml = notes_xml(&mut w, &doc.footnotes, &ids, false);
        let rels = w.take_rels();
        w.rels = rels_before;
        if !rels.is_empty() {
            pkg.set_rels("word/footnotes.xml", &rels);
        }
        pkg.write("word/footnotes.xml", xml.into_bytes());
        pkg.set_content_type("word/footnotes.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml");
        w.rel(&format!("{RT_BASE}footnotes"), "footnotes.xml", false);
    }
    if !doc.endnotes.is_empty() {
        let rels_before = std::mem::take(&mut w.rels);
        let ids = w.endnote_ids.clone();
        let xml = notes_xml(&mut w, &doc.endnotes, &ids, true);
        let rels = w.take_rels();
        w.rels = rels_before;
        if !rels.is_empty() {
            pkg.set_rels("word/endnotes.xml", &rels);
        }
        pkg.write("word/endnotes.xml", xml.into_bytes());
        pkg.set_content_type("word/endnotes.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml");
        w.rel(&format!("{RT_BASE}endnotes"), "endnotes.xml", false);
    }
    if !doc.comments.is_empty() {
        let rels_before = std::mem::take(&mut w.rels);
        let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:comments {NS_DECL}>");
        for c in &doc.comments {
            let id = w.comment_ids.get(&c.id).copied().unwrap_or(0);
            let _ = write!(s, "<w:comment w:id=\"{id}\" w:author=\"{}\" w:date=\"{}\">", esc(&c.author), esc(&c.date));
            let body = w.blocks(&c.blocks);
            s.push_str(if body.is_empty() { "<w:p/>" } else { &body });
            s.push_str("</w:comment>");
        }
        s.push_str("</w:comments>");
        let rels = w.take_rels();
        w.rels = rels_before;
        if !rels.is_empty() {
            pkg.set_rels("word/comments.xml", &rels);
        }
        pkg.write("word/comments.xml", s.into_bytes());
        pkg.set_content_type("word/comments.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml");
        w.rel(&format!("{RT_BASE}comments"), "comments.xml", false);
    }

    // Body.
    let body = w.blocks(&doc.body);
    let p = &doc.page;
    let mut sect = String::from("<w:sectPr>");
    sect.push_str(&sect_refs);
    let landscape = p.width > p.height;
    let _ = write!(sect, "<w:pgSz w:w=\"{}\" w:h=\"{}\"{}/>", tw(p.width), tw(p.height), if landscape { " w:orient=\"landscape\"" } else { "" });
    let _ = write!(
        sect,
        "<w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" w:header=\"{}\" w:footer=\"{}\" w:gutter=\"0\"/>",
        tw(p.top),
        tw(p.right),
        tw(p.bottom),
        tw(p.left),
        tw(p.header),
        tw(p.footer)
    );
    sect.push_str("<w:cols w:space=\"720\"/>");
    if doc.title_page {
        sect.push_str("<w:titlePg/>");
    }
    sect.push_str("</w:sectPr>");
    let xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document {NS_DECL}><w:body>{body}{sect}</w:body></w:document>");
    pkg.write(wb, xml.into_bytes());
    pkg.set_content_type(wb, "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml");
    let rels = w.take_rels();
    pkg.set_rels(wb, &rels);
    for (part, m) in &doc.media {
        let ext = part.rsplit('.').next().unwrap_or("bin").to_ascii_lowercase();
        pkg.write(part, m.bytes.clone());
        pkg.ensure_default(&ext, &m.content_type);
    }
    Ok(pkg.save())
}
