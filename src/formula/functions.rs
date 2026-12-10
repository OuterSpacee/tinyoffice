//! Function dispatch, argument helpers, logical and information functions.

use super::eval::{dims, elem, to_bool, to_num, to_text, Area, Arr, Binding, Ctx, Lambda, R, V};
use super::parse::{Expr, XlError};
use super::{fn_date, fn_fin, fn_lambda, fn_lookup, fn_math, fn_text};
use std::rc::Rc;

pub type SFn = fn(&mut Ctx, &[V]) -> R;
pub type CFn = fn(&mut Ctx, &[Expr]) -> R;

#[derive(Clone, Copy)]
pub enum Imp {
    /// Scalar function: arguments are dereferenced and the function is lifted over arrays.
    S(SFn),
    /// Custom: receives the unevaluated argument expressions.
    C(CFn),
}

pub struct Def {
    pub min: usize,
    pub max: usize,
    pub imp: Imp,
}

const N: usize = 255;

/// Every implemented function name, sorted.
pub fn names() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = ALL.to_vec();
    v.sort();
    v
}

#[rustfmt::skip] // grouped by category
pub const ALL: &[&str] = &[
    // logical
    "IF", "IFS", "IFERROR", "IFNA", "AND", "OR", "XOR", "NOT", "TRUE", "FALSE", "SWITCH", "CHOOSE", "LET",
    // LAMBDA and the functions that take one
    "LAMBDA", "MAP", "REDUCE", "SCAN", "BYROW", "BYCOL", "MAKEARRAY", "ISOMITTED",
    // information
    "ISBLANK", "ISNUMBER", "ISTEXT", "ISNONTEXT", "ISLOGICAL", "ISERROR", "ISERR", "ISNA", "ISEVEN", "ISODD",
    "ISREF", "ISFORMULA", "N", "T", "NA", "TYPE", "ERROR.TYPE",
    // math
    "SUM", "SUMPRODUCT", "SUMSQ", "SUMX2MY2", "SUMX2PY2", "SUMXMY2", "PRODUCT", "ABS", "SIGN", "ROUND", "ROUNDUP",
    "ROUNDDOWN", "MROUND", "CEILING", "CEILING.MATH", "CEILING.PRECISE", "FLOOR", "FLOOR.MATH", "FLOOR.PRECISE",
    "INT", "TRUNC", "MOD", "QUOTIENT", "POWER", "SQRT", "SQRTPI", "EXP", "LN", "LOG", "LOG10", "PI", "SIN",
    "COS", "TAN", "ASIN", "ACOS", "ATAN", "ATAN2", "SINH", "COSH", "TANH", "ASINH", "ACOSH", "ATANH", "COT",
    "CSC", "SEC", "DEGREES", "RADIANS", "FACT", "FACTDOUBLE", "COMBIN", "COMBINA", "PERMUT", "GCD", "LCM", "EVEN",
    "ODD", "RAND", "RANDBETWEEN", "SUMIF", "SUMIFS", "SUBTOTAL", "AGGREGATE", "MULTINOMIAL", "SERIESSUM", "BASE",
    "DECIMAL", "ROMAN", "ARABIC", "SEQUENCE", "MMULT", "MDETERM", "TRANSPOSE",
    // statistics
    "AVERAGE", "AVERAGEA", "AVERAGEIF", "AVERAGEIFS", "COUNT", "COUNTA", "COUNTBLANK", "COUNTIF", "COUNTIFS",
    "MAX", "MAXA", "MAXIFS", "MIN", "MINA", "MINIFS", "MEDIAN", "MODE", "MODE.SNGL", "STDEV", "STDEV.S", "STDEVA",
    "STDEVP", "STDEV.P", "STDEVPA", "VAR", "VAR.S", "VARA", "VARP", "VAR.P", "VARPA", "LARGE", "SMALL", "RANK",
    "RANK.EQ", "RANK.AVG", "PERCENTILE", "PERCENTILE.INC", "PERCENTILE.EXC", "QUARTILE", "QUARTILE.INC",
    "QUARTILE.EXC", "PERCENTRANK", "PERCENTRANK.INC", "CORREL", "PEARSON", "COVAR", "COVARIANCE.P",
    "COVARIANCE.S", "SLOPE", "INTERCEPT", "RSQ", "STEYX", "FORECAST", "FORECAST.LINEAR", "GEOMEAN", "HARMEAN",
    "AVEDEV", "DEVSQ", "KURT", "SKEW", "STANDARDIZE", "NORMDIST", "NORM.DIST", "NORMSDIST", "NORM.S.DIST",
    "NORMINV", "NORM.INV", "NORMSINV", "NORM.S.INV", "EXPON.DIST", "POISSON.DIST", "BINOM.DIST", "TRIMMEAN",
    "FREQUENCY", "GAMMALN", "GAMMA", "FISHER", "FISHERINV",
    // text
    "CONCATENATE", "CONCAT", "TEXTJOIN", "LEFT", "RIGHT", "MID", "LEN", "LOWER", "UPPER", "PROPER", "TRIM",
    "CLEAN", "SUBSTITUTE", "REPLACE", "FIND", "SEARCH", "REPT", "EXACT", "TEXT", "VALUE", "NUMBERVALUE", "FIXED",
    "DOLLAR", "CHAR", "CODE", "UNICHAR", "UNICODE", "TEXTBEFORE", "TEXTAFTER", "TEXTSPLIT", "VALUETOTEXT",
    "LEFTB", "RIGHTB", "MIDB", "LENB",
    // date and time
    "DATE", "TIME", "TODAY", "NOW", "YEAR", "MONTH", "DAY", "HOUR", "MINUTE", "SECOND", "WEEKDAY", "WEEKNUM",
    "ISOWEEKNUM", "EDATE", "EOMONTH", "DATEDIF", "DAYS", "DAYS360", "NETWORKDAYS", "NETWORKDAYS.INTL", "WORKDAY",
    "WORKDAY.INTL", "DATEVALUE", "TIMEVALUE", "YEARFRAC",
    // lookup and reference
    "VLOOKUP", "HLOOKUP", "XLOOKUP", "LOOKUP", "INDEX", "MATCH", "XMATCH", "OFFSET", "INDIRECT", "ROW", "ROWS",
    "COLUMN", "COLUMNS", "ADDRESS", "AREAS", "FILTER", "SORT", "SORTBY", "UNIQUE", "TAKE", "DROP", "VSTACK",
    "HSTACK", "TOCOL", "TOROW", "CHOOSECOLS", "CHOOSEROWS",
    // financial
    "PMT", "IPMT", "PPMT", "PV", "FV", "NPER", "RATE", "NPV", "XNPV", "IRR", "XIRR", "MIRR", "SLN", "SYD", "DDB",
    "DB", "VDB", "EFFECT", "NOMINAL", "CUMIPMT", "CUMPRINC", "PDURATION", "RRI", "ISPMT", "DOLLARDE", "DOLLARFR",
];

