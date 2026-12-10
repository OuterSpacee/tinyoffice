//! Structural slide edits on an existing deck: add, delete, duplicate and
//! move slides. Only `presentation.xml`, its relationships and the slide
//! parts involved change; every other part is kept byte for byte.

use crate::docx::edit::EditReport;
use crate::opc::{self, Package, RT_BASE};
use crate::xml::{esc, Document, Element, Node, NS_A, NS_P, NS_R};
use crate::{Error, Result};

/// A structural slide edit. Slide numbers count from 1 in the current
/// order (after the edits before it).
#[derive(Clone, Debug, PartialEq)]
pub enum SlideOp {
    /// Add a slide built on a layout of the deck (`layout`: its name, such
    /// as "Title and Content"; default: a title-and-content layout).
    Add {
        at: Option<usize>,
        title: String,
        body: Vec<String>,
        layout: Option<String>,
    },
    Delete(usize),
    /// Copy a slide (with its notes and charts); the copy goes right after
    /// it unless `to` says where.
    Duplicate {
        slide: usize,
        to: Option<usize>,
    },
    Move {
        slide: usize,
        to: usize,
    },
}

const CT_SLIDE: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";

fn find_local_mut<'a>(e: &'a mut Element, local: &str) -> Option<&'a mut Element> {
    if e.local() == local {
        return Some(e);
    }
    for c in e.elements_mut() {
        if let Some(f) = find_local_mut(c, local) {
            return Some(f);
        }
    }
    None
}

fn sld_list(pres: &mut Document) -> Result<&mut Element> {
    if pres.root.child(NS_P, "sldIdLst").is_none() {
        // The list goes right after the slide master list.
        let pos = pres.root.children.iter().position(|n| matches!(n, Node::Element(e) if matches!(e.local(), "sldSz" | "notesSz" | "smartTags" | "embeddedFontLst" | "custShowLst" | "photoAlbum" | "custDataLst" | "kinsoku" | "defaultTextStyle" | "modifyVerifier" | "extLst"))).unwrap_or(pres.root.children.len());
        let p = pres.root.prefix_for(NS_P).unwrap_or_else(|| "p".into());
        let name = if p.is_empty() { "sldIdLst".to_string() } else { format!("{p}:sldIdLst") };
        pres.root.children.insert(pos, Node::Element(Element::new_ns(&name, NS_P)));
    }
    pres.root.child_mut(NS_P, "sldIdLst").ok_or_else(|| Error::new("pptx: no slide list"))
}

/// (slide id, relationship id) in presentation order.
fn entries(list: &Element) -> Vec<(String, String)> {
    list.children_named(NS_P, "sldId").map(|s| (s.attr("id").unwrap_or("").to_string(), s.attr_ns(NS_R, "id").unwrap_or("").to_string())).collect()
}

fn element_positions(list: &Element) -> Vec<usize> {
    list.children.iter().enumerate().filter(|(_, n)| matches!(n, Node::Element(e) if e.is(NS_P, "sldId"))).map(|(i, _)| i).collect()
}

fn check(n: usize, count: usize) -> Result<usize> {
    if n == 0 || n > count {
        return Err(Error::new(format!("no slide {n} (the deck has {count})")));
    }
    Ok(n - 1)
}

/// Build a `p:sldId` element for a new slide, copying the prefixes of an
/// existing one when there is one.
fn new_sld_id(root: &Element, like: Option<&Element>, id: u32, rid: &str) -> Element {
    match like {
        Some(l) => {
            let mut e = l.clone();
            e.set_attr("id", &id.to_string());
            if let Some(a) = e.attrs.iter_mut().find(|a| a.ns.as_deref() == Some(NS_R) && crate::xml::local(&a.name) == "id") {
                a.value = rid.to_string();
            }
            e.children.clear();
            e
        }
        None => {
            let p = root.prefix_for(NS_P).unwrap_or_default();
            let r = root.prefix_for(NS_R).unwrap_or_else(|| "r".into());
            let mut e = Element::new_ns(&if p.is_empty() { "sldId".into() } else { format!("{p}:sldId") }, NS_P);
            e.set_attr("id", &id.to_string());
            e.attrs.push(crate::xml::Attr { name: format!("{r}:id"), ns: Some(NS_R.into()), value: rid.to_string() });
            e
        }
    }
}

