//! Excel number format codes (`#,##0.00`, `0%`, `yyyy-mm-dd`, `[Red]...`).
//!
//! Supports up to four sections (positive;negative;zero;text), conditions,
//! colours, literal text, escapes, digit placeholders `0 # ?`, thousands
//! separators and scaling, percent, scientific notation, fractions, the
//! date/time codes, elapsed time `[h]`, AM/PM and the General format.

use super::dates;
use super::num::{decimal_digits, number_to_text, round_half_up};

/// Built-in format codes by numFmtId (en-US).
pub fn builtin(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "\"$\"#,##0_);(\"$\"#,##0)",
        6 => "\"$\"#,##0_);[Red](\"$\"#,##0)",
        7 => "\"$\"#,##0.00_);(\"$\"#,##0.00)",
        8 => "\"$\"#,##0.00_);[Red](\"$\"#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0 ;(#,##0)",
        38 => "#,##0 ;[Red](#,##0)",
        39 => "#,##0.00;(#,##0.00)",
        40 => "#,##0.00;[Red](#,##0.00)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mmss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Lit(String),
    Zero,
    Hash,
    Q,
    Point,
    Comma,
    Percent,
    Exp(bool),
    At,
    Slash,
    General,
    Year(u8),
    Month(u8),
    Minute(u8),
    Day(u8),
    Hour(u8),
    Second(u8),
    SubSec(u8),
    AmPm(bool),
    ElapsedH(u8),
    ElapsedM(u8),
    ElapsedS(u8),
}

#[derive(Clone, Debug, PartialEq, Copy)]
enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

#[derive(Clone, Debug)]
struct Section {
    toks: Vec<Tok>,
    cond: Option<(Cmp, f64)>,
    color: Option<String>,
    is_date: bool,
    has_text: bool,
}

/// A parsed number format.
#[derive(Clone, Debug)]
pub struct NumFmt {
    sections: Vec<Section>,
}

/// Result of formatting: the text plus an optional colour name from the code.
#[derive(Clone, Debug, PartialEq)]
pub struct Formatted {
    pub text: String,
    pub color: Option<String>,
}

