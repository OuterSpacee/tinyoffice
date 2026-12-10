//! Math, statistics and conditional-aggregate functions.

use super::criteria::{self, Crit};
use super::eval::{compare, dims, elem, to_bool, to_num, Area, Arr, Ctx, R, V};
use super::functions::{arr_arg, eval_arr, flatten, grid, lift, numbers, scalar, scalar_call, Def, Imp, SFn};
use super::parse::{for_each_func, Expr, XlError};
use crate::sheet::num::{decimal_digits, round_half_up};
use std::rc::Rc;

const N: usize = 255;

#[rustfmt::skip] // one function per entry, kept compact
pub fn lookup(name: &str) -> Option<Def> {
    use Imp::*;
    let d = |min: usize, max: usize, imp: Imp| Some(Def { min, max, imp });
    match name {
        "SUM" => d(1, N, C(|c, a| V::num(numbers(c, a, false)?.iter().sum()))),
        "SUMPRODUCT" => d(1, N, C(f_sumproduct)),
        "SUMSQ" => d(1, N, C(|c, a| V::num(numbers(c, a, false)?.iter().map(|x| x * x).sum()))),
        "SUMX2MY2" => d(2, 2, C(|c, a| pairs_fold(c, a, |x, y| x * x - y * y))),
        "SUMX2PY2" => d(2, 2, C(|c, a| pairs_fold(c, a, |x, y| x * x + y * y))),
        "SUMXMY2" => d(2, 2, C(|c, a| pairs_fold(c, a, |x, y| (x - y) * (x - y)))),
        "PRODUCT" => d(1, N, C(|c, a| {
            // Excel gives 0, not 1, when the arguments hold no numbers at all.
            let v = numbers(c, a, false)?;
            V::num(if v.is_empty() { 0.0 } else { v.iter().product() })
        })),
        "ABS" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.abs()))),
        "SIGN" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            V::num(if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 })
        })),
        "ROUND" => d(2, 2, S(|_, a| V::num(round_half_up(to_num(&a[0])?, to_num(&a[1])?.trunc() as i32)))),
        "ROUNDUP" => d(2, 2, S(|_, a| V::num(round_dir(to_num(&a[0])?, to_num(&a[1])?.trunc() as i32, true)))),
        "ROUNDDOWN" => d(2, 2, S(|_, a| V::num(round_dir(to_num(&a[0])?, to_num(&a[1])?.trunc() as i32, false)))),
        "MROUND" => d(2, 2, S(f_mround)),
        "CEILING" => d(1, 2, S(f_ceiling)),
        "CEILING.MATH" => d(1, 3, S(f_ceiling_math)),
        "CEILING.PRECISE" => d(1, 2, S(|_, a| {
            let x = to_num(&a[0])?;
            let s = if a.len() > 1 { to_num(&a[1])?.abs() } else { 1.0 };
            if s == 0.0 {
                return Ok(V::Num(0.0));
            }
            V::num(clean(x / s).ceil() * s)
        })),
        "FLOOR" => d(1, 2, S(f_floor)),
        "FLOOR.MATH" => d(1, 3, S(f_floor_math)),
        "FLOOR.PRECISE" => d(1, 2, S(|_, a| {
            let x = to_num(&a[0])?;
            let s = if a.len() > 1 { to_num(&a[1])?.abs() } else { 1.0 };
            if s == 0.0 {
                return Ok(V::Num(0.0));
            }
            V::num(clean(x / s).floor() * s)
        })),
        "INT" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.floor()))),
        "TRUNC" => d(1, 2, S(|_, a| {
            let x = to_num(&a[0])?;
            let p = if a.len() > 1 { to_num(&a[1])?.trunc() as i32 } else { 0 };
            V::num(round_dir(x, p, false))
        })),
        "MOD" => d(2, 2, S(|_, a| {
            let n = to_num(&a[0])?;
            let m = to_num(&a[1])?;
            if m == 0.0 {
                return Err(XlError::Div0);
            }
            let r = n - m * clean(n / m).floor();
            V::num(if r != 0.0 && (r < 0.0) != (m < 0.0) { r + m } else { r })
        })),
        "QUOTIENT" => d(2, 2, S(|_, a| {
            let n = to_num(&a[0])?;
            let m = to_num(&a[1])?;
            if m == 0.0 {
                return Err(XlError::Div0);
            }
            V::num((n / m).trunc())
        })),
        "POWER" => d(2, 2, S(|_, a| V::num(super::eval::power(to_num(&a[0])?, to_num(&a[1])?)?))),
        "SQRT" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            if x < 0.0 {
                Err(XlError::Num)
            } else {
                V::num(x.sqrt())
            }
        })),
        "SQRTPI" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            if x < 0.0 {
                Err(XlError::Num)
            } else {
                V::num((x * std::f64::consts::PI).sqrt())
            }
        })),
        "EXP" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.exp()))),
        "LN" => d(1, 1, S(|_, a| pos(to_num(&a[0])?).map(|x| V::Num(x.ln())))),
        "LOG10" => d(1, 1, S(|_, a| pos(to_num(&a[0])?).map(|x| V::Num(x.log10())))),
        "LOG" => d(1, 2, S(|_, a| {
            let x = pos(to_num(&a[0])?)?;
            let b = if a.len() > 1 { pos(to_num(&a[1])?)? } else { 10.0 };
            if b == 1.0 {
                return Err(XlError::Div0);
            }
            V::num(x.ln() / b.ln())
        })),
        "PI" => d(0, 0, S(|_, _| Ok(V::Num(std::f64::consts::PI)))),
        "SIN" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.sin()))),
        "COS" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.cos()))),
        "TAN" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.tan()))),
        "ASIN" => d(1, 1, S(|_, a| dom(to_num(&a[0])?, -1.0, 1.0).map(|x| V::Num(x.asin())))),
        "ACOS" => d(1, 1, S(|_, a| dom(to_num(&a[0])?, -1.0, 1.0).map(|x| V::Num(x.acos())))),
        "ATAN" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.atan()))),
        "ATAN2" => d(2, 2, S(|_, a| {
            let x = to_num(&a[0])?;
            let y = to_num(&a[1])?;
            if x == 0.0 && y == 0.0 {
                return Err(XlError::Div0);
            }
            V::num(y.atan2(x))
        })),
        "SINH" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.sinh()))),
        "COSH" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.cosh()))),
        "TANH" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.tanh()))),
        "ASINH" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.asinh()))),
        "ACOSH" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            if x < 1.0 {
                Err(XlError::Num)
            } else {
                V::num(x.acosh())
            }
        })),
        "ATANH" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            if x.abs() >= 1.0 {
                Err(XlError::Num)
            } else {
                V::num(x.atanh())
            }
        })),
        "COT" => d(1, 1, S(|_, a| nz(to_num(&a[0])?).map(|x| V::Num(1.0 / x.tan())))),
        "CSC" => d(1, 1, S(|_, a| nz(to_num(&a[0])?).map(|x| V::Num(1.0 / x.sin())))),
        "SEC" => d(1, 1, S(|_, a| V::num(1.0 / to_num(&a[0])?.cos()))),
        "DEGREES" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.to_degrees()))),
        "RADIANS" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.to_radians()))),
        "FACT" => d(1, 1, S(|_, a| fact(to_num(&a[0])?).map(V::Num))),
        "FACTDOUBLE" => d(1, 1, S(|_, a| {
            let n = to_num(&a[0])?.trunc();
            if n < -1.0 {
                return Err(XlError::Num);
            }
            let mut r = 1.0;
            let mut k = n;
            while k > 1.0 {
                r *= k;
                k -= 2.0;
            }
            V::num(r)
        })),
        "COMBIN" => d(2, 2, S(|_, a| combin(to_num(&a[0])?.trunc(), to_num(&a[1])?.trunc()).map(V::Num))),
        "COMBINA" => d(2, 2, S(|_, a| {
            let n = to_num(&a[0])?.trunc();
            let k = to_num(&a[1])?.trunc();
            if n < 0.0 || k < 0.0 || (n == 0.0 && k > 0.0) {
                return Err(XlError::Num);
            }
            combin(n + k - 1.0, k).map(V::Num)
        })),
        "PERMUT" => d(2, 2, S(|_, a| {
            let n = to_num(&a[0])?.trunc();
            let k = to_num(&a[1])?.trunc();
            if n < 0.0 || k < 0.0 || k > n {
                return Err(XlError::Num);
            }
            let mut r = 1.0;
            for i in 0..k as i64 {
                r *= n - i as f64;
            }
            V::num(r)
        })),
        "GCD" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            let mut g: u64 = 0;
            for x in v {
                if x < 0.0 || x >= 9.007e15 {
                    return Err(XlError::Num);
                }
                g = gcd(g, x.trunc() as u64);
            }
            Ok(V::Num(g as f64))
        })),
        "LCM" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            let mut l: f64 = 1.0;
            for x in v {
                if x < 0.0 {
                    return Err(XlError::Num);
                }
                let x = x.trunc();
                if x == 0.0 {
                    return Ok(V::Num(0.0));
                }
                let g = gcd(l as u64, x as u64) as f64;
                l = l / g * x;
            }
            V::num(l)
        })),
        "EVEN" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            let r = (x.abs() / 2.0).ceil() * 2.0;
            V::num(if x < 0.0 { -r } else { r })
        })),
        "ODD" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            let mut r = x.abs().ceil();
            if r % 2.0 == 0.0 {
                r += 1.0;
            }
            V::num(if x < 0.0 { -r } else { r })
        })),
        "RAND" => d(0, 0, S(|c, _| Ok(V::Num(c.next_rand())))),
        "RANDBETWEEN" => d(2, 2, S(|c, a| {
            let lo = to_num(&a[0])?.ceil();
            let hi = to_num(&a[1])?.floor();
            if lo > hi {
                return Err(XlError::Num);
            }
            let r = c.next_rand();
            V::num(lo + (r * (hi - lo + 1.0)).floor())
        })),
        "SUMIF" => d(2, 3, C(f_sumif)),
        "SUMIFS" => d(3, N, C(|c, a| ifs_agg(c, a, Agg::Sum))),
        "AVERAGEIF" => d(2, 3, C(f_averageif)),
        "AVERAGEIFS" => d(3, N, C(|c, a| ifs_agg(c, a, Agg::Avg))),
        "MAXIFS" => d(3, N, C(|c, a| ifs_agg(c, a, Agg::Max))),
        "MINIFS" => d(3, N, C(|c, a| ifs_agg(c, a, Agg::Min))),
        "COUNTIF" => d(2, 2, C(f_countif)),
        "COUNTIFS" => d(2, N, C(f_countifs)),
        "SUBTOTAL" => d(2, N, C(f_subtotal)),
        "AGGREGATE" => d(3, N, C(f_aggregate)),
        "MULTINOMIAL" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            let mut sum = 0.0;
            let mut den = 1.0;
            for x in v {
                if x < 0.0 {
                    return Err(XlError::Num);
                }
                let x = x.trunc();
                sum += x;
                den *= fact(x)?;
            }
            V::num(fact(sum)? / den)
        })),
        "SERIESSUM" => d(4, 4, C(|c, a| {
            let x = super::functions::num_arg(c, &a[0])?;
            let n = super::functions::num_arg(c, &a[1])?;
            let m = super::functions::num_arg(c, &a[2])?;
            let co = numbers(c, &a[3..4], false)?;
            let mut s = 0.0;
            for (i, k) in co.iter().enumerate() {
                s += k * x.powf(n + i as f64 * m);
            }
            V::num(s)
        })),
        "BASE" => d(2, 3, S(|_, a| {
            let n = to_num(&a[0])?.trunc();
            let radix = to_num(&a[1])?.trunc();
            let min = if a.len() > 2 { to_num(&a[2])?.trunc() } else { 0.0 };
            if n < 0.0 || n >= 2f64.powi(53) || !(2.0..=36.0).contains(&radix) || min < 0.0 || min > 255.0 {
                return Err(XlError::Num);
            }
            let mut v = n as u64;
            let r = radix as u64;
            let mut s = Vec::new();
            loop {
                let dgt = (v % r) as u32;
                s.push(std::char::from_digit(dgt, 36).unwrap_or('0').to_ascii_uppercase());
                v /= r;
                if v == 0 {
                    break;
                }
            }
            while s.len() < min as usize {
                s.push('0');
            }
            s.reverse();
            Ok(V::Str(s.into_iter().collect()))
        })),
        "DECIMAL" => d(2, 2, S(|_, a| {
            let t = super::eval::to_text(&a[0])?;
            let radix = to_num(&a[1])?.trunc();
            if !(2.0..=36.0).contains(&radix) {
                return Err(XlError::Num);
            }
            let t = t.trim();
            let t = if radix == 16.0 { t.trim_start_matches("0x").trim_start_matches("0X") } else { t };
            u64::from_str_radix(t, radix as u32).map(|v| V::Num(v as f64)).map_err(|_| XlError::Num)
        })),
        "ROMAN" => d(1, 2, S(|_, a| {
            let n = to_num(&a[0])?.trunc();
            if !(0.0..=3999.0).contains(&n) {
                return Err(XlError::Value);
            }
            Ok(V::Str(roman(n as u32)))
        })),
        "ARABIC" => d(1, 1, S(|_, a| {
            let t = super::eval::to_text(&a[0])?;
            arabic(&t).map(V::Num)
        })),
        "SEQUENCE" => d(1, 4, S(|_, a| {
            let rows = to_num(&a[0])?.trunc();
            let cols = if a.len() > 1 && a[1] != V::Blank { to_num(&a[1])?.trunc() } else { 1.0 };
            let start = if a.len() > 2 && a[2] != V::Blank { to_num(&a[2])? } else { 1.0 };
            let step = if a.len() > 3 && a[3] != V::Blank { to_num(&a[3])? } else { 1.0 };
            if rows < 1.0 || cols < 1.0 || rows * cols > 1_048_576.0 {
                return Err(XlError::Calc);
            }
            let (r, c) = (rows as usize, cols as usize);
            let data = (0..r * c).map(|i| V::Num(start + step * i as f64)).collect();
            Ok(V::Arr(Rc::new(Arr::new(r, c, data))))
        })),
        "MMULT" => d(2, 2, C(f_mmult)),
        "MDETERM" => d(1, 1, C(f_mdeterm)),
        "TRANSPOSE" => d(1, 1, C(|c, a| {
            let m = arr_arg(c, &a[0])?;
            let mut data = Vec::with_capacity(m.data.len());
            for col in 0..m.cols {
                for r in 0..m.rows {
                    data.push(blank_zero(m.get(r, col).clone()));
                }
            }
            Ok(V::Arr(Rc::new(Arr::new(m.cols, m.rows, data))))
        })),
        // ---------------------------------------------------------- statistics
        "AVERAGE" => d(1, N, C(|c, a| mean(&numbers(c, a, false)?))),
        "AVERAGEA" => d(1, N, C(|c, a| mean(&numbers(c, a, true)?))),
        "COUNT" => d(1, N, C(f_count)),
        "COUNTA" => d(1, N, C(f_counta)),
        "COUNTBLANK" => d(1, 1, C(f_countblank)),
        "MAX" => d(1, N, C(|c, a| Ok(V::Num(numbers(c, a, false)?.into_iter().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x)))).unwrap_or(0.0))))),
        "MAXA" => d(1, N, C(|c, a| Ok(V::Num(numbers(c, a, true)?.into_iter().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x)))).unwrap_or(0.0))))),
        "MIN" => d(1, N, C(|c, a| Ok(V::Num(numbers(c, a, false)?.into_iter().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.min(x)))).unwrap_or(0.0))))),
        "MINA" => d(1, N, C(|c, a| Ok(V::Num(numbers(c, a, true)?.into_iter().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.min(x)))).unwrap_or(0.0))))),
        "MEDIAN" => d(1, N, C(|c, a| {
            let mut v = numbers(c, a, false)?;
            if v.is_empty() {
                return Err(XlError::Num);
            }
            sort(&mut v);
            let n = v.len();
            V::num(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
        })),
        "MODE" | "MODE.SNGL" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            let mut best: Option<(f64, usize)> = None;
            for (i, x) in v.iter().enumerate() {
                let cnt = v.iter().filter(|y| *y == x).count();
                if cnt > 1 && best.map_or(true, |(_, bc)| cnt > bc) {
                    best = Some((*x, cnt));
                }
                let _ = i;
            }
            best.map(|(x, _)| V::Num(x)).ok_or(XlError::NA)
        })),
        "STDEV" | "STDEV.S" => d(1, N, C(|c, a| var(&numbers(c, a, false)?, true).map(|v| V::Num(v.sqrt())))),
        "STDEVA" => d(1, N, C(|c, a| var(&numbers(c, a, true)?, true).map(|v| V::Num(v.sqrt())))),
        "STDEVP" | "STDEV.P" => d(1, N, C(|c, a| var(&numbers(c, a, false)?, false).map(|v| V::Num(v.sqrt())))),
        "STDEVPA" => d(1, N, C(|c, a| var(&numbers(c, a, true)?, false).map(|v| V::Num(v.sqrt())))),
        "VAR" | "VAR.S" => d(1, N, C(|c, a| var(&numbers(c, a, false)?, true).map(V::Num))),
        "VARA" => d(1, N, C(|c, a| var(&numbers(c, a, true)?, true).map(V::Num))),
        "VARP" | "VAR.P" => d(1, N, C(|c, a| var(&numbers(c, a, false)?, false).map(V::Num))),
        "VARPA" => d(1, N, C(|c, a| var(&numbers(c, a, true)?, false).map(V::Num))),
        "LARGE" => d(2, 2, C(|c, a| kth(c, a, true))),
        "SMALL" => d(2, 2, C(|c, a| kth(c, a, false))),
        "RANK" | "RANK.EQ" => d(2, 3, C(|c, a| rank(c, a, false))),
        "RANK.AVG" => d(2, 3, C(|c, a| rank(c, a, true))),
        "PERCENTILE" | "PERCENTILE.INC" => d(2, 2, C(|c, a| with_sorted_k(c, a, percentile_inc))),
        "PERCENTILE.EXC" => d(2, 2, C(|c, a| with_sorted_k(c, a, percentile_exc))),
        "QUARTILE" | "QUARTILE.INC" => d(2, 2, C(|c, a| with_sorted_k(c, a, |v, q| {
            let q = q.trunc();
            if !(0.0..=4.0).contains(&q) {
                return Err(XlError::Num);
            }
            percentile_inc(v, q / 4.0)
        }))),
        "QUARTILE.EXC" => d(2, 2, C(|c, a| with_sorted_k(c, a, |v, q| {
            let q = q.trunc();
            if !(1.0..=3.0).contains(&q) {
                return Err(XlError::Num);
            }
            percentile_exc(v, q / 4.0)
        }))),
        "PERCENTRANK" | "PERCENTRANK.INC" => d(2, 3, C(f_percentrank)),
        "CORREL" | "PEARSON" => d(2, 2, C(|c, a| paired(c, a, |x, y| {
            let (sx, sy, sxy) = moments(x, y);
            if sx == 0.0 || sy == 0.0 {
                return Err(XlError::Div0);
            }
            Ok(sxy / (sx * sy).sqrt())
        }))),
        "RSQ" => d(2, 2, C(|c, a| paired(c, a, |x, y| {
            let (sx, sy, sxy) = moments(x, y);
            if sx == 0.0 || sy == 0.0 {
                return Err(XlError::Div0);
            }
            let r = sxy / (sx * sy).sqrt();
            Ok(r * r)
        }))),
        "COVAR" | "COVARIANCE.P" => d(2, 2, C(|c, a| paired(c, a, |x, y| {
            let (_, _, sxy) = moments(x, y);
            if x.is_empty() {
                return Err(XlError::Div0);
            }
            Ok(sxy / x.len() as f64)
        }))),
        "COVARIANCE.S" => d(2, 2, C(|c, a| paired(c, a, |x, y| {
            let (_, _, sxy) = moments(x, y);
            if x.len() < 2 {
                return Err(XlError::Div0);
            }
            Ok(sxy / (x.len() - 1) as f64)
        }))),
        // SLOPE(known_y, known_x): note the argument order.
        "SLOPE" => d(2, 2, C(|c, a| paired(c, a, |y, x| {
            let (sx, _, sxy) = moments(x, y);
            if sx == 0.0 {
                return Err(XlError::Div0);
            }
            Ok(sxy / sx)
        }))),
        "INTERCEPT" => d(2, 2, C(|c, a| paired(c, a, |y, x| {
            let (sx, _, sxy) = moments(x, y);
            if sx == 0.0 {
                return Err(XlError::Div0);
            }
            let b = sxy / sx;
            Ok(avg(y) - b * avg(x))
        }))),
        "STEYX" => d(2, 2, C(|c, a| paired(c, a, |y, x| {
            let n = x.len() as f64;
            if n < 3.0 {
                return Err(XlError::Div0);
            }
            let (sx, sy, sxy) = moments(x, y);
            if sx == 0.0 {
                return Err(XlError::Div0);
            }
            Ok(((sy - sxy * sxy / sx) / (n - 2.0)).sqrt())
        }))),
        "FORECAST" | "FORECAST.LINEAR" => d(3, 3, C(|c, a| {
            let x0 = super::functions::num_arg(c, &a[0])?;
            paired(c, &a[1..], |y, x| {
                let (sx, _, sxy) = moments(x, y);
                if sx == 0.0 {
                    return Err(XlError::Div0);
                }
                let b = sxy / sx;
                Ok(avg(y) - b * avg(x) + b * x0)
            })
        })),
        "GEOMEAN" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            if v.is_empty() || v.iter().any(|x| *x <= 0.0) {
                return Err(XlError::Num);
            }
            V::num((v.iter().map(|x| x.ln()).sum::<f64>() / v.len() as f64).exp())
        })),
        "HARMEAN" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            if v.is_empty() || v.iter().any(|x| *x <= 0.0) {
                return Err(XlError::Num);
            }
            V::num(v.len() as f64 / v.iter().map(|x| 1.0 / x).sum::<f64>())
        })),
        "AVEDEV" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            if v.is_empty() {
                return Err(XlError::Num);
            }
            let m = avg(&v);
            V::num(v.iter().map(|x| (x - m).abs()).sum::<f64>() / v.len() as f64)
        })),
        "DEVSQ" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            if v.is_empty() {
                return Err(XlError::Num);
            }
            let m = avg(&v);
            V::num(v.iter().map(|x| (x - m) * (x - m)).sum())
        })),
        "KURT" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            let n = v.len() as f64;
            if n < 4.0 {
                return Err(XlError::Div0);
            }
            let s = var(&v, true)?.sqrt();
            if s == 0.0 {
                return Err(XlError::Div0);
            }
            let m = avg(&v);
            let sum4: f64 = v.iter().map(|x| ((x - m) / s).powi(4)).sum();
            V::num(n * (n + 1.0) / ((n - 1.0) * (n - 2.0) * (n - 3.0)) * sum4 - 3.0 * (n - 1.0).powi(2) / ((n - 2.0) * (n - 3.0)))
        })),
        "SKEW" => d(1, N, C(|c, a| {
            let v = numbers(c, a, false)?;
            let n = v.len() as f64;
            if n < 3.0 {
                return Err(XlError::Div0);
            }
            let s = var(&v, true)?.sqrt();
            if s == 0.0 {
                return Err(XlError::Div0);
            }
            let m = avg(&v);
            let sum3: f64 = v.iter().map(|x| ((x - m) / s).powi(3)).sum();
            V::num(n / ((n - 1.0) * (n - 2.0)) * sum3)
        })),
        "STANDARDIZE" => d(3, 3, S(|_, a| {
            let x = to_num(&a[0])?;
            let m = to_num(&a[1])?;
            let s = to_num(&a[2])?;
            if s <= 0.0 {
                return Err(XlError::Num);
            }
            V::num((x - m) / s)
        })),
        "NORMDIST" | "NORM.DIST" => d(4, 4, S(|_, a| {
            let x = to_num(&a[0])?;
            let m = to_num(&a[1])?;
            let s = to_num(&a[2])?;
            let cum = to_bool(&a[3])?;
            if s <= 0.0 {
                return Err(XlError::Num);
            }
            let z = (x - m) / s;
            V::num(if cum { norm_cdf(z) } else { (-0.5 * z * z).exp() / (s * (2.0 * std::f64::consts::PI).sqrt()) })
        })),
        "NORMSDIST" => d(1, 1, S(|_, a| V::num(norm_cdf(to_num(&a[0])?)))),
        "NORM.S.DIST" => d(2, 2, S(|_, a| {
            let z = to_num(&a[0])?;
            V::num(if to_bool(&a[1])? { norm_cdf(z) } else { (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt() })
        })),
        "NORMINV" | "NORM.INV" => d(3, 3, S(|_, a| {
            let p = to_num(&a[0])?;
            let m = to_num(&a[1])?;
            let s = to_num(&a[2])?;
            if p <= 0.0 || p >= 1.0 || s <= 0.0 {
                return Err(XlError::Num);
            }
            V::num(m + s * norm_inv(p))
        })),
        "NORMSINV" | "NORM.S.INV" => d(1, 1, S(|_, a| {
            let p = to_num(&a[0])?;
            if p <= 0.0 || p >= 1.0 {
                return Err(XlError::Num);
            }
            V::num(norm_inv(p))
        })),
        "EXPON.DIST" => d(3, 3, S(|_, a| {
            let x = to_num(&a[0])?;
            let l = to_num(&a[1])?;
            if x < 0.0 || l <= 0.0 {
                return Err(XlError::Num);
            }
            V::num(if to_bool(&a[2])? { 1.0 - (-l * x).exp() } else { l * (-l * x).exp() })
        })),
        "POISSON.DIST" => d(3, 3, S(|_, a| {
            let k = to_num(&a[0])?.trunc();
            let m = to_num(&a[1])?;
            if k < 0.0 || m < 0.0 {
                return Err(XlError::Num);
            }
            let pmf = |i: f64| (i * m.ln() - m - ln_gamma(i + 1.0)).exp();
            if to_bool(&a[2])? {
                let mut s = 0.0;
                let mut i = 0.0;
                while i <= k {
                    s += if m == 0.0 { if i == 0.0 { 1.0 } else { 0.0 } } else { pmf(i) };
                    i += 1.0;
                }
                V::num(s)
            } else {
                V::num(if m == 0.0 { if k == 0.0 { 1.0 } else { 0.0 } } else { pmf(k) })
            }
        })),
        "BINOM.DIST" => d(4, 4, S(|_, a| {
            let k = to_num(&a[0])?.trunc();
            let n = to_num(&a[1])?.trunc();
            let p = to_num(&a[2])?;
            if k < 0.0 || k > n || !(0.0..=1.0).contains(&p) {
                return Err(XlError::Num);
            }
            let pmf = |i: f64| combin(n, i).unwrap_or(0.0) * p.powf(i) * (1.0 - p).powf(n - i);
            if to_bool(&a[3])? {
                let mut s = 0.0;
                let mut i = 0.0;
                while i <= k {
                    s += pmf(i);
                    i += 1.0;
                }
                V::num(s)
            } else {
                V::num(pmf(k))
            }
        })),
        "TRIMMEAN" => d(2, 2, C(|c, a| {
            let mut v = numbers(c, &a[..1], false)?;
            let p = super::functions::num_arg(c, &a[1])?;
            if !(0.0..1.0).contains(&p) || v.is_empty() {
                return Err(XlError::Num);
            }
            sort(&mut v);
            let k = ((v.len() as f64 * p) / 2.0).floor() as usize;
            let inner = &v[k..v.len() - k];
            mean(inner)
        })),
        "FREQUENCY" => d(2, 2, C(|c, a| {
            let data = numbers(c, &a[..1], false)?;
            let bins = numbers(c, &a[1..2], false)?;
            let mut order: Vec<usize> = (0..bins.len()).collect();
            order.sort_by(|&i, &j| bins[i].partial_cmp(&bins[j]).unwrap_or(std::cmp::Ordering::Equal));
            let mut counts = vec![0.0; bins.len() + 1];
            for x in data {
                match order.iter().find(|&&i| x <= bins[i]) {
                    Some(&i) => counts[i] += 1.0,
                    None => counts[bins.len()] += 1.0,
                }
            }
            let n = counts.len();
            Ok(V::Arr(Rc::new(Arr::new(n, 1, counts.into_iter().map(V::Num).collect()))))
        })),
        "GAMMALN" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            if x <= 0.0 {
                return Err(XlError::Num);
            }
            V::num(ln_gamma(x))
        })),
        "GAMMA" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            if x <= 0.0 && x.fract() == 0.0 {
                return Err(XlError::Num);
            }
            V::num(gamma(x))
        })),
        "FISHER" => d(1, 1, S(|_, a| {
            let x = to_num(&a[0])?;
            if x <= -1.0 || x >= 1.0 {
                return Err(XlError::Num);
            }
            V::num(0.5 * ((1.0 + x) / (1.0 - x)).ln())
        })),
        "FISHERINV" => d(1, 1, S(|_, a| V::num(to_num(&a[0])?.tanh()))),
        _ => None,
    }
}