/// Insert `el` as the `pos`-th slide (0-based) of the list.
fn insert_at(list: &mut Element, pos: usize, el: Element) {
    let ps = element_positions(list);
    let i = match ps.get(pos) {
        Some(&i) => i,
        None => ps.last().map_or(list.children.len(), |&i| i + 1),
    };
    list.children.insert(i, Node::Element(el));
}

/// Keep PowerPoint's sections (extLst `p14:sectionLst`) in step with the
/// slide order: drop removed slides, put `placed` in its neighbour's
/// section, and list each section's slides in presentation order.
fn fix_sections(pres: &mut Document, placed: Option<&str>) {
    let order: Vec<String> = pres.root.child(NS_P, "sldIdLst").map(|l| entries(l).into_iter().map(|e| e.0).collect()).unwrap_or_default();
    let Some(sl) = find_local_mut(&mut pres.root, "sectionLst") else { return };
    let mut sections: Vec<Vec<String>> = Vec::new();
    let mut like: Option<Element> = None;
    for s in sl.elements().filter(|e| e.local() == "section") {
        let mut ids = Vec::new();
        for l in s.elements().filter(|e| e.local() == "sldIdLst") {
            for i in l.elements().filter(|e| e.local() == "sldId") {
                if like.is_none() {
                    like = Some(i.clone());
                }
                ids.push(i.attr("id").unwrap_or("").to_string());
            }
        }
        sections.push(ids);
    }
    if sections.is_empty() {
        return;
    }
    for s in sections.iter_mut() {
        s.retain(|i| order.contains(i) && Some(i.as_str()) != placed);
    }
    if let Some(p) = placed {
        let at = order.iter().position(|i| i == p).unwrap_or(0);
        let neighbour = if at > 0 { order.get(at - 1) } else { order.get(1) };
        let si = neighbour.and_then(|n| sections.iter().position(|s| s.contains(n))).unwrap_or(0);
        sections[si].push(p.to_string());
    }
    for s in sections.iter_mut() {
        s.sort_by_key(|i| order.iter().position(|o| o == i));
    }
    for (k, s) in sl.elements_mut().filter(|e| e.local() == "section").enumerate() {
        let ids = &sections[k];
        let Some(l) = s.elements_mut().find(|e| e.local() == "sldIdLst") else { continue };
        let template = like.clone().unwrap_or_else(|| {
            let p = crate::xml::prefix(&l.name).to_string();
            Element { name: if p.is_empty() { "sldId".into() } else { format!("{p}:sldId") }, ns: l.ns.clone(), attrs: Vec::new(), children: Vec::new() }
        });
        l.children = ids
            .iter()
            .map(|i| {
                let mut e = template.clone();
                e.set_attr("id", i);
                Node::Element(e)
            })
            .collect();
    }
}

/// Remove references to slide `rid` from custom shows.
fn drop_from_custom_shows(pres: &mut Document, rid: &str) {
    if let Some(cl) = pres.root.child_mut(NS_P, "custShowLst") {
        for cs in cl.elements_mut() {
            if let Some(l) = cs.child_mut(NS_P, "sldLst") {
                l.children.retain(|n| !matches!(n, Node::Element(e) if e.attr_ns(NS_R, "id") == Some(rid)));
            }
        }
    }
}

fn copy_part(pkg: &mut Package, from: &str, to: &str) -> Result<()> {
    let data = pkg.read(from)?;
    pkg.write(to, data);
    if let Some(ct) = pkg.content_type(from).map(String::from) {
        pkg.set_content_type(to, &ct);
    }
    Ok(())
}