fn tokenize(code: &str) -> Vec<Section> {
    let mut sections = Vec::new();
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    let mut cur = Section { toks: Vec::new(), cond: None, color: None, is_date: false, has_text: false };
    let push_lit = |toks: &mut Vec<Tok>, s: &str| {
        if let Some(Tok::Lit(l)) = toks.last_mut() {
            l.push_str(s);
        } else {
            toks.push(Tok::Lit(s.to_string()));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let lc = c.to_ascii_lowercase();
        match c {
            ';' => {
                sections.push(cur);
                cur = Section { toks: Vec::new(), cond: None, color: None, is_date: false, has_text: false };
                i += 1;
            }
            '"' => {
                let mut j = i + 1;
                let mut s = String::new();
                while j < chars.len() && chars[j] != '"' {
                    s.push(chars[j]);
                    j += 1;
                }
                push_lit(&mut cur.toks, &s);
                i = j + 1;
            }
            '\\' => {
                if i + 1 < chars.len() {
                    push_lit(&mut cur.toks, &chars[i + 1].to_string());
                }
                i += 2;
            }
            '_' => {
                push_lit(&mut cur.toks, " ");
                i += 2;
            }
            '*' => {
                i += 2; // fill character: no column width here, ignore
            }
            '[' => {
                let mut j = i + 1;
                let mut s = String::new();
                while j < chars.len() && chars[j] != ']' {
                    s.push(chars[j]);
                    j += 1;
                }
                i = j + 1;
                let l = s.to_ascii_lowercase();
                if let Some(rest) = s.strip_prefix('$') {
                    // [$€-407] currency/locale: the text before '-' is a literal.
                    let sym = rest.split('-').next().unwrap_or("");
                    push_lit(&mut cur.toks, sym);
                } else if !l.is_empty() && l.chars().all(|c| c == 'h') {
                    cur.toks.push(Tok::ElapsedH(l.len() as u8));
                    cur.is_date = true;
                } else if !l.is_empty() && l.chars().all(|c| c == 'm') {
                    cur.toks.push(Tok::ElapsedM(l.len() as u8));
                    cur.is_date = true;
                } else if !l.is_empty() && l.chars().all(|c| c == 's') {
                    cur.toks.push(Tok::ElapsedS(l.len() as u8));
                    cur.is_date = true;
                } else if let Some(cond) = parse_cond(&s) {
                    cur.cond = Some(cond);
                } else if [
                    "black", "white", "red", "green", "blue", "yellow", "magenta", "cyan",
                ]
                .contains(&l.as_str())
                    || l.starts_with("color")
                {
                    cur.color = Some(s.clone());
                }
                // DBNum, locale ids and other modifiers are ignored.
            }
            '0' => {
                cur.toks.push(Tok::Zero);
                i += 1;
            }
            '#' => {
                cur.toks.push(Tok::Hash);
                i += 1;
            }
            '?' => {
                cur.toks.push(Tok::Q);
                i += 1;
            }
            '.' => {
                // ".0" after seconds is sub-second precision.
                let after_sec = cur.toks.iter().rev().find(|t| !matches!(t, Tok::Lit(_))).is_some_and(|t| matches!(t, Tok::Second(_) | Tok::ElapsedS(_)));
                if after_sec && i + 1 < chars.len() && chars[i + 1] == '0' {
                    let mut j = i + 1;
                    while j < chars.len() && chars[j] == '0' {
                        j += 1;
                    }
                    cur.toks.push(Tok::SubSec((j - i - 1) as u8));
                    i = j;
                } else {
                    cur.toks.push(Tok::Point);
                    i += 1;
                }
            }
            ',' => {
                cur.toks.push(Tok::Comma);
                i += 1;
            }
            '%' => {
                cur.toks.push(Tok::Percent);
                i += 1;
            }
            '@' => {
                cur.toks.push(Tok::At);
                cur.has_text = true;
                i += 1;
            }
            '/' => {
                cur.toks.push(Tok::Slash);
                i += 1;
            }
            'E' | 'e' if i + 1 < chars.len() && (chars[i + 1] == '+' || chars[i + 1] == '-') => {
                cur.toks.push(Tok::Exp(chars[i + 1] == '+'));
                i += 2;
            }
            _ if lc == 'g' && code[byte_index(code, i)..].to_ascii_lowercase().starts_with("general") => {
                cur.toks.push(Tok::General);
                i += 7;
            }
            _ if lc == 'a' && starts_with_ci(&chars[i..], "am/pm") => {
                cur.toks.push(Tok::AmPm(true));
                cur.is_date = true;
                i += 5;
            }
            _ if lc == 'a' && starts_with_ci(&chars[i..], "a/p") => {
                cur.toks.push(Tok::AmPm(false));
                cur.is_date = true;
                i += 3;
            }
            _ if matches!(lc, 'y' | 'm' | 'd' | 'h' | 's') => {
                let mut j = i;
                while j < chars.len() && chars[j].to_ascii_lowercase() == lc {
                    j += 1;
                }
                let n = (j - i) as u8;
                cur.is_date = true;
                cur.toks.push(match lc {
                    'y' => Tok::Year(n),
                    'm' => Tok::Month(n),
                    'd' => Tok::Day(n),
                    'h' => Tok::Hour(n),
                    _ => Tok::Second(n),
                });
                i = j;
            }
            _ => {
                push_lit(&mut cur.toks, &c.to_string());
                i += 1;
            }
        }
    }
    sections.push(cur);
    // Resolve m/mm as minutes when after an hour or before a second.
    for s in sections.iter_mut() {
        let n = s.toks.len();
        for k in 0..n {
            if let Tok::Month(len) = s.toks[k] {
                if len > 2 {
                    continue;
                }
                let prev = s.toks[..k].iter().rev().find(|t| !matches!(t, Tok::Lit(_)));
                let next = s.toks[k + 1..].iter().find(|t| !matches!(t, Tok::Lit(_)));
                let after_hour = matches!(prev, Some(Tok::Hour(_)) | Some(Tok::ElapsedH(_)));
                let before_sec = matches!(next, Some(Tok::Second(_)) | Some(Tok::ElapsedS(_)));
                if after_hour || before_sec {
                    s.toks[k] = Tok::Minute(len);
                }
            }
        }
    }
    sections
}

fn byte_index(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map(|(b, _)| b).unwrap_or(s.len())
}

fn starts_with_ci(chars: &[char], pat: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    chars.len() >= p.len() && chars.iter().zip(p.iter()).all(|(a, b)| a.to_ascii_lowercase() == *b)
}

fn parse_cond(s: &str) -> Option<(Cmp, f64)> {
    let (op, rest) = if let Some(r) = s.strip_prefix("<=") {
        (Cmp::Le, r)
    } else if let Some(r) = s.strip_prefix(">=") {
        (Cmp::Ge, r)
    } else if let Some(r) = s.strip_prefix("<>") {
        (Cmp::Ne, r)
    } else if let Some(r) = s.strip_prefix('<') {
        (Cmp::Lt, r)
    } else if let Some(r) = s.strip_prefix('>') {
        (Cmp::Gt, r)
    } else {
        let r = s.strip_prefix('=')?;
        (Cmp::Eq, r)
    };
    rest.trim().parse::<f64>().ok().map(|v| (op, v))
}

fn test_cond(c: (Cmp, f64), x: f64) -> bool {
    match c.0 {
        Cmp::Lt => x < c.1,
        Cmp::Le => x <= c.1,
        Cmp::Gt => x > c.1,
        Cmp::Ge => x >= c.1,
        Cmp::Eq => x == c.1,
        Cmp::Ne => x != c.1,
    }
}

impl NumFmt {
    pub fn parse(code: &str) -> NumFmt {
        NumFmt { sections: tokenize(code) }
    }

    /// Whether the (first section of the) format displays dates or times.
    pub fn is_date(&self) -> bool {
        self.sections.first().is_some_and(|s| s.is_date)
    }

    pub fn is_text(&self) -> bool {
        self.sections.len() == 1 && self.sections[0].has_text
    }

    /// Format a number.
    pub fn format(&self, x: f64, date1904: bool) -> Formatted {
        let secs = &self.sections;
        // Text-only section never applies to numbers.
        let numeric: Vec<&Section> = secs.iter().filter(|s| !(s.has_text && !s.toks.iter().any(is_num_tok))).collect();
        let numeric: Vec<&Section> = if numeric.is_empty() { secs.iter().take(1).collect() } else { numeric };
        let has_conds = numeric.iter().any(|s| s.cond.is_some());
        let (sec, val, show_minus) = if has_conds {
            // Explicit conditions: the first two sections carry them, a third is the fallback.
            let mut chosen = None;
            for s in numeric.iter().take(2) {
                if let Some(c) = s.cond {
                    if test_cond(c, x) {
                        chosen = Some(*s);
                        break;
                    }
                }
            }
            match chosen {
                Some(s) => (s, x.abs(), x < 0.0),
                None => {
                    let s = if numeric.len() > 2 { numeric[2] } else if numeric.len() == 2 && numeric[1].cond.is_none() { numeric[1] } else { numeric[0] };
                    (s, x.abs(), x < 0.0)
                }
            }
        } else {
            match numeric.len() {
                1 => (numeric[0], x.abs(), x < 0.0),
                2 => {
                    if x < 0.0 {
                        (numeric[1], x.abs(), false)
                    } else {
                        (numeric[0], x, false)
                    }
                }
                _ => {
                    if x > 0.0 {
                        (numeric[0], x, false)
                    } else if x < 0.0 {
                        (numeric[1], x.abs(), false)
                    } else {
                        (numeric[2], 0.0, false)
                    }
                }
            }
        };
        let text = if sec.is_date {
            format_date(sec, if show_minus { -val } else { val }, date1904)
        } else {
            let (t, all_zero) = format_number(sec, val);
            // A lone minus is not shown when the number rounds to zero.
            if show_minus && !all_zero {
                format!("-{t}")
            } else {
                t
            }
        };
        Formatted { text, color: sec.color.clone() }
    }

    /// Format text with the text section (4th, or a sole section containing @).
    pub fn format_text(&self, s: &str) -> Formatted {
        let sec = if self.sections.len() >= 4 {
            Some(&self.sections[3])
        } else {
            self.sections.iter().find(|x| x.has_text)
        };
        match sec {
            Some(sec) => {
                let mut out = String::new();
                for t in &sec.toks {
                    match t {
                        Tok::Lit(l) => out.push_str(l),
                        Tok::At => out.push_str(s),
                        _ => {}
                    }
                }
                Formatted { text: out, color: sec.color.clone() }
            }
            None => Formatted { text: s.to_string(), color: None },
        }
    }
}

fn is_num_tok(t: &Tok) -> bool {
    !matches!(t, Tok::Lit(_) | Tok::At)
}

/// Excel's General format as shown in a cell of standard width: at most 11
/// characters, switching to scientific notation for large/small magnitudes.
pub fn general(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    if !x.is_finite() {
        return "#NUM!".into();
    }
    let ax = x.abs();
    let neg = x < 0.0;
    let width = if neg { 10 } else { 11 };
    if (1e-9..1e11).contains(&ax) {
        // Find the most decimals that fit.
        for dec in (0..=10).rev() {
            let r = round_half_up(ax, dec);
            let s = trim_zeros(format!("{:.*}", dec as usize, r));
            if s.len() <= width {
                if s == "0" {
                    break;
                }
                return if neg { format!("-{s}") } else { s };
            }
        }
    }
    // Scientific with as many mantissa digits as fit (at most 5 decimals).
    for dec in (0..=5).rev() {
        let s = sci(ax, dec, true);
        if s.len() <= width || dec == 0 {
            return if neg { format!("-{s}") } else { s };
        }
    }
    number_to_text(x)
}

fn trim_zeros(s: String) -> String {
    if s.contains('.') {
        let t = s.trim_end_matches('0').trim_end_matches('.');
        t.to_string()
    } else {
        s
    }
}

fn sci(ax: f64, dec: usize, trim: bool) -> String {
    let (digits, point) = decimal_digits(ax, dec + 1);
    let exp = point - 1;
    let mut m = String::new();
    m.push((b'0' + digits[0]) as char);
    if dec > 0 {
        m.push('.');
        for d in digits.iter().skip(1).take(dec) {
            m.push((b'0' + d) as char);
        }
    }
    if trim {
        m = trim_zeros(m);
    }
    format!("{m}E{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
}

/// Returns the formatted text and whether every displayed digit is zero.
fn format_number(sec: &Section, x: f64) -> (String, bool) {
    let toks = &sec.toks;
    if toks.iter().any(|t| matches!(t, Tok::General)) {
        let mut out = String::new();
        for t in toks {
            match t {
                Tok::General => out.push_str(&general(x)),
                Tok::Lit(l) => out.push_str(l),
                _ => {}
            }
        }
        return (out, x == 0.0);
    }
    if !toks.iter().any(|t| matches!(t, Tok::Zero | Tok::Hash | Tok::Q)) {
        // Literal-only section, e.g. "-" or "zero".
        let mut out = String::new();
        for t in toks {
            if let Tok::Lit(l) = t {
                out.push_str(l);
            } else if let Tok::Percent = t {
                out.push('%');
            }
        }
        return (out, true);
    }
    if let Some(slash) = toks.iter().position(|t| matches!(t, Tok::Slash)) {
        if toks[..slash].iter().any(|t| matches!(t, Tok::Zero | Tok::Hash | Tok::Q)) {
            return format_fraction(toks, slash, x);
        }
    }
    let mut x = x;
    let pct = toks.iter().filter(|t| matches!(t, Tok::Percent)).count();
    for _ in 0..pct {
        x *= 100.0;
    }
    let exp_pos = toks.iter().position(|t| matches!(t, Tok::Exp(_)));
    let num_end = exp_pos.unwrap_or(toks.len());
    let point = toks[..num_end].iter().position(|t| matches!(t, Tok::Point));
    let int_end = point.unwrap_or(num_end);
    let is_ph = |t: &Tok| matches!(t, Tok::Zero | Tok::Hash | Tok::Q);
    // Thousands scaling: commas directly after the last integer placeholder.
    let last_int_ph = toks[..int_end].iter().rposition(is_ph);
    // Thousands scaling: commas directly after an integer placeholder at the
    // point ("0,.0") or after the last placeholder of the number ("0.0,,").
    let mut scale = 0;
    let count_commas = |from: usize, to: usize| toks[from..to].iter().take_while(|t| matches!(t, Tok::Comma)).count();
    if let Some(lp) = last_int_ph {
        let n = count_commas(lp + 1, int_end);
        if point.is_none() || lp + 1 + n == int_end {
            scale += n;
        }
    }
    if point.is_some() {
        if let Some(lp) = toks[..num_end].iter().rposition(is_ph) {
            if lp > int_end {
                scale += count_commas(lp + 1, num_end);
            }
        }
    }
    let grouping = match last_int_ph {
        Some(lp) => {
            let first = toks[..int_end].iter().position(is_ph).unwrap_or(0);
            toks[first..lp].iter().any(|t| matches!(t, Tok::Comma))
        }
        None => false,
    };
    for _ in 0..scale {
        x /= 1000.0;
    }
    let int_ph: Vec<&Tok> = toks[..int_end].iter().filter(|t| is_ph(t)).collect();
    let frac_ph: Vec<&Tok> = match point {
        Some(p) => toks[p + 1..num_end].iter().filter(|t| is_ph(t)).collect(),
        None => Vec::new(),
    };
    let ndec = frac_ph.len();
    let mut exponent = 0i32;
    if exp_pos.is_some()
        && x != 0.0 {
            // Mantissa digits before the point determine the exponent step.
            let step = int_ph.len().max(1) as i32;
            let e = x.abs().log10().floor() as i32;
            exponent = if step > 1 { e.div_euclid(step) * step } else { e - (int_ph.len() as i32 - 1).max(0) };
            x /= 10f64.powi(exponent);
            let r = round_half_up(x, ndec as i32);
            if r >= 10f64.powi(int_ph.len().max(1) as i32) {
                x = r / 10f64.powi(step);
                exponent += step;
            }
        }
    let r = round_half_up(x, ndec as i32);
    let all_zero = r == 0.0;
    let s = format!("{:.*}", ndec, r);
    let (int_digits, frac_digits) = match s.split_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (s.clone(), String::new()),
    };
    let int_digits = if int_digits == "0" { String::new() } else { int_digits };

    // Integer part: fill placeholders right to left.
    let int_toks: Vec<&Tok> = toks[..int_end].iter().collect();
    let digits: Vec<char> = int_digits.chars().collect();
    let mut di = digits.len() as isize - 1;
    let n_ph = int_ph.len();
    let mut ph_seen = 0;
    let mut pieces: Vec<String> = vec![String::new(); int_toks.len()];
    for (k, t) in int_toks.iter().enumerate().rev() {
        match t {
            Tok::Zero | Tok::Hash | Tok::Q => {
                ph_seen += 1;
                let mut piece = String::new();
                if ph_seen == n_ph {
                    // Leftmost placeholder takes all remaining digits.
                    let mut rest = String::new();
                    while di >= 0 {
                        rest.insert(0, digits[di as usize]);
                        di -= 1;
                    }
                    if rest.is_empty() {
                        match t {
                            Tok::Zero => rest.push('0'),
                            Tok::Q => rest.push(' '),
                            _ => {}
                        }
                    }
                    piece = rest;
                } else if di >= 0 {
                    piece.push(digits[di as usize]);
                    di -= 1;
                } else {
                    match t {
                        Tok::Zero => piece.push('0'),
                        Tok::Q => piece.push(' '),
                        _ => {}
                    }
                }
                pieces[k] = piece;
            }
            Tok::Lit(l) => pieces[k] = l.clone(),
            Tok::Percent => pieces[k] = "%".into(),
            _ => {}
        }
    }
    let mut int_str: String = pieces.concat();
    if grouping {
        int_str = group_thousands(&pieces, &int_toks);
    }
    // Fraction part.
    let mut out = int_str;
    if let Some(p) = point {
        out.push('.');
        let fd: Vec<char> = frac_digits.chars().collect();
        // Trailing optional placeholders drop zeros.
        let mut keep = fd.len();
        for (i, t) in frac_ph.iter().enumerate().rev() {
            if i < fd.len() && fd[i] == '0' && matches!(t, Tok::Hash | Tok::Q) && i + 1 == keep {
                keep = i;
            } else {
                break;
            }
        }
        let mut fi = 0;
        for t in &toks[p + 1..num_end] {
            match t {
                Tok::Zero | Tok::Hash | Tok::Q => {
                    if fi < keep {
                        out.push(fd[fi]);
                    } else if matches!(t, Tok::Q) {
                        out.push(' ');
                    }
                    fi += 1;
                }
                Tok::Lit(l) => out.push_str(l),
                Tok::Percent => out.push('%'),
                _ => {}
            }
        }
    }
    if let Some(ep) = exp_pos {
        let plus = matches!(toks[ep], Tok::Exp(true));
        out.push('E');
        if exponent < 0 {
            out.push('-');
        } else if plus {
            out.push('+');
        }
        let exp_digits = toks[ep + 1..].iter().filter(|t| is_ph(t)).count().max(1);
        out.push_str(&format!("{:0width$}", exponent.abs(), width = exp_digits));
        for t in &toks[ep + 1..] {
            match t {
                Tok::Lit(l) => out.push_str(l),
                Tok::Percent => out.push('%'),
                _ => {}
            }
        }
    }
    (out, all_zero)
}

/// Rebuild the integer part with thousands separators between digit groups.
fn group_thousands(pieces: &[String], toks: &[&Tok]) -> String {
    // Collect the digit string produced by placeholders, group it, and keep
    // literals before the first / after the last placeholder in place.
    let first = toks.iter().position(|t| matches!(t, Tok::Zero | Tok::Hash | Tok::Q)).unwrap_or(0);
    let last = toks.iter().rposition(|t| matches!(t, Tok::Zero | Tok::Hash | Tok::Q)).unwrap_or(0);
    let mut digits = String::new();
    for k in first..=last {
        if matches!(toks[k], Tok::Zero | Tok::Hash | Tok::Q) {
            digits.push_str(&pieces[k]);
        }
    }
    let lead_spaces = digits.len() - digits.trim_start().len();
    let core = digits.trim_start().to_string();
    let chars: Vec<char> = core.chars().collect();
    let mut grouped = String::new();
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && (chars.len() - i) % 3 == 0 && c.is_ascii_digit() && chars[i - 1].is_ascii_digit() {
            grouped.push(',');
        }
        grouped.push(*c);
    }
    let mut out = String::new();
    for p in &pieces[..first] {
        out.push_str(p);
    }
    out.push_str(&" ".repeat(lead_spaces));
    out.push_str(&grouped);
    for (k, p) in pieces.iter().enumerate().skip(last + 1) {
        if !matches!(toks[k], Tok::Comma) {
            out.push_str(p);
        }
    }
    out
}

