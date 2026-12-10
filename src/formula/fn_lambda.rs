//! The functions that take a LAMBDA: MAP, REDUCE, SCAN, BYROW, BYCOL and
//! MAKEARRAY. (LAMBDA itself and ISOMITTED are in `functions.rs`.)
//!
//! A range argument is handed to the LAMBDA as references (a cell for MAP,
//! REDUCE and SCAN, a row or column for BYROW and BYCOL), so functions that
//! need a range, such as COUNTIF, work on it; an array argument is handed
//! over as values.

use super::eval::{Area, Arr, Ctx, Lambda, R, V};
use super::functions::{eval_arr, num_arg, Def, Imp};
use super::parse::{Expr, XlError};
use std::rc::Rc;

#[rustfmt::skip] // one function per entry, kept compact
pub fn lookup(name: &str) -> Option<Def> {
    use Imp::C;
    let d = |min: usize, max: usize, imp: Imp| Some(Def { min, max, imp });
    match name {
        "MAP" => d(2, 255, C(f_map)),
        "REDUCE" => d(3, 3, C(f_reduce)),
        "SCAN" => d(3, 3, C(f_scan)),
        "BYROW" => d(2, 2, C(f_byrow)),
        "BYCOL" => d(2, 2, C(f_bycol)),
        "MAKEARRAY" => d(3, 3, C(f_makearray)),
        _ => None,
    }
}

/// Largest array MAKEARRAY builds (the same bound as a materialised range).
const MAX_CELLS: usize = 5_000_000;

/// The LAMBDA argument of a helper, which must take `params` parameters
/// (#VALUE! otherwise). Anything that is not a LAMBDA gives `not_lambda`.
fn lambda_arg(ctx: &mut Ctx, e: &Expr, params: usize, not_lambda: XlError) -> Result<Rc<Lambda>, XlError> {
    match ctx.eval(e) {
        V::Lambda(l) if l.params.len() == params => Ok(l),
        V::Lambda(_) => Err(XlError::Value),
        V::Err(x) => Err(x),
        _ => Err(not_lambda),
    }
}

/// An array argument: a range (clipped to the sheet's data, as other
/// functions read ranges) or an array of values.
enum Src {
    Ref(Area),
    Arr(Rc<Arr>),
}

fn source(ctx: &mut Ctx, e: &Expr) -> Result<Src, XlError> {
    match eval_arr(ctx, e) {
        V::Ref(a) => {
            let a = ctx.clip(a);
            if a.rows().saturating_mul(a.cols()) > MAX_CELLS {
                return Err(XlError::Num);
            }
            Ok(Src::Ref(a))
        }
        V::Arr(a) => Ok(Src::Arr(a)),
        V::Refs(_) | V::Lambda(_) => Err(XlError::Value),
        other => Ok(Src::Arr(Rc::new(Arr::new(1, 1, vec![other])))),
    }
}

impl Src {
    fn dims(&self) -> (usize, usize) {
        match self {
            Src::Ref(a) => (a.rows(), a.cols()),
            Src::Arr(a) => (a.rows, a.cols),
        }
    }

    /// Element (r, c); a single row or column is repeated, as when arrays of
    /// different sizes meet in an operator, and beyond the array is #N/A.
    fn get(&self, r: usize, c: usize) -> V {
        match self {
            Src::Arr(a) => a.get(r, c).clone(),
            Src::Ref(a) => {
                let rr = if a.rows() == 1 { 0 } else { r };
                let cc = if a.cols() == 1 { 0 } else { c };
                if rr >= a.rows() || cc >= a.cols() {
                    return V::Err(XlError::NA);
                }
                let (row, col) = (a.r0 + rr as u32, a.c0 + cc as u32);
                V::Ref(Area { sheet: a.sheet, r0: row, c0: col, r1: row, c1: col })
            }
        }
    }

    fn row(&self, r: usize) -> V {
        match self {
            Src::Ref(a) => V::Ref(Area { r0: a.r0 + r as u32, r1: a.r0 + r as u32, ..*a }),
            Src::Arr(a) => V::Arr(Rc::new(Arr::new(1, a.cols, a.data[r * a.cols..(r + 1) * a.cols].to_vec()))),
        }
    }

    fn col(&self, c: usize) -> V {
        match self {
            Src::Ref(a) => V::Ref(Area { c0: a.c0 + c as u32, c1: a.c0 + c as u32, ..*a }),
            Src::Arr(a) => V::Arr(Rc::new(Arr::new(a.rows, 1, (0..a.rows).map(|r| a.data[r * a.cols + c].clone()).collect()))),
        }
    }
}

