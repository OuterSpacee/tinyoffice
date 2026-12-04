//! Decimal helpers that mimic Excel's 15-significant-digit arithmetic display.

/// Decimal digits of |x| rounded to `sig` significant digits.
/// Returns (digits, point) where the value is 0.d0d1d2... * 10^point.
pub fn decimal_digits(x: f64, sig: usize) -> (Vec<u8>, i32) {
    let x = x.abs();
    if x == 0.0 || !x.is_finite() {
        return (vec![0], 1);
    }
    let s = format!("{:.*e}", sig.saturating_sub(1), x);
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: Vec<u8> = mant.bytes().filter(|b| b.is_ascii_digit()).map(|b| b - b'0').collect();
    (digits, exp + 1)
}

/// Round half away from zero at `places` decimals, treating x as its
/// 15-significant-digit decimal value (so 2.675 rounds to 2.68 like Excel).
pub fn round_half_up(x: f64, places: i32) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let neg = x < 0.0;
    let (digits, point) = decimal_digits(x, 15);
    // Index of the first digit to drop.
    let keep = point + places;
    if keep < 0 {
        return 0.0;
    }
    let keep = keep as usize;
    if keep >= digits.len() {
        return x;
    }
    let mut kept: Vec<u8> = digits[..keep].to_vec();
    let round_up = digits[keep] >= 5;
    let mut point = point;
    if round_up {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, 1);
                point += 1;
                break;
            }
            i -= 1;
            if kept[i] == 9 {
                kept[i] = 0;
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    if kept.is_empty() {
        return 0.0;
    }
    let mut s = String::from("0.");
    for d in &kept {
        s.push((b'0' + d) as char);
    }
    s.push_str(&format!("e{point}"));
    let v: f64 = s.parse().unwrap_or(0.0);
    if neg {
        -v
    } else {
        v
    }
}

/// Text form of a number as Excel produces it when a number is converted to
/// text (concatenation with `&`, CSV export): up to 15 significant digits,
/// written out in full when that takes at most 20 characters (not counting
/// the sign) and in scientific notation otherwise. Measured against Excel:
/// `1E+19&""` is 10000000000000000000, `1E+20&""` is 1E+20, `1E-18&""` is
/// 0.000000000000000001 and `1.2E-18&""` is 1.2E-18.
pub fn number_to_text(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    if !x.is_finite() {
        return "#NUM!".into();
    }
    let neg = x < 0.0;
    let (mut digits, point) = decimal_digits(x, 15);
    while digits.len() > 1 && *digits.last().unwrap_or(&1) == 0 {
        digits.pop();
    }
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    let exp = point - 1;
    // Length of the plain form: digits before the point (or "0"), the point
    // and the digits after it.
    let plain_len = if point <= 0 {
        2 + (-point) as usize + digits.len()
    } else if digits.len() > point as usize {
        digits.len() + 1
    } else {
        point as usize
    };
    if plain_len > 20 {
        // Scientific: d.dddE+xx
        s.push((b'0' + digits[0]) as char);
        if digits.len() > 1 {
            s.push('.');
            for d in &digits[1..] {
                s.push((b'0' + d) as char);
            }
        }
        s.push('E');
        s.push(if exp < 0 { '-' } else { '+' });
        s.push_str(&format!("{:02}", exp.abs()));
        return s;
    }
    if point <= 0 {
        s.push_str("0.");
        for _ in 0..(-point) {
            s.push('0');
        }
        for d in &digits {
            s.push((b'0' + d) as char);
        }
    } else {
        let p = point as usize;
        for i in 0..p.max(digits.len()) {
            if i == p {
                s.push('.');
            }
            s.push((b'0' + digits.get(i).copied().unwrap_or(0)) as char);
        }
    }
    s
}

