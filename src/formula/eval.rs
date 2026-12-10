//! Formula evaluation and workbook recalculation.
//!
//! Recalculation is demand driven with an explicit stack instead of recursion:
//! a formula that reads a formula cell which has not been computed yet stops,
//! records that dependency, and is retried once the dependency is done. This
//! handles dynamic references (OFFSET, INDIRECT, INDEX ranges) exactly, can't
//! overflow the call stack on long chains, and detects circular references
//! when a formula reads a cell that is still being computed further down the
//! stack. Every reference a formula actually read is recorded, giving the
//! dependency graph used by `inspect`.

use super::parse::{for_each_func, parse, BinOp, Expr, RefExpr, RefKind, XlError};
use crate::sheet::num::{number_to_text, parse_number};
use crate::sheet::refs::{cell_name, quote_sheet, Rect};
use crate::sheet::{dates, Value, Workbook};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

pub type R = Result<V, XlError>;
pub type Key = (u32, u32, u32);

/// A rectangular reference on a sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Area {
    pub sheet: u32,
    pub r0: u32,
    pub c0: u32,
    pub r1: u32,
    pub c1: u32,
}

impl Area {
    pub fn rows(&self) -> usize {
        (self.r1 - self.r0 + 1) as usize
    }
    pub fn cols(&self) -> usize {
        (self.c1 - self.c0 + 1) as usize
    }
    pub fn is_cell(&self) -> bool {
        self.r0 == self.r1 && self.c0 == self.c1
    }
    pub fn rect(&self) -> Rect {
        Rect { r0: self.r0, c0: self.c0, r1: self.r1, c1: self.c1 }
    }
    pub fn contains(&self, k: Key) -> bool {
        k.0 == self.sheet && k.1 >= self.r0 && k.1 <= self.r1 && k.2 >= self.c0 && k.2 <= self.c1
    }
}

/// A 2-D array of scalar values, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct Arr {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<V>,
}

impl Arr {
    pub fn new(rows: usize, cols: usize, data: Vec<V>) -> Arr {
        Arr { rows, cols, data }
    }
    pub fn get(&self, r: usize, c: usize) -> &V {
        // Broadcast single rows/columns, out-of-range is #N/A.
        let rr = if self.rows == 1 { 0 } else { r };
        let cc = if self.cols == 1 { 0 } else { c };
        if rr >= self.rows || cc >= self.cols {
            return &NA_VALUE.0;
        }
        &self.data[rr * self.cols + cc]
    }
}

/// A shared `#N/A` value for out-of-range array reads.
struct SyncV(V);
// SAFETY: the wrapped value is an error variant that holds no `Rc`, so sharing
// it between threads cannot touch a reference count.
unsafe impl Sync for SyncV {}
static NA_VALUE: SyncV = SyncV(V::Err(XlError::NA));

/// An evaluation result.
#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Blank,
    Num(f64),
    Str(String),
    Bool(bool),
    Err(XlError),
    Arr(Rc<Arr>),
    Ref(Area),
    Refs(Rc<Vec<Area>>),
    /// A LAMBDA that has not been called. As a cell's result it is `#CALC!`.
    Lambda(Rc<Lambda>),
}

/// A LAMBDA value: its parameters, its calculation, and the LET and LAMBDA
/// names it can see where it was written.
#[derive(Debug, PartialEq)]
pub struct Lambda {
    pub params: Vec<String>,
    pub body: Expr,
    pub scope: Vec<Binding>,
}

/// A LET name or LAMBDA parameter and its value. `omitted` marks a LAMBDA
/// argument left empty in the call (`f(1,)`), for ISOMITTED.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub name: String,
    pub value: V,
    pub omitted: bool,
}

/// Nested LAMBDA calls allowed before a call gives `#NUM!` (Excel: "too many
/// recursive calls"). Excel does not document its own limit. WebAssembly
/// allows fewer: see [`MAX_EVAL_NESTING`].
pub const MAX_LAMBDA_DEPTH: u32 = if cfg!(target_arch = "wasm32") { 128 } else { 1024 };

/// Nested evaluations in progress at which a LAMBDA call or the use of a
/// defined name gives `#NUM!`. It is checked only there, never inside one
/// formula: a formula within Excel's limits is always calculated (its
/// operators and signs take no evaluations of their own, and its functions
/// nest at most 65 deep), while LAMBDA recursion and names that use names
/// stop here. Only WebAssembly needs it: there the call frames live on the
/// JavaScript engine's stack (984 KB by default in Node.js), which the stack
/// budget below cannot see. One level measured up to 0.54 KB of that stack
/// in Node.js, so 400 levels use about a quarter of it. Natively there is
/// no such limit: the stack budget is the guard.
pub const MAX_EVAL_NESTING: Option<u32> = if cfg!(target_arch = "wasm32") { Some(400) } else { None };

/// Stack that nested LAMBDA calls may use, counted from where the
/// calculation started. A call beyond it gives `#NUM!` instead of
/// overflowing the stack. The default suits a 1 MiB stack; the tinyoffice
/// binary and the WebAssembly module run on larger stacks and raise it.
static STACK_BUDGET: AtomicUsize = AtomicUsize::new(512 * 1024);

/// Set how many bytes of stack nested LAMBDA calls may use (see
/// [`MAX_LAMBDA_DEPTH`] for the fixed limit that normally applies first).
pub fn set_stack_budget(bytes: usize) {
    STACK_BUDGET.store(bytes, AtomicOrdering::Relaxed);
}

/// An address on the current stack.
#[inline(never)]
fn stack_pos() -> usize {
    let marker = 0u8;
    std::hint::black_box(&marker) as *const u8 as usize
}

impl V {
    pub fn from_value(v: &Value) -> V {
        match v {
            Value::Empty => V::Blank,
            Value::Number(n) => V::Num(*n),
            Value::Text(s) => V::Str(s.clone()),
            Value::Bool(b) => V::Bool(*b),
            Value::Error(e) => V::Err(*e),
        }
    }

    /// Scalar to cell value (blank becomes 0, as a formula showing an empty cell does).
    pub fn to_value(&self) -> Value {
        match self {
            V::Blank => Value::Number(0.0),
            V::Num(n) => {
                if n.is_finite() {
                    Value::Number(if *n == 0.0 { 0.0 } else { *n })
                } else {
                    Value::Error(XlError::Num)
                }
            }
            V::Str(s) => Value::Text(s.clone()),
            V::Bool(b) => Value::Bool(*b),
            V::Err(e) => Value::Error(*e),
            V::Arr(a) => a.data.first().map(|v| v.to_value()).unwrap_or(Value::Error(XlError::Value)),
            V::Ref(_) | V::Refs(_) => Value::Error(XlError::Value),
            V::Lambda(_) => Value::Error(XlError::Calc),
        }
    }

    pub fn is_err(&self) -> bool {
        matches!(self, V::Err(_))
    }

    pub fn num(n: f64) -> R {
        if n.is_finite() {
            Ok(V::Num(n))
        } else {
            Err(XlError::Num)
        }
    }
}

// ------------------------------------------------------------------ scalar coercion

pub fn to_num(v: &V) -> Result<f64, XlError> {
    match v {
        V::Num(n) => Ok(*n),
        V::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        V::Blank => Ok(0.0),
        V::Str(s) => text_to_num(s).ok_or(XlError::Value),
        V::Err(e) => Err(*e),
        V::Arr(a) => to_num(a.data.first().unwrap_or(&V::Err(XlError::Value))),
        V::Ref(_) | V::Refs(_) | V::Lambda(_) => Err(XlError::Value),
    }
}

