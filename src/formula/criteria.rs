//! Criteria for COUNTIF/SUMIF/AVERAGEIF(S) and wildcard matching.

use super::eval::{cmp_text, text_to_num, V};
use super::parse::XlError;
use std::cmp::Ordering;

#[derive(Clone, Debug)]
pub enum Crit {
    Num(Ordering, bool, f64),
    Text(Ordering, bool, String),
    Bool(bool, bool),
    Err(XlError, bool),
    Wild(Vec<char>, bool),
    /// `"="`: only truly empty cells.
    Empty,
    /// `""`: empty cells and empty text.
    EmptyOrBlankText,
    /// `"<>"`: anything that is not empty.
    NonEmpty,
}

/// Comparison: (ordering wanted, also equal allowed). `(Equal, true)` is "=",
/// `(Less, false)` is "<", `(Less, true)` is "<=".
type Op = (Ordering, bool, bool); // (ord, or_equal, negate)

fn split_op(s: &str) -> (Op, &str) {
    use Ordering::*;
    if let Some(r) = s.strip_prefix("<=") {
        ((Less, true, false), r)
    } else if let Some(r) = s.strip_prefix(">=") {
        ((Greater, true, false), r)
    } else if let Some(r) = s.strip_prefix("<>") {
        ((Equal, true, true), r)
    } else if let Some(r) = s.strip_prefix('<') {
        ((Less, false, false), r)
    } else if let Some(r) = s.strip_prefix('>') {
        ((Greater, false, false), r)
    } else if let Some(r) = s.strip_prefix('=') {
        ((Equal, true, false), r)
    } else {
        ((Equal, true, false), s)
    }
}

pub fn has_wildcards(s: &str) -> bool {
    s.contains('*') || s.contains('?') || s.contains('~')
}

pub fn parse(v: &V) -> Crit {
    match v {
        V::Num(n) => Crit::Num(Ordering::Equal, false, *n),
        V::Bool(b) => Crit::Bool(*b, false),
        V::Err(e) => Crit::Err(*e, false),
        V::Blank => Crit::Num(Ordering::Equal, false, 0.0),
        V::Str(s) => {
            let explicit_op = s.starts_with(['<', '>', '=']);
            let ((ord, or_eq, neg), rest) = split_op(s);
            let is_eq = ord == Ordering::Equal;
            if rest.is_empty() {
                return if neg {
                    Crit::NonEmpty
                } else if is_eq && explicit_op {
                    Crit::Empty
                } else if is_eq {
                    Crit::EmptyOrBlankText
                } else {
                    // "<" or ">" alone compare against empty text.
                    Crit::Text(ord, or_eq, String::new())
                };
            }
            if let Some(n) = text_to_num(rest) {
                return if is_eq { Crit::Num(Ordering::Equal, neg, n) } else { Crit::Num(ord, or_eq, n) };
            }
            if rest.eq_ignore_ascii_case("TRUE") || rest.eq_ignore_ascii_case("FALSE") {
                let b = rest.eq_ignore_ascii_case("TRUE");
                if is_eq {
                    return Crit::Bool(b, neg);
                }
            }
            if let Some(e) = XlError::parse(rest) {
                if is_eq {
                    return Crit::Err(e, neg);
                }
            }
            if is_eq && has_wildcards(rest) {
                return Crit::Wild(rest.to_lowercase().chars().collect(), neg);
            }
            if is_eq {
                Crit::Text(Ordering::Equal, neg, rest.to_string())
            } else {
                Crit::Text(ord, or_eq, rest.to_string())
            }
        }
        V::Arr(a) => parse(a.data.first().unwrap_or(&V::Blank)),
        V::Ref(_) | V::Refs(_) | V::Lambda(_) => Crit::Err(XlError::Value, false),
    }
}

fn ord_ok(have: Ordering, want: Ordering, or_eq: bool) -> bool {
    have == want || (or_eq && have == Ordering::Equal)
}

