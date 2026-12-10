//! End-to-end tests through the command-line logic, on an in-memory file
//! system: create, convert, edit, recalculate, render and diff.

use std::cell::RefCell;
use std::collections::BTreeMap;
use tinyoffice::app::{run, Host};
use tinyoffice::{Error, Result};

#[derive(Default)]
struct Mem {
    files: RefCell<BTreeMap<String, Vec<u8>>>,
    out: RefCell<String>,
    err: RefCell<String>,
}

impl Host for Mem {
    fn read(&self, p: &str) -> Result<Vec<u8>> {
        self.files.borrow().get(p).cloned().ok_or_else(|| Error::new(format!("{p}: not found")))
    }
    fn write(&self, p: &str, d: &[u8]) -> Result<()> {
        if p == "-" {
            self.out.borrow_mut().push_str(&String::from_utf8_lossy(d));
        } else {
            self.files.borrow_mut().insert(p.into(), d.to_vec());
        }
        Ok(())
    }
    fn exists(&self, p: &str) -> bool {
        self.files.borrow().contains_key(p)
    }
    fn print(&self, t: &str) {
        self.out.borrow_mut().push_str(t);
    }
    fn eprint(&self, t: &str) {
        self.err.borrow_mut().push_str(t);
    }
    fn now(&self) -> Option<f64> {
        Some(46360.5)
    }
}

impl Mem {
    fn put(&self, name: &str, text: &str) {
        self.files.borrow_mut().insert(name.into(), text.as_bytes().to_vec());
    }
    fn get(&self, name: &str) -> Vec<u8> {
        self.files.borrow().get(name).cloned().unwrap_or_else(|| panic!("{name} was not written"))
    }
    /// Run a command; returns (exit code, stdout) and clears the buffers.
    fn run(&self, args: &[&str]) -> (i32, String) {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let code = run(self, &a);
        let out = std::mem::take(&mut *self.out.borrow_mut());
        let err = std::mem::take(&mut *self.err.borrow_mut());
        if code != 0 && code != 3 {
            eprintln!("{args:?} -> {code}: {err}");
        }
        (code, out)
    }
}

const REPORT: &str = "# Report\n\nIntro with **bold**, *italic* and a [link](https://example.com).\n\n## Data\n\n| Item | Qty |\n|---|--:|\n| Apples | 3 |\n| Pears | 12 |\n\n- one\n- two\n  1. nested\n\nNote[^1].\n\n[^1]: The footnote.\n";

#[test]
fn markdown_docx_round_trip() {
    let m = Mem::default();
    m.put("r.md", REPORT);
    assert_eq!(m.run(&["convert", "r.md", "r.docx"]).0, 0);
    let (code, md) = m.run(&["convert", "r.docx", "-", "--to", "md"]);
    assert_eq!(code, 0);
    for want in [
        "# Report",
        "**bold**",
        "*italic*",
        "[link](https://example.com)",
        "## Data",
        "| Item | Qty |",
        "| --- | --: |",
        "| Pears | 12 |",
        "- one",
        "   1. nested",
        "[^1]: The footnote.",
    ] {
        assert!(md.contains(want), "missing {want:?} in\n{md}");
    }
    let (_, outline) = m.run(&["inspect", "r.docx"]);
    assert!(outline.contains("table 0") && outline.contains("footnotes: 1"), "{outline}");
}

