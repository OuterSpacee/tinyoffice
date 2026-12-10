//! Writing a deck as a new .pptx package with its own master, three
//! layouts (title, title and content, blank) and theme. Charts are written
//! as native chart parts with literal data. Output is deterministic.

use super::*;
use crate::chart::{Chart, Kind, PALETTE};
use crate::opc::{self, Package, RT_BASE};
use crate::xml::esc;
use std::fmt::Write as _;

const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const HDR: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const CT: &str = "application/vnd.openxmlformats-officedocument.";

fn e(pt: f32) -> i64 {
    (pt * EMU_PER_PT).round() as i64
}

fn hex(c: u32) -> String {
    format!("{:06X}", c & 0xFFFFFF)
}

const TREE_START: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";

fn theme_xml() -> String {
    let colors = [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "1F3A5F"),
        ("lt2", "E7E6E6"),
        ("accent1", "4472C4"),
        ("accent2", "ED7D31"),
        ("accent3", "A5A5A5"),
        ("accent4", "FFC000"),
        ("accent5", "5B9BD5"),
        ("accent6", "70AD47"),
        ("hlink", "0563C1"),
        ("folHlink", "954F72"),
    ];
    let mut s = format!("{HDR}<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"tinyoffice\"><a:themeElements><a:clrScheme name=\"tinyoffice\">");
    for (k, v) in colors {
        let _ = write!(s, "<a:{k}><a:srgbClr val=\"{v}\"/></a:{k}>");
    }
    s.push_str("</a:clrScheme><a:fontScheme name=\"tinyoffice\"><a:majorFont><a:latin typeface=\"Arial\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont><a:minorFont><a:latin typeface=\"Arial\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme>");
    s.push_str("<a:fmtScheme name=\"tinyoffice\"><a:fillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:fillStyleLst>");
    s.push_str("<a:lnStyleLst><a:ln w=\"6350\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln><a:ln w=\"12700\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln><a:ln w=\"19050\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln></a:lnStyleLst>");
    s.push_str("<a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>");
    s.push_str("<a:bgFillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>");
    s
}

fn lvl_style(sizes: &[u32], bullets: bool, color: &str) -> String {
    let mut s = String::new();
    for (i, sz) in sizes.iter().enumerate() {
        let mar = 342900 * (i as i64 + 1);
        let bu = if bullets { "<a:buFont typeface=\"Arial\"/><a:buChar char=\"&#8226;\"/>" } else { "<a:buNone/>" };
        let ind = if bullets { format!(" marL=\"{mar}\" indent=\"-342900\"") } else { String::new() };
        let _ = write!(
            s,
            "<a:lvl{n}pPr{ind} algn=\"l\"><a:spcBef><a:spcPts val=\"600\"/></a:spcBef>{bu}<a:defRPr sz=\"{sz}\"><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl{n}pPr>",
            n = i + 1
        );
    }
    s
}

fn master_xml(w: f32, h: f32) -> String {
    let title_ph = format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr anchor=\"b\"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Title</a:t></a:r></a:p></p:txBody></p:sp>",
        e(48.0),
        e(24.0),
        e(w - 96.0),
        e(64.0)
    );
    let body_ph = format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Text Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr lvl=\"0\"/><a:r><a:rPr lang=\"en-US\"/><a:t>Text</a:t></a:r></a:p></p:txBody></p:sp>",
        e(48.0),
        e(104.0),
        e(w - 96.0),
        e(h - 136.0)
    );
    format!(
        "{HDR}<p:sldMaster {NS}><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree>{TREE_START}{title_ph}{body_ph}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/><p:sldLayoutId id=\"2147483650\" r:id=\"rId2\"/><p:sldLayoutId id=\"2147483651\" r:id=\"rId3\"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr algn=\"l\"><a:buNone/><a:defRPr sz=\"3200\" b=\"1\"><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill><a:latin typeface=\"+mj-lt\"/></a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle>{}</p:bodyStyle><p:otherStyle>{}</p:otherStyle></p:txStyles></p:sldMaster>",
        hex(ACCENT),
        lvl_style(&[2200, 2000, 1800, 1600, 1600], true, &hex(TEXT)),
        lvl_style(&[1800, 1800, 1800, 1800, 1800], false, &hex(TEXT))
    )
}

