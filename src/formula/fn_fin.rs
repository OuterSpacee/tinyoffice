//! Financial functions.

use super::eval::{to_bool, to_num, Ctx, R, V};
use super::functions::{arr_arg, numbers, Def, Imp};
use super::parse::{Expr, XlError};

const N: usize = 255;

fn opt(a: &[V], i: usize, d: f64) -> Result<f64, XlError> {
    if a.len() > i && a[i] != V::Blank {
        to_num(&a[i])
    } else {
        Ok(d)
    }
}

pub fn pmt(r: f64, n: f64, pv: f64, fv: f64, t: f64) -> f64 {
    if r == 0.0 {
        return -(pv + fv) / n;
    }
    let f = (1.0 + r).powf(n);
    -(r * (pv * f + fv)) / ((1.0 + r * t) * (f - 1.0))
}

pub fn fv(r: f64, n: f64, p: f64, pv: f64, t: f64) -> f64 {
    if r == 0.0 {
        return -(pv + p * n);
    }
    let f = (1.0 + r).powf(n);
    -(pv * f + p * (1.0 + r * t) * (f - 1.0) / r)
}

fn pv_fn(r: f64, n: f64, p: f64, fv: f64, t: f64) -> f64 {
    if r == 0.0 {
        return -(fv + p * n);
    }
    let f = (1.0 + r).powf(n);
    -(fv + p * (1.0 + r * t) * (f - 1.0) / r) / f
}

fn ipmt(r: f64, per: f64, n: f64, pv: f64, fvv: f64, t: f64) -> Result<f64, XlError> {
    if per < 1.0 || per > n {
        return Err(XlError::Num);
    }
    let p = pmt(r, n, pv, fvv, t);
    if t == 1.0 && per == 1.0 {
        return Ok(0.0);
    }
    let mut i = fv(r, per - 1.0, p, pv, t) * r;
    if t == 1.0 {
        i /= 1.0 + r;
    }
    Ok(i)
}

fn ddb_period(cost: f64, salvage: f64, life: f64, period: f64, factor: f64) -> f64 {
    let mut rate = factor / life;
    let old;
    if rate >= 1.0 {
        rate = 1.0;
        old = if period == 1.0 { cost } else { 0.0 };
    } else {
        old = cost * (1.0 - rate).powf(period - 1.0);
    }
    let new = cost * (1.0 - rate).powf(period);
    let d = if new < salvage { old - salvage } else { old - new };
    d.max(0.0)
}

fn inter_vdb(cost: f64, salvage: f64, life: f64, life1: f64, period: f64, factor: f64) -> f64 {
    let mut sum = 0.0;
    let mut rest = cost - salvage;
    let mut now_sln = false;
    let mut sln = 0.0;
    let end = period.ceil();
    let mut i = 1.0;
    while i <= end {
        let mut term;
        if !now_sln {
            let ddb = ddb_period(cost, salvage, life, i, factor);
            sln = rest / (life1 - (i - 1.0));
            if sln > ddb {
                term = sln;
                now_sln = true;
            } else {
                term = ddb;
                rest -= ddb;
            }
        } else {
            term = sln;
        }
        if i == end {
            term *= period + 1.0 - end;
        }
        sum += term;
        i += 1.0;
    }
    sum
}

fn vdb(cost: f64, salvage: f64, life: f64, start: f64, end: f64, factor: f64, no_switch: bool) -> f64 {
    if no_switch {
        let (is, ie) = (start.floor(), end.ceil());
        let mut res = 0.0;
        let mut i = is + 1.0;
        while i <= ie {
            let mut term = ddb_period(cost, salvage, life, i, factor);
            if i == is + 1.0 {
                term *= end.min(is + 1.0) - start;
            } else if i == ie {
                term *= end + 1.0 - ie;
            }
            res += term;
            i += 1.0;
        }
        res
    } else {
        let mut life1 = life;
        let (mut s, mut e) = (start, end);
        if s != s.floor() && factor > 1.0 && s >= life / 2.0 {
            let part = s - life / 2.0;
            s = life / 2.0;
            e -= part;
            life1 += 1.0;
        }
        let c = cost - inter_vdb(cost, salvage, life, life1, s, factor);
        inter_vdb(c, salvage, life, life - s, e - s, factor)
    }
}

fn npv(r: f64, v: &[f64]) -> f64 {
    v.iter().enumerate().map(|(i, x)| x / (1.0 + r).powi(i as i32 + 1)).sum()
}

