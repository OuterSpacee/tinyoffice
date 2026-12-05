//! LAMBDA in workbooks: defined names, recursion and its limit, and the
//! form in which xlsx files store LAMBDA formulas.

use tinyoffice::formula::{eval_formula, set_stack_budget, v_to_string, CalcOptions, XlError, MAX_LAMBDA_DEPTH};
use tinyoffice::opc::Package;
use tinyoffice::sheet::{xlsx, DefinedName, Value, Workbook};

fn name(n: &str, f: &str) -> DefinedName {
    DefinedName { name: n.into(), sheet: None, formula: f.into(), hidden: false }
}

fn part(bytes: &[u8], p: &str) -> String {
    String::from_utf8_lossy(&Package::open(bytes).unwrap().read(p).unwrap()).into_owned()
}

/// Every formula and value of a workbook, cell by cell, then every name.
fn contents(wb: &Workbook) -> Vec<String> {
    let mut out = Vec::new();
    for s in &wb.sheets {
        for (r, c, cell) in s.cells() {
            out.push(format!("{}!{r},{c}: {:?} = {:?}", s.name, cell.formula, cell.value));
        }
    }
    for n in &wb.names {
        out.push(format!("name {} = {}", n.name, n.formula));
    }
    out
}

fn book() -> Workbook {
    let mut wb = Workbook::new();
    wb.add_sheet("S");
    let s = &mut wb.sheets[0];
    for (r, v) in [5.0, 6.0, 7.0].iter().enumerate() {
        s.set_value(r as u32, 0, Value::Number(*v));
    }
    wb.names.push(name("Factorial", "LAMBDA(n,IF(n<=1,1,n*Factorial(n-1)))"));
    wb.names.push(name("Fib", "LAMBDA(n,IF(n<2,n,Fib(n-1)+Fib(n-2)))"));
    wb.names.push(name("AddTax", "LAMBDA(price,rate,price*(1+rate))"));
    wb.names.push(name("Down", "LAMBDA(n,IF(n=0,0,1+Down(n-1)))"));
    let s = &mut wb.sheets[0];
    s.set_formula(0, 1, "Factorial(A1)"); // B1
    s.set_formula(1, 1, "fib(15)"); // B2: names are not case-sensitive
    s.set_formula(2, 1, "AddTax(100,0.2)"); // B3
    s.set_formula(3, 1, "LAMBDA(x,x*2)(A2)"); // B4
    s.set_formula(4, 1, "LET(f,LAMBDA(x,x+1),f(A3))"); // B5
    s.set_formula(5, 1, "LAMBDA(x,x)"); // B6: #CALC!
    s.set_formula(6, 1, "SUM(MAP(A1:A3,LAMBDA(v,Factorial(v))))"); // B7
    s.set_formula(7, 1, "AddTax(1)"); // B8: wrong argument count
    s.set_formula(0, 2, "MAP(A1:A3,LAMBDA(v,v*10))"); // C1 spills C1:C3
    s.set_formula(0, 3, "SCAN(0,A1:A3,LAMBDA(a,b,a+b))"); // D1 spills D1:D3
    s.set_formula(0, 4, "BYCOL(A1:A3,LAMBDA(c,SUM(c)))"); // E1
    s.set_formula(0, 5, "MAKEARRAY(2,2,LAMBDA(r,c,r*10+c))"); // F1 spills F1:G2
    s.set_formula(4, 2, "BYROW(C1:D3,LAMBDA(r,MAX(r)))"); // C5 spills C5:C7, reads spills
    s.set_formula(8, 1, "REDUCE(,A1:A3,LAMBDA(a,b,a+b^2))"); // B9
    s.set_formula(9, 1, "LAMBDA(x,y,IF(ISOMITTED(y),\"none\",x+y))(1,)"); // B10
    wb
}

fn num(wb: &Workbook, r: u32, c: u32) -> f64 {
    match wb.sheets[0].value(r, c) {
        Value::Number(n) => *n,
        other => panic!("{other:?} at row {r} col {c}"),
    }
}

