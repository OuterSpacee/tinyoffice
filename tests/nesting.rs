//! How deeply a formula may nest: Excel's own limits as measured in Excel
//! 2021 (65 nested functions, 256 nested parentheses, 1,024 signs in a row;
//! `%` signs and chains of operators only by the formula's length). A formula
//! within them works, one beyond them is refused when it is entered and gives
//! #NAME? when it comes from a file.

use std::time::{Duration, Instant};
use tinyoffice::formula::{eval_formula, parse, to_string, translate, v_to_string, CalcOptions, XlError, MAX_FUNCTION_NESTING, MAX_PAREN_NESTING, MAX_SIGNS};
use tinyoffice::opc::Package;
use tinyoffice::sheet::{spec, xlsx, Value, Workbook};

fn book() -> Workbook {
    let mut wb = Workbook::new();
    wb.add_sheet("S");
    wb.sheets[0].set_value(0, 0, Value::Number(2.0));
    wb
}

fn eval(f: &str) -> Result<String, String> {
    eval_formula(&book(), 0, f, &CalcOptions::default()).map(|v| v_to_string(&v)).map_err(|e| e.0)
}

fn nested(open: &str, n: usize, inner: &str, close: &str) -> String {
    format!("{}{inner}{}", open.repeat(n), close.repeat(n))
}

/// Run `f` on a thread with a stack of `mib` MiB.
fn on_stack<T: Send + 'static>(mib: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new().stack_size(mib << 20).spawn(f).unwrap().join().unwrap()
}

#[test]
fn formulas_at_excels_limits_work() {
    // The main thread's stack on Windows: 1 MiB.
    on_stack(1, at_the_limits);
}

fn at_the_limits() {
    assert_eq!((MAX_FUNCTION_NESTING, MAX_PAREN_NESTING, MAX_SIGNS), (65, 256, 1024));
    // 65 functions, the largest number Excel 2021 accepts.
    assert_eq!(eval(&nested("ABS(", 65, "-1", ")")).unwrap(), "1");
    assert_eq!(eval(&nested("IF(TRUE,", 65, "A1", ")")).unwrap(), "2");
    // With 100 parentheses inside the innermost one (measured in Excel), and
    // with 256 (not measured: the parentheses of functions are not counted).
    assert_eq!(eval(&nested("ABS(", 65, &nested("(", 100, "-1", ")"), ")")).unwrap(), "1");
    assert_eq!(eval(&nested("ABS(", 65, &nested("1+(", 256, "-1", ")"), ")")).unwrap(), "255");
    // 256 parentheses, plain or with an operator in each.
    assert_eq!(eval(&nested("(", 256, "1", ")")).unwrap(), "1");
    assert_eq!(eval(&nested("1+(", 256, "1", ")")).unwrap(), "257");
    // Five operators of different precedence in each level.
    assert_eq!(eval(&nested("1=1&1+1*1^(", 256, "1", ")")).unwrap(), "FALSE");
    // A sign in front of a parenthesis is not counted: 256 pairs.
    assert_eq!(eval(&nested("-(", 256, "A1", ")")).unwrap(), "2");
    assert_eq!(eval(&nested("-(", 255, "-A1", ")")).unwrap(), "2");
    // 1,024 signs in a row; `%` signs and terms only by the formula's length.
    assert_eq!(eval(&format!("{}A1", "-".repeat(1024))).unwrap(), "2");
    assert_eq!(eval(&format!("{}+A1", "-".repeat(1023))).unwrap(), "-2");
    assert_eq!(eval(&format!("1E+300{}", "%".repeat(150))).unwrap(), "1");
    assert_eq!(eval(&format!("1{}", "%".repeat(8190))).unwrap(), "0");
    assert_eq!(eval(&vec!["A1"; 4096].join("+")).unwrap(), "8192");
    // Calls of a result.
    assert_eq!(eval("LAMBDA(x,LAMBDA(y,x+y))(1)(2)").unwrap(), "3");
    // Printing, copying and comparing such trees.
    for f in [nested("1+(", 256, "1+1", ")"), nested("1=1&1+1*1^(", 256, "A1+1", ")"), format!("{}A1{}", "-".repeat(1024), "%".repeat(8190))] {
        let e = parse(&f).unwrap();
        assert_eq!(to_string(&e, false), f);
        assert_eq!(parse(&to_string(&translate(&e, 1, 0), false)).unwrap(), translate(&e.clone(), 1, 0));
    }
    // Parentheses that leave no trace are written without them.
    assert_eq!(to_string(&parse(&nested("-(", 3, "A1", ")")).unwrap(), false), "---A1");
}

