//! Charts (bar, column, line, pie, scatter) drawn as vector items, written
//! as SVG, PNG or PDF, and placed on slides.

use crate::app::{Ctx, Loaded};
use crate::json::Json;
use crate::render::font::{Family, Style};
use crate::render::{arc, Item, Output, Page, Seg, Stroke};
use crate::sheet::Value;
use crate::{Error, Result};

pub const PALETTE: [u32; 8] = [0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47, 0x264478, 0x9E480E];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Vertical bars.
    Column,
    /// Horizontal bars.
    Bar,
    Line,
    Pie,
    Scatter,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s.to_ascii_lowercase().as_str() {
            "bar" | "column" | "col" => Kind::Column,
            "hbar" | "barh" | "horizontal" => Kind::Bar,
            "line" => Kind::Line,
            "pie" => Kind::Pie,
            "scatter" | "xy" => Kind::Scatter,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Column => "bar",
            Kind::Bar => "hbar",
            Kind::Line => "line",
            Kind::Pie => "pie",
            Kind::Scatter => "scatter",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub kind: Kind,
    pub title: String,
    /// Category labels (or x values for scatter charts, as text).
    pub categories: Vec<String>,
    /// X values for scatter charts.
    pub xs: Vec<f64>,
    pub series: Vec<Series>,
    pub x_title: String,
    pub y_title: String,
}

impl Chart {
    pub fn from_json(j: &Json) -> Result<Chart> {
        let kind = Kind::parse(j.get_str("type").unwrap_or("bar")).ok_or_else(|| Error::new("chart type must be bar, hbar, line, pie or scatter"))?;
        let categories: Vec<String> =
            j.get("categories").or_else(|| j.get("labels")).and_then(|c| c.arr()).map(|a| a.iter().map(json_label).collect()).unwrap_or_default();
        let mut series = Vec::new();
        match j.get("series") {
            Some(Json::Arr(a)) => {
                for (i, s) in a.iter().enumerate() {
                    let (name, vals) = match s {
                        Json::Arr(v) => (format!("Series {}", i + 1), v.clone()),
                        Json::Obj(_) => {
                            (s.get_str("name").unwrap_or("").to_string(), s.get("values").and_then(|v| v.arr()).map(|v| v.to_vec()).unwrap_or_default())
                        }
                        _ => return Err(Error::new("each series must be an object {name, values} or an array of numbers")),
                    };
                    series.push(Series { name, values: vals.iter().map(|v| v.num()).collect() });
                }
            }
            _ => {
                if let Some(v) = j.get("values").and_then(|v| v.arr()) {
                    series.push(Series { name: String::new(), values: v.iter().map(|x| x.num()).collect() });
                }
            }
        }
        if series.is_empty() {
            return Err(Error::new("chart needs \"series\": [{\"name\": ..., \"values\": [...]}]"));
        }
        let xs: Vec<f64> = j.get("x").and_then(|x| x.arr()).map(|a| a.iter().filter_map(|v| v.num()).collect()).unwrap_or_default();
        Ok(Chart {
            kind,
            title: j.get_str("title").unwrap_or("").to_string(),
            categories,
            xs,
            series,
            x_title: j.get_str("x_title").unwrap_or("").to_string(),
            y_title: j.get_str("y_title").unwrap_or("").to_string(),
        })
    }

    pub fn to_json(&self) -> Json {
        Json::obj()
            .with("type", self.kind.name())
            .with("title", self.title.as_str())
            .with("categories", Json::Arr(self.categories.iter().map(|c| Json::from(c.as_str())).collect()))
            .with(
                "series",
                Json::Arr(
                    self.series
                        .iter()
                        .map(|s| {
                            Json::obj()
                                .with("name", s.name.as_str())
                                .with("values", Json::Arr(s.values.iter().map(|v| v.map(Json::Num).unwrap_or(Json::Null)).collect()))
                        })
                        .collect(),
                ),
            )
    }
}

fn json_label(v: &Json) -> String {
    match v {
        Json::Str(s) => s.clone(),
        Json::Num(n) => crate::json::fmt_num(*n),
        Json::Null => String::new(),
        other => other.to_string(),
    }
}