// ------------------------------------------------------------------ helpers

fn blank_zero(v: V) -> V {
    if v == V::Blank {
        V::Num(0.0)
    } else {
        v
    }
}

fn pos(x: f64) -> Result<f64, XlError> {
    if x <= 0.0 {
        Err(XlError::Num)
    } else {
        Ok(x)
    }
}

fn nz(x: f64) -> Result<f64, XlError> {
    if x == 0.0 {
        Err(XlError::Div0)
    } else {
        Ok(x)
    }
}

fn dom(x: f64, lo: f64, hi: f64) -> Result<f64, XlError> {
    if x < lo || x > hi {
        Err(XlError::Num)
    } else {
        Ok(x)
    }
}

/// Snap a quotient to an integer when it is within floating-point noise of one.
pub fn clean(q: f64) -> f64 {
    let r = q.round();
    if (q - r).abs() <= 1e-9 * r.abs().max(1.0) {
        r
    } else {
        q
    }
}

/// Round to 15 significant digits (Excel's displayed precision).
pub fn sig15(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let (d, p) = decimal_digits(x, 15);
    let mut s = String::from(if x < 0.0 { "-0." } else { "0." });
    for v in d {
        s.push((b'0' + v) as char);
    }
    s.push_str(&format!("e{p}"));
    s.parse().unwrap_or(x)
}