/// One element of a result array: a LAMBDA must give a single value. An
/// array or range of several cells gives #CALC! (Excel has no arrays of
/// arrays), and so does a LAMBDA that is returned without being called.
fn one_value(ctx: &mut Ctx, v: R) -> V {
    let v = match v {
        Ok(v) => v,
        Err(e) => return V::Err(e),
    };
    let arr = match v {
        V::Ref(a) if a.is_cell() => return ctx.deref(V::Ref(a)),
        V::Ref(a) => ctx.area_arr(a),
        V::Arr(a) => a,
        V::Refs(_) | V::Lambda(_) => return V::Err(XlError::Calc),
        other => return other,
    };
    match arr.data.as_slice() {
        [x] if arr.rows == 1 && arr.cols == 1 => match x {
            V::Lambda(_) => V::Err(XlError::Calc),
            other => other.clone(),
        },
        _ => V::Err(XlError::Calc),
    }
}

fn array(rows: usize, cols: usize, data: Vec<V>) -> R {
    Ok(V::Arr(Rc::new(Arr::new(rows, cols, data))))
}

/// MAP(array1, [array2, ...], lambda): the LAMBDA applied to each element
/// (one parameter per array). Arrays of different sizes give a result as
/// large as the largest, with #N/A where an array has no element.
fn f_map(ctx: &mut Ctx, a: &[Expr]) -> R {
    let n = a.len() - 1;
    let lam = lambda_arg(ctx, &a[n], n, XlError::Value)?;
    let mut srcs = Vec::with_capacity(n);
    for e in &a[..n] {
        srcs.push(source(ctx, e)?);
    }
    let rows = srcs.iter().map(|s| s.dims().0).max().unwrap_or(1);
    let cols = srcs.iter().map(|s| s.dims().1).max().unwrap_or(1);
    let mut data = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            let args = srcs.iter().map(|s| (s.get(r, c), false)).collect();
            let v = ctx.invoke(&lam, args);
            data.push(one_value(ctx, v));
        }
    }
    array(rows, cols, data)
}

/// The accumulator's start: an empty `initial_value` is a blank (0 in
/// arithmetic, "" in text).
fn initial(ctx: &mut Ctx, e: &Expr) -> V {
    match e {
        Expr::Missing => V::Blank,
        _ => ctx.eval(e),
    }
}

/// REDUCE([initial_value], array, lambda(accumulator, value)): the final
/// accumulator, which may be an array.
fn f_reduce(ctx: &mut Ctx, a: &[Expr]) -> R {
    let lam = lambda_arg(ctx, &a[2], 2, XlError::Value)?;
    let mut acc = initial(ctx, &a[0]);
    let src = source(ctx, &a[1])?;
    let (rows, cols) = src.dims();
    for r in 0..rows {
        for c in 0..cols {
            acc = ctx.invoke(&lam, vec![(acc, false), (src.get(r, c), false)]).unwrap_or_else(V::Err);
        }
    }
    Ok(acc)
}

/// SCAN([initial_value], array, lambda(accumulator, value)): every
/// intermediate accumulator, in an array the shape of `array`.
fn f_scan(ctx: &mut Ctx, a: &[Expr]) -> R {
    let lam = lambda_arg(ctx, &a[2], 2, XlError::Value)?;
    let mut acc = initial(ctx, &a[0]);
    let src = source(ctx, &a[1])?;
    let (rows, cols) = src.dims();
    let mut data = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            acc = ctx.invoke(&lam, vec![(acc, false), (src.get(r, c), false)]).unwrap_or_else(V::Err);
            let v = one_value(ctx, Ok(acc.clone()));
            data.push(v);
        }
    }
    array(rows, cols, data)
}

/// BYROW(array, lambda(row)): one value per row, in a column. Anything but
/// a LAMBDA in the second argument is #CALC!, as Microsoft documents.
fn f_byrow(ctx: &mut Ctx, a: &[Expr]) -> R {
    let lam = lambda_arg(ctx, &a[1], 1, XlError::Calc)?;
    let src = source(ctx, &a[0])?;
    let rows = src.dims().0;
    let mut data = Vec::with_capacity(rows);
    for r in 0..rows {
        let v = ctx.invoke(&lam, vec![(src.row(r), false)]);
        data.push(one_value(ctx, v));
    }
    array(rows, 1, data)
}