/// Build a chart from a CSV/XLSX table (first column = categories, other
/// numeric columns = series; header row = names) or a JSON chart spec.
pub fn spec_from_input(
    cx: &mut Ctx,
    path: &str,
    kind: Option<&str>,
    title: Option<&str>,
    xcol: Option<&str>,
    ycols: Option<&str>,
    sheet: Option<&str>,
) -> Result<Chart> {
    let args: Vec<String> = match sheet {
        Some(s) => vec!["--sheet".into(), s.into()],
        None => Vec::new(),
    };
    let _ = args;
    if crate::app::ext(path) == "json" {
        let j = Json::parse(&crate::app::decode_text(&cx.host.read(path)?))?;
        let mut c = Chart::from_json(&j)?;
        if let Some(k) = kind {
            c.kind = Kind::parse(k).ok_or_else(|| Error::new("chart --type must be bar, hbar, line, pie or scatter"))?;
        }
        if let Some(t) = title {
            c.title = t.to_string();
        }
        return Ok(c);
    }
    let loaded = cx.load_simple(path, sheet)?;
    let mut wb = match loaded {
        Loaded::Sheet(wb) => wb,
        _ => return Err(Error::new("chart data must be CSV, XLSX or a JSON chart spec")),
    };
    if wb.sheets.iter().any(|s| s.cells().any(|(_, _, c)| c.formula.is_some() && c.value.is_empty())) {
        wb.recalc(&Default::default());
    }
    let si = match sheet {
        Some(s) => wb.sheet_index(s).ok_or_else(|| Error::new(format!("no sheet {s:?}")))?,
        None => 0,
    };
    let sh = &wb.sheets[si];
    let r = sh.data_range().ok_or_else(|| Error::new("no data"))?;
    let col_of = |s: &str| -> Result<u32> {
        if let Some(c) = crate::sheet::refs::col_index(s) {
            if s.chars().all(|c| c.is_ascii_alphabetic()) && s.len() <= 3 {
                return Ok(c);
            }
        }
        for c in r.c0..=r.c1 {
            if sh.value(r.r0, c).to_plain().eq_ignore_ascii_case(s) {
                return Ok(c);
            }
        }
        Err(Error::new(format!("no column {s:?} (use a header name or a column letter)")))
    };
    let xc = match xcol {
        Some(x) => col_of(x)?,
        None => r.c0,
    };
    let ycs: Vec<u32> = match ycols {
        Some(y) => y.split(',').map(|s| col_of(s.trim())).collect::<Result<_>>()?,
        None => (r.c0..=r.c1).filter(|&c| c != xc && (r.r0 + 1..=r.r1).any(|rr| matches!(sh.value(rr, c), Value::Number(_)))).collect(),
    };
    if ycs.is_empty() {
        return Err(Error::new("no numeric columns to plot"));
    }
    let header_is_text = ycs.iter().all(|&c| matches!(sh.value(r.r0, c), Value::Text(_)));
    let first = if header_is_text { r.r0 + 1 } else { r.r0 };
    let mut categories = Vec::new();
    let mut xs = Vec::new();
    for row in first..=r.r1 {
        categories.push(wb.display(si, row, xc));
        if let Value::Number(n) = sh.value(row, xc) {
            xs.push(*n);
        }
    }
    let series = ycs
        .iter()
        .map(|&c| Series {
            name: if header_is_text { sh.value(r.r0, c).to_plain() } else { crate::sheet::refs::col_name(c) },
            values: (first..=r.r1).map(|row| if let Value::Number(n) = sh.value(row, c) { Some(*n) } else { None }).collect(),
        })
        .collect();
    let kind = match kind {
        Some(k) => Kind::parse(k).ok_or_else(|| Error::new("chart --type must be bar, hbar, line, pie or scatter"))?,
        None => Kind::Column,
    };
    let x_title = if header_is_text { sh.value(r.r0, xc).to_plain() } else { String::new() };
    Ok(Chart { kind, title: title.unwrap_or("").to_string(), categories, xs, series, x_title, y_title: String::new() })
}

