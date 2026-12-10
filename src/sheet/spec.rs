//! Workbooks to and from JSON, and sheets as Markdown tables.
//!
//! Spec accepted by [`from_json`] and [`apply`]:
//!
//! ```json
//! {"sheets": [{
//!    "name": "Invoice",
//!    "rows": [["Item", "Qty", "Price", "Total"], ["Widget", 2, 9.5, "=B2*C2"]],
//!    "start": "A1",
//!    "cells": {"F1": "Due", "G1": "2024-07-01"},
//!    "widths": {"A": 30, "D": 14},
//!    "styles": {"A1:D1": {"bold": true, "fill": "#DDEBF7"}, "C2:D9": {"num_fmt": "#,##0.00"}},
//!    "merge": ["A10:C10"],
//!    "landscape": false,
//!    "print_area": "A1:D20"
//!  }],
//!  "names": {"TaxRate": "Invoice!$B$12"}}
//! ```
//!
//! Strings starting with `=` are formulas, ISO dates (`2024-07-01`) become
//! dates, `null` clears a cell, other strings are text.

use super::refs::{self, cell_name, parse_cell, parse_rect, Rect};
use super::styles::{parse_hex, StyleSpec};
use super::{DefinedName, Sheet, Value, Workbook};
use crate::json::Json;
use crate::Error;

fn set_json(wb: &mut Workbook, si: usize, r: u32, c: u32, v: &Json) -> Result<(), Error> {
    match v {
        // null and "" leave the cell empty (keeping any style).
        Json::Null => {
            wb.sheets[si].clear(r, c);
        }
        Json::Str(s) if s.is_empty() => {
            wb.sheets[si].clear(r, c);
        }
        Json::Bool(b) => wb.sheets[si].set_value(r, c, Value::Bool(*b)),
        Json::Num(n) => wb.sheets[si].set_value(r, c, Value::Number(*n)),
        Json::Str(s) => {
            if s.starts_with('=') && s.len() > 1 {
                let f = &s[1..];
                crate::formula::parse_entered(f).map_err(|e| Error::new(format!("{}!{}: {}", wb.sheets[si].name, cell_name(r, c), e.0)))?;
                wb.sheets[si].set_formula(r, c, f);
            } else {
                let (val, fmt) = super::csv::infer(s);
                match (val, fmt) {
                    (Value::Number(n), Some(f)) => {
                        let old = wb.sheets[si].get(r, c).map_or(0, |x| x.style);
                        let st = wb.styles.intern(&StyleSpec { num_fmt: Some(f.into()), ..Default::default() }, old);
                        wb.sheets[si].set_value(r, c, Value::Number(n));
                        if let Some(cell) = wb.sheets[si].get_mut(r, c) {
                            cell.style = st;
                        }
                    }
                    _ => wb.sheets[si].set_value(r, c, Value::Text(s.clone())),
                }
            }
        }
        Json::Obj(_) => {
            // {"value": ..., "style": {...}} or {"formula": "..."}
            if let Some(f) = v.get_str("formula") {
                let f = f.trim_start_matches('=');
                crate::formula::parse_entered(f).map_err(|e| Error::new(format!("{}!{}: {}", wb.sheets[si].name, cell_name(r, c), e.0)))?;
                wb.sheets[si].set_formula(r, c, f);
            } else if let Some(x) = v.get("value") {
                set_json(wb, si, r, c, x)?;
            }
            if let Some(st) = v.get("style") {
                let spec = style_spec(st)?;
                let old = wb.sheets[si].get(r, c).map_or(0, |x| x.style);
                let idx = wb.styles.intern(&spec, old);
                if wb.sheets[si].get(r, c).is_none() {
                    wb.sheets[si].set_value(r, c, Value::Empty);
                }
                if let Some(cell) = wb.sheets[si].get_mut(r, c) {
                    cell.style = idx;
                }
            }
        }
        Json::Arr(_) => return Err(Error::new(format!("{}: a cell value cannot be an array", cell_name(r, c)))),
    }
    Ok(())
}