/// Name for a copy of `part` in the same folder (`slide7.xml` -> `slideN.xml`).
fn copy_name(pkg: &Package, part: &str) -> String {
    let dir = opc::part_dir(part);
    let file = &part[dir.len()..].trim_start_matches('/');
    let stem = file.rsplit_once('.').map_or(*file, |s| s.0).trim_end_matches(|c: char| c.is_ascii_digit());
    let ext = file.rsplit_once('.').map_or("xml", |s| s.1);
    pkg.unique_name(&format!("{dir}/{stem}"), ext)
}

fn max_id(list: &Element) -> u32 {
    entries(list).iter().filter_map(|e| e.0.parse::<u32>().ok()).max().unwrap_or(255).max(255)
}

/// Apply one slide edit to the package (its main part is `main`).
pub fn apply(pkg: &mut Package, main: &str, op: &SlideOp, report: &mut EditReport) -> Result<()> {
    let mut pres = pkg.read_xml(main)?;
    let count = entries(sld_list(&mut pres)?).len();
    match op {
        SlideOp::Move { slide, to } => {
            let from = check(*slide, count)?;
            let to = check(*to, count)?;
            let list = sld_list(&mut pres)?;
            let ps = element_positions(list);
            let el = list.children.remove(ps[from]);
            let id = match &el {
                Node::Element(e) => e.attr("id").unwrap_or("").to_string(),
                _ => String::new(),
            };
            let el = match el {
                Node::Element(e) => e,
                _ => unreachable!(),
            };
            insert_at(list, to, el);
            fix_sections(&mut pres, Some(&id));
            report.changes.push(format!("moved slide {slide} to position {}", to + 1));
        }
        SlideOp::Delete(n) => {
            let i = check(*n, count)?;
            let list = sld_list(&mut pres)?;
            let ps = element_positions(list);
            let (_, rid) = entries(list)[i].clone();
            list.children.remove(ps[i]);
            drop_from_custom_shows(&mut pres, &rid);
            fix_sections(&mut pres, None);
            if let Some(part) = pkg.rel_target(main, &rid) {
                // Its notes slide belongs to it alone.
                if let Some(notes) = pkg.rel_by_kind(&part, "notesSlide") {
                    pkg.remove(&opc::rels_name(&notes));
                    pkg.remove(&notes);
                }
                pkg.remove(&opc::rels_name(&part));
                pkg.remove(&part);
                unlink_slide(pkg, main, &part)?;
            }
            let rels: Vec<_> = pkg.rels(main).into_iter().filter(|r| r.id != rid).collect();
            pkg.set_rels(main, &rels);
            report.changes.push(format!("deleted slide {n}"));
        }
        SlideOp::Duplicate { slide, to } => {
            let i = check(*slide, count)?;
            let (_, rid) = entries(sld_list(&mut pres)?)[i].clone();
            let part = pkg.rel_target(main, &rid).ok_or_else(|| Error::new(format!("slide {slide} has no part")))?;
            let rel_type = pkg.rels(main).into_iter().find(|r| r.id == rid).map(|r| r.rel_type).unwrap_or_else(|| format!("{RT_BASE}slide"));
            let new_part = copy_name(pkg, &part);
            copy_part(pkg, &part, &new_part)?;
            let mut rels = Vec::new();
            for mut r in pkg.rels(&part) {
                if r.external {
                    rels.push(r);
                    continue;
                }
                match r.kind() {
                    // Comments stay with the original slide.
                    "comments" => continue,
                    "notesSlide" | "chart" => {
                        let target = opc::resolve_target(&part, &r.target);
                        let copy = copy_name(pkg, &target);
                        copy_part(pkg, &target, &copy)?;
                        let mut sub = pkg.rels(&target);
                        for s in sub.iter_mut().filter(|s| !s.external) {
                            match s.kind() {
                                "slide" => s.target = opc::relative_target(&copy, &new_part),
                                // A chart's data workbook is copied with it.
                                "package" | "oleObject" => {
                                    let data = opc::resolve_target(&target, &s.target);
                                    let dcopy = copy_name(pkg, &data);
                                    copy_part(pkg, &data, &dcopy)?;
                                    s.target = opc::relative_target(&copy, &dcopy);
                                }
                                _ => {}
                            }
                        }
                        if !sub.is_empty() {
                            pkg.set_rels(&copy, &sub);
                        }
                        r.target = opc::relative_target(&new_part, &copy);
                    }
                    _ => {}
                }
                rels.push(r);
            }
            if !rels.is_empty() {
                pkg.set_rels(&new_part, &rels);
            }
            let new_rid = pkg.add_rel(main, &rel_type, &opc::relative_target(main, &new_part), false);
            let list = sld_list(&mut pres)?;
            let id = max_id(list) + 1;
            let like = list.children_named(NS_P, "sldId").nth(i).cloned();
            let el = new_sld_id(&pres.root, like.as_ref(), id, &new_rid);
            let pos = match to {
                Some(t) => check(*t, count + 1)?,
                None => i + 1,
            };
            insert_at(sld_list(&mut pres)?, pos, el);
            fix_sections(&mut pres, Some(&id.to_string()));
            report.changes.push(format!("duplicated slide {slide} as slide {}", pos + 1));
        }
        SlideOp::Add { at, title, body, layout } => {
            let pos = match at {
                Some(t) => check(*t, count + 1)?,
                None => count,
            };
            let lay = pick_layout(pkg, main, &pres, layout.as_deref(), !body.is_empty())?;
            let new_part = pkg.unique_name("ppt/slides/slide", "xml");
            let (w, h) = pres.root.child(NS_P, "sldSz").map_or((9144000, 6858000), |s| {
                (s.attr("cx").and_then(|v| v.parse().ok()).unwrap_or(9144000), s.attr("cy").and_then(|v| v.parse().ok()).unwrap_or(6858000))
            });
            pkg.write(&new_part, slide_xml(&lay, title, body, w, h).into_bytes());
            pkg.set_content_type(&new_part, CT_SLIDE);
            pkg.add_rel(&new_part, &format!("{RT_BASE}slideLayout"), &opc::relative_target(&new_part, &lay.part), false);
            let new_rid = pkg.add_rel(main, &format!("{RT_BASE}slide"), &opc::relative_target(main, &new_part), false);
            let list = sld_list(&mut pres)?;
            let id = max_id(list) + 1;
            let like = list.children_named(NS_P, "sldId").next().cloned();
            let el = new_sld_id(&pres.root, like.as_ref(), id, &new_rid);
            insert_at(sld_list(&mut pres)?, pos, el);
            fix_sections(&mut pres, Some(&id.to_string()));
            report.changes.push(format!("added slide {} ({})", pos + 1, lay.name));
        }
    }
    pkg.write_xml(main, &pres);
    Ok(())
}