fn format_fraction(toks: &[Tok], slash: usize, x: f64) -> (String, bool) {
    // Layout: [int placeholders] [lit] num placeholders / den placeholders-or-digits
    let is_ph = |t: &Tok| matches!(t, Tok::Zero | Tok::Hash | Tok::Q);
    // Numerator placeholders: the run of placeholders right before the slash.
    let mut ns = slash;
    while ns > 0 && (is_ph(&toks[ns - 1])) {
        ns -= 1;
    }
    let has_int = toks[..ns].iter().any(is_ph);
    let den_toks = &toks[slash + 1..];
    let den_digits: String = den_toks.iter().filter_map(|t| if let Tok::Lit(l) = t { Some(l.clone()) } else { None }).collect::<String>();
    let fixed_den: Option<u64> = den_digits.trim().parse().ok().filter(|_| !den_toks.iter().any(is_ph));
    let max_den_digits = den_toks.iter().filter(|t| is_ph(t)).count().max(1) as u32;
    let int_part = if has_int { x.trunc() } else { 0.0 };
    // The denominator comes from the fractional part, also without a
    // whole-number part in the format (1.5 as "?/?" is 3/2).
    let frac = x - x.trunc();
    let (num, den) = match fixed_den {
        Some(d) if d > 0 => (((frac * d as f64).round()) as u64, d),
        _ => best_fraction(frac, 10u64.pow(max_den_digits) - 1),
    };
    let (mut int_part, mut num, den) = (int_part as u64, num, den);
    if has_int && num == den && den != 0 {
        int_part += 1;
        num = 0;
    }
    // The layout below was read from Excel (TEXT with these formats):
    //   "# ?/?":   0.5 -> " 1/2", 1.5 -> "1 1/2", 2 -> "2    ", 0 -> "0    "
    //   "# ??/??": 0.25 -> "  1/4 ", 3.25 -> "3  1/4 ", 2 -> "2      "
    //   "0 ?/?":   0.5 -> "0 1/2";  "# 0/0": 0.5 -> "1/2", 2.5 -> "2 1/2"
    //   "?/?":     1.5 -> "3/2"
    // `?` keeps its width with spaces, so columns of fractions line up.
    let lits = |ts: &[Tok]| -> String { ts.iter().filter_map(|t| if let Tok::Lit(l) = t { Some(l.as_str()) } else { None }).collect() };
    let pad = |text: String, ph: &[&Tok], left: bool| -> String {
        let fill = match ph.first() {
            Some(Tok::Q) => ' ',
            Some(Tok::Zero) => '0',
            _ => return text,
        };
        let n = ph.len().saturating_sub(text.chars().count());
        let padding: String = std::iter::repeat(fill).take(n).collect();
        if left && fill == ' ' {
            text + &padding
        } else {
            padding + &text
        }
    };
    let int_end = toks[..ns].iter().rposition(is_ph).map_or(0, |i| i + 1);
    let lead_end = toks.iter().position(is_ph).unwrap_or(0).min(int_end);
    let num_ph: Vec<&Tok> = toks[ns..slash].iter().collect();
    let den_ph: Vec<&Tok> = den_toks.iter().filter(|t| is_ph(t)).collect();
    let aligned = num_ph.iter().any(|t| matches!(t, Tok::Q));
    let sep = lits(&toks[int_end..ns]);
    let mut out = lits(&toks[..lead_end]);
    if has_int {
        let int_text = if int_part > 0 || num == 0 || toks[..int_end].iter().any(|t| matches!(t, Tok::Zero)) { int_part.to_string() } else { String::new() };
        let den_text = match fixed_den {
            Some(_) => den_digits.trim().to_string(),
            None => pad(den.to_string(), &den_ph, true),
        };
        if num != 0 {
            let has_int_text = !int_text.is_empty();
            out.push_str(&int_text);
            if has_int_text || aligned {
                out.push_str(&sep);
            }
            out.push_str(&pad(num.to_string(), &num_ph, false));
            out.push('/');
            out.push_str(&den_text);
        } else {
            out.push_str(&int_text);
            if aligned {
                // No fraction: its place stays empty.
                let width = sep.chars().count() + num_ph.len() + 1 + den_text.chars().count().max(den_ph.len());
                out.extend(std::iter::repeat(' ').take(width));
            }
        }
    } else {
        // No whole-number part in the format: an improper fraction.
        let total = (x * den as f64).round() as u64;
        out.push_str(&pad(total.to_string(), &num_ph, false));
        out.push('/');
        out.push_str(&match fixed_den {
            Some(_) => den_digits.trim().to_string(),
            None => pad(den.to_string(), &den_ph, true),
        });
    }
    (out, x == 0.0)
}