#[test]
fn formulas_over_excels_limits_are_refused_with_the_place_and_a_fix() {
    let e = eval(&nested("ABS(", 66, "1", ")")).unwrap_err();
    assert!(e.contains("functions nested more than 65 levels deep (Excel's limit) at character 261 (`ABS(1)"), "{e}");
    assert!(e.contains("Excel refuses this too. Move an inner part to another cell, or calculate it first with LET"), "{e}");
    let e = eval(&nested("IF(TRUE,", 66, "1", ")")).unwrap_err();
    assert!(e.contains("functions nested more than 65 levels deep (Excel's limit) at character 521"), "{e}");
    let e = eval(&nested("(", 257, "1", ")")).unwrap_err();
    assert!(e.contains("parentheses nested more than 256 levels deep (Excel's limit) at character 257"), "{e}");
    assert!(e.contains("Excel refuses this too. Remove parentheses that are not needed, or move an inner part to another cell"), "{e}");
    let e = eval(&nested("1+(", 257, "1", ")")).unwrap_err();
    assert!(e.contains("parentheses nested more than 256 levels deep (Excel's limit) at character 771"), "{e}");
    let e = eval(&nested("-(", 257, "1", ")")).unwrap_err();
    assert!(e.contains("parentheses nested more than 256 levels deep"), "{e}");
    let e = eval(&format!("{}1", "-".repeat(1025))).unwrap_err();
    assert!(e.contains("more than 1024 `+` and `-` signs in a row (Excel's limit) at character 1025"), "{e}");
    assert!(e.contains("Remove signs that cancel out"), "{e}");
    // A long formula is cut in the message.
    assert!(e.contains("... (1026 characters)") && e.len() < 500, "{e}");
    // Through a spec, the message names the cell.
    let mut wb = book();
    let j = tinyoffice::json::Json::parse(&format!(r#"{{"S!B1":"={}"}}"#, nested("(", 257, "1", ")"))).unwrap();
    let e = spec::apply(&mut wb, &j).unwrap_err().0;
    assert!(e.starts_with("S!B1: formula: parentheses nested more than 256 levels deep"), "{e}");
}

#[test]
fn deep_formulas_give_an_error_quickly() {
    let n = 100_000;
    for f in [
        nested("(", n, "1", ")"),
        nested("ABS(", n, "1", ")"),
        format!("{}1", "-".repeat(n)),
        nested("1+(", n, "1", ")"),
        nested("-(", n, "1", ")"),
        format!("LAMBDA(x,x){}", "(1)".repeat(n)),
    ] {
        let t = Instant::now();
        let e = eval(&f).unwrap_err();
        assert!(e.contains("(Excel's limit)"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5), "{:?} for {}", t.elapsed(), &f[..20]);
    }
    // `%` signs have no limit of their own.
    let t = Instant::now();
    assert_eq!(eval(&format!("1{}", "%".repeat(n))).unwrap(), "0");
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn long_chains_of_operators_are_not_limited() {
    // Excel allows 8,192 characters, so about 4,000 terms; none are refused.
    let terms = 100_000;
    let chain = vec!["A1"; terms].join("+");
    assert_eq!(eval(&chain).unwrap(), (2 * terms).to_string());
    assert_eq!(eval(&vec!["1"; terms].join("-")).unwrap(), (2 - terms as i64).to_string());
    assert_eq!(eval(&format!("{}+1", vec!["A1:A1"; 1000].join(" "))).unwrap(), "3");
    let e = parse(&chain).unwrap();
    assert_eq!(to_string(&e, false), chain);
    assert_eq!(e.clone(), e);
    assert_eq!(to_string(&translate(&e, 1, 1), false), vec!["B2"; terms].join("+"));
    // Precedence and parentheses survive printing.
    let mixed = "(1+2)*3-4/(5-6)^2&\"x\"=\"9x\"";
    assert_eq!(to_string(&parse(mixed).unwrap(), false), mixed);
    // Written to xlsx and read back.
    let mut wb = book();
    let chain = vec!["A1"; 4000].join("+");
    wb.sheets[0].set_formula(0, 1, &chain);
    wb.recalc(&CalcOptions::default());
    let back = xlsx::read(&xlsx::write(&wb).unwrap()).unwrap();
    assert_eq!(back.sheets[0].get(0, 1).unwrap().formula.as_deref(), Some(chain.as_str()));
    assert_eq!(back.sheets[0].value(0, 1), &Value::Number(8000.0));
}

#[test]
fn a_workbook_with_a_formula_over_the_limit_loads() {
    let deep = nested("(", 100_000, "A1", ")");
    let mut pkg = Package::open(&xlsx::write(&book()).unwrap()).unwrap();
    let sheet = format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
            r#"<row r="1"><c r="A1"><v>2</v></c><c r="B1"><f>{0}</f><v>2</v></c><c r="C1"><f>A1*3</f><v>6</v></c>"#,
            r#"<c r="D1"><f t="shared" ref="D1:E1" si="0">{1}</f><v>1</v></c><c r="E1"><f t="shared" si="0"/><v>1</v></c></row>"#,
            r#"</sheetData></worksheet>"#
        ),
        deep,
        nested("ABS(", 66, "1", ")")
    );
    pkg.write("xl/worksheets/sheet1.xml", sheet.into_bytes());
    let mut wb = xlsx::read(&pkg.save()).unwrap();
    let rep = wb.recalc(&CalcOptions::default());
    // The cells that cannot be read give #NAME? and are reported; the rest
    // of the workbook is calculated.
    let s = &wb.sheets[0];
    assert_eq!(s.value(0, 1), &Value::Error(XlError::Name));
    assert_eq!(s.value(0, 3), &Value::Error(XlError::Name));
    assert_eq!(s.value(0, 4), &Value::Error(XlError::Name));
    assert_eq!(s.value(0, 2), &Value::Number(6.0));
    assert_eq!(rep.parse_errors.len(), 3, "{:?}", rep.parse_errors);
    assert!(rep.parse_errors.iter().any(|(_, m)| m.contains("parentheses nested more than 256 levels deep")), "{:?}", rep.parse_errors);
    // The formula is kept as it was, and written back unchanged.
    assert_eq!(s.get(0, 1).unwrap().formula.as_deref(), Some(deep.as_str()));
    let out = xlsx::write(&wb).unwrap();
    let back = String::from_utf8_lossy(&Package::open(&out).unwrap().read("xl/worksheets/sheet1.xml").unwrap()).into_owned();
    assert!(back.contains(&format!("<f>{deep}</f>")));
}
