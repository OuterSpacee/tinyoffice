//! A1-style cell reference helpers.

pub const MAX_ROWS: u32 = 1_048_576;
pub const MAX_COLS: u32 = 16_384;

/// 0-based column index to letters (0 -> A, 25 -> Z, 26 -> AA).
pub fn col_name(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// Letters to 0-based column index.
pub fn col_index(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 3 {
        return None;
    }
    let mut n: u32 = 0;
    for b in s.bytes() {
        let u = b.to_ascii_uppercase();
        if !u.is_ascii_uppercase() {
            return None;
        }
        n = n * 26 + (u - b'A' + 1) as u32;
    }
    if n == 0 || n > MAX_COLS {
        return None;
    }
    Some(n - 1)
}

/// `(row, col)` 0-based to `A1`.
pub fn cell_name(row: u32, col: u32) -> String {
    format!("{}{}", col_name(col), row + 1)
}

/// Parse `A1` / `$A$1` into 0-based `(row, col)`.
pub fn parse_cell(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && b[i] == b'$' {
        i += 1;
    }
    let cs = i;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    let col = col_index(&s[cs..i])?;
    if i < b.len() && b[i] == b'$' {
        i += 1;
    }
    let rs = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i != b.len() || rs == i {
        return None;
    }
    let row: u32 = s[rs..i].parse().ok()?;
    if row == 0 || row > MAX_ROWS {
        return None;
    }
    Some((row - 1, col))
}

/// A rectangular block of cells, 0-based inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Rect {
    pub r0: u32,
    pub c0: u32,
    pub r1: u32,
    pub c1: u32,
}

impl Rect {
    pub fn cell(r: u32, c: u32) -> Rect {
        Rect { r0: r, c0: c, r1: r, c1: c }
    }
    pub fn new(r0: u32, c0: u32, r1: u32, c1: u32) -> Rect {
        Rect { r0: r0.min(r1), c0: c0.min(c1), r1: r0.max(r1), c1: c0.max(c1) }
    }
    pub fn rows(&self) -> u32 {
        self.r1 - self.r0 + 1
    }
    pub fn cols(&self) -> u32 {
        self.c1 - self.c0 + 1
    }
    pub fn contains(&self, r: u32, c: u32) -> bool {
        r >= self.r0 && r <= self.r1 && c >= self.c0 && c <= self.c1
    }
    pub fn is_cell(&self) -> bool {
        self.r0 == self.r1 && self.c0 == self.c1
    }
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let r0 = self.r0.max(o.r0);
        let c0 = self.c0.max(o.c0);
        let r1 = self.r1.min(o.r1);
        let c1 = self.c1.min(o.c1);
        if r0 <= r1 && c0 <= c1 {
            Some(Rect { r0, c0, r1, c1 })
        } else {
            None
        }
    }
    pub fn name(&self) -> String {
        if self.is_cell() {
            cell_name(self.r0, self.c0)
        } else {
            format!("{}:{}", cell_name(self.r0, self.c0), cell_name(self.r1, self.c1))
        }
    }
}

/// Parse `A1`, `A1:B2`, `A:C` or `1:3` into a rectangle.
pub fn parse_rect(s: &str) -> Option<Rect> {
    let s = s.trim();
    if let Some((a, b)) = s.split_once(':') {
        if let (Some(p), Some(q)) = (parse_cell(a), parse_cell(b)) {
            return Some(Rect::new(p.0, p.1, q.0, q.1));
        }
        let strip = |x: &str| x.trim().trim_start_matches('$').to_string();
        let (a, b) = (strip(a), strip(b));
        if let (Some(c0), Some(c1)) = (col_index(&a), col_index(&b)) {
            return Some(Rect::new(0, c0, MAX_ROWS - 1, c1));
        }
        if let (Ok(r0), Ok(r1)) = (a.parse::<u32>(), b.parse::<u32>()) {
            if r0 >= 1 && r1 >= 1 && r0 <= MAX_ROWS && r1 <= MAX_ROWS {
                return Some(Rect::new(r0 - 1, 0, r1 - 1, MAX_COLS - 1));
            }
        }
        return None;
    }
    parse_cell(s).map(|(r, c)| Rect::cell(r, c))
}

/// Split `Sheet1!A1:B2` / `'My sheet'!A1` into (sheet, range). The sheet is unquoted.
pub fn split_sheet(s: &str) -> (Option<String>, &str) {
    if let Some(i) = s.rfind('!') {
        let sh = &s[..i];
        let sh = if sh.starts_with('\'') && sh.ends_with('\'') && sh.len() >= 2 {
            sh[1..sh.len() - 1].replace("''", "'")
        } else {
            sh.to_string()
        };
        (Some(sh), &s[i + 1..])
    } else {
        (None, s)
    }
}

/// Quote a sheet name for use in a formula when needed.
pub fn quote_sheet(name: &str) -> String {
    let plain = !name.is_empty()
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && !name.chars().next().is_some_and(|c| c.is_ascii_digit())
        && parse_cell(name).is_none()
        && !name.eq_ignore_ascii_case("TRUE")
        && !name.eq_ignore_ascii_case("FALSE");
    if plain {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        assert_eq!(col_name(701), "ZZ");
        assert_eq!(col_name(702), "AAA");
        assert_eq!(col_name(16383), "XFD");
        for i in [0, 1, 25, 26, 27, 700, 701, 702, 16383] {
            assert_eq!(col_index(&col_name(i)), Some(i));
        }
        assert_eq!(col_index("XFE"), None);
    }

    #[test]
    fn cells_and_rects() {
        assert_eq!(parse_cell("B3"), Some((2, 1)));
        assert_eq!(parse_cell("$B$3"), Some((2, 1)));
        assert_eq!(parse_cell("B0"), None);
        assert_eq!(parse_cell("3B"), None);
        assert_eq!(parse_rect("B2:A1"), Some(Rect::new(0, 0, 1, 1)));
        assert_eq!(parse_rect("C:A").unwrap().c1, 2);
        assert_eq!(parse_rect("2:3").unwrap().r0, 1);
        assert_eq!(split_sheet("'It''s'!A1"), (Some("It's".to_string()), "A1"));
        assert_eq!(quote_sheet("Sheet1"), "Sheet1");
        assert_eq!(quote_sheet("My Sheet"), "'My Sheet'");
        assert_eq!(quote_sheet("A1"), "'A1'");
    }
}
