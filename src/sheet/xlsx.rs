//! SpreadsheetML (.xlsx) reading and writing.
//!
//! Loaded workbooks keep their package. On save, only sheets whose data
//! changed are regenerated, and even then only the `<sheetData>` element (plus
//! `<dimension>`, and `<cols>`/`<mergeCells>` when those changed) is spliced
//! into the original XML; every other byte of the part stays as it was.

use super::refs::{cell_name, parse_cell, parse_rect, Rect};
use super::styles::{theme_colors, Styles};
use super::{Cell, ColInfo, DefinedName, Row, Sheet, Value, Visibility, Workbook};
use crate::formula::{self, Expr, XlError};
use crate::opc::{self, rel_kind, Package, Rel, RT_BASE};
use crate::xml::{self, attr, attrs, unescape, Document, Event, Reader, NS_R, NS_S};
use crate::Error;
use std::collections::HashMap;

pub const CT_WORKBOOK: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
pub const CT_SHEET: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
pub const CT_STYLES: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml";
pub const CT_SST: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml";
pub const CT_CORE: &str = "application/vnd.openxmlformats-package.core-properties+xml";
pub const CT_APP: &str = "application/vnd.openxmlformats-officedocument.extended-properties+xml";

#[derive(Clone, Debug)]
pub(crate) struct SstEntry {
    pub text: String,
    /// Raw `<si>` XML for rich-text entries, kept verbatim.
    pub raw: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub pkg: Package,
    pub wb_part: String,
    pub sst_part: Option<String>,
    pub sst: Vec<SstEntry>,
    pub styles_part: Option<String>,
    pub orig_names: Vec<DefinedName>,
    pub orig_sheet_names: Vec<String>,
    /// Per-sheet: original `<cols>` and merges, to detect changes.
    pub orig_cols: Vec<Vec<ColInfo>>,
    pub orig_merges: Vec<Vec<Rect>>,
}

// ------------------------------------------------------------------ reading

fn bool_attr(v: Option<std::borrow::Cow<str>>) -> bool {
    v.is_some_and(|x| x == "1" || x == "true")
}

/// Read an .xlsx (or .xlsm) file.
pub fn read(bytes: &[u8]) -> Result<Workbook, Error> {
    let pkg = Package::open(bytes)?;
    if pkg.kind() != Some(opc::Kind::Excel) {
        return Err(Error::new("not a spreadsheet: the package's main part is not a SpreadsheetML workbook"));
    }
    let wb_part = pkg.main_part().ok_or_else(|| Error::new("xlsx: no workbook part"))?;
    let wb_doc = pkg.read_xml(&wb_part)?;
    let rels = pkg.rels(&wb_part);
    let target = |r: &Rel| opc::resolve_target(&wb_part, &r.target);
    let mut wb = Workbook::default();

    if let Some(pr) = wb_doc.root.child(NS_S, "workbookPr") {
        wb.date1904 = pr.attr("date1904").is_some_and(|v| v == "1" || v == "true");
    }
    let theme = rels
        .iter()
        .find(|r| r.kind() == "theme")
        .and_then(|r| pkg.read_xml(&target(r)).ok())
        .map(|d| theme_colors(&d))
        .unwrap_or_else(|| super::styles::DEFAULT_THEME.to_vec());
    let styles_part = rels.iter().find(|r| r.kind() == "styles").map(target);
    wb.styles = match &styles_part {
        Some(p) => match pkg.read_xml(p) {
            Ok(d) => Styles::parse(&d, theme),
            Err(e) => {
                wb.warnings.push(format!("styles.xml could not be read ({e}); using defaults"));
                Styles::default_new()
            }
        },
        None => Styles::default_new(),
    };
    let sst_part = rels.iter().find(|r| r.kind() == "sharedStrings").map(target);
    let sst = match &sst_part {
        Some(p) => read_sst(&pkg.read(p)?)?,
        None => Vec::new(),
    };

    // Sheets in workbook order.
    let mut sheet_parts = Vec::new();
    if let Some(sheets) = wb_doc.root.child(NS_S, "sheets") {
        for s in sheets.children_named(NS_S, "sheet") {
            let name = s.attr("name").unwrap_or("Sheet").to_string();
            let rid = s.attr_ns(NS_R, "id").unwrap_or("");
            let vis = match s.attr("state") {
                Some("hidden") => Visibility::Hidden,
                Some("veryHidden") => Visibility::VeryHidden,
                _ => Visibility::Visible,
            };
            let rel = rels.iter().find(|r| r.id == rid);
            match rel {
                Some(r) if r.kind() == "worksheet" => sheet_parts.push((name, Some(target(r)), vis)),
                Some(r) => {
                    // Chart sheets, dialog sheets: kept in the package, shown as empty sheets.
                    wb.warnings.push(format!("sheet '{name}' is a {} and is not modelled", r.kind()));
                    sheet_parts.push((name, None, vis));
                }
                None => sheet_parts.push((name, None, vis)),
            }
        }
    }
    if let Some(dn) = wb_doc.root.child(NS_S, "definedNames") {
        for n in dn.children_named(NS_S, "definedName") {
            wb.names.push(DefinedName {
                name: n.attr("name").unwrap_or("").to_string(),
                sheet: n.attr("localSheetId").and_then(|v| v.parse().ok()),
                // As cell formulas: read without the `_xlfn.`/`_xlpm.` markers.
                formula: user_form(strip_prefixes(&n.text())),
                hidden: n.attr("hidden").is_some_and(|v| v == "1" || v == "true"),
            });
        }
    }
    let mut orig_cols = Vec::new();
    let mut orig_merges = Vec::new();
    for (name, part, vis) in sheet_parts {
        let mut sheet = Sheet::new(&name);
        sheet.visibility = vis;
        sheet.dirty = false;
        if let Some(p) = &part {
            match pkg.read(p) {
                Ok(bytes) => {
                    read_sheet(&bytes, &mut sheet, &sst, &mut wb.warnings)?;
                    sheet.mark_spills();
                }
                Err(e) => wb.warnings.push(format!("sheet '{name}': {e}")),
            }
        }
        sheet.part = part;
        orig_cols.push(sheet.cols.clone());
        orig_merges.push(sheet.merges.clone());
        wb.sheets.push(sheet);
    }
    let orig_names = wb.names.clone();
    let orig_sheet_names = wb.sheets.iter().map(|s| s.name.clone()).collect();
    wb.source = Some(Source { pkg, wb_part, sst_part, sst, styles_part, orig_names, orig_sheet_names, orig_cols, orig_merges });
    Ok(wb)
}

