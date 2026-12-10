//! Reading files written by independent libraries (python-docx, openpyxl,
//! python-pptx; see tests/fixtures/make.py).

use tinyoffice::docx::edit::EditOp;
use tinyoffice::json::Json;
use tinyoffice::sheet::Value;
use tinyoffice::{docx, pptx, sheet};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => *n,
        other => panic!("not a number: {other:?}"),
    }
}

#[test]
fn python_docx_document() {
    let bytes = fixture("python-docx.docx");
    let d = docx::read(&bytes).unwrap();
    let md = docx::markdown::to_markdown(&d, &Default::default());
    // Word's Title goes to the front matter; Heading 1 stays `#`.
    assert!(
        md.starts_with(
            "---
title: Quarterly update
---

# Highlights
"
        ),
        "{md}"
    );
    for want in ["Revenue grew **12%** on the *previous quarter*.", "- Hire two engineers", "| North | 120 |", "Dear {{name}}"] {
        assert!(md.contains(want), "missing {want:?} in\n{md}");
    }
    // Back to Word: the Title and the headings keep their styles.
    let input = docx::md_parse::MdInput { load_image: &|_| None, page: docx::Page::a4() };
    let again = docx::md_parse::parse(&md, &input);
    let styles: Vec<_> = again.body.iter().filter_map(|b| if let docx::Block::Para(p) = b { p.style.clone() } else { None }).take(2).collect();
    assert_eq!(styles, ["Title", "Heading1"]);
    assert_eq!(docx::markdown::to_markdown(&again, &Default::default()), md);
    // Filling placeholders keeps the file readable.
    let data = Json::parse(r#"{"name":"Ada","date":"Monday"}"#).unwrap();
    let (out, _) = docx::edit::edit(&bytes, &[EditOp::Fill(data)]).unwrap();
    let md = docx::markdown::to_markdown(&docx::read(&out).unwrap(), &Default::default());
    assert!(md.contains("Dear Ada, see you on Monday."), "{md}");
}

#[test]
fn openpyxl_workbook_without_cached_values() {
    let mut wb = sheet::xlsx::read(&fixture("openpyxl.xlsx")).unwrap();
    let report = wb.recalc(&Default::default());
    assert!(report.errors.is_empty() && report.circular.is_empty(), "{:?}", report.errors);
    let s = wb.sheet_index("Data").unwrap();
    assert!((num(wb.sheets[s].value(4, 3)) - 21.0).abs() < 1e-9);
    // Cross-sheet reference through a defined name.
    let t = wb.sheet_index("Summary").unwrap();
    assert!((num(wb.sheets[t].value(0, 1)) - 25.2).abs() < 1e-9);
}

#[test]
fn python_pptx_deck() {
    let deck = pptx::read::read(&fixture("python-pptx.pptx")).unwrap();
    assert_eq!(deck.slides.len(), 4);
    let md = pptx::to_markdown(&deck);
    for want in ["# Launch plan", "## Goals", "- Ship in March", "  - Two pilot customers", "Notes: Mention the survey.", "| 2 | 25 |", "| Mar | 41 |"] {
        assert!(md.contains(want), "missing {want:?} in\n{md}");
    }
}

#[test]
fn slides_are_added_duplicated_moved_and_deleted() {
    use tinyoffice::pptx::slides::SlideOp;
    let bytes = fixture("python-pptx.pptx");
    // Put the slides in two PowerPoint sections, which must follow the edits.
    let mut pkg = tinyoffice::opc::Package::open(&bytes).unwrap();
    let pres = String::from_utf8(pkg.read("ppt/presentation.xml").unwrap()).unwrap();
    let sections = r#"<p:extLst><p:ext uri="{521415D9-36F7-43E2-AB2F-B90AF26B5E84}"><p14:sectionLst xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main"><p14:section name="A" id="{11111111-0000-0000-0000-000000000000}"><p14:sldIdLst><p14:sldId id="256"/><p14:sldId id="257"/></p14:sldIdLst></p14:section><p14:section name="B" id="{22222222-0000-0000-0000-000000000000}"><p14:sldIdLst><p14:sldId id="258"/><p14:sldId id="259"/></p14:sldIdLst></p14:section></p14:sectionLst></p:ext></p:extLst></p:presentation>"#;
    pkg.write("ppt/presentation.xml", pres.replace("</p:presentation>", sections).into_bytes());
    let bytes = pkg.save();
    let titles = |b: &[u8]| pptx::read::read(b).unwrap().slides.iter().map(|s| s.title().unwrap_or_default()).collect::<Vec<_>>();
    let before = titles(&bytes);
    assert_eq!(before.len(), 4);
    let ops = [
        EditOp::Slide(SlideOp::Duplicate { slide: 2, to: None }),
        EditOp::Slide(SlideOp::Move { slide: 1, to: 5 }),
        EditOp::Slide(SlideOp::Delete(4)),
        EditOp::Slide(SlideOp::Add { at: Some(1), title: "Agenda".into(), body: vec!["One".into(), "  Two".into()], layout: None }),
    ];
    let (out, report) = pptx::edit(&bytes, &ops).unwrap();
    assert_eq!(report.changes.len(), 4);
    let after = titles(&out);
    let b = &before;
    assert_eq!(after, vec!["Agenda".to_string(), b[1].clone(), b[1].clone(), b[2].clone(), b[0].clone()]);
    let deck = pptx::read::read(&out).unwrap();
    let md = pptx::to_markdown(&deck);
    assert!(md.contains("- One") && md.contains("  - Two"), "{md}");
    // Sections: the copy (260) of 257 and the new slide (261) join section A,
    // 256 moved to the end joins B, and the deleted 259 leaves it.
    let pkg = tinyoffice::opc::Package::open(&out).unwrap();
    let pres = String::from_utf8(pkg.read("ppt/presentation.xml").unwrap()).unwrap();
    let a = &pres[pres.find("name=\"A\"").unwrap()..pres.find("name=\"B\"").unwrap()];
    let bsec = &pres[pres.find("name=\"B\"").unwrap()..];
    assert!(a.contains("id=\"261\"") && a.contains("id=\"257\"") && a.contains("id=\"260\""), "{a}");
    assert!(bsec.contains("<p14:sldId id=\"258\"/><p14:sldId id=\"256\"/></p14:sldIdLst>") && !pres.contains("id=\"259\""), "{bsec}");
    // Out-of-range slide numbers are errors.
    assert!(pptx::edit(&bytes, &[EditOp::Slide(SlideOp::Delete(9))]).is_err());
}