/// ROUNDUP (away from zero) / ROUNDDOWN (toward zero) at `places` decimals.
pub fn round_dir(x: f64, places: i32, up: bool) -> f64 {
    let x = sig15(x);
    let f = 10f64.powi(places);
    let scaled = sig15(x * f);
    let r = if up { scaled.abs().ceil() } else { scaled.abs().floor() };
    let r = if x < 0.0 { -r } else { r };
    sig15(r / f)
}

fn f_mround(_: &mut Ctx, a: &[V]) -> R {
    let n = to_num(&a[0])?;
    let m = to_num(&a[1])?;
    if m == 0.0 {
        return Ok(V::Num(0.0));
    }
    if (n > 0.0 && m < 0.0) || (n < 0.0 && m > 0.0) {
        return Err(XlError::Num);
    }
    let q = round_half_up(sig15(n / m), 0);
    V::num(sig15(q * m))
}

fn f_ceiling(_: &mut Ctx, a: &[V]) -> R {
    let x = to_num(&a[0])?;
    let s = if a.len() > 1 { to_num(&a[1])? } else { 1.0 };
    if s == 0.0 {
        return Ok(V::Num(0.0));
    }
    if x > 0.0 && s < 0.0 {
        return Err(XlError::Num);
    }
    V::num(sig15(clean(x / s).ceil() * s))
}

