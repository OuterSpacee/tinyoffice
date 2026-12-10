//! Excel formula grammar: tokenizer, precedence-climbing parser and printer.
//!
//! Operator precedence, highest first: `:` (range), space (intersection),
//! `,` (union, inside parentheses), unary `-`/`+`, `%`, `^`, `* /`, `+ -`,
//! `&`, comparisons. Note that negation binds tighter than `^`, so `-2^2` is 4.

use crate::sheet::refs::{col_index, quote_sheet, MAX_COLS, MAX_ROWS};
use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum XlError {
    Null,
    Div0,
    Value,
    Ref,
    Name,
    Num,
    NA,
    GettingData,
    Spill,
    Calc,
}

impl XlError {
    pub fn as_str(&self) -> &'static str {
        match self {
            XlError::Null => "#NULL!",
            XlError::Div0 => "#DIV/0!",
            XlError::Value => "#VALUE!",
            XlError::Ref => "#REF!",
            XlError::Name => "#NAME?",
            XlError::Num => "#NUM!",
            XlError::NA => "#N/A",
            XlError::GettingData => "#GETTING_DATA",
            XlError::Spill => "#SPILL!",
            XlError::Calc => "#CALC!",
        }
    }

    pub fn parse(s: &str) -> Option<XlError> {
        Some(match s.to_ascii_uppercase().as_str() {
            "#NULL!" => XlError::Null,
            "#DIV/0!" => XlError::Div0,
            "#VALUE!" => XlError::Value,
            "#REF!" => XlError::Ref,
            "#NAME?" => XlError::Name,
            "#NUM!" => XlError::Num,
            "#N/A" => XlError::NA,
            "#GETTING_DATA" => XlError::GettingData,
            "#SPILL!" => XlError::Spill,
            "#CALC!" => XlError::Calc,
            _ => return None,
        })
    }

    /// ERROR.TYPE code.
    pub fn code(&self) -> f64 {
        match self {
            XlError::Null => 1.0,
            XlError::Div0 => 2.0,
            XlError::Value => 3.0,
            XlError::Ref => 4.0,
            XlError::Name => 5.0,
            XlError::Num => 6.0,
            XlError::NA => 7.0,
            XlError::GettingData => 8.0,
            XlError::Spill => 9.0,
            XlError::Calc => 14.0,
        }
    }
}

