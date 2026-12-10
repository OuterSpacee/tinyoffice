//! Date and time functions (serial dates, 1900 or 1904 system).

use super::eval::{text_to_num, to_num, to_text, Ctx, R, V};
use super::functions::{numbers, scalar, Def, Imp};
use super::parse::{Expr, XlError};
use crate::sheet::dates::{self, date_fn, days_in_month, from_serial, is_leap, time_parts};

fn serial(c: &Ctx, v: &V) -> Result<f64, XlError> {
    let x = match v {
        V::Str(t) => {
            let n = text_to_num(t).ok_or(XlError::Value)?;
            if c.date1904 {
                // Text dates were parsed in the 1900 system.
                n - 1462.0
            } else {
                n
            }
        }
        other => to_num(other)?,
    };
    if x < 0.0 {
        return Err(XlError::Num);
    }
    Ok(x)
}

fn ymd(c: &Ctx, x: f64) -> Result<(i64, u32, u32), XlError> {
    from_serial(x, c.date1904).ok_or(XlError::Num)
}

fn mk(c: &Ctx, y: i64, m: u32, d: u32) -> Result<f64, XlError> {
    date_fn(y as f64, m as f64, d as f64, c.date1904).ok_or(XlError::Num)
}

/// Day of week 0 = Sunday for a serial.
fn dow(c: &Ctx, x: f64) -> u32 {
    let s = x.floor() as i64;
    if c.date1904 {
        ((s + 5).rem_euclid(7)) as u32
    } else {
        ((s + 6).rem_euclid(7)) as u32
    }
}

