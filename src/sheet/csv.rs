//! CSV reading (RFC 4180 with type inference) and writing.

use super::styles::StyleSpec;
use super::{Cell, Sheet, Value, Workbook};
use crate::formula::XlError;

#[derive(Clone, Debug)]
pub struct CsvOptions {
    /// Field separator; `None` detects `,` `;` or tab from the first line.
    pub delimiter: Option<char>,
    /// Turn text that looks like numbers, booleans and ISO dates into typed values.
    pub infer_types: bool,
    /// Treat fields starting with `=` as formulas (off by default: CSV from
    /// untrusted sources should not become live formulas).
    pub formulas: bool,
}

impl Default for CsvOptions {
    fn default() -> Self {
        CsvOptions { delimiter: None, infer_types: true, formulas: false }
    }
}

fn detect(src: &str) -> char {
    let first = src.lines().next().unwrap_or("");
    let mut best = (',', 0usize);
    for d in [',', ';', '\t', '|'] {
        let mut n = 0;
        let mut q = false;
        for c in first.chars() {
            if c == '"' {
                q = !q;
            } else if c == d && !q {
                n += 1;
            }
        }
        if n > best.1 {
            best = (d, n);
        }
    }
    best.0
}

/// Parse CSV text into rows of fields.
pub fn parse_rows(src: &str, delim: char) -> Vec<Vec<String>> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = src.chars().peekable();
    let mut in_quotes = false;
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            in_quotes = true;
        } else if c == delim {
            row.push(std::mem::take(&mut field));
        } else if c == '\r' || c == '\n' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            any = false;
        } else {
            field.push(c);
        }
    }
    if any {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// What a CSV field means: a typed value plus, for dates, the format to show it.
pub(crate) fn infer(s: &str) -> (Value, Option<&'static str>) {
    let t = s.trim();
    if t.is_empty() {
        return (Value::Empty, None);
    }
    match t.to_ascii_uppercase().as_str() {
        "TRUE" => return (Value::Bool(true), None),
        "FALSE" => return (Value::Bool(false), None),
        _ => {}
    }
    if let Some(e) = XlError::parse(t) {
        return (Value::Error(e), None);
    }
    // Keep identifiers with leading zeros (zip codes, part numbers) as text.
    let digits = t.trim_start_matches(['-', '+']);
    if digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.") && !digits.starts_with("0,") {
        return (Value::Text(s.to_string()), None);
    }
    let plain = t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'));
    if plain {
        if let Ok(n) = t.parse::<f64>() {
            if n.is_finite() {
                // More than 15 significant digits would lose precision (IDs, card numbers).
                let sig = t.trim_start_matches(['-', '+']).split(['e', 'E']).next().unwrap_or("").replace('.', "");
                if sig.trim_start_matches('0').len() > 15 {
                    return (Value::Text(s.to_string()), None);
                }
                return (Value::Number(n), None);
            }
        }
    }
    // ISO dates and date-times only; locale-dependent forms stay text.
    let b = t.as_bytes();
    if b.len() >= 10 && b[4] == b'-' && b[7] == b'-' && b[..4].iter().all(u8::is_ascii_digit) {
        if let Some(n) = super::dates::parse_date(&t.replace('T', " "), false) {
            let fmt = if n.fract() != 0.0 || t.len() > 10 { "yyyy-mm-dd hh:mm:ss" } else { "yyyy-mm-dd" };
            return (Value::Number(n), Some(fmt));
        }
    }
    (Value::Text(s.to_string()), None)
}