#[rustfmt::skip] // one function per entry, kept compact
pub fn lookup(name: &str) -> Option<Def> {
    use Imp::*;
    let d = |min: usize, max: usize, imp: Imp| Some(Def { min, max, imp });
    match name {
        // logical
        "IF" => d(1, 3, C(f_if)),
        "IFS" => d(2, N, C(f_ifs)),
        "IFERROR" => d(2, 2, C(f_iferror)),
        "IFNA" => d(2, 2, C(f_ifna)),
        "AND" => d(1, N, C(f_and)),
        "OR" => d(1, N, C(f_or)),
        "XOR" => d(1, N, C(f_xor)),
        "NOT" => d(1, 1, S(|_, a| Ok(V::Bool(!to_bool(&a[0])?)))),
        "TRUE" => d(0, 0, S(|_, _| Ok(V::Bool(true)))),
        "FALSE" => d(0, 0, S(|_, _| Ok(V::Bool(false)))),
        "SWITCH" => d(3, N, C(f_switch)),
        "CHOOSE" => d(2, N, C(f_choose)),
        "LET" => d(3, N, C(f_let)),
        "LAMBDA" => d(1, N, C(f_lambda)),
        "ISOMITTED" => d(1, 1, C(f_isomitted)),
        "MAP" | "REDUCE" | "SCAN" | "BYROW" | "BYCOL" | "MAKEARRAY" => fn_lambda::lookup(name),
        // `A1#` (the spill range of A1) is stored in files as ANCHORARRAY(A1).
        "ANCHORARRAY" => d(1, 1, C(f_anchorarray)),
        // information
        "ISBLANK" => d(1, 1, C(f_isblank)),
        "ISNUMBER" => d(1, 1, S(|_, a| Ok(V::Bool(matches!(a[0], V::Num(_)))))),
        "ISTEXT" => d(1, 1, S(|_, a| Ok(V::Bool(matches!(a[0], V::Str(_)))))),
        "ISNONTEXT" => d(1, 1, S(|_, a| Ok(V::Bool(!matches!(a[0], V::Str(_)))))),
        "ISLOGICAL" => d(1, 1, S(|_, a| Ok(V::Bool(matches!(a[0], V::Bool(_)))))),
        "ISERROR" => d(1, 1, S(|_, a| Ok(V::Bool(matches!(a[0], V::Err(_)))))),
        "ISERR" => d(1, 1, S(|_, a| Ok(V::Bool(matches!(a[0], V::Err(e) if e != XlError::NA))))),
        "ISNA" => d(1, 1, S(|_, a| Ok(V::Bool(matches!(a[0], V::Err(XlError::NA)))))),
        "ISEVEN" => d(1, 1, S(|_, a| Ok(V::Bool((to_num_strict(&a[0])?.trunc() as i64) % 2 == 0)))),
        "ISODD" => d(1, 1, S(|_, a| Ok(V::Bool((to_num_strict(&a[0])?.trunc() as i64) % 2 != 0)))),
        "ISREF" => d(1, 1, C(f_isref)),
        "ISFORMULA" => d(1, 1, C(f_isformula)),
        "N" => d(1, 1, S(f_n)),
        "T" => d(1, 1, S(|_, a| Ok(match &a[0] {
            V::Str(s) => V::Str(s.clone()),
            V::Err(e) => V::Err(*e),
            _ => V::Str(String::new()),
        }))),
        "NA" => d(0, 0, S(|_, _| Err(XlError::NA))),
        "TYPE" => d(1, 1, C(f_type)),
        "ERROR.TYPE" => d(1, 1, S(|_, a| match &a[0] {
            V::Err(e) => Ok(V::Num(e.code())),
            _ => Err(XlError::NA),
        })),
        _ => fn_math::lookup(name)
            .or_else(|| fn_text::lookup(name))
            .or_else(|| fn_date::lookup(name))
            .or_else(|| fn_lookup::lookup(name))
            .or_else(|| fn_fin::lookup(name)),
    }
}