#[rustfmt::skip] // one function per entry, kept compact
pub fn lookup(name: &str) -> Option<Def> {
    use Imp::*;
    let d = |min: usize, max: usize, imp: Imp| Some(Def { min, max, imp });
    match name {
        "DATE" => d(3, 3, S(|c, a| {
            let v = date_fn(to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, c.date1904).ok_or(XlError::Num)?;
            Ok(V::Num(v))
        })),
        "TIME" => d(3, 3, S(|_, a| {
            let h = to_num(&a[0])?.trunc();
            let m = to_num(&a[1])?.trunc();
            let s = to_num(&a[2])?.trunc();
            let total = h * 3600.0 + m * 60.0 + s;
            if total < 0.0 || h > 32767.0 {
                return Err(XlError::Num);
            }
            Ok(V::Num((total % 86400.0) / 86400.0))
        })),
        "TODAY" => d(0, 0, S(|c, _| c.now.map(|n| V::Num(n.floor())).ok_or(XlError::NA))),
        "NOW" => d(0, 0, S(|c, _| c.now.map(V::Num).ok_or(XlError::NA))),
        "YEAR" => d(1, 1, S(|c, a| Ok(V::Num(ymd(c, serial(c, &a[0])?)?.0 as f64)))),
        "MONTH" => d(1, 1, S(|c, a| Ok(V::Num(ymd(c, serial(c, &a[0])?)?.1 as f64)))),
        "DAY" => d(1, 1, S(|c, a| Ok(V::Num(ymd(c, serial(c, &a[0])?)?.2 as f64)))),
        "HOUR" => d(1, 1, S(|c, a| Ok(V::Num(time_parts(serial(c, &a[0])?).0 as f64)))),
        "MINUTE" => d(1, 1, S(|c, a| Ok(V::Num(time_parts(serial(c, &a[0])?).1 as f64)))),
        "SECOND" => d(1, 1, S(|c, a| {
            let (_, _, s, ms, _) = time_parts(serial(c, &a[0])?);
            Ok(V::Num(if ms >= 500 { (s + 1) as f64 } else { s as f64 }))
        })),
        "WEEKDAY" => d(1, 2, S(|c, a| {
            let x = serial(c, &a[0])?;
            let t = if a.len() > 1 { to_num(&a[1])?.trunc() as i64 } else { 1 };
            let w = dow(c, x) as i64; // 0 = Sunday
            let r = match t {
                1 | 17 => w + 1,
                2 | 11 => (w + 6) % 7 + 1,
                3 => (w + 6) % 7,
                12 => (w + 5) % 7 + 1,
                13 => (w + 4) % 7 + 1,
                14 => (w + 3) % 7 + 1,
                15 => (w + 2) % 7 + 1,
                16 => (w + 1) % 7 + 1,
                _ => return Err(XlError::Num),
            };
            Ok(V::Num(r as f64))
        })),
        "WEEKNUM" => d(1, 2, S(|c, a| {
            let x = serial(c, &a[0])?.floor();
            let t = if a.len() > 1 { to_num(&a[1])?.trunc() as i64 } else { 1 };
            if t == 21 {
                return Ok(V::Num(iso_week(c, x)? as f64));
            }
            let start = match t {
                1 | 17 => 0,
                2 | 11 => 1,
                12 => 2,
                13 => 3,
                14 => 4,
                15 => 5,
                16 => 6,
                _ => return Err(XlError::Num),
            };
            let (y, _, _) = ymd(c, x)?;
            let jan1 = mk(c, y, 1, 1)?;
            let offset = (dow(c, jan1) as i64 - start).rem_euclid(7);
            let w = ((x - jan1) as i64 + offset) / 7 + 1;
            Ok(V::Num(w as f64))
        })),
        "ISOWEEKNUM" => d(1, 1, S(|c, a| Ok(V::Num(iso_week(c, serial(c, &a[0])?.floor())? as f64)))),
        "EDATE" => d(2, 2, S(|c, a| {
            let x = serial(c, &a[0])?;
            let m = to_num(&a[1])?.trunc() as i64;
            let (y, mo, dd) = ymd(c, x)?;
            let total = y * 12 + (mo as i64 - 1) + m;
            let (ny, nm) = (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32);
            let nd = dd.min(days_in_month(ny, nm)).max(1);
            Ok(V::Num(mk(c, ny, nm, nd)?))
        })),
        "EOMONTH" => d(2, 2, S(|c, a| {
            let x = serial(c, &a[0])?;
            let m = to_num(&a[1])?.trunc() as i64;
            let (y, mo, _) = ymd(c, x)?;
            let total = y * 12 + (mo as i64 - 1) + m;
            let (ny, nm) = (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32);
            Ok(V::Num(mk(c, ny, nm, days_in_month(ny, nm))?))
        })),
        "DATEDIF" => d(3, 3, S(f_datedif)),
        "DAYS" => d(2, 2, S(|c, a| Ok(V::Num(serial(c, &a[0])?.floor() - serial(c, &a[1])?.floor())))),
        "DAYS360" => d(2, 3, S(|c, a| {
            let s = serial(c, &a[0])?;
            let e = serial(c, &a[1])?;
            let eu = if a.len() > 2 { super::eval::to_bool(&a[2])? } else { false };
            Ok(V::Num(days360(c, s, e, eu)?))
        })),
        "NETWORKDAYS" => d(2, 3, C(|c, a| networkdays(c, &a[0], &a[1], None, a.get(2)))),
        "NETWORKDAYS.INTL" => d(2, 4, C(|c, a| networkdays(c, &a[0], &a[1], a.get(2), a.get(3)))),
        "WORKDAY" => d(2, 3, C(|c, a| workday(c, &a[0], &a[1], None, a.get(2)))),
        "WORKDAY.INTL" => d(2, 4, C(|c, a| workday(c, &a[0], &a[1], a.get(2), a.get(3)))),
        "DATEVALUE" => d(1, 1, S(|c, a| {
            let t = to_text(&a[0])?;
            let v = dates::parse_date(&t, c.date1904).ok_or(XlError::Value)?;
            Ok(V::Num(v.floor()))
        })),
        "TIMEVALUE" => d(1, 1, S(|_, a| {
            let t = to_text(&a[0])?;
            if let Some(v) = dates::parse_time(&t) {
                return Ok(V::Num(v - v.floor()));
            }
            // "date time": take the time part directly, so the result is not
            // disturbed by subtracting a large date serial.
            let t = t.trim();
            for (i, ch) in t.char_indices() {
                if ch == ' ' && dates::parse_date(t[..i].trim(), false).is_some() {
                    if let Some(v) = dates::parse_time(t[i..].trim()) {
                        return Ok(V::Num(v - v.floor()));
                    }
                }
            }
            let v = dates::parse_date(t, false).ok_or(XlError::Value)?;
            Ok(V::Num(v - v.floor()))
        })),
        "YEARFRAC" => d(2, 3, S(|c, a| {
            let mut s = serial(c, &a[0])?.floor();
            let mut e = serial(c, &a[1])?.floor();
            let basis = if a.len() > 2 { to_num(&a[2])?.trunc() as i64 } else { 0 };
            if !(0..=4).contains(&basis) {
                return Err(XlError::Num);
            }
            if s > e {
                std::mem::swap(&mut s, &mut e);
            }
            Ok(V::Num(yearfrac(c, s, e, basis)?))
        })),
        _ => None,
    }
}