/// BYCOL(array, lambda(column)): one value per column, in a row.
fn f_bycol(ctx: &mut Ctx, a: &[Expr]) -> R {
    let lam = lambda_arg(ctx, &a[1], 1, XlError::Calc)?;
    let src = source(ctx, &a[0])?;
    let cols = src.dims().1;
    let mut data = Vec::with_capacity(cols);
    for c in 0..cols {
        let v = ctx.invoke(&lam, vec![(src.col(c), false)]);
        data.push(one_value(ctx, v));
    }
    array(1, cols, data)
}

/// MAKEARRAY(rows, cols, lambda(row, col)): row and col count from 1. A
/// size below 1 or that is not a number is #VALUE!.
fn f_makearray(ctx: &mut Ctx, a: &[Expr]) -> R {
    let rows = num_arg(ctx, &a[0])?.trunc();
    let cols = num_arg(ctx, &a[1])?.trunc();
    if rows < 1.0 || cols < 1.0 {
        return Err(XlError::Value);
    }
    if rows * cols > MAX_CELLS as f64 {
        return Err(XlError::Num);
    }
    let lam = lambda_arg(ctx, &a[2], 2, XlError::Value)?;
    let (rows, cols) = (rows as usize, cols as usize);
    let mut data = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            let v = ctx.invoke(&lam, vec![(V::Num((r + 1) as f64), false), (V::Num((c + 1) as f64), false)]);
            data.push(one_value(ctx, v));
        }
    }
    array(rows, cols, data)
}

#[cfg(test)]
mod tests {
    use crate::formula::{eval_formula, v_to_string, CalcOptions};
    use crate::sheet::{Value, Workbook};

    /// A1:C2 holds 1..6, as the sample data of Microsoft's examples.
    fn book() -> Workbook {
        let mut wb = Workbook::new();
        wb.add_sheet("S");
        for i in 0..6u32 {
            wb.sheets[0].set_value(i / 3, i % 3, Value::Number((i + 1) as f64));
        }
        wb.sheets[0].set_value(2, 0, Value::Text("x".into()));
        wb
    }

    fn ev(f: &str) -> String {
        v_to_string(&eval_formula(&book(), 0, f, &CalcOptions::default()).unwrap())
    }

    #[test]
    fn lambda_values_and_calls() {
        assert_eq!(ev("LAMBDA(x,x*2)(5)"), "10");
        assert_eq!(ev("LAMBDA(a,b,a^b)(2,10)"), "1024");
        assert_eq!(ev("LAMBDA(42)()"), "42");
        assert_eq!(ev("LET(f,LAMBDA(x,x+1),f(3))"), "4");
        assert_eq!(ev("LET(F,LAMBDA(x,x+1),f(3)+F(4))"), "9");
        // A LAMBDA sees the LET names before it (its own scope, not the caller's).
        assert_eq!(ev("LET(a,10,f,LAMBDA(x,x+a),f(1))"), "11");
        assert_eq!(ev("LET(f,LAMBDA(y,y+z),z,5,f(1))"), "#NAME?");
        assert_eq!(ev("LET(x,1,LAMBDA(x,x*10)(2)+x)"), "21");
        // A LAMBDA that returns a LAMBDA; LAMBDAs as arguments.
        assert_eq!(ev("LAMBDA(x,LAMBDA(y,x+y))(1)(2)"), "3");
        assert_eq!(ev("LET(twice,LAMBDA(f,x,f(f(x))),twice(LAMBDA(n,n*3),2))"), "18");
        // References stay references: ROWS and SUM see the range.
        assert_eq!(ev("LAMBDA(r,ROWS(r)*SUM(r))(A1:C2)"), "42");
        // Arrays in and out.
        assert_eq!(ev("LAMBDA(a,a*2)({1,2;3,4})"), "{2,4;6,8}");
        // Recursion inside LET, by passing the LAMBDA to itself.
        assert_eq!(ev("LET(f,LAMBDA(g,n,IF(n<=1,1,n*g(g,n-1))),f(f,10))"), "3628800");
    }

