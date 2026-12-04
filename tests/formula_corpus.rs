//! Formula corpus: every formula in tests/corpus/cases.txt is recalculated by
//! tinyoffice and compared with tests/corpus/expected.tsv, whose values come
//! from independent implementations (see tests/corpus/build.py and
//! tests/corpus/compare.py) or from Microsoft's documentation.

use std::collections::HashMap;
use std::path::Path;
use tinyoffice::formula::CalcOptions;
use tinyoffice::sheet::{xlsx, Value};

fn enc(v: &Value) -> String {
    match v {
        Value::Empty => "blank".into(),
        Value::Number(n) => format!("n:{n:?}"),
        Value::Text(s) => format!("s:{}", s.replace('\t', "\\t").replace('\n', "\\n")),
        Value::Bool(b) => format!("b:{}", if *b { "TRUE" } else { "FALSE" }),
        Value::Error(e) => format!("e:{}", e.as_str()),
    }
}

/// Values agree when they are the same kind and, for numbers, equal to 1e-9 relative.
pub fn same(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (a.strip_prefix("n:"), b.strip_prefix("n:")) {
        (Some(x), Some(y)) => match (x.parse::<f64>(), y.parse::<f64>()) {
            (Ok(x), Ok(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1e-3),
            _ => false,
        },
        _ => false,
    }
}

#[test]
fn formula_corpus() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let bytes = std::fs::read(root.join("corpus.xlsx")).expect("corpus.xlsx (run tests/corpus/build.py)");
    let mut wb = xlsx::read(&bytes).expect("read corpus");
    // A fixed clock: 2024-06-15 12:00.
    let report = wb.recalc(&CalcOptions { now: Some(45458.5), seed: 7 });
    assert!(report.circular.is_empty(), "{:?}", report.circular);
    let cases = wb.sheet_index("Cases").unwrap();
    let s = &wb.sheets[cases];
    let mut ours: HashMap<u32, (String, String)> = HashMap::new();
    let mut dump = String::from("row\tformula\tours\n");
    for (r, row) in &s.rows {
        if *r == 0 {
            continue;
        }
        let f = match row.cells.get(&0).map(|c| &c.value) {
            Some(Value::Text(t)) => t.clone(),
            _ => continue,
        };
        let v = enc(s.value(*r, 1));
        dump.push_str(&format!("{}\t{}\t{}\n", r + 1, f, v));
        ours.insert(r + 1, (f, v));
    }
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&target).ok();
    std::fs::write(target.join("corpus-ours.tsv"), dump).unwrap();

    let expected = std::fs::read_to_string(root.join("expected.tsv")).expect("expected.tsv");
    let mut checked = 0;
    let mut failures = Vec::new();
    for line in expected.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 4 {
            continue;
        }
        let row: u32 = cols[0].parse().unwrap();
        let (f, v) = ours.get(&row).unwrap_or_else(|| panic!("row {row} missing"));
        assert_eq!(f, cols[1], "row {row}: cases.txt and expected.tsv are out of step; rerun build.py and compare.py");
        checked += 1;
        if !same(v, cols[2]) {
            failures.push(format!("row {row}: {f}\n    ours     {v}\n    expected {} ({})", cols[2], cols[3]));
        }
    }
    println!("{checked} formulas checked, {} failures", failures.len());
    assert!(failures.is_empty(), "{} of {checked} corpus formulas differ:\n{}", failures.len(), failures.join("\n"));
}