/// After deleting slide `part`, drop links to it from the other slides
/// (a relationship to a missing part makes the file invalid).
fn unlink_slide(pkg: &mut Package, main: &str, part: &str) -> Result<()> {
    let others: Vec<String> = pkg
        .rels(main)
        .into_iter()
        .filter(|r| r.kind() == "slide" && !r.external)
        .map(|r| opc::resolve_target(main, &r.target))
        .filter(|p| p != part && pkg.has(p))
        .collect();
    for o in others {
        let rels = pkg.rels(&o);
        let dead: Vec<String> =
            rels.iter().filter(|r| !r.external && r.kind() == "slide" && opc::resolve_target(&o, &r.target) == part).map(|r| r.id.clone()).collect();
        if dead.is_empty() {
            continue;
        }
        let mut doc = pkg.read_xml(&o)?;
        strip_links(&mut doc.root, &dead);
        pkg.write_xml(&o, &doc);
        let keep: Vec<_> = rels.into_iter().filter(|r| !dead.contains(&r.id)).collect();
        pkg.set_rels(&o, &keep);
    }
    Ok(())
}

fn strip_links(e: &mut Element, dead: &[String]) {
    e.children.retain(|n| !matches!(n, Node::Element(c) if matches!(c.local(), "hlinkClick" | "hlinkHover") && c.attr_ns(NS_R, "id").is_some_and(|r| dead.iter().any(|d| d == r))));
    for c in e.elements_mut() {
        strip_links(c, dead);
    }
}