/// Parse text the way Excel coerces text to numbers in arithmetic:
/// optional sign, thousands separators, currency sign, percent, exponent,
/// parentheses for negatives.
pub fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let mut t = t.to_string();
    let mut neg = false;
    if t.starts_with('(') && t.ends_with(')') {
        neg = true;
        t = t[1..t.len() - 1].trim().to_string();
    }
    let mut pct = 0;
    while t.ends_with('%') {
        pct += 1;
        t.pop();
        t = t.trim_end().to_string();
    }
    if let Some(r) = t.strip_prefix('-') {
        neg = !neg;
        t = r.trim_start().to_string();
    } else if let Some(r) = t.strip_prefix('+') {
        t = r.trim_start().to_string();
    }
    if let Some(r) = t.strip_prefix('$') {
        t = r.trim_start().to_string();
        if let Some(r2) = t.strip_prefix('-') {
            neg = !neg;
            t = r2.to_string();
        }
    }
    if t.is_empty() {
        return None;
    }
    // Thousands separators must sit between digit groups of three before the point.
    if t.contains(',') {
        let int_end = t.find(['.', 'e', 'E']).unwrap_or(t.len());
        let int = &t[..int_end];
        let groups: Vec<&str> = int.split(',').collect();
        if groups.len() > 1
            && (groups[0].is_empty() || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3)) {
                return None;
            }
        t = format!("{}{}", int.replace(',', ""), &t[int_end..]);
    }
    let b = t.as_bytes();
    // Validate: digits [. digits] [e[+-]digits]
    let mut i = 0;
    let mut nd = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        nd += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            nd += 1;
        }
    }
    if nd == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let s0 = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if s0 == i {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    let mut v: f64 = t.parse().ok()?;
    for _ in 0..pct {
        v /= 100.0;
    }
    if neg {
        v = -v;
    }
    if v.is_finite() {
        Some(v)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding() {
        assert_eq!(round_half_up(2.675, 2), 2.68);
        assert_eq!(round_half_up(-2.675, 2), -2.68);
        assert_eq!(round_half_up(2.5, 0), 3.0);
        assert_eq!(round_half_up(-2.5, 0), -3.0);
        assert_eq!(round_half_up(1234.5678, -2), 1200.0);
        assert_eq!(round_half_up(0.0049, 2), 0.0);
        assert_eq!(round_half_up(9.995, 2), 10.0);
        assert_eq!(round_half_up(1.005, 2), 1.01);
        assert_eq!(round_half_up(5.0, -1), 10.0);
        assert_eq!(round_half_up(4.0, -1), 0.0);
    }

    #[test]
    fn to_text() {
        assert_eq!(number_to_text(1.0 / 3.0), "0.333333333333333");
        assert_eq!(number_to_text(0.1 + 0.2), "0.3");
        assert_eq!(number_to_text(123456789.0), "123456789");
        assert_eq!(number_to_text(-1.5), "-1.5");
        assert_eq!(number_to_text(0.0001), "0.0001");
        assert_eq!(number_to_text(1e21), "1E+21");
        assert_eq!(number_to_text(123456789012345.0), "123456789012345");
        // The values below were read from Excel (`=x&""`).
        assert_eq!(number_to_text(1e-11), "0.00000000001");
        assert_eq!(number_to_text(1e15), "1000000000000000");
        assert_eq!(number_to_text(2.0f64.powi(53)), "9007199254740990");
        assert_eq!(number_to_text(1e19), "10000000000000000000");
        assert_eq!(number_to_text(9.9e19), "99000000000000000000");
        assert_eq!(number_to_text(-9.9e19), "-99000000000000000000");
        assert_eq!(number_to_text(1e20), "1E+20");
        assert_eq!(number_to_text(1.5e20), "1.5E+20");
        assert_eq!(number_to_text(1.23456789012345e19), "12345678901234500000");
        assert_eq!(number_to_text(1e-18), "0.000000000000000001");
        assert_eq!(number_to_text(-1.2e-17), "-0.000000000000000012");
        assert_eq!(number_to_text(1.2e-18), "1.2E-18");
        assert_eq!(number_to_text(1e-19), "1E-19");
        assert_eq!(number_to_text(1.23456789e-10), "0.000000000123456789");
        assert_eq!(number_to_text(1.234567890123e-6), "0.000001234567890123");
        assert_eq!(number_to_text(1.2345678901234e-6), "1.2345678901234E-06");
        assert_eq!(number_to_text(1.0 / 3e9), "3.33333333333333E-10");
        assert_eq!(number_to_text(1.0 / 7e3), "0.000142857142857143");
        assert_eq!(number_to_text(1.0 / 7e4), "1.42857142857143E-05");
        assert_eq!(number_to_text(1e19 / 7.0), "1428571428571430000");
    }

    #[test]
    fn parse() {
        assert_eq!(parse_number("1,234.5"), Some(1234.5));
        assert_eq!(parse_number(" -3 "), Some(-3.0));
        assert_eq!(parse_number("50%"), Some(0.5));
        assert_eq!(parse_number("$1,000"), Some(1000.0));
        assert_eq!(parse_number("(12)"), Some(-12.0));
        assert_eq!(parse_number("1e3"), Some(1000.0));
        assert_eq!(parse_number(".5"), Some(0.5));
        assert_eq!(parse_number("1,23"), None);
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("1e"), None);
        assert_eq!(parse_number("--1"), None);
    }
}
