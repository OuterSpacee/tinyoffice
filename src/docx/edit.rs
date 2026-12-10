//! In-place editing of .docx files.
//!
//! Edits work on the original XML of the parts they touch; every other part
//! of the package is copied byte for byte. Text replacement handles matches
//! that span several runs and keeps the formatting of the run where the match
//! starts.

use super::md_parse;
use crate::json::Json;
use crate::opc::{self, Package};
use crate::xml::{Attr, Document, Element, Node, NS_A, NS_W};
use crate::Error;

#[derive(Clone, Debug, PartialEq)]
pub enum Anchor {
    /// Paragraph number in document order (0-based, table cells included),
    /// as listed by `inspect`.
    Index(usize),
    /// First paragraph whose text contains this string.
    Contains(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum EditOp {
    Replace {
        find: String,
        replace: String,
    },
    /// Fill `{{key}}` placeholders. Arrays of objects repeat the table row
    /// that mentions `{{array.field}}`.
    Fill(Json),
    InsertParagraph {
        anchor: Anchor,
        after: bool,
        text: String,
        style: Option<String>,
    },
    DeleteParagraph(Anchor),
    /// Append a row to table `table` (document order), copying the
    /// formatting of row `like` (default: the last row).
    InsertRow {
        table: usize,
        like: Option<usize>,
        cells: Vec<String>,
    },
    DeleteRow {
        table: usize,
        row: usize,
    },
    SetCell {
        table: usize,
        row: usize,
        col: usize,
        text: String,
    },
    /// Presentations only: add, delete, duplicate or move a slide.
    Slide(crate::pptx::slides::SlideOp),
}

#[derive(Clone, Debug, Default)]
pub struct EditReport {
    pub changes: Vec<String>,
    /// Placeholders left unfilled because the data had no value for them.
    pub missing: Vec<String>,
}

fn w(local: &str) -> Element {
    Element::new_ns(&format!("w:{local}"), NS_W)
}

/// WordprocessingML element, or the DrawingML element with the same role
/// (`a:p`, `a:r`, `a:t`, `a:tbl`, `a:tr`), so text editing works for
/// slides too.
fn is_w(e: &Element, local: &str) -> bool {
    e.is(NS_W, local) || (e.is(NS_A, local) && matches!(local, "p" | "r" | "t" | "tbl" | "tr" | "tc"))
}

/// Paths (child-index lists) to every `w:p` under `root`, in document order.
fn para_paths(root: &Element) -> Vec<Vec<usize>> {
    fn walk(e: &Element, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        for (i, c) in e.children.iter().enumerate() {
            if let Node::Element(ce) = c {
                path.push(i);
                if is_w(ce, "p") {
                    out.push(path.clone());
                } else if !is_w(ce, "txbxContent") {
                    walk(ce, path, out);
                }
                path.pop();
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut Vec::new(), &mut out);
    out
}

fn table_paths(root: &Element) -> Vec<Vec<usize>> {
    fn walk(e: &Element, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        for (i, c) in e.children.iter().enumerate() {
            if let Node::Element(ce) = c {
                path.push(i);
                if is_w(ce, "tbl") {
                    out.push(path.clone());
                }
                walk(ce, path, out);
                path.pop();
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut Vec::new(), &mut out);
    out
}

fn at_mut<'a>(root: &'a mut Element, path: &[usize]) -> Option<&'a mut Element> {
    let mut cur = root;
    for &i in path {
        cur = match cur.children.get_mut(i) {
            Some(Node::Element(e)) => e,
            _ => return None,
        };
    }
    Some(cur)
}

fn at<'a>(root: &'a Element, path: &[usize]) -> Option<&'a Element> {
    let mut cur = root;
    for &i in path {
        cur = match cur.children.get(i) {
            Some(Node::Element(e)) => e,
            _ => return None,
        };
    }
    Some(cur)
}

/// Visible text pieces of a paragraph: (path relative to the paragraph to a `w:t`, text).
fn text_atoms(p: &Element) -> Vec<(Vec<usize>, String)> {
    fn walk(e: &Element, path: &mut Vec<usize>, out: &mut Vec<(Vec<usize>, String)>) {
        for (i, c) in e.children.iter().enumerate() {
            if let Node::Element(ce) = c {
                let ns = ce.ns.as_deref();
                if ns != Some(NS_W) && ns != Some(NS_A) {
                    continue;
                }
                path.push(i);
                match ce.local() {
                    "t" => out.push((path.clone(), ce.text())),
                    "r" | "hyperlink" | "ins" | "smartTag" | "sdt" | "sdtContent" | "fldSimple" | "customXml" | "moveTo" | "fld" => walk(ce, path, out),
                    _ => {}
                }
                path.pop();
            }
        }
    }
    let mut out = Vec::new();
    walk(p, &mut Vec::new(), &mut out);
    out
}

fn para_text(p: &Element) -> String {
    text_atoms(p).into_iter().map(|(_, t)| t).collect()
}

fn set_t(t: &mut Element, text: &str) {
    t.set_text(text);
    if t.ns.as_deref() == Some(NS_A) {
        // DrawingML keeps whitespace without xml:space.
        return;
    }
    if (text.starts_with(' ') || text.ends_with(' ') || text.contains("  ")) && t.attr("xml:space").is_none() {
        t.attrs.push(Attr { name: "xml:space".into(), ns: None, value: "preserve".into() });
    }
}

/// Replace every occurrence of `find` in one paragraph. Returns the count.
fn replace_in_para(p: &mut Element, find: &str, replace: &str) -> usize {
    if find.is_empty() {
        return 0;
    }
    let atoms = text_atoms(p);
    let full: String = atoms.iter().map(|(_, t)| t.as_str()).collect();
    let matches: Vec<usize> = full.match_indices(find).map(|(i, _)| i).collect();
    if matches.is_empty() {
        return 0;
    }
    // Atom start offsets.
    let mut starts = Vec::with_capacity(atoms.len());
    let mut off = 0;
    for (_, t) in &atoms {
        starts.push(off);
        off += t.len();
    }
    let locate = |pos: usize, end: bool| -> (usize, usize) {
        for (k, s) in starts.iter().enumerate() {
            let len = atoms[k].1.len();
            if (pos >= *s && pos < s + len) || (end && pos == s + len && pos > *s) {
                return (k, pos - s);
            }
        }
        (atoms.len() - 1, atoms[atoms.len() - 1].1.len())
    };
    let mut texts: Vec<String> = atoms.iter().map(|(_, t)| t.clone()).collect();
    for &m in matches.iter().rev() {
        let (a0, o0) = locate(m, false);
        let (a1, o1) = locate(m + find.len(), true);
        if a0 == a1 {
            let t = &texts[a0];
            texts[a0] = format!("{}{}{}", &t[..o0], replace, &t[o1..]);
        } else {
            let head = texts[a0][..o0].to_string();
            texts[a0] = format!("{head}{replace}");
            for t in texts.iter_mut().take(a1).skip(a0 + 1) {
                t.clear();
            }
            let tail = texts[a1][o1..].to_string();
            texts[a1] = tail;
        }
    }
    for (k, (path, _)) in atoms.iter().enumerate().rev() {
        if texts[k] == atoms[k].1 {
            continue;
        }
        if texts[k].contains('\n') && p.ns.as_deref() == Some(NS_A) {
            texts[k] = texts[k].replace('\n', " ");
        }
        if texts[k].contains('\n') {
            // Split into text and line breaks inside the run.
            let run_path = &path[..path.len() - 1];
            let idx = path[path.len() - 1];
            if let Some(run) = at_mut(p, run_path) {
                let mut nodes = Vec::new();
                for (li, line) in texts[k].split('\n').enumerate() {
                    if li > 0 {
                        nodes.push(Node::Element(w("br")));
                    }
                    let mut t = w("t");
                    set_t(&mut t, line);
                    nodes.push(Node::Element(t));
                }
                run.children.splice(idx..idx + 1, nodes);
            }
        } else if let Some(t) = at_mut(p, path) {
            set_t(t, &texts[k]);
        }
    }
    matches.len()
}

pub(crate) fn replace_all(root: &mut Element, find: &str, replace: &str) -> usize {
    let mut n = 0;
    for path in para_paths(root) {
        if let Some(p) = at_mut(root, &path) {
            n += replace_in_para(p, find, replace);
        }
    }
    n
}

/// Value of a dotted key in JSON data.
fn lookup<'a>(data: &'a Json, key: &str) -> Option<&'a Json> {
    let mut cur = data;
    for part in key.split('.') {
        cur = match cur {
            Json::Obj(_) => cur.get(part)?,
            Json::Arr(a) => a.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn json_text(v: &Json) -> String {
    match v {
        Json::Null => String::new(),
        Json::Bool(b) => if *b { "true" } else { "false" }.into(),
        Json::Num(n) => crate::json::fmt_num(*n),
        Json::Str(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Placeholder keys (`{{ key }}`) in a text.
fn placeholders(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(s) = rest.find("{{") {
        let after = &rest[s + 2..];
        match after.find("}}") {
            Some(e) => {
                let raw = format!("{{{{{}}}}}", &after[..e]);
                let key = after[..e].trim().to_string();
                if !key.is_empty() && !key.contains('{') {
                    out.push((raw, key));
                }
                rest = &after[e + 2..];
            }
            None => break,
        }
    }
    out
}

pub(crate) fn fill(root: &mut Element, data: &Json, report: &mut EditReport) {
    // 1. Repeat table rows that reference arrays.
    loop {
        let mut target: Option<(Vec<usize>, String)> = None;
        'outer: for tp in table_paths(root) {
            let tbl = match at(root, &tp) {
                Some(t) => t,
                None => continue,
            };
            for (ri, c) in tbl.children.iter().enumerate() {
                if let Node::Element(tr) = c {
                    if !is_w(tr, "tr") {
                        continue;
                    }
                    let text: String = para_paths(tr).iter().filter_map(|pp| at(tr, pp)).map(para_text).collect();
                    for (_, key) in placeholders(&text) {
                        let head = key.split('.').next().unwrap_or("");
                        if matches!(lookup(data, head), Some(Json::Arr(_))) {
                            let mut path = tp.clone();
                            path.push(ri);
                            target = Some((path, head.to_string()));
                            break 'outer;
                        }
                    }
                }
            }
        }
        let (row_path, head) = match target {
            Some(t) => t,
            None => break,
        };
        let items = match lookup(data, &head) {
            Some(Json::Arr(a)) => a.clone(),
            _ => break,
        };
        let (tbl_path, ri) = row_path.split_at(row_path.len() - 1);
        let ri = ri[0];
        let tbl = match at_mut(root, tbl_path) {
            Some(t) => t,
            None => break,
        };
        let template = match tbl.children.get(ri) {
            Some(Node::Element(e)) => e.clone(),
            _ => break,
        };
        let mut rows = Vec::new();
        for item in &items {
            let mut row = template.clone();
            let text: String = para_paths(&row).iter().filter_map(|pp| at(&row, pp)).map(para_text).collect();
            for (raw, key) in placeholders(&text) {
                let value = if key == head {
                    Some(json_text(item))
                } else if let Some(field) = key.strip_prefix(&format!("{head}.")) {
                    lookup(item, field).map(json_text)
                } else {
                    None
                };
                if let Some(v) = value {
                    replace_all(&mut row, &raw, &v);
                }
            }
            rows.push(Node::Element(row));
        }
        report.changes.push(format!("repeated a table row {} time(s) for '{head}'", items.len()));
        tbl.children.splice(ri..ri + 1, rows);
    }
    // 2. Scalars everywhere.
    let mut seen = std::collections::BTreeSet::new();
    for path in para_paths(root) {
        let text = match at(root, &path) {
            Some(p) => para_text(p),
            None => continue,
        };
        for (raw, key) in placeholders(&text) {
            match lookup(data, &key) {
                Some(v) if !matches!(v, Json::Arr(_) | Json::Obj(_)) => {
                    if let Some(p) = at_mut(root, &path) {
                        let n = replace_in_para(p, &raw, &json_text(v));
                        if n > 0 && seen.insert(key.clone()) {
                            report.changes.push(format!("filled {{{{{key}}}}}"));
                        }
                    }
                }
                _ => {
                    if !report.missing.contains(&key) {
                        report.missing.push(key);
                    }
                }
            }
        }
    }
}

fn find_para(root: &Element, anchor: &Anchor) -> Result<Vec<usize>, Error> {
    let paths = para_paths(root);
    match anchor {
        Anchor::Index(i) => paths.get(*i).cloned().ok_or_else(|| Error::new(format!("no paragraph {i} (the document has {})", paths.len()))),
        Anchor::Contains(s) => paths
            .into_iter()
            .find(|p| at(root, p).is_some_and(|e| para_text(e).contains(s.as_str())))
            .ok_or_else(|| Error::new(format!("no paragraph contains {s:?}"))),
    }
}

/// Runs for `text` (inline Markdown), formatted like `rpr`.
fn runs_for(text: &str, rpr: Option<&Element>) -> Vec<Element> {
    let input = md_parse::MdInput { load_image: &|_| None, page: super::Page::letter() };
    let mut b = md_parse::Builder::new(&input);
    let base = super::RunProps::default();
    let items = md_parse::inlines(text, &base, &mut b);
    let mut out = Vec::new();
    for it in items {
        match it {
            super::Inline::Text(r) => {
                let mut run = w("r");
                let mut pr = rpr.cloned().unwrap_or_else(|| w("rPr"));
                pr.children.retain(|c| !matches!(c, Node::Element(e) if matches!(e.local(), "b" | "i" | "strike")));
                if r.props.bold {
                    pr.push(w("b"));
                }
                if r.props.italic {
                    pr.push(w("i"));
                }
                if r.props.strike {
                    pr.push(w("strike"));
                }
                if !pr.children.is_empty() {
                    run.push(pr);
                }
                for (li, line) in r.text.split('\n').enumerate() {
                    if li > 0 {
                        run.push(w("br"));
                    }
                    let mut t = w("t");
                    set_t(&mut t, line);
                    run.push(t);
                }
                out.push(run);
            }
            super::Inline::Break(_) => {
                let mut run = w("r");
                run.push(w("br"));
                out.push(run);
            }
            _ => {}
        }
    }
    out
}

fn first_rpr(p: &Element) -> Option<Element> {
    let mut rs = Vec::new();
    p.find_all(NS_W, "r", &mut rs);
    rs.iter().find_map(|r| r.child(NS_W, "rPr").cloned())
}

fn set_para_text(p: &mut Element, text: &str) {
    let rpr = first_rpr(p);
    p.children.retain(|c| matches!(c, Node::Element(e) if is_w(e, "pPr")));
    for r in runs_for(text, rpr.as_ref()) {
        p.push(r);
    }
}

fn set_cell_text(tc: &mut Element, text: &str) {
    // Keep the first paragraph (for its formatting) and drop the rest.
    let first = tc.children.iter().position(|c| matches!(c, Node::Element(e) if is_w(e, "p")));
    let mut para = match first {
        Some(i) => match &tc.children[i] {
            Node::Element(e) => e.clone(),
            _ => w("p"),
        },
        None => w("p"),
    };
    tc.children.retain(|c| matches!(c, Node::Element(e) if is_w(e, "tcPr")));
    let lines: Vec<&str> = text.split("\n\n").collect();
    for l in lines {
        let mut p = para.clone();
        set_para_text(&mut p, l);
        tc.push(p);
    }
    para.children.clear();
}

fn table_at(root: &mut Element, idx: usize) -> Result<&mut Element, Error> {
    let paths = table_paths(root);
    let n = paths.len();
    let p = paths.get(idx).ok_or_else(|| Error::new(format!("no table {idx} (the document has {n})")))?.clone();
    at_mut(root, &p).ok_or_else(|| Error::new("table not found"))
}

fn row_indices(tbl: &Element) -> Vec<usize> {
    tbl.children.iter().enumerate().filter(|(_, c)| matches!(c, Node::Element(e) if is_w(e, "tr"))).map(|(i, _)| i).collect()
}

fn apply_body(root: &mut Element, op: &EditOp, report: &mut EditReport) -> Result<(), Error> {
    match op {
        EditOp::InsertParagraph { anchor, after, text, style } => {
            let path = find_para(root, anchor)?;
            let (parent_path, idx) = path.split_at(path.len() - 1);
            let idx = idx[0];
            let template = at(root, &path).cloned().ok_or_else(|| Error::new("paragraph not found"))?;
            let mut p = w("p");
            // Text inserted next to a heading is body text, not another heading.
            let heading = style.is_none()
                && template.child(NS_W, "pPr").is_some_and(|ppr| {
                    ppr.child(NS_W, "outlineLvl").is_some()
                        || ppr.child(NS_W, "pStyle").and_then(|s| s.attr_ns(NS_W, "val")).is_some_and(|v| {
                            let v = v.to_ascii_lowercase();
                            v.starts_with("heading") || v == "title" || v == "subtitle"
                        })
                });
            // Likewise next to a list item, unless a list style is asked for
            // (then the new paragraph joins the list).
            let is_list_style = |v: &str| v.to_ascii_lowercase().starts_with("list");
            let tpr = template.child(NS_W, "pPr");
            let in_list = tpr.is_some_and(|ppr| {
                ppr.child(NS_W, "numPr").is_some() || ppr.child(NS_W, "pStyle").and_then(|s| s.attr_ns(NS_W, "val")).is_some_and(is_list_style)
            });
            let join_list = in_list && style.as_deref().is_some_and(is_list_style);
            let leave_list = in_list && !join_list;
            if let Some(ppr) = tpr {
                let mut ppr = ppr.clone();
                // A copied section break would change the layout.
                ppr.children.retain(|c| {
                    !matches!(c, Node::Element(e) if is_w(e, "sectPr") || is_w(e, "rPr")
                        || (heading && (is_w(e, "pStyle") || is_w(e, "outlineLvl") || is_w(e, "numPr") || is_w(e, "keepNext")))
                        || (leave_list && (is_w(e, "pStyle") || is_w(e, "numPr") || is_w(e, "ind") || is_w(e, "contextualSpacing"))))
                });
                p.push(ppr);
            }
            if let Some(st) = style {
                let ppr = match p.child_mut(NS_W, "pPr") {
                    Some(x) => x,
                    None => {
                        p.children.insert(0, Node::Element(w("pPr")));
                        p.child_mut(NS_W, "pPr").expect("just inserted")
                    }
                };
                ppr.children.retain(|c| !matches!(c, Node::Element(e) if is_w(e, "pStyle") || (is_w(e, "numPr") && !join_list)));
                let mut ps = w("pStyle");
                ps.attrs.push(Attr { name: "w:val".into(), ns: Some(std::rc::Rc::from(NS_W)), value: st.clone() });
                ppr.children.insert(0, Node::Element(ps));
            }
            let rpr = if style.is_some() || heading { None } else { first_rpr(&template) };
            for r in runs_for(text, rpr.as_ref()) {
                p.push(r);
            }
            let parent = at_mut(root, parent_path).ok_or_else(|| Error::new("paragraph parent not found"))?;
            parent.children.insert(if *after { idx + 1 } else { idx }, Node::Element(p));
            report.changes.push(format!("inserted a paragraph {} {:?}", if *after { "after" } else { "before" }, anchor_desc(anchor)));
        }
        EditOp::DeleteParagraph(anchor) => {
            let path = find_para(root, anchor)?;
            let (parent_path, idx) = path.split_at(path.len() - 1);
            let idx = idx[0];
            let parent = at_mut(root, parent_path).ok_or_else(|| Error::new("paragraph parent not found"))?;
            let has_sect = matches!(&parent.children[idx], Node::Element(e) if e.find(NS_W, "sectPr").is_some());
            if has_sect {
                return Err(Error::new("refusing to delete a paragraph that holds a section break"));
            }
            let paras_in_parent = parent.children.iter().filter(|c| matches!(c, Node::Element(e) if is_w(e, "p"))).count();
            if is_w(parent, "tc") && paras_in_parent == 1 {
                // A table cell must keep one paragraph: empty it instead.
                if let Node::Element(p) = &mut parent.children[idx] {
                    p.children.retain(|c| matches!(c, Node::Element(e) if is_w(e, "pPr")));
                }
            } else {
                parent.children.remove(idx);
            }
            report.changes.push(format!("deleted paragraph {}", anchor_desc(anchor)));
        }
        EditOp::InsertRow { table, like, cells } => {
            let tbl = table_at(root, *table)?;
            let rows = row_indices(tbl);
            if rows.is_empty() {
                return Err(Error::new("table has no rows to copy"));
            }
            let src = like
                .map(|l| rows.get(l).copied())
                .unwrap_or(rows.last().copied())
                .ok_or_else(|| Error::new(format!("table {table} has no row {}", like.unwrap_or(0))))?;
            let mut row = match &tbl.children[src] {
                Node::Element(e) => e.clone(),
                _ => unreachable!(),
            };
            // Header-repeat flags are not copied.
            if let Some(trpr) = row.child_mut(NS_W, "trPr") {
                trpr.children.retain(|c| !matches!(c, Node::Element(e) if is_w(e, "tblHeader")));
            }
            let mut ci = 0;
            for c in row.children.iter_mut() {
                if let Node::Element(tc) = c {
                    if is_w(tc, "tc") {
                        set_cell_text(tc, cells.get(ci).map(String::as_str).unwrap_or(""));
                        ci += 1;
                    }
                }
            }
            let last = *rows.last().expect("rows");
            tbl.children.insert(last + 1, Node::Element(row));
            report.changes.push(format!("added a row to table {table}"));
        }
        EditOp::DeleteRow { table, row } => {
            let tbl = table_at(root, *table)?;
            let rows = row_indices(tbl);
            let i = *rows.get(*row).ok_or_else(|| Error::new(format!("table {table} has no row {row} ({} rows)", rows.len())))?;
            if rows.len() == 1 {
                return Err(Error::new("refusing to delete the only row of a table"));
            }
            tbl.children.remove(i);
            report.changes.push(format!("deleted row {row} of table {table}"));
        }
        EditOp::SetCell { table, row, col, text } => {
            let tbl = table_at(root, *table)?;
            let rows = row_indices(tbl);
            let ri = *rows.get(*row).ok_or_else(|| Error::new(format!("table {table} has no row {row}")))?;
            let tr = match &mut tbl.children[ri] {
                Node::Element(e) => e,
                _ => unreachable!(),
            };
            let tc = tr.elements_mut().filter(|e| is_w(e, "tc")).nth(*col).ok_or_else(|| Error::new(format!("row {row} has no column {col}")))?;
            set_cell_text(tc, text);
            report.changes.push(format!("set table {table} cell ({row},{col})"));
        }
        EditOp::Slide(_) => return Err(Error::new("slide edits (add_slide, delete_slide, duplicate_slide, move_slide) apply to presentations")),
        _ => {}
    }
    Ok(())
}

fn anchor_desc(a: &Anchor) -> String {
    match a {
        Anchor::Index(i) => format!("#{i}"),
        Anchor::Contains(s) => format!("containing {s:?}"),
    }
}

/// Apply edits to a .docx file and return the new file.
pub fn edit(bytes: &[u8], ops: &[EditOp]) -> Result<(Vec<u8>, EditReport), Error> {
    let mut pkg = Package::open(bytes)?;
    if pkg.kind() != Some(opc::Kind::Word) {
        return Err(Error::new("not a Word document"));
    }
    let main = pkg.main_part().ok_or_else(|| Error::new("docx: no main part"))?;
    // Parts whose text takes part in replace/fill: body, headers, footers, notes.
    let mut parts = vec![main.clone()];
    for r in pkg.rels(&main) {
        if matches!(r.kind(), "header" | "footer" | "footnotes" | "endnotes") && !r.external {
            parts.push(opc::resolve_target(&main, &r.target));
        }
    }
    let mut docs: Vec<(String, Document, bool)> = Vec::new();
    for p in parts {
        if let Ok(d) = pkg.read_xml(&p) {
            docs.push((p, d, false));
        }
    }
    let mut report = EditReport::default();
    for op in ops {
        match op {
            EditOp::Replace { find, replace } => {
                let mut n = 0;
                for (_, d, dirty) in docs.iter_mut() {
                    let k = replace_all(&mut d.root, find, replace);
                    if k > 0 {
                        *dirty = true;
                    }
                    n += k;
                }
                report.changes.push(format!("replaced {n} occurrence(s) of {find:?}"));
            }
            EditOp::Fill(data) => {
                let mut missing = Vec::new();
                for (_, d, dirty) in docs.iter_mut() {
                    let mut r = EditReport::default();
                    fill(&mut d.root, data, &mut r);
                    if !r.changes.is_empty() {
                        *dirty = true;
                    }
                    report.changes.extend(r.changes);
                    missing.extend(r.missing);
                }
                for m in missing {
                    if !report.missing.contains(&m) {
                        report.missing.push(m);
                    }
                }
            }
            other => {
                let (_, d, dirty) = &mut docs[0];
                let body = d.root.child_mut(NS_W, "body").ok_or_else(|| Error::new("docx: no body"))?;
                apply_body(body, other, &mut report)?;
                *dirty = true;
            }
        }
    }
    for (p, d, dirty) in &docs {
        if *dirty {
            pkg.write_xml(p, d);
        }
    }
    let out = pkg.save();
    // The result must still read as a document.
    super::read(&out).map_err(|e| Error::new(format!("edit produced an unreadable document: {e}")))?;
    Ok((out, report))
}

/// Parse an edit list from JSON: `[{"replace": "a", "with": "b"}, {"fill": {...}}, ...]`.
/// Slide edits: `{"add_slide": {"title", "body": [..], "layout"}, "at": N}`,
/// `{"delete_slide": N}`, `{"duplicate_slide": N, "to": M}`,
/// `{"move_slide": N, "to": M}`. Slide numbers count from 1.
fn slide_op(o: &Json) -> Result<Option<crate::pptx::slides::SlideOp>, Error> {
    use crate::pptx::slides::SlideOp;
    let pos = |k: &str| o.get_num(k).map(|n| n.max(0.0) as usize);
    if let Some(n) = pos("delete_slide") {
        return Ok(Some(SlideOp::Delete(n)));
    }
    if let Some(n) = pos("duplicate_slide") {
        return Ok(Some(SlideOp::Duplicate { slide: n, to: pos("to") }));
    }
    if let Some(n) = pos("move_slide") {
        let to = pos("to").ok_or_else(|| Error::new("move_slide needs \"to\""))?;
        return Ok(Some(SlideOp::Move { slide: n, to }));
    }
    if let Some(a) = o.get("add_slide") {
        let (title, body, layout) = match a {
            Json::Str(t) => (t.clone(), Vec::new(), None),
            _ => {
                let body = match a.get("body").or_else(|| a.get("bullets")) {
                    Some(Json::Arr(items)) => items
                        .iter()
                        .map(|i| match i {
                            Json::Str(s) => s.clone(),
                            other => json_text(other),
                        })
                        .collect(),
                    Some(Json::Str(s)) => s.lines().map(String::from).collect(),
                    _ => Vec::new(),
                };
                (a.get_str("title").unwrap_or("").to_string(), body, a.get_str("layout").map(String::from))
            }
        };
        return Ok(Some(SlideOp::Add { at: pos("at"), title, body, layout }));
    }
    Ok(None)
}

pub fn ops_from_json(j: &Json) -> Result<Vec<EditOp>, Error> {
    let list: Vec<&Json> = match j {
        Json::Arr(a) => a.iter().collect(),
        Json::Obj(_) => vec![j],
        _ => return Err(Error::new("edits must be a JSON object or array")),
    };
    let anchor = |o: &Json| -> Result<Anchor, Error> {
        if let Some(n) = o.get_num("index").or_else(|| o.get_num("paragraph")) {
            return Ok(Anchor::Index(n as usize));
        }
        if let Some(s) = o.get_str("contains").or_else(|| o.get_str("after")).or_else(|| o.get_str("before")) {
            return Ok(Anchor::Contains(s.to_string()));
        }
        Err(Error::new("paragraph edits need \"index\" or \"contains\""))
    };
    let mut ops = Vec::new();
    for o in list {
        if let Some(f) = o.get_str("replace") {
            let w = o.get_str("with").ok_or_else(|| Error::new("replace needs \"with\""))?;
            ops.push(EditOp::Replace { find: f.to_string(), replace: w.to_string() });
        } else if let Some(d) = o.get("fill") {
            ops.push(EditOp::Fill(d.clone()));
        } else if let Some(t) = o.get_str("insert") {
            let after = o.get("before").is_none();
            ops.push(EditOp::InsertParagraph { anchor: anchor(o)?, after, text: t.to_string(), style: o.get_str("style").map(String::from) });
        } else if o.get("delete").is_some() {
            ops.push(EditOp::DeleteParagraph(anchor(o)?));
        } else if let Some(cells) = o.get("add_row") {
            let cells = cells.arr().ok_or_else(|| Error::new("add_row needs an array of cell texts"))?.iter().map(|c| match c {
                Json::Str(s) => s.clone(),
                other => json_text(other),
            });
            ops.push(EditOp::InsertRow {
                table: o.get_num("table").unwrap_or(0.0) as usize,
                like: o.get_num("like").map(|x| x as usize),
                cells: cells.collect(),
            });
        } else if let Some(op) = slide_op(o)? {
            ops.push(EditOp::Slide(op));
        } else if let Some(r) = o.get_num("delete_row") {
            ops.push(EditOp::DeleteRow { table: o.get_num("table").unwrap_or(0.0) as usize, row: r as usize });
        } else if let Some(t) = o.get("set_cell") {
            let a = t.arr().ok_or_else(|| Error::new("set_cell needs [row, col]"))?;
            if a.len() != 2 {
                return Err(Error::new("set_cell needs [row, col]"));
            }
            ops.push(EditOp::SetCell {
                table: o.get_num("table").unwrap_or(0.0) as usize,
                row: a[0].num().unwrap_or(0.0) as usize,
                col: a[1].num().unwrap_or(0.0) as usize,
                text: o.get_str("text").unwrap_or("").to_string(),
            });
        } else {
            return Err(Error::new(format!("unknown edit: {}", o)));
        }
    }
    Ok(ops)
}