    #[test]
    fn lambda_errors() {
        // Not called: #CALC!.
        assert_eq!(ev("LAMBDA(x,x)"), "#CALC!");
        assert_eq!(ev("LET(f,LAMBDA(x,x),f)"), "#CALC!");
        // Wrong number of arguments: #VALUE!.
        assert_eq!(ev("LAMBDA(x,y,x+y)(1)"), "#VALUE!");
        assert_eq!(ev("LAMBDA(x,x)(1,2)"), "#VALUE!");
        assert_eq!(ev("LAMBDA()"), "#VALUE!");
        // Parameters Excel refuses (from a file): #VALUE!.
        assert_eq!(ev("LAMBDA(A1,A1)(1)"), "#VALUE!");
        assert_eq!(ev("LAMBDA(x,x,x)(1,2)"), "#VALUE!");
        assert_eq!(ev("LAMBDA(a.b,1)(1)"), "#VALUE!");
        let many: Vec<String> = (0..254).map(|i| format!("p_{i}")).collect();
        assert_eq!(ev(&format!("LAMBDA({},1)", many.join(","))), "#VALUE!");
        // Calling something that is not a LAMBDA; a LAMBDA used as a number.
        assert_eq!(ev("LET(x,5,x(1))"), "#VALUE!");
        assert_eq!(ev("LET(f,LAMBDA(x,x),f+1)"), "#VALUE!");
        assert_eq!(ev("SUM(LAMBDA(x,x))"), "#VALUE!");
        // An unknown name is still #NAME?; an error argument passes through.
        assert_eq!(ev("nosuchfunction(1)"), "#NAME?");
        assert_eq!(ev("LAMBDA(x,x+1)(1/0)"), "#DIV/0!");
        // Recursion without end: #NUM!, not a stack overflow.
        assert_eq!(ev("LET(f,LAMBDA(g,n,g(g,n+1)),f(f,1))"), "#NUM!");
    }

    #[test]
    fn isomitted() {
        let f = "LAMBDA(x,y,IF(ISOMITTED(y),\"Missing second argument\",x+y))";
        assert_eq!(ev(&format!("{f}(1,)")), "Missing second argument");
        assert_eq!(ev(&format!("{f}(1,2)")), "3");
        // An omitted argument is blank in a calculation.
        assert_eq!(ev("LAMBDA(x,y,x+y)(1,)"), "1");
        assert_eq!(ev("LAMBDA(x,y,y&\"\")(1,)"), "");
        // Passed on, it stays omitted.
        assert_eq!(ev("LET(g,LAMBDA(a,ISOMITTED(a)),LAMBDA(x,y,g(y))(1,))"), "TRUE");
        assert_eq!(ev("ISOMITTED(1)"), "FALSE");
        assert_eq!(ev("LET(x,1,ISOMITTED(x))"), "FALSE");
        assert_eq!(ev("LAMBDA(x,ISOMITTED(x))(0)"), "FALSE");
    }

    #[test]
    fn map() {
        // Microsoft's example 1: square the values above 4.
        assert_eq!(ev("MAP(A1:C2,LAMBDA(a,IF(a>4,a*a,a)))"), "{1,2,3;4,25,36}");
        assert_eq!(ev("MAP({1,2;3,4},LAMBDA(a,a*10))"), "{10,20;30,40}");
        assert_eq!(ev("MAP({TRUE,FALSE,TRUE},{TRUE,TRUE,FALSE},LAMBDA(a,b,AND(a,b)))"), "{TRUE,FALSE,FALSE}");
        assert_eq!(ev("MAP({1,2,3},{10;20},LAMBDA(a,b,a+b))"), "{11,12,13;21,22,23}");
        assert_eq!(ev("MAP({1,2,3},{1,2},LAMBDA(a,b,a+b))"), "{2,4,#N/A}");
        assert_eq!(ev("MAP(5,LAMBDA(a,a+1))"), "{6}");
        // Cells are passed as references.
        assert_eq!(ev("MAP(A1:A2,LAMBDA(c,ROW(c)))"), "{1;2}");
        // Wrong LAMBDA: #VALUE!; a LAMBDA giving an array: #CALC! in that place.
        assert_eq!(ev("MAP({1,2},LAMBDA(a,b,a+b))"), "#VALUE!");
        assert_eq!(ev("MAP({1,2},5)"), "#VALUE!");
        assert_eq!(ev("MAP({1,2},LAMBDA(a,{1,2}*a))"), "{#CALC!,#CALC!}");
        assert_eq!(ev("MAP({1,2},LAMBDA(a,LAMBDA(b,b)))"), "{#CALC!,#CALC!}");
        assert_eq!(ev("MAP({1,0},LAMBDA(a,1/a))"), "{1,#DIV/0!}");
    }