fn f_floor(_: &mut Ctx, a: &[V]) -> R {
    let x = to_num(&a[0])?;
    let s = if a.len() > 1 { to_num(&a[1])? } else { 1.0 };
    if s == 0.0 {
        return if x == 0.0 { Ok(V::Num(0.0)) } else { Err(XlError::Div0) };
    }
    if x > 0.0 && s < 0.0 {
        return Err(XlError::Num);
    }
    V::num(sig15(clean(x / s).floor() * s))
}

fn f_ceiling_math(_: &mut Ctx, a: &[V]) -> R {
    let x = to_num(&a[0])?;
    let s = if a.len() > 1 && a[1] != V::Blank { to_num(&a[1])?.abs() } else { 1.0 };
    let mode = if a.len() > 2 { to_num(&a[2])? } else { 0.0 };
    if s == 0.0 {
        return Ok(V::Num(0.0));
    }
    let q = clean(x / s);
    let r = if x < 0.0 && mode != 0.0 { -((-q).ceil()) } else { q.ceil() };
    V::num(sig15(r * s))
}

fn f_floor_math(_: &mut Ctx, a: &[V]) -> R {
    let x = to_num(&a[0])?;
    let s = if a.len() > 1 && a[1] != V::Blank { to_num(&a[1])?.abs() } else { 1.0 };
    let mode = if a.len() > 2 { to_num(&a[2])? } else { 0.0 };
    if s == 0.0 {
        return Ok(V::Num(0.0));
    }
    let q = clean(x / s);
    let r = if x < 0.0 && mode != 0.0 { -((-q).floor()) } else { q.floor() };
    V::num(sig15(r * s))
}

pub fn fact(n: f64) -> Result<f64, XlError> {
    let n = n.trunc();
    if n < 0.0 {
        return Err(XlError::Num);
    }
    if n > 170.0 {
        return Err(XlError::Num);
    }
    let mut r = 1.0;
    let mut i = 2.0;
    while i <= n {
        r *= i;
        i += 1.0;
    }
    Ok(r)
}