impl std::fmt::Display for XlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Coord {
    pub idx: u32,
    pub abs: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefKind {
    Cell,
    Area,
    Cols,
    Rows,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RefExpr {
    pub sheet: Option<String>,
    /// Last sheet of a 3D reference (`Sheet1:Sheet3!A1`).
    pub sheet2: Option<String>,
    pub kind: RefKind,
    pub r0: Coord,
    pub c0: Coord,
    pub r1: Coord,
    pub c1: Coord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Range,
    Union,
    Isect,
}

impl BinOp {
    fn sym(&self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Pow => "^",
            BinOp::Concat => "&",
            BinOp::Eq => "=",
            BinOp::Ne => "<>",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::Range => ":",
            BinOp::Union => ",",
            BinOp::Isect => " ",
        }
    }
    fn prec(&self) -> u8 {
        match self {
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 1,
            BinOp::Concat => 2,
            BinOp::Add | BinOp::Sub => 3,
            BinOp::Mul | BinOp::Div => 4,
            BinOp::Pow => 5,
            BinOp::Union => 8,
            BinOp::Isect => 9,
            BinOp::Range => 10,
        }
    }
}

/// Operators and signs (`Bin`, `Neg`, `Pos`, `Pct`) can nest far deeper
/// than anything else: Excel allows 4,096 terms in a chain such as
/// `A1+A2+...`, 1,024 signs in a row and as many `%` as fit in a formula,
/// on top of 256 levels of parentheses (which leave no node of their own).
/// Everything that goes through a tree therefore handles these nodes with a
/// stack of its own ([`map_ops`], [`walk`]), including cloning, comparing and
/// dropping it; only functions and calls, at most [`MAX_FUNCTION_NESTING`]
/// and [`MAX_PAREN_NESTING`] deep, are followed by recursion.
#[derive(Debug)]
pub enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Err(XlError),
    Array(Vec<Vec<Expr>>),
    Ref(RefExpr),
    /// Defined name, optionally qualified with a sheet (`Sheet1!Name`).
    Name(Option<String>, String),
    /// Function name without any `_xlfn.` prefix: upper case for the
    /// built-in functions, as typed for other names (a defined name or a
    /// LET or LAMBDA parameter that holds a LAMBDA, or an unknown function).
    Func(String, Vec<Expr>),
    /// A call of the value of an expression, as in `LAMBDA(x,x*2)(5)`.
    Call(Box<Expr>, Vec<Expr>),
    Neg(Box<Expr>),
    Pos(Box<Expr>),
    Pct(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    /// Omitted argument, as in `IF(A1,,1)`.
    Missing,
}

/// Rebuild the operators and signs of a tree bottom-up, with a stack of its
/// own; every other node (a leaf here) becomes `leaf(node)`.
pub fn map_ops(e: &Expr, leaf: &mut dyn FnMut(&Expr) -> Expr) -> Expr {
    enum Job<'a> {
        Visit(&'a Expr),
        Bin(BinOp),
        Neg,
        Pos,
        Pct,
    }
    let mut jobs = vec![Job::Visit(e)];
    let mut out: Vec<Expr> = Vec::new();
    let pop = |out: &mut Vec<Expr>| Box::new(out.pop().unwrap_or(Expr::Missing));
    while let Some(job) = jobs.pop() {
        match job {
            Job::Visit(Expr::Bin(op, a, b)) => jobs.extend([Job::Bin(*op), Job::Visit(b), Job::Visit(a)]),
            Job::Visit(Expr::Neg(x)) => jobs.extend([Job::Neg, Job::Visit(x)]),
            Job::Visit(Expr::Pos(x)) => jobs.extend([Job::Pos, Job::Visit(x)]),
            Job::Visit(Expr::Pct(x)) => jobs.extend([Job::Pct, Job::Visit(x)]),
            Job::Visit(x) => out.push(leaf(x)),
            Job::Bin(op) => {
                let b = pop(&mut out);
                let a = pop(&mut out);
                out.push(Expr::Bin(op, a, b));
            }
            Job::Neg => {
                let x = pop(&mut out);
                out.push(Expr::Neg(x));
            }
            Job::Pos => {
                let x = pop(&mut out);
                out.push(Expr::Pos(x));
            }
            Job::Pct => {
                let x = pop(&mut out);
                out.push(Expr::Pct(x));
            }
        }
    }
    out.pop().unwrap_or(Expr::Missing)
}

impl Clone for Expr {
    fn clone(&self) -> Expr {
        match self {
            Expr::Num(n) => Expr::Num(*n),
            Expr::Str(s) => Expr::Str(s.clone()),
            Expr::Bool(b) => Expr::Bool(*b),
            Expr::Err(e) => Expr::Err(*e),
            Expr::Array(rows) => Expr::Array(rows.clone()),
            Expr::Ref(r) => Expr::Ref(r.clone()),
            Expr::Name(sheet, n) => Expr::Name(sheet.clone(), n.clone()),
            Expr::Func(n, a) => Expr::Func(n.clone(), a.clone()),
            Expr::Call(c, a) => Expr::Call(c.clone(), a.clone()),
            Expr::Missing => Expr::Missing,
            Expr::Bin(..) | Expr::Neg(_) | Expr::Pos(_) | Expr::Pct(_) => map_ops(self, &mut |x| x.clone()),
        }
    }
}

impl PartialEq for Expr {
    fn eq(&self, other: &Expr) -> bool {
        let mut pairs = vec![(self, other)];
        while let Some(pair) = pairs.pop() {
            let same = match pair {
                (Expr::Bin(o, a, b), Expr::Bin(p, c, d)) => {
                    pairs.extend([(&**b, &**d), (&**a, &**c)]);
                    o == p
                }
                (Expr::Neg(a), Expr::Neg(b)) | (Expr::Pos(a), Expr::Pos(b)) | (Expr::Pct(a), Expr::Pct(b)) => {
                    pairs.push((a, b));
                    true
                }
                (Expr::Num(a), Expr::Num(b)) => a == b,
                (Expr::Str(a), Expr::Str(b)) => a == b,
                (Expr::Bool(a), Expr::Bool(b)) => a == b,
                (Expr::Err(a), Expr::Err(b)) => a == b,
                (Expr::Array(a), Expr::Array(b)) => a == b,
                (Expr::Ref(a), Expr::Ref(b)) => a == b,
                (Expr::Name(s, a), Expr::Name(t, b)) => s == t && a == b,
                (Expr::Func(n, a), Expr::Func(m, b)) => n == m && a == b,
                (Expr::Call(c, a), Expr::Call(d, b)) => c == d && a == b,
                (Expr::Missing, Expr::Missing) => true,
                _ => false,
            };
            if !same {
                return false;
            }
        }
        true
    }
}

impl Drop for Expr {
    /// Take the tree apart with a stack of its own, not by recursion: a long
    /// chain of operators or signs, or a formula refused for nesting too
    /// deeply, can be far deeper than the call stack allows.
    fn drop(&mut self) {
        fn take(e: &mut Expr, out: &mut Vec<Expr>) {
            let deep = |x: &Expr| !matches!(x, Expr::Num(_) | Expr::Str(_) | Expr::Bool(_) | Expr::Err(_) | Expr::Ref(_) | Expr::Name(..) | Expr::Missing);
            let mut push = |x: &mut Expr| {
                if deep(x) {
                    out.push(std::mem::replace(x, Expr::Missing));
                }
            };
            match e {
                Expr::Bin(_, a, b) => {
                    push(a);
                    push(b);
                }
                Expr::Neg(x) | Expr::Pos(x) | Expr::Pct(x) => push(x),
                Expr::Call(c, a) => {
                    push(c);
                    a.iter_mut().for_each(push);
                }
                Expr::Func(_, a) => a.iter_mut().for_each(push),
                Expr::Array(rows) => rows.iter_mut().flatten().for_each(push),
                _ => {}
            }
        }
        let mut stack = Vec::new();
        take(self, &mut stack);
        while let Some(mut e) = stack.pop() {
            take(&mut e, &mut stack);
        }
    }
}

// ------------------------------------------------------------------ lexer

#[derive(Clone, Debug, PartialEq)]
enum Tk {
    Num(f64),
    Str(String),
    Err(XlError),
    Word(String),
    Quoted(String),
    Bang,
    Colon,
    Op(&'static str),
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Semi,
    /// `#` right after a cell reference: the spill range operator (`A1#`).
    Hash,
    End,
}

#[derive(Clone, Debug)]
struct Token {
    tk: Tk,
    space: bool,
    /// Character position in the formula (0-based).
    pos: usize,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '\\' | '?')
}

fn lex(src: &str) -> Result<Vec<Token>, Error> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut space = false;
    let err = |m: &str| Error::new(format!("formula: {m} in `{}`", shown(src)));
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            space = true;
            i += 1;
            continue;
        }
        let at = i;
        let tk = match c {
            '"' => {
                let mut s = String::new();
                i += 1;
                loop {
                    if i >= chars.len() {
                        return Err(err("unterminated string"));
                    }
                    if chars[i] == '"' {
                        if i + 1 < chars.len() && chars[i + 1] == '"' {
                            s.push('"');
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    s.push(chars[i]);
                    i += 1;
                }
                Tk::Str(s)
            }
            '\'' => {
                let mut s = String::new();
                i += 1;
                loop {
                    if i >= chars.len() {
                        return Err(err("unterminated sheet name"));
                    }
                    if chars[i] == '\'' {
                        if i + 1 < chars.len() && chars[i + 1] == '\'' {
                            s.push('\'');
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    s.push(chars[i]);
                    i += 1;
                }
                Tk::Quoted(s)
            }
            '#' if i > 0 && !space && (is_word_char(chars[i - 1])) => {
                i += 1;
                Tk::Hash
            }
            '#' => {
                let rest: String = chars[i..].iter().take(14).collect();
                let up = rest.to_ascii_uppercase();
                let mut found = None;
                for e in ["#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A", "#GETTING_DATA", "#SPILL!", "#CALC!"] {
                    if up.starts_with(e) {
                        found = Some(e);
                        break;
                    }
                }
                match found {
                    Some(e) => {
                        i += e.chars().count();
                        Tk::Err(XlError::parse(e).unwrap_or(XlError::Value))
                    }
                    None => return Err(err("unknown error literal")),
                }
            }
            '0'..='9' | '.' if c != '.' || chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()) => {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                if i < chars.len() && chars[i] == '.' {
                    i += 1;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                    let save = i;
                    i += 1;
                    if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                        i += 1;
                    }
                    if i < chars.len() && chars[i].is_ascii_digit() {
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            i += 1;
                        }
                    } else {
                        i = save;
                    }
                }
                // A number directly followed by letters is part of a word (e.g. a name like 1ST is invalid anyway).
                if i < chars.len() && (chars[i].is_alphabetic() || chars[i] == '_') {
                    while i < chars.len() && is_word_char(chars[i]) {
                        i += 1;
                    }
                    let w: String = chars[start..i].iter().collect();
                    out.push(Token { tk: Tk::Word(w), space, pos: at });
                    space = false;
                    continue;
                }
                let s: String = chars[start..i].iter().collect();
                let v: f64 = cut_to_15_digits(&s).parse().map_err(|_| err("bad number"))?;
                out.push(Token { tk: Tk::Num(v), space, pos: at });
                space = false;
                continue;
            }
            '!' => {
                i += 1;
                Tk::Bang
            }
            ':' => {
                i += 1;
                Tk::Colon
            }
            '(' => {
                i += 1;
                Tk::LParen
            }
            ')' => {
                i += 1;
                Tk::RParen
            }
            '{' => {
                i += 1;
                Tk::LBrace
            }
            '}' => {
                i += 1;
                Tk::RBrace
            }
            ',' => {
                i += 1;
                Tk::Comma
            }
            ';' => {
                i += 1;
                Tk::Semi
            }
            '+' | '-' | '*' | '/' | '^' | '&' | '%' | '=' => {
                i += 1;
                Tk::Op(match c {
                    '+' => "+",
                    '-' => "-",
                    '*' => "*",
                    '/' => "/",
                    '^' => "^",
                    '&' => "&",
                    '%' => "%",
                    _ => "=",
                })
            }
            '<' => {
                if chars.get(i + 1) == Some(&'=') {
                    i += 2;
                    Tk::Op("<=")
                } else if chars.get(i + 1) == Some(&'>') {
                    i += 2;
                    Tk::Op("<>")
                } else {
                    i += 1;
                    Tk::Op("<")
                }
            }
            '>' => {
                if chars.get(i + 1) == Some(&'=') {
                    i += 2;
                    Tk::Op(">=")
                } else {
                    i += 1;
                    Tk::Op(">")
                }
            }
            '@' => {
                // Implicit-intersection operator: our evaluation of plain formulas already
                // applies implicit intersection, so it is a no-op.
                i += 1;
                space = false;
                continue;
            }
            c if is_word_char(c) => {
                let start = i;
                while i < chars.len() && is_word_char(chars[i]) {
                    i += 1;
                }
                // Structured references like Table1[Col] are not supported.
                if i < chars.len() && chars[i] == '[' {
                    return Err(err("structured (table) references are not supported"));
                }
                Tk::Word(chars[start..i].iter().collect())
            }
            '[' => return Err(err("external workbook references are not supported")),
            _ => return Err(err(&format!("unexpected character '{c}'"))),
        };
        out.push(Token { tk, space, pos: at });
        space = false;
    }
    out.push(Token { tk: Tk::End, space, pos: chars.len() });
    Ok(out)
}

// ------------------------------------------------------------------ reference parsing

/// Parse `A1`, `$A$1` into a cell coordinate pair.
fn cell_coords(w: &str) -> Option<(Coord, Coord)> {
    let b = w.as_bytes();
    let mut i = 0;
    let cabs = b.first() == Some(&b'$');
    if cabs {
        i += 1;
    }
    let cs = i;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i == cs || i - cs > 3 {
        return None;
    }
    let col = col_index(&w[cs..i])?;
    let rabs = b.get(i) == Some(&b'$');
    if rabs {
        i += 1;
    }
    let rs = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i != b.len() || rs == i {
        return None;
    }
    let row: u32 = w[rs..].parse().ok()?;
    if row == 0 || row > MAX_ROWS {
        return None;
    }
    Some((Coord { idx: row - 1, abs: rabs }, Coord { idx: col, abs: cabs }))
}