/// Best rational approximation with denominator <= max_den (Stern-Brocot).
fn best_fraction(x: f64, max_den: u64) -> (u64, u64) {
    if x <= 0.0 {
        return (0, 1);
    }
    let (mut a, mut b, mut c, mut d) = (0u64, 1u64, 1u64, 1u64);
    let mut best = (0u64, 1u64);
    let mut best_err = x;
    while b <= max_den && d <= max_den {
        let med_n = a + c;
        let med_d = b + d;
        if med_d > max_den {
            break;
        }
        let m = med_n as f64 / med_d as f64;
        let err = (m - x).abs();
        if err < best_err {
            best_err = err;
            best = (med_n, med_d);
        }
        if (m - x).abs() < 1e-12 {
            break;
        }
        if x > m {
            a = med_n;
            b = med_d;
        } else {
            c = med_n;
            d = med_d;
        }
    }
    for (n, dd) in [(a, b), (c, d)] {
        if dd <= max_den && dd > 0 {
            let err = (n as f64 / dd as f64 - x).abs();
            if err < best_err {
                best_err = err;
                best = (n, dd);
            }
        }
    }
    best
}

fn format_date(sec: &Section, x: f64, date1904: bool) -> String {
    if x < 0.0 {
        return "#".repeat(11);
    }
    // Sub-second precision determines rounding.
    let subsec = sec.toks.iter().find_map(|t| if let Tok::SubSec(n) = t { Some(*n as i32) } else { None }).unwrap_or(0);
    let unit = 86_400.0 * 10f64.powi(subsec);
    let rounded = (x * unit).round() / unit;
    let (y, mo, d) = match dates::from_serial(rounded, date1904) {
        Some(v) => v,
        None => return "#".repeat(11),
    };
    let total_ms = (rounded * 86_400_000.0).round() as i64;
    let day_ms = total_ms.rem_euclid(86_400_000);
    let h = (day_ms / 3_600_000) as u32;
    let mi = ((day_ms / 60_000) % 60) as u32;
    let s = ((day_ms / 1000) % 60) as u32;
    let frac_ms = (day_ms % 1000) as u32;
    let has_ampm = sec.toks.iter().any(|t| matches!(t, Tok::AmPm(_)));
    let weekday = if date1904 {
        ((rounded.floor() as i64 + 5).rem_euclid(7)) as u32
    } else {
        ((rounded.floor() as i64 + 6).rem_euclid(7)) as u32
    };
    let mut out = String::new();
    for t in &sec.toks {
        match t {
            Tok::Lit(l) => out.push_str(l),
            Tok::Year(n) => {
                if *n <= 2 {
                    out.push_str(&format!("{:02}", y.rem_euclid(100)));
                } else {
                    out.push_str(&format!("{:04}", y));
                }
            }
            Tok::Month(n) => match n {
                1 => out.push_str(&mo.to_string()),
                2 => out.push_str(&format!("{:02}", mo)),
                3 => out.push_str(&dates::month_name(mo)[..3]),
                5 => out.push_str(&dates::month_name(mo)[..1]),
                _ => out.push_str(dates::month_name(mo)),
            },
            Tok::Minute(n) => {
                if *n == 1 {
                    out.push_str(&mi.to_string())
                } else {
                    out.push_str(&format!("{:02}", mi))
                }
            }
            Tok::Day(n) => match n {
                1 => out.push_str(&d.to_string()),
                2 => out.push_str(&format!("{:02}", d)),
                3 => out.push_str(&dates::day_name(weekday)[..3]),
                _ => out.push_str(dates::day_name(weekday)),
            },
            Tok::Hour(n) => {
                let hh = if has_ampm {
                    let v = h % 12;
                    if v == 0 {
                        12
                    } else {
                        v
                    }
                } else {
                    h
                };
                if *n == 1 {
                    out.push_str(&hh.to_string())
                } else {
                    out.push_str(&format!("{:02}", hh))
                }
            }
            Tok::Second(n) => {
                if *n == 1 {
                    out.push_str(&s.to_string())
                } else {
                    out.push_str(&format!("{:02}", s))
                }
            }
            Tok::SubSec(n) => {
                let v = format!("{:03}", frac_ms);
                out.push('.');
                out.push_str(&v[..(*n as usize).min(3)]);
            }
            Tok::AmPm(full) => {
                let pm = h >= 12;
                out.push_str(match (full, pm) {
                    (true, false) => "AM",
                    (true, true) => "PM",
                    (false, false) => "A",
                    (false, true) => "P",
                });
            }
            Tok::ElapsedH(n) => out.push_str(&format!("{:0w$}", total_ms / 3_600_000, w = *n as usize)),
            Tok::ElapsedM(n) => {
                let has_h = sec.toks.iter().any(|t| matches!(t, Tok::ElapsedH(_)));
                let v = if has_h { mi as i64 } else { total_ms / 60_000 };
                out.push_str(&format!("{:0w$}", v, w = *n as usize))
            }
            Tok::ElapsedS(n) => {
                let has_hm = sec.toks.iter().any(|t| matches!(t, Tok::ElapsedH(_) | Tok::ElapsedM(_)));
                let v = if has_hm { s as i64 } else { total_ms / 1000 };
                out.push_str(&format!("{:0w$}", v, w = *n as usize))
            }
            Tok::Point => out.push('.'),
            Tok::Comma => out.push(','),
            Tok::Slash => out.push('/'),
            Tok::Zero => out.push('0'),
            Tok::Percent => out.push('%'),
            _ => {}
        }
    }
    out
}