struct Layout {
    part: String,
    name: String,
    /// Placeholder (type, idx) for the title and the body text.
    title: Option<(String, Option<String>)>,
    body: Option<(String, Option<String>)>,
}

fn read_layout(pkg: &Package, part: &str) -> Option<(Layout, String)> {
    let d = pkg.read_xml(part).ok()?;
    let ty = d.root.attr("type").unwrap_or("cust").to_string();
    let name = d.root.child(NS_P, "cSld").and_then(|c| c.attr("name")).unwrap_or(&ty).to_string();
    let mut title = None;
    let mut body = None;
    let mut sub = None;
    if let Some(tree) = d.root.child(NS_P, "cSld").and_then(|c| c.child(NS_P, "spTree")) {
        for sp in tree.children_named(NS_P, "sp") {
            let ph = match sp.child(NS_P, "nvSpPr").and_then(|n| n.child(NS_P, "nvPr")).and_then(|n| n.child(NS_P, "ph")) {
                Some(p) => p,
                None => continue,
            };
            let t = ph.attr("type").unwrap_or("obj").to_string();
            let idx = ph.attr("idx").map(String::from);
            match t.as_str() {
                "title" | "ctrTitle" if title.is_none() => title = Some((t, idx)),
                "body" | "obj" if body.is_none() => body = Some((t, idx)),
                "subTitle" if sub.is_none() => sub = Some((t, idx)),
                _ => {}
            }
        }
    }
    Some((Layout { part: part.to_string(), name, title, body: body.or(sub) }, ty))
}

fn pick_layout(pkg: &Package, main: &str, pres: &Document, want: Option<&str>, has_body: bool) -> Result<Layout> {
    let mut layouts = Vec::new();
    for m in pkg.rels(main).into_iter().filter(|r| r.kind() == "slideMaster" && !r.external) {
        let mp = opc::resolve_target(main, &m.target);
        for l in pkg.rels(&mp).into_iter().filter(|r| r.kind() == "slideLayout" && !r.external) {
            if let Some(x) = read_layout(pkg, &opc::resolve_target(&mp, &l.target)) {
                layouts.push(x);
            }
        }
    }
    if let Some(w) = want {
        return layouts
            .into_iter()
            .find(|(l, t)| l.name.eq_ignore_ascii_case(w) || t.eq_ignore_ascii_case(w))
            .map(|x| x.0)
            .ok_or_else(|| Error::new(format!("the deck has no layout named {w:?}")));
    }
    let prefs: &[&str] = if has_body { &["obj", "tx", "twoObj"] } else { &["titleOnly", "title", "obj"] };
    for p in prefs {
        if let Some(i) = layouts.iter().position(|(_, t)| t == p) {
            return Ok(layouts.swap_remove(i).0);
        }
    }
    // The layout of the last slide, then any layout.
    let last = pres
        .root
        .child(NS_P, "sldIdLst")
        .and_then(|l| l.children_named(NS_P, "sldId").last())
        .and_then(|s| s.attr_ns(NS_R, "id"))
        .and_then(|r| pkg.rel_target(main, r))
        .and_then(|p| pkg.rel_by_kind(&p, "slideLayout"));
    if let Some(i) = last.and_then(|lp| layouts.iter().position(|(l, _)| l.part == lp)) {
        return Ok(layouts.swap_remove(i).0);
    }
    layouts.into_iter().next().map(|x| x.0).ok_or_else(|| Error::new("the deck has no slide layouts to build a slide on"))
}