/// "Nice" axis bounds and step covering [lo, hi].
pub fn nice_axis(lo: f64, hi: f64, ticks: usize) -> (f64, f64, f64) {
    let (mut lo, mut hi) = (lo.min(hi), lo.max(hi));
    if (hi - lo).abs() < 1e-12 {
        if hi == 0.0 {
            hi = 1.0;
        } else {
            lo = lo.min(0.0);
            hi = hi.max(0.0);
            if lo == hi {
                hi = lo + 1.0;
            }
        }
    }
    let raw = (hi - lo) / ticks.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let norm = raw / mag;
    let step = mag
        * if norm <= 1.0 {
            1.0
        } else if norm <= 2.0 {
            2.0
        } else if norm <= 2.5 {
            2.5
        } else if norm <= 5.0 {
            5.0
        } else {
            10.0
        };
    ((lo / step).floor() * step, (hi / step).ceil() * step, step)
}

fn fmt_tick(v: f64, step: f64) -> String {
    let dec = if step >= 1.0 { 0 } else { (-step.log10()).ceil() as usize };
    let a = v.abs();
    if a >= 1e9 && step >= 1e8 {
        return format!("{}B", crate::json::fmt_num((v / 1e9 * 100.0).round() / 100.0));
    }
    if a >= 1e6 && step >= 1e5 {
        return format!("{}M", crate::json::fmt_num((v / 1e6 * 100.0).round() / 100.0));
    }
    if a >= 1e4 && step >= 1e3 {
        return format!("{}k", crate::json::fmt_num((v / 1e3 * 100.0).round() / 100.0));
    }
    let s = format!("{v:.dec$}");
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}

