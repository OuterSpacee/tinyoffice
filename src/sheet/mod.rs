//! Spreadsheet model: workbooks, sheets, cells, styles.

pub mod csv;
pub mod dates;
pub mod num;
pub mod numfmt;
pub mod refs;
pub mod spec;
pub mod styles;
pub mod xlsx;

use crate::formula::XlError;
use refs::Rect;
use std::collections::BTreeMap;
pub use styles::Styles;

/// A cell value (a literal, or the cached result of a formula).
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Value {
    #[default]
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Error(XlError),
}

impl Value {
    pub fn is_empty(&self) -> bool {
        matches!(self, Value::Empty)
    }

    /// Plain text rendering without number formatting.
    pub fn to_plain(&self) -> String {
        match self {
            Value::Empty => String::new(),
            Value::Number(n) => num::number_to_text(*n),
            Value::Text(s) => s.clone(),
            Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
            Value::Error(e) => e.as_str().into(),
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Empty => "empty",
            Value::Number(_) => "number",
            Value::Text(_) => "text",
            Value::Bool(_) => "bool",
            Value::Error(_) => "error",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub value: Value,
    /// Formula text without the leading `=`.
    pub formula: Option<String>,
    /// Index into the workbook's cell formats (`cellXfs`).
    pub style: u32,
    /// For the anchor cell of an array formula: the range it fills. For a
    /// dynamic-array formula this is the range it spilled into last time.
    pub array: Option<Rect>,
    /// A dynamic-array formula (Excel 365 semantics): evaluated without
    /// implicit intersection, and an array result spills into the cells
    /// below and to the right.
    pub dynamic: bool,
    /// This value was written by a neighbouring formula's spill, not entered.
    pub(crate) spilled: bool,
    /// Shared-string index this cell had when loaded (keeps rich text intact).
    pub(crate) sst: Option<u32>,
    /// Attributes of the `<c>` element we do not model, kept verbatim.
    pub(crate) extra_attrs: String,
    /// The formula came from the loaded file (not set through the API).
    pub(crate) from_file: bool,
}

impl Cell {
    pub fn new(value: Value) -> Cell {
        Cell { value, ..Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub cells: BTreeMap<u32, Cell>,
    pub height: Option<f64>,
    pub hidden: bool,
    /// Attributes of `<row>` we do not model, kept verbatim.
    pub(crate) extra_attrs: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColInfo {
    pub min: u32,
    pub max: u32,
    pub width: f64,
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Visibility {
    #[default]
    Visible,
    Hidden,
    VeryHidden,
}

#[derive(Clone, Debug, Default)]
pub struct Sheet {
    pub name: String,
    pub rows: BTreeMap<u32, Row>,
    pub cols: Vec<ColInfo>,
    pub merges: Vec<Rect>,
    pub visibility: Visibility,
    pub default_col_width: f64,
    pub default_row_height: f64,
    /// Landscape page orientation from `<pageSetup>`.
    pub landscape: bool,
    /// Source part this sheet was read from, when loaded from a file.
    pub(crate) part: Option<String>,
    /// The sheet's data changed and its XML must be regenerated on save.
    pub(crate) dirty: bool,
}

impl Sheet {
    pub fn new(name: &str) -> Sheet {
        Sheet { name: name.to_string(), default_col_width: 8.43, default_row_height: 15.0, dirty: true, ..Default::default() }
    }

    pub fn get(&self, row: u32, col: u32) -> Option<&Cell> {
        self.rows.get(&row).and_then(|r| r.cells.get(&col))
    }

    pub fn get_mut(&mut self, row: u32, col: u32) -> Option<&mut Cell> {
        self.rows.get_mut(&row).and_then(|r| r.cells.get_mut(&col))
    }

    pub fn value(&self, row: u32, col: u32) -> &Value {
        static EMPTY: Value = Value::Empty;
        self.get(row, col).map(|c| &c.value).unwrap_or(&EMPTY)
    }

    /// Insert or replace a cell, keeping the existing style if no style is given.
    pub fn set(&mut self, row: u32, col: u32, mut cell: Cell) {
        let r = self.rows.entry(row).or_default();
        if let Some(old) = r.cells.get(&col) {
            if cell.style == 0 {
                cell.style = old.style;
            }
            if cell.extra_attrs.is_empty() {
                cell.extra_attrs = old.extra_attrs.clone();
            }
        }
        r.cells.insert(col, cell);
        self.dirty = true;
    }

    pub fn set_value(&mut self, row: u32, col: u32, v: Value) {
        self.set(row, col, Cell::new(v));
    }

    pub fn set_formula(&mut self, row: u32, col: u32, f: &str) {
        let f = f.trim().trim_start_matches('=').to_string();
        self.set(row, col, Cell { formula: Some(f), dynamic: true, ..Default::default() });
    }

    /// Mark the values inside each dynamic-array formula's spill range as
    /// spill output (as read from a file, they look like entered values).
    pub(crate) fn mark_spills(&mut self) {
        let anchors: Vec<(u32, u32, Rect)> = self.cells().filter_map(|(r, c, cell)| if cell.dynamic { cell.array.map(|a| (r, c, a)) } else { None }).collect();
        for (ar, ac, rect) in anchors {
            for (r, row) in self.rows.range_mut(rect.r0..=rect.r1) {
                for (c, cell) in row.cells.range_mut(rect.c0..=rect.c1) {
                    if (*r, *c) != (ar, ac) && cell.formula.is_none() {
                        cell.spilled = true;
                    }
                }
            }
        }
    }

    pub fn clear(&mut self, row: u32, col: u32) {
        if let Some(r) = self.rows.get_mut(&row) {
            if r.cells.remove(&col).is_some() {
                self.dirty = true;
            }
        }
    }

    /// Iterate cells in row-major order.
    pub fn cells(&self) -> impl Iterator<Item = (u32, u32, &Cell)> {
        self.rows.iter().flat_map(|(r, row)| row.cells.iter().map(move |(c, cell)| (*r, *c, cell)))
    }

    /// Bounding box of all stored cells.
    pub fn used_range(&self) -> Option<Rect> {
        let mut rect: Option<Rect> = None;
        for (r, row) in &self.rows {
            for (c, cell) in &row.cells {
                if cell.value.is_empty() && cell.formula.is_none() && cell.style == 0 {
                    continue;
                }
                rect = Some(match rect {
                    None => Rect::cell(*r, *c),
                    Some(x) => Rect { r0: x.r0.min(*r), c0: x.c0.min(*c), r1: x.r1.max(*r), c1: x.c1.max(*c) },
                });
            }
        }
        rect
    }

    /// Bounding box of cells with content (values or formulas), ignoring style-only cells.
    pub fn data_range(&self) -> Option<Rect> {
        let mut rect: Option<Rect> = None;
        for (r, row) in &self.rows {
            for (c, cell) in &row.cells {
                if cell.value.is_empty() && cell.formula.is_none() {
                    continue;
                }
                rect = Some(match rect {
                    None => Rect::cell(*r, *c),
                    Some(x) => Rect { r0: x.r0.min(*r), c0: x.c0.min(*c), r1: x.r1.max(*r), c1: x.c1.max(*c) },
                });
            }
        }
        rect
    }

    /// Column width in characters.
    pub fn col_width(&self, col: u32) -> f64 {
        for c in &self.cols {
            if col + 1 >= c.min && col < c.max {
                return if c.hidden { 0.0 } else { c.width };
            }
        }
        self.default_col_width
    }

    pub fn set_col_width(&mut self, col: u32, width: f64) {
        self.cols.retain(|c| !(c.min == col + 1 && c.max == col + 1));
        self.cols.push(ColInfo { min: col + 1, max: col + 1, width, hidden: false });
        self.cols.sort_by_key(|c| c.min);
        self.dirty = true;
    }

    pub fn row_height(&self, row: u32) -> f64 {
        match self.rows.get(&row) {
            Some(r) if r.hidden => 0.0,
            Some(r) => r.height.unwrap_or(self.default_row_height),
            None => self.default_row_height,
        }
    }

    pub fn merge_at(&self, row: u32, col: u32) -> Option<&Rect> {
        self.merges.iter().find(|m| m.contains(row, col))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DefinedName {
    pub name: String,
    /// Sheet index for sheet-scoped names.
    pub sheet: Option<usize>,
    pub formula: String,
    pub hidden: bool,
}

/// A workbook. Loaded workbooks remember their source package so that saving
/// keeps every part we do not model.
#[derive(Clone, Debug, Default)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
    pub names: Vec<DefinedName>,
    pub date1904: bool,
    pub styles: Styles,
    /// Messages about features that were skipped or degraded.
    pub warnings: Vec<String>,
    pub(crate) source: Option<xlsx::Source>,
}

impl Workbook {
    pub fn new() -> Workbook {
        Workbook { styles: Styles::default_new(), ..Default::default() }
    }

    pub fn add_sheet(&mut self, name: &str) -> usize {
        let mut n = name.to_string();
        let mut k = 2;
        while self.sheet_index(&n).is_some() {
            n = format!("{name} ({k})");
            k += 1;
        }
        self.sheets.push(Sheet::new(&n));
        self.sheets.len() - 1
    }

    pub fn sheet_index(&self, name: &str) -> Option<usize> {
        self.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }

    pub fn sheet(&self, name: &str) -> Option<&Sheet> {
        self.sheet_index(name).map(|i| &self.sheets[i])
    }

    pub fn sheet_mut(&mut self, name: &str) -> Option<&mut Sheet> {
        let i = self.sheet_index(name)?;
        Some(&mut self.sheets[i])
    }

    /// Resolve an address such as `Sheet1!B2`, `B2` (first sheet) or a defined name.
    pub fn resolve(&self, addr: &str) -> Option<(usize, Rect)> {
        let (sheet, rng) = refs::split_sheet(addr);
        let si = match &sheet {
            Some(s) => self.sheet_index(s)?,
            None => 0,
        };
        if let Some(r) = refs::parse_rect(rng) {
            if si < self.sheets.len() {
                return Some((si, r));
            }
        }
        // Defined name pointing at a range.
        let dn = self.names.iter().find(|n| n.name.eq_ignore_ascii_case(rng) && (n.sheet.is_none() || n.sheet == Some(si)))?;
        let f = dn.formula.trim_start_matches('=');
        let (s2, r2) = refs::split_sheet(f);
        let si2 = match s2 {
            Some(s) => self.sheet_index(&s)?,
            None => si,
        };
        refs::parse_rect(&r2.replace('$', "")).map(|r| (si2, r))
    }

    /// Display text of a cell using its number format.
    pub fn display(&self, sheet: usize, row: u32, col: u32) -> String {
        let s = &self.sheets[sheet];
        match s.get(row, col) {
            None => String::new(),
            Some(c) => self.format_value(&c.value, c.style),
        }
    }

    pub fn format_value(&self, v: &Value, style: u32) -> String {
        match v {
            Value::Number(n) => {
                let code = self.styles.num_fmt_code(style);
                numfmt::cached(&code).format(*n, self.date1904).text
            }
            Value::Text(t) => {
                let code = self.styles.num_fmt_code(style);
                if code.contains('@') {
                    numfmt::cached(&code).format_text(t).text
                } else {
                    t.clone()
                }
            }
            other => other.to_plain(),
        }
    }

    pub fn print_area(&self, sheet: usize) -> Option<Rect> {
        let dn = self.names.iter().find(|n| n.name.eq_ignore_ascii_case("_xlnm.Print_Area") && n.sheet == Some(sheet))?;
        let first = dn.formula.split(',').next()?;
        let (_, r) = refs::split_sheet(first.trim_start_matches('='));
        refs::parse_rect(&r.replace('$', ""))
    }

    /// Recalculate every formula. Returns the recalculation report.
    pub fn recalc(&mut self, opts: &crate::formula::CalcOptions) -> crate::formula::CalcReport {
        crate::formula::recalc(self, opts)
    }

    /// Mark every sheet as changed so the next save regenerates it.
    pub fn touch_all(&mut self) {
        for s in &mut self.sheets {
            s.dirty = true;
        }
    }
}