pub fn combin(n: f64, k: f64) -> Result<f64, XlError> {
    if n < 0.0 || k < 0.0 || k > n {
        return Err(XlError::Num);
    }
    let k = k.min(n - k);
    let mut r = 1.0;
    let mut i = 0.0;
    while i < k {
        r = r * (n - i) / (i + 1.0);
        i += 1.0;
    }
    Ok(r.round())
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

fn roman(mut n: u32) -> String {
    let table =
        [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")];
    let mut s = String::new();
    for (v, r) in table {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

fn arabic(t: &str) -> Result<f64, XlError> {
    let t = t.trim();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t),
    };
    let val = |c: char| match c.to_ascii_uppercase() {
        'I' => Some(1),
        'V' => Some(5),
        'X' => Some(10),
        'L' => Some(50),
        'C' => Some(100),
        'D' => Some(500),
        'M' => Some(1000),
        _ => None,
    };
    let vals: Vec<i64> = t.chars().map(val).collect::<Option<Vec<_>>>().ok_or(XlError::Value)?;
    let mut total = 0i64;
    for i in 0..vals.len() {
        if i + 1 < vals.len() && vals[i] < vals[i + 1] {
            total -= vals[i];
        } else {
            total += vals[i];
        }
    }
    Ok(if neg { -total as f64 } else { total as f64 })
}

fn sort(v: &mut [f64]) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
}

fn avg(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

fn mean(v: &[f64]) -> R {
    if v.is_empty() {
        return Err(XlError::Div0);
    }
    V::num(avg(v))
}

fn var(v: &[f64], sample: bool) -> Result<f64, XlError> {
    let n = v.len();
    if n == 0 || (sample && n < 2) {
        return Err(XlError::Div0);
    }
    let m = avg(v);
    let ss: f64 = v.iter().map(|x| (x - m) * (x - m)).sum();
    Ok(ss / if sample { (n - 1) as f64 } else { n as f64 })
}

fn moments(x: &[f64], y: &[f64]) -> (f64, f64, f64) {
    let mx = avg(x);
    let my = avg(y);
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut sxy = 0.0;
    for (a, b) in x.iter().zip(y) {
        sx += (a - mx) * (a - mx);
        sy += (b - my) * (b - my);
        sxy += (a - mx) * (b - my);
    }
    (sx, sy, sxy)
}

/// Two equally-sized arrays reduced to the positions where both are numbers.
fn paired(ctx: &mut Ctx, a: &[Expr], f: impl Fn(&[f64], &[f64]) -> Result<f64, XlError>) -> R {
    let x = arr_arg(ctx, &a[0])?;
    let y = arr_arg(ctx, &a[1])?;
    // Whole-column references are clipped independently; compare logical sizes.
    let (xa, ya) = (x.data.len(), y.data.len());
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let n = xa.max(ya);
    if x.rows * x.cols != y.rows * y.cols && !(is_ref(ctx, &a[0]) && is_ref(ctx, &a[1])) {
        return Err(XlError::NA);
    }
    for i in 0..n {
        let p = x.data.get(i).cloned().unwrap_or(V::Blank);
        let q = y.data.get(i).cloned().unwrap_or(V::Blank);
        if let V::Err(e) = p {
            return Err(e);
        }
        if let V::Err(e) = q {
            return Err(e);
        }
        if let (V::Num(p), V::Num(q)) = (p, q) {
            xs.push(p);
            ys.push(q);
        }
    }
    if xs.is_empty() {
        return Err(XlError::Div0);
    }
    V::num(f(&xs, &ys)?)
}

fn is_ref(ctx: &mut Ctx, e: &Expr) -> bool {
    matches!(e, Expr::Ref(_)) || matches!(ctx.eval(e), V::Ref(_))
}

fn pairs_fold(ctx: &mut Ctx, a: &[Expr], f: fn(f64, f64) -> f64) -> R {
    let x = arr_arg(ctx, &a[0])?;
    let y = arr_arg(ctx, &a[1])?;
    if x.data.len() != y.data.len() {
        return Err(XlError::NA);
    }
    let mut s = 0.0;
    for (p, q) in x.data.iter().zip(y.data.iter()) {
        if let V::Err(e) = p {
            return Err(*e);
        }
        if let V::Err(e) = q {
            return Err(*e);
        }
        if let (V::Num(p), V::Num(q)) = (p, q) {
            s += f(*p, *q);
        }
    }
    V::num(s)
}

fn f_sumproduct(ctx: &mut Ctx, a: &[Expr]) -> R {
    let mut arrays = Vec::new();
    for e in a {
        let v = eval_arr(ctx, e);
        let arr = match v {
            V::Ref(area) => ctx.area_arr(area),
            V::Arr(x) => x,
            V::Err(e) => return Err(e),
            V::Refs(_) => return Err(XlError::Value),
            other => Rc::new(Arr::new(1, 1, vec![other])),
        };
        arrays.push(arr);
    }
    // Whole-column refs are clipped; use the largest logical extent present.
    let rows = arrays[0].rows;
    let cols = arrays[0].cols;
    for x in &arrays[1..] {
        if (x.rows != rows || x.cols != cols) && !(a.iter().all(|e| matches!(e, Expr::Ref(_)))) {
            return Err(XlError::Value);
        }
    }
    let rows = arrays.iter().map(|x| x.rows).max().unwrap_or(0);
    let cols = arrays.iter().map(|x| x.cols).max().unwrap_or(0);
    let mut sum = 0.0;
    for r in 0..rows {
        for c in 0..cols {
            let mut p = 1.0;
            for x in &arrays {
                let v = if r < x.rows && c < x.cols { &x.data[r * x.cols + c] } else { &V::Blank };
                match v {
                    V::Num(n) => p *= n,
                    V::Err(e) => return Err(*e),
                    _ => p = 0.0,
                }
            }
            sum += p;
        }
    }
    V::num(sum)
}

fn f_count(ctx: &mut Ctx, a: &[Expr]) -> R {
    let mut n = 0usize;
    for e in a {
        let v = eval_arr(ctx, e);
        match v {
            V::Ref(_) | V::Refs(_) | V::Arr(_) => {
                let mut vals = Vec::new();
                flatten(ctx, v, &mut vals);
                n += vals.iter().filter(|x| matches!(x, V::Num(_))).count();
            }
            V::Num(_) | V::Bool(_) => n += 1,
            V::Str(s) if super::eval::text_to_num(&s).is_some() => {
                n += 1;
            }
            _ => {}
        }
    }
    Ok(V::Num(n as f64))
}

fn f_counta(ctx: &mut Ctx, a: &[Expr]) -> R {
    let mut n = 0usize;
    for e in a {
        if let Expr::Missing = e {
            n += 1;
            continue;
        }
        let v = eval_arr(ctx, e);
        match v {
            V::Ref(_) | V::Refs(_) | V::Arr(_) => {
                let mut vals = Vec::new();
                flatten(ctx, v, &mut vals);
                n += vals.iter().filter(|x| !matches!(x, V::Blank)).count();
            }
            V::Blank => {}
            _ => n += 1,
        }
    }
    Ok(V::Num(n as f64))
}

fn f_countblank(ctx: &mut Ctx, a: &[Expr]) -> R {
    let v = ctx.eval(&a[0]);
    match v {
        V::Ref(area) => {
            let total = area.rows() as f64 * area.cols() as f64;
            let mut nonblank = 0.0;
            ctx.for_each(area, &mut |_, _, _, x| match x {
                V::Blank => {}
                V::Str(s) if s.is_empty() => {}
                _ => nonblank += 1.0,
            });
            Ok(V::Num(total - nonblank))
        }
        V::Err(e) => Err(e),
        _ => Err(XlError::Value),
    }
}

/// Resolve criteria-range/criteria pairs into areas of identical shape.
fn crit_pairs(ctx: &mut Ctx, a: &[Expr]) -> Result<Vec<(Area, V)>, XlError> {
    let mut out = Vec::new();
    for pair in a.chunks(2) {
        if pair.len() != 2 {
            return Err(XlError::Value);
        }
        let area = match ctx.eval(&pair[0]) {
            V::Ref(r) => r,
            V::Err(e) => return Err(e),
            _ => return Err(XlError::Value),
        };
        let c = ctx.eval(&pair[1]);
        let c = ctx.deref(c);
        out.push((area, c));
    }
    Ok(out)
}

/// Apply `f` over each criteria value when a criteria argument is an array
/// (e.g. `COUNTIF(A:A, {"a","b"})`), producing an array result.
fn over_crit_arrays(ctx: &mut Ctx, crits: &[V], f: &dyn Fn(&mut Ctx, &[Crit]) -> R) -> R {
    if !crits.iter().any(|c| matches!(c, V::Arr(_))) {
        let parsed: Vec<Crit> = crits.iter().map(criteria::parse).collect();
        return f(ctx, &parsed);
    }
    let rows = crits.iter().map(|c| dims(c).0).max().unwrap_or(1);
    let cols = crits.iter().map(|c| dims(c).1).max().unwrap_or(1);
    let mut data = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            let parsed: Vec<Crit> = crits.iter().map(|x| criteria::parse(&elem(x, r, c))).collect();
            data.push(f(ctx, &parsed).unwrap_or_else(V::Err));
        }
    }
    Ok(V::Arr(Rc::new(Arr::new(rows, cols, data))))
}