thread_local! {
    static CACHE: std::cell::RefCell<std::collections::HashMap<String, std::rc::Rc<NumFmt>>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// A parsed format, reused across calls (formatting a column of cells
/// parses its format once).
pub fn cached(code: &str) -> std::rc::Rc<NumFmt> {
    CACHE.with(|c| {
        let mut m = c.borrow_mut();
        if let Some(f) = m.get(code) {
            return f.clone();
        }
        if m.len() > 512 {
            m.clear();
        }
        let f = std::rc::Rc::new(NumFmt::parse(code));
        m.insert(code.to_string(), f.clone());
        f
    })
}

/// Convenience: format a number with a code.
pub fn format(code: &str, x: f64, date1904: bool) -> String {
    NumFmt::parse(code).format(x, date1904).text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(code: &str, x: f64) -> String {
        format(code, x, false)
    }

    #[test]
    fn numbers() {
        assert_eq!(f("0.00", 1.23456), "1.23");
        assert_eq!(f("0.00", 2.675), "2.68");
        assert_eq!(f("#,##0", 1234567.89), "1,234,568");
        assert_eq!(f("#,##0.00", -1234.5), "-1,234.50");
        assert_eq!(f("0%", 0.256), "26%");
        assert_eq!(f("0.0%", 0.256), "25.6%");
        assert_eq!(f("000", 7.0), "007");
        assert_eq!(f("#.##", 3.1), "3.1");
        assert_eq!(f("#.##", 3.0), "3.");
        assert_eq!(f("0.###", 1.5), "1.5");
        assert_eq!(f("#,##0,", 1234567.0), "1,235");
        assert_eq!(f("0.0,,\"M\"", 1234567.0), "1.2M");
        assert_eq!(f("\"$\"#,##0.00", 1234.5), "$1,234.50");
        assert_eq!(f("[$€-407] #,##0.00", 5.0), "€ 5.00");
        assert_eq!(f("0.00E+00", 12345.0), "1.23E+04");
        assert_eq!(f("0.00E+00", 0.000123), "1.23E-04");
        assert_eq!(f("##0.0E+0", 12345.0), "12.3E+3");
        assert_eq!(f("0", -0.4), "0");
        assert_eq!(f("0", -0.6), "-1");
        assert_eq!(f("General", 1234.5), "1234.5");
    }

    #[test]
    fn sections() {
        assert_eq!(f("#,##0.00;(#,##0.00)", -5.0), "(5.00)");
        assert_eq!(f("#,##0.00;(#,##0.00);\"-\"", 0.0), "-");
        assert_eq!(f("0;-0;\"zero\"", 0.0), "zero");
        assert_eq!(f("[>100]\"big\";[<=100]\"small\"", 150.0), "big");
        assert_eq!(f("[>100]\"big\";[<=100]\"small\"", 50.0), "small");
        let n = NumFmt::parse("[Red]0.00;[Blue]-0.00");
        assert_eq!(n.format(-1.0, false).color.as_deref(), Some("Blue"));
        assert_eq!(n.format(-1.0, false).text, "-1.00");
        assert_eq!(NumFmt::parse("0;0;0;\"Text: \"@").format_text("hi").text, "Text: hi");
        assert_eq!(f("#,##0 ;(#,##0)", 1000.0), "1,000 ");
    }

    #[test]
    fn dates_and_times() {
        assert_eq!(f("yyyy-mm-dd", 45292.0), "2024-01-01");
        assert_eq!(f("m/d/yyyy", 45292.0), "1/1/2024");
        assert_eq!(f("d-mmm-yy", 45292.0), "1-Jan-24");
        assert_eq!(f("dddd, mmmm d, yyyy", 45292.0), "Monday, January 1, 2024");
        assert_eq!(f("h:mm AM/PM", 0.75), "6:00 PM");
        assert_eq!(f("hh:mm:ss", 0.5 + 1.0 / 86400.0), "12:00:01");
        assert_eq!(f("[h]:mm:ss", 1.5), "36:00:00");
        assert_eq!(f("mm:ss.0", 1.5 / 86400.0), "00:01.5");
        assert_eq!(f("m/d/yyyy h:mm", 45292.25), "1/1/2024 6:00");
        assert_eq!(f("yyyy-mm-dd", 60.0), "1900-02-29");
        assert_eq!(f("ddd", 1.0), "Sun");
        assert_eq!(f("mmm", 45292.0), "Jan");
        assert_eq!(f("mmmmm", 45292.0), "J");
        assert!(NumFmt::parse("yyyy-mm-dd").is_date());
        assert!(!NumFmt::parse("0.00").is_date());
    }

    #[test]
    fn fractions() {
        // Every value here was read from Excel's TEXT function.
        assert_eq!(f("# ?/?", 1.5), "1 1/2");
        assert_eq!(f("# ?/?", 0.5), " 1/2");
        assert_eq!(f("# ?/?", 2.0), "2    ");
        assert_eq!(f("# ?/?", 0.0), "0    ");
        assert_eq!(f("# ?/?", -0.5), "- 1/2");
        assert_eq!(f("# ?/?", 0.333), " 1/3");
        assert_eq!(f("# ??/??", 0.25), "  1/4 ");
        assert_eq!(f("# ??/??", 3.25), "3  1/4 ");
        assert_eq!(f("# ??/??", 2.0), "2      ");
        assert_eq!(f("0 ?/?", 0.5), "0 1/2");
        assert_eq!(f("0 ?/?", 2.0), "2    ");
        assert_eq!(f("?/?", 0.5), "1/2");
        assert_eq!(f("?/?", 1.5), "3/2");
        assert_eq!(f("#/#", 0.5), "1/2");
        assert_eq!(f("# 0/0", 2.5), "2 1/2");
        assert_eq!(f("# 0/0", 0.5), "1/2");
        assert_eq!(f("# ?/4", 5.75), "5 3/4");
        assert_eq!(f("# ?/4", 0.75), " 3/4");
        assert_eq!(f("# ?/8", 0.5), " 4/8");
        assert_eq!(f("# ?/8", 2.25), "2 2/8");
        assert_eq!(f("#,##0 ?/?", 12.5), "12 1/2");
    }

    #[test]
    fn general_display() {
        assert_eq!(general(1.0 / 3.0), "0.333333333");
        assert_eq!(general(123456789012.0), "1.23457E+11");
        assert_eq!(general(12345678901.0), "12345678901");
        assert_eq!(general(-1.5), "-1.5");
        assert_eq!(general(0.0000001), "0.0000001");
        assert_eq!(general(1e-12), "1E-12");
        assert_eq!(general(100.0), "100");
    }
}