/// LET(name1, value1, [name2, value2, ...], calculation): each value is
/// evaluated once and visible by its name in later values and the result.
fn f_let(ctx: &mut Ctx, args: &[Expr]) -> R {
    if args.len() % 2 == 0 {
        return Err(XlError::Value);
    }
    let base = ctx.let_scope.len();
    let mut result = Ok(V::Blank);
    for pair in args[..args.len() - 1].chunks(2) {
        let name = match &pair[0] {
            Expr::Name(None, n) if !n.contains('.') => n.clone(),
            _ => {
                result = Err(XlError::Value);
                break;
            }
        };
        let v = ctx.eval(&pair[1]);
        ctx.let_scope.push(Binding { name, value: v, omitted: false });
    }
    if result.is_ok() {
        result = Ok(ctx.eval(&args[args.len() - 1]));
    }
    ctx.let_scope.truncate(base);
    result
}

/// LAMBDA([parameter1, ...,] calculation): a function value. Parameters
/// that Excel would refuse (cell references, names with a period, a name
/// used twice, more than 253) give #VALUE!.
fn f_lambda(ctx: &mut Ctx, args: &[Expr]) -> R {
    if super::parse::lambda_params_error(args).is_some() {
        return Err(XlError::Value);
    }
    let params = args[..args.len() - 1]
        .iter()
        .map(|p| match p {
            Expr::Name(None, n) => n.clone(),
            _ => String::new(),
        })
        .collect();
    Ok(V::Lambda(Rc::new(Lambda { params, body: args[args.len() - 1].clone(), scope: ctx.let_scope.clone() })))
}