/// Solve f(r) = 0 by Newton's method from `guess`, falling back to bisection.
fn solve(f: &dyn Fn(f64) -> f64, guess: f64) -> Result<f64, XlError> {
    let mut x = guess;
    for _ in 0..100 {
        let y = f(x);
        if !y.is_finite() {
            break;
        }
        if y.abs() < 1e-12 {
            return Ok(x);
        }
        let h = 1e-7 * x.abs().max(1e-4);
        let d = (f(x + h) - f(x - h)) / (2.0 * h);
        if d == 0.0 || !d.is_finite() {
            break;
        }
        let nx = x - y / d;
        if !nx.is_finite() || nx <= -1.0 {
            break;
        }
        if (nx - x).abs() < 1e-12 * nx.abs().max(1.0) {
            return Ok(nx);
        }
        x = nx;
    }
    // Bisection over a broad bracket.
    let (mut lo, mut hi) = (-0.999_999, 10.0);
    let (mut flo, fhi) = (f(lo), f(hi));
    if !(flo.is_finite() && fhi.is_finite()) || flo * fhi > 0.0 {
        return Err(XlError::Num);
    }
    for _ in 0..300 {
        let mid = (lo + hi) / 2.0;
        let fm = f(mid);
        if fm.abs() < 1e-12 || (hi - lo) < 1e-15 {
            return Ok(mid);
        }
        if flo * fm < 0.0 {
            hi = mid;
        } else {
            lo = mid;
            flo = fm;
        }
    }
    Ok((lo + hi) / 2.0)
}

fn cash_and_dates(ctx: &mut Ctx, v: &Expr, d: &Expr) -> Result<(Vec<f64>, Vec<f64>), XlError> {
    let va = arr_arg(ctx, v)?;
    let da = arr_arg(ctx, d)?;
    if va.data.len() != da.data.len() {
        return Err(XlError::Num);
    }
    let mut vals = Vec::new();
    let mut dates = Vec::new();
    for (x, y) in va.data.iter().zip(da.data.iter()) {
        let xv = match x {
            V::Num(n) => *n,
            V::Err(e) => return Err(*e),
            _ => return Err(XlError::Value),
        };
        let dv = match y {
            V::Num(n) => n.floor(),
            V::Err(e) => return Err(*e),
            _ => return Err(XlError::Value),
        };
        vals.push(xv);
        dates.push(dv);
    }
    if vals.is_empty() || dates.iter().any(|d| *d < dates[0]) {
        return Err(XlError::Num);
    }
    Ok((vals, dates))
}

