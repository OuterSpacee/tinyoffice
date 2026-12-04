use tinyoffice::formula::{eval_formula, v_to_string, CalcOptions};
use tinyoffice::sheet::{xlsx, Value, Workbook};

fn wb() -> Workbook {
    let mut wb = Workbook::new();
    wb.add_sheet("In");
    wb.add_sheet("Out");
    wb
}

#[test]
fn chains_across_sheets_in_any_order() {
    let mut wb = wb();
    // Out!A1 depends on In!B1 which depends on In!A1..A3, defined after use.
    wb.sheets[1].set_formula(0, 0, "In!B1*2");
    wb.sheets[0].set_formula(0, 1, "SUM(A1:A3)");
    for (i, v) in [1.0, 2.0, 3.0].iter().enumerate() {
        wb.sheets[0].set_value(i as u32, 0, Value::Number(*v));
    }
    let rep = wb.recalc(&CalcOptions::default());
    assert_eq!(rep.formulas, 2);
    assert_eq!(wb.sheets[1].value(0, 0), &Value::Number(12.0));
    // Change an input, recalculate.
    wb.sheets[0].set_value(2, 0, Value::Number(10.0));
    wb.recalc(&CalcOptions::default());
    assert_eq!(wb.sheets[1].value(0, 0), &Value::Number(26.0));
}

#[test]
fn circular_references_are_reported() {
    let mut wb = wb();
    wb.sheets[0].set_formula(0, 0, "B1+1");
    wb.sheets[0].set_formula(0, 1, "C1+1");
    wb.sheets[0].set_formula(0, 2, "A1+1");
    wb.sheets[0].set_formula(1, 0, "5");
    let rep = wb.recalc(&CalcOptions::default());
    assert_eq!(rep.circular.len(), 1);
    let chain = &rep.circular[0];
    // The chain is closed: it ends where it starts.
    assert_eq!(chain.len(), 4, "{chain:?}");
    assert_eq!(chain[0], chain[3]);
    assert_eq!(wb.sheets[0].value(1, 0), &Value::Number(5.0));
}

#[test]
fn long_dependency_chain_does_not_overflow() {
    let mut wb = wb();
    wb.sheets[0].set_value(0, 0, Value::Number(1.0));
    for r in 1..20000u32 {
        wb.sheets[0].set_formula(r, 0, &format!("A{}+1", r));
    }
    wb.recalc(&CalcOptions::default());
    assert_eq!(wb.sheets[0].value(19999, 0), &Value::Number(20000.0));
}

#[test]
fn array_formulas_fill_their_range_and_survive_save() {
    let mut wb = wb();
    for r in 0..3u32 {
        wb.sheets[0].set_value(r, 0, Value::Number((r + 1) as f64));
    }
    wb.sheets[0].set_formula(0, 2, "SORT(A1:A3,1,-1)");
    // A legacy (Ctrl+Shift+Enter) array formula with a fixed range.
    let cell = wb.sheets[0].get_mut(0, 2).unwrap();
    cell.array = Some(tinyoffice::sheet::refs::Rect::new(0, 2, 2, 2));
    cell.dynamic = false;
    wb.recalc(&CalcOptions::default());
    assert_eq!(wb.sheets[0].value(0, 2), &Value::Number(3.0));
    assert_eq!(wb.sheets[0].value(2, 2), &Value::Number(1.0));
    let bytes = xlsx::write(&wb).unwrap();
    let back = xlsx::read(&bytes).unwrap();
    let c = back.sheets[0].get(0, 2).unwrap();
    assert_eq!(c.formula.as_deref(), Some("SORT(A1:A3,1,-1)"));
    assert_eq!(c.array.map(|a| a.name()), Some("C1:C3".to_string()));
    assert_eq!(back.sheets[0].value(1, 2), &Value::Number(2.0));
}