#[test]
fn lambdas_in_cells_and_defined_names() {
    let mut wb = book();
    let rep = wb.recalc(&CalcOptions::default());
    assert!(rep.unknown_functions.is_empty(), "{:?}", rep.unknown_functions);
    assert_eq!(num(&wb, 0, 1), 120.0);
    assert_eq!(num(&wb, 1, 1), 610.0);
    assert!((num(&wb, 2, 1) - 120.0).abs() < 1e-9);
    assert_eq!(num(&wb, 3, 1), 12.0);
    assert_eq!(num(&wb, 4, 1), 8.0);
    assert_eq!(wb.sheets[0].value(5, 1), &Value::Error(XlError::Calc));
    assert_eq!(num(&wb, 6, 1), 120.0 + 720.0 + 5040.0);
    assert_eq!(wb.sheets[0].value(7, 1), &Value::Error(XlError::Value));
    assert_eq!((num(&wb, 0, 2), num(&wb, 1, 2), num(&wb, 2, 2)), (50.0, 60.0, 70.0));
    assert_eq!((num(&wb, 0, 3), num(&wb, 1, 3), num(&wb, 2, 3)), (5.0, 11.0, 18.0));
    assert_eq!(num(&wb, 0, 4), 18.0);
    assert_eq!((num(&wb, 0, 5), num(&wb, 0, 6), num(&wb, 1, 5), num(&wb, 1, 6)), (11.0, 12.0, 21.0, 22.0));
    assert_eq!((num(&wb, 4, 2), num(&wb, 5, 2), num(&wb, 6, 2)), (50.0, 60.0, 70.0));
    assert_eq!(num(&wb, 8, 1), 25.0 + 36.0 + 49.0);
    assert_eq!(wb.sheets[0].value(9, 1), &Value::Text("none".into()));
    assert!(rep.errors.iter().any(|(c, e)| c == "S!B6" && e == "#CALC!"), "{:?}", rep.errors);
    // Evaluated against the workbook, a name holding a LAMBDA is a function.
    let v = eval_formula(&wb, 0, "Factorial(6)+Down(10)", &CalcOptions::default()).unwrap();
    assert_eq!(v_to_string(&v), "730");
    // The input changes: the LAMBDA results follow.
    wb.sheets[0].set_value(0, 0, Value::Number(3.0));
    wb.recalc(&CalcOptions::default());
    assert_eq!(num(&wb, 0, 1), 6.0);
    assert_eq!(num(&wb, 0, 2), 30.0);
}