fn f_countif(ctx: &mut Ctx, a: &[Expr]) -> R {
    f_countifs(ctx, a)
}

fn f_countifs(ctx: &mut Ctx, a: &[Expr]) -> R {
    let pairs = crit_pairs(ctx, a)?;
    let (r0, c0) = (pairs[0].0.rows(), pairs[0].0.cols());
    if pairs.iter().any(|(ar, _)| ar.rows() != r0 || ar.cols() != c0) {
        return Err(XlError::Value);
    }
    let areas: Vec<Area> = pairs.iter().map(|p| p.0).collect();
    let crits: Vec<V> = pairs.into_iter().map(|p| p.1).collect();
    over_crit_arrays(ctx, &crits, &|ctx, cs| {
        let base = ctx.clip(areas[0]);
        let (rows, cols) = (base.rows(), base.cols());
        let mut grids = Vec::new();
        for ar in &areas {
            let clipped = ctx.clip(*ar);
            // Use the largest clipped extent so no data cell is missed.
            grids.push((ar, clipped));
        }
        let rows = grids.iter().map(|(_, c)| c.rows()).max().unwrap_or(rows).max(rows);
        let cols = grids.iter().map(|(_, c)| c.cols()).max().unwrap_or(cols).max(cols);
        let rows = rows.min(areas[0].rows());
        let cols = cols.min(areas[0].cols());
        let data: Vec<Rc<Arr>> = areas.iter().map(|ar| grid(ctx, *ar, rows, cols)).collect();
        let mut n = 0.0;
        for i in 0..rows * cols {
            if cs.iter().zip(data.iter()).all(|(c, g)| criteria::matches(c, &g.data[i])) {
                n += 1.0;
            }
        }
        // Cells beyond the data are blank in every range.
        let total = areas[0].rows() as f64 * areas[0].cols() as f64;
        let rest = total - (rows * cols) as f64;
        if rest > 0.0 && cs.iter().all(|c| criteria::matches(c, &V::Blank)) {
            n += rest;
        }
        Ok(V::Num(n))
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Agg {
    Sum,
    Avg,
    Max,
    Min,
}

fn agg_over(ctx: &mut Ctx, target: Area, areas: &[Area], cs: &[Crit], agg: Agg) -> R {
    let mut rows = ctx.clip(target).rows();
    let mut cols = ctx.clip(target).cols();
    for ar in areas {
        let c = ctx.clip(*ar);
        rows = rows.max(c.rows());
        cols = cols.max(c.cols());
    }
    let rows = rows.min(target.rows());
    let cols = cols.min(target.cols());
    let t = grid(ctx, target, rows, cols);
    let gs: Vec<Rc<Arr>> = areas.iter().map(|ar| grid(ctx, *ar, rows, cols)).collect();
    let mut acc: Vec<f64> = Vec::new();
    for i in 0..rows * cols {
        if cs.iter().zip(gs.iter()).all(|(c, g)| criteria::matches(c, &g.data[i])) {
            match &t.data[i] {
                V::Num(n) => acc.push(*n),
                V::Err(e) => return Err(*e),
                _ => {}
            }
        }
    }
    match agg {
        Agg::Sum => V::num(acc.iter().sum()),
        Agg::Avg => mean(&acc),
        Agg::Max => Ok(V::Num(acc.iter().cloned().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x)))).unwrap_or(0.0))),
        Agg::Min => Ok(V::Num(acc.iter().cloned().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.min(x)))).unwrap_or(0.0))),
    }
}

fn ifs_agg(ctx: &mut Ctx, a: &[Expr], agg: Agg) -> R {
    let target = match ctx.eval(&a[0]) {
        V::Ref(r) => r,
        V::Err(e) => return Err(e),
        _ => return Err(XlError::Value),
    };
    let pairs = crit_pairs(ctx, &a[1..])?;
    if pairs.iter().any(|(ar, _)| ar.rows() != target.rows() || ar.cols() != target.cols()) {
        return Err(XlError::Value);
    }
    let areas: Vec<Area> = pairs.iter().map(|p| p.0).collect();
    let crits: Vec<V> = pairs.into_iter().map(|p| p.1).collect();
    over_crit_arrays(ctx, &crits, &|ctx, cs| agg_over(ctx, target, &areas, cs, agg))
}

/// SUMIF/AVERAGEIF: the sum range takes the shape of the criteria range,
/// anchored at its own top-left cell.
fn single_if(ctx: &mut Ctx, a: &[Expr], agg: Agg) -> R {
    let range = match ctx.eval(&a[0]) {
        V::Ref(r) => r,
        V::Err(e) => return Err(e),
        _ => return Err(XlError::Value),
    };
    let target = if a.len() > 2 && !matches!(a[2], Expr::Missing) {
        match ctx.eval(&a[2]) {
            V::Ref(r) => Area { r1: r.r0 + (range.r1 - range.r0), c1: r.c0 + (range.c1 - range.c0), ..r },
            V::Err(e) => return Err(e),
            _ => return Err(XlError::Value),
        }
    } else {
        range
    };
    let c = ctx.eval(&a[1]);
    let c = ctx.deref(c);
    over_crit_arrays(ctx, &[c], &|ctx, cs| agg_over(ctx, target, &[range], cs, agg))
}

fn f_sumif(ctx: &mut Ctx, a: &[Expr]) -> R {
    single_if(ctx, a, Agg::Sum)
}

fn f_averageif(ctx: &mut Ctx, a: &[Expr]) -> R {
    single_if(ctx, a, Agg::Avg)
}