fn col_coord(w: &str) -> Option<Coord> {
    let (abs, rest) = match w.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, w),
    };
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    col_index(rest).map(|idx| Coord { idx, abs })
}

fn row_coord_word(w: &str) -> Option<Coord> {
    let (abs, rest) = match w.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, w),
    };
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let r: u32 = rest.parse().ok()?;
    if r == 0 || r > MAX_ROWS {
        return None;
    }
    Some(Coord { idx: r - 1, abs })
}

fn row_coord_num(n: f64) -> Option<Coord> {
    if n.fract() != 0.0 || n < 1.0 || n > MAX_ROWS as f64 {
        return None;
    }
    Some(Coord { idx: n as u32 - 1, abs: false })
}

// ------------------------------------------------------------------ parser

struct Parser {
    toks: Vec<Token>,
    i: usize,
    src: String,
    /// Parentheses open at this point, not counting those of functions.
    parens: u32,
    /// Functions open at this point.
    functions: u32,
}

// Excel's own limits, measured in Excel 2021 (setting a cell's formula and
// looking for the largest one it accepts). A formula within them is
// accepted here; one beyond them is refused, as Excel refuses it.

/// Functions nested in one another, at most. Microsoft documents "64 levels
/// of nesting": 64 functions inside the outermost one.
pub const MAX_FUNCTION_NESTING: u32 = 65;

/// Parentheses nested in one another, at most: plain ones as in `((1))` or
/// `1+(1+(...))`, and the calls of a result in a row (`f(1)(2)`). The
/// parentheses of a function's arguments are not counted: Excel accepts 65
/// functions with 100 parentheses inside the innermost one, and how it counts
/// beyond that was not measured, so nothing it might accept is refused.
pub const MAX_PAREN_NESTING: u32 = 256;

/// `+` and `-` signs in a row (`----1`), at most. A sign in front of a
/// parenthesis starts a new row: Excel accepts 256 levels of `-(-(...))`.
/// `%` signs have no limit of their own (only the formula's length).
pub const MAX_SIGNS: u32 = 1024;

/// A formula as shown in a message: long ones are cut.
fn shown(src: &str) -> String {
    let n = src.chars().count();
    if n <= 100 {
        return src.to_string();
    }
    format!("{}... ({n} characters)", src.chars().take(80).collect::<String>())
}

pub fn parse(src: &str) -> Result<Expr, Error> {
    let s = src.trim();
    let s = s.strip_prefix('=').unwrap_or(s);
    let toks = lex(s)?;
    let mut p = Parser { toks, i: 0, src: s.to_string(), parens: 0, functions: 0 };
    let e = p.expr()?;
    if p.peek() != &Tk::End {
        return Err(p.err("unexpected token"));
    }
    Ok(e)
}

/// What [`Parser::enter`] counts.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    Paren,
    Function,
}

impl Parser {
    fn peek(&self) -> &Tk {
        &self.toks[self.i].tk
    }
    fn peek_at(&self, k: usize) -> &Tk {
        self.toks.get(self.i + k).map(|t| &t.tk).unwrap_or(&Tk::End)
    }
    fn next(&mut self) -> Tk {
        let t = self.toks[self.i].tk.clone();
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
        t
    }
    fn err(&self, m: &str) -> Error {
        Error::new(format!("formula: {m} in `{}`", shown(&self.src)))
    }

    /// A refusal for going past one of Excel's limits at the token `back`
    /// tokens before the current one.
    fn too_deep(&self, back: usize, what: &str, fix: &str) -> Error {
        let pos = self.toks[self.i - back].pos;
        let near: String = self.src.chars().skip(pos).take(24).collect();
        Error::new(format!("formula: {what} at character {} (`{near}`) of `{}`; Excel refuses this too. {fix}", pos + 1, shown(&self.src)))
    }

    /// One level deeper: a parenthesis, or the arguments of a function,
    /// whose first token is `back` tokens before the current one. Refused
    /// past Excel's limits; undone by `leave`.
    fn enter(&mut self, level: Level, back: usize) -> Result<(), Error> {
        if level == Level::Function {
            self.functions += 1;
            if self.functions > MAX_FUNCTION_NESTING {
                return Err(self.too_deep(
                    back,
                    &format!("functions nested more than {MAX_FUNCTION_NESTING} levels deep (Excel's limit)"),
                    "Move an inner part to another cell, or calculate it first with LET",
                ));
            }
        } else {
            self.parens += 1;
            if self.parens > MAX_PAREN_NESTING {
                return Err(self.too_deep(
                    back,
                    &format!("parentheses nested more than {MAX_PAREN_NESTING} levels deep (Excel's limit)"),
                    "Remove parentheses that are not needed, or move an inner part to another cell",
                ));
            }
        }
        Ok(())
    }

    fn leave(&mut self, level: Level) {
        if level == Level::Function {
            self.functions -= 1;
        } else {
            self.parens -= 1;
        }
    }

    #[inline(always)]
    fn expr(&mut self) -> Result<Expr, Error> {
        self.binary(1)
    }

    fn binop(&self) -> Option<BinOp> {
        match self.peek() {
            Tk::Op("=") => Some(BinOp::Eq),
            Tk::Op("<>") => Some(BinOp::Ne),
            Tk::Op("<") => Some(BinOp::Lt),
            Tk::Op("<=") => Some(BinOp::Le),
            Tk::Op(">") => Some(BinOp::Gt),
            Tk::Op(">=") => Some(BinOp::Ge),
            Tk::Op("&") => Some(BinOp::Concat),
            Tk::Op("+") => Some(BinOp::Add),
            Tk::Op("-") => Some(BinOp::Sub),
            Tk::Op("*") => Some(BinOp::Mul),
            Tk::Op("/") => Some(BinOp::Div),
            Tk::Op("^") => Some(BinOp::Pow),
            _ => None,
        }
    }

    /// Binary operators by precedence, all left-associative as in Excel
    /// (`2^3^2` is 64), with a stack of operators instead of recursion.
    fn binary(&mut self, min_prec: u8) -> Result<Expr, Error> {
        fn reduce(operands: &mut Vec<Expr>, op: BinOp) {
            let b = operands.pop().unwrap_or(Expr::Missing);
            let a = operands.pop().unwrap_or(Expr::Missing);
            operands.push(Expr::Bin(op, Box::new(a), Box::new(b)));
        }
        let mut operands = vec![self.postfix()?];
        let mut ops: Vec<BinOp> = Vec::new();
        loop {
            let op = match self.binop() {
                Some(op) if op.prec() >= min_prec => op,
                _ => break,
            };
            self.next();
            while ops.last().is_some_and(|top| top.prec() >= op.prec()) {
                let top = ops.pop().unwrap_or(op);
                reduce(&mut operands, top);
            }
            ops.push(op);
            operands.push(self.postfix()?);
        }
        while let Some(op) = ops.pop() {
            reduce(&mut operands, op);
        }
        Ok(operands.pop().unwrap_or(Expr::Missing))
    }

    /// Signs in front and `%` after, in loops.
    #[inline(always)]
    fn postfix(&mut self) -> Result<Expr, Error> {
        let mut e = self.unary()?;
        while self.peek() == &Tk::Op("%") {
            self.next();
            e = Expr::Pct(Box::new(e));
        }
        Ok(e)
    }

    #[inline(always)]
    fn unary(&mut self) -> Result<Expr, Error> {
        let mut signs = Vec::new();
        while let Tk::Op(op @ ("-" | "+")) = self.peek() {
            signs.push(*op == "-");
            self.next();
            if signs.len() > MAX_SIGNS as usize {
                return Err(self.too_deep(
                    1,
                    &format!("more than {MAX_SIGNS} `+` and `-` signs in a row (Excel's limit)"),
                    "Remove signs that cancel out: two minus signs only turn text or TRUE/FALSE into a number",
                ));
            }
        }
        let mut e = self.isect()?;
        for neg in signs.into_iter().rev() {
            e = if neg { Expr::Neg(Box::new(e)) } else { Expr::Pos(Box::new(e)) };
        }
        Ok(e)
    }

    fn starts_primary(&self) -> bool {
        matches!(self.peek(), Tk::Word(_) | Tk::Quoted(_) | Tk::LParen | Tk::Num(_))
    }