/// Read CSV into a one-sheet workbook.
pub fn read(src: &str, sheet_name: &str, opts: &CsvOptions) -> Workbook {
    let delim = opts.delimiter.unwrap_or_else(|| detect(src));
    let mut wb = Workbook::new();
    let i = wb.add_sheet(sheet_name);
    let mut date_style = None;
    let mut datetime_style = None;
    let rows = parse_rows(src, delim);
    let mut sheet = Sheet::new(&wb.sheets[i].name);
    for (r, fields) in rows.iter().enumerate() {
        for (c, f) in fields.iter().enumerate() {
            let (r, c) = (r as u32, c as u32);
            if opts.formulas && f.starts_with('=') && f.len() > 1 {
                sheet.set_formula(r, c, f);
                continue;
            }
            let (v, fmt) = if opts.infer_types {
                infer(f)
            } else if f.is_empty() {
                (Value::Empty, None)
            } else {
                (Value::Text(f.clone()), None)
            };
            if v.is_empty() {
                continue;
            }
            let mut cell = Cell::new(v);
            if let Some(code) = fmt {
                let slot = if code.len() > 10 { &mut datetime_style } else { &mut date_style };
                let st = *slot.get_or_insert_with(|| wb.styles.intern(&StyleSpec { num_fmt: Some(code.to_string()), ..Default::default() }, 0));
                cell.style = st;
            }
            sheet.set(r, c, cell);
        }
    }
    wb.sheets[i] = sheet;
    wb
}

fn quote(s: &str, delim: char) -> String {
    if s.contains(delim) || s.contains('"') || s.contains('\n') || s.contains('\r') || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Write one sheet as CSV. With `formatted`, cells are written as displayed
/// (number formats applied); otherwise raw values are written.
pub fn write(wb: &Workbook, sheet: usize, delim: char, formatted: bool) -> String {
    let s = &wb.sheets[sheet];
    let mut out = String::new();
    let range = match s.data_range() {
        Some(r) => r,
        None => return out,
    };
    for r in 0..=range.r1 {
        let mut line = Vec::with_capacity((range.c1 + 1) as usize);
        for c in 0..=range.c1 {
            let text = match s.get(r, c) {
                None => String::new(),
                Some(cell) => {
                    if formatted {
                        wb.format_value(&cell.value, cell.style)
                    } else {
                        cell.value.to_plain()
                    }
                }
            };
            line.push(quote(&text, delim));
        }
        out.push_str(&line.join(&delim.to_string()));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_quotes() {
        let r = parse_rows("a,\"b,c\",\"d\"\"e\"\r\n1,2\n\"multi\nline\",x", ',');
        assert_eq!(r, vec![vec!["a", "b,c", "d\"e"], vec!["1", "2"], vec!["multi\nline", "x"]]);
    }

    #[test]
    fn inference() {
        let wb = read("id,zip,amount,ok,when\n1,02134,3.5,TRUE,2024-03-05\n2,10001,-1e3,false,x\n", "Data", &CsvOptions::default());
        let s = &wb.sheets[0];
        assert_eq!(s.value(1, 0), &Value::Number(1.0));
        assert_eq!(s.value(1, 1), &Value::Text("02134".into()));
        assert_eq!(s.value(1, 2), &Value::Number(3.5));
        assert_eq!(s.value(1, 3), &Value::Bool(true));
        assert_eq!(s.value(1, 4), &Value::Number(45356.0));
        assert_eq!(wb.display(0, 1, 4), "2024-03-05");
        assert_eq!(s.value(2, 2), &Value::Number(-1000.0));
        assert_eq!(s.value(2, 3), &Value::Bool(false));
        assert_eq!(s.value(2, 4), &Value::Text("x".into()));
    }

    #[test]
    fn semicolons_and_write() {
        let wb = read("a;b\n1;\"x;y\"\n", "S", &CsvOptions::default());
        assert_eq!(wb.sheets[0].value(1, 1), &Value::Text("x;y".into()));
        assert_eq!(write(&wb, 0, ',', false), "a,b\r\n1,x;y\r\n");
        assert_eq!(write(&wb, 0, ';', false), "a;b\r\n1;\"x;y\"\r\n");
    }

    #[test]
    fn long_ids_stay_text() {
        let wb = read("4111111111111111111\n", "S", &CsvOptions::default());
        assert_eq!(wb.sheets[0].value(0, 0), &Value::Text("4111111111111111111".into()));
    }
}