#[test]
fn now_and_today_use_the_given_clock() {
    let wb = wb();
    let opts = CalcOptions { now: Some(45458.75), seed: 1 };
    assert_eq!(v_to_string(&eval_formula(&wb, 0, "NOW()", &opts).unwrap()), "45458.75");
    assert_eq!(v_to_string(&eval_formula(&wb, 0, "TODAY()", &opts).unwrap()), "45458");
    let no_clock = CalcOptions::default();
    assert_eq!(v_to_string(&eval_formula(&wb, 0, "NOW()", &no_clock).unwrap()), "#N/A");
}

#[test]
fn rand_is_reproducible() {
    let wb = wb();
    let o = CalcOptions { now: None, seed: 42 };
    let a = v_to_string(&eval_formula(&wb, 0, "RAND()", &o).unwrap());
    let b = v_to_string(&eval_formula(&wb, 0, "RAND()", &o).unwrap());
    assert_eq!(a, b);
}

#[test]
fn defined_names_resolve() {
    let mut wb = wb();
    wb.sheets[0].set_value(0, 0, Value::Number(0.2));
    wb.names.push(tinyoffice::sheet::DefinedName { name: "TaxRate".into(), sheet: None, formula: "In!$A$1".into(), hidden: false });
    wb.sheets[1].set_formula(0, 0, "100*TaxRate");
    wb.sheets[1].set_formula(0, 1, "100*NoSuchName");
    wb.recalc(&CalcOptions::default());
    assert_eq!(wb.sheets[1].value(0, 0), &Value::Number(20.0));
    assert_eq!(wb.sheets[1].value(0, 1), &Value::Error(tinyoffice::formula::XlError::Name));
}

fn num(wb: &Workbook, s: usize, r: u32, c: u32) -> f64 {
    match wb.sheets[s].value(r, c) {
        Value::Number(n) => *n,
        other => panic!("{other:?} at row {r} col {c}"),
    }
}

#[test]
fn dynamic_arrays_spill_and_follow_their_inputs() {
    let mut wb = wb();
    let s = &mut wb.sheets[0];
    for (r, v) in [1.0, 5.0, 2.0, 7.0, 3.0].iter().enumerate() {
        s.set_value(r as u32, 5, Value::Number(*v)); // F1:F5
    }
    s.set_formula(0, 0, "SEQUENCE(3)"); // A1 spills A1:A3
    s.set_formula(0, 1, "A1#*10"); // B1 spills B1:B3
    s.set_formula(0, 2, "SUM(A1#)"); // C1
    s.set_formula(0, 3, "SORT(FILTER(F1:F5,F1:F5>2),,-1)"); // D1 spills 7,5,3
    s.set_formula(5, 0, "A3+D3"); // A6 reads spilled cells
    let rep = wb.recalc(&CalcOptions::default());
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert_eq!((num(&wb, 0, 2, 0), num(&wb, 0, 2, 1), num(&wb, 0, 0, 2)), (3.0, 30.0, 6.0));
    assert_eq!((num(&wb, 0, 0, 3), num(&wb, 0, 1, 3), num(&wb, 0, 2, 3)), (7.0, 5.0, 3.0));
    assert_eq!(num(&wb, 0, 5, 0), 6.0);
    assert_eq!(wb.sheets[0].get(0, 0).unwrap().array.map(|a| a.name()), Some("A1:A3".into()));

    // Inputs change: the filter result shrinks and the stale value goes.
    wb.sheets[0].set_value(4, 5, Value::Number(0.0));
    wb.sheets[0].set_formula(0, 0, "SEQUENCE(4)");
    wb.recalc(&CalcOptions::default());
    assert_eq!(wb.sheets[0].value(2, 3), &Value::Empty);
    assert_eq!(num(&wb, 0, 3, 0), 4.0);
    assert_eq!(num(&wb, 0, 0, 2), 10.0);
    assert_eq!(num(&wb, 0, 3, 1), 40.0);
    assert_eq!(num(&wb, 0, 5, 0), 3.0);

    // A value in the way gives #SPILL!; removing it lets the array spill again.
    wb.sheets[0].set_value(2, 0, Value::Text("x".into()));
    let rep = wb.recalc(&CalcOptions::default());
    assert_eq!(wb.sheets[0].value(0, 0), &Value::Error(tinyoffice::formula::XlError::Spill));
    assert!(rep.errors.iter().any(|(c, e)| c == "In!A1" && e == "#SPILL!"), "{:?}", rep.errors);
    wb.sheets[0].clear(2, 0);
    wb.recalc(&CalcOptions::default());
    assert_eq!(num(&wb, 0, 2, 0), 3.0);
}