/// Draw a chart into page `pi` of `out`, in the box (x, y, w, h).
pub fn draw(c: &Chart, out: &mut Output, pi: usize, x: f32, y: f32, w: f32, h: f32) {
    let sans = Style::new(Family::Sans, false, false);
    let bold = Style::new(Family::Sans, true, false);
    let fs = (h / 28.0).clamp(7.0, 12.0);
    let mut top = y + 6.0;
    if !c.title.is_empty() {
        let ts = fs * 1.35;
        let tw = out.measure(&c.title, ts, bold);
        out.text(pi, x + (w - tw) / 2.0, top + ts, ts, bold, 0x262626, &c.title);
        top += ts * 1.6;
    }
    // Legend at the bottom when there are several series (or for pies).
    let names: Vec<String> = if c.kind == Kind::Pie { c.categories.clone() } else { c.series.iter().map(|s| s.name.clone()).collect() };
    let show_legend = (c.kind == Kind::Pie || c.series.len() > 1) && names.iter().any(|n| !n.is_empty());
    let mut bottom = y + h - 6.0;
    if show_legend {
        let items: Vec<(String, f32)> = names.iter().map(|n| (n.clone(), out.measure(n, fs, sans) + fs * 2.2)).collect();
        let total: f32 = items.iter().map(|i| i.1).sum();
        let ly = bottom - fs * 0.5;
        let mut lx = x + ((w - total) / 2.0).max(4.0);
        for (i, (n, iw)) in items.iter().enumerate() {
            let col = PALETTE[i % PALETTE.len()];
            out.pages[pi].items.push(Item::Rect { x: lx, y: ly - fs * 0.8, w: fs * 0.8, h: fs * 0.8, fill: Some(col), stroke: None });
            out.text(pi, lx + fs * 1.1, ly, fs, sans, 0x404040, n);
            lx += iw;
        }
        bottom -= fs * 2.0;
    }
    if c.kind == Kind::Pie {
        draw_pie(c, out, pi, x, top, w, bottom - top, fs);
        return;
    }
    // Value range.
    let mut lo = f64::MAX;
    let mut hi = f64::MIN;
    for s in &c.series {
        for v in s.values.iter().flatten() {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
    }
    if lo > hi {
        lo = 0.0;
        hi = 1.0;
    }
    if c.kind != Kind::Scatter && c.kind != Kind::Line {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    let (vmin, vmax, step) = nice_axis(lo, hi, 5);
    let horizontal = c.kind == Kind::Bar;
    // Axis label space.
    let n_ticks = ((vmax - vmin) / step).round() as usize;
    let tick_labels: Vec<String> = (0..=n_ticks).map(|k| fmt_tick(vmin + k as f64 * step, step)).collect();
    let tick_w = tick_labels.iter().map(|t| out.measure(t, fs, sans)).fold(0.0f32, f32::max);
    let cat_w = c.categories.iter().map(|t| out.measure(t, fs, sans)).fold(0.0f32, f32::max).min(w * 0.3);
    let left = x + 8.0 + if horizontal { cat_w } else { tick_w } + 6.0 + if c.y_title.is_empty() { 0.0 } else { fs * 1.4 };
    let right = x + w - 12.0;
    let plot_bottom = bottom - fs * 1.8 - if c.x_title.is_empty() { 0.0 } else { fs * 1.4 };
    let plot_top = top + 4.0;
    let (pw, ph) = ((right - left).max(10.0), (plot_bottom - plot_top).max(10.0));
    let grid = Stroke::solid(0xD9D9D9, 0.6);
    let axis = Stroke::solid(0x8C8C8C, 0.8);
    let vpos = |v: f64| -> f32 {
        let t = ((v - vmin) / (vmax - vmin)) as f32;
        if horizontal {
            left + t * pw
        } else {
            plot_bottom - t * ph
        }
    };
    for (k, label) in tick_labels.iter().enumerate() {
        let v = vmin + k as f64 * step;
        let p = vpos(v);
        let lw = out.measure(label, fs, sans);
        if horizontal {
            out.pages[pi].items.push(Item::Line { x1: p, y1: plot_top, x2: p, y2: plot_bottom, stroke: grid });
            out.text(pi, p - lw / 2.0, plot_bottom + fs * 1.3, fs, sans, 0x595959, label);
        } else {
            out.pages[pi].items.push(Item::Line { x1: left, y1: p, x2: right, y2: p, stroke: grid });
            out.text(pi, left - 6.0 - lw, p + fs * 0.35, fs, sans, 0x595959, label);
        }
    }
    if !c.y_title.is_empty() && !horizontal {
        out.text(pi, x + 4.0, plot_top - 2.0, fs, sans, 0x595959, &c.y_title);
    }
    if !c.x_title.is_empty() {
        let tw = out.measure(&c.x_title, fs, sans);
        out.text(pi, left + (pw - tw) / 2.0, bottom - 2.0, fs, sans, 0x595959, &c.x_title);
    }
    let ncat = c.series.iter().map(|s| s.values.len()).max().unwrap_or(0).max(c.categories.len()).max(1);
    match c.kind {
        Kind::Column | Kind::Bar => {
            let ns = c.series.len().max(1) as f32;
            let band = if horizontal { ph } else { pw } / ncat as f32;
            let bw = band * 0.7 / ns;
            let zero = vpos(0f64.clamp(vmin, vmax));
            for (si, s) in c.series.iter().enumerate() {
                let col = PALETTE[si % PALETTE.len()];
                for (k, v) in s.values.iter().enumerate() {
                    let v = match v {
                        Some(v) => *v,
                        None => continue,
                    };
                    let p = vpos(v);
                    let off = band * k as f32 + band * 0.15 + bw * si as f32;
                    let item = if horizontal {
                        Item::Rect { x: zero.min(p), y: plot_top + off, w: (p - zero).abs(), h: bw, fill: Some(col), stroke: None }
                    } else {
                        Item::Rect { x: left + off, y: zero.min(p), w: bw, h: (p - zero).abs(), fill: Some(col), stroke: None }
                    };
                    out.pages[pi].items.push(item);
                }
            }
            // Category labels.
            let every = if horizontal { 1 } else { label_step(out, &c.categories, fs, band) };
            for (k, cat) in c.categories.iter().enumerate() {
                if k % every != 0 {
                    continue;
                }
                let cw = out.measure(cat, fs, sans);
                if horizontal {
                    out.text(pi, left - 6.0 - cw.min(cat_w), plot_top + band * (k as f32 + 0.5) + fs * 0.35, fs, sans, 0x404040, cat);
                } else {
                    out.text(pi, left + band * (k as f32 + 0.5) - cw / 2.0, plot_bottom + fs * 1.3, fs, sans, 0x404040, cat);
                }
            }
            if horizontal {
                out.pages[pi].items.push(Item::Line { x1: zero, y1: plot_top, x2: zero, y2: plot_bottom, stroke: axis });
            } else {
                out.pages[pi].items.push(Item::Line { x1: left, y1: zero, x2: right, y2: zero, stroke: axis });
            }
        }
        Kind::Line => {
            let band = pw / ncat as f32;
            for (si, s) in c.series.iter().enumerate() {
                let col = PALETTE[si % PALETTE.len()];
                let mut segs = Vec::new();
                for (k, v) in s.values.iter().enumerate() {
                    if let Some(v) = v {
                        let px = left + band * (k as f32 + 0.5);
                        let py = vpos(*v);
                        segs.push(if segs.is_empty() { Seg::M(px, py) } else { Seg::L(px, py) });
                    }
                }
                let pts: Vec<(f32, f32)> = segs.iter().filter_map(|s| if let Seg::M(a, b) | Seg::L(a, b) = s { Some((*a, *b)) } else { None }).collect();
                out.pages[pi].items.push(Item::Path { segs, fill: None, stroke: Some(Stroke::solid(col, 2.0)) });
                for (px, py) in pts {
                    let mut d = Vec::new();
                    arc(&mut d, px, py, 2.6, 2.6, 0.0, std::f32::consts::TAU, true);
                    d.push(Seg::Z);
                    out.pages[pi].items.push(Item::Path { segs: d, fill: Some(col), stroke: None });
                }
            }
            let every = label_step(out, &c.categories, fs, band);
            for (k, cat) in c.categories.iter().enumerate() {
                if k % every == 0 {
                    let cw = out.measure(cat, fs, sans);
                    out.text(pi, left + band * (k as f32 + 0.5) - cw / 2.0, plot_bottom + fs * 1.3, fs, sans, 0x404040, cat);
                }
            }
            out.pages[pi].items.push(Item::Line { x1: left, y1: plot_bottom, x2: right, y2: plot_bottom, stroke: axis });
        }
        Kind::Scatter => {
            let xs: Vec<f64> = if c.xs.len() >= ncat { c.xs.clone() } else { (1..=ncat).map(|i| i as f64).collect() };
            let (xmin, xmax, xstep) = nice_axis(xs.iter().cloned().fold(f64::MAX, f64::min), xs.iter().cloned().fold(f64::MIN, f64::max), 5);
            let xpos = |v: f64| left + ((v - xmin) / (xmax - xmin)) as f32 * pw;
            let nx = ((xmax - xmin) / xstep).round() as usize;
            for k in 0..=nx {
                let v = xmin + k as f64 * xstep;
                let p = xpos(v);
                let l = fmt_tick(v, xstep);
                let lw = out.measure(&l, fs, sans);
                out.pages[pi].items.push(Item::Line { x1: p, y1: plot_top, x2: p, y2: plot_bottom, stroke: grid });
                out.text(pi, p - lw / 2.0, plot_bottom + fs * 1.3, fs, sans, 0x595959, &l);
            }
            for (si, s) in c.series.iter().enumerate() {
                let col = PALETTE[si % PALETTE.len()];
                for (k, v) in s.values.iter().enumerate() {
                    if let (Some(v), Some(xv)) = (v, xs.get(k)) {
                        let mut d = Vec::new();
                        arc(&mut d, xpos(*xv), vpos(*v), 3.2, 3.2, 0.0, std::f32::consts::TAU, true);
                        d.push(Seg::Z);
                        out.pages[pi].items.push(Item::Path { segs: d, fill: Some(col), stroke: None });
                    }
                }
            }
            out.pages[pi].items.push(Item::Line { x1: left, y1: plot_bottom, x2: right, y2: plot_bottom, stroke: axis });
        }
        Kind::Pie => {}
    }
}

fn label_step(out: &mut Output, cats: &[String], fs: f32, band: f32) -> usize {
    let maxw = cats.iter().map(|t| out.measure(t, fs, Style::new(Family::Sans, false, false))).fold(0.0f32, f32::max);
    ((maxw + 6.0) / band.max(1.0)).ceil().max(1.0) as usize
}

#[allow(clippy::too_many_arguments)]
fn draw_pie(c: &Chart, out: &mut Output, pi: usize, x: f32, y: f32, w: f32, h: f32, fs: f32) {
    let s = match c.series.first() {
        Some(s) => s,
        None => return,
    };
    let vals: Vec<f64> = s.values.iter().map(|v| v.unwrap_or(0.0).max(0.0)).collect();
    let total: f64 = vals.iter().sum();
    if total <= 0.0 {
        return;
    }
    let r = (w.min(h) / 2.0 - fs * 1.5).max(10.0);
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let mut a = -std::f32::consts::FRAC_PI_2;
    let sans = Style::new(Family::Sans, false, false);
    for (i, v) in vals.iter().enumerate() {
        if *v <= 0.0 {
            continue;
        }
        let sweep = (*v / total) as f32 * std::f32::consts::TAU;
        let mut d = vec![Seg::M(cx, cy)];
        arc(&mut d, cx, cy, r, r, a, a + sweep, false);
        d.push(Seg::Z);
        out.pages[pi].items.push(Item::Path { segs: d, fill: Some(PALETTE[i % PALETTE.len()]), stroke: Some(Stroke::solid(0xFFFFFF, 1.0)) });
        let pct = format!("{:.0}%", v / total * 100.0);
        let mid = a + sweep / 2.0;
        if sweep > 0.25 {
            let lw = out.measure(&pct, fs, sans);
            out.text(
                pi,
                cx + mid.cos() * r * 0.65 - lw / 2.0,
                cy + mid.sin() * r * 0.65 + fs * 0.35,
                fs,
                Style::new(Family::Sans, true, false),
                0xFFFFFF,
                &pct,
            );
        }
        a += sweep;
    }
}

fn one_page<'a>(c: &Chart, w: f32, h: f32, fonts: crate::render::font::FontSet<'a>) -> Output<'a> {
    let mut out = Output::new(fonts);
    out.pages.push(Page::new(w, h));
    out.pages[0].items.push(Item::Rect { x: 0.0, y: 0.0, w, h, fill: Some(0xFFFFFF), stroke: None });
    draw(c, &mut out, 0, 0.0, 0.0, w, h);
    out
}