fn paras(lines: &[String], bullets: bool) -> String {
    let mut s = String::new();
    for l in lines {
        let trimmed = l.trim_start();
        let lvl = (l.len() - trimmed.len()) / 2;
        let text = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")).unwrap_or(trimmed);
        s.push_str("<a:p>");
        if bullets {
            let indent = 342900 + 342900 * lvl as u32;
            s.push_str(&format!("<a:pPr marL=\"{indent}\" indent=\"-342900\"><a:buFont typeface=\"Arial\"/><a:buChar char=\"&#8226;\"/></a:pPr>"));
        } else if lvl > 0 {
            s.push_str(&format!("<a:pPr lvl=\"{}\"/>", lvl.min(8)));
        }
        if text.is_empty() {
            s.push_str("<a:endParaRPr lang=\"en-US\" dirty=\"0\"/>");
        } else {
            s.push_str(&format!("<a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>{}</a:t></a:r>", esc(text)));
        }
        s.push_str("</a:p>");
    }
    if s.is_empty() {
        s.push_str("<a:p><a:endParaRPr lang=\"en-US\" dirty=\"0\"/></a:p>");
    }
    s
}

fn ph_xml(ph: &(String, Option<String>)) -> String {
    let mut s = String::from("<p:ph");
    if ph.0 != "obj" {
        s.push_str(&format!(" type=\"{}\"", ph.0));
    }
    if let Some(i) = &ph.1 {
        s.push_str(&format!(" idx=\"{}\"", esc(i)));
    }
    s.push_str("/>");
    s
}

/// A slide on layout `lay`: the title and body go in the layout's
/// placeholders (so they take its position and style), or in plain text
/// boxes when the layout has no such placeholder.
fn slide_xml(lay: &Layout, title: &str, body: &[String], w: i64, h: i64) -> String {
    let mut shapes = String::new();
    let mut id = 2;
    let mut add = |name: &str, ph: Option<&(String, Option<String>)>, frame: (i64, i64, i64, i64), text: String| {
        let (nv, sp_pr) = match ph {
            Some(p) => (format!("<p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr>{}</p:nvPr>", ph_xml(p)), "<p:spPr/>".to_string()),
            None => (
                "<p:cNvSpPr txBox=\"1\"/><p:nvPr/>".to_string(),
                format!("<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>", frame.0, frame.1, frame.2, frame.3),
            ),
        };
        let body_pr = if ph.is_some() { "<a:bodyPr/>" } else { "<a:bodyPr wrap=\"square\"><a:normAutofit/></a:bodyPr>" };
        shapes.push_str(&format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{} {}\"/>{nv}</p:nvSpPr>{sp_pr}<p:txBody>{body_pr}<a:lstStyle/>{text}</p:txBody></p:sp>",
            name,
            id - 1
        ));
        id += 1;
    };
    if !title.is_empty() || lay.title.is_some() {
        let text = if lay.title.is_some() {
            paras(&[title.to_string()], false)
        } else {
            format!("<a:p><a:r><a:rPr lang=\"en-US\" sz=\"3200\" b=\"1\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>", esc(title))
        };
        add("Title", lay.title.as_ref(), (w / 20, h / 20, w * 9 / 10, h * 3 / 20), text);
    }
    if !body.is_empty() {
        add("Content", lay.body.as_ref(), (w / 20, h * 22 / 100, w * 9 / 10, h * 7 / 10), paras(body, lay.body.is_none()));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<p:sld xmlns:a=\"{NS_A}\" xmlns:r=\"{NS_R}\" xmlns:p=\"{NS_P}\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    )
}