fn iso_week(c: &Ctx, x: f64) -> Result<i64, XlError> {
    // Thursday of the same ISO week decides the year.
    let w = (dow(c, x) as i64 + 6) % 7; // 0 = Monday
    let thursday = x - w as f64 + 3.0;
    let (y, _, _) = ymd(c, thursday)?;
    let jan1 = mk(c, y, 1, 1)?;
    Ok(((thursday - jan1) / 7.0).floor() as i64 + 1)
}

fn f_datedif(c: &mut Ctx, a: &[V]) -> R {
    let s = serial(c, &a[0])?.floor();
    let e = serial(c, &a[1])?.floor();
    let unit = to_text(&a[2])?.to_ascii_uppercase();
    if s > e {
        return Err(XlError::Num);
    }
    let (y1, m1, d1) = ymd(c, s)?;
    let (y2, m2, d2) = ymd(c, e)?;
    let months = (y2 - y1) * 12 + (m2 as i64 - m1 as i64) - if d2 < d1 { 1 } else { 0 };
    Ok(V::Num(match unit.as_str() {
        "Y" => (months / 12) as f64,
        "M" => months as f64,
        "D" => e - s,
        "YM" => (months % 12) as f64,
        "MD" => {
            if d2 >= d1 {
                (d2 - d1) as f64
            } else {
                // Days from d1 in the previous month to d2.
                let (py, pm) = if m2 == 1 { (y2 - 1, 12) } else { (y2, m2 - 1) };
                (days_in_month(py, pm) as i64 - d1 as i64 + d2 as i64).max(0) as f64
            }
        }
        "YD" => {
            let years = months / 12;
            let anniv_total = y1 * 12 + (m1 as i64 - 1) + years * 12;
            let (ay, am) = (anniv_total.div_euclid(12), (anniv_total.rem_euclid(12) + 1) as u32);
            let ad = d1.min(days_in_month(ay, am));
            let an = mk(c, ay, am, ad)?;
            e - an
        }
        _ => return Err(XlError::Num),
    }))
}

fn days360(c: &Ctx, s: f64, e: f64, european: bool) -> Result<f64, XlError> {
    let (y1, m1, mut d1) = ymd(c, s)?;
    let (y2, mut m2, mut d2) = ymd(c, e)?;
    let mut y2 = y2;
    if european {
        d1 = d1.min(30);
        d2 = d2.min(30);
    } else {
        let last1 = d1 == days_in_month(y1, m1) || (m1 == 2 && d1 >= 28 && d1 == days_in_month(y1, 2));
        if last1 {
            d1 = 30;
        }
        if d2 == 31 && d1 < 30 {
            // End date becomes the 1st of the next month.
            d2 = 1;
            if m2 == 12 {
                m2 = 1;
                y2 += 1;
            } else {
                m2 += 1;
            }
        } else if d2 == 31 {
            d2 = 30;
        }
    }
    Ok(((y2 - y1) * 360 + (m2 as i64 - m1 as i64) * 30 + (d2 as i64 - d1 as i64)) as f64)
}

fn yearfrac(c: &Ctx, s: f64, e: f64, basis: i64) -> Result<f64, XlError> {
    let (y1, m1, d1) = ymd(c, s)?;
    let (y2, m2, d2) = ymd(c, e)?;
    Ok(match basis {
        0 => {
            let (mut dd1, mut dd2) = (d1 as i64, d2 as i64);
            let last_feb = |y: i64, m: u32, d: u32| m == 2 && d == days_in_month(y, 2);
            if last_feb(y1, m1, d1) && last_feb(y2, m2, d2) {
                dd1 = 30;
                dd2 = 30;
            } else if last_feb(y1, m1, d1) {
                dd1 = 30;
            }
            if dd2 == 31 && dd1 >= 30 {
                dd2 = 30;
            }
            if dd1 == 31 {
                dd1 = 30;
            }
            ((y2 - y1) * 360 + (m2 as i64 - m1 as i64) * 30 + (dd2 - dd1)) as f64 / 360.0
        }
        1 => {
            let days = e - s;
            if y1 == y2 {
                days / if is_leap(y1) { 366.0 } else { 365.0 }
            } else if y2 == y1 + 1 && (m1 > m2 || (m1 == m2 && d1 >= d2)) {
                // Within one year: 366 if a Feb 29 falls in the span.
                let has29 = |y: i64| -> bool {
                    if !is_leap(y) {
                        return false;
                    }
                    let f = match mk(c, y, 2, 29) {
                        Ok(v) => v,
                        Err(_) => return false,
                    };
                    f >= s && f <= e
                };
                days / if has29(y1) || has29(y2) { 366.0 } else { 365.0 }
            } else {
                let total = mk(c, y2 + 1, 1, 1)? - mk(c, y1, 1, 1)?;
                let avg = total / (y2 - y1 + 1) as f64;
                days / avg
            }
        }
        2 => (e - s) / 360.0,
        3 => (e - s) / 365.0,
        _ => {
            let dd1 = (d1 as i64).min(30);
            let dd2 = (d2 as i64).min(30);
            ((y2 - y1) * 360 + (m2 as i64 - m1 as i64) * 30 + (dd2 - dd1)) as f64 / 360.0
        }
    })
}

