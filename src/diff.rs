//! Comparing two documents: text lines for Word and PowerPoint, cells for
//! spreadsheets.

use crate::app::Loaded;
use crate::docx::{Block, Doc};
use crate::json::Json;
use crate::sheet::{refs, Workbook};
use crate::{Error, Result};

pub struct DiffResult {
    pub text: String,
    pub json: Json,
    pub changes: usize,
}

/// Line-level edit script: (old index, new index) pairs; None marks
/// a deleted or inserted line.
pub fn diff_lines(a: &[String], b: &[String]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let am = &a[pre..a.len() - suf];
    let bm = &b[pre..b.len() - suf];
    let mut ops: Vec<(Option<usize>, Option<usize>)> = (0..pre).map(|i| (Some(i), Some(i))).collect();
    let (n, m) = (am.len(), bm.len());
    if n * m <= 16_000_000 {
        // LCS table.
        let mut t = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * (m + 1) + j] = if am[i] == bm[j] { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                ops.push((Some(pre + i), Some(pre + j)));
                i += 1;
                j += 1;
            } else if i < n && (j == m || t[(i + 1) * (m + 1) + j] >= t[i * (m + 1) + j + 1]) {
                ops.push((Some(pre + i), None));
                i += 1;
            } else {
                ops.push((None, Some(pre + j)));
                j += 1;
            }
        }
    } else {
        ops.extend((0..n).map(|i| (Some(pre + i), None)));
        ops.extend((0..m).map(|j| (None, Some(pre + j))));
    }
    ops.extend((0..suf).map(|k| (Some(a.len() - suf + k), Some(b.len() - suf + k))));
    ops
}