/// Numbers from reference arguments for SUBTOTAL/AGGREGATE, skipping cells
/// that themselves contain SUBTOTAL/AGGREGATE and, optionally, hidden rows
/// and error values.
fn subtotal_numbers(ctx: &mut Ctx, args: &[Expr], skip_hidden: bool, skip_errors: bool, counta: bool) -> Result<Vec<f64>, XlError> {
    let mut out = Vec::new();
    for e in args {
        let v = ctx.eval(e);
        let areas: Vec<Area> = match v {
            V::Ref(a) => vec![a],
            V::Refs(l) => l.as_ref().clone(),
            V::Err(e) => return Err(e),
            other => {
                // Non-reference arguments behave like SUM's direct arguments.
                match other {
                    V::Num(n) => out.push(n),
                    V::Arr(a) => a.data.iter().for_each(|x| {
                        if let V::Num(n) = x {
                            out.push(*n)
                        }
                    }),
                    _ => {}
                }
                continue;
            }
        };
        for area in areas {
            let mut cells: Vec<(u32, u32, V)> = Vec::new();
            ctx.for_each(area, &mut |_, r, c, x| cells.push((r, c, x)));
            for (r, c, x) in cells {
                let key = (area.sheet, r, c);
                if let Some(f) = ctx.formulas.get(&key) {
                    let mut nested = false;
                    for_each_func(&f.ast, &mut |n| {
                        if n == "SUBTOTAL" || n == "AGGREGATE" {
                            nested = true;
                        }
                    });
                    if nested {
                        continue;
                    }
                }
                if skip_hidden {
                    let hidden = ctx.wb.sheets.get(area.sheet as usize).and_then(|s| s.rows.get(&r)).is_some_and(|row| row.hidden);
                    if hidden {
                        continue;
                    }
                }
                match x {
                    V::Num(n) => out.push(n),
                    V::Err(e) => {
                        if !skip_errors {
                            return Err(e);
                        }
                    }
                    V::Blank => {}
                    _ => {
                        if counta {
                            out.push(0.0);
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

fn apply_fn_num(code: u32, v: &mut [f64], k: Option<f64>) -> R {
    match code {
        1 => mean(v),
        2 | 3 => Ok(V::Num(v.len() as f64)),
        4 => Ok(V::Num(v.iter().cloned().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x)))).unwrap_or(0.0))),
        5 => Ok(V::Num(v.iter().cloned().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.min(x)))).unwrap_or(0.0))),
        6 => V::num(v.iter().product()),
        7 => var(v, true).map(|x| V::Num(x.sqrt())),
        8 => var(v, false).map(|x| V::Num(x.sqrt())),
        9 => V::num(v.iter().sum()),
        10 => var(v, true).map(V::Num),
        11 => var(v, false).map(V::Num),
        12 => {
            if v.is_empty() {
                return Err(XlError::Num);
            }
            sort(v);
            let n = v.len();
            V::num(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
        }
        13 => {
            let mut best: Option<(f64, usize)> = None;
            for x in v.iter() {
                let cnt = v.iter().filter(|y| *y == x).count();
                if cnt > 1 && best.map_or(true, |(_, bc)| cnt > bc) {
                    best = Some((*x, cnt));
                }
            }
            best.map(|(x, _)| V::Num(x)).ok_or(XlError::NA)
        }
        14 | 15 => {
            let k = k.ok_or(XlError::Value)?.trunc();
            sort(v);
            if k < 1.0 || k as usize > v.len() {
                return Err(XlError::Num);
            }
            let i = k as usize - 1;
            Ok(V::Num(if code == 14 { v[v.len() - 1 - i] } else { v[i] }))
        }
        16 => {
            sort(v);
            percentile_inc(v, k.ok_or(XlError::Value)?)
        }
        17 => {
            sort(v);
            percentile_inc(v, k.ok_or(XlError::Value)?.trunc() / 4.0)
        }
        18 => {
            sort(v);
            percentile_exc(v, k.ok_or(XlError::Value)?)
        }
        19 => {
            sort(v);
            percentile_exc(v, k.ok_or(XlError::Value)?.trunc() / 4.0)
        }
        _ => Err(XlError::Value),
    }
}

fn f_subtotal(ctx: &mut Ctx, a: &[Expr]) -> R {
    let code = super::functions::num_arg(ctx, &a[0])?.trunc() as u32;
    let (base, hidden) = if code > 100 { (code - 100, true) } else { (code, false) };
    if !(1..=11).contains(&base) {
        return Err(XlError::Value);
    }
    if base == 3 {
        // COUNTA: count every non-empty value.
        let mut v = subtotal_numbers(ctx, &a[1..], hidden, true, true)?;
        return apply_fn_num(3, &mut v, None);
    }
    let mut v = subtotal_numbers(ctx, &a[1..], hidden, false, false)?;
    apply_fn_num(base, &mut v, None)
}

fn f_aggregate(ctx: &mut Ctx, a: &[Expr]) -> R {
    let code = super::functions::num_arg(ctx, &a[0])?.trunc() as u32;
    let opt = super::functions::num_arg(ctx, &a[1])?.trunc() as u32;
    if !(1..=19).contains(&code) || opt > 7 {
        return Err(XlError::Value);
    }
    let skip_hidden = matches!(opt, 1 | 3 | 5 | 7);
    let skip_errors = matches!(opt, 2 | 3 | 6 | 7);
    if code >= 14 {
        if a.len() < 4 {
            return Err(XlError::Value);
        }
        let k = super::functions::num_arg(ctx, &a[3])?;
        let mut v = subtotal_numbers(ctx, &a[2..3], skip_hidden, skip_errors, false)?;
        return apply_fn_num(code, &mut v, Some(k));
    }
    let mut v = subtotal_numbers(ctx, &a[2..], skip_hidden, skip_errors, code == 3)?;
    apply_fn_num(code, &mut v, None)
}

fn kth(ctx: &mut Ctx, a: &[Expr], largest: bool) -> R {
    let mut v = numbers(ctx, &a[..1], false)?;
    sort(&mut v);
    let k = eval_arr(ctx, &a[1]);
    let k = ctx.deref(k);
    let f: SFn = if largest { kth_large } else { kth_small };
    let v = V::Arr(Rc::new(Arr::new(1, v.len(), v.into_iter().map(V::Num).collect())));
    // Pass the sorted data as the first lifted argument would broadcast it; do it by hand.
    match k {
        V::Arr(ks) => {
            let mut out = Vec::new();
            for kk in ks.data.iter() {
                out.push(f(ctx, &[v.clone(), kk.clone()]).unwrap_or_else(V::Err));
            }
            Ok(V::Arr(Rc::new(Arr::new(ks.rows, ks.cols, out))))
        }
        other => f(ctx, &[v, other]),
    }
}

fn kth_large(_: &mut Ctx, a: &[V]) -> R {
    kth_impl(a, true)
}
fn kth_small(_: &mut Ctx, a: &[V]) -> R {
    kth_impl(a, false)
}
fn kth_impl(a: &[V], largest: bool) -> R {
    let data = match &a[0] {
        V::Arr(x) => x.clone(),
        _ => return Err(XlError::Value),
    };
    let k = to_num(&a[1])?.ceil();
    let n = data.data.len();
    if k < 1.0 || k as usize > n {
        return Err(XlError::Num);
    }
    let i = k as usize - 1;
    Ok(if largest { data.data[n - 1 - i].clone() } else { data.data[i].clone() })
}

fn rank(ctx: &mut Ctx, a: &[Expr], average: bool) -> R {
    let x = super::functions::num_arg(ctx, &a[0])?;
    let v = numbers(ctx, &a[1..2], false)?;
    let asc = if a.len() > 2 { super::functions::num_arg(ctx, &a[2])? != 0.0 } else { false };
    if !v.contains(&x) {
        return Err(XlError::NA);
    }
    let better = v.iter().filter(|y| if asc { **y < x } else { **y > x }).count() as f64;
    if average {
        let ties = v.iter().filter(|y| **y == x).count() as f64;
        Ok(V::Num(better + (ties + 1.0) / 2.0))
    } else {
        Ok(V::Num(better + 1.0))
    }
}

fn with_sorted_k(ctx: &mut Ctx, a: &[Expr], f: fn(&[f64], f64) -> R) -> R {
    let mut v = numbers(ctx, &a[..1], false)?;
    if v.is_empty() {
        return Err(XlError::Num);
    }
    sort(&mut v);
    let k = eval_arr(ctx, &a[1]);
    let k = ctx.deref(k);
    match k {
        V::Arr(ks) => {
            let out = ks.data.iter().map(|kk| to_num(kk).and_then(|k| f(&v, k)).unwrap_or_else(V::Err)).collect();
            Ok(V::Arr(Rc::new(Arr::new(ks.rows, ks.cols, out))))
        }
        other => f(&v, to_num(&other)?),
    }
}

fn percentile_inc(v: &[f64], k: f64) -> R {
    if !(0.0..=1.0).contains(&k) || v.is_empty() {
        return Err(XlError::Num);
    }
    let h = (v.len() - 1) as f64 * k;
    let lo = h.floor() as usize;
    let hi = (lo + 1).min(v.len() - 1);
    V::num(v[lo] + (h - lo as f64) * (v[hi] - v[lo]))
}

fn percentile_exc(v: &[f64], k: f64) -> R {
    let n = v.len() as f64;
    if k <= 0.0 || k >= 1.0 || v.is_empty() {
        return Err(XlError::Num);
    }
    let h = (n + 1.0) * k;
    if h < 1.0 || h > n {
        return Err(XlError::Num);
    }
    let lo = h.floor() as usize - 1;
    let hi = (lo + 1).min(v.len() - 1);
    V::num(v[lo] + (h - h.floor()) * (v[hi] - v[lo]))
}

fn f_percentrank(ctx: &mut Ctx, a: &[Expr]) -> R {
    let mut v = numbers(ctx, &a[..1], false)?;
    let x = super::functions::num_arg(ctx, &a[1])?;
    let sig = if a.len() > 2 { super::functions::num_arg(ctx, &a[2])?.trunc() } else { 3.0 };
    if v.is_empty() || sig < 1.0 {
        return Err(XlError::Num);
    }
    sort(&mut v);
    let n = v.len();
    if x < v[0] || x > v[n - 1] {
        return Err(XlError::NA);
    }
    if n == 1 {
        return Ok(V::Num(1.0));
    }
    let less = |t: f64| v.iter().filter(|y| **y < t).count() as f64;
    let pr = if v.contains(&x) {
        less(x) / (n - 1) as f64
    } else {
        let i = v.iter().rposition(|y| *y < x).unwrap_or(0);
        let (lo, hi) = (v[i], v[i + 1]);
        let rl = less(lo) / (n - 1) as f64;
        let rh = less(hi) / (n - 1) as f64;
        rl + (x - lo) / (hi - lo) * (rh - rl)
    };
    let f = 10f64.powi(sig as i32);
    V::num((sig15(pr * f)).floor() / f)
}

fn f_mmult(ctx: &mut Ctx, a: &[Expr]) -> R {
    let x = arr_arg(ctx, &a[0])?;
    let y = arr_arg(ctx, &a[1])?;
    if x.cols != y.rows {
        return Err(XlError::Value);
    }
    let mut data = Vec::with_capacity(x.rows * y.cols);
    for i in 0..x.rows {
        for j in 0..y.cols {
            let mut s = 0.0;
            for k in 0..x.cols {
                let p = match x.get(i, k) {
                    V::Num(n) => *n,
                    _ => return Err(XlError::Value),
                };
                let q = match y.get(k, j) {
                    V::Num(n) => *n,
                    _ => return Err(XlError::Value),
                };
                s += p * q;
            }
            data.push(V::Num(s));
        }
    }
    Ok(V::Arr(Rc::new(Arr::new(x.rows, y.cols, data))))
}

fn f_mdeterm(ctx: &mut Ctx, a: &[Expr]) -> R {
    let m = arr_arg(ctx, &a[0])?;
    if m.rows != m.cols {
        return Err(XlError::Value);
    }
    let n = m.rows;
    let mut mat = vec![0.0; n * n];
    for (slot, v) in mat.iter_mut().zip(m.data.iter()) {
        *slot = match v {
            V::Num(x) => *x,
            _ => return Err(XlError::Value),
        };
    }
    // Gaussian elimination with partial pivoting.
    let mut det = 1.0;
    for col in 0..n {
        let piv = (col..n).max_by(|&i, &j| mat[i * n + col].abs().partial_cmp(&mat[j * n + col].abs()).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(col);
        if mat[piv * n + col] == 0.0 {
            return Ok(V::Num(0.0));
        }
        if piv != col {
            for k in 0..n {
                mat.swap(piv * n + k, col * n + k);
            }
            det = -det;
        }
        det *= mat[col * n + col];
        for r in col + 1..n {
            let f = mat[r * n + col] / mat[col * n + col];
            for k in col..n {
                mat[r * n + k] -= f * mat[col * n + k];
            }
        }
    }
    V::num(det)
}

// ------------------------------------------------------------------ special functions

/// Complementary error function, accurate to about 1e-15.
pub fn erfc(x: f64) -> f64 {
    if x < 0.0 {
        return 2.0 - erfc(-x);
    }
    if x < 2.0 {
        // Maclaurin series of erf.
        let mut sum = x;
        let mut term = x;
        let x2 = x * x;
        let mut n = 0.0;
        loop {
            n += 1.0;
            term *= -x2 / n;
            let t = term / (2.0 * n + 1.0);
            sum += t;
            if t.abs() < 1e-17 * sum.abs() {
                break;
            }
            if n > 200.0 {
                break;
            }
        }
        return 1.0 - sum * 2.0 / std::f64::consts::PI.sqrt();
    }
    // Continued fraction (Lentz) for erfc.
    let tiny = 1e-300;
    let mut f = x;
    let mut c = x;
    let mut d = 0.0;
    for i in 1..300 {
        let an = i as f64 / 2.0;
        d = x + an * d;
        d = if d.abs() < tiny { tiny } else { d };
        c = x + an / c;
        c = if c.abs() < tiny { tiny } else { c };
        d = 1.0 / d;
        let delta = c * d;
        f *= delta;
        if (delta - 1.0).abs() < 1e-16 {
            break;
        }
    }
    (-x * x).exp() / (f * std::f64::consts::PI.sqrt())
}

pub fn norm_cdf(z: f64) -> f64 {
    0.5 * erfc(-z / std::f64::consts::SQRT_2)
}

/// Inverse standard normal CDF (Acklam's approximation refined by Halley steps).
pub fn norm_inv(p: f64) -> f64 {
    const A: [f64; 6] =
        [-3.969683028665376e+01, 2.209460984245205e+02, -2.759285104469687e+02, 1.383_577_518_672_69e2, -3.066479806614716e+01, 2.506628277459239e+00];
    const B: [f64; 5] = [-5.447609879822406e+01, 1.615858368580409e+02, -1.556989798598866e+02, 6.680131188771972e+01, -1.328068155288572e+01];
    const C: [f64; 6] =
        [-7.784894002430293e-03, -3.223964580411365e-01, -2.400758277161838e+00, -2.549732539343734e+00, 4.374664141464968e+00, 2.938163982698783e+00];
    const D: [f64; 4] = [7.784695709041462e-03, 3.224671290700398e-01, 2.445134137142996e+00, 3.754408661907416e+00];
    let pl = 0.02425;
    let mut x = if p < pl {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5]) / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= 1.0 - pl {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5]) / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    };
    for _ in 0..2 {
        let e = norm_cdf(x) - p;
        let u = e * (2.0 * std::f64::consts::PI).sqrt() * (x * x / 2.0).exp();
        x -= u / (1.0 + x * u / 2.0);
    }
    x
}