pub fn matches(c: &Crit, v: &V) -> bool {
    match c {
        Crit::Empty => matches!(v, V::Blank),
        Crit::EmptyOrBlankText => match v {
            V::Blank => true,
            V::Str(s) => s.is_empty(),
            _ => false,
        },
        Crit::NonEmpty => !matches!(v, V::Blank),
        Crit::Num(Ordering::Equal, neg, n) => {
            let eq = match v {
                V::Num(x) => x == n,
                V::Str(s) => text_to_num(s) == Some(*n),
                _ => false,
            };
            eq != *neg
        }
        Crit::Num(ord, or_eq, n) => match v {
            V::Num(x) => x.partial_cmp(n).is_some_and(|o| ord_ok(o, *ord, *or_eq)),
            _ => false,
        },
        Crit::Text(Ordering::Equal, neg, t) => {
            let eq = match v {
                V::Str(s) => s.eq_ignore_ascii_case(t) || s.to_lowercase() == t.to_lowercase(),
                _ => false,
            };
            eq != *neg
        }
        Crit::Text(ord, or_eq, t) => match v {
            V::Str(s) => ord_ok(cmp_text(s, t), *ord, *or_eq),
            _ => false,
        },
        Crit::Bool(b, neg) => (matches!(v, V::Bool(x) if x == b)) != *neg,
        Crit::Err(e, neg) => (matches!(v, V::Err(x) if x == e)) != *neg,
        Crit::Wild(p, neg) => {
            let m = match v {
                V::Str(s) => wild_match(p, &s.to_lowercase().chars().collect::<Vec<_>>()),
                _ => false,
            };
            m != *neg
        }
    }
}

/// Wildcard match: `*` any run, `?` one character, `~` escapes. Pattern and
/// text must already be lower-cased by the caller when case-insensitive.
pub fn wild_match(p: &[char], t: &[char]) -> bool {
    // Tokenise the pattern into (char, is_literal) so ~* is a literal star.
    let mut toks: Vec<(char, bool)> = Vec::new();
    let mut i = 0;
    while i < p.len() {
        if p[i] == '~' && i + 1 < p.len() && matches!(p[i + 1], '*' | '?' | '~') {
            toks.push((p[i + 1], true));
            i += 2;
        } else {
            toks.push((p[i], false));
            i += 1;
        }
    }
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < toks.len() && (toks[pi] == ('?', false) || (toks[pi].0 == t[ti] && !(toks[pi] == ('*', false)))) {
            pi += 1;
            ti += 1;
        } else if pi < toks.len() && toks[pi] == ('*', false) {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < toks.len() && toks[pi] == ('*', false) {
        pi += 1;
    }
    pi == toks.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(c: &str, v: V) -> bool {
        matches(&parse(&V::Str(c.into())), &v)
    }

    #[test]
    fn criteria() {
        assert!(m(">5", V::Num(6.0)));
        assert!(!m(">5", V::Num(5.0)));
        assert!(m(">=5", V::Num(5.0)));
        assert!(m("<>5", V::Num(4.0)));
        assert!(m("<>5", V::Blank));
        assert!(m("5", V::Str("5".into())));
        assert!(m("apple", V::Str("APPLE".into())));
        assert!(m("a*", V::Str("Apple".into())));
        assert!(!m("a*", V::Num(1.0)));
        assert!(m("?pple", V::Str("apple".into())));
        assert!(m("<>a*", V::Str("banana".into())));
        assert!(m("", V::Blank));
        assert!(m("", V::Str("".into())));
        assert!(!m("=", V::Str("".into())));
        assert!(m("=", V::Blank));
        assert!(m("<>", V::Num(0.0)));
        assert!(!m("<>", V::Blank));
        assert!(m(">b", V::Str("c".into())));
        assert!(!m(">b", V::Num(5.0)));
        assert!(m("TRUE", V::Bool(true)));
        assert!(m("#N/A", V::Err(XlError::NA)));
        assert!(m("<2024-01-02", V::Num(45292.0)));
    }

    #[test]
    fn wildcards() {
        let w = |p: &str, t: &str| wild_match(&p.chars().collect::<Vec<_>>(), &t.chars().collect::<Vec<_>>());
        assert!(w("*", ""));
        assert!(w("a*c", "abbbc"));
        assert!(!w("a*c", "abbb"));
        assert!(w("a?c", "abc"));
        assert!(w("~*", "*"));
        assert!(!w("~*", "x"));
        assert!(w("*~?", "why?"));
        assert!(w("a*b*c", "aXbYc"));
    }
}