    #[inline(always)]
    fn isect(&mut self) -> Result<Expr, Error> {
        let mut e = self.range()?;
        while self.toks[self.i].space && self.starts_primary() && is_reference_like(&e) {
            let rhs = self.range()?;
            e = Expr::Bin(BinOp::Isect, Box::new(e), Box::new(rhs));
        }
        Ok(e)
    }

    #[inline(always)]
    fn range(&mut self) -> Result<Expr, Error> {
        let mut e = self.primary()?;
        while self.peek() == &Tk::Colon {
            self.next();
            let rhs = self.primary()?;
            e = Expr::Bin(BinOp::Range, Box::new(e), Box::new(rhs));
        }
        Ok(e)
    }

    fn sheet_prefix(&mut self) -> Option<(String, Option<String>)> {
        // Word|Quoted '!'   or   Word ':' Word '!'
        let name1 = match self.peek() {
            Tk::Word(w) => w.clone(),
            Tk::Quoted(q) => q.clone(),
            _ => return None,
        };
        if self.peek_at(1) == &Tk::Bang {
            self.next();
            self.next();
            return Some((name1, None));
        }
        if self.peek_at(1) == &Tk::Colon && self.peek_at(3) == &Tk::Bang {
            if let Tk::Word(w2) | Tk::Quoted(w2) = self.peek_at(2).clone() {
                self.next();
                self.next();
                self.next();
                self.next();
                return Some((name1, Some(w2)));
            }
        }
        None
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        let sheet = self.sheet_prefix();
        let (sheet, sheet2) = match sheet {
            Some((a, b)) => (Some(a), b),
            None => (None, None),
        };
        let tok = self.next();
        match tok {
            Tk::Num(n) => {
                // Row range like 1:3.
                if self.peek() == &Tk::Colon {
                    if let Some(r0) = row_coord_num(n) {
                        let r1 = match self.peek_at(1).clone() {
                            Tk::Num(m) => row_coord_num(m),
                            Tk::Word(w) => row_coord_word(&w),
                            _ => None,
                        };
                        if let Some(r1) = r1 {
                            self.next();
                            self.next();
                            return Ok(rows_ref(sheet, sheet2, r0, r1));
                        }
                    }
                }
                if sheet.is_some() {
                    return Err(self.err("expected a reference after '!'"));
                }
                Ok(Expr::Num(n))
            }
            Tk::Str(s) => {
                if sheet.is_some() {
                    return Err(self.err("expected a reference after '!'"));
                }
                Ok(Expr::Str(s))
            }
            Tk::Err(e) => Ok(Expr::Err(e)),
            Tk::LParen => {
                if sheet.is_some() {
                    return Err(self.err("expected a reference after '!'"));
                }
                self.enter(Level::Paren, 1)?;
                let mut e = self.expr()?;
                while self.peek() == &Tk::Comma {
                    self.next();
                    let rhs = self.expr()?;
                    e = Expr::Bin(BinOp::Union, Box::new(e), Box::new(rhs));
                }
                if self.next() != Tk::RParen {
                    return Err(self.err("expected ')'"));
                }
                self.leave(Level::Paren);
                Ok(paren(e))
            }
            Tk::LBrace => self.array(),
            Tk::Word(w) => self.word(w, sheet, sheet2),
            Tk::Quoted(_) => Err(self.err("expected '!' after sheet name")),
            Tk::End => Err(self.err("unexpected end of formula")),
            _ => Err(self.err("unexpected token")),
        }
    }

    /// A word: a reference, a function call, TRUE/FALSE or a name.
    #[inline(always)]
    fn word(&mut self, w: String, sheet: Option<String>, sheet2: Option<String>) -> Result<Expr, Error> {
        // Cell or area.
        if let Some((r0, c0)) = cell_coords(&w) {
            if self.peek() == &Tk::Colon {
                if let Tk::Word(w2) = self.peek_at(1).clone() {
                    if let Some((r1, c1)) = cell_coords(&w2) {
                        self.next();
                        self.next();
                        return Ok(Expr::Ref(RefExpr { sheet, sheet2, kind: RefKind::Area, r0, c0, r1, c1 }));
                    }
                }
            }
            if self.peek() == &Tk::Hash {
                self.next();
                let r = Expr::Ref(RefExpr { sheet, sheet2, kind: RefKind::Cell, r0, c0, r1: r0, c1: c0 });
                return Ok(Expr::Func("ANCHORARRAY".into(), vec![r]));
            }
            if self.peek() != &Tk::LParen {
                return Ok(Expr::Ref(RefExpr { sheet, sheet2, kind: RefKind::Cell, r0, c0, r1: r0, c1: c0 }));
            }
        }
        // Column range A:C.
        if let Some(c0) = col_coord(&w) {
            if self.peek() == &Tk::Colon {
                if let Tk::Word(w2) = self.peek_at(1).clone() {
                    if let Some(c1) = col_coord(&w2) {
                        self.next();
                        self.next();
                        return Ok(cols_ref(sheet, sheet2, c0, c1));
                    }
                }
            }
        }
        // Row range $1:$3.
        if let Some(r0) = row_coord_word(&w) {
            if self.peek() == &Tk::Colon {
                let r1 = match self.peek_at(1).clone() {
                    Tk::Num(m) => row_coord_num(m),
                    Tk::Word(w2) => row_coord_word(&w2),
                    _ => None,
                };
                if let Some(r1) = r1 {
                    self.next();
                    self.next();
                    return Ok(rows_ref(sheet, sheet2, r0, r1));
                }
            }
        }
        if self.peek() == &Tk::LParen && sheet.is_none() {
            self.next();
            let name = fn_name(&w);
            self.enter(Level::Function, 2)?;
            let args = self.args()?;
            self.leave(Level::Function);
            let mut e = Expr::Func(name, args);
            // The result called at once: LAMBDA(x,x*2)(5), f(1)(2).
            // Each call holds the ones before it: one level of
            // parentheses more.
            let mut n = 0;
            while self.peek() == &Tk::LParen && !self.toks[self.i].space {
                self.next();
                self.enter(Level::Paren, 1)?;
                n += 1;
                let args = self.args()?;
                e = Expr::Call(Box::new(e), args);
            }
            (0..n).for_each(|_| self.leave(Level::Paren));
            return Ok(e);
        }
        let up = w.to_ascii_uppercase();
        if sheet.is_none() && (up == "TRUE" || up == "FALSE") {
            return Ok(Expr::Bool(up == "TRUE"));
        }
        // LET parameters are stored in files as `_xlpm.name`.
        let w = match w.get(..6) {
            Some(p) if p.eq_ignore_ascii_case("_xlpm.") => w[6..].to_string(),
            _ => w,
        };
        Ok(Expr::Name(sheet, w))
    }

    #[inline(always)]
    fn args(&mut self) -> Result<Vec<Expr>, Error> {
        let mut args = Vec::new();
        if self.peek() == &Tk::RParen {
            self.next();
            return Ok(args);
        }
        loop {
            if matches!(self.peek(), Tk::Comma | Tk::RParen) {
                args.push(Expr::Missing);
            } else {
                args.push(self.expr()?);
            }
            match self.next() {
                Tk::Comma => continue,
                Tk::RParen => break,
                _ => return Err(self.err("expected ',' or ')' in argument list")),
            }
        }
        if args.len() > 255 {
            return Err(self.err("too many arguments"));
        }
        Ok(args)
    }

    fn array(&mut self) -> Result<Expr, Error> {
        let mut rows = vec![Vec::new()];
        loop {
            let neg = if self.peek() == &Tk::Op("-") {
                self.next();
                true
            } else {
                if self.peek() == &Tk::Op("+") {
                    self.next();
                }
                false
            };
            let v = match self.next() {
                Tk::Num(n) => Expr::Num(if neg { -n } else { n }),
                Tk::Str(s) if !neg => Expr::Str(s),
                Tk::Err(e) if !neg => Expr::Err(e),
                Tk::Word(w) if !neg && (w.eq_ignore_ascii_case("TRUE") || w.eq_ignore_ascii_case("FALSE")) => Expr::Bool(w.eq_ignore_ascii_case("TRUE")),
                _ => return Err(self.err("array constants may only contain numbers, text, logical values or errors")),
            };
            if let Some(r) = rows.last_mut() {
                r.push(v)
            }
            match self.next() {
                Tk::Comma => {}
                Tk::Semi => rows.push(Vec::new()),
                Tk::RBrace => break,
                _ => return Err(self.err("expected ',', ';' or '}' in array constant")),
            }
        }
        let w = rows[0].len();
        if rows.iter().any(|r| r.len() != w) {
            return Err(self.err("array constant rows must have equal length"));
        }
        Ok(Expr::Array(rows))
    }
}

