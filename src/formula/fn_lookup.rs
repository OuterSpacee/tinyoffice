//! Lookup, reference and dynamic-array functions.

use super::criteria::{has_wildcards, wild_match};
use super::eval::{cmp_text, compare, to_bool, to_num, to_text, Area, Arr, Ctx, R, V};
use super::functions::{arr_arg, eval_arr, scalar, to_arr, Def, Imp};
use super::parse::{parse, Expr, XlError};
use crate::sheet::refs::{col_index, col_name, parse_cell, quote_sheet, split_sheet, MAX_COLS, MAX_ROWS};
use std::cmp::Ordering;
use std::rc::Rc;

const N: usize = 255;

#[rustfmt::skip] // one function per entry, kept compact
pub fn lookup(name: &str) -> Option<Def> {
    use Imp::*;
    let d = |min: usize, max: usize, imp: Imp| Some(Def { min, max, imp });
    match name {
        "VLOOKUP" => d(3, 4, C(|c, a| vhlookup(c, a, true))),
        "HLOOKUP" => d(3, 4, C(|c, a| vhlookup(c, a, false))),
        "LOOKUP" => d(2, 3, C(f_lookup)),
        "MATCH" => d(2, 3, C(f_match)),
        "XMATCH" => d(2, 4, C(f_xmatch)),
        "XLOOKUP" => d(3, 6, C(f_xlookup)),
        "INDEX" => d(1, 4, C(f_index)),
        "OFFSET" => d(3, 5, C(f_offset)),
        "INDIRECT" => d(1, 2, C(f_indirect)),
        "ROW" => d(0, 1, C(|c, a| rowcol(c, a, true))),
        "COLUMN" => d(0, 1, C(|c, a| rowcol(c, a, false))),
        "ROWS" => d(1, 1, C(|c, a| match c.eval(&a[0]) {
            V::Ref(r) => Ok(V::Num(r.rows() as f64)),
            V::Arr(x) => Ok(V::Num(x.rows as f64)),
            V::Err(e) => Err(e),
            V::Refs(_) => Err(XlError::Ref),
            _ => Ok(V::Num(1.0)),
        })),
        "COLUMNS" => d(1, 1, C(|c, a| match c.eval(&a[0]) {
            V::Ref(r) => Ok(V::Num(r.cols() as f64)),
            V::Arr(x) => Ok(V::Num(x.cols as f64)),
            V::Err(e) => Err(e),
            V::Refs(_) => Err(XlError::Ref),
            _ => Ok(V::Num(1.0)),
        })),
        "AREAS" => d(1, 1, C(|c, a| match c.eval(&a[0]) {
            V::Ref(_) => Ok(V::Num(1.0)),
            V::Refs(l) => Ok(V::Num(l.len() as f64)),
            V::Err(e) => Err(e),
            _ => Err(XlError::Value),
        })),
        "ADDRESS" => d(2, 5, S(f_address)),
        "FILTER" => d(2, 3, C(f_filter)),
        "SORT" => d(1, 4, C(f_sort)),
        "SORTBY" => d(2, N, C(f_sortby)),
        "UNIQUE" => d(1, 3, C(f_unique)),
        "TAKE" => d(2, 3, C(|c, a| take_drop(c, a, true))),
        "DROP" => d(2, 3, C(|c, a| take_drop(c, a, false))),
        "VSTACK" => d(1, N, C(|c, a| stack(c, a, true))),
        "HSTACK" => d(1, N, C(|c, a| stack(c, a, false))),
        "TOCOL" => d(1, 3, C(|c, a| to_line(c, a, true))),
        "TOROW" => d(1, 3, C(|c, a| to_line(c, a, false))),
        "CHOOSECOLS" => d(2, N, C(|c, a| choose_lines(c, a, false))),
        "CHOOSEROWS" => d(2, N, C(|c, a| choose_lines(c, a, true))),
        _ => None,
    }
}

fn arr_of(rows: usize, cols: usize, data: Vec<V>) -> V {
    V::Arr(Rc::new(Arr::new(rows, cols, data)))
}

/// Equality used by exact-match lookups: same type, text case-insensitive,
/// optional wildcards when the lookup value is text.
fn lookup_eq(x: &V, v: &V, wild: bool) -> bool {
    match (x, v) {
        (V::Num(a), V::Num(b)) => a == b,
        (V::Bool(a), V::Bool(b)) => a == b,
        (V::Str(a), V::Str(b)) => {
            if wild && has_wildcards(a) {
                wild_match(&a.to_lowercase().chars().collect::<Vec<_>>(), &b.to_lowercase().chars().collect::<Vec<_>>())
            } else {
                a.to_lowercase() == b.to_lowercase()
            }
        }
        (V::Err(a), V::Err(b)) => a == b,
        _ => false,
    }
}