/// Style from `{"bold": true, "num_fmt": "0.00", "fill": "#FFEE00", "align": "right", ...}`.
pub fn style_spec(j: &Json) -> Result<StyleSpec, Error> {
    let color = |k: &str| -> Result<Option<u32>, Error> {
        match j.get_str(k) {
            Some(s) => parse_hex(s.trim_start_matches('#')).map(Some).ok_or_else(|| Error::new(format!("bad colour for {k}: {s:?}"))),
            None => Ok(None),
        }
    };
    let halign = j.get_str("align").or_else(|| j.get_str("halign")).map(String::from);
    if let Some(a) = &halign {
        if !matches!(a.as_str(), "left" | "center" | "right" | "justify" | "general" | "fill" | "centerContinuous" | "distributed") {
            return Err(Error::new(format!("bad align {a:?} (left, center, right)")));
        }
    }
    Ok(StyleSpec {
        num_fmt: j.get_str("num_fmt").or_else(|| j.get_str("format")).map(String::from),
        bold: j.get_bool("bold").unwrap_or(false),
        italic: j.get_bool("italic").unwrap_or(false),
        underline: j.get_bool("underline").unwrap_or(false),
        size: j.get_num("size"),
        font: j.get_str("font").map(String::from),
        color: color("color")?,
        fill: color("fill")?,
        border: j.get_bool("border").unwrap_or(false),
        halign,
        wrap: j.get_bool("wrap").unwrap_or(false),
    })
}

fn col_of(s: &str) -> Option<u32> {
    refs::col_index(s.trim())
}

/// Apply a sheet spec (see module docs) to sheet `si`.
fn apply_sheet(wb: &mut Workbook, si: usize, j: &Json) -> Result<(), Error> {
    let (r0, c0) = match j.get_str("start") {
        Some(s) => parse_cell(s).ok_or_else(|| Error::new(format!("bad start cell {s:?}")))?,
        None => (0, 0),
    };
    if let Some(rows) = j.get("rows") {
        let rows = rows.arr().ok_or_else(|| Error::new("\"rows\" must be an array of arrays"))?;
        for (ri, row) in rows.iter().enumerate() {
            match row {
                Json::Arr(cells) => {
                    for (ci, v) in cells.iter().enumerate() {
                        if !v.is_null() {
                            set_json(wb, si, r0 + ri as u32, c0 + ci as u32, v)?;
                        }
                    }
                }
                other => set_json(wb, si, r0 + ri as u32, c0, other)?,
            }
        }
    }
    if let Some(Json::Obj(cells)) = j.get("cells") {
        for (k, v) in cells {
            let (r, c) = parse_cell(k).ok_or_else(|| Error::new(format!("bad cell reference {k:?}")))?;
            set_json(wb, si, r, c, v)?;
        }
    }
    match j.get("widths") {
        Some(Json::Obj(ws)) => {
            for (k, v) in ws {
                let c = col_of(k).ok_or_else(|| Error::new(format!("bad column {k:?}")))?;
                wb.sheets[si].set_col_width(c, v.num().unwrap_or(8.43));
            }
        }
        Some(Json::Arr(ws)) => {
            for (i, v) in ws.iter().enumerate() {
                if let Some(w) = v.num() {
                    wb.sheets[si].set_col_width(c0 + i as u32, w);
                }
            }
        }
        _ => {}
    }
    if let Some(Json::Obj(st)) = j.get("styles") {
        for (rng, s) in st {
            let rect = parse_rect(rng).ok_or_else(|| Error::new(format!("bad range {rng:?}")))?;
            let spec = style_spec(s)?;
            for r in rect.r0..=rect.r1 {
                for c in rect.c0..=rect.c1 {
                    let old = wb.sheets[si].get(r, c).map_or(0, |x| x.style);
                    let idx = wb.styles.intern(&spec, old);
                    if wb.sheets[si].get(r, c).is_none() {
                        wb.sheets[si].set_value(r, c, Value::Empty);
                    }
                    if let Some(cell) = wb.sheets[si].get_mut(r, c) {
                        cell.style = idx;
                    }
                }
            }
            wb.sheets[si].dirty = true;
        }
    }
    if let Some(m) = j.get("merge").and_then(|m| m.arr()) {
        for x in m {
            let s = x.str().ok_or_else(|| Error::new("merge entries must be ranges like \"A1:C1\""))?;
            let rect = parse_rect(s).ok_or_else(|| Error::new(format!("bad merge range {s:?}")))?;
            let sh = &mut wb.sheets[si];
            if !sh.merges.iter().any(|m| m.intersect(&rect).is_some()) {
                sh.merges.push(rect);
                sh.dirty = true;
            }
        }
    }
    if let Some(l) = j.get_bool("landscape") {
        wb.sheets[si].landscape = l;
        wb.sheets[si].dirty = true;
    }
    if let Some(pa) = j.get_str("print_area") {
        let rect = parse_rect(&pa.replace('$', "")).ok_or_else(|| Error::new(format!("bad print_area {pa:?}")))?;
        let f = format!("{}!{}", refs::quote_sheet(&wb.sheets[si].name), abs(&rect));
        wb.names.retain(|n| !(n.name.eq_ignore_ascii_case("_xlnm.Print_Area") && n.sheet == Some(si)));
        wb.names.push(DefinedName { name: "_xlnm.Print_Area".into(), sheet: Some(si), formula: f, hidden: false });
    }
    Ok(())
}