fn read_sst(bytes: &[u8]) -> Result<Vec<SstEntry>, Error> {
    let src = xml::decode(bytes)?;
    let mut r = Reader::new(&src);
    let mut out = Vec::new();
    loop {
        match r.next()? {
            Event::Start { name, empty, .. } if xml::local(name) == "si" => {
                let start = r.start;
                if empty {
                    out.push(SstEntry { text: String::new(), raw: None });
                    continue;
                }
                let mut text = String::new();
                let mut rich = false;
                let mut depth = 1;
                let mut in_t = false;
                let mut skip = 0; // inside <rPh>
                loop {
                    match r.next()? {
                        Event::Start { name, empty, .. } => {
                            let l = xml::local(name);
                            if l == "r" {
                                rich = true;
                            }
                            if l == "rPh" && !empty {
                                skip += 1;
                            }
                            if !empty {
                                depth += 1;
                                if l == "t" && skip == 0 {
                                    in_t = true;
                                }
                            }
                        }
                        Event::End { name } => {
                            let l = xml::local(name);
                            if l == "t" {
                                in_t = false;
                            }
                            if l == "rPh" {
                                skip -= 1;
                            }
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        Event::Text(t) if in_t => text.push_str(&unescape(t)),
                        Event::CData(t) if in_t => text.push_str(t),
                        Event::Eof => return Err(Error::new("sharedStrings: unexpected end")),
                        _ => {}
                    }
                }
                let raw = if rich { Some(src[start..r.pos].to_string()) } else { None };
                out.push(SstEntry { text: decode_escapes(&text), raw });
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

/// `_xHHHH_` escapes used by SpreadsheetML for control characters.
fn decode_escapes(s: &str) -> String {
    if !s.contains("_x") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        if b[i] == b'_' && i + 7 <= s.len() && b[i + 1] == b'x' && b[i + 6] == b'_' {
            if let Ok(v) = u32::from_str_radix(&s[i + 2..i + 6], 16) {
                if let Some(c) = char::from_u32(v) {
                    out.push(c);
                    i += 7;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap_or('_');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn encode_escapes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        let u = c as u32;
        if (u < 0x20 && c != '\t' && c != '\n' && c != '\r')
            || (c == '_' && s[i..].len() >= 7 && s.as_bytes().get(i + 1) == Some(&b'x') && s.as_bytes().get(i + 6) == Some(&b'_'))
        {
            out.push_str(&format!("_x{:04X}_", u));
        } else {
            out.push(c);
        }
    }
    out
}

/// Remove the `_xlfn.`/`_xlws.` markers files use for newer functions
/// (outside string literals), so formulas read the way users type them.
pub(crate) fn strip_prefixes(f: &str) -> String {
    if !f.contains("_xl") {
        return f.to_string();
    }
    let mut out = String::with_capacity(f.len());
    let mut in_str = false;
    let mut rest = f;
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            in_str = !in_str;
        }
        if !in_str {
            if let Some(r) = rest.strip_prefix("_xlfn.").or_else(|| rest.strip_prefix("_xlws.")).or_else(|| rest.strip_prefix("_xlpm.")) {
                rest = r;
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Spill references are stored as ANCHORARRAY(A1); show them as `A1#`.
fn user_form(f: String) -> String {
    if f.to_ascii_uppercase().contains("ANCHORARRAY(") {
        if let Ok(e) = formula::parse(&f) {
            return formula::to_string(&e, false);
        }
    }
    f
}

fn read_sheet(bytes: &[u8], sheet: &mut Sheet, sst: &[SstEntry], warnings: &mut Vec<String>) -> Result<(), Error> {
    let src = xml::decode(bytes)?;
    let mut r = Reader::new(&src);
    // Shared formula masters: si -> (formula, row, col)
    let mut shared: HashMap<String, (String, u32, u32, Option<Expr>)> = HashMap::new();
    let mut cur_row: u32 = 0;
    let mut next_col: u32 = 0;
    let mut warned_table = false;
    loop {
        match r.next()? {
            Event::Start { name, attrs: a, empty } => match xml::local(name) {
                "sheetFormatPr" => {
                    if let Some(w) = attr(a, "defaultColWidth").and_then(|v| v.parse().ok()) {
                        sheet.default_col_width = w;
                    } else if let Some(w) = attr(a, "baseColWidth").and_then(|v| v.parse::<f64>().ok()) {
                        sheet.default_col_width = w + 0.43 + 0.28;
                    }
                    if let Some(h) = attr(a, "defaultRowHeight").and_then(|v| v.parse().ok()) {
                        sheet.default_row_height = h;
                    }
                }
                "col" => {
                    let min = attr(a, "min").and_then(|v| v.parse().ok()).unwrap_or(1);
                    let max = attr(a, "max").and_then(|v| v.parse().ok()).unwrap_or(min);
                    let width = attr(a, "width").and_then(|v| v.parse().ok()).unwrap_or(sheet.default_col_width);
                    sheet.cols.push(ColInfo { min, max: max.min(16384), width, hidden: bool_attr(attr(a, "hidden")) });
                }
                "row" => {
                    cur_row = attr(a, "r").and_then(|v| v.parse::<u32>().ok()).map(|v| v.saturating_sub(1)).unwrap_or(cur_row);
                    next_col = 0;
                    let mut row = Row::default();
                    let mut extra = String::new();
                    for (k, v) in attrs(a) {
                        match k {
                            "r" => {}
                            "ht" => row.height = v.parse().ok(),
                            "hidden" => row.hidden = v == "1" || v == "true",
                            "customHeight" => {}
                            _ => {
                                extra.push(' ');
                                extra.push_str(k);
                                extra.push_str("=\"");
                                xml::escape_attr(&v, &mut extra);
                                extra.push('"');
                            }
                        }
                    }
                    if !bool_attr(attr(a, "customHeight")) && row.height.is_some() {
                        // Auto heights are recomputed by Excel; keep them but they are not custom.
                    }
                    row.extra_attrs = extra;
                    let existing = sheet.rows.entry(cur_row).or_default();
                    existing.height = row.height;
                    existing.hidden = row.hidden;
                    existing.extra_attrs = row.extra_attrs;
                    if empty {
                        cur_row += 1;
                    }
                }
                "c" => {
                    let (row, col) = match attr(a, "r").and_then(|v| parse_cell(&v)) {
                        Some(rc) => rc,
                        None => (cur_row, next_col),
                    };
                    next_col = col + 1;
                    let style: u32 = attr(a, "s").and_then(|v| v.parse().ok()).unwrap_or(0);
                    let t = attr(a, "t").map(|v| v.into_owned()).unwrap_or_else(|| "n".into());
                    let mut extra = String::new();
                    for (k, v) in attrs(a) {
                        if !matches!(k, "r" | "s" | "t") {
                            extra.push(' ');
                            extra.push_str(k);
                            extra.push_str("=\"");
                            xml::escape_attr(&v, &mut extra);
                            extra.push('"');
                        }
                    }
                    let mut cell = Cell { style, extra_attrs: extra, ..Default::default() };
                    let mut vtext: Option<String> = None;
                    let mut inline = String::new();
                    if !empty {
                        let mut depth = 1;
                        loop {
                            match r.next()? {
                                Event::Start { name, attrs: fa, empty } => {
                                    let l = xml::local(name);
                                    if l == "f" {
                                        let ft = attr(fa, "t").map(|v| v.into_owned()).unwrap_or_default();
                                        let text = if empty { String::new() } else { user_form(strip_prefixes(&r.read_text()?)) };
                                        match ft.as_str() {
                                            "shared" => {
                                                let si = attr(fa, "si").map(|v| v.into_owned()).unwrap_or_default();
                                                if !text.trim().is_empty() {
                                                    let ast = formula::parse(&text).ok();
                                                    shared.insert(si, (text.clone(), row, col, ast));
                                                    cell.formula = Some(text);
                                                } else if let Some((ftext, r0, c0, ast)) = shared.get(&si) {
                                                    cell.formula = Some(match ast {
                                                        Some(ast) => {
                                                            let moved = formula::translate(ast, row as i64 - *r0 as i64, col as i64 - *c0 as i64);
                                                            formula::to_string(&moved, false)
                                                        }
                                                        None => ftext.clone(),
                                                    });
                                                }
                                            }
                                            "array" => {
                                                cell.formula = Some(text);
                                                cell.array = attr(fa, "ref").and_then(|v| parse_rect(&v)).or(Some(Rect::cell(row, col)));
                                                // Excel marks dynamic-array formulas with cell metadata (cm).
                                                if let Some(i) = cell.extra_attrs.find(" cm=\"") {
                                                    let end = cell.extra_attrs[i + 5..].find('"').map_or(cell.extra_attrs.len(), |e| i + 6 + e);
                                                    cell.extra_attrs.replace_range(i..end, "");
                                                    cell.dynamic = true;
                                                }
                                            }
                                            "dataTable" => {
                                                if !warned_table {
                                                    warnings
                                                        .push(format!("sheet '{}': what-if data tables are not recalculated; cached values kept", sheet.name));
                                                    warned_table = true;
                                                }
                                            }
                                            _ => {
                                                if !text.is_empty() {
                                                    cell.formula = Some(text);
                                                }
                                            }
                                        }
                                        continue;
                                    }
                                    if !empty {
                                        depth += 1;
                                        if l == "v" {
                                            vtext = Some(r.read_text()?);
                                            depth -= 1;
                                        } else if l == "t" {
                                            inline.push_str(&r.read_text()?);
                                            depth -= 1;
                                        } else if l == "rPh" {
                                            r.skip_element()?;
                                            depth -= 1;
                                        }
                                    }
                                }
                                Event::End { .. } => {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                Event::Eof => return Err(Error::new("xlsx: unexpected end inside a cell")),
                                _ => {}
                            }
                        }
                    }
                    cell.value = match t.as_str() {
                        "s" => match vtext.as_deref().and_then(|v| v.trim().parse::<usize>().ok()) {
                            Some(i) => {
                                cell.sst = Some(i as u32);
                                match sst.get(i) {
                                    Some(e) => Value::Text(e.text.clone()),
                                    None => {
                                        cell.sst = None;
                                        Value::Error(XlError::Ref)
                                    }
                                }
                            }
                            None => Value::Empty,
                        },
                        "str" => Value::Text(decode_escapes(&vtext.unwrap_or_default())),
                        "inlineStr" => Value::Text(decode_escapes(&inline)),
                        "b" => Value::Bool(vtext.as_deref().is_some_and(|v| v.trim() == "1" || v.trim() == "true")),
                        "e" => Value::Error(vtext.as_deref().and_then(XlError::parse).unwrap_or(XlError::Value)),
                        "d" => match vtext.as_deref().and_then(|v| super::dates::parse_date(&v.replace('T', " "), false)) {
                            Some(n) => Value::Number(n),
                            None => Value::Empty,
                        },
                        _ => match vtext {
                            Some(v) if !v.trim().is_empty() => match v.trim().parse::<f64>() {
                                Ok(n) => Value::Number(n),
                                Err(_) => Value::Text(v),
                            },
                            _ => Value::Empty,
                        },
                    };
                    cell.from_file = true;
                    sheet.rows.entry(row).or_default().cells.insert(col, cell);
                }
                "mergeCell" => {
                    if let Some(rect) = attr(a, "ref").and_then(|v| parse_rect(&v)) {
                        sheet.merges.push(rect);
                    }
                }
                "pageSetup" => {
                    sheet.landscape = attr(a, "orientation").is_some_and(|v| v == "landscape");
                }
                _ => {}
            },
            Event::End { name } => {
                if xml::local(name) == "row" {
                    cur_row += 1;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ writing

fn num_str(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Whether a formula set through the API needs array evaluation to give the
/// result our engine computes (e.g. `SUM(A1:A3*2)`); such formulas are written
/// as single-cell array formulas, as current Excel does.
/// The `ref` range to write for a formula cell (array formulas), and whether
/// it is written as a dynamic array (with cell metadata, so Excel spills it).
fn array_target(cell: &Cell, r: u32, c: u32, parsed: Option<&Expr>) -> (Option<Rect>, bool) {
    if cell.dynamic {
        let da = cell.array.is_some_and(|a| a.rows() * a.cols() > 1)
            || matches!(cell.value, Value::Error(formula::XlError::Spill))
            || parsed.is_some_and(|p| needs_array(p) || returns_array(p) || uses_spill_ref(p));
        (if da { Some(cell.array.unwrap_or(Rect::cell(r, c))) } else { None }, da)
    } else {
        let a = cell.array.or_else(|| if !cell.from_file && parsed.is_some_and(needs_array) { Some(Rect::cell(r, c)) } else { None });
        (a, false)
    }
}

/// Some cell will be written as a dynamic-array formula.
fn writes_dynamic(wb: &Workbook) -> bool {
    wb.sheets.iter().any(|s| {
        s.cells().any(|(r, c, cell)| cell.dynamic && cell.formula.as_ref().is_some_and(|f| array_target(cell, r, c, formula::parse(f).ok().as_ref()).1))
    })
}

const CT_METADATA: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml";

/// `xl/metadata.xml` declaring cell metadata 1 as "dynamic array" (XLDAPR),
/// which the `cm="1"` on dynamic-array formula cells refers to.
fn metadata_xml() -> Vec<u8> {
    concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n",
        "<metadata xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:xda=\"http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray\">",
        "<metadataTypes count=\"1\"><metadataType name=\"XLDAPR\" minSupportedVersion=\"120000\" copy=\"1\" pasteAll=\"1\" pasteValues=\"1\" merge=\"1\" splitFirst=\"1\" rowColShift=\"1\" clearFormats=\"1\" clearComments=\"1\" assign=\"1\" coerce=\"1\" cellMeta=\"1\"/></metadataTypes>",
        "<futureMetadata name=\"XLDAPR\" count=\"1\"><bk><extLst><ext uri=\"{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}\"><xda:dynamicArrayProperties fDynamic=\"1\" fCollapsed=\"0\"/></ext></extLst></bk></futureMetadata>",
        "<cellMetadata count=\"1\"><bk><rc t=\"1\" v=\"0\"/></bk></cellMetadata>",
        "</metadata>"
    )
    .as_bytes()
    .to_vec()
}

/// Add `xl/metadata.xml` when dynamic arrays are written and the package
/// has no cell metadata part yet.
fn ensure_metadata(pkg: &mut Package, wb_part: &str) {
    let kind = "sheetMetadata";
    if pkg.rel_by_kind(wb_part, kind).is_some() {
        return;
    }
    let part = if pkg.has("xl/metadata.xml") { pkg.unique_name("xl/metadata", "xml") } else { "xl/metadata.xml".to_string() };
    let t = opc::relative_target(wb_part, &part);
    pkg.add_rel(wb_part, &format!("{RT_BASE}{kind}"), &t, false);
    pkg.write(&part, metadata_xml());
    pkg.set_content_type(&part, CT_METADATA);
}

/// The formula reads a spill range (`A1#`).
fn uses_spill_ref(e: &Expr) -> bool {
    let mut found = false;
    formula::parse::for_each_func(e, &mut |n| found |= n == "ANCHORARRAY");
    found
}

/// The formula's outermost function returns an array (it spills).
fn returns_array(e: &Expr) -> bool {
    match e {
        Expr::Func(n, args) => {
            matches!(
                n.as_str(),
                "FILTER"
                    | "SORT"
                    | "SORTBY"
                    | "UNIQUE"
                    | "SEQUENCE"
                    | "RANDARRAY"
                    | "TRANSPOSE"
                    | "MMULT"
                    | "TAKE"
                    | "DROP"
                    | "VSTACK"
                    | "HSTACK"
                    | "TOCOL"
                    | "TOROW"
                    | "CHOOSECOLS"
                    | "CHOOSEROWS"
                    | "TEXTSPLIT"
                    | "FREQUENCY"
                    | "ANCHORARRAY"
                    | "MAP"
                    | "SCAN"
                    | "BYROW"
                    | "BYCOL"
                    | "MAKEARRAY"
            ) || (n == "LET" && args.last().is_some_and(returns_array))
                || (matches!(n.as_str(), "IF" | "IFERROR" | "IFNA" | "CHOOSE") && args.iter().skip(1).any(returns_array))
        }
        // LAMBDA(...)(args): what its calculation returns.
        Expr::Call(callee, _) => match &**callee {
            Expr::Func(n, a) if n == "LAMBDA" => a.last().is_some_and(returns_array),
            _ => false,
        },
        _ => false,
    }
}

/// Goes through the tree once, bottom-up, with a stack of its own: chains
/// of operators and signs can be thousands long.
fn needs_array(e: &Expr) -> bool {
    use formula::BinOp;
    // For each node: (it gives several values, something in it needs the flag).
    fn node(e: &Expr, kids: &[(bool, bool)]) -> (bool, bool) {
        let any_needs = kids.iter().any(|k| k.1);
        match e {
            Expr::Ref(r) => (r.kind != formula::RefKind::Cell, false),
            Expr::Array(_) => (true, false),
            Expr::Bin(op, ..) => {
                let multi = kids.iter().any(|k| k.0);
                let is_ref_op = matches!(op, BinOp::Range | BinOp::Union | BinOp::Isect);
                (*op == BinOp::Range || multi, (!is_ref_op && multi) || any_needs)
            }
            Expr::Neg(_) | Expr::Pct(_) => (kids[0].0, kids[0].0 || any_needs),
            Expr::Pos(_) => (kids[0].0, any_needs),
            Expr::Func(n, _) => {
                let multi = matches!(n.as_str(), "FILTER" | "SORT" | "SORTBY" | "UNIQUE" | "SEQUENCE" | "TRANSPOSE" | "MMULT" | "ROW" | "COLUMN");
                if n == "SUMPRODUCT" {
                    return (multi, false);
                }
                // A range where the function takes one value: LEN(A1:A9),
                // IF(A1:A9, ...), VLOOKUP(A1:A9, ...). Current Excel stores
                // these as array formulas; without the flag, Excel picks one
                // cell of the range instead (SUM(LEN(A1:A9)) is #VALUE!).
                let scalar_fn = matches!(formula::functions::lookup(n), Some(formula::functions::Def { imp: formula::functions::Imp::S(_), .. }));
                let first_is_value = matches!(n.as_str(), "IF" | "IFERROR" | "IFNA" | "VLOOKUP" | "HLOOKUP" | "MATCH" | "XLOOKUP" | "XMATCH");
                (multi, (scalar_fn && kids.iter().any(|k| k.0)) || (first_is_value && kids.first().is_some_and(|k| k.0)) || any_needs)
            }
            _ => (false, false),
        }
    }
    fn kids(e: &Expr) -> Vec<&Expr> {
        match e {
            Expr::Bin(_, a, b) => vec![a, b],
            Expr::Neg(x) | Expr::Pos(x) | Expr::Pct(x) => vec![x],
            Expr::Func(_, args) => args.iter().collect(),
            _ => Vec::new(),
        }
    }
    let mut stack = vec![(e, false)];
    let mut done: Vec<(bool, bool)> = Vec::new();
    while let Some((e, ready)) = stack.pop() {
        let k = kids(e);
        if ready {
            let at = done.len() - k.len();
            let r = node(e, &done[at..]);
            done.truncate(at);
            done.push(r);
        } else {
            stack.push((e, true));
            stack.extend(k.into_iter().rev().map(|x| (x, false)));
        }
    }
    done.pop().is_some_and(|r| r.1)
}

/// Shared-string table being written.
struct SstOut {
    entries: Vec<SstEntry>,
    index: HashMap<String, u32>,
    orig_len: usize,
    used_new: bool,
}

impl SstOut {
    fn new(orig: &[SstEntry]) -> SstOut {
        let mut index = HashMap::new();
        for (i, e) in orig.iter().enumerate() {
            if e.raw.is_none() {
                index.entry(e.text.clone()).or_insert(i as u32);
            }
        }
        SstOut { entries: orig.to_vec(), index, orig_len: orig.len(), used_new: false }
    }
    fn get(&mut self, s: &str, keep: Option<u32>) -> u32 {
        if let Some(k) = keep {
            if self.entries.get(k as usize).is_some_and(|e| e.text == s) {
                return k;
            }
        }
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        let i = self.entries.len() as u32;
        self.entries.push(SstEntry { text: s.to_string(), raw: None });
        self.index.insert(s.to_string(), i);
        self.used_new = true;
        i
    }
    fn to_xml(&self, total_refs: usize) -> Vec<u8> {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        s.push_str(&format!("<sst xmlns=\"{NS_S}\" count=\"{}\" uniqueCount=\"{}\">", total_refs.max(self.entries.len()), self.entries.len()));
        for e in &self.entries {
            match &e.raw {
                Some(raw) => s.push_str(raw),
                None => {
                    let t = encode_escapes(&e.text);
                    let space = t.starts_with(char::is_whitespace) || t.ends_with(char::is_whitespace) || t.contains('\n');
                    s.push_str(if space { "<si><t xml:space=\"preserve\">" } else { "<si><t>" });
                    xml::escape_text(&t, &mut s);
                    s.push_str("</t></si>");
                }
            }
        }
        s.push_str("</sst>");
        s.into_bytes()
    }
}

fn sheet_data_xml(sheet: &Sheet, p: &str, sst: &mut SstOut, refs: &mut usize) -> String {
    let q = |n: &str| xml::qn(p, n);
    let mut s = String::with_capacity(64 * 1024);
    let members: std::collections::HashSet<(u32, u32)> = sheet
        .cells()
        .filter_map(|(r, c, cell)| cell.array.map(|a| (r, c, a)))
        .flat_map(|(r, c, a)| {
            let mut v = Vec::new();
            for rr in a.r0..=a.r1 {
                for cc in a.c0..=a.c1 {
                    if (rr, cc) != (r, c) {
                        v.push((rr, cc));
                    }
                }
            }
            v
        })
        .collect();
    s.push_str(&format!("<{}>", q("sheetData")));
    for (r, row) in &sheet.rows {
        if row.cells.is_empty() && row.height.is_none() && !row.hidden && row.extra_attrs.is_empty() {
            continue;
        }
        s.push_str(&format!("<{} r=\"{}\"", q("row"), r + 1));
        s.push_str(&row.extra_attrs);
        if let Some(h) = row.height {
            s.push_str(&format!(" ht=\"{}\" customHeight=\"1\"", num_str(h)));
        }
        if row.hidden {
            s.push_str(" hidden=\"1\"");
        }
        if row.cells.is_empty() {
            s.push_str("/>");
            continue;
        }
        s.push('>');
        for (c, cell) in &row.cells {
            let name = cell_name(*r, *c);
            let is_member = members.contains(&(*r, *c));
            let formula = if is_member { None } else { cell.formula.as_ref() };
            if formula.is_none() && cell.value.is_empty() && cell.style == 0 && cell.extra_attrs.is_empty() {
                continue;
            }
            let parsed = formula.and_then(|f| formula::parse(f).ok());
            let (arr, dynamic) = if formula.is_some() { array_target(cell, *r, *c, parsed.as_ref()) } else { (None, false) };
            s.push_str(&format!("<{} r=\"{}\"", q("c"), name));
            if cell.style != 0 {
                s.push_str(&format!(" s=\"{}\"", cell.style));
            }
            if dynamic {
                s.push_str(" cm=\"1\"");
            }
            let (t, v): (Option<&str>, Option<String>) = match &cell.value {
                Value::Empty => (None, None),
                Value::Number(n) => (None, Some(num_str(*n))),
                Value::Bool(b) => (Some("b"), Some(if *b { "1" } else { "0" }.into())),
                // #SPILL! and #CALC! are not valid cached values for Excel
                // versions without dynamic arrays, which then treat the whole
                // file as damaged. They are stored as #VALUE!; the formula
                // gives the real error again when it is calculated.
                Value::Error(formula::XlError::Spill | formula::XlError::Calc) => (Some("e"), Some("#VALUE!".into())),
                Value::Error(e) => (Some("e"), Some(e.as_str().into())),
                Value::Text(t) => {
                    if formula.is_some() {
                        (Some("str"), Some(encode_escapes(t)))
                    } else {
                        *refs += 1;
                        (Some("s"), Some(sst.get(t, cell.sst).to_string()))
                    }
                }
            };
            if let Some(t) = t {
                s.push_str(&format!(" t=\"{t}\""));
            }
            s.push_str(&cell.extra_attrs);
            if formula.is_none() && v.is_none() {
                s.push_str("/>");
                continue;
            }
            s.push('>');
            if let Some(f) = formula {
                let text = match &parsed {
                    Some(ast) => formula::to_string(ast, true),
                    None => f.trim_start_matches('=').to_string(),
                };
                match arr {
                    Some(a) => s.push_str(&format!("<{} t=\"array\" ref=\"{}\">", q("f"), a.name())),
                    None => s.push_str(&format!("<{}>", q("f"))),
                }
                xml::escape_text(&text, &mut s);
                s.push_str(&format!("</{}>", q("f")));
            }
            if let Some(v) = v {
                s.push_str(&format!("<{}>", q("v")));
                xml::escape_text(&v, &mut s);
                s.push_str(&format!("</{}>", q("v")));
            }
            s.push_str(&format!("</{}>", q("c")));
        }
        s.push_str(&format!("</{}>", q("row")));
    }
    s.push_str(&format!("</{}>", q("sheetData")));
    s
}

fn cols_xml(sheet: &Sheet, p: &str) -> String {
    if sheet.cols.is_empty() {
        return String::new();
    }
    let q = |n: &str| xml::qn(p, n);
    let mut s = format!("<{}>", q("cols"));
    for c in &sheet.cols {
        s.push_str(&format!("<{} min=\"{}\" max=\"{}\" width=\"{}\" customWidth=\"1\"", q("col"), c.min, c.max, num_str(c.width)));
        if c.hidden {
            s.push_str(" hidden=\"1\"");
        }
        s.push_str("/>");
    }
    s.push_str(&format!("</{}>", q("cols")));
    s
}

fn merges_xml(sheet: &Sheet, p: &str) -> String {
    if sheet.merges.is_empty() {
        return String::new();
    }
    let q = |n: &str| xml::qn(p, n);
    let mut s = format!("<{} count=\"{}\">", q("mergeCells"), sheet.merges.len());
    for m in &sheet.merges {
        s.push_str(&format!("<{} ref=\"{}\"/>", q("mergeCell"), m.name()));
    }
    s.push_str(&format!("</{}>", q("mergeCells")));
    s
}

fn dimension(sheet: &Sheet) -> String {
    match sheet.used_range() {
        Some(r) => r.name(),
        None => "A1".into(),
    }
}

/// Byte range of a top-level child element of the worksheet root.
fn element_range(src: &str, local_name: &str) -> Result<Option<(usize, usize)>, Error> {
    let mut r = Reader::new(src);
    let mut depth = 0;
    loop {
        match r.next()? {
            Event::Start { name, empty, .. } => {
                if depth == 1 && xml::local(name) == local_name {
                    let start = r.start;
                    if empty {
                        return Ok(Some((start, r.pos)));
                    }
                    r.skip_element()?;
                    return Ok(Some((start, r.pos)));
                }
                if !empty {
                    depth += 1;
                }
            }
            Event::End { .. } => depth -= 1,
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

/// Insert `frag` before the first top-level child whose name is in `before`,
/// or before the root's end tag.
fn insert_before(src: &str, frag: &str, before: &[&str]) -> Result<String, Error> {
    let mut r = Reader::new(src);
    let mut depth = 0;
    let mut root_end = None;
    loop {
        let ev = r.next()?;
        match ev {
            Event::Start { name, empty, .. } => {
                if depth == 1 && before.contains(&xml::local(name)) {
                    let at = r.start;
                    return Ok(format!("{}{}{}", &src[..at], frag, &src[at..]));
                }
                if !empty {
                    depth += 1;
                }
            }
            Event::End { .. } => {
                depth -= 1;
                if depth == 0 {
                    root_end = Some(r.start);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let at = root_end.ok_or_else(|| Error::new("xlsx: malformed worksheet"))?;
    Ok(format!("{}{}{}", &src[..at], frag, &src[at..]))
}

const AFTER_SHEETDATA: &[&str] = &[
    "sheetCalcPr",
    "sheetProtection",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

fn splice_sheet(orig: &str, sheet: &Sheet, cols_changed: bool, merges_changed: bool, sst: &mut SstOut, refs: &mut usize) -> Result<String, Error> {
    let doc_root_prefix = {
        let mut r = Reader::new(orig);
        let mut p = String::new();
        loop {
            match r.next()? {
                Event::Start { name, .. } => {
                    p = xml::prefix(name).to_string();
                    break;
                }
                Event::Eof => break,
                _ => {}
            }
        }
        p
    };
    let p = doc_root_prefix.as_str();
    let mut src = orig.to_string();
    // sheetData
    let data = sheet_data_xml(sheet, p, sst, refs);
    match element_range(&src, "sheetData")? {
        Some((a, b)) => src.replace_range(a..b, &data),
        None => src = insert_before(&src, &data, AFTER_SHEETDATA)?,
    }
    if merges_changed {
        let m = merges_xml(sheet, p);
        match element_range(&src, "mergeCells")? {
            Some((a, b)) => src.replace_range(a..b, &m),
            None => {
                if !m.is_empty() {
                    src = insert_before(&src, &m, &AFTER_SHEETDATA[9..])?;
                }
            }
        }
    }
    if cols_changed {
        let c = cols_xml(sheet, p);
        match element_range(&src, "cols")? {
            Some((a, b)) => src.replace_range(a..b, &c),
            None => {
                if !c.is_empty() {
                    src = insert_before(&src, &c, &["sheetData"])?;
                }
            }
        }
    }
    if let Some((a, b)) = element_range(&src, "dimension")? {
        let d = format!("<{} ref=\"{}\"/>", xml::qn(p, "dimension"), dimension(sheet));
        src.replace_range(a..b, &d);
    }
    Ok(src)
}

fn new_sheet_xml(sheet: &Sheet, sst: &mut SstOut, refs: &mut usize, drawing_rid: Option<&str>) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    s.push_str(&format!("<worksheet xmlns=\"{NS_S}\" xmlns:r=\"{NS_R}\">"));
    s.push_str(&format!("<dimension ref=\"{}\"/>", dimension(sheet)));
    s.push_str("<sheetViews><sheetView workbookViewId=\"0\"/></sheetViews>");
    s.push_str(&format!("<sheetFormatPr defaultRowHeight=\"{}\"/>", num_str(sheet.default_row_height)));
    s.push_str(&cols_xml(sheet, ""));
    s.push_str(&sheet_data_xml(sheet, "", sst, refs));
    s.push_str(&merges_xml(sheet, ""));
    s.push_str("<pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/>");
    if sheet.landscape {
        s.push_str("<pageSetup orientation=\"landscape\"/>");
    }
    if let Some(rid) = drawing_rid {
        s.push_str(&format!("<drawing r:id=\"{}\"/>", xml::esc(rid)));
    }
    s.push_str("</worksheet>");
    s
}

fn app_xml() -> Vec<u8> {
    let mut w = xml::Writer::new();
    w.open("Properties", &[("xmlns", "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties")]);
    w.leaf("Application", &[], "tinyoffice");
    w.close("Properties");
    w.finish()
}

fn names_xml(wb: &Workbook, p: &str) -> String {
    if wb.names.is_empty() {
        return String::new();
    }
    let q = |n: &str| xml::qn(p, n);
    let mut s = format!("<{}>", q("definedNames"));
    for n in &wb.names {
        s.push_str(&format!("<{} name=\"{}\"", q("definedName"), xml::esc(&n.name)));
        if let Some(i) = n.sheet {
            s.push_str(&format!(" localSheetId=\"{i}\""));
        }
        if n.hidden {
            s.push_str(" hidden=\"1\"");
        }
        s.push('>');
        xml::escape_text(&name_file_form(&n.formula), &mut s);
        s.push_str(&format!("</{}>", q("definedName")));
    }
    s.push_str(&format!("</{}>", q("definedNames")));
    s
}

/// A defined name's formula as Excel stores it: with the `_xlfn.` and
/// `_xlpm.` markers (`_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2)`) where the formula
/// needs them, and otherwise as it was given.
fn name_file_form(f: &str) -> String {
    let f = f.trim_start_matches('=');
    if f.contains("_xl") {
        return f.to_string();
    }
    match formula::parse(f) {
        Ok(ast) => {
            let file = formula::to_string(&ast, true);
            if file != formula::to_string(&ast, false) {
                file
            } else {
                f.to_string()
            }
        }
        Err(_) => f.to_string(),
    }
}

fn has_formulas(wb: &Workbook) -> bool {
    wb.sheets.iter().any(|s| s.cells().any(|(_, _, c)| c.formula.is_some()))
}

/// Write a workbook. Loaded workbooks keep every part they did not change.
pub fn write(wb: &Workbook) -> Result<Vec<u8>, Error> {
    match &wb.source {
        Some(src) => write_existing(wb, src),
        None => write_new(wb),
    }
}

fn write_new(wb: &Workbook) -> Result<Vec<u8>, Error> {
    let mut pkg = Package::new();
    pkg.add_rel("", opc::RT_OFFICE_DOC, "xl/workbook.xml", false);
    pkg.add_rel("", opc::RT_CORE, "docProps/core.xml", false);
    pkg.add_rel("", &format!("{RT_BASE}extended-properties"), "docProps/app.xml", false);
    pkg.write("docProps/core.xml", opc::core_props_xml("", ""));
    pkg.set_content_type("docProps/core.xml", CT_CORE);
    pkg.write("docProps/app.xml", app_xml());
    pkg.set_content_type("docProps/app.xml", CT_APP);
    let mut sst = SstOut::new(&[]);
    let mut refs = 0;
    let sheets = if wb.sheets.is_empty() { vec![Sheet::new("Sheet1")] } else { wb.sheets.clone() };
    let mut sheet_entries = String::new();
    for (i, sheet) in sheets.iter().enumerate() {
        let part = format!("xl/worksheets/sheet{}.xml", i + 1);
        let rid = pkg.add_rel("xl/workbook.xml", &format!("{RT_BASE}worksheet"), &format!("worksheets/sheet{}.xml", i + 1), false);
        let xmls = new_sheet_xml(sheet, &mut sst, &mut refs, None);
        pkg.write(&part, xmls.into_bytes());
        pkg.set_content_type(&part, CT_SHEET);
        let state = match sheet.visibility {
            Visibility::Visible => "",
            Visibility::Hidden => " state=\"hidden\"",
            Visibility::VeryHidden => " state=\"veryHidden\"",
        };
        sheet_entries.push_str(&format!("<sheet name=\"{}\" sheetId=\"{}\"{} r:id=\"{}\"/>", xml::esc(&sheet.name), i + 1, state, rid));
    }
    let rid_styles = pkg.add_rel("xl/workbook.xml", &format!("{RT_BASE}styles"), "styles.xml", false);
    let _ = rid_styles;
    pkg.write("xl/styles.xml", wb.styles.to_xml());
    pkg.set_content_type("xl/styles.xml", CT_STYLES);
    if !sst.entries.is_empty() {
        pkg.add_rel("xl/workbook.xml", &format!("{RT_BASE}sharedStrings"), "sharedStrings.xml", false);
        pkg.write("xl/sharedStrings.xml", sst.to_xml(refs));
        pkg.set_content_type("xl/sharedStrings.xml", CT_SST);
    }
    if writes_dynamic(wb) {
        ensure_metadata(&mut pkg, "xl/workbook.xml");
    }
    let mut w = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    w.push_str(&format!("<workbook xmlns=\"{NS_S}\" xmlns:r=\"{NS_R}\">"));
    w.push_str(if wb.date1904 { "<workbookPr date1904=\"1\"/>" } else { "<workbookPr/>" });
    w.push_str("<bookViews><workbookView/></bookViews>");
    w.push_str(&format!("<sheets>{sheet_entries}</sheets>"));
    w.push_str(&names_xml(wb, ""));
    if has_formulas(wb) {
        w.push_str("<calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/>");
    }
    w.push_str("</workbook>");
    pkg.write("xl/workbook.xml", w.into_bytes());
    pkg.set_content_type("xl/workbook.xml", CT_WORKBOOK);
    Ok(pkg.save())
}

fn write_existing(wb: &Workbook, src: &Source) -> Result<Vec<u8>, Error> {
    let mut pkg = src.pkg.clone();
    let mut sst = SstOut::new(&src.sst);
    let mut refs = 0;
    let mut formulas_changed = false;
    let mut new_sheet_entries: Vec<(usize, String)> = Vec::new();
    for (i, sheet) in wb.sheets.iter().enumerate() {
        let cols_changed = src.orig_cols.get(i).map_or(true, |c| *c != sheet.cols);
        let merges_changed = src.orig_merges.get(i).map_or(true, |m| *m != sheet.merges);
        match &sheet.part {
            Some(part) => {
                if !(sheet.dirty || cols_changed || merges_changed) {
                    continue;
                }
                if sheet.cells().any(|(_, _, c)| c.formula.is_some() && !c.from_file) {
                    formulas_changed = true;
                }
                let orig = pkg.read(part)?;
                let orig = xml::decode(&orig)?.into_owned();
                let out = splice_sheet(&orig, sheet, cols_changed, merges_changed, &mut sst, &mut refs)?;
                pkg.write(part, out.into_bytes());
            }
            None if i >= src.orig_sheet_names.len() => {
                let part = pkg.unique_name("xl/worksheets/sheet", "xml");
                let rel_target = opc::relative_target(&src.wb_part, &part);
                let rid = pkg.add_rel(&src.wb_part, &format!("{RT_BASE}worksheet"), &rel_target, false);
                let xmls = new_sheet_xml(sheet, &mut sst, &mut refs, None);
                pkg.write(&part, xmls.into_bytes());
                pkg.set_content_type(&part, CT_SHEET);
                if sheet.cells().any(|(_, _, c)| c.formula.is_some()) {
                    formulas_changed = true;
                }
                new_sheet_entries.push((i, rid));
            }
            None => {}
        }
    }
    if formulas_changed && writes_dynamic(wb) {
        ensure_metadata(&mut pkg, &src.wb_part);
    }
    // Shared strings: rewrite only when new strings were added.
    if sst.used_new || sst.entries.len() != sst.orig_len {
        let part = match &src.sst_part {
            Some(p) => p.clone(),
            None => {
                let part = "xl/sharedStrings.xml".to_string();
                let t = opc::relative_target(&src.wb_part, &part);
                pkg.add_rel(&src.wb_part, &format!("{RT_BASE}sharedStrings"), &t, false);
                pkg.set_content_type(&part, CT_SST);
                part
            }
        };
        pkg.write(&part, sst.to_xml(refs));
    }
    if wb.styles.has_new() {
        match &src.styles_part {
            Some(p) => {
                let mut d = pkg.read_xml(p)?;
                wb.styles.append_to(&mut d)?;
                pkg.write_xml(p, &d);
            }
            None => {
                let part = "xl/styles.xml".to_string();
                let t = opc::relative_target(&src.wb_part, &part);
                pkg.add_rel(&src.wb_part, &format!("{RT_BASE}styles"), &t, false);
                pkg.write(&part, wb.styles.to_xml());
                pkg.set_content_type(&part, CT_STYLES);
            }
        }
    }
    // Workbook part: new sheets, renamed sheets, names, recalculation flag.
    let renamed = wb.sheets.iter().zip(src.orig_sheet_names.iter()).any(|(s, n)| s.name != *n);
    let names_changed = wb.names != src.orig_names;
    if !new_sheet_entries.is_empty() || renamed || names_changed || formulas_changed {
        let mut d = pkg.read_xml(&src.wb_part)?;
        let p = d.root.prefix_for(NS_S).unwrap_or_default();
        let rp = d.root.prefix_for(NS_R);
        let rp = match rp {
            Some(r) => r,
            None => {
                d.root.set_attr("xmlns:r", NS_R);
                "r".to_string()
            }
        };
        if let Some(sheets) = d.root.child_mut(NS_S, "sheets") {
            // Renames.
            let mut idx = 0;
            for s in sheets.elements_mut() {
                if s.local() == "sheet" {
                    if let Some(ws) = wb.sheets.get(idx) {
                        if s.attr("name") != Some(ws.name.as_str()) {
                            s.set_attr("name", &ws.name);
                        }
                    }
                    idx += 1;
                }
            }
            let mut max_id: u32 = sheets.elements().filter_map(|s| s.attr("sheetId").and_then(|v| v.parse().ok())).max().unwrap_or(0);
            for (i, rid) in &new_sheet_entries {
                max_id += 1;
                let mut e = xml::Element::new_ns(&xml::qn(&p, "sheet"), NS_S);
                e.set_attr("name", &wb.sheets[*i].name);
                e.set_attr("sheetId", &max_id.to_string());
                e.attrs.push(xml::Attr { name: format!("{rp}:id"), ns: Some(std::rc::Rc::from(NS_R)), value: rid.clone() });
                sheets.push(e);
            }
        }
        if names_changed {
            d.root.children.retain(|n| !matches!(n, xml::Node::Element(e) if e.is(NS_S, "definedNames")));
            let frag = names_xml(wb, &p);
            if !frag.is_empty() {
                let wrapped = format!("<r xmlns{}=\"{}\">{}</r>", if p.is_empty() { String::new() } else { format!(":{p}") }, NS_S, frag);
                let el = Document::parse(&wrapped)?.root.elements().next().cloned().ok_or_else(|| Error::new("names"))?;
                let pos = d.root.children.iter().position(|n| matches!(n, xml::Node::Element(e) if matches!(e.local(), "calcPr" | "oleSize" | "customWorkbookViews" | "pivotCaches" | "smartTagPr" | "smartTagTypes" | "webPublishing" | "fileRecoveryPr" | "webPublishObjects" | "extLst")));
                match pos {
                    Some(i) => d.root.children.insert(i, xml::Node::Element(el)),
                    None => d.root.children.push(xml::Node::Element(el)),
                }
            }
        }
        if formulas_changed {
            match d.root.child_mut(NS_S, "calcPr") {
                Some(c) => c.set_attr("fullCalcOnLoad", "1"),
                None => {
                    let mut c = xml::Element::new_ns(&xml::qn(&p, "calcPr"), NS_S);
                    c.set_attr("calcId", "191029");
                    c.set_attr("fullCalcOnLoad", "1");
                    let pos = d.root.children.iter().position(|n| matches!(n, xml::Node::Element(e) if matches!(e.local(), "oleSize" | "customWorkbookViews" | "pivotCaches" | "smartTagPr" | "smartTagTypes" | "webPublishing" | "fileRecoveryPr" | "webPublishObjects" | "extLst")));
                    match pos {
                        Some(i) => d.root.children.insert(i, xml::Node::Element(c)),
                        None => d.root.children.push(xml::Node::Element(c)),
                    }
                }
            }
            // The calculation chain lists formula cells; drop it so Excel rebuilds it.
            let rels = pkg.rels(&src.wb_part);
            if let Some(cc) = rels.iter().find(|r| rel_kind(&r.rel_type) == "calcChain") {
                let part = opc::resolve_target(&src.wb_part, &cc.target);
                pkg.remove(&part);
                let kept: Vec<Rel> = rels.iter().filter(|r| r.id != cc.id).cloned().collect();
                pkg.set_rels(&src.wb_part, &kept);
            }
        }
        pkg.write_xml(&src.wb_part, &d);
    }
    Ok(pkg.save())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_workbook_roundtrip() {
        let mut wb = Workbook::new();
        let i = wb.add_sheet("Data");
        let s = &mut wb.sheets[i];
        s.set_value(0, 0, Value::Text("Name".into()));
        s.set_value(0, 1, Value::Number(1.5));
        s.set_value(1, 0, Value::Bool(true));
        s.set_value(1, 1, Value::Text(" padded ".into()));
        s.set_formula(2, 1, "SUM(B1:B2)");
        s.merges.push(Rect::new(3, 0, 3, 2));
        s.set_col_width(0, 20.0);
        let bytes = write(&wb).unwrap();
        let back = read(&bytes).unwrap();
        let s = &back.sheets[0];
        assert_eq!(s.name, "Data");
        assert_eq!(s.value(0, 0), &Value::Text("Name".into()));
        assert_eq!(s.value(0, 1), &Value::Number(1.5));
        assert_eq!(s.value(1, 0), &Value::Bool(true));
        assert_eq!(s.value(1, 1), &Value::Text(" padded ".into()));
        assert_eq!(s.get(2, 1).unwrap().formula.as_deref(), Some("SUM(B1:B2)"));
        assert_eq!(s.merges, vec![Rect::new(3, 0, 3, 2)]);
        assert_eq!(s.col_width(0), 20.0);
        // Deterministic.
        assert_eq!(write(&wb).unwrap(), bytes);
    }

    #[test]
    fn edit_keeps_untouched_bytes() {
        let mut wb = Workbook::new();
        wb.add_sheet("A");
        wb.add_sheet("B");
        wb.sheets[0].set_value(0, 0, Value::Number(1.0));
        wb.sheets[1].set_value(0, 0, Value::Text("keep".into()));
        let bytes = write(&wb).unwrap();
        let mut loaded = read(&bytes).unwrap();
        loaded.sheets[0].set_value(5, 5, Value::Number(42.0));
        let out = write(&loaded).unwrap();
        let p1 = Package::open(&bytes).unwrap();
        let p2 = Package::open(&out).unwrap();
        assert_eq!(p1.read("xl/worksheets/sheet2.xml").unwrap(), p2.read("xl/worksheets/sheet2.xml").unwrap());
        let back = read(&out).unwrap();
        assert_eq!(back.sheets[0].value(5, 5), &Value::Number(42.0));
        assert_eq!(back.sheets[1].value(0, 0), &Value::Text("keep".into()));
    }

    #[test]
    fn shared_formulas_expand() {
        let xml_src = format!(
            r#"<worksheet xmlns="{NS_S}"><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><f t="shared" ref="B1:B3" si="0">A1*2</f><v>2</v></c></row><row r="2"><c r="A2"><v>2</v></c><c r="B2"><f t="shared" si="0"/><v>4</v></c></row><row r="3"><c r="A3"><v>3</v></c><c r="B3"><f t="shared" si="0"/></c></row></sheetData></worksheet>"#
        );
        let mut s = Sheet::new("S");
        let mut w = Vec::new();
        read_sheet(xml_src.as_bytes(), &mut s, &[], &mut w).unwrap();
        assert_eq!(s.get(1, 1).unwrap().formula.as_deref(), Some("A2*2"));
        assert_eq!(s.get(2, 1).unwrap().formula.as_deref(), Some("A3*2"));
    }

    #[test]
    fn prefixes() {
        assert_eq!(strip_prefixes("_xlfn.XLOOKUP(A1,B:B,C:C)&\"_xlfn.\""), "XLOOKUP(A1,B:B,C:C)&\"_xlfn.\"");
        assert_eq!(strip_prefixes("_xlfn._xlws.SORT(A1:A3)"), "SORT(A1:A3)");
    }

    #[test]
    fn escapes() {
        assert_eq!(decode_escapes("a_x000D_b"), "a\rb");
        assert_eq!(encode_escapes("a\u{1}b"), "a_x0001_b");
        assert_eq!(decode_escapes(&encode_escapes("x_x0041_y")), "x_x0041_y");
    }

    #[test]
    fn array_heuristic() {
        let p = |s: &str| needs_array(&formula::parse(s).unwrap());
        assert!(p("SUM(A1:A3*2)"));
        assert!(!p("SUM(A1:A3)"));
        assert!(!p("SUMPRODUCT(A1:A3*B1:B3)"));
        assert!(!p("A1*2"));
        assert!(p("MAX(IF(A1:A3>1,A1:A3))"));
        assert!(p("SUM(LEN(A1:A3))"));
        assert!(p("CONCAT(LEFT(A1:A3,1))"));
        assert!(p("SUM(IF(A1:A3,1,0))"));
        assert!(p("SUM(VLOOKUP(A1:A3,D1:E9,2,FALSE))"));
        assert!(!p("LEN(A1)"));
        assert!(!p("VLOOKUP(A1,D1:E9,2,FALSE)"));
        assert!(!p("IF(A1>1,SUM(B1:B3),0)"));
    }
}