#[test]
fn lambda_formulas_round_trip_through_xlsx() {
    let mut wb = book();
    wb.recalc(&CalcOptions::default());
    let bytes = xlsx::write(&wb).unwrap();
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    let book_xml = part(&bytes, "xl/workbook.xml");
    // Cells as Excel stores them: _xlfn. on the functions, _xlpm. on the
    // parameters; spilling results as dynamic arrays; names without prefix.
    for want in [
        "<f>Factorial(A1)</f><v>120</v>",
        "<f>fib(15)</f>",
        "<f>_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2)(A2)</f><v>12</v>",
        "<f>_xlfn.LET(_xlpm.f,_xlfn.LAMBDA(_xlpm.x,_xlpm.x+1),_xlpm.f(A3))</f>",
        r#"<c r="C1" cm="1"><f t="array" ref="C1:C3">_xlfn.MAP(A1:A3,_xlfn.LAMBDA(_xlpm.v,_xlpm.v*10))</f><v>50</v></c>"#,
        r#"<f t="array" ref="D1:D3">_xlfn.SCAN(0,A1:A3,_xlfn.LAMBDA(_xlpm.a,_xlpm.b,_xlpm.a+_xlpm.b))</f>"#,
        r#"<f t="array" ref="F1:G2">_xlfn.MAKEARRAY(2,2,_xlfn.LAMBDA(_xlpm.r,_xlpm.c,_xlpm.r*10+_xlpm.c))</f>"#,
        r#"<f t="array" ref="C5:C7">_xlfn.BYROW(C1:D3,_xlfn.LAMBDA(_xlpm.r,MAX(_xlpm.r)))</f>"#,
        "<f>_xlfn.REDUCE(,A1:A3,_xlfn.LAMBDA(_xlpm.a,_xlpm.b,_xlpm.a+_xlpm.b^2))</f>",
        "_xlfn.LAMBDA(_xlpm.x,_xlpm.y,IF(_xlfn.ISOMITTED(_xlpm.y),\"none\",_xlpm.x+_xlpm.y))(1,)",
        // A cached #CALC! is stored as #VALUE!: Excel without dynamic arrays refuses #CALC!.
        r#"<c r="B6" t="e"><f>_xlfn.LAMBDA(_xlpm.x,_xlpm.x)</f><v>#VALUE!</v></c>"#,
    ] {
        assert!(sheet.contains(want), "missing {want}\n{sheet}");
    }
    assert!(!sheet.contains("#CALC!"), "{sheet}");
    for want in [
        r#"<definedName name="Factorial">_xlfn.LAMBDA(_xlpm.n,IF(_xlpm.n&lt;=1,1,_xlpm.n*Factorial(_xlpm.n-1)))</definedName>"#,
        r#"<definedName name="Fib">_xlfn.LAMBDA(_xlpm.n,IF(_xlpm.n&lt;2,_xlpm.n,Fib(_xlpm.n-1)+Fib(_xlpm.n-2)))</definedName>"#,
    ] {
        assert!(book_xml.contains(want), "missing {want}\n{book_xml}");
    }
    // Read back: the same formulas, names and values (the stored #CALC!
    // reads as #VALUE!).
    let mut back = xlsx::read(&bytes).unwrap();
    let stored: Vec<String> = contents(&wb).iter().map(|s| s.replace("Error(Calc)", "Error(Value)")).collect();
    assert_eq!(contents(&back), stored);
    // Recalculated after reading: still the same.
    back.recalc(&CalcOptions::default());
    assert_eq!(contents(&back), contents(&wb));
    // Saved again unchanged: the same bytes.
    let mut again = xlsx::read(&xlsx::write(&back).unwrap()).unwrap();
    again.recalc(&CalcOptions::default());
    assert_eq!(xlsx::write(&again).unwrap(), xlsx::write(&back).unwrap());
}