fn abs(r: &Rect) -> String {
    let a = format!("${}${}", refs::col_name(r.c0), r.r0 + 1);
    if r.is_cell() {
        a
    } else {
        format!("{a}:${}${}", refs::col_name(r.c1), r.r1 + 1)
    }
}

fn apply_names(wb: &mut Workbook, j: &Json) -> Result<(), Error> {
    if let Some(Json::Obj(names)) = j.get("names") {
        for (k, v) in names {
            let f = v.str().ok_or_else(|| Error::new(format!("name {k}: value must be a reference string")))?;
            let f = f.trim_start_matches('=').to_string();
            let ast = crate::formula::parse(&f).map_err(|e| Error::new(format!("name {k}: {}", e.0)))?;
            crate::formula::parse::check_lambdas(&ast).map_err(|e| Error::new(format!("name {k}: {}", e.0)))?;
            wb.names.retain(|n| !(n.name.eq_ignore_ascii_case(k) && n.sheet.is_none()));
            wb.names.push(DefinedName { name: k.clone(), sheet: None, formula: f, hidden: false });
        }
    }
    Ok(())
}

/// Build a new workbook from a JSON spec.
pub fn from_json(j: &Json) -> Result<Workbook, Error> {
    let mut wb = Workbook::new();
    let sheets = match j.get("sheets") {
        Some(Json::Arr(a)) => a.clone(),
        Some(_) => return Err(Error::new("\"sheets\" must be an array")),
        None => vec![j.clone()],
    };
    for (i, s) in sheets.iter().enumerate() {
        let name = s.get_str("name").map(String::from).unwrap_or_else(|| format!("Sheet{}", i + 1));
        check_sheet_name(&name)?;
        let si = wb.add_sheet(&name);
        apply_sheet(&mut wb, si, s)?;
    }
    if wb.sheets.is_empty() {
        wb.add_sheet("Sheet1");
    }
    apply_names(&mut wb, j)?;
    Ok(wb)
}

fn check_sheet_name(name: &str) -> Result<(), Error> {
    if name.is_empty() || name.chars().count() > 31 || name.contains(['[', ']', ':', '*', '?', '/', '\\']) || name.starts_with('\'') {
        return Err(Error::new(format!("invalid sheet name {name:?} (1-31 characters, none of []:*?/\\)")));
    }
    Ok(())
}

