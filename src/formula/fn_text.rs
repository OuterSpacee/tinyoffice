//! Text functions.

use super::criteria::wild_match;
use super::eval::{text_to_num, to_bool, to_num, to_text, Arr, Ctx, R, V};
use super::functions::{eval_arr, flatten, Def, Imp};
use super::parse::{Expr, XlError};
use crate::sheet::num::{number_to_text, round_half_up};
use crate::sheet::numfmt::NumFmt;
use std::rc::Rc;

const N: usize = 255;
const MAX_LEN: usize = 32767;

fn s(v: &V) -> Result<String, XlError> {
    to_text(v)
}

fn chars(t: &str) -> Vec<char> {
    t.chars().collect()
}

fn count_arg(a: &[V], i: usize, default: f64) -> Result<f64, XlError> {
    if a.len() > i {
        to_num(&a[i])
    } else {
        Ok(default)
    }
}

fn out(t: String) -> R {
    if t.chars().count() > MAX_LEN {
        Err(XlError::Value)
    } else {
        Ok(V::Str(t))
    }
}

#[rustfmt::skip] // one function per entry, kept compact
pub fn lookup(name: &str) -> Option<Def> {
    use Imp::*;
    let d = |min: usize, max: usize, imp: Imp| Some(Def { min, max, imp });
    match name {
        "CONCATENATE" => d(1, N, S(|_, a| {
            let mut r = String::new();
            for v in a {
                r.push_str(&s(v)?);
            }
            out(r)
        })),
        "CONCAT" => d(1, N, C(|c, a| {
            let mut r = String::new();
            for e in a {
                let v = eval_arr(c, e);
                let mut vals = Vec::new();
                flatten(c, v, &mut vals);
                for x in vals {
                    r.push_str(&s(&x)?);
                }
            }
            out(r)
        })),
        "TEXTJOIN" => d(3, N, C(f_textjoin)),
        "LEFT" | "LEFTB" => d(1, 2, S(|_, a| {
            let t = chars(&s(&a[0])?);
            let n = count_arg(a, 1, 1.0)?;
            if n < 0.0 {
                return Err(XlError::Value);
            }
            Ok(V::Str(t.iter().take(n as usize).collect()))
        })),
        "RIGHT" | "RIGHTB" => d(1, 2, S(|_, a| {
            let t = chars(&s(&a[0])?);
            let n = count_arg(a, 1, 1.0)?;
            if n < 0.0 {
                return Err(XlError::Value);
            }
            let n = (n as usize).min(t.len());
            Ok(V::Str(t[t.len() - n..].iter().collect()))
        })),
        "MID" | "MIDB" => d(3, 3, S(|_, a| {
            let t = chars(&s(&a[0])?);
            let start = to_num(&a[1])?.trunc();
            let n = to_num(&a[2])?.trunc();
            if start < 1.0 || n < 0.0 {
                return Err(XlError::Value);
            }
            let st = (start as usize - 1).min(t.len());
            Ok(V::Str(t[st..].iter().take(n as usize).collect()))
        })),
        "LEN" | "LENB" => d(1, 1, S(|_, a| Ok(V::Num(s(&a[0])?.chars().count() as f64)))),
        "LOWER" => d(1, 1, S(|_, a| Ok(V::Str(s(&a[0])?.to_lowercase())))),
        "UPPER" => d(1, 1, S(|_, a| Ok(V::Str(s(&a[0])?.to_uppercase())))),
        "PROPER" => d(1, 1, S(|_, a| {
            let t = s(&a[0])?;
            let mut r = String::with_capacity(t.len());
            let mut prev_letter = false;
            for ch in t.chars() {
                if ch.is_alphabetic() {
                    if prev_letter {
                        r.extend(ch.to_lowercase());
                    } else {
                        r.extend(ch.to_uppercase());
                    }
                    prev_letter = true;
                } else {
                    r.push(ch);
                    prev_letter = false;
                }
            }
            Ok(V::Str(r))
        })),
        "TRIM" => d(1, 1, S(|_, a| {
            let t = s(&a[0])?;
            Ok(V::Str(t.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")))
        })),
        "CLEAN" => d(1, 1, S(|_, a| Ok(V::Str(s(&a[0])?.chars().filter(|c| (*c as u32) >= 32).collect())))),
        "SUBSTITUTE" => d(3, 4, S(f_substitute)),
        "REPLACE" => d(4, 4, S(|_, a| {
            let t = chars(&s(&a[0])?);
            let start = to_num(&a[1])?.trunc();
            let n = to_num(&a[2])?.trunc();
            let new = s(&a[3])?;
            if start < 1.0 || n < 0.0 {
                return Err(XlError::Value);
            }
            let st = (start as usize - 1).min(t.len());
            let en = (st + n as usize).min(t.len());
            let mut r: String = t[..st].iter().collect();
            r.push_str(&new);
            r.extend(t[en..].iter());
            out(r)
        })),
        "FIND" => d(2, 3, S(|_, a| find(a, false))),
        "SEARCH" => d(2, 3, S(|_, a| find(a, true))),
        "REPT" => d(2, 2, S(|_, a| {
            let t = s(&a[0])?;
            let n = to_num(&a[1])?.trunc();
            if n < 0.0 || (t.chars().count() as f64) * n > MAX_LEN as f64 {
                return Err(XlError::Value);
            }
            Ok(V::Str(t.repeat(n as usize)))
        })),
        "EXACT" => d(2, 2, S(|_, a| Ok(V::Bool(s(&a[0])? == s(&a[1])?)))),
        "TEXT" => d(2, 2, S(|c, a| {
            let f = s(&a[1])?;
            let nf = NumFmt::parse(&f);
            match &a[0] {
                V::Num(n) => Ok(V::Str(nf.format(*n, c.date1904).text)),
                V::Bool(b) => Ok(V::Str(if *b { "TRUE" } else { "FALSE" }.into())),
                V::Blank => Ok(V::Str(nf.format(0.0, c.date1904).text)),
                V::Str(t) => match text_to_num(t) {
                    Some(n) => Ok(V::Str(nf.format(n, c.date1904).text)),
                    None => Ok(V::Str(nf.format_text(t).text)),
                },
                V::Err(e) => Err(*e),
                _ => Err(XlError::Value),
            }
        })),
        "VALUE" => d(1, 1, S(|_, a| match &a[0] {
            V::Num(n) => Ok(V::Num(*n)),
            V::Blank => Ok(V::Num(0.0)),
            V::Str(t) => text_to_num(t).map(V::Num).ok_or(XlError::Value),
            V::Bool(_) => Err(XlError::Value),
            V::Err(e) => Err(*e),
            _ => Err(XlError::Value),
        })),
        "NUMBERVALUE" => d(1, 3, S(|_, a| {
            let t = s(&a[0])?;
            let dec = if a.len() > 1 { s(&a[1])?.chars().next().unwrap_or('.') } else { '.' };
            let grp = if a.len() > 2 { s(&a[2])?.chars().next().unwrap_or(',') } else { ',' };
            if dec == grp {
                return Err(XlError::Value);
            }
            let mut norm = String::new();
            for ch in t.chars() {
                if ch == grp || ch.is_whitespace() {
                    continue;
                }
                if ch == dec {
                    norm.push('.');
                } else {
                    norm.push(ch);
                }
            }
            if norm.is_empty() {
                return Ok(V::Num(0.0));
            }
            crate::sheet::num::parse_number(&norm).map(V::Num).ok_or(XlError::Value)
        })),
        "FIXED" => d(1, 3, S(|_, a| {
            let x = to_num(&a[0])?;
            let dec = count_arg(a, 1, 2.0)?.trunc() as i32;
            let no_commas = if a.len() > 2 { to_bool(&a[2])? } else { false };
            Ok(V::Str(fixed(x, dec, !no_commas)))
        })),
        "DOLLAR" => d(1, 2, S(|_, a| {
            let x = to_num(&a[0])?;
            let dec = count_arg(a, 1, 2.0)?.trunc() as i32;
            let body = fixed(x.abs(), dec, true);
            Ok(V::Str(if x < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0') { format!("(${body})") } else { format!("${body}") }))
        })),
        "CHAR" => d(1, 1, S(|_, a| {
            let n = to_num(&a[0])?.trunc();
            if !(1.0..=255.0).contains(&n) {
                return Err(XlError::Value);
            }
            Ok(V::Str(crate::winansi::to_char(n as u8).unwrap_or(n as u8 as char).to_string()))
        })),
        "CODE" => d(1, 1, S(|_, a| {
            let t = s(&a[0])?;
            let ch = t.chars().next().ok_or(XlError::Value)?;
            Ok(V::Num(crate::winansi::from_char(ch).map(|b| b as f64).unwrap_or(63.0)))
        })),
        "UNICHAR" => d(1, 1, S(|_, a| {
            let n = to_num(&a[0])?.trunc();
            if n < 1.0 {
                return Err(XlError::Value);
            }
            char::from_u32(n as u32).map(|c| V::Str(c.to_string())).ok_or(XlError::Value)
        })),
        "UNICODE" => d(1, 1, S(|_, a| {
            let t = s(&a[0])?;
            t.chars().next().map(|c| V::Num(c as u32 as f64)).ok_or(XlError::Value)
        })),
        "TEXTBEFORE" => d(2, 6, S(|_, a| text_around(a, true))),
        "TEXTAFTER" => d(2, 6, S(|_, a| text_around(a, false))),
        "TEXTSPLIT" => d(2, 6, C(f_textsplit)),
        "VALUETOTEXT" => d(1, 2, S(|_, a| {
            let strict = count_arg(a, 1, 0.0)? == 1.0;
            Ok(V::Str(match &a[0] {
                V::Str(t) if strict => format!("\"{}\"", t.replace('"', "\"\"")),
                V::Err(e) => e.as_str().to_string(),
                other => s(other)?,
            }))
        })),
        _ => None,
    }
}

fn fixed(x: f64, dec: i32, commas: bool) -> String {
    let r = round_half_up(x, dec);
    let d = dec.max(0) as usize;
    let body = format!("{:.*}", d, r.abs());
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i.to_string(), Some(f.to_string())),
        None => (body.clone(), None),
    };
    let int = if commas {
        let ch: Vec<char> = int.chars().collect();
        let mut g = String::new();
        for (i, c) in ch.iter().enumerate() {
            if i > 0 && (ch.len() - i) % 3 == 0 {
                g.push(',');
            }
            g.push(*c);
        }
        g
    } else {
        int
    };
    let mut s = String::new();
    if r < 0.0 {
        s.push('-');
    }
    s.push_str(&int);
    if let Some(f) = frac {
        s.push('.');
        s.push_str(&f);
    }
    s
}

fn f_substitute(_: &mut Ctx, a: &[V]) -> R {
    let t = s(&a[0])?;
    let old = s(&a[1])?;
    let new = s(&a[2])?;
    if old.is_empty() {
        return Ok(V::Str(t));
    }
    if a.len() > 3 {
        let inst = to_num(&a[3])?.trunc();
        if inst < 1.0 {
            return Err(XlError::Value);
        }
        let mut count = 0;
        let mut start = 0;
        while let Some(pos) = t[start..].find(&old) {
            count += 1;
            let at = start + pos;
            if count == inst as usize {
                let mut r = t[..at].to_string();
                r.push_str(&new);
                r.push_str(&t[at + old.len()..]);
                return out(r);
            }
            start = at + old.len();
        }
        return Ok(V::Str(t));
    }
    out(t.replace(&old, &new))
}

fn find(a: &[V], search: bool) -> R {
    let needle = s(&a[0])?;
    let hay = s(&a[1])?;
    let start = count_arg(a, 2, 1.0)?.trunc();
    let hc: Vec<char> = hay.chars().collect();
    if start < 1.0 || start as usize > hc.len() + 1 {
        return Err(XlError::Value);
    }
    let st = start as usize - 1;
    if needle.is_empty() {
        return Ok(V::Num(start));
    }
    if search {
        let p: Vec<char> = needle.to_lowercase().chars().collect();
        let h: Vec<char> = hay.to_lowercase().chars().collect();
        // Try each start position; the pattern must match a prefix of the rest.
        for i in st..h.len() {
            for j in i..=h.len() {
                if wild_match(&p, &h[i..j]) {
                    return Ok(V::Num((i + 1) as f64));
                }
            }
        }
        Err(XlError::Value)
    } else {
        let n: Vec<char> = needle.chars().collect();
        if n.len() > hc.len() {
            return Err(XlError::Value);
        }
        for i in st..=hc.len() - n.len() {
            if hc[i..i + n.len()] == n[..] {
                return Ok(V::Num((i + 1) as f64));
            }
        }
        Err(XlError::Value)
    }
}

fn f_textjoin(ctx: &mut Ctx, a: &[Expr]) -> R {
    let dv = eval_arr(ctx, &a[0]);
    let mut delims = Vec::new();
    flatten(ctx, dv, &mut delims);
    let delims: Vec<String> = delims.iter().map(to_text).collect::<Result<_, _>>()?;
    let iv = super::functions::scalar(ctx, &a[1]);
    let ignore = to_bool(&iv)?;
    let mut parts: Vec<String> = Vec::new();
    for e in &a[2..] {
        let v = eval_arr(ctx, e);
        let mut vals = Vec::new();
        match v {
            V::Ref(area) => {
                // Include blanks inside the referenced block when not ignoring them.
                let a2 = ctx.clip(area);
                for r in a2.r0..=a2.r1 {
                    for c in a2.c0..=a2.c1 {
                        vals.push(ctx.cell(area.sheet, r, c));
                    }
                }
            }
            other => flatten(ctx, other, &mut vals),
        }
        for x in vals {
            let t = to_text(&x)?;
            if ignore && t.is_empty() {
                continue;
            }
            parts.push(t);
        }
    }
    let mut r = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 && !delims.is_empty() {
            r.push_str(&delims[(i - 1) % delims.len()]);
        }
        r.push_str(p);
    }
    out(r)
}

fn text_around(a: &[V], before: bool) -> R {
    let t = s(&a[0])?;
    let delim = s(&a[1])?;
    let inst = if a.len() > 2 && a[2] != V::Blank { to_num(&a[2])?.trunc() as i64 } else { 1 };
    let ci = if a.len() > 3 && a[3] != V::Blank { to_num(&a[3])? != 0.0 } else { false };
    let match_end = if a.len() > 4 && a[4] != V::Blank { to_num(&a[4])? != 0.0 } else { false };
    let not_found = if a.len() > 5 { Some(a[5].clone()) } else { None };
    if inst == 0 || t.chars().count() < (inst.unsigned_abs() as usize).min(1) {
        return Err(XlError::Value);
    }
    let (ht, hd) = if ci { (t.to_lowercase(), delim.to_lowercase()) } else { (t.clone(), delim.clone()) };
    let mut positions: Vec<usize> = Vec::new();
    if hd.is_empty() {
        positions = vec![if inst > 0 { 0 } else { ht.len() }];
    } else {
        let mut st = 0;
        while let Some(p) = ht[st..].find(&hd) {
            positions.push(st + p);
            st += p + hd.len();
        }
    }
    let pick = if inst > 0 {
        positions.get(inst as usize - 1).copied().or(if match_end && positions.len() + 1 == inst as usize { Some(ht.len()) } else { None })
    } else {
        let k = (-inst) as usize;
        if k <= positions.len() {
            Some(positions[positions.len() - k])
        } else if match_end && k == positions.len() + 1 {
            Some(0)
        } else {
            None
        }
    };
    match pick {
        Some(p) => {
            let dl = if hd.is_empty() || p == ht.len() || (p == 0 && match_end && inst < 0 && !ht.starts_with(&hd)) { 0 } else { hd.len() };
            Ok(V::Str(if before { t[..p].to_string() } else { t[(p + dl).min(t.len())..].to_string() }))
        }
        None => match not_found {
            Some(v) => Ok(v),
            None => Err(XlError::NA),
        },
    }
}

fn f_textsplit(ctx: &mut Ctx, a: &[Expr]) -> R {
    let t = to_text(&super::functions::scalar(ctx, &a[0]))?;
    let col_d = if !matches!(a[1], Expr::Missing) { Some(to_text(&super::functions::scalar(ctx, &a[1]))?) } else { None };
    let row_d = if a.len() > 2 && !matches!(a[2], Expr::Missing) { Some(to_text(&super::functions::scalar(ctx, &a[2]))?) } else { None };
    let ignore = if a.len() > 3 && !matches!(a[3], Expr::Missing) { to_bool(&super::functions::scalar(ctx, &a[3]))? } else { false };
    let pad = if a.len() > 5 { super::functions::scalar(ctx, &a[5]) } else { V::Err(XlError::NA) };
    let split = |s: &str, d: &Option<String>| -> Vec<String> {
        match d {
            Some(d) if !d.is_empty() => s.split(d.as_str()).map(|x| x.to_string()).filter(|x| !(ignore && x.is_empty())).collect(),
            _ => vec![s.to_string()],
        }
    };
    let rows: Vec<Vec<String>> = split(&t, &row_d).iter().map(|r| split(r, &col_d)).collect();
    let nr = rows.len().max(1);
    let nc = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let mut data = Vec::with_capacity(nr * nc);
    for r in &rows {
        for c in 0..nc {
            data.push(match r.get(c) {
                Some(x) => V::Str(x.clone()),
                None => pad.clone(),
            });
        }
    }
    Ok(V::Arr(Rc::new(Arr::new(nr, nc, data))))
}

#[allow(dead_code)]
fn num_text(n: f64) -> String {
    number_to_text(n)
}