fn same_type(a: &V, b: &V) -> bool {
    matches!((a, b), (V::Num(_), V::Num(_)) | (V::Str(_), V::Str(_)) | (V::Bool(_), V::Bool(_)))
}

fn ord(a: &V, b: &V) -> Ordering {
    match (a, b) {
        (V::Num(x), V::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (V::Str(x), V::Str(y)) => cmp_text(x, y),
        (V::Bool(x), V::Bool(y)) => x.cmp(y),
        _ => Ordering::Equal,
    }
}

/// Approximate match over a vector: index of the last value <= x (ascending)
/// or, with `desc`, the last value >= x. Only values of x's type take part.
fn approx(vals: &[V], x: &V, desc: bool) -> Option<usize> {
    let idx: Vec<usize> = (0..vals.len()).filter(|&i| same_type(&vals[i], x)).collect();
    if idx.is_empty() {
        return None;
    }
    let (mut lo, mut hi) = (0usize, idx.len());
    // Find first position where the value is "past" x.
    while lo < hi {
        let mid = (lo + hi) / 2;
        let o = ord(&vals[idx[mid]], x);
        let past = if desc { o == Ordering::Less } else { o == Ordering::Greater };
        if past {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    if lo == 0 {
        None
    } else {
        Some(idx[lo - 1])
    }
}

fn line(a: &Arr, i: usize, by_row: bool) -> Vec<V> {
    if by_row {
        (0..a.cols).map(|c| a.get(i, c).clone()).collect()
    } else {
        (0..a.rows).map(|r| a.get(r, i).clone()).collect()
    }
}

fn vhlookup(ctx: &mut Ctx, a: &[Expr], vertical: bool) -> R {
    single_value_table(&a[1])?;
    let x = eval_arr(ctx, &a[0]);
    let x = ctx.deref(x);
    let table = arr_arg(ctx, &a[1])?;
    let idx = super::functions::num_arg(ctx, &a[2])?.trunc();
    let approx_mode = if a.len() > 3 && !matches!(a[3], Expr::Missing) {
        let v = scalar(ctx, &a[3]);
        to_bool(&v)?
    } else {
        a.len() <= 3
    };
    if idx < 1.0 {
        return Err(XlError::Value);
    }
    let width = if vertical { table.cols } else { table.rows };
    let full_width = match ctx.eval(&a[1]) {
        V::Ref(r) => {
            if vertical {
                r.cols()
            } else {
                r.rows()
            }
        }
        _ => width,
    };
    if idx as usize > full_width {
        return Err(XlError::Ref);
    }
    let keys = line(&table, 0, !vertical);
    let one = |x: &V| -> V {
        if let V::Err(e) = x {
            return V::Err(*e);
        }
        let found = if approx_mode { approx(&keys, x, false) } else { keys.iter().position(|k| lookup_eq(x, k, true)) };
        match found {
            Some(i) => {
                let j = idx as usize - 1;
                if vertical {
                    if j < table.cols {
                        table.get(i, j).clone()
                    } else {
                        V::Blank
                    }
                } else if j < table.rows {
                    table.get(j, i).clone()
                } else {
                    V::Blank
                }
            }
            None => V::Err(XlError::NA),
        }
    };
    match &x {
        V::Arr(xs) => Ok(arr_of(xs.rows, xs.cols, xs.data.iter().map(one).collect())),
        other => match one(other) {
            V::Err(e) => Err(e),
            v => Ok(v),
        },
    }
}

fn f_lookup(ctx: &mut Ctx, a: &[Expr]) -> R {
    let x = scalar(ctx, &a[0]);
    if let V::Err(e) = x {
        return Err(e);
    }
    let lv = arr_arg(ctx, &a[1])?;
    if a.len() > 2 {
        let rv = arr_arg(ctx, &a[2])?;
        let keys: Vec<V> = lv.data.clone();
        let i = approx(&keys, &x, false).ok_or(XlError::NA)?;
        let res: Vec<V> = rv.data.clone();
        return Ok(res.get(i).cloned().unwrap_or(V::Err(XlError::NA)));
    }
    // Array form: search the first row or column, return from the last.
    let by_row = lv.cols > lv.rows;
    let keys = if by_row { line(&lv, 0, true) } else { line(&lv, 0, false) };
    let i = approx(&keys, &x, false).ok_or(XlError::NA)?;
    Ok(if by_row { lv.get(lv.rows - 1, i).clone() } else { lv.get(i, lv.cols - 1).clone() })
}

fn vector(ctx: &mut Ctx, e: &Expr) -> Result<Vec<V>, XlError> {
    let arr = arr_arg(ctx, e)?;
    if arr.rows > 1 && arr.cols > 1 {
        return Err(XlError::NA);
    }
    Ok(arr.data.clone())
}

/// Excel's answer when the table of VLOOKUP, HLOOKUP or MATCH is a single
/// value written in the formula instead of a range or an array: #N/A for a
/// number or TRUE/FALSE, #VALUE! for text (`MATCH(1,1,0)`, `VLOOKUP("a","a",1)`).
fn single_value_table(e: &Expr) -> Result<(), XlError> {
    match e {
        Expr::Num(_) | Expr::Bool(_) => Err(XlError::NA),
        Expr::Str(_) => Err(XlError::Value),
        _ => Ok(()),
    }
}

fn f_match(ctx: &mut Ctx, a: &[Expr]) -> R {
    single_value_table(&a[1])?;
    let x = eval_arr(ctx, &a[0]);
    let x = ctx.deref(x);
    let vals = vector(ctx, &a[1])?;
    let mt = if a.len() > 2 && !matches!(a[2], Expr::Missing) {
        super::functions::num_arg(ctx, &a[2])?
    } else if a.len() > 2 {
        0.0
    } else {
        1.0
    };
    let one = |x: &V| -> V {
        if let V::Err(e) = x {
            return V::Err(*e);
        }
        let r = if mt == 0.0 {
            vals.iter().position(|v| lookup_eq(x, v, true))
        } else if mt > 0.0 {
            approx(&vals, x, false)
        } else {
            approx(&vals, x, true)
        };
        r.map(|i| V::Num((i + 1) as f64)).unwrap_or(V::Err(XlError::NA))
    };
    match &x {
        V::Arr(xs) => Ok(arr_of(xs.rows, xs.cols, xs.data.iter().map(one).collect())),
        other => match one(other) {
            V::Err(e) => Err(e),
            v => Ok(v),
        },
    }
}

/// XMATCH/XLOOKUP core: position in `vals` for match/search modes.
fn xfind(vals: &[V], x: &V, match_mode: i64, search_mode: i64) -> Result<Option<usize>, XlError> {
    if let V::Err(e) = x {
        return Err(*e);
    }
    let order: Vec<usize> = if search_mode == -1 { (0..vals.len()).rev().collect() } else { (0..vals.len()).collect() };
    match search_mode {
        2 | -2 => {
            // Binary search on sorted data.
            let desc = search_mode == -2;
            if match_mode == 2 {
                return Err(XlError::Value);
            }
            let exact = vals.iter().position(|v| lookup_eq(x, v, false));
            if exact.is_some() {
                return Ok(exact);
            }
            return Ok(match match_mode {
                -1 => {
                    if desc {
                        // Next smaller in descending data: first value < x.
                        vals.iter().position(|v| same_type(v, x) && ord(v, x) == Ordering::Less)
                    } else {
                        approx(vals, x, false)
                    }
                }
                1 => {
                    if desc {
                        approx(vals, x, true)
                    } else {
                        vals.iter().position(|v| same_type(v, x) && ord(v, x) == Ordering::Greater)
                    }
                }
                _ => None,
            });
        }
        1 | -1 => {}
        _ => return Err(XlError::Value),
    }
    match match_mode {
        0 | 2 => Ok(order.into_iter().find(|&i| lookup_eq(x, &vals[i], match_mode == 2))),
        -1 | 1 => {
            if let Some(i) = order.iter().copied().find(|&i| lookup_eq(x, &vals[i], false)) {
                return Ok(Some(i));
            }
            let mut best: Option<usize> = None;
            for i in order {
                let v = &vals[i];
                if !same_type(v, x) {
                    continue;
                }
                let o = ord(v, x);
                let ok = if match_mode == -1 { o == Ordering::Less } else { o == Ordering::Greater };
                if ok {
                    best = match best {
                        None => Some(i),
                        Some(b) => {
                            let better = if match_mode == -1 { ord(v, &vals[b]) == Ordering::Greater } else { ord(v, &vals[b]) == Ordering::Less };
                            if better {
                                Some(i)
                            } else {
                                Some(b)
                            }
                        }
                    };
                }
            }
            Ok(best)
        }
        _ => Err(XlError::Value),
    }
}

fn opt_int(ctx: &mut Ctx, a: &[Expr], i: usize, default: i64) -> Result<i64, XlError> {
    if a.len() > i && !matches!(a[i], Expr::Missing) {
        Ok(super::functions::num_arg(ctx, &a[i])?.trunc() as i64)
    } else {
        Ok(default)
    }
}

fn f_xmatch(ctx: &mut Ctx, a: &[Expr]) -> R {
    let x = scalar(ctx, &a[0]);
    let vals = vector(ctx, &a[1]).map_err(|_| XlError::Value)?;
    let mm = opt_int(ctx, a, 2, 0)?;
    let sm = opt_int(ctx, a, 3, 1)?;
    match xfind(&vals, &x, mm, sm)? {
        Some(i) => Ok(V::Num((i + 1) as f64)),
        None => Err(XlError::NA),
    }
}

fn f_xlookup(ctx: &mut Ctx, a: &[Expr]) -> R {
    let x = scalar(ctx, &a[0]);
    let la = arr_arg(ctx, &a[1])?;
    let ra = arr_arg(ctx, &a[2])?;
    if la.rows > 1 && la.cols > 1 {
        return Err(XlError::Value);
    }
    let vertical = la.cols == 1 && !(la.rows == 1 && ra.rows == 1 && ra.cols > 1 && la.cols > 1);
    let vertical = if la.rows == 1 && la.cols > 1 { false } else { vertical };
    let mm = opt_int(ctx, a, 4, 0)?;
    let sm = opt_int(ctx, a, 5, 1)?;
    let vals = la.data.clone();
    match xfind(&vals, &x, mm, sm)? {
        Some(i) => {
            if vertical {
                if ra.cols == 1 {
                    Ok(ra.get(i, 0).clone())
                } else {
                    Ok(arr_of(1, ra.cols, line(&ra, i, true)))
                }
            } else if ra.rows == 1 {
                Ok(ra.get(0, i).clone())
            } else {
                Ok(arr_of(ra.rows, 1, line(&ra, i, false)))
            }
        }
        None => {
            if a.len() > 3 && !matches!(a[3], Expr::Missing) {
                Ok(ctx.eval(&a[3]))
            } else {
                Err(XlError::NA)
            }
        }
    }
}

fn f_index(ctx: &mut Ctx, a: &[Expr]) -> R {
    let base = eval_arr(ctx, &a[0]);
    let row = if a.len() > 1 && !matches!(a[1], Expr::Missing) { Some(super::functions::num_arg(ctx, &a[1])?.trunc()) } else { None };
    let col = if a.len() > 2 && !matches!(a[2], Expr::Missing) { Some(super::functions::num_arg(ctx, &a[2])?.trunc()) } else { None };
    let area_n = if a.len() > 3 { super::functions::num_arg(ctx, &a[3])?.trunc() } else { 1.0 };
    let area = match &base {
        V::Ref(r) => Some(*r),
        V::Refs(l) => {
            if area_n < 1.0 || area_n as usize > l.len() {
                return Err(XlError::Ref);
            }
            Some(l[area_n as usize - 1])
        }
        V::Err(e) => return Err(*e),
        _ => None,
    };
    if row.is_some_and(|r| r < 0.0) || col.is_some_and(|c| c < 0.0) {
        return Err(XlError::Value);
    }
    match area {
        Some(r) => {
            let (nr, nc) = (r.rows() as f64, r.cols() as f64);
            // A single index into a single row selects a column.
            let (ri, ci) = match (row, col) {
                (Some(x), None) if nr == 1.0 && nc > 1.0 => (0.0, x),
                (x, y) => (x.unwrap_or(0.0), y.unwrap_or(0.0)),
            };
            if ri > nr || ci > nc {
                return Err(XlError::Ref);
            }
            let (r0, r1) = if ri == 0.0 { (r.r0, r.r1) } else { (r.r0 + ri as u32 - 1, r.r0 + ri as u32 - 1) };
            let (c0, c1) = if ci == 0.0 { (r.c0, r.c1) } else { (r.c0 + ci as u32 - 1, r.c0 + ci as u32 - 1) };
            Ok(V::Ref(Area { sheet: r.sheet, r0, c0, r1, c1 }))
        }
        None => {
            let arr = to_arr(ctx, base)?;
            let (ri, ci) = match (row, col) {
                (Some(x), None) if arr.rows == 1 => (1.0, x),
                (x, y) => (x.unwrap_or(0.0), y.unwrap_or(if arr.cols == 1 { 1.0 } else { 0.0 })),
            };
            if ri as usize > arr.rows || ci as usize > arr.cols {
                return Err(XlError::Ref);
            }
            match (ri as usize, ci as usize) {
                (0, 0) => Ok(V::Arr(arr)),
                (0, c) => Ok(arr_of(arr.rows, 1, line(&arr, c - 1, false))),
                (r, 0) => Ok(arr_of(1, arr.cols, line(&arr, r - 1, true))),
                (r, c) => Ok(arr.get(r - 1, c - 1).clone()),
            }
        }
    }
}

fn f_offset(ctx: &mut Ctx, a: &[Expr]) -> R {
    let base = match ctx.eval(&a[0]) {
        V::Ref(r) => r,
        V::Err(e) => return Err(e),
        _ => return Err(XlError::Value),
    };
    let dr = super::functions::num_arg(ctx, &a[1])?.trunc() as i64;
    let dc = super::functions::num_arg(ctx, &a[2])?.trunc() as i64;
    let h = if a.len() > 3 && !matches!(a[3], Expr::Missing) { super::functions::num_arg(ctx, &a[3])?.trunc() as i64 } else { base.rows() as i64 };
    let w = if a.len() > 4 && !matches!(a[4], Expr::Missing) { super::functions::num_arg(ctx, &a[4])?.trunc() as i64 } else { base.cols() as i64 };
    if h == 0 || w == 0 {
        return Err(XlError::Ref);
    }
    let r0 = base.r0 as i64 + dr;
    let c0 = base.c0 as i64 + dc;
    let (r0, r1) = if h > 0 { (r0, r0 + h - 1) } else { (r0 + h + 1, r0) };
    let (c0, c1) = if w > 0 { (c0, c0 + w - 1) } else { (c0 + w + 1, c0) };
    if r0 < 0 || c0 < 0 || r1 >= MAX_ROWS as i64 || c1 >= MAX_COLS as i64 {
        return Err(XlError::Ref);
    }
    Ok(V::Ref(Area { sheet: base.sheet, r0: r0 as u32, c0: c0 as u32, r1: r1 as u32, c1: c1 as u32 }))
}

fn parse_r1c1(s: &str, cur: (u32, u32)) -> Option<(u32, u32)> {
    let u = s.to_ascii_uppercase();
    let b = u.strip_prefix('R')?;
    let (rpart, cpart) = b.split_once('C')?;
    let part = |p: &str, base: u32| -> Option<u32> {
        if p.is_empty() {
            return Some(base);
        }
        if let Some(inner) = p.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
            let d: i64 = inner.parse().ok()?;
            let v = base as i64 + d;
            return if v >= 0 { Some(v as u32) } else { None };
        }
        let n: u32 = p.parse().ok()?;
        if n == 0 {
            None
        } else {
            Some(n - 1)
        }
    };
    Some((part(rpart, cur.0)?, part(cpart, cur.1)?))
}

fn f_indirect(ctx: &mut Ctx, a: &[Expr]) -> R {
    let t = to_text(&scalar(ctx, &a[0]))?;
    let a1 = if a.len() > 1 && !matches!(a[1], Expr::Missing) { to_bool(&scalar(ctx, &a[1]))? } else { true };
    let (sheet, rest) = split_sheet(t.trim());
    let si = match &sheet {
        Some(s) => ctx.wb.sheet_index(s).ok_or(XlError::Ref)? as u32,
        None => ctx.cur.0,
    };
    let cur = (ctx.cur.1, ctx.cur.2);
    let parts: Vec<&str> = rest.split(':').collect();
    let cell_of = |p: &str| -> Option<(u32, u32)> {
        if a1 {
            parse_cell(p)
        } else {
            parse_r1c1(p, cur)
        }
    };
    match parts.len() {
        1 => {
            if let Some((r, c)) = cell_of(parts[0]) {
                return Ok(V::Ref(Area { sheet: si, r0: r, c0: c, r1: r, c1: c }));
            }
            // Maybe a defined name.
            if sheet.is_none() {
                if let Ok(e) = parse(parts[0]) {
                    if let Expr::Name(..) = e {
                        return match ctx.eval(&e) {
                            V::Ref(r) => Ok(V::Ref(r)),
                            V::Refs(l) => Ok(V::Refs(l)),
                            _ => Err(XlError::Ref),
                        };
                    }
                }
            }
            Err(XlError::Ref)
        }
        2 => {
            if let (Some(p), Some(q)) = (cell_of(parts[0]), cell_of(parts[1])) {
                return Ok(V::Ref(Area { sheet: si, r0: p.0.min(q.0), c0: p.1.min(q.1), r1: p.0.max(q.0), c1: p.1.max(q.1) }));
            }
            if a1 {
                let strip = |x: &str| x.trim_start_matches('$').to_string();
                if let (Some(c0), Some(c1)) = (col_index(&strip(parts[0])), col_index(&strip(parts[1]))) {
                    return Ok(V::Ref(Area { sheet: si, r0: 0, c0: c0.min(c1), r1: MAX_ROWS - 1, c1: c0.max(c1) }));
                }
                if let (Ok(r0), Ok(r1)) = (strip(parts[0]).parse::<u32>(), strip(parts[1]).parse::<u32>()) {
                    if r0 >= 1 && r1 >= 1 {
                        return Ok(V::Ref(Area { sheet: si, r0: r0.min(r1) - 1, c0: 0, r1: r0.max(r1) - 1, c1: MAX_COLS - 1 }));
                    }
                }
            }
            Err(XlError::Ref)
        }
        _ => Err(XlError::Ref),
    }
}

fn rowcol(ctx: &mut Ctx, a: &[Expr], row: bool) -> R {
    if a.is_empty() || matches!(a[0], Expr::Missing) {
        return Ok(V::Num(if row { ctx.cur.1 + 1 } else { ctx.cur.2 + 1 } as f64));
    }
    match ctx.eval(&a[0]) {
        V::Ref(r) => {
            let n = if row { r.rows() } else { r.cols() };
            if n == 1 || !ctx.array_mode {
                return Ok(V::Num(if row { r.r0 + 1 } else { r.c0 + 1 } as f64));
            }
            let start = if row { r.r0 } else { r.c0 } as f64 + 1.0;
            let data: Vec<V> = (0..n).map(|i| V::Num(start + i as f64)).collect();
            Ok(if row { arr_of(n, 1, data) } else { arr_of(1, n, data) })
        }
        V::Err(e) => Err(e),
        _ => Err(XlError::Value),
    }
}

fn f_address(_: &mut Ctx, a: &[V]) -> R {
    let r = to_num(&a[0])?.trunc();
    let c = to_num(&a[1])?.trunc();
    let abs = if a.len() > 2 && a[2] != V::Blank { to_num(&a[2])?.trunc() as i64 } else { 1 };
    let a1 = if a.len() > 3 && a[3] != V::Blank { to_bool(&a[3])? } else { true };
    if r < 1.0 || c < 1.0 || r > MAX_ROWS as f64 || c > MAX_COLS as f64 || !(1..=4).contains(&abs) {
        return Err(XlError::Value);
    }
    let (ra, ca) = match abs {
        1 => (true, true),
        2 => (true, false),
        3 => (false, true),
        _ => (false, false),
    };
    let body = if a1 {
        format!("{}{}{}{}", if ca { "$" } else { "" }, col_name(c as u32 - 1), if ra { "$" } else { "" }, r as u32)
    } else {
        let rp = if ra { format!("R{}", r as u32) } else { format!("R[{}]", r as u32) };
        let cp = if ca { format!("C{}", c as u32) } else { format!("C[{}]", c as u32) };
        format!("{rp}{cp}")
    };
    if a.len() > 4 && a[4] != V::Blank {
        let sh = to_text(&a[4])?;
        return Ok(V::Str(format!("{}!{}", address_sheet(&sh), body)));
    }
    Ok(V::Str(body))
}

/// The sheet part of an ADDRESS result, as Excel writes it: nothing for an
/// empty name, quotes when the name needs them, and `[Book1]Sheet1` left as
/// it is when the book and the sheet name are both plain.
fn address_sheet(sh: &str) -> String {
    if sh.is_empty() {
        return String::new();
    }
    if let Some((book, sheet)) = sh.strip_prefix('[').and_then(|r| r.split_once(']')) {
        let plain_book = !book.is_empty() && book.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.');
        if plain_book && !sheet.is_empty() && quote_sheet(sheet) == sheet {
            return sh.to_string();
        }
    }
    quote_sheet(sh)
}

fn f_filter(ctx: &mut Ctx, a: &[Expr]) -> R {
    let arr = arr_arg(ctx, &a[0])?;
    let inc = arr_arg(ctx, &a[1])?;
    let by_row = inc.cols == 1 && inc.rows == arr.rows;
    let by_col = inc.rows == 1 && inc.cols == arr.cols && !by_row;
    if !by_row && !by_col {
        return Err(XlError::Value);
    }
    let mut keep = Vec::new();
    for i in 0..inc.data.len() {
        match &inc.data[i] {
            V::Err(e) => return Err(*e),
            v => {
                if to_bool(v).unwrap_or(false) {
                    keep.push(i);
                }
            }
        }
    }
    if keep.is_empty() {
        if a.len() > 2 {
            return Ok(ctx.eval(&a[2]));
        }
        return Err(XlError::Calc);
    }
    if by_row {
        let mut data = Vec::new();
        for &r in &keep {
            data.extend(line(&arr, r, true));
        }
        Ok(arr_of(keep.len(), arr.cols, data))
    } else {
        let mut data = Vec::new();
        for r in 0..arr.rows {
            for &c in &keep {
                data.push(arr.get(r, c).clone());
            }
        }
        Ok(arr_of(arr.rows, keep.len(), data))
    }
}

fn sort_cmp(x: &V, y: &V) -> Ordering {
    // Numbers < text < logicals < errors < blanks (blanks last as in Excel).
    let rank = |v: &V| match v {
        V::Num(_) => 0,
        V::Str(_) => 1,
        V::Bool(_) => 2,
        V::Err(_) => 3,
        _ => 4,
    };
    let (a, b) = (rank(x), rank(y));
    if a != b {
        return a.cmp(&b);
    }
    compare(x, y).unwrap_or(Ordering::Equal)
}

fn f_sort(ctx: &mut Ctx, a: &[Expr]) -> R {
    let arr = arr_arg(ctx, &a[0])?;
    let idx = opt_int(ctx, a, 1, 1)?;
    let order = opt_int(ctx, a, 2, 1)?;
    let by_col = if a.len() > 3 && !matches!(a[3], Expr::Missing) { to_bool(&scalar(ctx, &a[3]))? } else { false };
    if order != 1 && order != -1 {
        return Err(XlError::Value);
    }
    let n = if by_col { arr.cols } else { arr.rows };
    let width = if by_col { arr.rows } else { arr.cols };
    if idx < 1 || idx as usize > width {
        return Err(XlError::Value);
    }
    let mut lines: Vec<Vec<V>> = (0..n).map(|i| line(&arr, i, !by_col)).collect();
    let k = idx as usize - 1;
    lines.sort_by(|p, q| {
        let o = sort_cmp(&p[k], &q[k]);
        if order == -1 {
            o.reverse()
        } else {
            o
        }
    });
    Ok(rebuild(lines, by_col))
}

fn rebuild(lines: Vec<Vec<V>>, by_col: bool) -> V {
    let n = lines.len();
    let w = lines.first().map_or(0, |l| l.len());
    if by_col {
        let mut data = Vec::with_capacity(n * w);
        for r in 0..w {
            for l in &lines {
                data.push(l[r].clone());
            }
        }
        arr_of(w, n, data)
    } else {
        arr_of(n, w, lines.into_iter().flatten().collect())
    }
}

fn f_sortby(ctx: &mut Ctx, a: &[Expr]) -> R {
    let arr = arr_arg(ctx, &a[0])?;
    let mut keys: Vec<(Rc<Arr>, i64)> = Vec::new();
    let mut i = 1;
    while i < a.len() {
        let k = arr_arg(ctx, &a[i])?;
        let o = opt_int(ctx, a, i + 1, 1)?;
        keys.push((k, o));
        i += 2;
    }
    let by_col = keys[0].0.rows == 1 && keys[0].0.cols > 1;
    let n = if by_col { arr.cols } else { arr.rows };
    for (k, _) in &keys {
        if k.data.len() != n {
            return Err(XlError::Value);
        }
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&p, &q| {
        for (k, o) in &keys {
            let c = sort_cmp(&k.data[p], &k.data[q]);
            if c != Ordering::Equal {
                return if *o == -1 { c.reverse() } else { c };
            }
        }
        Ordering::Equal
    });
    let lines: Vec<Vec<V>> = order.iter().map(|&i| line(&arr, i, !by_col)).collect();
    Ok(rebuild(lines, by_col))
}

fn f_unique(ctx: &mut Ctx, a: &[Expr]) -> R {
    let arr = arr_arg(ctx, &a[0])?;
    let by_col = if a.len() > 1 && !matches!(a[1], Expr::Missing) { to_bool(&scalar(ctx, &a[1]))? } else { false };
    let once = if a.len() > 2 && !matches!(a[2], Expr::Missing) { to_bool(&scalar(ctx, &a[2]))? } else { false };
    let n = if by_col { arr.cols } else { arr.rows };
    let lines: Vec<Vec<V>> = (0..n).map(|i| line(&arr, i, !by_col)).collect();
    let eq = |p: &Vec<V>, q: &Vec<V>| p.iter().zip(q.iter()).all(|(x, y)| lookup_eq(x, y, false) || (matches!(x, V::Blank) && matches!(y, V::Blank)));
    let mut out: Vec<Vec<V>> = Vec::new();
    for l in &lines {
        let count = lines.iter().filter(|m| eq(l, m)).count();
        if once && count != 1 {
            continue;
        }
        if !out.iter().any(|m| eq(l, m)) {
            out.push(l.clone());
        }
    }
    if out.is_empty() {
        return Err(XlError::Calc);
    }
    Ok(rebuild(out, by_col))
}

fn take_drop(ctx: &mut Ctx, a: &[Expr], take: bool) -> R {
    let arr = arr_arg(ctx, &a[0])?;
    let r = if !matches!(a[1], Expr::Missing) { Some(super::functions::num_arg(ctx, &a[1])?.trunc() as i64) } else { None };
    let c = if a.len() > 2 && !matches!(a[2], Expr::Missing) { Some(super::functions::num_arg(ctx, &a[2])?.trunc() as i64) } else { None };
    let range = |n: usize, k: Option<i64>| -> (usize, usize) {
        let n_i = n as i64;
        match k {
            None => (0, n),
            Some(k) => {
                if take {
                    if k >= 0 {
                        (0, k.min(n_i) as usize)
                    } else {
                        ((n_i + k).max(0) as usize, n)
                    }
                } else if k >= 0 {
                    (k.min(n_i) as usize, n)
                } else {
                    (0, (n_i + k).max(0) as usize)
                }
            }
        }
    };
    let (r0, r1) = range(arr.rows, r);
    let (c0, c1) = range(arr.cols, c);
    if r0 >= r1 || c0 >= c1 {
        return Err(XlError::Calc);
    }
    let mut data = Vec::new();
    for i in r0..r1 {
        for j in c0..c1 {
            data.push(arr.get(i, j).clone());
        }
    }
    Ok(arr_of(r1 - r0, c1 - c0, data))
}

fn stack(ctx: &mut Ctx, a: &[Expr], vertical: bool) -> R {
    let arrs: Vec<Rc<Arr>> = a.iter().map(|e| arr_arg(ctx, e)).collect::<Result<_, _>>()?;
    if vertical {
        let cols = arrs.iter().map(|x| x.cols).max().unwrap_or(1);
        let rows: usize = arrs.iter().map(|x| x.rows).sum();
        let mut data = Vec::with_capacity(rows * cols);
        for x in &arrs {
            for r in 0..x.rows {
                for c in 0..cols {
                    data.push(if c < x.cols { x.get(r, c).clone() } else { V::Err(XlError::NA) });
                }
            }
        }
        Ok(arr_of(rows, cols, data))
    } else {
        let rows = arrs.iter().map(|x| x.rows).max().unwrap_or(1);
        let cols: usize = arrs.iter().map(|x| x.cols).sum();
        let mut data = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            for x in &arrs {
                for c in 0..x.cols {
                    data.push(if r < x.rows { x.get(r, c).clone() } else { V::Err(XlError::NA) });
                }
            }
        }
        Ok(arr_of(rows, cols, data))
    }
}

fn to_line(ctx: &mut Ctx, a: &[Expr], col: bool) -> R {
    let arr = arr_arg(ctx, &a[0])?;
    let ignore = opt_int(ctx, a, 1, 0)?;
    let by_col = if a.len() > 2 && !matches!(a[2], Expr::Missing) { to_bool(&scalar(ctx, &a[2]))? } else { false };
    let mut vals = Vec::new();
    if by_col {
        for c in 0..arr.cols {
            for r in 0..arr.rows {
                vals.push(arr.get(r, c).clone());
            }
        }
    } else {
        vals = arr.data.clone();
    }
    vals.retain(|v| match ignore {
        1 => !matches!(v, V::Blank),
        2 => !v.is_err(),
        3 => !matches!(v, V::Blank) && !v.is_err(),
        _ => true,
    });
    if vals.is_empty() {
        return Err(XlError::Calc);
    }
    let n = vals.len();
    Ok(if col { arr_of(n, 1, vals) } else { arr_of(1, n, vals) })
}

fn choose_lines(ctx: &mut Ctx, a: &[Expr], rows: bool) -> R {
    let arr = arr_arg(ctx, &a[0])?;
    let n = if rows { arr.rows } else { arr.cols } as i64;
    let mut picks = Vec::new();
    for e in &a[1..] {
        let v = eval_arr(ctx, e);
        let v = ctx.deref(v);
        let items: Vec<V> = match v {
            V::Arr(x) => x.data.clone(),
            other => vec![other],
        };
        for it in items {
            let k = to_num(&it)?.trunc() as i64;
            let idx = if k > 0 { k - 1 } else { n + k };
            if k == 0 || idx < 0 || idx >= n {
                return Err(XlError::Value);
            }
            picks.push(idx as usize);
        }
    }
    let lines: Vec<Vec<V>> = picks.iter().map(|&i| line(&arr, i, rows)).collect();
    Ok(rebuild(lines, !rows))
}