/// Parentheses are not kept in the tree; a parenthesised union stays a union.
fn paren(e: Expr) -> Expr {
    e
}

fn is_reference_like(e: &Expr) -> bool {
    match e {
        Expr::Ref(_) | Expr::Name(..) => true,
        Expr::Func(n, _) => matches!(n.as_str(), "INDEX" | "OFFSET" | "INDIRECT" | "CHOOSE" | "IF"),
        Expr::Bin(BinOp::Range | BinOp::Isect | BinOp::Union, ..) => true,
        _ => false,
    }
}

fn cols_ref(sheet: Option<String>, sheet2: Option<String>, c0: Coord, c1: Coord) -> Expr {
    Expr::Ref(RefExpr { sheet, sheet2, kind: RefKind::Cols, r0: Coord { idx: 0, abs: true }, c0, r1: Coord { idx: MAX_ROWS - 1, abs: true }, c1 })
}

fn rows_ref(sheet: Option<String>, sheet2: Option<String>, r0: Coord, r1: Coord) -> Expr {
    Expr::Ref(RefExpr { sheet, sheet2, kind: RefKind::Rows, r0, c0: Coord { idx: 0, abs: true }, r1, c1: Coord { idx: MAX_COLS - 1, abs: true } })
}

/// A number as Excel reads it in a formula: digits after the 15th
/// significant one are dropped, not rounded (`=0.1234567890123456&""` is
/// 0.123456789012345 in Excel, and 12345678901234567890 becomes
/// 12345678901234500000).
fn cut_to_15_digits(lit: &str) -> String {
    let mut out = String::with_capacity(lit.len());
    let mut significant = 0;
    let mut in_exponent = false;
    for c in lit.chars() {
        if in_exponent || !c.is_ascii_digit() {
            in_exponent |= c == 'e' || c == 'E';
            out.push(c);
        } else if significant == 0 && c == '0' {
            out.push(c);
        } else {
            significant += 1;
            out.push(if significant > 15 { '0' } else { c });
        }
    }
    out
}

/// Strip `_xlfn.` / `_xlws.` / `_xlpm.` prefixes and upper-case.
pub fn normalize_fn_name(w: &str) -> String {
    strip_fn_prefixes(w).to_ascii_uppercase()
}

fn strip_fn_prefixes(w: &str) -> &str {
    let mut u = w;
    loop {
        match u.get(..6) {
            Some(p) if p.eq_ignore_ascii_case("_xlfn.") || p.eq_ignore_ascii_case("_xlws.") || p.eq_ignore_ascii_case("_xlpm.") => u = &u[6..],
            _ => return u,
        }
    }
}

/// The name of a called function: upper case for a function Excel has, as
/// typed otherwise (Excel keeps the case of a name it does not know as a
/// function, such as a defined name or a parameter that holds a LAMBDA).
fn fn_name(w: &str) -> String {
    let up = normalize_fn_name(w);
    if is_builtin(&up) {
        up
    } else {
        strip_fn_prefixes(w).to_string()
    }
}

/// A function Excel has (implemented here or only known by name). Such a
/// name always calls the function, never a parameter or defined name.
pub fn is_builtin(up: &str) -> bool {
    super::functions::lookup(up).is_some() || needs_xlfn(up).is_some()
}

/// A name Excel accepts for a LAMBDA parameter: the rules for defined names
/// (a letter, `_` or `\` first; letters, digits, `_`, `\` and `?` after it;
/// not a cell reference in A1 or R1C1 style), and no period.
pub fn valid_param_name(n: &str) -> bool {
    let mut chars = n.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '\\');
    if !first_ok || !n.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\' | '?')) || n.chars().count() > 255 {
        return false;
    }
    let up = n.to_ascii_uppercase();
    if up == "TRUE" || up == "FALSE" || cell_coords(&up).is_some() {
        return false;
    }
    // R1C1-style references (RC, R2C3, RC[...] aside) are not names. A lone
    // R or C is not a defined name either, but Microsoft's MAKEARRAY example
    // uses them as parameters (LAMBDA(r,c,r*c)), so they are accepted here.
    if up == "R" || up == "C" {
        return true;
    }
    let b = up.as_bytes();
    let mut i = 0;
    if b.first() == Some(&b'R') {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if b.get(i) == Some(&b'C') {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    i != b.len()
}

/// Why a LAMBDA's parameters are not accepted, if they are not: a parameter
/// that is not a valid name (a cell reference, a number, a name with a
/// period), a name used twice, or more than 253 parameters.
pub fn lambda_params_error(args: &[Expr]) -> Option<String> {
    let params = &args[..args.len().saturating_sub(1)];
    if args.is_empty() {
        return Some("LAMBDA needs a calculation".into());
    }
    if params.len() > 253 {
        return Some("LAMBDA takes at most 253 parameters".into());
    }
    let mut seen: Vec<String> = Vec::new();
    for p in params {
        match p {
            Expr::Name(None, n) if valid_param_name(n) => {
                let up = n.to_uppercase();
                if seen.contains(&up) {
                    return Some(format!("LAMBDA parameter `{n}` is used twice"));
                }
                seen.push(up);
            }
            other => return Some(format!("`{}` is not a valid LAMBDA parameter name", to_string(other, false))),
        }
    }
    None
}

/// LAMBDA parameter lists that Excel refuses when the formula is typed.
pub fn check_lambdas(e: &Expr) -> Result<(), Error> {
    let mut err = None;
    walk(e, &mut |x| {
        if let Expr::Func(n, args) = x {
            if n == "LAMBDA" && err.is_none() {
                if let Some(m) = lambda_params_error(args) {
                    err = Some(Error(format!("{m} (Excel does not accept the formula either)")));
                }
            }
        }
    });
    err.map_or(Ok(()), Err)
}

/// Visit every node of an expression, parents first, left to right. Uses
/// its own stack, not recursion.
pub fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    let mut stack = vec![e];
    while let Some(e) = stack.pop() {
        f(e);
        match e {
            Expr::Func(_, a) => stack.extend(a.iter().rev()),
            Expr::Call(c, a) => {
                stack.extend(a.iter().rev());
                stack.push(c);
            }
            Expr::Neg(x) | Expr::Pos(x) | Expr::Pct(x) => stack.push(x),
            Expr::Bin(_, a, b) => {
                stack.push(b);
                stack.push(a);
            }
            Expr::Array(rows) => stack.extend(rows.iter().flatten().rev()),
            _ => {}
        }
    }
}

/// Functions Excel stores with the `_xlfn.` prefix (introduced after 2007).
pub fn needs_xlfn(name: &str) -> Option<&'static str> {
    Some(match name {
        "FILTER" | "SORT" => "_xlfn._xlws.",
        "XLOOKUP" | "XMATCH" | "IFS" | "SWITCH" | "MAXIFS" | "MINIFS" | "CONCAT" | "TEXTJOIN" | "STDEV.S" | "STDEV.P" | "VAR.S" | "VAR.P" | "MODE.SNGL"
        | "PERCENTILE.INC" | "PERCENTILE.EXC" | "QUARTILE.INC" | "QUARTILE.EXC" | "RANK.EQ" | "RANK.AVG" | "NORM.DIST" | "NORM.S.DIST" | "NORM.INV"
        | "NORM.S.INV" | "CEILING.MATH" | "FLOOR.MATH" | "COVARIANCE.P" | "COVARIANCE.S" | "FORECAST.LINEAR" | "ISOWEEKNUM" | "DAYS" | "IFNA" | "XOR"
        | "UNICHAR" | "UNICODE" | "NUMBERVALUE" | "TEXTBEFORE" | "TEXTAFTER" | "UNIQUE" | "SEQUENCE" | "SORTBY" | "LET" | "CEILING.PRECISE"
        | "FLOOR.PRECISE" | "T.DIST" | "EXPON.DIST" | "BINOM.DIST" | "POISSON.DIST" | "CHISQ.DIST" | "GAMMA" | "MODE.MULT" | "PERCENTRANK.INC"
        | "PERCENTRANK.EXC" | "ISFORMULA" | "FORMULATEXT" | "AGGREGATE" | "BITAND" | "BITOR" | "BITXOR" | "ARABIC" | "BASE" | "DECIMAL" | "COT" | "CSC"
        | "SEC" | "ACOT" | "PDURATION" | "RRI" | "TOCOL" | "TOROW" | "VSTACK" | "HSTACK" | "TAKE" | "DROP" | "CHOOSECOLS" | "CHOOSEROWS" | "TEXTSPLIT"
        | "VALUETOTEXT" | "ARRAYTOTEXT" | "RANDARRAY" | "LAMBDA" | "COMBINA" | "PERMUTATIONA" | "SHEET" | "SHEETS" | "IFERROR.NA" | "ANCHORARRAY" | "MAP"
        | "REDUCE" | "SCAN" | "BYROW" | "BYCOL" | "MAKEARRAY" | "ISOMITTED" => "_xlfn.",
        _ => return None,
    })
}