#[rustfmt::skip] // one function per entry, kept compact
pub fn lookup(name: &str) -> Option<Def> {
    use Imp::*;
    let d = |min: usize, max: usize, imp: Imp| Some(Def { min, max, imp });
    match name {
        "PMT" => d(3, 5, S(|_, a| {
            let n = to_num(&a[1])?;
            if n == 0.0 {
                return Err(XlError::Num);
            }
            V::num(pmt(to_num(&a[0])?, n, to_num(&a[2])?, opt(a, 3, 0.0)?, if opt(a, 4, 0.0)? != 0.0 { 1.0 } else { 0.0 }))
        })),
        "IPMT" => d(4, 6, S(|_, a| {
            let t = if opt(a, 5, 0.0)? != 0.0 { 1.0 } else { 0.0 };
            V::num(ipmt(to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, to_num(&a[3])?, opt(a, 4, 0.0)?, t)?)
        })),
        "PPMT" => d(4, 6, S(|_, a| {
            let (r, per, n, pv) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, to_num(&a[3])?);
            let f = opt(a, 4, 0.0)?;
            let t = if opt(a, 5, 0.0)? != 0.0 { 1.0 } else { 0.0 };
            let i = ipmt(r, per, n, pv, f, t)?;
            V::num(pmt(r, n, pv, f, t) - i)
        })),
        "PV" => d(3, 5, S(|_, a| {
            let t = if opt(a, 4, 0.0)? != 0.0 { 1.0 } else { 0.0 };
            V::num(pv_fn(to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, opt(a, 3, 0.0)?, t))
        })),
        "FV" => d(3, 5, S(|_, a| {
            let t = if opt(a, 4, 0.0)? != 0.0 { 1.0 } else { 0.0 };
            V::num(fv(to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, opt(a, 3, 0.0)?, t))
        })),
        "NPER" => d(3, 5, S(|_, a| {
            let (r, p, pv) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?);
            let f = opt(a, 3, 0.0)?;
            let t = if opt(a, 4, 0.0)? != 0.0 { 1.0 } else { 0.0 };
            if r == 0.0 {
                if p == 0.0 {
                    return Err(XlError::Num);
                }
                return V::num(-(pv + f) / p);
            }
            let num = p * (1.0 + r * t) - f * r;
            let den = p * (1.0 + r * t) + pv * r;
            if den == 0.0 || num / den <= 0.0 {
                return Err(XlError::Num);
            }
            V::num((num / den).ln() / (1.0 + r).ln())
        })),
        "RATE" => d(3, 6, S(|_, a| {
            let (n, p, pv) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?);
            let f = opt(a, 3, 0.0)?;
            let t = if opt(a, 4, 0.0)? != 0.0 { 1.0 } else { 0.0 };
            let g = opt(a, 5, 0.1)?;
            if n <= 0.0 {
                return Err(XlError::Num);
            }
            // ((1+r)^n - 1)/r computed without cancellation near r = 0.
            let func = |r: f64| {
                let l = n * r.ln_1p();
                let growth = if r.abs() < 1e-300 { n } else { l.exp_m1() / r };
                pv * l.exp() + p * (1.0 + r * t) * growth + f
            };
            V::num(solve(&func, g)?)
        })),
        "NPV" => d(2, N, C(|c, a| {
            let r = super::functions::num_arg(c, &a[0])?;
            if r == -1.0 {
                return Err(XlError::Div0);
            }
            let v = numbers(c, &a[1..], false)?;
            V::num(npv(r, &v))
        })),
        "XNPV" => d(3, 3, C(|c, a| {
            let r = super::functions::num_arg(c, &a[0])?;
            let (v, dts) = cash_and_dates(c, &a[1], &a[2])?;
            if r <= -1.0 {
                return Err(XlError::Num);
            }
            V::num(v.iter().zip(&dts).map(|(x, d)| x / (1.0 + r).powf((d - dts[0]) / 365.0)).sum())
        })),
        "IRR" => d(1, 2, C(|c, a| {
            let v = numbers(c, &a[..1], false)?;
            let g = if a.len() > 1 { super::functions::num_arg(c, &a[1])? } else { 0.1 };
            if !v.iter().any(|x| *x > 0.0) || !v.iter().any(|x| *x < 0.0) {
                return Err(XlError::Num);
            }
            let f = |r: f64| v.iter().enumerate().map(|(i, x)| x / (1.0 + r).powi(i as i32)).sum::<f64>();
            V::num(solve(&f, g)?)
        })),
        "XIRR" => d(2, 3, C(|c, a| {
            let (v, dts) = cash_and_dates(c, &a[0], &a[1])?;
            let g = if a.len() > 2 { super::functions::num_arg(c, &a[2])? } else { 0.1 };
            if !v.iter().any(|x| *x > 0.0) || !v.iter().any(|x| *x < 0.0) {
                return Err(XlError::Num);
            }
            let f = |r: f64| v.iter().zip(&dts).map(|(x, d)| x / (1.0 + r).powf((d - dts[0]) / 365.0)).sum::<f64>();
            V::num(solve(&f, g)?)
        })),
        "MIRR" => d(3, 3, C(|c, a| {
            let v = numbers(c, &a[..1], false)?;
            let fr = super::functions::num_arg(c, &a[1])?;
            let rr = super::functions::num_arg(c, &a[2])?;
            let n = v.len() as f64;
            let pos: Vec<f64> = v.iter().map(|x| if *x > 0.0 { *x } else { 0.0 }).collect();
            let neg: Vec<f64> = v.iter().map(|x| if *x < 0.0 { *x } else { 0.0 }).collect();
            let npv_neg = npv(fr, &neg) * (1.0 + fr);
            let npv_pos = npv(rr, &pos) * (1.0 + rr);
            if npv_neg == 0.0 || npv_pos == 0.0 || n < 2.0 {
                return Err(XlError::Div0);
            }
            V::num((-npv_pos * (1.0 + rr).powf(n - 1.0) / (npv_neg)).powf(1.0 / (n - 1.0)) - 1.0)
        })),
        "SLN" => d(3, 3, S(|_, a| {
            let life = to_num(&a[2])?;
            if life == 0.0 {
                return Err(XlError::Div0);
            }
            V::num((to_num(&a[0])? - to_num(&a[1])?) / life)
        })),
        "SYD" => d(4, 4, S(|_, a| {
            let (c, s, l, p) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, to_num(&a[3])?);
            if l <= 0.0 || p <= 0.0 || p > l {
                return Err(XlError::Num);
            }
            V::num((c - s) * (l - p + 1.0) * 2.0 / (l * (l + 1.0)))
        })),
        "DDB" => d(4, 5, S(|_, a| {
            let (c, s, l, p) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, to_num(&a[3])?);
            let f = opt(a, 4, 2.0)?;
            if c < 0.0 || s < 0.0 || l <= 0.0 || p <= 0.0 || p > l || f <= 0.0 {
                return Err(XlError::Num);
            }
            V::num(ddb_period(c, s, l, p, f))
        })),
        "DB" => d(4, 5, S(|_, a| {
            let (c, s, l, p) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?.trunc(), to_num(&a[3])?.trunc());
            let m = opt(a, 4, 12.0)?.trunc();
            if c < 0.0 || s < 0.0 || l <= 0.0 || p <= 0.0 || !(1.0..=12.0).contains(&m) || p > l + 1.0 || (m == 12.0 && p > l) {
                return Err(XlError::Num);
            }
            if c == 0.0 {
                return Ok(V::Num(0.0));
            }
            let rate = crate::sheet::num::round_half_up(1.0 - (s / c).powf(1.0 / l), 3);
            let mut total = c * rate * m / 12.0;
            if p == 1.0 {
                return V::num(total);
            }
            let mut dep = 0.0;
            let mut i = 2.0;
            while i <= p {
                dep = if i == l + 1.0 { (c - total) * rate * (12.0 - m) / 12.0 } else { (c - total) * rate };
                total += dep;
                i += 1.0;
            }
            V::num(dep)
        })),
        "VDB" => d(5, 7, S(|_, a| {
            let (c, s, l, st, en) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, to_num(&a[3])?, to_num(&a[4])?);
            let f = opt(a, 5, 2.0)?;
            let ns = if a.len() > 6 { to_bool(&a[6])? } else { false };
            if c < 0.0 || s < 0.0 || l <= 0.0 || st < 0.0 || en < st || en > l || f <= 0.0 {
                return Err(XlError::Num);
            }
            V::num(vdb(c, s, l, st, en, f, ns))
        })),
        "EFFECT" => d(2, 2, S(|_, a| {
            let r = to_num(&a[0])?;
            let p = to_num(&a[1])?.trunc();
            if r <= 0.0 || p < 1.0 {
                return Err(XlError::Num);
            }
            V::num((1.0 + r / p).powf(p) - 1.0)
        })),
        "NOMINAL" => d(2, 2, S(|_, a| {
            let r = to_num(&a[0])?;
            let p = to_num(&a[1])?.trunc();
            if r <= 0.0 || p < 1.0 {
                return Err(XlError::Num);
            }
            V::num(p * ((1.0 + r).powf(1.0 / p) - 1.0))
        })),
        "CUMIPMT" | "CUMPRINC" => {
            let princ = name == "CUMPRINC";
            if princ {
                d(6, 6, S(|_, a| cum(a, true)))
            } else {
                d(6, 6, S(|_, a| cum(a, false)))
            }
        }
        "PDURATION" => d(3, 3, S(|_, a| {
            let (r, pv, fv) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?);
            if r <= 0.0 || pv <= 0.0 || fv <= 0.0 {
                return Err(XlError::Num);
            }
            V::num((fv.ln() - pv.ln()) / (1.0 + r).ln())
        })),
        "RRI" => d(3, 3, S(|_, a| {
            let (n, pv, fv) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?);
            if n <= 0.0 || pv == 0.0 {
                return Err(XlError::Num);
            }
            V::num((fv / pv).powf(1.0 / n) - 1.0)
        })),
        "ISPMT" => d(4, 4, S(|_, a| {
            let (r, per, n, pv) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?, to_num(&a[3])?);
            if n == 0.0 {
                return Err(XlError::Div0);
            }
            V::num(pv * r * (per / n - 1.0))
        })),
        "DOLLARDE" => d(2, 2, S(|_, a| {
            let x = to_num(&a[0])?;
            let f = to_num(&a[1])?.trunc();
            if f < 0.0 {
                return Err(XlError::Num);
            }
            if f == 0.0 {
                return Err(XlError::Div0);
            }
            let digits = 10f64.powi((f.log10().floor() + 1.0) as i32);
            let int = x.trunc();
            V::num(int + (x - int) * digits / f)
        })),
        "DOLLARFR" => d(2, 2, S(|_, a| {
            let x = to_num(&a[0])?;
            let f = to_num(&a[1])?.trunc();
            if f < 0.0 {
                return Err(XlError::Num);
            }
            if f == 0.0 {
                return Err(XlError::Div0);
            }
            let digits = 10f64.powi((f.log10().floor() + 1.0) as i32);
            let int = x.trunc();
            V::num(int + (x - int) * f / digits)
        })),
        _ => None,
    }
}

fn cum(a: &[V], princ: bool) -> R {
    let (r, n, pv) = (to_num(&a[0])?, to_num(&a[1])?, to_num(&a[2])?);
    let (s, e) = (to_num(&a[3])?.trunc(), to_num(&a[4])?.trunc());
    let t = to_num(&a[5])?;
    if r <= 0.0 || n <= 0.0 || pv <= 0.0 || s < 1.0 || e < s || e > n || (t != 0.0 && t != 1.0) {
        return Err(XlError::Num);
    }
    let p = pmt(r, n, pv, 0.0, t);
    let mut sum = 0.0;
    let mut k = s;
    while k <= e {
        let i = ipmt(r, k, n, pv, 0.0, t)?;
        sum += if princ { p - i } else { i };
        k += 1.0;
    }
    V::num(sum)
}