fn layout_xml(kind: &str, w: f32, h: f32) -> String {
    let (name, typ, shapes) = match kind {
        "title" => (
            "Title Slide",
            "title",
            format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"ctrTitle\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm></p:spPr><p:txBody><a:bodyPr anchor=\"b\"/><a:lstStyle><a:lvl1pPr algn=\"ctr\"><a:defRPr sz=\"4000\"/></a:lvl1pPr></a:lstStyle><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Title</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Subtitle 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"subTitle\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:lstStyle><a:lvl1pPr marL=\"0\" indent=\"0\" algn=\"ctr\"><a:buNone/><a:defRPr sz=\"2200\"/></a:lvl1pPr></a:lstStyle><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Subtitle</a:t></a:r></a:p></p:txBody></p:sp>",
                e(48.0),
                e(h * 0.22),
                e(w - 96.0),
                e(h * 0.3),
                e(48.0),
                e(h * 0.56),
                e(w - 96.0),
                e(h * 0.22)
            ),
        ),
        "obj" => (
            "Title and Content",
            "obj",
            "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Title</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Content Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Text</a:t></a:r></a:p></p:txBody></p:sp>".to_string(),
        ),
        _ => ("Blank", "blank", String::new()),
    };
    format!("{HDR}<p:sldLayout {NS} type=\"{typ}\" preserve=\"1\"><p:cSld name=\"{name}\"><p:spTree>{TREE_START}{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>")
}

struct SlideW<'a> {
    rels: Vec<opc::Rel>,
    next_id: u32,
    pkg: &'a mut Package,
    charts: &'a mut usize,
    media_names: &'a mut BTreeMap<String, String>,
    media: &'a BTreeMap<String, Vec<u8>>,
}

impl<'a> SlideW<'a> {
    fn rel(&mut self, kind: &str, target: &str, external: bool) -> String {
        if let Some(r) = self.rels.iter().find(|r| r.target == target && r.rel_type.ends_with(kind)) {
            return r.id.clone();
        }
        let id = format!("rId{}", self.rels.len() + 1);
        self.rels.push(opc::Rel { id: id.clone(), rel_type: format!("{RT_BASE}{kind}"), target: target.to_string(), external });
        id
    }

    fn id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    fn runs(&mut self, p: &TPara, s: &mut String) {
        for r in &p.runs {
            if r.br {
                let _ = write!(s, "<a:br><a:rPr lang=\"en-US\" sz=\"{}\"/></a:br>", (r.size * 100.0).round() as i64);
                continue;
            }
            let mut attrs = format!(" lang=\"en-US\" sz=\"{}\"", (r.size * 100.0).round() as i64);
            if r.bold {
                attrs.push_str(" b=\"1\"");
            }
            if r.italic {
                attrs.push_str(" i=\"1\"");
            }
            if r.underline {
                attrs.push_str(" u=\"sng\"");
            }
            if r.strike {
                attrs.push_str(" strike=\"sngStrike\"");
            }
            attrs.push_str(" dirty=\"0\"");
            let mut inner = format!("<a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill>", hex(if r.link.is_some() { 0x0563C1 } else { r.color }));
            if let Some(f) = &r.font {
                let _ = write!(inner, "<a:latin typeface=\"{}\"/>", esc(f));
            }
            if let Some(url) = &r.link {
                let id = self.rel("hyperlink", url, true);
                let _ = write!(inner, "<a:hlinkClick r:id=\"{id}\"/>");
            }
            let _ = write!(s, "<a:r><a:rPr{attrs}>{inner}</a:rPr><a:t>{}</a:t></a:r>", esc(&r.text));
        }
    }

    fn paras(&mut self, tb: &TextBox, s: &mut String) {
        for p in &tb.paras {
            let mut attrs = String::new();
            if p.level > 0 {
                let _ = write!(attrs, " lvl=\"{}\"", p.level);
            }
            if p.mar_l != 0.0 || p.bullet != Bullet::None {
                let _ = write!(attrs, " marL=\"{}\" indent=\"{}\"", e(p.mar_l), e(p.indent));
            }
            attrs.push_str(match p.align {
                Align::Center => " algn=\"ctr\"",
                Align::Right => " algn=\"r\"",
                Align::Justify => " algn=\"just\"",
                Align::Left => " algn=\"l\"",
            });
            let mut inner = String::new();
            if p.line != 1.0 {
                let _ = write!(inner, "<a:lnSpc><a:spcPct val=\"{}\"/></a:lnSpc>", (p.line * 100000.0).round() as i64);
            }
            let _ = write!(inner, "<a:spcBef><a:spcPts val=\"{}\"/></a:spcBef>", (p.space_before * 100.0).round() as i64);
            if p.space_after > 0.0 {
                let _ = write!(inner, "<a:spcAft><a:spcPts val=\"{}\"/></a:spcAft>", (p.space_after * 100.0).round() as i64);
            }
            match &p.bullet {
                Bullet::None => inner.push_str("<a:buNone/>"),
                Bullet::Char(c) => {
                    let _ = write!(inner, "<a:buFont typeface=\"Arial\"/><a:buChar char=\"{}\"/>", esc(c));
                }
                Bullet::Number(_) => inner.push_str("<a:buFont typeface=\"+mj-lt\"/><a:buAutoNum type=\"arabicPeriod\"/>"),
            }
            let _ = write!(s, "<a:p><a:pPr{attrs}>{inner}</a:pPr>");
            self.runs(p, s);
            let _ = write!(s, "<a:endParaRPr lang=\"en-US\" sz=\"{}\" dirty=\"0\"/></a:p>", (p.size * 100.0).round() as i64);
        }
        if tb.paras.is_empty() {
            s.push_str("<a:p><a:endParaRPr lang=\"en-US\" dirty=\"0\"/></a:p>");
        }
    }