// ------------------------------------------------------------------ printer

fn fmt_num(n: f64) -> String {
    crate::sheet::num::number_to_text(n)
}

fn coord_col(c: Coord) -> String {
    format!("{}{}", if c.abs { "$" } else { "" }, crate::sheet::refs::col_name(c.idx))
}
fn coord_row(c: Coord) -> String {
    format!("{}{}", if c.abs { "$" } else { "" }, c.idx + 1)
}

fn sheet_prefix(r: &RefExpr) -> String {
    match (&r.sheet, &r.sheet2) {
        (Some(a), Some(b)) => {
            let combined = format!("{a}:{b}");
            let q = quote_sheet(a) != *a || quote_sheet(b) != *b;
            if q {
                format!("'{}'!", combined.replace('\'', "''"))
            } else {
                format!("{combined}!")
            }
        }
        (Some(a), None) => format!("{}!", quote_sheet(a)),
        _ => String::new(),
    }
}

pub fn ref_to_string(r: &RefExpr) -> String {
    let p = sheet_prefix(r);
    match r.kind {
        RefKind::Cell => format!("{p}{}{}", coord_col(r.c0), coord_row(r.r0)),
        RefKind::Area => format!("{p}{}{}:{}{}", coord_col(r.c0), coord_row(r.r0), coord_col(r.c1), coord_row(r.r1)),
        RefKind::Cols => format!("{p}{}:{}", coord_col(r.c0), coord_col(r.c1)),
        RefKind::Rows => format!("{p}{}:{}", coord_row(r.r0), coord_row(r.r1)),
    }
}

/// Print a formula (without the leading `=`). With `file_names`, functions get
/// the `_xlfn.` prefixes Excel expects inside files.
pub fn to_string(e: &Expr, file_names: bool) -> String {
    let mut s = String::new();
    let mut scope = Vec::new();
    write_expr(e, file_names, &mut s, 0, &mut scope);
    s
}

/// `scope`: LET parameter names in effect (they get `_xlpm.` in files).
/// Operators and signs are written with a stack of their own.
fn write_expr(e: &Expr, f: bool, s: &mut String, parent_prec: u8, scope: &mut Vec<String>) {
    enum Job<'a> {
        Visit(&'a Expr, u8),
        Text(&'static str),
    }
    let mut jobs = vec![Job::Visit(e, parent_prec)];
    while let Some(job) = jobs.pop() {
        let (e, parent) = match job {
            Job::Text(t) => {
                s.push_str(t);
                continue;
            }
            Job::Visit(e, parent) => (e, parent),
        };
        // Pushed in reverse: the last job pushed is written first.
        match e {
            Expr::Bin(op, a, b) => {
                let p = op.prec();
                // A union always sits in parentheses, except as the left side
                // of another union: (A1,B2,C3) is one pair of parentheses.
                let wrap = p < parent || (*op == BinOp::Union && parent != p);
                if wrap {
                    jobs.push(Job::Text(")"));
                }
                jobs.extend([Job::Visit(b, p + 1), Job::Text(op.sym()), Job::Visit(a, p)]);
                if wrap {
                    jobs.push(Job::Text("("));
                }
            }
            Expr::Neg(x) | Expr::Pos(x) | Expr::Pct(x) => {
                let pct = matches!(e, Expr::Pct(_));
                if pct {
                    jobs.push(Job::Text("%"));
                }
                let needs = matches!(**x, Expr::Bin(op, ..) if op.prec() < 8);
                if needs {
                    jobs.push(Job::Text(")"));
                }
                jobs.push(Job::Visit(
                    x,
                    if needs {
                        0
                    } else if pct {
                        6
                    } else {
                        7
                    },
                ));
                if needs {
                    jobs.push(Job::Text("("));
                }
                if !pct {
                    jobs.push(Job::Text(if matches!(e, Expr::Neg(_)) { "-" } else { "+" }));
                }
            }
            _ => write_leaf(e, f, s, scope),
        }
    }
}

/// Everything but operators and signs.
fn write_leaf(e: &Expr, f: bool, s: &mut String, scope: &mut Vec<String>) {
    match e {
        Expr::Num(n) => s.push_str(&fmt_num(*n)),
        Expr::Str(t) => {
            s.push('"');
            s.push_str(&t.replace('"', "\"\""));
            s.push('"');
        }
        Expr::Bool(b) => s.push_str(if *b { "TRUE" } else { "FALSE" }),
        Expr::Err(e) => s.push_str(e.as_str()),
        Expr::Missing => {}
        Expr::Array(rows) => {
            s.push('{');
            for (i, r) in rows.iter().enumerate() {
                if i > 0 {
                    s.push(';');
                }
                for (j, v) in r.iter().enumerate() {
                    if j > 0 {
                        s.push(',');
                    }
                    write_expr(v, f, s, 0, scope);
                }
            }
            s.push('}');
        }
        Expr::Ref(r) => s.push_str(&ref_to_string(r)),
        Expr::Name(sh, n) => {
            if let Some(sh) = sh {
                s.push_str(&quote_sheet(sh));
                s.push('!');
            } else if f && scope.iter().any(|p| p.eq_ignore_ascii_case(n)) {
                s.push_str("_xlpm.");
            }
            s.push_str(n);
        }
        Expr::Func(name, args) if name == "ANCHORARRAY" && !f && matches!(args.as_slice(), [Expr::Ref(r)] if r.kind == RefKind::Cell) => {
            write_expr(&args[0], f, s, 0, scope);
            s.push('#');
        }
        Expr::Func(name, args) => {
            let base = scope.len();
            // A parameter that holds a LAMBDA is called by its name, which
            // files store with `_xlpm.` like any other use of a parameter.
            let param = if is_builtin(name) { None } else { scope.iter().rev().find(|p| p.eq_ignore_ascii_case(name)) };
            match param {
                Some(p) => {
                    if f {
                        s.push_str("_xlpm.");
                    }
                    s.push_str(&p.clone());
                }
                None => {
                    if f {
                        if let Some(p) = needs_xlfn(name) {
                            s.push_str(p);
                        }
                    }
                    s.push_str(name);
                }
            }
            // LAMBDA parameters are in scope in the whole call.
            if name == "LAMBDA" {
                for a in &args[..args.len().saturating_sub(1)] {
                    if let Expr::Name(None, n) = a {
                        scope.push(n.clone());
                    }
                }
            }
            write_args(name == "LET", args, f, s, scope);
            scope.truncate(base);
        }
        Expr::Call(callee, args) => {
            write_expr(callee, f, s, 9, scope);
            write_args(false, args, f, s, scope);
        }
        _ => {}
    }
}

/// `(a,b,...)`; for LET, each name is in scope from its own position on.
fn write_args(is_let: bool, args: &[Expr], f: bool, s: &mut String, scope: &mut Vec<String>) {
    let base = scope.len();
    s.push('(');
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        if is_let && i % 2 == 0 && i + 1 < args.len() {
            if let Expr::Name(None, n) = a {
                scope.push(n.clone());
            }
        }
        write_expr(a, f, s, 0, scope);
    }
    s.push(')');
    scope.truncate(base);
}