    #[test]
    fn reduce_and_scan() {
        // Microsoft's examples: sum of squares (empty initial value), a
        // product of the values above 50, a count of even values.
        assert_eq!(ev("REDUCE(,{1,2,3;4,5,6},LAMBDA(a,b,a+b^2))"), "91");
        assert_eq!(ev("REDUCE(1,{10,60,70,20},LAMBDA(a,b,IF(b>50,a*b,a)))"), "4200");
        assert_eq!(ev("REDUCE(0,{1,2,3,4,5,6},LAMBDA(a,n,IF(ISEVEN(n),1+a,a)))"), "3");
        assert_eq!(ev("REDUCE(,{\"a\",\"b\"},LAMBDA(a,b,a&b))"), "ab");
        // The accumulator may be an array.
        assert_eq!(ev("REDUCE(0,{1,2},LAMBDA(a,b,VSTACK(a,b)))"), "{0;1;2}");
        assert_eq!(ev("REDUCE(0,{1,2},LAMBDA(a,a))"), "#VALUE!");
        assert_eq!(ev("REDUCE(0,{1,2},1)"), "#VALUE!");
        assert_eq!(ev("REDUCE(0,{1,2})"), "#VALUE!");
        // Microsoft's SCAN examples: factorials and joined text.
        assert_eq!(ev("SCAN(1,A1:C2,LAMBDA(a,b,a*b))"), "{1,2,6;24,120,720}");
        assert_eq!(ev("SCAN(\"\",{\"a\",\"b\",\"c\";\"d\",\"e\",\"f\"},LAMBDA(a,b,a&b))"), "{\"a\",\"ab\",\"abc\";\"abcd\",\"abcde\",\"abcdef\"}");
        assert_eq!(ev("SCAN(,{1,2,3},LAMBDA(a,b,a+b))"), "{1,3,6}");
        assert_eq!(ev("SCAN(0,{1,2},LAMBDA(a,b,{1,2}))"), "{#CALC!,#CALC!}");
        assert_eq!(ev("SCAN(0,{1,2},LAMBDA(a,b,c,a))"), "#VALUE!");
    }

    #[test]
    fn byrow_bycol() {
        // Microsoft's examples: MAX and SUMSQ of each row and column.
        assert_eq!(ev("BYROW(A1:C2,LAMBDA(array,MAX(array)))"), "{3;6}");
        assert_eq!(ev("BYROW(A1:C2,LAMBDA(array,SUMSQ(array)))"), "{14;77}");
        assert_eq!(ev("BYCOL(A1:C2,LAMBDA(array,MAX(array)))"), "{4,5,6}");
        assert_eq!(ev("BYCOL(A1:C2,LAMBDA(array,SUMSQ(array)))"), "{17,29,45}");
        assert_eq!(ev("BYROW({1,2;3,4},LAMBDA(r,SUM(r)))"), "{3;7}");
        assert_eq!(ev("BYCOL({1,2;3,4},LAMBDA(c,COUNT(c)))"), "{2,2}");
        // A row of a range is a reference: COUNTIF takes it.
        assert_eq!(ev("BYROW(A1:C3,LAMBDA(r,COUNTIF(r,\">2\")))"), "{1;3;0}");
        // No LAMBDA: #CALC!; more than one value from the LAMBDA: #CALC!;
        // wrong number of parameters: #VALUE!.
        assert_eq!(ev("BYROW({1,2;3,4},5)"), "#CALC!");
        assert_eq!(ev("BYCOL({1,2;3,4},5)"), "#CALC!");
        assert_eq!(ev("BYROW({1,2;3,4},LAMBDA(r,r*2))"), "{#CALC!;#CALC!}");
        assert_eq!(ev("BYROW({1,2;3,4},LAMBDA(a,b,1))"), "#VALUE!");
    }

    #[test]
    fn makearray() {
        // Microsoft's example 1: a multiplication table.
        assert_eq!(ev("MAKEARRAY(3,3,LAMBDA(r,c,r*c))"), "{1,2,3;2,4,6;3,6,9}");
        assert_eq!(ev("MAKEARRAY(2,1,LAMBDA(r,c,CHAR(64+r)))"), "{\"A\";\"B\"}");
        assert_eq!(ev("MAKEARRAY(2.9,1.5,LAMBDA(r,c,r))"), "{1;2}");
        // Sizes below 1 or not numbers: #VALUE!.
        assert_eq!(ev("MAKEARRAY(0,3,LAMBDA(r,c,1))"), "#VALUE!");
        assert_eq!(ev("MAKEARRAY(2,-1,LAMBDA(r,c,1))"), "#VALUE!");
        assert_eq!(ev("MAKEARRAY(\"x\",2,LAMBDA(r,c,1))"), "#VALUE!");
        assert_eq!(ev("MAKEARRAY(2,2,LAMBDA(r,1))"), "#VALUE!");
        assert_eq!(ev("MAKEARRAY(2,2,1)"), "#VALUE!");
        assert_eq!(ev("MAKEARRAY(5000,5000,LAMBDA(r,c,1))"), "#NUM!");
    }
}