    fn body_pr(tb: &TextBox) -> String {
        let anchor = match tb.anchor {
            Anchor::Top => "t",
            Anchor::Middle => "ctr",
            Anchor::Bottom => "b",
        };
        format!(
            "<a:bodyPr wrap=\"{}\" lIns=\"{}\" tIns=\"{}\" rIns=\"{}\" bIns=\"{}\" anchor=\"{anchor}\" rtlCol=\"0\"><a:noAutofit/></a:bodyPr>",
            if tb.wrap { "square" } else { "none" },
            e(tb.insets[0]),
            e(tb.insets[1]),
            e(tb.insets[2]),
            e(tb.insets[3])
        )
    }

    fn shape(&mut self, sh: &Shape, s: &mut String) {
        let id = self.id();
        let xfrm = format!("<a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>", e(sh.x), e(sh.y), e(sh.w.max(0.0)), e(sh.h.max(0.0)));
        let name = esc(&sh.name);
        match &sh.content {
            Content::Text(_) | Content::None => {
                let ph = match &sh.placeholder {
                    Some(Placeholder::Title) => "<p:ph type=\"title\"/>".to_string(),
                    Some(Placeholder::CenterTitle) => "<p:ph type=\"ctrTitle\"/>".to_string(),
                    Some(Placeholder::SubTitle) => "<p:ph type=\"subTitle\" idx=\"1\"/>".to_string(),
                    Some(Placeholder::Body) => "<p:ph idx=\"1\"/>".to_string(),
                    _ => String::new(),
                };
                let locks = if ph.is_empty() { "<p:cNvSpPr txBox=\"1\"/>".to_string() } else { "<p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr>".to_string() };
                let geom = match sh.geom {
                    Geom::Ellipse => "ellipse",
                    Geom::RoundRect => "roundRect",
                    Geom::Line => "line",
                    Geom::Rect => "rect",
                };
                let fill = match sh.fill {
                    Some(c) => format!("<a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill>", hex(c)),
                    None if ph.is_empty() => "<a:noFill/>".into(),
                    None => String::new(),
                };
                let line = match sh.line {
                    Some((c, w)) => format!("<a:ln w=\"{}\"><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill></a:ln>", e(w), hex(c)),
                    None => String::new(),
                };
                let _ = write!(s, "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/>{locks}<p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr>{xfrm}<a:prstGeom prst=\"{geom}\"><a:avLst/></a:prstGeom>{fill}{line}</p:spPr>");
                if let Content::Text(tb) = &sh.content {
                    s.push_str("<p:txBody>");
                    s.push_str(&Self::body_pr(tb));
                    s.push_str("<a:lstStyle/>");
                    self.paras(tb, s);
                    s.push_str("</p:txBody>");
                }
                s.push_str("</p:sp>");
            }
            Content::Picture { key, alt } => {
                let target = match self.media_names.get(key) {
                    Some(t) => t.clone(),
                    None => {
                        let bytes = match self.media.get(key) {
                            Some(b) => b.clone(),
                            None => return,
                        };
                        let ext = crate::image::sniff(&bytes).ext();
                        let n = self.media_names.len() + 1;
                        let part = format!("ppt/media/image{n}.{ext}");
                        self.pkg.write(&part, bytes);
                        self.media_names.insert(key.clone(), part.clone());
                        part
                    }
                };
                let rid = self.rel("image", &format!("../media/{}", target.rsplit('/').next().unwrap_or("")), false);
                let _ = write!(
                    s,
                    "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"{name}\" descr=\"{}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{xfrm}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
                    esc(alt)
                );
            }
            Content::Table { cols, rows, header } => {
                let total: f32 = cols.iter().sum();
                let k = if total > 0.0 { sh.w / total } else { 1.0 };
                let _ = write!(
                    s,
                    "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr{}/><a:tblGrid>",
                    e(sh.x),
                    e(sh.y),
                    e(sh.w),
                    e(sh.h),
                    if *header { " firstRow=\"1\" bandRow=\"1\"" } else { "" }
                );
                for c in cols {
                    let _ = write!(s, "<a:gridCol w=\"{}\"/>", e(c * k));
                }
                s.push_str("</a:tblGrid>");
                for (h, cells) in rows {
                    let _ = write!(s, "<a:tr h=\"{}\">", e(*h));
                    for c in cells {
                        let span = if c.span > 1 { format!(" gridSpan=\"{}\"", c.span) } else { String::new() };
                        let merged = if c.merged { " hMerge=\"1\"" } else { "" };
                        let _ = write!(s, "<a:tc{span}{merged}><a:txBody><a:bodyPr/><a:lstStyle/>");
                        self.paras(&c.text, s);
                        let anchor = match c.text.anchor {
                            Anchor::Top => "t",
                            Anchor::Middle => "ctr",
                            Anchor::Bottom => "b",
                        };
                        let _ = write!(
                            s,
                            "</a:txBody><a:tcPr marL=\"{}\" marR=\"{}\" marT=\"{}\" marB=\"{}\" anchor=\"{anchor}\">",
                            e(c.text.insets[0]),
                            e(c.text.insets[2]),
                            e(c.text.insets[1]),
                            e(c.text.insets[3])
                        );
                        for side in ["lnL", "lnR", "lnT", "lnB"] {
                            let _ = write!(s, "<a:{side} w=\"6350\"><a:solidFill><a:srgbClr val=\"BFBFBF\"/></a:solidFill></a:{side}>");
                        }
                        match c.fill {
                            Some(f) => {
                                let _ = write!(s, "<a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill>", hex(f));
                            }
                            None => s.push_str("<a:noFill/>"),
                        }
                        s.push_str("</a:tcPr></a:tc>");
                    }
                    s.push_str("</a:tr>");
                }
                s.push_str("</a:tbl></a:graphicData></a:graphic></p:graphicFrame>");
            }
            Content::Chart(c) => {
                *self.charts += 1;
                let n = *self.charts;
                let part = format!("ppt/charts/chart{n}.xml");
                self.pkg.write(&part, chart_xml(c, Some("rId1")).into_bytes());
                self.pkg.set_content_type(&part, &format!("{CT}drawingml.chart+xml"));
                // The chart's data as an embedded workbook, so it stays editable.
                let embed = format!("ppt/embeddings/Microsoft_Excel_Worksheet{n}.xlsx");
                if let Ok(bytes) = crate::sheet::xlsx::write(&chart_workbook(c)) {
                    self.pkg.write(&embed, bytes);
                    self.pkg.ensure_default("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet");
                    self.pkg.set_rels(
                        &part,
                        &[opc::Rel {
                            id: "rId1".into(),
                            rel_type: format!("{RT_BASE}package"),
                            target: format!("../embeddings/Microsoft_Excel_Worksheet{n}.xlsx"),
                            external: false,
                        }],
                    );
                }
                let rid = self.rel("chart", &format!("../charts/chart{n}.xml"), false);
                let _ = write!(
                    s,
                    "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" r:id=\"{rid}\"/></a:graphicData></a:graphic></p:graphicFrame>",
                    e(sh.x),
                    e(sh.y),
                    e(sh.w),
                    e(sh.h)
                );
            }
        }
    }
}