/// Weekend mask (index 0 = Monday) from a NETWORKDAYS.INTL weekend argument.
fn weekend_mask(c: &mut Ctx, e: Option<&Expr>) -> Result<[bool; 7], XlError> {
    let mut m = [false, false, false, false, false, true, true];
    let e = match e {
        Some(e) if !matches!(e, Expr::Missing) => e,
        _ => return Ok(m),
    };
    match scalar(c, e) {
        V::Str(s) => {
            if s.len() != 7 || !s.chars().all(|ch| ch == '0' || ch == '1') || s == "1111111" {
                return Err(XlError::Value);
            }
            for (i, ch) in s.chars().enumerate() {
                m[i] = ch == '1';
            }
        }
        v => {
            let n = to_num(&v)?.trunc() as i64;
            m = [false; 7];
            match n {
                1..=7 => {
                    // 1: Sat+Sun, 2: Sun+Mon, ... 7: Fri+Sat
                    let a = (n as usize + 4) % 7;
                    m[a] = true;
                    m[(a + 1) % 7] = true;
                }
                11..=17 => m[(n as usize - 11 + 6) % 7] = true,
                _ => return Err(XlError::Num),
            }
        }
    }
    Ok(m)
}

fn holidays(c: &mut Ctx, e: Option<&Expr>) -> Result<Vec<f64>, XlError> {
    match e {
        Some(e) if !matches!(e, Expr::Missing) => Ok(numbers(c, std::slice::from_ref(e), false)?.into_iter().map(|x| x.floor()).collect()),
        _ => Ok(Vec::new()),
    }
}

fn is_workday(c: &Ctx, x: f64, mask: &[bool; 7], hol: &[f64]) -> bool {
    let w = (dow(c, x) as usize + 6) % 7;
    !mask[w] && !hol.contains(&x)
}

fn networkdays(c: &mut Ctx, s: &Expr, e: &Expr, wk: Option<&Expr>, hol: Option<&Expr>) -> R {
    let sv = scalar(c, s);
    let ev = scalar(c, e);
    let s = serial(c, &sv)?.floor();
    let e = serial(c, &ev)?.floor();
    let mask = weekend_mask(c, wk)?;
    let hol = holidays(c, hol)?;
    let (lo, hi, sign) = if s <= e { (s, e, 1.0) } else { (e, s, -1.0) };
    let mut n = 0.0;
    let mut x = lo;
    while x <= hi {
        if is_workday(c, x, &mask, &hol) {
            n += 1.0;
        }
        x += 1.0;
    }
    Ok(V::Num(sign * n))
}

fn workday(c: &mut Ctx, s: &Expr, days: &Expr, wk: Option<&Expr>, hol: Option<&Expr>) -> R {
    let sv = scalar(c, s);
    let s = serial(c, &sv)?.floor();
    let dv = scalar(c, days);
    let days = to_num(&dv)?.trunc() as i64;
    let mask = weekend_mask(c, wk)?;
    let hol = holidays(c, hol)?;
    let step = if days >= 0 { 1.0 } else { -1.0 };
    let mut left = days.abs();
    let mut x = s;
    let mut guard = 0;
    while left > 0 {
        x += step;
        if is_workday(c, x, &mask, &hol) {
            left -= 1;
        }
        guard += 1;
        if guard > 10_000_000 || x < 0.0 {
            return Err(XlError::Num);
        }
    }
    Ok(V::Num(x))
}