/// Text to number as arithmetic coerces it: numbers, percentages, currency, dates and times.
pub fn text_to_num(s: &str) -> Option<f64> {
    if let Some(n) = parse_number(s) {
        return Some(n);
    }
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(d) = dates::parse_date(t, false) {
        return Some(d);
    }
    dates::parse_time(t)
}

pub fn to_text(v: &V) -> Result<String, XlError> {
    match v {
        V::Num(n) => Ok(number_to_text(*n)),
        V::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.into()),
        V::Blank => Ok(String::new()),
        V::Str(s) => Ok(s.clone()),
        V::Err(e) => Err(*e),
        V::Arr(a) => to_text(a.data.first().unwrap_or(&V::Err(XlError::Value))),
        V::Ref(_) | V::Refs(_) | V::Lambda(_) => Err(XlError::Value),
    }
}

pub fn to_bool(v: &V) -> Result<bool, XlError> {
    match v {
        V::Bool(b) => Ok(*b),
        V::Num(n) => Ok(*n != 0.0),
        V::Blank => Ok(false),
        V::Str(s) => {
            if s.eq_ignore_ascii_case("TRUE") {
                Ok(true)
            } else if s.eq_ignore_ascii_case("FALSE") {
                Ok(false)
            } else {
                Err(XlError::Value)
            }
        }
        V::Err(e) => Err(*e),
        V::Arr(a) => to_bool(a.data.first().unwrap_or(&V::Err(XlError::Value))),
        V::Ref(_) | V::Refs(_) | V::Lambda(_) => Err(XlError::Value),
    }
}

/// Excel ordering for comparisons: numbers < text < logicals; text is case-insensitive.
pub fn compare(a: &V, b: &V) -> Result<std::cmp::Ordering, XlError> {
    use std::cmp::Ordering::*;
    if let V::Err(e) = a {
        return Err(*e);
    }
    if let V::Err(e) = b {
        return Err(*e);
    }
    let rank = |v: &V| match v {
        V::Num(_) => 0,
        V::Str(_) => 1,
        V::Bool(_) => 2,
        _ => 0,
    };
    let (a, b) = match (a, b) {
        (V::Blank, V::Blank) => return Ok(Equal),
        (V::Blank, V::Str(_)) => (V::Str(String::new()), b.clone()),
        (V::Blank, V::Bool(_)) => (V::Bool(false), b.clone()),
        (V::Blank, _) => (V::Num(0.0), b.clone()),
        (V::Str(_), V::Blank) => (a.clone(), V::Str(String::new())),
        (V::Bool(_), V::Blank) => (a.clone(), V::Bool(false)),
        (_, V::Blank) => (a.clone(), V::Num(0.0)),
        _ => (a.clone(), b.clone()),
    };
    let (ra, rb) = (rank(&a), rank(&b));
    if ra != rb {
        return Ok(ra.cmp(&rb));
    }
    Ok(match (&a, &b) {
        (V::Num(x), V::Num(y)) => x.partial_cmp(y).unwrap_or(Equal),
        (V::Str(x), V::Str(y)) => cmp_text(x, y),
        (V::Bool(x), V::Bool(y)) => x.cmp(y),
        _ => Equal,
    })
}

pub fn cmp_text(x: &str, y: &str) -> std::cmp::Ordering {
    let xl = x.to_lowercase();
    let yl = y.to_lowercase();
    xl.cmp(&yl)
}

// ------------------------------------------------------------------ options / report

#[derive(Clone, Debug)]
pub struct CalcOptions {
    /// Serial date-time used by NOW() and TODAY(). `None` means "unknown":
    /// those functions then return #N/A rather than a non-reproducible value.
    pub now: Option<f64>,
    /// Seed for RAND()/RANDBETWEEN(), so recalculation is reproducible.
    pub seed: u64,
}