fn col_letter(c: usize) -> String {
    crate::sheet::refs::col_name(c as u32)
}

/// Range in the chart's data sheet: column `col` (0-based), rows 2..=n+1.
fn data_ref(col: usize, n: usize) -> String {
    let l = col_letter(col);
    format!("Sheet1!${l}$2:${l}${}", n.max(1) + 1)
}

fn str_ref(f: &str, vals: &[String]) -> String {
    let mut s = format!("<c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val=\"{}\"/>", esc(f), vals.len());
    for (i, v) in vals.iter().enumerate() {
        let _ = write!(s, "<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(v));
    }
    s.push_str("</c:strCache></c:strRef>");
    s
}

fn num_ref(f: &str, vals: &[Option<f64>]) -> String {
    let mut s = format!("<c:numRef><c:f>{}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>", esc(f), vals.len());
    for (i, v) in vals.iter().enumerate() {
        if let Some(v) = v {
            let _ = write!(s, "<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", crate::sheet::num::number_to_text(*v));
        }
    }
    s.push_str("</c:numCache></c:numRef>");
    s
}

/// The data behind a chart as a one-sheet workbook: categories (or x
/// values) in column A, one column per series, names in row 1.
pub fn chart_workbook(c: &Chart) -> crate::sheet::Workbook {
    use crate::sheet::Value;
    let mut wb = crate::sheet::Workbook::new();
    wb.add_sheet("Sheet1");
    let sh = &mut wb.sheets[0];
    let n = c.series.iter().map(|x| x.values.len()).max().unwrap_or(0);
    for k in 0..n {
        if c.kind == Kind::Scatter {
            let x = c.xs.get(k).copied().unwrap_or((k + 1) as f64);
            sh.set_value(k as u32 + 1, 0, Value::Number(x));
        } else {
            sh.set_value(k as u32 + 1, 0, Value::Text(c.categories.get(k).cloned().unwrap_or_default()));
        }
    }
    for (i, se) in c.series.iter().enumerate() {
        sh.set_value(0, i as u32 + 1, Value::Text(se.name.clone()));
        for (k, v) in se.values.iter().enumerate() {
            if let Some(v) = v {
                sh.set_value(k as u32 + 1, i as u32 + 1, Value::Number(*v));
            }
        }
    }
    wb
}

/// A chart part. Data is referenced from the embedded workbook (when
/// `external` names its relationship) with cached values.
pub fn chart_xml(c: &Chart, external: Option<&str>) -> String {
    let mut s = format!("{HDR}<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><c:roundedCorners val=\"0\"/><c:chart>");
    if c.title.is_empty() {
        s.push_str("<c:autoTitleDeleted val=\"1\"/>");
    } else {
        let _ = write!(s, "<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz=\"1400\" b=\"1\"/></a:pPr><a:r><a:rPr lang=\"en-US\" sz=\"1400\" b=\"1\"/><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title><c:autoTitleDeleted val=\"0\"/>", esc(&c.title));
    }
    s.push_str("<c:plotArea><c:layout/>");
    let n = c.series.iter().map(|x| x.values.len()).max().unwrap_or(0);
    let mut cats = c.categories.clone();
    cats.resize(n.max(cats.len()), String::new());
    let ser = |s: &mut String, i: usize, kind: Kind| {
        let se = &c.series[i];
        let col = hex(PALETTE[i % PALETTE.len()]);
        let _ = write!(
            s,
            "<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/><c:tx>{}</c:tx>",
            str_ref(&format!("Sheet1!${}$1", col_letter(i + 1)), std::slice::from_ref(&se.name))
        );
        match kind {
            Kind::Line => {
                let _ = write!(s, "<c:spPr><a:ln w=\"28575\"><a:solidFill><a:srgbClr val=\"{col}\"/></a:solidFill></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/><c:spPr><a:solidFill><a:srgbClr val=\"{col}\"/></a:solidFill></c:spPr></c:marker>");
            }
            Kind::Scatter => {
                let _ = write!(s, "<c:spPr><a:ln><a:noFill/></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"6\"/><c:spPr><a:solidFill><a:srgbClr val=\"{col}\"/></a:solidFill></c:spPr></c:marker>");
            }
            Kind::Pie => {
                for k in 0..n {
                    let _ = write!(
                        s,
                        "<c:dPt><c:idx val=\"{k}\"/><c:bubble3D val=\"0\"/><c:spPr><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill></c:spPr></c:dPt>",
                        hex(PALETTE[k % PALETTE.len()])
                    );
                }
            }
            _ => {
                let _ = write!(s, "<c:spPr><a:solidFill><a:srgbClr val=\"{col}\"/></a:solidFill></c:spPr><c:invertIfNegative val=\"0\"/>");
            }
        }
        if kind == Kind::Scatter {
            let xs: Vec<Option<f64>> =
                if c.xs.len() >= se.values.len() { c.xs.iter().map(|x| Some(*x)).collect() } else { (1..=se.values.len()).map(|x| Some(x as f64)).collect() };
            let _ = write!(
                s,
                "<c:xVal>{}</c:xVal><c:yVal>{}</c:yVal><c:smooth val=\"0\"/>",
                num_ref(&data_ref(0, n), &xs),
                num_ref(&data_ref(i + 1, n), &se.values)
            );
        } else {
            let _ = write!(s, "<c:cat>{}</c:cat><c:val>{}</c:val>", str_ref(&data_ref(0, n), &cats[..n]), num_ref(&data_ref(i + 1, n), &se.values));
            if kind == Kind::Line {
                s.push_str("<c:smooth val=\"0\"/>");
            }
        }
        s.push_str("</c:ser>");
    };
    let axes = |s: &mut String, cat_pos: &str, val_pos: &str, scatter: bool| {
        if scatter {
            let _ = write!(s, "<c:valAx><c:axId val=\"500001\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{cat_pos}\"/><c:numFmt formatCode=\"General\" sourceLinked=\"0\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"500002\"/><c:crosses val=\"autoZero\"/><c:crossBetween val=\"midCat\"/></c:valAx>");
        } else {
            let _ = write!(s, "<c:catAx><c:axId val=\"500001\"/><c:scaling><c:orientation val=\"{}\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{cat_pos}\"/><c:numFmt formatCode=\"General\" sourceLinked=\"0\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"500002\"/><c:crosses val=\"autoZero\"/><c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>", if cat_pos == "l" { "maxMin" } else { "minMax" });
        }
        let _ = write!(s, "<c:valAx><c:axId val=\"500002\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{val_pos}\"/><c:majorGridlines><c:spPr><a:ln w=\"6350\"><a:solidFill><a:srgbClr val=\"D9D9D9\"/></a:solidFill></a:ln></c:spPr></c:majorGridlines><c:numFmt formatCode=\"General\" sourceLinked=\"0\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"500001\"/><c:crosses val=\"{}\"/><c:crossBetween val=\"between\"/></c:valAx>", if cat_pos == "l" { "max" } else { "autoZero" });
    };
    match c.kind {
        Kind::Column | Kind::Bar => {
            let dir = if c.kind == Kind::Bar { "bar" } else { "col" };
            let _ = write!(s, "<c:barChart><c:barDir val=\"{dir}\"/><c:grouping val=\"clustered\"/><c:varyColors val=\"0\"/>");
            for i in 0..c.series.len() {
                ser(&mut s, i, Kind::Column);
            }
            s.push_str("<c:gapWidth val=\"80\"/><c:axId val=\"500001\"/><c:axId val=\"500002\"/></c:barChart>");
            if c.kind == Kind::Bar {
                axes(&mut s, "l", "b", false);
            } else {
                axes(&mut s, "b", "l", false);
            }
        }
        Kind::Line => {
            s.push_str("<c:lineChart><c:grouping val=\"standard\"/><c:varyColors val=\"0\"/>");
            for i in 0..c.series.len() {
                ser(&mut s, i, Kind::Line);
            }
            s.push_str("<c:marker val=\"1\"/><c:axId val=\"500001\"/><c:axId val=\"500002\"/></c:lineChart>");
            axes(&mut s, "b", "l", false);
        }
        Kind::Scatter => {
            s.push_str("<c:scatterChart><c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>");
            for i in 0..c.series.len() {
                ser(&mut s, i, Kind::Scatter);
            }
            s.push_str("<c:axId val=\"500001\"/><c:axId val=\"500002\"/></c:scatterChart>");
            axes(&mut s, "b", "l", true);
        }
        Kind::Pie => {
            s.push_str("<c:pieChart><c:varyColors val=\"1\"/>");
            if !c.series.is_empty() {
                ser(&mut s, 0, Kind::Pie);
            }
            s.push_str("<c:firstSliceAng val=\"0\"/></c:pieChart>");
        }
    }
    s.push_str("</c:plotArea>");
    if c.series.len() > 1 || c.kind == Kind::Pie {
        s.push_str("<c:legend><c:legendPos val=\"b\"/><c:overlay val=\"0\"/></c:legend>");
    }
    s.push_str("<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart>");
    if let Some(rid) = external {
        let _ = write!(s, "<c:externalData r:id=\"{rid}\"><c:autoUpdate val=\"0\"/></c:externalData>");
    }
    s.push_str("</c:chartSpace>");
    s
}

fn notes_master_xml() -> String {
    format!(
        "{HDR}<p:notesMaster {NS}><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree>{TREE_START}<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\" idx=\"2\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"685800\" y=\"1143000\"/><a:ext cx=\"5486400\" cy=\"3086100\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" sz=\"quarter\" idx=\"3\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"685800\" y=\"4400550\"/><a:ext cx=\"5486400\" cy=\"3600450\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Notes</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:notesStyle><a:lvl1pPr marL=\"0\" algn=\"l\"><a:defRPr sz=\"1200\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl1pPr></p:notesStyle></p:notesMaster>"
    )
}

fn notes_xml(text: &str) -> String {
    let mut paras = String::new();
    for line in text.split('\n') {
        if line.is_empty() {
            paras.push_str("<a:p><a:endParaRPr lang=\"en-US\" dirty=\"0\"/></a:p>");
        } else {
            let _ = write!(paras, "<a:p><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>", esc(line));
        }
    }
    format!(
        "{HDR}<p:notes {NS}><p:cSld><p:spTree>{TREE_START}<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{paras}</p:txBody></p:sp></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>"
    )
}

pub fn write(deck: &Deck) -> Result<Vec<u8>> {
    let mut pkg = Package::new();
    pkg.ensure_default("png", "image/png");
    pkg.ensure_default("jpeg", "image/jpeg");
    pkg.ensure_default("jpg", "image/jpeg");
    pkg.ensure_default("gif", "image/gif");
    let main = "ppt/presentation.xml";
    pkg.add_rel("", opc::RT_OFFICE_DOC, main, false);
    pkg.add_rel("", opc::RT_CORE, "docProps/core.xml", false);
    pkg.add_rel("", &format!("{RT_BASE}extended-properties"), "docProps/app.xml", false);
    pkg.write("docProps/core.xml", opc::core_props_xml(&deck.title, ""));
    pkg.set_content_type("docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml");
    pkg.write(
        "docProps/app.xml",
        format!("{HDR}<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>tinyoffice</Application><Slides>{}</Slides></Properties>", deck.slides.len()).into_bytes(),
    );
    pkg.set_content_type("docProps/app.xml", &format!("{CT}extended-properties+xml"));
    let (w, h) = (deck.width.max(72.0), deck.height.max(72.0));
    // Master, layouts, theme.
    pkg.write("ppt/slideMasters/slideMaster1.xml", master_xml(w, h).into_bytes());
    pkg.set_content_type("ppt/slideMasters/slideMaster1.xml", &format!("{CT}presentationml.slideMaster+xml"));
    let mut mrels = Vec::new();
    for (i, kind) in ["title", "obj", "blank"].iter().enumerate() {
        let part = format!("ppt/slideLayouts/slideLayout{}.xml", i + 1);
        pkg.write(&part, layout_xml(kind, w, h).into_bytes());
        pkg.set_content_type(&part, &format!("{CT}presentationml.slideLayout+xml"));
        pkg.set_rels(
            &part,
            &[opc::Rel { id: "rId1".into(), rel_type: format!("{RT_BASE}slideMaster"), target: "../slideMasters/slideMaster1.xml".into(), external: false }],
        );
        mrels.push(opc::Rel {
            id: format!("rId{}", i + 1),
            rel_type: format!("{RT_BASE}slideLayout"),
            target: format!("../slideLayouts/slideLayout{}.xml", i + 1),
            external: false,
        });
    }
    mrels.push(opc::Rel { id: "rId4".into(), rel_type: format!("{RT_BASE}theme"), target: "../theme/theme1.xml".into(), external: false });
    pkg.set_rels("ppt/slideMasters/slideMaster1.xml", &mrels);
    pkg.write("ppt/theme/theme1.xml", theme_xml().into_bytes());
    pkg.set_content_type("ppt/theme/theme1.xml", &format!("{CT}theme+xml"));
    let has_notes = deck.slides.iter().any(|s| !s.notes.trim().is_empty());
    let mut prels: Vec<opc::Rel> =
        vec![opc::Rel { id: "rId1".into(), rel_type: format!("{RT_BASE}slideMaster"), target: "slideMasters/slideMaster1.xml".into(), external: false }];
    if has_notes {
        pkg.write("ppt/notesMasters/notesMaster1.xml", notes_master_xml().into_bytes());
        pkg.set_content_type("ppt/notesMasters/notesMaster1.xml", &format!("{CT}presentationml.notesMaster+xml"));
        pkg.write("ppt/theme/theme2.xml", theme_xml().into_bytes());
        pkg.set_content_type("ppt/theme/theme2.xml", &format!("{CT}theme+xml"));
        pkg.set_rels(
            "ppt/notesMasters/notesMaster1.xml",
            &[opc::Rel { id: "rId1".into(), rel_type: format!("{RT_BASE}theme"), target: "../theme/theme2.xml".into(), external: false }],
        );
    }
    let mut charts = 0usize;
    let mut media_names = BTreeMap::new();
    let mut sld_ids = String::new();
    for (i, sl) in deck.slides.iter().enumerate() {
        let n = i + 1;
        let part = format!("ppt/slides/slide{n}.xml");
        let is_title = sl.shapes.iter().any(|s| s.placeholder == Some(Placeholder::CenterTitle));
        let layout = if is_title {
            1
        } else if sl.shapes.iter().any(|s| s.placeholder.is_some()) {
            2
        } else {
            3
        };
        let mut sw = SlideW { rels: Vec::new(), next_id: 1, pkg: &mut pkg, charts: &mut charts, media_names: &mut media_names, media: &deck.media };
        sw.rel("slideLayout", &format!("../slideLayouts/slideLayout{layout}.xml"), false);
        let mut s = format!("{HDR}<p:sld {NS}><p:cSld>");
        if let Some(bg) = sl.background {
            let _ = write!(s, "<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>", hex(bg));
        }
        s.push_str("<p:spTree>");
        s.push_str(TREE_START);
        for sh in &sl.shapes {
            sw.shape(sh, &mut s);
        }
        s.push_str("</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>");
        if !sl.notes.trim().is_empty() {
            let np = format!("ppt/notesSlides/notesSlide{n}.xml");
            sw.rel("notesSlide", &format!("../notesSlides/notesSlide{n}.xml"), false);
            let rels = vec![
                opc::Rel { id: "rId1".into(), rel_type: format!("{RT_BASE}notesMaster"), target: "../notesMasters/notesMaster1.xml".into(), external: false },
                opc::Rel { id: "rId2".into(), rel_type: format!("{RT_BASE}slide"), target: format!("../slides/slide{n}.xml"), external: false },
            ];
            sw.pkg.write(&np, notes_xml(sl.notes.trim()).into_bytes());
            sw.pkg.set_content_type(&np, &format!("{CT}presentationml.notesSlide+xml"));
            sw.pkg.set_rels(&np, &rels);
        }
        let rels = std::mem::take(&mut sw.rels);
        pkg.write(&part, s.into_bytes());
        pkg.set_content_type(&part, &format!("{CT}presentationml.slide+xml"));
        pkg.set_rels(&part, &rels);
        let rid = format!("rId{}", prels.len() + 1);
        prels.push(opc::Rel { id: rid.clone(), rel_type: format!("{RT_BASE}slide"), target: format!("slides/slide{n}.xml"), external: false });
        let _ = write!(sld_ids, "<p:sldId id=\"{}\" r:id=\"{rid}\"/>", 255 + n);
    }
    let mut notes_ids = String::new();
    if has_notes {
        let rid = format!("rId{}", prels.len() + 1);
        prels.push(opc::Rel { id: rid.clone(), rel_type: format!("{RT_BASE}notesMaster"), target: "notesMasters/notesMaster1.xml".into(), external: false });
        notes_ids = format!("<p:notesMasterIdLst><p:notesMasterId r:id=\"{rid}\"/></p:notesMasterIdLst>");
    }
    for (kind, target, ct, body) in [
        ("presProps", "presProps.xml", "presentationml.presProps+xml", format!("{HDR}<p:presentationPr {NS}/>")),
        (
            "tableStyles",
            "tableStyles.xml",
            "presentationml.tableStyles+xml",
            format!("{HDR}<a:tblStyleLst xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" def=\"{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}\"/>"),
        ),
        ("theme", "theme/theme1.xml", "", String::new()),
    ] {
        let rid = format!("rId{}", prels.len() + 1);
        prels.push(opc::Rel { id: rid, rel_type: format!("{RT_BASE}{kind}"), target: target.into(), external: false });
        if !body.is_empty() {
            let part = format!("ppt/{target}");
            pkg.write(&part, body.into_bytes());
            pkg.set_content_type(&part, &format!("{CT}{ct}"));
        }
    }
    let pres = format!(
        "{HDR}<p:presentation {NS} saveSubsetFonts=\"1\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>{notes_ids}<p:sldIdLst>{sld_ids}</p:sldIdLst><p:sldSz cx=\"{}\" cy=\"{}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/><p:defaultTextStyle><a:lvl1pPr marL=\"0\" algn=\"l\"><a:defRPr sz=\"1800\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl1pPr></p:defaultTextStyle></p:presentation>",
        e(w),
        e(h)
    );
    pkg.write(main, pres.into_bytes());
    pkg.set_content_type(main, &format!("{CT}presentationml.presentation.main+xml"));
    pkg.set_rels(main, &prels);
    Ok(pkg.save())
}