/// ISOMITTED(argument): TRUE for a LAMBDA parameter whose argument was left
/// empty in the call.
fn f_isomitted(ctx: &mut Ctx, args: &[Expr]) -> R {
    Ok(V::Bool(match &args[0] {
        Expr::Name(None, n) => ctx.binding(n).is_some_and(|b| b.omitted),
        _ => false,
    }))
}

fn f_anchorarray(ctx: &mut Ctx, args: &[Expr]) -> R {
    match ctx.eval(&args[0]) {
        V::Ref(a) if a.is_cell() => match ctx.spill_area((a.sheet, a.r0, a.c0)) {
            V::Err(e) => Err(e),
            v => Ok(v),
        },
        V::Err(e) => Err(e),
        _ => Err(XlError::Ref),
    }
}

pub fn call(ctx: &mut Ctx, name: &str, args: &[Expr]) -> R {
    let def = match lookup(name) {
        Some(d) => d,
        None => {
            // A LAMBDA held by a LET name, a parameter or a defined name.
            if let Some(r) = ctx.call_named(name, args) {
                return r;
            }
            ctx.unknown.insert(name.to_string());
            return Err(XlError::Name);
        }
    };
    if args.len() < def.min || args.len() > def.max {
        return Err(XlError::Value);
    }
    match def.imp {
        Imp::C(f) => f(ctx, args),
        Imp::S(f) => scalar_call(ctx, args, f),
    }
}

/// Evaluate arguments to scalars (implicit intersection outside array mode) and
/// lift the function element-wise over any array argument.
pub fn scalar_call(ctx: &mut Ctx, args: &[Expr], f: SFn) -> R {
    let mut vals = Vec::with_capacity(args.len());
    for a in args {
        let v = ctx.eval(a);
        let v = ctx.deref(v);
        vals.push(v);
    }
    lift(ctx, &vals, f)
}

pub fn lift(ctx: &mut Ctx, vals: &[V], f: SFn) -> R {
    if !vals.iter().any(|v| matches!(v, V::Arr(_))) {
        return f(ctx, vals);
    }
    let mut rows = 1;
    let mut cols = 1;
    for v in vals {
        let (r, c) = dims(v);
        if r > 1 {
            rows = if rows == 1 { r } else { rows.max(r) };
        }
        if c > 1 {
            cols = if cols == 1 { c } else { cols.max(c) };
        }
    }
    let mut data = Vec::with_capacity(rows * cols);
    let mut buf = Vec::with_capacity(vals.len());
    for r in 0..rows {
        for c in 0..cols {
            buf.clear();
            for v in vals {
                buf.push(elem(v, r, c));
            }
            let out = match f(ctx, &buf) {
                Ok(V::Num(n)) if !n.is_finite() => V::Err(XlError::Num),
                Ok(v) => match v {
                    V::Arr(a) => a.data.first().cloned().unwrap_or(V::Err(XlError::Value)),
                    other => other,
                },
                Err(e) => V::Err(e),
            };
            data.push(out);
        }
    }
    Ok(V::Arr(Rc::new(Arr::new(rows, cols, data))))
}

// ------------------------------------------------------------------ argument helpers

/// Evaluate with array semantics (ranges inside operators become arrays).
pub fn eval_arr(ctx: &mut Ctx, e: &Expr) -> V {
    let saved = ctx.array_mode;
    ctx.array_mode = true;
    let v = ctx.eval(e);
    ctx.array_mode = saved;
    v
}

/// Evaluate one argument to a scalar.
pub fn scalar(ctx: &mut Ctx, e: &Expr) -> V {
    let v = ctx.eval(e);
    ctx.scalar(v)
}

pub fn num_arg(ctx: &mut Ctx, e: &Expr) -> Result<f64, XlError> {
    let v = scalar(ctx, e);
    to_num(&v)
}

/// Numbers in strict sense for ISEVEN etc.: text is #VALUE! even if numeric.
pub fn to_num_strict(v: &V) -> Result<f64, XlError> {
    match v {
        V::Str(_) => Err(XlError::Value),
        other => to_num(other),
    }
}