/// Document as comparable lines: one per paragraph, tables as rows.
pub fn doc_lines(d: &Doc) -> Vec<String> {
    fn walk(blocks: &[Block], out: &mut Vec<String>) {
        for b in blocks {
            match b {
                Block::Para(p) => {
                    let t = p.text().replace('\n', " / ");
                    let prefix = match p.heading {
                        Some(0) => "# ".to_string(),
                        Some(h) => format!("{} ", "#".repeat(h as usize)),
                        None => match &p.list {
                            Some(l) => format!("{}{} ", "  ".repeat(l.level as usize), l.marker),
                            None => String::new(),
                        },
                    };
                    if !t.trim().is_empty() {
                        out.push(format!("{prefix}{}", t.trim_end()));
                    }
                }
                Block::Table(t) => {
                    for r in &t.rows {
                        let cells: Vec<String> = r
                            .cells
                            .iter()
                            .map(|c| {
                                let mut v = Vec::new();
                                walk(&c.blocks, &mut v);
                                v.join(" ")
                            })
                            .collect();
                        out.push(format!("| {} |", cells.join(" | ")));
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&d.body, &mut out);
    out
}

fn text_diff(a: Vec<String>, b: Vec<String>, na: &str, nb: &str) -> DiffResult {
    let ops = diff_lines(&a, &b);
    let mut text = format!("--- {na}\n+++ {nb}\n");
    let mut changes = 0;
    let mut list = Vec::new();
    let mut last_shown: Option<usize> = None;
    for (k, (x, y)) in ops.iter().enumerate() {
        let changed = x.is_none() || y.is_none();
        if !changed {
            continue;
        }
        changes += 1;
        // One line of context before each change group.
        if k > 0 && last_shown != Some(k - 1) {
            if let (Some(px), Some(py)) = ops[k - 1] {
                text.push_str(&format!("@@ line {} / {}\n  {}\n", px + 1, py + 1, a[px]));
            } else {
                text.push_str("@@\n");
            }
        } else if k == 0 {
            text.push_str("@@ start\n");
        }
        match (x, y) {
            (Some(i), None) => {
                text.push_str(&format!("- {}\n", a[*i]));
                list.push(Json::obj().with("op", "delete").with("old_line", i + 1).with("text", a[*i].as_str()));
            }
            (None, Some(j)) => {
                text.push_str(&format!("+ {}\n", b[*j]));
                list.push(Json::obj().with("op", "insert").with("new_line", j + 1).with("text", b[*j].as_str()));
            }
            _ => {}
        }
        last_shown = Some(k);
    }
    if changes == 0 {
        text = "no differences\n".into();
    }
    DiffResult { text, json: Json::obj().with("changes", changes).with("diff", Json::Arr(list)), changes }
}

fn sheet_diff(a: &Workbook, b: &Workbook) -> DiffResult {
    let mut text = String::new();
    let mut list = Vec::new();
    let mut changes = 0;
    for sa in &a.sheets {
        if b.sheet(&sa.name).is_none() {
            text.push_str(&format!("- sheet {}\n", sa.name));
            list.push(Json::obj().with("op", "sheet_removed").with("sheet", sa.name.as_str()));
            changes += 1;
        }
    }
    for sb in &b.sheets {
        let sa = match a.sheet(&sb.name) {
            Some(s) => s,
            None => {
                text.push_str(&format!("+ sheet {}\n", sb.name));
                list.push(Json::obj().with("op", "sheet_added").with("sheet", sb.name.as_str()));
                changes += 1;
                continue;
            }
        };
        let mut keys: Vec<(u32, u32)> = sa.cells().map(|(r, c, _)| (r, c)).chain(sb.cells().map(|(r, c, _)| (r, c))).collect();
        keys.sort();
        keys.dedup();
        for (r, c) in keys {
            let ca = sa.get(r, c);
            let cb = sb.get(r, c);
            let va = ca.map(|x| x.value.clone()).unwrap_or_default();
            let vb = cb.map(|x| x.value.clone()).unwrap_or_default();
            let fa = ca.and_then(|x| x.formula.clone());
            let fb = cb.and_then(|x| x.formula.clone());
            let same_value = match (&va, &vb) {
                (crate::sheet::Value::Number(x), crate::sheet::Value::Number(y)) => (x - y).abs() <= 1e-12 * x.abs().max(y.abs()).max(1.0),
                _ => va == vb,
            };
            if same_value && fa == fb {
                continue;
            }
            changes += 1;
            let name = format!("{}!{}", refs::quote_sheet(&sb.name), refs::cell_name(r, c));
            let show = |v: &crate::sheet::Value, f: &Option<String>| match f {
                Some(f) => format!("={f} ({})", v.to_plain()),
                None if v.is_empty() => "(empty)".to_string(),
                None => v.to_plain(),
            };
            text.push_str(&format!("{name}: {} -> {}\n", show(&va, &fa), show(&vb, &fb)));
            let mut j = Json::obj()
                .with("op", "cell")
                .with("cell", name.as_str())
                .with("old", crate::sheet::spec::value_json(&va))
                .with("new", crate::sheet::spec::value_json(&vb));
            if fa != fb {
                j.set("old_formula", fa.map(|f| Json::from(format!("={f}"))).unwrap_or(Json::Null));
                j.set("new_formula", fb.map(|f| Json::from(format!("={f}"))).unwrap_or(Json::Null));
            }
            list.push(j);
        }
    }
    if changes == 0 {
        text = "no differences\n".into();
    }
    DiffResult { text, json: Json::obj().with("changes", changes).with("diff", Json::Arr(list)), changes }
}

pub fn diff(a: Loaded, b: Loaded, na: &str, nb: &str) -> Result<DiffResult> {
    Ok(match (a, b) {
        (Loaded::Sheet(x), Loaded::Sheet(y)) => sheet_diff(&x, &y),
        (Loaded::Doc(x), Loaded::Doc(y)) => text_diff(doc_lines(&x), doc_lines(&y), na, nb),
        (Loaded::Deck(x), Loaded::Deck(y)) => text_diff(crate::pptx::lines(&x), crate::pptx::lines(&y), na, nb),
        _ => return Err(Error::new("diff compares two files of the same kind (two documents, two spreadsheets or two presentations)")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcs() {
        let a: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let b: Vec<String> = ["a", "x", "c", "d", "e"].iter().map(|s| s.to_string()).collect();
        let ops = diff_lines(&a, &b);
        let dels: Vec<usize> = ops.iter().filter_map(|o| if o.1.is_none() { o.0 } else { None }).collect();
        let ins: Vec<usize> = ops.iter().filter_map(|o| if o.0.is_none() { o.1 } else { None }).collect();
        assert_eq!(dels, vec![1]);
        assert_eq!(ins, vec![1, 4]);
        let r = text_diff(a, b, "A", "B");
        assert_eq!(r.changes, 3);
        assert!(r.text.contains("- b\n+ x\n"), "{}", r.text);
    }
}