#[test]
fn spills_survive_saving_as_dynamic_arrays() {
    let mut wb = wb();
    wb.sheets[0].set_formula(0, 0, "SEQUENCE(2,2)");
    wb.sheets[0].set_formula(3, 0, "SUM(A1#)");
    wb.recalc(&CalcOptions::default());
    let bytes = xlsx::write(&wb).unwrap();
    let text = String::from_utf8_lossy(&tinyoffice::opc::Package::open(&bytes).unwrap().read("xl/worksheets/sheet1.xml").unwrap()).into_owned();
    assert!(text.contains(r#"<c r="A1" cm="1"><f t="array" ref="A1:B2">_xlfn.SEQUENCE(2,2)</f>"#), "{text}");
    assert!(text.contains("_xlfn.ANCHORARRAY(A1)"), "{text}");
    let mut back = xlsx::read(&bytes).unwrap();
    let a1 = back.sheets[0].get(0, 0).unwrap();
    assert!(a1.dynamic);
    assert_eq!(back.sheets[0].get(3, 0).unwrap().formula.as_deref(), Some("SUM(A1#)"));
    // The spilled values read back as spill output: a smaller array clears them.
    back.sheets[0].set_formula(0, 0, "SEQUENCE(1,2)");
    back.recalc(&CalcOptions::default());
    assert_eq!(back.sheets[0].value(1, 0), &Value::Empty);
    assert_eq!(num(&back, 0, 3, 0), 3.0);
}

#[test]
fn let_binds_names() {
    let mut wb = wb();
    wb.sheets[0].set_value(0, 0, Value::Number(4.0));
    wb.sheets[0].set_formula(0, 1, "LET(x,A1*2,y,x+1,x*y)");
    wb.sheets[0].set_formula(1, 1, "LET(r,SEQUENCE(3),SUM(r*r))");
    wb.recalc(&CalcOptions::default());
    assert_eq!(num(&wb, 0, 0, 1), 72.0);
    assert_eq!(num(&wb, 0, 1, 1), 14.0);
    let bytes = xlsx::write(&wb).unwrap();
    let text = String::from_utf8_lossy(&tinyoffice::opc::Package::open(&bytes).unwrap().read("xl/worksheets/sheet1.xml").unwrap()).into_owned();
    assert!(text.contains("_xlfn.LET(_xlpm.x,A1*2,_xlpm.y,_xlpm.x+1,_xlpm.x*_xlpm.y)"), "{text}");
    let back = xlsx::read(&bytes).unwrap();
    assert_eq!(back.sheets[0].get(0, 1).unwrap().formula.as_deref(), Some("LET(x,A1*2,y,x+1,x*y)"));
    let v = eval_formula(&wb, 0, "LET(a,2,b,3,a^b)", &CalcOptions::default()).unwrap();
    assert_eq!(v_to_string(&v), "8");
}

#[test]
fn circular_cells_show_zero() {
    let mut wb = wb();
    wb.sheets[0].set_formula(17, 1, "B18+1"); // B18 = B18+1
    wb.sheets[0].set_formula(0, 0, "B18+5");
    let rep = wb.recalc(&CalcOptions::default());
    assert_eq!(rep.circular.len(), 1);
    assert_eq!(num(&wb, 0, 17, 1), 0.0);
    assert_eq!(num(&wb, 0, 0, 0), 5.0);
}