/// Values of a reference/array argument in row-major order. References yield
/// only their stored (non-empty) cells; scalars yield themselves.
pub fn flatten(ctx: &mut Ctx, v: V, out: &mut Vec<V>) {
    match v {
        V::Ref(a) => {
            ctx.for_each(a, &mut |_, _, _, x| out.push(x));
        }
        V::Refs(list) => {
            for a in list.iter() {
                ctx.for_each(*a, &mut |_, _, _, x| out.push(x));
            }
        }
        V::Arr(a) => out.extend(a.data.iter().cloned()),
        other => out.push(other),
    }
}

/// Collect numbers like SUM/AVERAGE/MAX do. In references and arrays only
/// numbers count (with `a_mode`, text counts as 0 and logicals as 1/0); direct
/// arguments are coerced and non-numeric text is #VALUE!. Errors propagate.
pub fn numbers(ctx: &mut Ctx, args: &[Expr], a_mode: bool) -> Result<Vec<f64>, XlError> {
    let mut out = Vec::new();
    for a in args {
        if let Expr::Missing = a {
            out.push(0.0);
            continue;
        }
        let v = eval_arr(ctx, a);
        match v {
            V::Ref(_) | V::Refs(_) | V::Arr(_) => {
                let mut vals = Vec::new();
                flatten(ctx, v, &mut vals);
                for x in vals {
                    match x {
                        V::Num(n) => out.push(n),
                        V::Err(e) => return Err(e),
                        V::Bool(b) if a_mode => out.push(if b { 1.0 } else { 0.0 }),
                        V::Str(_) if a_mode => out.push(0.0),
                        _ => {}
                    }
                }
            }
            V::Err(e) => return Err(e),
            V::Blank => {}
            other => out.push(to_num(&other)?),
        }
    }
    Ok(out)
}

/// The area behind a reference argument.
pub fn area_arg(ctx: &mut Ctx, e: &Expr) -> Result<Area, XlError> {
    match ctx.eval(e) {
        V::Ref(a) => Ok(a),
        V::Err(x) => Err(x),
        _ => Err(XlError::Value),
    }
}

/// Evaluate an argument to a 2-D array (references are materialised, clipped
/// to the sheet's data so whole columns stay cheap).
pub fn arr_arg(ctx: &mut Ctx, e: &Expr) -> Result<Rc<Arr>, XlError> {
    let v = eval_arr(ctx, e);
    to_arr(ctx, v)
}

pub fn to_arr(ctx: &mut Ctx, v: V) -> Result<Rc<Arr>, XlError> {
    match v {
        V::Ref(a) => Ok(ctx.area_arr(a)),
        V::Arr(a) => Ok(a),
        V::Refs(_) => Err(XlError::Value),
        V::Err(e) => Err(e),
        other => Ok(Rc::new(Arr::new(1, 1, vec![other]))),
    }
}

/// Materialise exactly `rows` x `cols` cells starting at the area's origin.
pub fn grid(ctx: &mut Ctx, a: Area, rows: usize, cols: usize) -> Rc<Arr> {
    let sub = Area { r1: a.r0 + rows.max(1) as u32 - 1, c1: a.c0 + cols.max(1) as u32 - 1, ..a };
    let mut data = Vec::with_capacity(rows * cols);
    for r in sub.r0..=sub.r1 {
        for c in sub.c0..=sub.c1 {
            data.push(ctx.cell(a.sheet, r, c));
        }
    }
    let _ = &sub;
    Rc::new(Arr::new(rows, cols, data))
}

// ------------------------------------------------------------------ logical