/// Excel takes only a cell range in some arguments: the list of RANK, the
/// ranges of SUMIF, COUNTIF and their plural forms, the references of
/// SUBTOTAL, OFFSET, ROW, COLUMN and a few more. With an array constant or a
/// calculation there (`RANK(3,{1,3,5})`, `SUMIF(A1:A3*1,">1")`) Excel refuses
/// the formula when it is typed, and treats a file that contains it as
/// damaged. This check gives the same answer before such a formula is stored.
pub fn check_reference_args(e: &Expr) -> Result<(), Error> {
    fn is_reference(e: &Expr) -> bool {
        match e {
            Expr::Ref(_) | Expr::Name(..) | Expr::Missing => true,
            Expr::Bin(op, ..) => matches!(op, BinOp::Range | BinOp::Union | BinOp::Isect),
            Expr::Func(n, _) => {
                matches!(n.as_str(), "IF" | "IFS" | "CHOOSE" | "SWITCH" | "INDEX" | "OFFSET" | "INDIRECT" | "XLOOKUP" | "ANCHORARRAY" | "LET" | "REDUCE")
                    || !is_builtin(n)
            }
            // A LAMBDA may return a reference.
            Expr::Call(..) => true,
            _ => false,
        }
    }
    fn range_only(name: &str, i: usize) -> bool {
        match name {
            "RANK" | "RANK.EQ" | "RANK.AVG" | "CELL" => i == 1,
            "SUMIF" | "AVERAGEIF" => i == 0 || i == 2,
            "COUNTIF" | "COUNTBLANK" | "OFFSET" | "ROW" | "COLUMN" | "AREAS" | "ISFORMULA" => i == 0,
            "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => i == 0 || i % 2 == 1,
            "COUNTIFS" => i % 2 == 0,
            "SUBTOTAL" => i >= 1,
            _ => false,
        }
    }
    let mut found = Ok(());
    walk(e, &mut |x| {
        if let (Ok(()), Expr::Func(name, args)) = (&found, x) {
            if let Some((i, a)) = args.iter().enumerate().find(|(i, a)| range_only(name, *i) && !is_reference(a)) {
                found = Err(Error(format!(
                    "argument {} of {name} must be a cell range, not `{}` (Excel does not accept the formula either)",
                    i + 1,
                    to_string(a, false)
                )));
            }
        }
    });
    found
}

/// Parse a formula that is being entered (typed, set through the API or a
/// JSON spec): the syntax check plus [`check_reference_args`].
pub fn parse_entered(src: &str) -> Result<Expr, Error> {
    let e = parse(src)?;
    check_reference_args(&e)?;
    check_lambdas(&e)?;
    Ok(e)
}

/// Shift relative references by (dr, dc), as when copying a formula.
/// References that move off the sheet become `#REF!`.
pub fn translate(e: &Expr, dr: i64, dc: i64) -> Expr {
    map_ops(e, &mut |x| translate_leaf(x, dr, dc))
}

fn translate_leaf(e: &Expr, dr: i64, dc: i64) -> Expr {
    match e {
        Expr::Ref(r) => {
            let mv = |c: Coord, d: i64, max: u32| -> Option<Coord> {
                if c.abs {
                    return Some(c);
                }
                let v = c.idx as i64 + d;
                if v < 0 || v >= max as i64 {
                    None
                } else {
                    Some(Coord { idx: v as u32, abs: false })
                }
            };
            let (r0, r1, c0, c1) = match r.kind {
                RefKind::Cols => (Some(r.r0), Some(r.r1), mv(r.c0, dc, MAX_COLS), mv(r.c1, dc, MAX_COLS)),
                RefKind::Rows => (mv(r.r0, dr, MAX_ROWS), mv(r.r1, dr, MAX_ROWS), Some(r.c0), Some(r.c1)),
                _ => (mv(r.r0, dr, MAX_ROWS), mv(r.r1, dr, MAX_ROWS), mv(r.c0, dc, MAX_COLS), mv(r.c1, dc, MAX_COLS)),
            };
            match (r0, r1, c0, c1) {
                (Some(r0), Some(r1), Some(c0), Some(c1)) => Expr::Ref(RefExpr { r0, r1, c0, c1, ..r.clone() }),
                _ => Expr::Err(XlError::Ref),
            }
        }
        Expr::Func(n, a) => Expr::Func(n.clone(), a.iter().map(|x| translate(x, dr, dc)).collect()),
        Expr::Call(c, a) => Expr::Call(Box::new(translate(c, dr, dc)), a.iter().map(|x| translate(x, dr, dc)).collect()),
        other => other.clone(),
    }
}

/// Visit every reference in an expression.
pub fn for_each_ref(e: &Expr, f: &mut dyn FnMut(&RefExpr)) {
    walk(e, &mut |x| {
        if let Expr::Ref(r) = x {
            f(r)
        }
    });
}