impl Default for CalcOptions {
    fn default() -> Self {
        CalcOptions { now: None, seed: 0x9E37_79B9_7F4A_7C15 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CalcReport {
    pub formulas: usize,
    /// (cell, error) for every formula whose result is an error value.
    pub errors: Vec<(String, String)>,
    /// Each circular chain found, as cell names.
    pub circular: Vec<Vec<String>>,
    /// (cell, message) for formulas that failed to parse.
    pub parse_errors: Vec<(String, String)>,
    /// Function names that are not implemented.
    pub unknown_functions: Vec<String>,
    /// Cells whose formulas call volatile functions.
    pub volatile: usize,
}

// ------------------------------------------------------------------ evaluator

pub(crate) struct FInfo {
    pub ast: Rc<Expr>,
    pub array: Option<Rect>,
    /// Dynamic-array formula: array results spill.
    pub dynamic: bool,
}

/// Last row and column index of a worksheet.
const MAX_ROW: u32 = 1_048_575;
const MAX_COL: u32 = 16_383;

pub struct Ctx<'a> {
    pub wb: &'a Workbook,
    pub date1904: bool,
    pub(crate) formulas: HashMap<Key, FInfo>,
    results: HashMap<Key, Value>,
    arrays: HashMap<Key, Rc<Arr>>,
    members: HashMap<Key, Key>,
    on_stack: HashSet<Key>,
    stack: Vec<Key>,
    pending: Vec<Key>,
    saw_cycle: Option<Key>,
    pub cur: Key,
    pub array_mode: bool,
    name_depth: u32,
    names: HashMap<(Option<usize>, String), Option<Rc<Expr>>>,
    rng: u64,
    pub now: Option<f64>,
    data_ranges: Vec<Option<Rect>>,
    /// Areas each formula read (dependency graph).
    pub deps: HashMap<Key, Vec<Area>>,
    recording: bool,
    pub(crate) circular: Vec<Vec<Key>>,
    pub(crate) unknown: HashSet<String>,
    /// Spill range of each dynamic-array formula that spilled in this pass.
    pub(crate) spill_rect: HashMap<Key, Rect>,
    /// Cell -> the formula whose spill covers it in this pass.
    spill_of: HashMap<Key, Key>,
    /// Cell -> the formula whose spill covered it in the previous pass.
    spill_hint: HashMap<Key, Key>,
    /// The spill ranges `spill_hint` was built from.
    pub(crate) hint_rects: HashMap<Key, Rect>,
    /// Cells covered by a current or previous spill (for range scans).
    spill_cells: BTreeSet<Key>,
    /// Cells in a circular chain: their value is 0, as in Excel with
    /// iterative calculation off.
    pub(crate) fixed_zero: HashSet<Key>,
    /// LET bindings, innermost last.
    pub(crate) let_scope: Vec<Binding>,
    /// LAMBDA calls in progress.
    lambda_depth: u32,
    /// Nested `eval` calls in progress.
    eval_depth: u32,
    /// Stack position when this context was made.
    stack_base: usize,
}

pub const VOLATILE: &[&str] = &["NOW", "TODAY", "RAND", "RANDBETWEEN", "OFFSET", "INDIRECT", "RANDARRAY"];

impl<'a> Ctx<'a> {
    pub fn new(wb: &'a Workbook, opts: &CalcOptions) -> Ctx<'a> {
        let data_ranges = wb.sheets.iter().map(|s| s.data_range()).collect();
        Ctx {
            wb,
            date1904: wb.date1904,
            formulas: HashMap::new(),
            results: HashMap::new(),
            arrays: HashMap::new(),
            members: HashMap::new(),
            on_stack: HashSet::new(),
            stack: Vec::new(),
            pending: Vec::new(),
            saw_cycle: None,
            cur: (0, 0, 0),
            array_mode: false,
            name_depth: 0,
            names: HashMap::new(),
            rng: opts.seed | 1,
            now: opts.now,
            data_ranges,
            deps: HashMap::new(),
            recording: false,
            circular: Vec::new(),
            unknown: HashSet::new(),
            spill_rect: HashMap::new(),
            spill_of: HashMap::new(),
            spill_hint: HashMap::new(),
            hint_rects: HashMap::new(),
            spill_cells: BTreeSet::new(),
            fixed_zero: HashSet::new(),
            let_scope: Vec::new(),
            lambda_depth: 0,
            eval_depth: 0,
            stack_base: stack_pos(),
        }
    }

    /// Use these spill ranges (anchor -> range) as the starting guess of
    /// where dynamic arrays spill, replacing the ones read from the sheets.
    pub(crate) fn set_spill_hints(&mut self, rects: &HashMap<Key, Rect>) {
        self.spill_hint.clear();
        self.hint_rects.clear();
        self.spill_cells.clear();
        let mut v: Vec<(&Key, &Rect)> = rects.iter().collect();
        v.sort();
        for (k, r) in v {
            self.add_hint(*k, *r);
        }
    }

    fn add_hint(&mut self, anchor: Key, rect: Rect) {
        if rect.rows() * rect.cols() <= 1 {
            return;
        }
        self.hint_rects.insert(anchor, rect);
        for r in rect.r0..=rect.r1 {
            for c in rect.c0..=rect.c1 {
                let k = (anchor.0, r, c);
                if k != anchor {
                    self.spill_hint.entry(k).or_insert(anchor);
                    self.spill_cells.insert(k);
                }
            }
        }
        // Whole-column references are clipped to the data; include the spill.
        if let Some(slot) = self.data_ranges.get_mut(anchor.0 as usize) {
            *slot = Some(match *slot {
                Some(d) => Rect { r0: d.r0.min(rect.r0), c0: d.c0.min(rect.c0), r1: d.r1.max(rect.r1), c1: d.c1.max(rect.c1) },
                None => rect,
            });
        }
    }

    /// Parse all formulas in the workbook. Returns parse errors.
    pub(crate) fn load_formulas(&mut self) -> Vec<(Key, String)> {
        let mut errs = Vec::new();
        for (si, sheet) in self.wb.sheets.iter().enumerate() {
            for (r, c, cell) in sheet.cells() {
                if let Some(f) = &cell.formula {
                    let key = (si as u32, r, c);
                    match parse(f) {
                        Ok(ast) if cell.dynamic => {
                            if let Some(rect) = cell.array {
                                self.add_hint(key, rect);
                            }
                            self.formulas.insert(key, FInfo { ast: Rc::new(ast), array: None, dynamic: true });
                        }
                        Ok(ast) => {
                            if let Some(rect) = cell.array {
                                for rr in rect.r0..=rect.r1 {
                                    for cc in rect.c0..=rect.c1 {
                                        if (rr, cc) != (r, c) {
                                            self.members.insert((si as u32, rr, cc), key);
                                        }
                                    }
                                }
                            }
                            self.formulas.insert(key, FInfo { ast: Rc::new(ast), array: cell.array, dynamic: false });
                        }
                        Err(e) => {
                            errs.push((key, e.0));
                            self.results.insert(key, Value::Error(XlError::Name));
                        }
                    }
                }
            }
        }
        errs
    }

    pub fn next_rand(&mut self) -> f64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (v >> 11) as f64 / (1u64 << 53) as f64
    }

    // -------------------------------------------------------------- cell access

    fn record(&mut self, a: Area) {
        if self.recording {
            let cur = self.cur;
            let v = self.deps.entry(cur).or_default();
            if !v.contains(&a) && v.len() < 4096 {
                v.push(a);
            }
        }
    }

    /// Value of one cell, computing it first if it is an uncomputed formula.
    pub fn cell(&mut self, sheet: u32, r: u32, c: u32) -> V {
        let key = (sheet, r, c);
        if let Some(&master) = self.members.get(&key) {
            if let Some(a) = self.arrays.get(&master) {
                let rect = self.formulas.get(&master).and_then(|f| f.array).unwrap_or(Rect::cell(r, c));
                return a.get((r - rect.r0) as usize, (c - rect.c0) as usize).clone();
            }
            return self.need(master);
        }
        if self.formulas.contains_key(&key) {
            if let Some(v) = self.results.get(&key) {
                return V::from_value(v);
            }
            return self.need(key);
        }
        if let Some(&anchor) = self.spill_of.get(&key) {
            return self.spill_value(anchor, key);
        }
        if let Some(v) = self.results.get(&key) {
            return V::from_value(v);
        }
        let s = match self.wb.sheets.get(sheet as usize) {
            Some(s) => s,
            None => return V::Err(XlError::Ref),
        };
        match s.get(r, c) {
            // Entered values win; spill output from an earlier calculation does not.
            Some(cell) if !cell.spilled && !cell.value.is_empty() => V::from_value(&cell.value),
            _ => {
                if let Some(&anchor) = self.spill_hint.get(&key) {
                    if !self.results.contains_key(&anchor) && self.formulas.contains_key(&anchor) {
                        return self.need(anchor);
                    }
                    if let Some(&a) = self.spill_of.get(&key) {
                        return self.spill_value(a, key);
                    }
                }
                V::Blank
            }
        }
    }

    fn spill_value(&self, anchor: Key, key: Key) -> V {
        match (self.arrays.get(&anchor), self.spill_rect.get(&anchor)) {
            (Some(a), Some(rect)) => a.get((key.1 - rect.r0) as usize, (key.2 - rect.c0) as usize).clone(),
            _ => V::Blank,
        }
    }

    /// Spill range of the dynamic-array formula at `anchor` (computing it
    /// first if needed), for the `A1#` operator.
    pub fn spill_area(&mut self, anchor: Key) -> V {
        if self.formulas.get(&anchor).is_some_and(|f| f.dynamic) {
            if !self.results.contains_key(&anchor) {
                return self.need(anchor);
            }
            if let Some(r) = self.spill_rect.get(&anchor) {
                return V::Ref(Area { sheet: anchor.0, r0: r.r0, c0: r.c0, r1: r.r1, c1: r.c1 });
            }
            if matches!(self.results.get(&anchor), Some(Value::Error(XlError::Spill))) {
                return V::Err(XlError::Spill);
            }
            return V::Ref(Area { sheet: anchor.0, r0: anchor.1, c0: anchor.2, r1: anchor.1, c1: anchor.2 });
        }
        V::Err(XlError::Ref)
    }

    fn need(&mut self, key: Key) -> V {
        if self.on_stack.contains(&key) {
            if self.pending.is_empty() && self.saw_cycle.is_none() {
                self.saw_cycle = Some(key);
            }
            // Excel shows 0 for the cell that closes a loop (iteration off).
            return V::Num(0.0);
        }
        if !self.pending.contains(&key) {
            self.pending.push(key);
        }
        V::Err(XlError::NA)
    }

    /// Visit the non-empty cells of an area in row-major order.
    pub fn for_each(&mut self, a: Area, f: &mut dyn FnMut(&mut Ctx<'a>, u32, u32, V)) {
        self.record(a);
        let sheet = match self.wb.sheets.get(a.sheet as usize) {
            Some(s) => s,
            None => return,
        };
        let wb_sheet: &'a crate::sheet::Sheet = sheet;
        // Collect coordinates first: the closure needs &mut self.
        let mut coords: Vec<(u32, u32)> = Vec::new();
        for (r, row) in wb_sheet.rows.range(a.r0..=a.r1) {
            for (c, _) in row.cells.range(a.c0..=a.c1) {
                coords.push((*r, *c));
            }
        }
        if !self.spill_cells.is_empty() {
            let before = coords.len();
            for k in self.spill_cells.range((a.sheet, a.r0, 0)..=(a.sheet, a.r1, u32::MAX)) {
                if k.2 >= a.c0 && k.2 <= a.c1 {
                    coords.push((k.1, k.2));
                }
            }
            if coords.len() > before {
                coords.sort_unstable();
                coords.dedup();
            }
        }
        for (r, c) in coords {
            let v = self.cell(a.sheet, r, c);
            f(self, r, c, v);
        }
    }

    /// Clip an area's far edge to the sheet's data so whole-column references stay cheap.
    pub fn clip(&self, a: Area) -> Area {
        match self.data_ranges.get(a.sheet as usize).copied().flatten() {
            Some(d) => Area { r1: a.r1.min(d.r1.max(a.r0)), c1: a.c1.min(d.c1.max(a.c0)), ..a },
            None => Area { r1: a.r0, c1: a.c0, ..a },
        }
    }

    /// Implicit intersection of a multi-cell area with the current cell.
    pub fn implicit(&mut self, a: Area) -> V {
        if a.is_cell() {
            self.record(a);
            return self.cell(a.sheet, a.r0, a.c0);
        }
        let (_, r, c) = self.cur;
        if a.c0 == a.c1 && r >= a.r0 && r <= a.r1 {
            self.record(Area { r0: r, r1: r, ..a });
            return self.cell(a.sheet, r, a.c0);
        }
        if a.r0 == a.r1 && c >= a.c0 && c <= a.c1 {
            self.record(Area { c0: c, c1: c, ..a });
            return self.cell(a.sheet, a.r0, c);
        }
        V::Err(XlError::Value)
    }

    /// Materialise an area as an array (clipped to the data range).
    pub fn area_arr(&mut self, a: Area) -> Rc<Arr> {
        self.record(a);
        let a2 = self.clip(a);
        let (rows, cols) = (a2.rows(), a2.cols());
        if rows.saturating_mul(cols) > 5_000_000 {
            return Rc::new(Arr::new(1, 1, vec![V::Err(XlError::Num)]));
        }
        let mut data = Vec::with_capacity(rows * cols);
        for r in a2.r0..=a2.r1 {
            for c in a2.c0..=a2.c1 {
                data.push(self.cell(a.sheet, r, c));
            }
        }
        Rc::new(Arr::new(rows, cols, data))
    }

    /// Dereference to a scalar or array (no references left).
    pub fn deref(&mut self, v: V) -> V {
        match v {
            V::Ref(a) => {
                if a.is_cell() {
                    self.record(a);
                    self.cell(a.sheet, a.r0, a.c0)
                } else if self.array_mode {
                    V::Arr(self.area_arr(a))
                } else {
                    self.implicit(a)
                }
            }
            V::Refs(_) => V::Err(XlError::Value),
            other => other,
        }
    }

    /// Dereference to a single scalar.
    pub fn scalar(&mut self, v: V) -> V {
        match self.deref(v) {
            V::Arr(a) => a.data.first().cloned().unwrap_or(V::Err(XlError::Value)),
            other => other,
        }
    }

    // -------------------------------------------------------------- expressions

    fn sheet_of(&self, name: &Option<String>) -> Option<u32> {
        match name {
            None => Some(self.cur.0),
            Some(n) => self.wb.sheet_index(n).map(|i| i as u32),
        }
    }

    fn ref_value(&mut self, r: &RefExpr) -> V {
        let s0 = match self.sheet_of(&r.sheet) {
            Some(s) => s,
            None => return V::Err(XlError::Ref),
        };
        let mk = |sheet: u32| Area { sheet, r0: r.r0.idx.min(r.r1.idx), c0: r.c0.idx.min(r.c1.idx), r1: r.r0.idx.max(r.r1.idx), c1: r.c0.idx.max(r.c1.idx) };
        if let Some(s2) = &r.sheet2 {
            let s1 = match self.wb.sheet_index(s2) {
                Some(s) => s as u32,
                None => return V::Err(XlError::Ref),
            };
            let (a, b) = (s0.min(s1), s0.max(s1));
            return V::Refs(Rc::new((a..=b).map(mk).collect()));
        }
        let _ = RefKind::Cell;
        V::Ref(mk(s0))
    }

    pub fn eval(&mut self, e: &Expr) -> V {
        self.eval_depth += 1;
        let v = self.eval_expr(e);
        self.eval_depth -= 1;
        v
    }

    fn eval_expr(&mut self, e: &Expr) -> V {
        match e {
            Expr::Num(n) => V::Num(*n),
            Expr::Str(s) => V::Str(s.clone()),
            Expr::Bool(b) => V::Bool(*b),
            Expr::Err(x) => V::Err(*x),
            Expr::Missing => V::Blank,
            Expr::Array(rows) => {
                let nr = rows.len();
                let nc = rows.first().map_or(0, |r| r.len());
                let data = rows.iter().flatten().map(|x| self.eval(x)).collect();
                V::Arr(Rc::new(Arr::new(nr, nc, data)))
            }
            Expr::Ref(r) => self.ref_value(r),
            Expr::Name(sheet, n) => self.eval_name(sheet.as_deref(), n),
            Expr::Func(name, args) => match super::functions::call(self, name, args) {
                Ok(v) => match v {
                    V::Num(n) if !n.is_finite() => V::Err(XlError::Num),
                    other => other,
                },
                Err(e) => V::Err(e),
            },
            Expr::Call(callee, args) => {
                let f = self.eval(callee);
                self.call_value(f, args).unwrap_or_else(V::Err)
            }
            Expr::Bin(..) | Expr::Neg(_) | Expr::Pos(_) | Expr::Pct(_) => self.eval_ops(e),
        }
    }

    /// Operators and signs, worked through with a stack of their own: a
    /// chain such as A1+A2+...+A4096, 1,024 signs in a row or 256 levels of
    /// parentheses use no more of the call stack than one operator. The
    /// other nodes are calculated by `eval`, left to right as before.
    fn eval_ops(&mut self, e: &Expr) -> V {
        enum Job<'a> {
            Visit(&'a Expr),
            /// The left side of a binary operator is done.
            Left(BinOp),
            Bin(BinOp),
            Neg,
            Pct,
        }
        let mut jobs = vec![Job::Visit(e)];
        let mut vals: Vec<V> = Vec::new();
        let pop = |vals: &mut Vec<V>| vals.pop().unwrap_or(V::Err(XlError::Value));
        while let Some(job) = jobs.pop() {
            match job {
                Job::Visit(Expr::Bin(op, a, b)) => jobs.extend([Job::Bin(*op), Job::Visit(b), Job::Left(*op), Job::Visit(a)]),
                Job::Visit(Expr::Neg(x)) => jobs.extend([Job::Neg, Job::Visit(x)]),
                Job::Visit(Expr::Pos(x)) => jobs.push(Job::Visit(x)),
                Job::Visit(Expr::Pct(x)) => jobs.extend([Job::Pct, Job::Visit(x)]),
                Job::Visit(x) => {
                    let v = self.eval(x);
                    vals.push(v);
                }
                Job::Left(op) => {
                    if !matches!(op, BinOp::Range | BinOp::Union | BinOp::Isect) {
                        let v = pop(&mut vals);
                        let v = self.deref(v);
                        vals.push(v);
                    }
                }
                Job::Bin(op) => {
                    let vb = pop(&mut vals);
                    let va = pop(&mut vals);
                    let v = self.binary(op, va, vb);
                    vals.push(v);
                }
                Job::Neg | Job::Pct => {
                    let v = pop(&mut vals);
                    let v = self.deref(v);
                    let v = if matches!(job, Job::Neg) {
                        self.map1(v, &|v| to_num(v).map(|n| V::Num(-n)))
                    } else {
                        self.map1(v, &|v| to_num(v).map(|n| V::Num(n / 100.0)))
                    };
                    vals.push(v);
                }
            }
        }
        pop(&mut vals)
    }

    /// More stack used since the calculation started than the budget allows.
    fn out_of_stack(&self) -> bool {
        self.stack_base.abs_diff(stack_pos()) > STACK_BUDGET.load(AtomicOrdering::Relaxed)
    }

    /// The LET name or LAMBDA parameter `n` in scope, innermost first.
    pub fn binding(&self, n: &str) -> Option<&Binding> {
        self.let_scope.iter().rev().find(|b| b.name.eq_ignore_ascii_case(n))
    }

    fn eval_name(&mut self, sheet: Option<&str>, n: &str) -> V {
        if sheet.is_none() {
            if let Some(b) = self.binding(n) {
                return b.value.clone();
            }
        }
        match self.defined_name(sheet, n) {
            Ok(Some(a)) => {
                if self.name_depth > 32 {
                    return V::Err(XlError::Ref);
                }
                // Names whose formulas use names, each nested up to the
                // formula limit, can still go deep.
                if MAX_EVAL_NESTING.is_some_and(|m| self.eval_depth >= m) || self.out_of_stack() {
                    return V::Err(XlError::Num);
                }
                // A defined name sees no LET names or parameters of the
                // formula that uses it.
                let saved = std::mem::take(&mut self.let_scope);
                self.name_depth += 1;
                let v = self.eval(&a);
                self.name_depth -= 1;
                self.let_scope = saved;
                v
            }
            Ok(None) => V::Err(XlError::Name),
            Err(e) => V::Err(e),
        }
    }

    /// The parsed formula of a defined name, if the workbook has one.
    fn defined_name(&mut self, sheet: Option<&str>, n: &str) -> Result<Option<Rc<Expr>>, XlError> {
        let scope_sheet = match sheet {
            Some(s) => match self.wb.sheet_index(s) {
                Some(i) => Some(i),
                None => return Err(XlError::Ref),
            },
            None => Some(self.cur.0 as usize),
        };
        let up = n.to_uppercase();
        let key = (scope_sheet, up.clone());
        let ast = if let Some(a) = self.names.get(&key) {
            a.clone()
        } else {
            let dn = self.wb.names.iter().find(|d| d.name.to_uppercase() == up && d.sheet == scope_sheet).or_else(|| {
                if sheet.is_none() {
                    self.wb.names.iter().find(|d| d.name.to_uppercase() == up && d.sheet.is_none())
                } else {
                    None
                }
            });
            let a = dn.and_then(|d| parse(&d.formula).ok()).map(Rc::new);
            self.names.insert(key, a.clone());
            a
        };
        Ok(ast)
    }

    // -------------------------------------------------------------- LAMBDA

    /// A call of a name that is not a built-in function: a LET name or
    /// LAMBDA parameter holding a LAMBDA, or a defined name whose formula is
    /// a LAMBDA. `None` when there is no such name.
    pub fn call_named(&mut self, name: &str, args: &[Expr]) -> Option<R> {
        if let Some(b) = self.binding(name) {
            let v = b.value.clone();
            return Some(self.call_value(v, args));
        }
        match self.defined_name(None, name) {
            Ok(Some(_)) => {
                let v = self.eval_name(None, name);
                Some(self.call_value(v, args))
            }
            Ok(None) => None,
            Err(e) => Some(Err(e)),
        }
    }

    /// Call a value with argument expressions, evaluated where the call is.
    pub fn call_value(&mut self, f: V, args: &[Expr]) -> R {
        let lam = match f {
            V::Lambda(l) => l,
            V::Err(e) => return Err(e),
            _ => return Err(XlError::Value),
        };
        if args.len() != lam.params.len() {
            return Err(XlError::Value);
        }
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            vals.push(match a {
                Expr::Missing => (V::Blank, true),
                // An omitted parameter passed on stays omitted.
                Expr::Name(None, n) if self.binding(n).is_some_and(|b| b.omitted) => (V::Blank, true),
                _ => (self.eval(a), false),
            });
        }
        self.invoke(&lam, vals)
    }

    /// Run a LAMBDA with argument values (value, omitted).
    pub fn invoke(&mut self, lam: &Lambda, args: Vec<(V, bool)>) -> R {
        if args.len() != lam.params.len() {
            return Err(XlError::Value);
        }
        if self.lambda_depth >= MAX_LAMBDA_DEPTH || MAX_EVAL_NESTING.is_some_and(|m| self.eval_depth >= m) || self.out_of_stack() {
            return Err(XlError::Num);
        }
        let mut scope = lam.scope.clone();
        for (name, (value, omitted)) in lam.params.iter().zip(args) {
            scope.push(Binding { name: name.clone(), value, omitted });
        }
        let saved = std::mem::replace(&mut self.let_scope, scope);
        self.lambda_depth += 1;
        let v = self.eval(&lam.body);
        self.lambda_depth -= 1;
        self.let_scope = saved;
        Ok(v)
    }

    /// Apply a scalar function element-wise if `v` is an array.
    pub fn map1(&mut self, v: V, f: &dyn Fn(&V) -> R) -> V {
        match v {
            V::Arr(a) => {
                let data = a.data.iter().map(|x| f(x).unwrap_or_else(V::Err)).collect();
                V::Arr(Rc::new(Arr::new(a.rows, a.cols, data)))
            }
            other => f(&other).unwrap_or_else(V::Err),
        }
    }

    /// Element-wise binary operation with Excel's array broadcasting.
    pub fn map2(&mut self, a: V, b: V, f: &dyn Fn(&V, &V) -> R) -> V {
        match (&a, &b) {
            (V::Arr(_), _) | (_, V::Arr(_)) => {
                let (ar, ac) = dims(&a);
                let (br, bc) = dims(&b);
                let rows = if ar == 1 {
                    br
                } else if br == 1 {
                    ar
                } else {
                    ar.max(br)
                };
                let cols = if ac == 1 {
                    bc
                } else if bc == 1 {
                    ac
                } else {
                    ac.max(bc)
                };
                let mut data = Vec::with_capacity(rows * cols);
                for r in 0..rows {
                    for c in 0..cols {
                        let x = elem(&a, r, c);
                        let y = elem(&b, r, c);
                        data.push(f(&x, &y).unwrap_or_else(V::Err));
                    }
                }
                V::Arr(Rc::new(Arr::new(rows, cols, data)))
            }
            _ => f(&a, &b).unwrap_or_else(V::Err),
        }
    }

    /// `va op vb`, both sides calculated; for operators on values, `va`
    /// has been dereferenced already.
    fn binary(&mut self, op: BinOp, va: V, vb: V) -> V {
        match op {
            BinOp::Range | BinOp::Union | BinOp::Isect => return Self::ref_op(op, va, vb),
            _ => {}
        }
        let vb = self.deref(vb);
        let f: &dyn Fn(&V, &V) -> R = match op {
            BinOp::Add => &|x, y| arith(x, y, |p, q| Ok(p + q)),
            BinOp::Sub => &|x, y| arith(x, y, |p, q| Ok(p - q)),
            BinOp::Mul => &|x, y| arith(x, y, |p, q| Ok(p * q)),
            BinOp::Div => &|x, y| arith(x, y, |p, q| if q == 0.0 { Err(XlError::Div0) } else { Ok(p / q) }),
            BinOp::Pow => &|x, y| arith(x, y, power),
            BinOp::Concat => &|x, y| {
                let p = to_text(x)?;
                let q = to_text(y)?;
                Ok(V::Str(p + &q))
            },
            BinOp::Eq => &|x, y| compare(x, y).map(|o| V::Bool(o.is_eq())),
            BinOp::Ne => &|x, y| compare(x, y).map(|o| V::Bool(!o.is_eq())),
            BinOp::Lt => &|x, y| compare(x, y).map(|o| V::Bool(o.is_lt())),
            BinOp::Le => &|x, y| compare(x, y).map(|o| V::Bool(o.is_le())),
            BinOp::Gt => &|x, y| compare(x, y).map(|o| V::Bool(o.is_gt())),
            BinOp::Ge => &|x, y| compare(x, y).map(|o| V::Bool(o.is_ge())),
            _ => unreachable_op(),
        };
        self.map2(va, vb, f)
    }

    /// `:`, union and intersection of two calculated references.
    fn ref_op(op: BinOp, va: V, vb: V) -> V {
        let areas = |v: &V| -> Option<Vec<Area>> {
            match v {
                V::Ref(a) => Some(vec![*a]),
                V::Refs(v) => Some(v.as_ref().clone()),
                _ => None,
            }
        };
        if let V::Err(e) = va {
            return V::Err(e);
        }
        if let V::Err(e) = vb {
            return V::Err(e);
        }
        let (x, y) = match (areas(&va), areas(&vb)) {
            (Some(x), Some(y)) => (x, y),
            _ => return V::Err(XlError::Value),
        };
        match op {
            BinOp::Range => {
                let all: Vec<Area> = x.iter().chain(y.iter()).copied().collect();
                let s = all[0].sheet;
                if all.iter().any(|a| a.sheet != s) {
                    return V::Err(XlError::Value);
                }
                V::Ref(Area {
                    sheet: s,
                    r0: all.iter().map(|a| a.r0).min().unwrap_or(0),
                    c0: all.iter().map(|a| a.c0).min().unwrap_or(0),
                    r1: all.iter().map(|a| a.r1).max().unwrap_or(0),
                    c1: all.iter().map(|a| a.c1).max().unwrap_or(0),
                })
            }
            BinOp::Union => {
                let mut v = x;
                v.extend(y);
                V::Refs(Rc::new(v))
            }
            _ => {
                let mut out = Vec::new();
                for p in &x {
                    for q in &y {
                        if p.sheet == q.sheet {
                            if let Some(i) = p.rect().intersect(&q.rect()) {
                                out.push(Area { sheet: p.sheet, r0: i.r0, c0: i.c0, r1: i.r1, c1: i.c1 });
                            }
                        }
                    }
                }
                match out.len() {
                    0 => V::Err(XlError::Null),
                    1 => V::Ref(out[0]),
                    _ => V::Refs(Rc::new(out)),
                }
            }
        }
    }

    // -------------------------------------------------------------- recalculation driver

    fn finish_cell(&mut self, key: Key, v: V) {
        if self.formulas.get(&key).is_some_and(|f| f.dynamic) {
            self.finish_dynamic(key, v);
            return;
        }
        let info_array = self.formulas.get(&key).and_then(|f| f.array);
        if let Some(rect) = info_array {
            let arr = match v {
                V::Arr(a) => a,
                V::Ref(a) => {
                    let saved = self.array_mode;
                    self.array_mode = true;
                    let r = self.area_arr(a);
                    self.array_mode = saved;
                    r
                }
                other => {
                    let s = self.scalar(other);
                    Rc::new(Arr::new(1, 1, vec![s]))
                }
            };
            // Arrays smaller than the target fill the rest with #N/A, except that
            // single rows/columns broadcast (Arr::get does both).
            let mut data = Vec::new();
            for r in 0..rect.rows() as usize {
                for c in 0..rect.cols() as usize {
                    data.push(arr.get(r, c).clone());
                }
            }
            let full = Rc::new(Arr::new(rect.rows() as usize, rect.cols() as usize, data));
            self.results.insert(key, full.data[0].to_value());
            self.arrays.insert(key, full);
        } else {
            let s = match v {
                V::Ref(a) => self.implicit(a),
                V::Refs(_) => V::Err(XlError::Value),
                other => other,
            };
            let val = match s {
                V::Arr(a) => a.data.first().map(|x| x.to_value()).unwrap_or(Value::Error(XlError::Value)),
                other => other.to_value(),
            };
            self.results.insert(key, val);
        }
    }

    /// Store a dynamic-array result: a scalar in the cell, or an array
    /// spilled from the cell down and to the right, or `#SPILL!` when the
    /// range is not free.
    fn finish_dynamic(&mut self, key: Key, v: V) {
        let arr = match v {
            V::Arr(a) => a,
            V::Ref(a) if !a.is_cell() => {
                let cells = a.rows().saturating_mul(a.cols());
                if cells > 1_000_000 {
                    self.results.insert(key, Value::Error(XlError::Spill));
                    return;
                }
                let mut data = Vec::with_capacity(cells);
                for r in a.r0..=a.r1 {
                    for c in a.c0..=a.c1 {
                        data.push(self.cell(a.sheet, r, c));
                    }
                }
                Rc::new(Arr::new(a.rows(), a.cols(), data))
            }
            V::Refs(_) => {
                self.results.insert(key, Value::Error(XlError::Value));
                return;
            }
            other => {
                let s = self.scalar(other);
                self.results.insert(key, s.to_value());
                return;
            }
        };
        if arr.rows == 0 || arr.cols == 0 || arr.data.is_empty() {
            self.results.insert(key, Value::Error(XlError::Calc));
            return;
        }
        if arr.rows * arr.cols == 1 {
            self.results.insert(key, arr.data[0].to_value());
            return;
        }
        let (s, r0, c0) = key;
        let r1 = r0 as u64 + arr.rows as u64 - 1;
        let c1 = c0 as u64 + arr.cols as u64 - 1;
        if r1 > MAX_ROW as u64 || c1 > MAX_COL as u64 {
            self.results.insert(key, Value::Error(XlError::Spill));
            return;
        }
        let rect = Rect { r0, c0, r1: r1 as u32, c1: c1 as u32 };
        let sheet = self.wb.sheets.get(s as usize);
        for r in rect.r0..=rect.r1 {
            for c in rect.c0..=rect.c1 {
                let k = (s, r, c);
                if k == key {
                    continue;
                }
                let taken = self.formulas.contains_key(&k)
                    || self.members.contains_key(&k)
                    || self.spill_of.get(&k).is_some_and(|a| *a != key)
                    || sheet.and_then(|sh| sh.get(r, c)).is_some_and(|cell| cell.formula.is_some() || (!cell.spilled && !cell.value.is_empty()));
                if taken {
                    self.results.insert(key, Value::Error(XlError::Spill));
                    return;
                }
            }
        }
        for r in rect.r0..=rect.r1 {
            for c in rect.c0..=rect.c1 {
                let k = (s, r, c);
                if k != key {
                    self.spill_of.insert(k, key);
                    self.spill_cells.insert(k);
                }
            }
        }
        self.results.insert(key, arr.data[0].to_value());
        self.spill_rect.insert(key, rect);
        self.arrays.insert(key, arr);
    }

    /// Try to compute one formula cell. Returns false if dependencies are pending.
    fn try_cell(&mut self, key: Key) -> bool {
        if self.fixed_zero.contains(&key) {
            self.results.insert(key, Value::Number(0.0));
            return true;
        }
        let (ast, is_array) = match self.formulas.get(&key) {
            Some(f) => (f.ast.clone(), f.array.is_some() || f.dynamic),
            None => return true,
        };
        self.let_scope.clear();
        self.pending.clear();
        self.saw_cycle = None;
        self.cur = key;
        self.array_mode = is_array;
        self.recording = true;
        self.deps.remove(&key);
        let v = self.eval(&ast);
        let v = if self.pending.is_empty() {
            // A final reference must be read now (may add pending work).
            match v {
                V::Ref(a) if !is_array => self.implicit(a),
                other => other,
            }
        } else {
            v
        };
        self.recording = false;
        if !self.pending.is_empty() {
            return false;
        }
        if let Some(back) = self.saw_cycle {
            // Path from the cell being read back up to this one.
            let mut chain: Vec<Key> = Vec::new();
            if let Some(pos) = self.stack.iter().position(|k| *k == back) {
                chain.extend_from_slice(&self.stack[pos..]);
            } else {
                chain.push(key);
            }
            chain.push(back);
            if !self.circular.iter().any(|c| c.first() == chain.first() && c.len() == chain.len()) {
                self.circular.push(chain);
            }
        }
        self.finish_cell(key, v);
        true
    }

    pub(crate) fn compute(&mut self, root: Key) {
        if self.results.contains_key(&root) || !self.formulas.contains_key(&root) {
            return;
        }
        self.stack.clear();
        self.on_stack.clear();
        self.stack.push(root);
        self.on_stack.insert(root);
        let mut guard: u64 = 0;
        while let Some(&top) = self.stack.last() {
            guard += 1;
            if guard > 50_000_000 {
                break;
            }
            if self.results.contains_key(&top) {
                self.stack.pop();
                self.on_stack.remove(&top);
                continue;
            }
            if self.try_cell(top) {
                self.stack.pop();
                self.on_stack.remove(&top);
            } else {
                let deps: Vec<Key> = std::mem::take(&mut self.pending);
                let mut pushed = false;
                for d in deps.into_iter().rev() {
                    if !self.results.contains_key(&d) && !self.on_stack.contains(&d) {
                        self.stack.push(d);
                        self.on_stack.insert(d);
                        pushed = true;
                    }
                }
                if !pushed {
                    // Should not happen; avoid spinning.
                    self.results.insert(top, Value::Error(XlError::Calc));
                    self.stack.pop();
                    self.on_stack.remove(&top);
                }
            }
        }
    }

    /// Evaluate a standalone expression (not stored in a cell) in array mode,
    /// as if entered at `at`.
    pub fn eval_standalone(&mut self, e: &Expr, at: Key) -> V {
        for _ in 0..100_000 {
            self.pending.clear();
            self.saw_cycle = None;
            self.cur = at;
            self.array_mode = true;
            let v = self.eval(e);
            let v = if self.pending.is_empty() { self.deref(v) } else { v };
            if self.pending.is_empty() {
                return v;
            }
            let deps = std::mem::take(&mut self.pending);
            for d in deps {
                self.compute(d);
            }
        }
        V::Err(XlError::Calc)
    }

    pub fn result(&self, key: Key) -> Option<&Value> {
        self.results.get(&key)
    }

    pub fn sheet_name(&self, s: u32) -> String {
        self.wb.sheets.get(s as usize).map(|x| x.name.clone()).unwrap_or_default()
    }

    pub fn key_name(&self, k: Key) -> String {
        format!("{}!{}", quote_sheet(&self.sheet_name(k.0)), cell_name(k.1, k.2))
    }
}

fn unreachable_op() -> &'static dyn Fn(&V, &V) -> R {
    &|_, _| Err(XlError::Value)
}

pub fn dims(v: &V) -> (usize, usize) {
    match v {
        V::Arr(a) => (a.rows, a.cols),
        _ => (1, 1),
    }
}

pub fn elem(v: &V, r: usize, c: usize) -> V {
    match v {
        V::Arr(a) => a.get(r, c).clone(),
        other => other.clone(),
    }
}

fn arith(x: &V, y: &V, f: impl Fn(f64, f64) -> Result<f64, XlError>) -> R {
    let p = to_num(x)?;
    let q = to_num(y)?;
    V::num(f(p, q)?)
}

pub fn power(p: f64, q: f64) -> Result<f64, XlError> {
    if p == 0.0 && q == 0.0 {
        return Err(XlError::Num);
    }
    if p == 0.0 && q < 0.0 {
        return Err(XlError::Div0);
    }
    if p < 0.0 && q.fract() != 0.0 {
        // Excel takes odd roots of negative numbers: (-8)^(1/3) is -2 and
        // (-8)^(-1/3) is -0.5, also for 0.333333333333333 typed out. Any
        // other fractional power of a negative number is #NUM!
        // ((-8)^(2/3), (-8)^0.5, (-8)^0.3333).
        let root = 1.0 / q;
        let n = root.round();
        if n.abs() < 9e15 && n % 2.0 != 0.0 && (root - n).abs() <= n.abs() * 1e-14 {
            let r = -(-p).powf(q);
            return if r.is_finite() { Ok(r) } else { Err(XlError::Num) };
        }
        return Err(XlError::Num);
    }
    let r = p.powf(q);
    if r.is_finite() {
        Ok(r)
    } else {
        Err(XlError::Num)
    }
}

/// Results of one calculation pass, detached from the workbook borrow.
struct Pass {
    results: HashMap<Key, Value>,
    arrays: Vec<(Key, Rect, Rc<Arr>)>,
    spills: Vec<(Key, Rect, Rc<Arr>)>,
    spill_rects: HashMap<Key, Rect>,
    hint_rects: HashMap<Key, Rect>,
    circular: Vec<Vec<Key>>,
    circular_names: Vec<Vec<String>>,
    unknown: Vec<String>,
    parse_errs: Vec<(String, String)>,
    keys: Vec<Key>,
    volatile: usize,
}

fn run_pass(wb: &Workbook, opts: &CalcOptions, hints: Option<&HashMap<Key, Rect>>, zeros: &HashSet<Key>) -> Pass {
    let mut ctx = Ctx::new(wb, opts);
    let parse_errs = ctx.load_formulas();
    if let Some(h) = hints {
        ctx.set_spill_hints(h);
    }
    ctx.fixed_zero = zeros.clone();
    let mut keys: Vec<Key> = ctx.formulas.keys().copied().collect();
    keys.sort();
    let mut volatile = 0;
    for k in &keys {
        let mut is_vol = false;
        if let Some(f) = ctx.formulas.get(k) {
            for_each_func(&f.ast, &mut |n| {
                if VOLATILE.contains(&n) {
                    is_vol = true;
                }
            });
        }
        if is_vol {
            volatile += 1;
        }
    }
    for k in &keys {
        ctx.compute(*k);
    }
    let circular_names: Vec<Vec<String>> = ctx.circular.iter().map(|c| c.iter().map(|k| ctx.key_name(*k)).collect()).collect();
    let mut unknown: Vec<String> = ctx.unknown.iter().cloned().collect();
    unknown.sort();
    let parse_errs: Vec<(String, String)> = parse_errs.iter().map(|(k, m)| (ctx.key_name(*k), m.clone())).collect();
    let results = std::mem::take(&mut ctx.results);
    let arrays: Vec<(Key, Rect, Rc<Arr>)> =
        ctx.arrays.iter().filter_map(|(k, a)| ctx.formulas.get(k).and_then(|f| f.array).map(|r| (*k, r, a.clone()))).collect();
    let mut spills: Vec<(Key, Rect, Rc<Arr>)> = ctx.spill_rect.iter().filter_map(|(k, r)| ctx.arrays.get(k).map(|a| (*k, *r, a.clone()))).collect();
    spills.sort_by_key(|x| x.0);
    Pass {
        results,
        arrays,
        spills,
        spill_rects: ctx.spill_rect.clone(),
        hint_rects: ctx.hint_rects.clone(),
        circular: ctx.circular.clone(),
        circular_names,
        unknown,
        parse_errs,
        keys,
        volatile,
    }
}

/// Recalculate every formula in the workbook and store the results.
///
/// Dynamic arrays spill into cells that other formulas may read, so the
/// calculation repeats (at most a few times) until the spill ranges it
/// assumed at the start are the ones it found. Cells in a circular chain
/// are set to 0, as Excel does with iterative calculation off, and the
/// cells that depend on them are calculated from that 0.
pub fn recalc(wb: &mut Workbook, opts: &CalcOptions) -> CalcReport {
    let mut report = CalcReport::default();
    let mut hints: Option<HashMap<Key, Rect>> = None;
    let mut zeros: HashSet<Key> = HashSet::new();
    let mut circular: Vec<Vec<String>> = Vec::new();
    let mut pass;
    let mut n = 0;
    loop {
        n += 1;
        pass = run_pass(wb, opts, hints.as_ref(), &zeros);
        for c in &pass.circular_names {
            if !circular.contains(c) {
                circular.push(c.clone());
            }
        }
        let mut new_zero = false;
        for chain in &pass.circular {
            for k in chain {
                new_zero |= zeros.insert(*k);
            }
        }
        let settled = pass.spill_rects == pass.hint_rects;
        if (settled && !new_zero) || n >= 6 {
            break;
        }
        hints = Some(pass.spill_rects.clone());
    }
    let Pass { results, arrays, spills, parse_errs, keys, volatile, unknown, .. } = pass;
    for (k, v) in &results {
        if let Some(sheet) = wb.sheets.get_mut(k.0 as usize) {
            if let Some(cell) = sheet.get_mut(k.1, k.2) {
                if cell.formula.is_some() && cell.value != *v {
                    cell.value = v.clone();
                    cell.sst = None;
                    sheet.dirty = true;
                }
            }
        }
    }
    for (k, rect, arr) in &arrays {
        if let Some(sheet) = wb.sheets.get_mut(k.0 as usize) {
            for r in rect.r0..=rect.r1 {
                for c in rect.c0..=rect.c1 {
                    if (r, c) == (k.1, k.2) {
                        continue;
                    }
                    let v = arr.get((r - rect.r0) as usize, (c - rect.c0) as usize).to_value();
                    let row = sheet.rows.entry(r).or_default();
                    let cell = row.cells.entry(c).or_default();
                    if cell.value != v {
                        cell.value = v;
                        cell.sst = None;
                        sheet.dirty = true;
                    }
                }
            }
        }
    }
    write_spills(wb, &spills);
    report.formulas = keys.len();
    report.volatile = volatile;
    for k in &keys {
        if let Some(Value::Error(e)) = results.get(k) {
            let name = format!("{}!{}", quote_sheet(&wb.sheets[k.0 as usize].name), cell_name(k.1, k.2));
            report.errors.push((name, e.as_str().to_string()));
        }
    }
    report.circular = circular;
    report.unknown_functions = unknown;
    report.parse_errors = parse_errs;
    report
}

/// Write spilled values into the sheets, clear values left by earlier
/// spills that no longer reach a cell, and record each formula's range.
fn write_spills(wb: &mut Workbook, spills: &[(Key, Rect, Rc<Arr>)]) {
    let mut covered: HashSet<Key> = HashSet::new();
    for (k, rect, _) in spills {
        for r in rect.r0..=rect.r1 {
            for c in rect.c0..=rect.c1 {
                covered.insert((k.0, r, c));
            }
        }
    }
    for (si, sheet) in wb.sheets.iter_mut().enumerate() {
        let mut empty_rows = Vec::new();
        let mut changed = false;
        for (r, row) in sheet.rows.iter_mut() {
            let stale: Vec<u32> = row.cells.iter().filter(|(c, cell)| cell.spilled && !covered.contains(&(si as u32, *r, **c))).map(|(c, _)| *c).collect();
            for c in stale {
                let cell = row.cells.get_mut(&c).expect("listed above");
                if cell.style == 0 && cell.extra_attrs.is_empty() && cell.formula.is_none() {
                    row.cells.remove(&c);
                } else {
                    cell.value = Value::Empty;
                    cell.spilled = false;
                    cell.sst = None;
                }
                changed = true;
            }
            if row.cells.is_empty() && row.height.is_none() && !row.hidden && row.extra_attrs.is_empty() {
                empty_rows.push(*r);
            }
        }
        for r in empty_rows {
            sheet.rows.remove(&r);
        }
        // Each dynamic formula remembers where it spilled.
        let anchors: Vec<(u32, u32)> = sheet.cells().filter(|(_, _, c)| c.dynamic && c.formula.is_some()).map(|(r, c, _)| (r, c)).collect();
        for (r, c) in anchors {
            let want = spills.iter().find(|(k, _, _)| *k == (si as u32, r, c)).map(|x| x.1);
            let cell = sheet.get_mut(r, c).expect("listed above");
            if cell.array != want {
                cell.array = want;
                changed = true;
            }
        }
        if changed {
            sheet.dirty = true;
        }
    }
    for (k, rect, arr) in spills {
        let sheet = match wb.sheets.get_mut(k.0 as usize) {
            Some(s) => s,
            None => continue,
        };
        for r in rect.r0..=rect.r1 {
            for c in rect.c0..=rect.c1 {
                if (r, c) == (k.1, k.2) {
                    continue;
                }
                let v = arr.get((r - rect.r0) as usize, (c - rect.c0) as usize).to_value();
                let cell = sheet.rows.entry(r).or_default().cells.entry(c).or_default();
                if cell.value != v || !cell.spilled {
                    cell.value = v;
                    cell.spilled = true;
                    cell.sst = None;
                    sheet.dirty = true;
                }
            }
        }
    }
}

/// Evaluate a formula against a workbook without storing it. The workbook's
/// formulas are computed on demand. Returns a scalar or an array.
pub fn eval_formula(wb: &Workbook, sheet: usize, formula: &str, opts: &CalcOptions) -> Result<V, crate::Error> {
    let ast = parse(formula)?;
    let mut ctx = Ctx::new(wb, opts);
    ctx.load_formulas();
    let v = ctx.eval_standalone(&ast, (sheet as u32, 0, 0));
    Ok(v)
}

/// Text rendering of a result for display.
pub fn v_to_string(v: &V) -> String {
    match v {
        V::Blank => String::new(),
        V::Num(n) => number_to_text(*n),
        V::Str(s) => s.clone(),
        V::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        V::Err(e) => e.as_str().into(),
        V::Arr(a) => {
            let mut s = String::from("{");
            for r in 0..a.rows {
                if r > 0 {
                    s.push(';');
                }
                for c in 0..a.cols {
                    if c > 0 {
                        s.push(',');
                    }
                    match a.get(r, c) {
                        V::Str(t) => s.push_str(&format!("\"{}\"", t.replace('"', "\"\""))),
                        other => s.push_str(&v_to_string(other)),
                    }
                }
            }
            s.push('}');
            s
        }
        V::Ref(_) | V::Refs(_) => "#VALUE!".into(),
        V::Lambda(_) => "#CALC!".into(),
    }
}