fn f_if(ctx: &mut Ctx, a: &[Expr]) -> R {
    let c = ctx.eval(&a[0]);
    let c = ctx.deref(c);
    if let V::Arr(arr) = &c {
        // Array condition: evaluate both branches as arrays and pick element-wise.
        let t = if a.len() > 1 { let v = ctx.eval(&a[1]); ctx.deref(v) } else { V::Bool(true) };
        let f = if a.len() > 2 { let v = ctx.eval(&a[2]); ctx.deref(v) } else { V::Bool(false) };
        let (rows, cols) = (arr.rows.max(dims(&t).0).max(dims(&f).0), arr.cols.max(dims(&t).1).max(dims(&f).1));
        let mut data = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            for col in 0..cols {
                let cv = elem(&c, r, col);
                data.push(match to_bool(&cv) {
                    Ok(true) => none_blank(elem(&t, r, col)),
                    Ok(false) => none_blank(elem(&f, r, col)),
                    Err(e) => V::Err(e),
                });
            }
        }
        return Ok(V::Arr(Rc::new(Arr::new(rows, cols, data))));
    }
    let b = to_bool(&c)?;
    if b {
        if a.len() > 1 {
            Ok(missing_zero(&a[1], ctx.eval(&a[1])))
        } else {
            Ok(V::Bool(true))
        }
    } else if a.len() > 2 {
        Ok(missing_zero(&a[2], ctx.eval(&a[2])))
    } else {
        Ok(V::Bool(false))
    }
}

fn none_blank(v: V) -> V {
    v
}

fn missing_zero(e: &Expr, v: V) -> V {
    if matches!(e, Expr::Missing) {
        V::Num(0.0)
    } else {
        v
    }
}

fn f_ifs(ctx: &mut Ctx, a: &[Expr]) -> R {
    if a.len() % 2 != 0 {
        return Err(XlError::Value);
    }
    for pair in a.chunks(2) {
        let c = scalar(ctx, &pair[0]);
        if to_bool(&c)? {
            return Ok(ctx.eval(&pair[1]));
        }
    }
    Err(XlError::NA)
}

fn f_iferror(ctx: &mut Ctx, a: &[Expr]) -> R {
    let v = ctx.eval(&a[0]);
    let v = ctx.deref(v);
    match v {
        V::Err(_) => Ok(missing_zero(&a[1], ctx.eval(&a[1]))),
        V::Arr(arr) if arr.data.iter().any(|x| x.is_err()) => {
            let alt = ctx.eval(&a[1]);
            let alt = ctx.deref(alt);
            let data = arr
                .data
                .iter()
                .enumerate()
                .map(|(i, x)| if x.is_err() { elem(&alt, i / arr.cols, i % arr.cols) } else { x.clone() })
                .collect();
            Ok(V::Arr(Rc::new(Arr::new(arr.rows, arr.cols, data))))
        }
        other => Ok(other),
    }
}

fn f_ifna(ctx: &mut Ctx, a: &[Expr]) -> R {
    let v = ctx.eval(&a[0]);
    let v = ctx.deref(v);
    match v {
        V::Err(XlError::NA) => Ok(missing_zero(&a[1], ctx.eval(&a[1]))),
        V::Arr(arr) if arr.data.contains(&V::Err(XlError::NA)) => {
            let alt = ctx.eval(&a[1]);
            let alt = ctx.deref(alt);
            let data = arr
                .data
                .iter()
                .enumerate()
                .map(|(i, x)| if *x == V::Err(XlError::NA) { elem(&alt, i / arr.cols, i % arr.cols) } else { x.clone() })
                .collect();
            Ok(V::Arr(Rc::new(Arr::new(arr.rows, arr.cols, data))))
        }
        other => Ok(other),
    }
}

/// Logical values of AND/OR/XOR arguments: refs/arrays skip text and blanks.
fn logicals(ctx: &mut Ctx, a: &[Expr]) -> Result<Vec<bool>, XlError> {
    let mut out = Vec::new();
    for e in a {
        let v = eval_arr(ctx, e);
        match v {
            V::Ref(_) | V::Refs(_) | V::Arr(_) => {
                let mut vals = Vec::new();
                flatten(ctx, v, &mut vals);
                for x in vals {
                    match x {
                        V::Bool(b) => out.push(b),
                        V::Num(n) => out.push(n != 0.0),
                        V::Err(e) => return Err(e),
                        _ => {}
                    }
                }
            }
            V::Blank => {}
            other => out.push(to_bool(&other)?),
        }
    }
    if out.is_empty() {
        return Err(XlError::Value);
    }
    Ok(out)
}

fn f_and(ctx: &mut Ctx, a: &[Expr]) -> R {
    Ok(V::Bool(logicals(ctx, a)?.iter().all(|b| *b)))
}
fn f_or(ctx: &mut Ctx, a: &[Expr]) -> R {
    Ok(V::Bool(logicals(ctx, a)?.iter().any(|b| *b)))
}
fn f_xor(ctx: &mut Ctx, a: &[Expr]) -> R {
    Ok(V::Bool(logicals(ctx, a)?.iter().filter(|b| **b).count() % 2 == 1))
}