/// Visit every function name in an expression.
pub fn for_each_func(e: &Expr, f: &mut dyn FnMut(&str)) {
    walk(e, &mut |x| {
        if let Expr::Func(n, _) = x {
            f(n)
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(s: &str) -> String {
        to_string(&parse(s).unwrap(), false)
    }

    #[test]
    fn precedence() {
        assert_eq!(rt("=1+2*3"), "1+2*3");
        assert_eq!(rt("(1+2)*3"), "(1+2)*3");
        assert_eq!(rt("-2^2"), "-2^2");
        assert!(matches!(parse("-2^2").unwrap(), Expr::Bin(BinOp::Pow, ..)));
        assert!(matches!(parse("2^3^2").unwrap(), Expr::Bin(BinOp::Pow, ref a, _) if matches!(**a, Expr::Bin(BinOp::Pow, ..))));
        assert_eq!(rt("1&2=\"12\""), "1&2=\"12\"");
        assert!(matches!(parse("1&2=\"12\"").unwrap(), Expr::Bin(BinOp::Eq, ..)));
        assert_eq!(rt("50%"), "50%");
        assert_eq!(rt("1-(2-3)"), "1-(2-3)");
        assert_eq!(rt("(1-2)-3"), "1-2-3");
    }

    #[test]
    fn references() {
        assert_eq!(rt("A1+$B$2"), "A1+$B$2");
        assert_eq!(rt("SUM(A1:B3)"), "SUM(A1:B3)");
        assert_eq!(rt("SUM(A:A)"), "SUM(A:A)");
        assert_eq!(rt("SUM($1:$3)"), "SUM($1:$3)");
        assert_eq!(rt("SUM(2:2)"), "SUM(2:2)");
        assert_eq!(rt("'My Sheet'!A1"), "'My Sheet'!A1");
        assert_eq!(rt("Sheet2!A1:B2"), "Sheet2!A1:B2");
        assert_eq!(rt("SUM(Sheet1:Sheet3!A1)"), "SUM(Sheet1:Sheet3!A1)");
        assert_eq!(rt("INDEX(A1:A5,2):A5"), "INDEX(A1:A5,2):A5");
        assert!(matches!(parse("A1:B2 B1:C3").unwrap(), Expr::Bin(BinOp::Isect, ..)));
        assert!(matches!(parse("SUM((A1,B2))").unwrap(), Expr::Func(_, ref a) if matches!(a[0], Expr::Bin(BinOp::Union, ..))));
        assert!(matches!(parse("MyName").unwrap(), Expr::Name(None, _)));
        assert!(matches!(parse("Sheet1!MyName").unwrap(), Expr::Name(Some(_), _)));
    }

    #[test]
    fn functions_and_literals() {
        assert_eq!(rt("_xlfn.XLOOKUP(1,A:A,B:B)"), "XLOOKUP(1,A:A,B:B)");
        assert_eq!(to_string(&parse("XLOOKUP(1,A:A,B:B)").unwrap(), true), "_xlfn.XLOOKUP(1,A:A,B:B)");
        // Prefixes as Excel 16 saves them (bench/office_check.py compares).
        assert_eq!(to_string(&parse("PERCENTRANK.INC(A1:A9,4)").unwrap(), true), "_xlfn.PERCENTRANK.INC(A1:A9,4)");
        assert_eq!(to_string(&parse("ISFORMULA(A1)").unwrap(), true), "_xlfn.ISFORMULA(A1)");
        assert_eq!(to_string(&parse("STDEVA(A1:A9)").unwrap(), true), "STDEVA(A1:A9)");
        // Arguments that must be cell ranges, as in Excel.
        for bad in [
            "RANK(3,{1,3,5})",
            "RANK.AVG(3,A1:A3*1)",
            "SUMIF({1,2,3},\">1\")",
            "SUMIFS(A1:A3,{1,2,3},\">1\")",
            "COUNTIFS({1,2},1)",
            "SUBTOTAL(9,{1,2})",
            "ROW({1,2})",
            "1+SUM(COUNTIF({1},1))",
        ] {
            assert!(parse_entered(bad).is_err(), "{bad}");
        }
        for good in [
            "RANK(2,(A1:A2,A3))",
            "RANK(2,IF(TRUE,A1:A3))",
            "RANK(2,OFFSET(A1,0,0,3))",
            "SUMIF(A1:A3,\">1\")",
            "SUMIF(A1:A3,\">1\",B1:B3)",
            "ROW()",
            "ROWS({1,2})",
            "COUNTIFS(A1:A3,\">1\",Sheet2!B:B,1)",
            "SUMIFS(Total,Region,\"East\")",
        ] {
            assert!(parse_entered(good).is_ok(), "{good}");
        }
        // One pair of parentheses, as typed.
        assert_eq!(rt("-(2^2)"), "-(2^2)");
        assert_eq!(rt("--(A1=\"x\")"), "--(A1=\"x\")");
        assert_eq!(rt("(1+2)%"), "(1+2)%");
        assert_eq!(rt("AREAS((A1:B2,D1:E2,G5))"), "AREAS((A1:B2,D1:E2,G5))");
        // Digits after the 15th significant one are dropped, as in Excel.
        assert_eq!(rt("0.1234567890123456"), "0.123456789012345");
        assert_eq!(rt("12345678901234567890"), "12345678901234500000");
        assert_eq!(rt("IF(A1,,1)"), "IF(A1,,1)");
        assert_eq!(rt("NOW()"), "NOW()");
        assert_eq!(rt("{1,2;3,-4}"), "{1,2;3,-4}");
        assert_eq!(rt("\"a\"\"b\""), "\"a\"\"b\"");
        assert_eq!(rt("#N/A"), "#N/A");
        assert_eq!(rt("true"), "TRUE");
        assert_eq!(rt("1.5E+3"), "1500");
        assert_eq!(rt("@A1:A3"), "A1:A3");
    }

    #[test]
    fn errors() {
        assert!(parse("1+").is_err());
        assert!(parse("SUM(1,2").is_err());
        assert!(parse("\"abc").is_err());
        assert!(parse("{1,2;3}").is_err());
        assert!(parse("Table1[Col]").is_err());
        assert!(parse("1 2").is_err());
    }

    #[test]
    fn lambda_syntax() {
        let file = |s: &str| to_string(&parse(s).unwrap(), true);
        // Called at once, also when the result is called again.
        assert_eq!(rt("LAMBDA(x,x*2)(5)"), "LAMBDA(x,x*2)(5)");
        assert!(matches!(parse("LAMBDA(x,x*2)(5)").unwrap(), Expr::Call(..)));
        assert_eq!(rt("LAMBDA(x,LAMBDA(y,x+y))(1)(2)"), "LAMBDA(x,LAMBDA(y,x+y))(1)(2)");
        assert_eq!(rt("LAMBDA(42)()"), "LAMBDA(42)()");
        assert!(parse("LAMBDA(x,x) (5)").is_err());
        // As Excel stores them: _xlfn. on the functions, _xlpm. on every
        // use of a parameter, also a parameter that is called.
        assert_eq!(file("LAMBDA(x,x*2)(5)"), "_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2)(5)");
        assert_eq!(file("LET(f,LAMBDA(x,x+1),f(3))"), "_xlfn.LET(_xlpm.f,_xlfn.LAMBDA(_xlpm.x,_xlpm.x+1),_xlpm.f(3))");
        assert_eq!(file("MAP(A1:A3,LAMBDA(a,a*2))"), "_xlfn.MAP(A1:A3,_xlfn.LAMBDA(_xlpm.a,_xlpm.a*2))");
        assert_eq!(
            file("REDUCE(,A1:A3,LAMBDA(acc,v,acc+v))+SCAN(0,A1:A3,LAMBDA(a,b,a+b))"),
            "_xlfn.REDUCE(,A1:A3,_xlfn.LAMBDA(_xlpm.acc,_xlpm.v,_xlpm.acc+_xlpm.v))+_xlfn.SCAN(0,A1:A3,_xlfn.LAMBDA(_xlpm.a,_xlpm.b,_xlpm.a+_xlpm.b))"
        );
        assert_eq!(file("BYROW(A1:B2,LAMBDA(r,SUM(r)))"), "_xlfn.BYROW(A1:B2,_xlfn.LAMBDA(_xlpm.r,SUM(_xlpm.r)))");
        assert_eq!(file("BYCOL(A1:B2,LAMBDA(c,MAX(c)))"), "_xlfn.BYCOL(A1:B2,_xlfn.LAMBDA(_xlpm.c,MAX(_xlpm.c)))");
        assert_eq!(file("MAKEARRAY(2,2,LAMBDA(r,c,r*c))"), "_xlfn.MAKEARRAY(2,2,_xlfn.LAMBDA(_xlpm.r,_xlpm.c,_xlpm.r*_xlpm.c))");
        assert_eq!(file("LAMBDA(x,y,ISOMITTED(y))(1,)"), "_xlfn.LAMBDA(_xlpm.x,_xlpm.y,_xlfn.ISOMITTED(_xlpm.y))(1,)");
        // Parameters are in scope inside their LAMBDA only.
        assert_eq!(file("LAMBDA(x,x)(1)+x"), "_xlfn.LAMBDA(_xlpm.x,_xlpm.x)(1)+x");
        // A parameter named like a function does not take over the function.
        assert_eq!(file("LET(sum,5,SUM(sum,1))"), "_xlfn.LET(_xlpm.sum,5,SUM(_xlpm.sum,1))");
        // Read back from the file form.
        assert_eq!(rt("_xlfn.LET(_xlpm.f,_xlfn.LAMBDA(_xlpm.x,_xlpm.x+1),_xlpm.f(3))"), "LET(f,LAMBDA(x,x+1),f(3))");
        // Names that are not Excel functions keep their case; functions are upper case.
        assert_eq!(rt("myFunc(1)+sum(2)+lambda(x,x)(3)"), "myFunc(1)+SUM(2)+LAMBDA(x,x)(3)");
    }

    #[test]
    fn lambda_parameters() {
        for bad in [
            "LAMBDA(A1,1)",
            "LAMBDA(x,x,1)",
            "LAMBDA(x,X,1)",
            "LAMBDA(a.b,1)",
            "LAMBDA(1,2)",
            "LAMBDA(\"x\",1)",
            "LAMBDA(TRUE,1)",
            "LAMBDA(RC,1)",
            "LAMBDA(R1C1,1)",
            "LAMBDA()",
            "LAMBDA(,1)",
            "LAMBDA(Sheet1!x,1)",
            "1+LAMBDA(x,LAMBDA(x1,y,A2,1))(1)",
        ] {
            assert!(parse_entered(bad).is_err(), "{bad}");
        }
        for good in ["LAMBDA(x,y,x+y)(1,)", "LAMBDA(r,c,r*c)", "LAMBDA(_a,\\b,c2d,x?,1)", "LAMBDA(1)", "LAMBDA(rate,cost,rate*cost)"] {
            assert!(parse_entered(good).is_ok(), "{good}");
        }
        let many: Vec<String> = (0..254).map(|i| format!("p_{i}")).collect();
        assert!(parse_entered(&format!("LAMBDA({},1)", many.join(","))).is_err());
        assert!(parse_entered(&format!("LAMBDA({},1)", many[..253].join(","))).is_ok());
        assert!(valid_param_name("x") && valid_param_name("Total_2") && !valid_param_name("XFD1") && !valid_param_name("R2C3") && !valid_param_name("rc"));
    }

    #[test]
    fn translation() {
        let e = parse("A1+$B1+C$1+$D$1+SUM(A1:A3)").unwrap();
        assert_eq!(to_string(&translate(&e, 2, 1), false), "B3+$B3+D$1+$D$1+SUM(B3:B5)");
        let e = parse("A1").unwrap();
        assert_eq!(to_string(&translate(&e, -1, 0), false), "#REF!");
    }
}