/// Apply a spec to an existing workbook: sheets are matched by name (new
/// names are added). A top-level `{"Sheet1!A1": 5, "B2": "=A1*2"}` map of
/// cell assignments is also accepted.
pub fn apply(wb: &mut Workbook, j: &Json) -> Result<(), Error> {
    if let Some(Json::Arr(sheets)) = j.get("sheets") {
        for s in sheets {
            let name = s.get_str("name").unwrap_or("");
            let si = match wb.sheet_index(name) {
                Some(i) => i,
                None if name.is_empty() => 0,
                None => {
                    check_sheet_name(name)?;
                    wb.add_sheet(name)
                }
            };
            apply_sheet(wb, si, s)?;
        }
        apply_names(wb, j)?;
        return Ok(());
    }
    if let Json::Obj(m) = j {
        for (k, v) in m {
            if k == "names" {
                apply_names(wb, j)?;
                continue;
            }
            set_cell(wb, k, v)?;
        }
        return Ok(());
    }
    Err(Error::new("expected a workbook spec or a map of cell assignments"))
}

/// Set one cell (`Sheet!B2` or `B2` on the first sheet), or fill a range
/// with one value.
pub fn set_cell(wb: &mut Workbook, addr: &str, v: &Json) -> Result<(), Error> {
    let (sheet, rng) = refs::split_sheet(addr);
    let si = match &sheet {
        Some(s) => wb.sheet_index(s).ok_or_else(|| Error::new(format!("no sheet named {s:?}")))?,
        None => 0,
    };
    if wb.sheets.is_empty() {
        return Err(Error::new("workbook has no sheets"));
    }
    let rect = parse_rect(rng).ok_or_else(|| Error::new(format!("bad cell reference {addr:?}")))?;
    if let Json::Arr(rows) = v {
        // A 2-D array starting at the top-left cell.
        for (ri, row) in rows.iter().enumerate() {
            match row {
                Json::Arr(cells) => {
                    for (ci, x) in cells.iter().enumerate() {
                        set_json(wb, si, rect.r0 + ri as u32, rect.c0 + ci as u32, x)?;
                    }
                }
                x => set_json(wb, si, rect.r0 + ri as u32, rect.c0, x)?,
            }
        }
        return Ok(());
    }
    for r in rect.r0..=rect.r1 {
        for c in rect.c0..=rect.c1 {
            set_json(wb, si, r, c, v)?;
        }
    }
    Ok(())
}

pub fn value_json(v: &Value) -> Json {
    match v {
        Value::Empty => Json::Null,
        Value::Number(n) => Json::Num(*n),
        Value::Text(s) => Json::Str(s.clone()),
        Value::Bool(b) => Json::Bool(*b),
        Value::Error(e) => Json::obj().with("error", e.as_str()),
    }
}

/// The used part of a sheet (or `rect`) as JSON: rows of values plus a list
/// of formulas.
pub fn sheet_json(wb: &Workbook, si: usize, rect: Option<Rect>) -> Json {
    let s: &Sheet = &wb.sheets[si];
    let mut out = Json::obj().with("name", s.name.as_str());
    let rect = match rect.or_else(|| s.data_range()) {
        Some(r) => r,
        None => return out.with("range", Json::Null).with("rows", Json::Arr(vec![])),
    };
    out.set("range", rect.name());
    let mut rows = Vec::new();
    // Keys are unique cell names, so plain pushes keep this linear.
    let mut formulas: Vec<(String, Json)> = Vec::new();
    let mut formatted: Vec<(String, Json)> = Vec::new();
    for r in rect.r0..=rect.r1 {
        let mut row = Vec::new();
        for c in rect.c0..=rect.c1 {
            let v = s.value(r, c);
            row.push(value_json(v));
            if let Some(cell) = s.get(r, c) {
                if let Some(f) = &cell.formula {
                    formulas.push((cell_name(r, c), Json::from(format!("={f}"))));
                }
                if let Value::Number(_) = v {
                    let t = wb.format_value(v, cell.style);
                    if t != v.to_plain() {
                        formatted.push((cell_name(r, c), Json::from(t)));
                    }
                }
            }
        }
        rows.push(Json::Arr(row));
    }
    out.set("rows", Json::Arr(rows));
    if !formulas.is_empty() {
        out.set("formulas", Json::Obj(formulas));
    }
    if !formatted.is_empty() {
        out.set("formatted", Json::Obj(formatted));
    }
    out
}