fn f_switch(ctx: &mut Ctx, a: &[Expr]) -> R {
    let v = scalar(ctx, &a[0]);
    if let V::Err(e) = v {
        return Err(e);
    }
    let rest = &a[1..];
    let pairs = rest.len() / 2;
    for i in 0..pairs {
        let cand = scalar(ctx, &rest[2 * i]);
        if let V::Err(e) = cand {
            return Err(e);
        }
        if super::eval::compare(&v, &cand).is_ok_and(|o| o.is_eq()) && std::mem::discriminant(&v) == std::mem::discriminant(&cand) {
            return Ok(ctx.eval(&rest[2 * i + 1]));
        }
    }
    if rest.len() % 2 == 1 {
        return Ok(ctx.eval(&rest[rest.len() - 1]));
    }
    Err(XlError::NA)
}

fn f_choose(ctx: &mut Ctx, a: &[Expr]) -> R {
    let iv = ctx.eval(&a[0]);
    let iv = ctx.deref(iv);
    if let V::Arr(arr) = &iv {
        let mut data = Vec::new();
        for x in arr.data.iter() {
            let i = to_num(x).map(|n| n.trunc() as i64);
            data.push(match i {
                Ok(i) if i >= 1 && (i as usize) < a.len() => {
                    let v = ctx.eval(&a[i as usize]);
                    ctx.scalar(v)
                }
                Ok(_) => V::Err(XlError::Value),
                Err(e) => V::Err(e),
            });
        }
        return Ok(V::Arr(Rc::new(Arr::new(arr.rows, arr.cols, data))));
    }
    let i = to_num(&iv)?.trunc() as i64;
    if i < 1 || i as usize >= a.len() {
        return Err(XlError::Value);
    }
    Ok(missing_zero(&a[i as usize], ctx.eval(&a[i as usize])))
}

// ------------------------------------------------------------------ information

fn f_isblank(ctx: &mut Ctx, a: &[Expr]) -> R {
    let v = ctx.eval(&a[0]);
    let v = ctx.deref(v);
    Ok(match v {
        V::Arr(arr) => V::Arr(Rc::new(Arr::new(arr.rows, arr.cols, arr.data.iter().map(|x| V::Bool(matches!(x, V::Blank))).collect()))),
        other => V::Bool(matches!(other, V::Blank)),
    })
}

fn f_isref(ctx: &mut Ctx, a: &[Expr]) -> R {
    Ok(V::Bool(matches!(ctx.eval(&a[0]), V::Ref(_) | V::Refs(_))))
}

fn f_isformula(ctx: &mut Ctx, a: &[Expr]) -> R {
    match ctx.eval(&a[0]) {
        V::Ref(r) => Ok(V::Bool(ctx.formulas.contains_key(&(r.sheet, r.r0, r.c0)))),
        V::Err(e) => Err(e),
        _ => Err(XlError::Value),
    }
}

fn f_n(_: &mut Ctx, a: &[V]) -> R {
    Ok(match &a[0] {
        V::Num(n) => V::Num(*n),
        V::Bool(b) => V::Num(if *b { 1.0 } else { 0.0 }),
        V::Err(e) => V::Err(*e),
        _ => V::Num(0.0),
    })
}

fn f_type(ctx: &mut Ctx, a: &[Expr]) -> R {
    let v = ctx.eval(&a[0]);
    let v = match v {
        V::Ref(r) if r.is_cell() => ctx.deref(V::Ref(r)),
        V::Ref(_) | V::Refs(_) => return Ok(V::Num(64.0)),
        other => other,
    };
    Ok(V::Num(match v {
        V::Num(_) | V::Blank => 1.0,
        V::Str(_) => 2.0,
        V::Bool(_) => 4.0,
        V::Err(_) => 16.0,
        _ => 64.0,
    }))
}

/// Text conversion helper reused by text functions.
pub fn text(v: &V) -> Result<String, XlError> {
    to_text(v)
}