#[test]
fn template_fill_and_structural_edits() {
    let m = Mem::default();
    m.put("t.md", "Dear {{name}},\n\n| Item | Price |\n|---|---|\n| {{items.what}} | {{items.price}} |\n\nTotal: {{total}}\n");
    m.run(&["convert", "t.md", "t.docx"]);
    m.put("data.json", r#"{"name":"Ada","items":[{"what":"Pen","price":"2.00"},{"what":"Ink","price":"5.50"}],"total":"7.50"}"#);
    assert_eq!(m.run(&["edit", "t.docx", "-o", "f.docx", "--fill", "data.json"]).0, 0);
    let (_, md) = m.run(&["convert", "f.docx", "-", "--to", "md"]);
    assert!(md.contains("Dear Ada,") && md.contains("| Pen | 2.00 |") && md.contains("| Ink | 5.50 |") && md.contains("Total: 7.50"), "{md}");
    assert!(!md.contains("{{"), "{md}");
    // Inline JSON ops: insert, delete, table rows.
    let ops = r#"[{"insert":"Added line","after":"Dear"},{"delete":true,"contains":"Total"},{"table":0,"add_row":["Pad","1.00"]},{"table":0,"delete_row":1}]"#;
    assert_eq!(m.run(&["edit", "f.docx", "-o", "g.docx", "--ops", ops]).0, 0);
    let (_, md) = m.run(&["convert", "g.docx", "-", "--to", "md"]);
    assert!(md.contains("Added line") && !md.contains("Total") && md.contains("| Pad | 1.00 |") && !md.contains("| Pen |"), "{md}");
    // Text inserted after a heading is body text; an explicit style wins.
    m.put("h.md", "# Title\n\n## Summary\n\nBody.\n");
    m.run(&["convert", "h.md", "h.docx"]);
    let ops = r#"[{"insert":"Plain **text**","after":"Summary"},{"insert":"Sub","after":"Body","style":"Heading3"}]"#;
    assert_eq!(m.run(&["edit", "h.docx", "-o", "h2.docx", "--ops", ops]).0, 0);
    let (_, md) = m.run(&["convert", "h2.docx", "-", "--to", "md"]);
    assert!(md.contains("## Summary\n\nPlain **text**\n\nBody.\n\n### Sub"), "{md}");
    // Next to a list item too, unless a list style is asked for.
    m.put("l.md", "Intro.\n\n- One\n- Two\n\nEnd.\n");
    m.run(&["convert", "l.md", "l.docx"]);
    let ops = r#"[{"insert":"Between","after":"Two"},{"insert":"One and a half","after":"One","style":"ListParagraph"}]"#;
    assert_eq!(m.run(&["edit", "l.docx", "-o", "l2.docx", "--ops", ops]).0, 0);
    let (_, md) = m.run(&["convert", "l2.docx", "-", "--to", "md"]);
    assert!(md.contains("- One\n- One and a half\n- Two\n\nBetween\n\nEnd."), "{md}");
    // The input is never overwritten without --in-place.
    assert_eq!(m.run(&["edit", "g.docx", "-o", "g.docx", "--replace", "a=b"]).0, 1);
}

#[test]
fn spreadsheet_set_recalc_and_get() {
    let m = Mem::default();
    m.put("m.json", r#"{"sheets":[{"name":"S","rows":[["x","y"],[2,"=A2*10"],[3,"=A3*10"],["sum","=SUM(B2:B3)"]]}],"names":{"Total":"S!$B$4"}}"#);
    assert_eq!(m.run(&["convert", "m.json", "m.xlsx"]).0, 0);
    assert_eq!(m.run(&["get", "m.xlsx", "Total"]).1.trim(), "50");
    assert_eq!(m.run(&["set", "m.xlsx", "S!A2=7", "-o", "n.xlsx"]).0, 0);
    let (_, v) = m.run(&["eval", "=Total*2", "--file", "n.xlsx"]);
    assert_eq!(v.trim(), "200");
    let (code, d) = m.run(&["diff", "m.xlsx", "n.xlsx"]);
    assert_eq!(code, 3);
    assert!(d.contains("S!A2: 2 -> 7") && d.contains("S!B4: =SUM(B2:B3) (50) -> =SUM(B2:B3) (100)"), "{d}");
    let (_, csv) = m.run(&["convert", "n.xlsx", "-", "--to", "csv"]);
    assert_eq!(csv, "x,y\r\n7,70\r\n3,30\r\nsum,100\r\n");
    // Circular references are reported, not looped on.
    m.put("c.json", r#"{"sheets":[{"name":"S","rows":[["=B1+1","=A1+1"]]}]}"#);
    let (_, rep) = m.run(&["convert", "c.json", "c.xlsx"]);
    assert!(rep.contains("wrote"), "{rep}");
}

#[test]
fn deck_build_read_render() {
    let m = Mem::default();
    m.put("d.md", "# Title\n## Sub\n\n---\n\n# Points\n\n- a **b**\n  - c\n\nNotes: say hi\n\n---\n\n# Table\n\n| k | v |\n|---|--:|\n| x | 1 |\n");
    assert_eq!(m.run(&["convert", "d.md", "d.pptx"]).0, 0);
    let (_, outline) = m.run(&["inspect", "d.pptx"]);
    assert!(outline.contains("3 slides") && outline.contains("2. Points") && outline.contains("notes"), "{outline}");
    let (_, md) = m.run(&["convert", "d.pptx", "-", "--to", "md"]);
    assert!(md.contains("- a **b**") && md.contains("  - c") && md.contains("Notes: say hi") && md.contains("| x | 1 |"), "{md}");
    assert_eq!(m.run(&["convert", "d.pptx", "d.pdf"]).0, 0);
    let pdf = m.get("d.pdf");
    let n = String::from_utf8_lossy(&pdf).matches("/Type /Page\n").count() + String::from_utf8_lossy(&pdf).matches("/Type /Page ").count();
    assert!(pdf.starts_with(b"%PDF-") && n >= 3, "pages {n}");
    // Text edits work on slides too.
    assert_eq!(m.run(&["edit", "d.pptx", "-o", "e.pptx", "--replace", "Points=Key points"]).0, 0);
    assert!(m.run(&["inspect", "e.pptx"]).1.contains("Key points"));
}

#[test]
fn rendering_is_deterministic() {
    let m = Mem::default();
    m.put("r.md", REPORT);
    m.run(&["convert", "r.md", "a.pdf"]);
    m.run(&["convert", "r.md", "b.pdf"]);
    m.run(&["convert", "r.md", "a.png"]);
    m.run(&["convert", "r.md", "b.png"]);
    m.run(&["convert", "r.md", "a.docx"]);
    m.run(&["convert", "r.md", "b.docx"]);
    assert_eq!(m.get("a.pdf"), m.get("b.pdf"));
    assert_eq!(m.get("a.png"), m.get("b.png"));
    assert_eq!(m.get("a.docx"), m.get("b.docx"));
    let pdf = String::from_utf8_lossy(&m.get("a.pdf")).into_owned();
    assert!(!pdf.contains("/CreationDate") && pdf.contains("/Producer (tinyoffice)"));
}

#[test]
fn chart_and_errors() {
    let m = Mem::default();
    m.put("s.csv", "Month,A,B\nJan,1,2\nFeb,3,4\n");
    assert_eq!(m.run(&["chart", "s.csv", "c.svg", "--type", "line"]).0, 0);
    let svg = String::from_utf8(m.get("c.svg")).unwrap();
    assert!(svg.starts_with("<svg") && svg.contains("Jan") && svg.contains("Feb"));
    // Usage errors exit 2, failures exit 1.
    assert_eq!(m.run(&["no-such-command"]).0, 2);
    assert_eq!(m.run(&["convert", "missing.docx", "x.pdf"]).0, 1);
    assert_eq!(m.run(&["convert", "s.csv", "x.unknown"]).0, 1);
}

/// Word refuses a .docx whose settings name footnote or endnote separators
/// that the package does not contain ("The file appears to be corrupted";
/// found by opening the output in Word with bench/office_check.py).
#[test]
fn docx_settings_only_name_notes_that_exist() {
    let m = Mem::default();
    m.put(
        "plain.md",
        "# Title

Text.
",
    );
    m.put(
        "notes.md",
        "# Title

Text[^1].

[^1]: A note.
",
    );
    assert_eq!(m.run(&["convert", "plain.md", "plain.docx"]).0, 0);
    assert_eq!(m.run(&["convert", "notes.md", "notes.docx"]).0, 0);
    let part = |file: &str, name: &str| -> Option<String> {
        let bytes = m.get(file);
        let zip = tinyoffice::zip::ZipReader::new(&bytes).unwrap();
        let entry = zip.find(name)?;
        Some(String::from_utf8(zip.read(entry).unwrap()).unwrap())
    };
    let plain = part("plain.docx", "word/settings.xml").unwrap();
    assert!(!plain.contains("footnotePr") && !plain.contains("endnotePr"), "{plain}");
    assert!(part("plain.docx", "word/footnotes.xml").is_none());
    let notes = part("notes.docx", "word/settings.xml").unwrap();
    assert!(notes.contains("<w:footnotePr>") && !notes.contains("endnotePr"), "{notes}");
    assert!(part("notes.docx", "word/footnotes.xml").is_some());
    assert!(part("notes.docx", "word/endnotes.xml").is_none());
}

/// A formula nested too deeply is refused where it is typed, with the place
/// and a fix; the file it would go into is not written.
#[test]
fn formulas_nested_too_deeply_are_refused() {
    let m = Mem::default();
    m.put("m.json", r#"{"sheets":[{"name":"S","rows":[[1]]}]}"#);
    assert_eq!(m.run(&["convert", "m.json", "m.xlsx"]).0, 0);
    let deep = format!("={}1{}", "(".repeat(100_000), ")".repeat(100_000));
    assert_eq!(m.run(&["eval", &deep]).0, 1);
    let cell = format!("S!B1={deep}");
    assert_eq!(m.run(&["set", "m.xlsx", &cell, "-o", "n.xlsx"]).0, 1);
    assert!(!m.exists("n.xlsx"));
    let a = format!("{}1{}", "(".repeat(257), ")".repeat(257));
    let code = run(&m, &["eval".to_string(), format!("={a}")]);
    let err = std::mem::take(&mut *m.err.borrow_mut());
    assert_eq!(code, 1);
    assert!(err.contains("parentheses nested more than 256 levels deep (Excel's limit) at character 257"), "{err}");
}