pub fn to_svg(c: &Chart, w: f32, h: f32) -> String {
    let mut out = one_page(c, w, h, crate::render::font::FontSet::standard_only());
    crate::render::svg::write(&mut out, 0)
}

pub fn to_pdf(c: &Chart, w: f32, h: f32) -> Result<Vec<u8>> {
    let mut out = one_page(c, w, h, crate::render::font::FontSet::standard_only());
    crate::render::pdf::write(&mut out)
}

/// PNG at `scale` pixels per point, drawing text with system fonts.
pub fn to_png(cx: &mut Ctx, c: &Chart, w: f32, h: f32, scale: f32) -> Result<Vec<u8>> {
    let host = cx.host;
    let read = move |p: &str| host.read(p).ok();
    let exists = move |p: &str| host.exists(p);
    let fonts = crate::render::host_fonts(cx, &read, &exists);
    let mut out = one_page(c, w, h, fonts);
    let png = crate::render::raster::png(&mut out, 0, scale * 72.0)?;
    cx.warnings.append(&mut out.warnings);
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis() {
        assert_eq!(nice_axis(0.0, 87.0, 5), (0.0, 100.0, 20.0));
        assert_eq!(nice_axis(-3.0, 12.0, 5), (-5.0, 15.0, 5.0));
        let c = Chart::from_json(&Json::parse(r#"{"type":"bar","title":"T","categories":["a","b"],"series":[{"name":"S","values":[1,2]}]}"#).unwrap()).unwrap();
        let svg = to_svg(&c, 400.0, 300.0);
        assert!(svg.contains("<rect") && svg.contains(">T</text>"));
    }
}