const LANCZOS: [f64; 9] = [
    0.999_999_999_999_809_9,
    676.520_368_121_885_1,
    -1_259.139_216_722_402_8,
    771.323_428_777_653_1,
    -176.615_029_162_140_6,
    12.507_343_278_686_905,
    -0.138_571_095_265_720_12,
    9.984_369_578_019_572e-6,
    1.505_632_735_149_311_6e-7,
];

pub fn gamma(x: f64) -> f64 {
    if x < 0.5 {
        return std::f64::consts::PI / ((std::f64::consts::PI * x).sin() * gamma(1.0 - x));
    }
    if x == x.trunc() && x <= 171.0 {
        return fact(x - 1.0).unwrap_or(f64::INFINITY);
    }
    let x = x - 1.0;
    let mut a = LANCZOS[0];
    let t = x + 7.5;
    for (i, c) in LANCZOS.iter().enumerate().skip(1) {
        a += c / (x + i as f64);
    }
    (2.0 * std::f64::consts::PI).sqrt() * t.powf(x + 0.5) * (-t).exp() * a
}

pub fn ln_gamma(x: f64) -> f64 {
    if x < 0.5 {
        return (std::f64::consts::PI / (std::f64::consts::PI * x).sin()).abs().ln() - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut a = LANCZOS[0];
    let t = x + 7.5;
    for (i, c) in LANCZOS.iter().enumerate().skip(1) {
        a += c / (x + i as f64);
    }
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + a.ln()
}

#[allow(dead_code)]
fn unused(_: &mut Ctx) -> R {
    let _ = (
        scalar_call as fn(&mut Ctx, &[Expr], SFn) -> R,
        lift as fn(&mut Ctx, &[V], SFn) -> R,
        scalar as fn(&mut Ctx, &Expr) -> V,
        compare as fn(&V, &V) -> Result<std::cmp::Ordering, XlError>,
    );
    Ok(V::Blank)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_functions() {
        assert!((norm_cdf(0.0) - 0.5).abs() < 1e-15);
        assert!((norm_cdf(1.0) - 0.841_344_746_068_542_9).abs() < 1e-14);
        assert!((norm_cdf(-3.0) - 0.001_349_898_031_630_094_6).abs() < 1e-15);
        assert!((norm_inv(0.975) - 1.959_963_984_540_054).abs() < 1e-12);
        assert!((gamma(5.0) - 24.0).abs() < 1e-9);
        assert!((gamma(0.5) - std::f64::consts::PI.sqrt()).abs() < 1e-12);
        assert!((ln_gamma(10.0) - 362880f64.ln()).abs() < 1e-10);
        assert_eq!(roman(1999), "MCMXCIX");
        assert_eq!(arabic("MCMXCIX"), Ok(1999.0));
    }

    #[test]
    fn rounding_dirs() {
        assert_eq!(round_dir(3.2, 0, true), 4.0);
        assert_eq!(round_dir(-3.2, 0, true), -4.0);
        assert_eq!(round_dir(0.1 * 3.0, 1, true), 0.3);
        assert_eq!(round_dir(1.23456, 3, false), 1.234);
        assert_eq!(round_dir(31415.92654, -2, true), 31500.0);
    }
}