#[test]
fn reads_lambda_formulas_in_excel_form() {
    // A workbook as Excel 365 saves one: prefixed functions and parameters,
    // a LAMBDA in a defined name, a dynamic array with its cached spill, and
    // a cached #CALC!.
    let mut wb = Workbook::new();
    wb.add_sheet("Sheet1");
    wb.sheets[0].set_value(0, 0, Value::Number(1.0));
    let mut pkg = Package::open(&xlsx::write(&wb).unwrap()).unwrap();
    let book_xml = part(&pkg.save(), "xl/workbook.xml").replace(
        "</sheets>",
        "</sheets><definedNames><definedName name=\"Hypot\">_xlfn.LAMBDA(_xlpm.a,_xlpm.b,SQRT(_xlpm.a^2+_xlpm.b^2))</definedName></definedNames>",
    );
    pkg.write("xl/workbook.xml", book_xml.into_bytes());
    let sheet = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        r#"<row r="1"><c r="A1"><v>3</v></c><c r="B1"><f>Hypot(A1,4)</f><v>5</v></c>"#,
        r#"<c r="C1" cm="1"><f t="array" ref="C1:C2">_xlfn.MAP(_xlfn.SEQUENCE(2),_xlfn.LAMBDA(_xlpm.i,_xlpm.i*A1))</f><v>3</v></c>"#,
        r#"<c r="D1"><f>_xlfn.LET(_xlpm.sq,_xlfn.LAMBDA(_xlpm.x,_xlpm.x*_xlpm.x),_xlpm.sq(A1)+_xlpm.sq(4))</f><v>25</v></c>"#,
        r#"<c r="E1" t="e"><f>_xlfn.LAMBDA(_xlpm.x,_xlpm.x+1)</f><v>#CALC!</v></c></row>"#,
        r#"<row r="2"><c r="C2"><v>6</v></c></row>"#,
        r#"</sheetData></worksheet>"#
    );
    pkg.write("xl/worksheets/sheet1.xml", sheet.as_bytes().to_vec());
    let bytes = pkg.save();
    let mut wb = xlsx::read(&bytes).unwrap();
    let s = &wb.sheets[0];
    assert_eq!(s.get(0, 1).unwrap().formula.as_deref(), Some("Hypot(A1,4)"));
    assert_eq!(s.get(0, 2).unwrap().formula.as_deref(), Some("MAP(SEQUENCE(2),LAMBDA(i,i*A1))"));
    assert!(s.get(0, 2).unwrap().dynamic);
    assert_eq!(s.get(0, 3).unwrap().formula.as_deref(), Some("LET(sq,LAMBDA(x,x*x),sq(A1)+sq(4))"));
    assert_eq!(s.value(0, 4), &Value::Error(XlError::Calc));
    assert_eq!(wb.names[0].formula, "LAMBDA(a,b,SQRT(a^2+b^2))");
    // Recalculated: Excel's cached values again.
    wb.sheets[0].set_value(0, 0, Value::Number(3.0));
    let rep = wb.recalc(&CalcOptions::default());
    assert!(rep.unknown_functions.is_empty(), "{:?}", rep.unknown_functions);
    assert_eq!(num(&wb, 0, 1), 5.0);
    assert_eq!((num(&wb, 0, 2), num(&wb, 1, 2)), (3.0, 6.0));
    assert_eq!(num(&wb, 0, 3), 25.0);
    assert_eq!(wb.sheets[0].value(0, 4), &Value::Error(XlError::Calc));
    // Written back in the same form.
    let out = xlsx::write(&wb).unwrap();
    let sheet = part(&out, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<f>_xlfn.LET(_xlpm.sq,_xlfn.LAMBDA(_xlpm.x,_xlpm.x*_xlpm.x),_xlpm.sq(A1)+_xlpm.sq(4))</f>"), "{sheet}");
    assert!(sheet.contains(r#"<f t="array" ref="C1:C2">_xlfn.MAP(_xlfn.SEQUENCE(2),_xlfn.LAMBDA(_xlpm.i,_xlpm.i*A1))</f>"#), "{sheet}");
}

#[test]
fn spec_names_with_bad_lambda_parameters_are_refused() {
    let mut wb = Workbook::new();
    wb.add_sheet("S");
    let j = tinyoffice::json::Json::parse(r#"{"names":{"Bad":"LAMBDA(A1,A1*2)"}}"#).unwrap();
    let e = tinyoffice::sheet::spec::apply(&mut wb, &j).unwrap_err();
    assert!(e.0.contains("not a valid LAMBDA parameter"), "{}", e.0);
    let j = tinyoffice::json::Json::parse(r#"{"names":{"Twice":"LAMBDA(x,x*2)"},"S!A1":"=Twice(21)"}"#).unwrap();
    tinyoffice::sheet::spec::apply(&mut wb, &j).unwrap();
    wb.recalc(&CalcOptions::default());
    assert_eq!(num(&wb, 0, 0), 42.0);
    assert!(tinyoffice::sheet::spec::apply(&mut wb, &tinyoffice::json::Json::parse(r#"{"S!A2":"=LAMBDA(x,x,1)(1,2)"}"#).unwrap()).is_err());
}

/// Run `f` on a thread with a stack of `mib` MiB.
fn on_stack<T: Send + 'static>(mib: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new().stack_size(mib << 20).spawn(f).unwrap().join().unwrap()
}

#[test]
fn recursion_stops_at_the_limit_with_num() {
    let down = |n: u32| {
        move || {
            let mut wb = book();
            wb.sheets[0].set_formula(20, 0, &format!("Down({n})"));
            wb.recalc(&CalcOptions::default());
            wb.sheets[0].value(20, 0).clone()
        }
    };
    // With room on the stack, the fixed limit applies: Down(n) makes n+1
    // nested calls.
    set_stack_budget(48 << 20);
    let deepest = MAX_LAMBDA_DEPTH - 1;
    assert_eq!(on_stack(64, down(deepest)), Value::Number(deepest as f64));
    assert_eq!(on_stack(64, down(deepest + 1)), Value::Error(XlError::Num));
    // With the default budget, a 1 MiB stack gives #NUM! instead of overflowing.
    set_stack_budget(512 << 10);
    assert_eq!(on_stack(1, down(100_000)), Value::Error(XlError::Num));
    assert_eq!(on_stack(1, down(20)), Value::Number(20.0));
}