pub fn to_json(wb: &Workbook, only: Option<usize>) -> Json {
    let mut sheets = Vec::new();
    for i in 0..wb.sheets.len() {
        if only.is_none() || only == Some(i) {
            sheets.push(sheet_json(wb, i, None));
        }
    }
    let mut out = Json::obj().with("sheets", Json::Arr(sheets));
    let names: Vec<(String, Json)> =
        wb.names.iter().filter(|n| !n.hidden && !n.name.starts_with("_xlnm.")).map(|n| (n.name.clone(), Json::Str(n.formula.clone()))).collect();
    if !names.is_empty() {
        out.set("names", Json::Obj(names));
    }
    out
}

fn md_cell(s: &str) -> String {
    s.replace('\\', "\\\\").replace('|', "\\|").replace('\n', "<br>")
}

/// A sheet as a GFM table of displayed (formatted) values. The first row
/// of the range is the header.
pub fn sheet_markdown(wb: &Workbook, si: usize, rect: Option<Rect>) -> String {
    let s = &wb.sheets[si];
    let rect = match rect.or_else(|| s.data_range()) {
        Some(r) => r,
        None => return "(empty sheet)\n".into(),
    };
    let mut out = String::new();
    for r in rect.r0..=rect.r1 {
        out.push('|');
        for c in rect.c0..=rect.c1 {
            if s.merge_at(r, c).is_some_and(|m| (m.r0, m.c0) != (r, c)) {
                out.push_str("  |");
                continue;
            }
            out.push(' ');
            out.push_str(&md_cell(&wb.display(si, r, c)));
            out.push_str(" |");
        }
        out.push('\n');
        if r == rect.r0 {
            out.push('|');
            for c in rect.c0..=rect.c1 {
                let numeric = (rect.r0 + 1..=rect.r1).any(|rr| matches!(s.value(rr, c), Value::Number(_)))
                    && (rect.r0 + 1..=rect.r1).all(|rr| matches!(s.value(rr, c), Value::Number(_) | Value::Empty));
                out.push_str(if numeric { " --: |" } else { " --- |" });
            }
            out.push('\n');
        }
    }
    out
}

pub fn to_markdown(wb: &Workbook, only: Option<usize>) -> String {
    let mut out = String::new();
    for i in 0..wb.sheets.len() {
        if only.is_some() && only != Some(i) {
            continue;
        }
        if only.is_none() {
            out.push_str(&format!("## {}\n\n", wb.sheets[i].name));
        }
        out.push_str(&sheet_markdown(wb, i, None));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_and_recalc() {
        let j = Json::parse(
            r#"{"sheets":[{"name":"S","rows":[["a",2,"=B1*3"],["d","2024-03-05",null]],"styles":{"B1":{"num_fmt":"0.00"}}}],"names":{"Two":"S!$B$1"}}"#,
        )
        .unwrap();
        let mut wb = from_json(&j).unwrap();
        wb.sheets[0].set_formula(2, 0, "Two+1");
        let rep = wb.recalc(&Default::default());
        assert_eq!(rep.errors.len(), 0);
        assert_eq!(wb.sheets[0].value(0, 2), &Value::Number(6.0));
        assert_eq!(wb.sheets[0].value(2, 0), &Value::Number(3.0));
        assert_eq!(wb.display(0, 0, 1), "2.00");
        assert_eq!(wb.display(0, 1, 1), "2024-03-05");
        let md = sheet_markdown(&wb, 0, None);
        assert!(md.starts_with("| a | 2.00 | 6 |\n| --- | --: | --- |\n"), "{md}");
        assert!(from_json(&Json::parse(r#"{"rows":[["=SUM("]]}"#).unwrap()).is_err());
    }
}
