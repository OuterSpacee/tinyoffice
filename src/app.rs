//! The command-line interface, independent of the platform.
//!
//! Everything a command needs from the outside world (files, the clock,
//! system fonts, output) goes through [`Host`], so the same code runs in
//! the native binary, under WASM and inside the MCP server.

use crate::docx::{self, edit, markdown::MdOptions, md_parse, Doc};
use crate::formula::{self, CalcOptions, CalcReport};
use crate::json::Json;
use crate::sheet::{self, refs, Value, Workbook};
use crate::{Error, Result};

/// What the CLI needs from its environment.
pub trait Host {
    fn read(&self, path: &str) -> Result<Vec<u8>>;
    /// Write a whole file. Implementations must not leave a partial file
    /// behind (write to a temporary name, then rename).
    fn write(&self, path: &str, data: &[u8]) -> Result<()>;
    fn exists(&self, path: &str) -> bool;
    fn print(&self, text: &str);
    fn eprint(&self, text: &str);
    /// Current local date-time as a spreadsheet serial number, if known.
    fn now(&self) -> Option<f64>;
    /// Extra font files (paths) to try for text outside the standard PDF
    /// fonts, before the system font directories.
    fn font_files(&self) -> Vec<String> {
        Vec::new()
    }
    /// Directories searched for system fonts by file name.
    fn font_dirs(&self) -> Vec<String> {
        Vec::new()
    }
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const SPEC: &str = "tinyoffice <command> - read, create, edit and render docx, xlsx and pptx
 convert IN OUT    by extension; in: docx xlsx pptx csv tsv md json(spec); out: those + pdf png svg txt
   OUT '-' prints (--to md); IN '-' reads stdin (--from md); --sheet S --page A4|Letter
   --landscape --pages 1-3 --dpi 96 --recalc --accept (tracked changes)
 inspect FILE      outline: sheets, headings + paragraph #, tables, slides
 get FILE [RANGE]  values of Sheet!A1:C9 or a name (--formulas)
 set FILE A1=5 B2==A1*2 'S!C1=text' -o OUT   set cells, recalc, save (arrays spill, A1#)
 recalc FILE [-o OUT]   report errors, cycles
 eval '=FORMULA' [--file F --sheet S]
 edit FILE -o OUT  docx/pptx: --replace OLD=NEW --fill data.json ({{key}}; arrays repeat rows)
   docx: --ops '[{\"insert\":\"**md**\",\"after\":\"text\"|\"index\":3,\"style\":\"Heading2\"},{\"delete\":true,\"contains\":\"x\"},
   {\"replace\":\"a\",\"with\":\"b\"},{\"table\":0,\"add_row\":[..]|\"delete_row\":2|\"set_cell\":[1,2],\"text\":\"x\"}]'
   pptx: {\"add_slide\":{\"title\",\"body\":[..]},\"at\":2} {\"delete_slide\"|\"duplicate_slide\"|\"move_slide\":3,\"to\":1}
 diff A B          text diff (docx pptx), cell diff (xlsx csv)
 chart DATA OUT    svg/png; --type bar|line|pie|scatter --title T --x COL --y COLS
 mcp               MCP server on stdio
--fill/--ops: file or inline JSON. --json: JSON output.
JSON specs
 doc:   {\"title\",\"page\":{\"size\":\"A4\"},\"footer\":\"left|centre|Page {PAGE}\",
   \"blocks\":[\"markdown\",{\"table\":[[..]]},{\"image\":\"a.png\"}]}
 sheet: {\"sheets\":[{\"name\",\"rows\":[[\"Item\",2,\"=B2*C2\"]],
   \"styles\":{\"A1:D1\":{\"bold\":true,\"fill\":\"#DDEBF7\",\"num_fmt\":\"0.0%\"}}}],\"names\":{\"Rate\":\"S!$B$1\"}}
 deck:  {\"slides\":[{\"title\",\"bullets\":[..],\"notes\",\"image\",\"table\",\"chart\"}]}, or Markdown with '---' between slides
Markdown: GFM, footnotes, <!-- pagebreak -->, front matter title/header/footer; CriticMarkup changes.
Exit 0 ok, 1 error, 2 usage, 3 diff found changes. Inputs are kept unless --in-place.
";

// ------------------------------------------------------------------ args

pub(crate) struct Args {
    pos: Vec<String>,
    opts: Vec<(String, String)>,
    flags: Vec<String>,
}

const BOOL_FLAGS: &[&str] = &["json", "recalc", "no-recalc", "landscape", "in-place", "formulas", "help", "version", "accept", "no-review", "force", "raw"];

impl Args {
    fn parse(args: &[String]) -> std::result::Result<Args, String> {
        let mut a = Args { pos: Vec::new(), opts: Vec::new(), flags: Vec::new() };
        let mut i = 0;
        while i < args.len() {
            let s = &args[i];
            if let Some(name) = s.strip_prefix("--") {
                if let Some((k, v)) = name.split_once('=') {
                    a.opts.push((k.to_string(), v.to_string()));
                } else if BOOL_FLAGS.contains(&name) {
                    a.flags.push(name.to_string());
                } else {
                    let v = args.get(i + 1).ok_or_else(|| format!("--{name} needs a value"))?;
                    a.opts.push((name.to_string(), v.clone()));
                    i += 1;
                }
            } else if s == "-o" {
                let v = args.get(i + 1).ok_or("-o needs a value")?;
                a.opts.push(("out".into(), v.clone()));
                i += 1;
            } else if s == "-h" {
                a.flags.push("help".into());
            } else {
                a.pos.push(s.clone());
            }
            i += 1;
        }
        Ok(a)
    }
    fn opt(&self, k: &str) -> Option<&str> {
        self.opts.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    fn all(&self, k: &str) -> Vec<&str> {
        self.opts.iter().filter(|(n, _)| n == k).map(|(_, v)| v.as_str()).collect()
    }
    fn flag(&self, k: &str) -> bool {
        self.flags.iter().any(|f| f == k)
    }
}

// ------------------------------------------------------------------ loading

pub fn ext(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((_, e)) => e.to_ascii_lowercase(),
        None => String::new(),
    }
}

fn dir_of(path: &str) -> String {
    match path.rfind(['/', '\\']) {
        Some(i) => path[..=i].to_string(),
        None => String::new(),
    }
}

fn join(dir: &str, rel: &str) -> String {
    if rel.starts_with('/') || rel.starts_with('\\') || rel.get(1..2) == Some(":") {
        rel.to_string()
    } else {
        format!("{dir}{rel}")
    }
}

/// A loaded document of any supported kind.
pub enum Loaded {
    Sheet(Workbook),
    Doc(Doc),
    Deck(crate::pptx::Deck),
}

impl Loaded {
    fn kind(&self) -> &'static str {
        match self {
            Loaded::Sheet(_) => "spreadsheet",
            Loaded::Doc(_) => "document",
            Loaded::Deck(_) => "presentation",
        }
    }
}

pub struct Ctx<'h> {
    pub host: &'h dyn Host,
    pub warnings: Vec<String>,
}

impl<'h> Ctx<'h> {
    pub fn new(host: &'h dyn Host) -> Ctx<'h> {
        Ctx { host, warnings: Vec::new() }
    }

    fn page(&self, a: &Args, default: docx::Page) -> Result<docx::Page> {
        let landscape = a.flag("landscape");
        match a.opt("page") {
            Some(p) => docx::Page::named(p, landscape).ok_or_else(|| Error::new(format!("unknown page size {p:?} (A3, A4, A5, Letter, Legal)"))),
            None => {
                let mut p = default;
                if landscape && p.width < p.height {
                    std::mem::swap(&mut p.width, &mut p.height);
                }
                Ok(p)
            }
        }
    }

    fn calc_options(&self, a: &Args) -> Result<CalcOptions> {
        let now = match a.opt("now") {
            Some(s) => {
                Some(sheet::dates::parse_date(&s.replace('T', " "), false).ok_or_else(|| Error::new(format!("bad --now {s:?} (use 2024-05-01T09:30)")))?)
            }
            None => self.host.now(),
        };
        Ok(CalcOptions { now, ..Default::default() })
    }

    /// Load any supported input.
    pub(crate) fn load(&mut self, path: &str, a: &Args) -> Result<Loaded> {
        let e = if path == "-" {
            a.opt("from")
                .map(|f| f.trim_start_matches('.').to_ascii_lowercase())
                .ok_or_else(|| Error::new("reading from stdin ('-') needs --from FORMAT (md, json, csv ...)"))?
        } else {
            ext(path)
        };
        let bytes = self.host.read(path)?;
        let dir = dir_of(path);
        let host = self.host;
        let loader = move |src: &str| -> Option<Vec<u8>> { host.read(&join(&dir, src)).ok() };
        let loaded = match e.as_str() {
            "xlsx" | "xlsm" => Loaded::Sheet(sheet::xlsx::read(&bytes)?),
            "csv" | "tsv" => {
                let text = decode_text(&bytes);
                let name = a.opt("sheet").map(String::from).unwrap_or_else(|| stem(path));
                let opts = sheet::csv::CsvOptions {
                    delimiter: if e == "tsv" { Some('\t') } else { a.opt("delimiter").and_then(|d| d.chars().next()) },
                    ..Default::default()
                };
                Loaded::Sheet(sheet::csv::read(&text, &name, &opts))
            }
            "docx" | "docm" => Loaded::Doc(docx::read(&bytes)?),
            "pptx" | "pptm" => Loaded::Deck(crate::pptx::read(&bytes)?),
            "md" | "markdown" | "txt" => {
                let text = decode_text(&bytes);
                let text = if e == "txt" { plain_to_md(&text) } else { text };
                if (a.opt("to") == Some("pptx")) || a.pos.get(1).is_some_and(|o| ext(o) == "pptx") {
                    Loaded::Deck(crate::pptx::from_markdown(&text, &loader)?)
                } else {
                    let page = self.page(a, docx::Page::a4())?;
                    let input = md_parse::MdInput { load_image: &loader, page };
                    Loaded::Doc(md_parse::parse(&text, &input))
                }
            }
            "json" => {
                let j = Json::parse(&decode_text(&bytes))?;
                if j.get("sheets").is_some() || j.get("rows").is_some() || j.get("cells").is_some() {
                    Loaded::Sheet(sheet::spec::from_json(&j)?)
                } else if j.get("slides").is_some() {
                    Loaded::Deck(crate::pptx::from_json(&j, &loader)?)
                } else {
                    let mut d = docx::spec::from_json(&j, &loader)?;
                    if a.opt("page").is_some() || a.flag("landscape") {
                        d.page = self.page(a, d.page.clone())?;
                    }
                    Loaded::Doc(d)
                }
            }
            "" => return Err(Error::new(format!("{path}: no file extension, cannot tell the format"))),
            other => return Err(Error::new(format!("{path}: unsupported input format .{other}"))),
        };
        match &loaded {
            Loaded::Sheet(wb) => self.warnings.extend(wb.warnings.iter().cloned()),
            Loaded::Doc(d) => self.warnings.extend(d.warnings.iter().cloned()),
            Loaded::Deck(d) => self.warnings.extend(d.warnings.iter().cloned()),
        }
        Ok(loaded)
    }

    /// Load a file with default options (used by `chart`).
    pub fn load_simple(&mut self, path: &str, sheet: Option<&str>) -> Result<Loaded> {
        let mut a = Args { pos: Vec::new(), opts: Vec::new(), flags: Vec::new() };
        if let Some(s) = sheet {
            a.opts.push(("sheet".into(), s.into()));
        }
        self.load(path, &a)
    }

    /// Recalculate when asked to, or when formulas have no cached values.
    fn ensure_calc(&mut self, wb: &mut Workbook, a: &Args) -> Result<Option<CalcReport>> {
        if a.flag("no-recalc") {
            return Ok(None);
        }
        let missing = wb.sheets.iter().any(|s| s.cells().any(|(_, _, c)| c.formula.is_some() && c.value.is_empty()));
        let created = wb.source.is_none() && wb.sheets.iter().any(|s| s.cells().any(|(_, _, c)| c.formula.is_some()));
        if a.flag("recalc") || missing || created {
            let opts = self.calc_options(a)?;
            let rep = wb.recalc(&opts);
            self.report_calc(&rep);
            return Ok(Some(rep));
        }
        Ok(None)
    }

    fn report_calc(&mut self, rep: &CalcReport) {
        for c in &rep.circular {
            self.warnings.push(format!("circular reference: {}", c.join(" -> ")));
        }
        for (cell, m) in &rep.parse_errors {
            self.warnings.push(format!("{cell}: formula not understood: {m}"));
        }
        if !rep.unknown_functions.is_empty() {
            self.warnings.push(format!("functions not implemented (result #NAME?): {}", rep.unknown_functions.join(", ")));
        }
    }

    fn write_out(&self, path: &str, data: &[u8], a: &Args, input: Option<&str>) -> Result<()> {
        if path == "-" {
            return self.host.write("-", data);
        }
        if let Some(i) = input {
            if same_path(i, path) && !a.flag("in-place") {
                return Err(Error::new(format!("refusing to overwrite the input {path}; choose another output or pass --in-place")));
            }
        }
        self.host.write(path, data)
    }
}

/// A JSON option value: inline JSON (starting with `{` or `[`) or a file path.
fn json_arg(cx: &Ctx, v: &str) -> Result<Json> {
    let t = v.trim_start();
    if t.starts_with('{') || t.starts_with('[') {
        Json::parse(t)
    } else {
        Json::parse(&decode_text(&cx.host.read(v)?))
    }
}

fn same_path(a: &str, b: &str) -> bool {
    if a == "-" || b == "-" {
        return false;
    }
    let n = |s: &str| s.replace('\\', "/").trim_start_matches("./").to_ascii_lowercase();
    n(a) == n(b)
}

fn stem(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let s = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    let s: String = s.chars().filter(|c| !"[]:*?/\\".contains(*c)).take(31).collect();
    if s.is_empty() {
        "Sheet1".into()
    } else {
        s
    }
}

/// UTF-8 (with or without BOM), UTF-16 with BOM, else Windows-1252.
pub fn decode_text(b: &[u8]) -> String {
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if b.len() >= 2 && (b[..2] == [0xFF, 0xFE] || b[..2] == [0xFE, 0xFF]) {
        let le = b[0] == 0xFF;
        let units: Vec<u16> = b[2..].chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&x| crate::winansi::to_char(x).unwrap_or('\u{FFFD}')).collect(),
    }
}

fn plain_to_md(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let mut esc = String::new();
        for (i, c) in line.chars().enumerate() {
            if matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '#' | '|' | '~') || (i == 0 && matches!(c, '-' | '+' | '=')) {
                esc.push('\\');
            }
            esc.push(c);
        }
        // Keep single line breaks.
        out.push_str(&esc);
        out.push_str(if line.trim().is_empty() { "\n" } else { "  \n" });
    }
    out
}

fn sheet_arg(wb: &Workbook, a: &Args) -> Result<Option<usize>> {
    match a.opt("sheet") {
        Some(s) => match wb.sheet_index(s) {
            Some(i) => Ok(Some(i)),
            None => match s.parse::<usize>() {
                Ok(n) if n >= 1 && n <= wb.sheets.len() => Ok(Some(n - 1)),
                _ => Err(Error::new(format!("no sheet {s:?}; sheets: {}", wb.sheets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")))),
            },
        },
        None => Ok(None),
    }
}

// ------------------------------------------------------------------ commands

fn cmd_convert(cx: &mut Ctx, a: &Args) -> Result<()> {
    let (input, output) = match (a.pos.first(), a.pos.get(1)) {
        (Some(i), Some(o)) => (i.clone(), o.clone()),
        (Some(i), None) => match a.opt("out") {
            Some(o) => (i.clone(), o.to_string()),
            None => return Err(Error::new("usage: tinyoffice convert IN OUT")),
        },
        _ => return Err(Error::new("usage: tinyoffice convert IN OUT")),
    };
    let to = match a.opt("to") {
        Some(t) => t.to_ascii_lowercase(),
        None if output == "-" => return Err(Error::new("printing to stdout needs --to FORMAT")),
        None => ext(&output),
    };
    let loaded = cx.load(&input, a)?;
    let data = convert(cx, loaded, &to, a, &output)?;
    for (name, bytes) in &data.extra {
        cx.write_out(name, bytes, a, Some(&input))?;
    }
    cx.write_out(&output, &data.main, a, Some(&input))?;
    if output != "-" {
        let what = if data.pages > 0 { format!(" ({} page{})", data.pages, if data.pages == 1 { "" } else { "s" }) } else { String::new() };
        if a.flag("json") {
            let mut j = Json::obj().with("output", output.as_str()).with("bytes", data.main.len());
            if data.pages > 0 {
                j.set("pages", data.pages);
            }
            j.set("warnings", Json::Arr(cx.warnings.iter().map(|w| Json::from(w.as_str())).collect()));
            cx.host.print(&format!("{}\n", j.pretty()));
            cx.warnings.clear();
        } else {
            cx.host.print(&format!("wrote {output}{what}\n"));
        }
    }
    Ok(())
}

pub struct Converted {
    pub main: Vec<u8>,
    /// Extra files (images next to Markdown, pages after the first).
    pub extra: Vec<(String, Vec<u8>)>,
    pub pages: usize,
}

fn one(b: Vec<u8>) -> Converted {
    Converted { main: b, extra: Vec::new(), pages: 0 }
}

fn convert(cx: &mut Ctx, loaded: Loaded, to: &str, a: &Args, output: &str) -> Result<Converted> {
    let kind = loaded.kind();
    let unsupported = || Error::new(format!("cannot convert a {kind} to .{to}"));
    match loaded {
        Loaded::Sheet(mut wb) => {
            cx.ensure_calc(&mut wb, a)?;
            let only = sheet_arg(&wb, a)?;
            match to {
                "xlsx" | "xlsm" => Ok(one(sheet::xlsx::write(&wb)?)),
                "csv" | "tsv" => {
                    let si = only.unwrap_or(0);
                    if only.is_none() && wb.sheets.len() > 1 {
                        cx.warnings.push(format!(
                            "workbook has {} sheets; wrote the first ({}). Use --sheet NAME for another.",
                            wb.sheets.len(),
                            wb.sheets[0].name
                        ));
                    }
                    let delim = if to == "tsv" { '\t' } else { a.opt("delimiter").and_then(|d| d.chars().next()).unwrap_or(',') };
                    Ok(one(sheet::csv::write(&wb, si, delim, !a.flag("raw")).into_bytes()))
                }
                "md" | "markdown" => Ok(one(sheet::spec::to_markdown(&wb, only).into_bytes())),
                "txt" => {
                    let mut s = String::new();
                    for i in 0..wb.sheets.len() {
                        if only.is_none() || only == Some(i) {
                            if only.is_none() {
                                s.push_str(&format!("# {}\n", wb.sheets[i].name));
                            }
                            s.push_str(&sheet::csv::write(&wb, i, '\t', true).replace("\r\n", "\n"));
                        }
                    }
                    Ok(one(s.into_bytes()))
                }
                "json" => Ok(one(format!("{}\n", sheet::spec::to_json(&wb, only).pretty()).into_bytes())),
                "pdf" | "png" | "svg" => {
                    let page = if a.opt("page").is_some() || a.flag("landscape") { Some(cx.page(a, docx::Page::a4())?) } else { None };
                    crate::render::sheet_to(cx, &wb, only, to, a.opt("pages"), dpi(a)?, output, page)
                }
                _ => Err(unsupported()),
            }
        }
        Loaded::Doc(doc) => match to {
            "docx" => Ok(one(docx::write(&doc)?)),
            "md" | "markdown" => {
                let stem_name = stem(output);
                let opts = MdOptions { image_dir: format!("{stem_name}_media"), review_marks: !a.flag("accept") };
                let md = docx::markdown::to_markdown(&doc, &opts);
                let mut extra = Vec::new();
                if output != "-" {
                    let dir = dir_of(output);
                    for (part, m) in &doc.media {
                        let name = part.rsplit('/').next().unwrap_or(part);
                        if md.contains(&format!("{}/{}", opts.image_dir, name)) {
                            extra.push((format!("{dir}{}/{}", opts.image_dir, name), m.bytes.clone()));
                        }
                    }
                }
                Ok(Converted { main: md.into_bytes(), extra, pages: 0 })
            }
            "txt" => Ok(one(docx::markdown::to_text(&doc).into_bytes())),
            "json" => Ok(one(format!("{}\n", docx::to_json(&doc).pretty()).into_bytes())),
            "pdf" | "png" | "svg" => crate::render::doc_to(cx, &doc, to, a.opt("pages"), dpi(a)?, output),
            _ => Err(unsupported()),
        },
        Loaded::Deck(deck) => match to {
            "pptx" => Ok(one(crate::pptx::write(&deck)?)),
            "md" | "markdown" => Ok(one(crate::pptx::to_markdown(&deck).into_bytes())),
            "txt" => Ok(one(crate::pptx::to_text(&deck).into_bytes())),
            "json" => Ok(one(format!("{}\n", crate::pptx::to_json(&deck).pretty()).into_bytes())),
            "pdf" | "png" | "svg" => crate::render::deck_to(cx, &deck, to, a.opt("pages"), dpi(a)?, output),
            _ => Err(unsupported()),
        },
    }
}

fn dpi(a: &Args) -> Result<f32> {
    match a.opt("dpi") {
        Some(d) => d.parse::<f32>().ok().filter(|x| *x >= 10.0 && *x <= 600.0).ok_or_else(|| Error::new("--dpi must be between 10 and 600")),
        None => Ok(96.0),
    }
}

fn cmd_inspect(cx: &mut Ctx, a: &Args) -> Result<()> {
    let path = a.pos.first().ok_or_else(|| Error::new("usage: tinyoffice inspect FILE"))?.clone();
    let loaded = cx.load(&path, a)?;
    let j = inspect(cx, loaded, a)?;
    if a.flag("json") {
        cx.host.print(&format!("{}\n", j.pretty()));
    } else {
        cx.host.print(&inspect_text(&j));
    }
    Ok(())
}

fn inspect(cx: &mut Ctx, loaded: Loaded, a: &Args) -> Result<Json> {
    Ok(match loaded {
        Loaded::Sheet(mut wb) => {
            let rep = cx.ensure_calc(&mut wb, a)?;
            let mut sheets = Vec::new();
            let mut errors = Vec::new();
            for (si, s) in wb.sheets.iter().enumerate() {
                let mut n = 0;
                let mut f = 0;
                for (r, c, cell) in s.cells() {
                    if !cell.value.is_empty() || cell.formula.is_some() {
                        n += 1;
                    }
                    if cell.formula.is_some() {
                        f += 1;
                        if let Value::Error(e) = &cell.value {
                            if errors.len() < 50 {
                                errors.push(Json::from(format!("{}!{} {}", refs::quote_sheet(&s.name), refs::cell_name(r, c), e.as_str())));
                            }
                        }
                    }
                }
                let mut sj = Json::obj()
                    .with("name", s.name.as_str())
                    .with("range", s.data_range().map(|r| Json::from(r.name())).unwrap_or(Json::Null))
                    .with("cells", n)
                    .with("formulas", f);
                if s.visibility != sheet::Visibility::Visible {
                    sj.set("hidden", true);
                }
                if let Some(pa) = wb.print_area(si) {
                    sj.set("print_area", pa.name());
                }
                if !s.merges.is_empty() {
                    sj.set("merged", s.merges.len());
                }
                // Header row preview.
                if let Some(r) = s.data_range() {
                    let head: Vec<Json> = (r.c0..=r.c1.min(r.c0 + 11)).map(|c| Json::from(wb.display(si, r.r0, c))).collect();
                    sj.set("first_row", Json::Arr(head));
                }
                sheets.push(sj);
            }
            let mut j = Json::obj().with("type", "spreadsheet").with("sheets", Json::Arr(sheets));
            let names: Vec<(String, Json)> =
                wb.names.iter().filter(|n| !n.hidden && !n.name.starts_with("_xlnm.")).map(|n| (n.name.clone(), Json::from(n.formula.as_str()))).collect();
            if !names.is_empty() {
                j.set("names", Json::Obj(names));
            }
            if let Some(rep) = rep {
                j.set("recalculated", rep.formulas);
                if !rep.circular.is_empty() {
                    j.set("circular", Json::Arr(rep.circular.iter().map(|c| Json::from(c.join(" -> "))).collect()));
                }
            }
            if !errors.is_empty() {
                j.set("formula_errors", Json::Arr(errors));
            }
            j
        }
        Loaded::Doc(doc) => doc_outline(&doc),
        Loaded::Deck(deck) => crate::pptx::outline(&deck),
    })
}

/// Outline of a document: headings and tables with paragraph numbers
/// (the numbers `edit` uses), placeholders, review marks.
pub fn doc_outline(doc: &Doc) -> Json {
    let paras = doc.paragraphs();
    let mut outline = Vec::new();
    let mut placeholders: Vec<String> = Vec::new();
    for (i, p) in paras.iter().enumerate() {
        let t = p.text();
        let mut rest = t.as_str();
        while let Some(s) = rest.find("{{") {
            match rest[s..].find("}}") {
                Some(e) => {
                    let key = rest[s + 2..s + e].trim().to_string();
                    if !key.is_empty() && !placeholders.contains(&key) {
                        placeholders.push(key);
                    }
                    rest = &rest[s + e + 2..];
                }
                None => break,
            }
        }
        if let Some(h) = p.heading {
            outline.push(Json::obj().with("paragraph", i).with("level", h as usize).with("text", t.as_str()));
        }
    }
    let mut tables = Vec::new();
    let mut pi = 0usize;
    fn count_paras(blocks: &[docx::Block]) -> usize {
        blocks
            .iter()
            .map(|b| match b {
                docx::Block::Para(_) => 1,
                docx::Block::Table(t) => t.rows.iter().flat_map(|r| r.cells.iter()).map(|c| count_paras(&c.blocks)).sum(),
            })
            .sum()
    }
    for b in &doc.body {
        match b {
            docx::Block::Para(_) => pi += 1,
            docx::Block::Table(t) => {
                let head: Vec<Json> = t.rows.first().map(|r| r.cells.iter().map(|c| Json::from(cell_text(&c.blocks))).collect()).unwrap_or_default();
                tables.push(
                    Json::obj()
                        .with("table", tables.len())
                        .with("first_paragraph", pi)
                        .with("rows", t.rows.len())
                        .with("cols", t.grid.len().max(t.rows.first().map_or(0, |r| r.cells.len())))
                        .with("first_row", Json::Arr(head)),
                );
                pi += count_paras(std::slice::from_ref(b));
            }
        }
    }
    let mut changes = 0;
    let mut images = 0;
    for p in &paras {
        for i in &p.inlines {
            match i {
                docx::Inline::Text(r) if r.change.is_some() => changes += 1,
                docx::Inline::Image(_) => images += 1,
                _ => {}
            }
        }
    }
    let mut j = Json::obj().with("type", "document");
    if !doc.title.is_empty() {
        j.set("title", doc.title.as_str());
    }
    j.set(
        "page",
        Json::obj()
            .with("width_pt", doc.page.width)
            .with("height_pt", doc.page.height)
            .with("margins_pt", Json::Arr(vec![doc.page.top.into(), doc.page.right.into(), doc.page.bottom.into(), doc.page.left.into()])),
    );
    j.set("paragraphs", paras.len());
    j.set("words", doc.text().split_whitespace().count());
    j.set("outline", Json::Arr(outline));
    j.set("tables", Json::Arr(tables));
    j.set("images", images);
    if !doc.footnotes.is_empty() {
        j.set("footnotes", doc.footnotes.len());
    }
    if !doc.comments.is_empty() {
        j.set("comments", doc.comments.len());
    }
    if changes > 0 {
        j.set("tracked_changes", changes);
    }
    if !placeholders.is_empty() {
        j.set("placeholders", Json::Arr(placeholders.into_iter().map(Json::from).collect()));
    }
    j
}

fn cell_text(blocks: &[docx::Block]) -> String {
    blocks
        .iter()
        .filter_map(|b| match b {
            docx::Block::Para(p) => Some(p.text()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn inspect_text(j: &Json) -> String {
    let mut s = String::new();
    match j.get_str("type") {
        Some("spreadsheet") => {
            s.push_str("spreadsheet\n");
            for sh in j.get("sheets").and_then(|x| x.arr()).unwrap_or(&[]) {
                s.push_str(&format!(
                    "  sheet {:?}: {} ({} cells, {} formulas){}\n",
                    sh.get_str("name").unwrap_or(""),
                    sh.get_str("range").unwrap_or("empty"),
                    sh.get_num("cells").unwrap_or(0.0),
                    sh.get_num("formulas").unwrap_or(0.0),
                    if sh.get_bool("hidden") == Some(true) { " hidden" } else { "" }
                ));
                if let Some(h) = sh.get("first_row").and_then(|x| x.arr()) {
                    let cells: Vec<&str> = h.iter().filter_map(|x| x.str()).collect();
                    s.push_str(&format!("    first row: {}\n", cells.join(" | ")));
                }
            }
            if let Some(Json::Obj(n)) = j.get("names") {
                for (k, v) in n {
                    s.push_str(&format!("  name {k} = {}\n", v.str().unwrap_or("")));
                }
            }
            if let Some(e) = j.get("formula_errors").and_then(|x| x.arr()) {
                s.push_str(&format!("  formula errors: {}\n", e.iter().filter_map(|x| x.str()).collect::<Vec<_>>().join(", ")));
            }
            if let Some(c) = j.get("circular").and_then(|x| x.arr()) {
                for x in c {
                    s.push_str(&format!("  circular: {}\n", x.str().unwrap_or("")));
                }
            }
        }
        Some("document") => {
            let pg = j.get("page");
            let w = pg.and_then(|p| p.get_num("width_pt")).unwrap_or(0.0);
            let h = pg.and_then(|p| p.get_num("height_pt")).unwrap_or(0.0);
            s.push_str(&format!(
                "document: {} paragraphs, {} words, page {}x{} pt\n",
                j.get_num("paragraphs").unwrap_or(0.0),
                j.get_num("words").unwrap_or(0.0),
                w,
                h
            ));
            if let Some(t) = j.get_str("title") {
                s.push_str(&format!("  title: {t}\n"));
            }
            for o in j.get("outline").and_then(|x| x.arr()).unwrap_or(&[]) {
                let lvl = o.get_num("level").unwrap_or(1.0) as usize;
                s.push_str(&format!(
                    "  #{:<4} {}{}\n",
                    o.get_num("paragraph").unwrap_or(0.0),
                    "  ".repeat(lvl.saturating_sub(1)),
                    o.get_str("text").unwrap_or("")
                ));
            }
            for t in j.get("tables").and_then(|x| x.arr()).unwrap_or(&[]) {
                let head: Vec<&str> = t.get("first_row").and_then(|x| x.arr()).map(|a| a.iter().filter_map(|x| x.str()).collect()).unwrap_or_default();
                s.push_str(&format!(
                    "  table {} at #{}: {}x{} [{}]\n",
                    t.get_num("table").unwrap_or(0.0),
                    t.get_num("first_paragraph").unwrap_or(0.0),
                    t.get_num("rows").unwrap_or(0.0),
                    t.get_num("cols").unwrap_or(0.0),
                    head.join(" | ")
                ));
            }
            for k in ["images", "footnotes", "comments", "tracked_changes"] {
                if let Some(n) = j.get_num(k) {
                    if n > 0.0 {
                        s.push_str(&format!("  {}: {n}\n", k.replace('_', " ")));
                    }
                }
            }
            if let Some(p) = j.get("placeholders").and_then(|x| x.arr()) {
                s.push_str(&format!("  placeholders: {}\n", p.iter().filter_map(|x| x.str()).map(|k| format!("{{{{{k}}}}}")).collect::<Vec<_>>().join(" ")));
            }
        }
        _ => {
            s.push_str(&crate::pptx::outline_text(j));
        }
    }
    s
}

fn cmd_get(cx: &mut Ctx, a: &Args) -> Result<()> {
    let path = a.pos.first().ok_or_else(|| Error::new("usage: tinyoffice get FILE [RANGE]"))?.clone();
    let mut wb = match cx.load(&path, a)? {
        Loaded::Sheet(wb) => wb,
        _ => return Err(Error::new("get works on spreadsheets (xlsx, csv)")),
    };
    cx.ensure_calc(&mut wb, a)?;
    let (si, rect) = match a.pos.get(1) {
        Some(r) => {
            let (si, rect) = wb.resolve(r).ok_or_else(|| Error::new(format!("cannot resolve {r:?} (use A1:C3, Sheet!A1 or a defined name)")))?;
            (si, Some(clip_rect(&wb, si, rect)))
        }
        None => (sheet_arg(&wb, a)?.unwrap_or(0), None),
    };
    if a.flag("json") {
        cx.host.print(&format!("{}\n", sheet::spec::sheet_json(&wb, si, rect).pretty()));
    } else if let Some(r) = rect.filter(|r| r.is_cell()) {
        let cell = wb.sheets[si].get(r.r0, r.c0);
        let shown = wb.display(si, r.r0, r.c0);
        match cell.and_then(|c| c.formula.as_ref()) {
            Some(f) if a.flag("formulas") => cx.host.print(&format!("={f}\t{shown}\n")),
            _ => cx.host.print(&format!("{shown}\n")),
        }
    } else if a.flag("formulas") {
        let s = &wb.sheets[si];
        let rect = rect.or_else(|| s.data_range());
        for (r, c, cell) in s.cells() {
            if rect.is_some_and(|x| x.contains(r, c)) {
                if let Some(f) = &cell.formula {
                    cx.host.print(&format!("{}\t={}\t{}\n", refs::cell_name(r, c), f, wb.display(si, r, c)));
                }
            }
        }
    } else {
        cx.host.print(&sheet::spec::sheet_markdown(&wb, si, rect));
    }
    Ok(())
}

/// Limit whole-column/row references to the used range.
fn clip_rect(wb: &Workbook, si: usize, r: refs::Rect) -> refs::Rect {
    match wb.sheets[si].data_range() {
        Some(u) => refs::Rect { r0: r.r0, c0: r.c0, r1: r.r1.min(u.r1.max(r.r0)), c1: r.c1.min(u.c1.max(r.c0)) },
        None => r,
    }
}

fn parse_cli_value(s: &str) -> Json {
    if s.starts_with('=') {
        return Json::Str(s.to_string());
    }
    match s {
        "" => return Json::Null,
        "TRUE" | "true" => return Json::Bool(true),
        "FALSE" | "false" => return Json::Bool(false),
        _ => {}
    }
    if let Ok(n) = s.parse::<f64>() {
        let leading_zero = s.len() > 1 && s.starts_with('0') && !s.starts_with("0.");
        if n.is_finite() && !leading_zero {
            return Json::Num(n);
        }
    }
    Json::Str(s.to_string())
}

fn cmd_set(cx: &mut Ctx, a: &Args) -> Result<()> {
    let path = a.pos.first().ok_or_else(|| Error::new("usage: tinyoffice set FILE A1=value ... -o OUT"))?.clone();
    let out = match a.opt("out") {
        Some(o) => o.to_string(),
        None if a.flag("in-place") => path.clone(),
        None => return Err(Error::new("set needs -o OUT (or --in-place)")),
    };
    let mut wb = match cx.load(&path, a)? {
        Loaded::Sheet(wb) => wb,
        _ => return Err(Error::new("set works on spreadsheets (xlsx, csv)")),
    };
    for asg in &a.pos[1..] {
        let (k, v) = asg.split_once('=').ok_or_else(|| Error::new(format!("expected CELL=VALUE, got {asg:?}")))?;
        sheet::spec::set_cell(&mut wb, k.trim(), &parse_cli_value(v))?;
    }
    if let Some(spec) = a.opt("spec") {
        let j = json_arg(cx, spec)?;
        sheet::spec::apply(&mut wb, &j)?;
    }
    let opts = cx.calc_options(a)?;
    let rep = wb.recalc(&opts);
    cx.report_calc(&rep);
    let bytes = match ext(&out).as_str() {
        "csv" => sheet::csv::write(&wb, sheet_arg(&wb, a)?.unwrap_or(0), ',', true).into_bytes(),
        "xlsx" | "xlsm" => sheet::xlsx::write(&wb)?,
        e => return Err(Error::new(format!("set writes .xlsx or .csv, not .{e}"))),
    };
    cx.write_out(&out, &bytes, a, if a.flag("in-place") { None } else { Some(&path) })?;
    print_calc(cx, &rep, a, Some(&out));
    Ok(())
}

fn print_calc(cx: &mut Ctx, rep: &CalcReport, a: &Args, out: Option<&str>) {
    if a.flag("json") {
        let mut j = Json::obj().with("formulas", rep.formulas);
        if let Some(o) = out {
            j.set("output", o);
        }
        j.set("errors", Json::Arr(rep.errors.iter().map(|(c, e)| Json::obj().with("cell", c.as_str()).with("error", e.as_str())).collect()));
        j.set("circular", Json::Arr(rep.circular.iter().map(|c| Json::Arr(c.iter().map(|x| Json::from(x.as_str())).collect())).collect()));
        j.set("unknown_functions", Json::Arr(rep.unknown_functions.iter().map(|x| Json::from(x.as_str())).collect()));
        j.set("volatile", rep.volatile);
        cx.host.print(&format!("{}\n", j.pretty()));
        cx.warnings.retain(|w| !w.starts_with("circular reference") && !w.starts_with("functions not implemented"));
    } else {
        let mut s = format!("recalculated {} formula{}", rep.formulas, if rep.formulas == 1 { "" } else { "s" });
        if !rep.errors.is_empty() {
            let list: Vec<String> = rep.errors.iter().take(20).map(|(c, e)| format!("{c} {e}")).collect();
            s.push_str(&format!(", {} with error values: {}{}", rep.errors.len(), list.join(", "), if rep.errors.len() > 20 { ", ..." } else { "" }));
        }
        if let Some(o) = out {
            s.push_str(&format!("; wrote {o}"));
        }
        cx.host.print(&format!("{s}\n"));
    }
}

fn cmd_recalc(cx: &mut Ctx, a: &Args) -> Result<()> {
    let path = a.pos.first().ok_or_else(|| Error::new("usage: tinyoffice recalc FILE [-o OUT]"))?.clone();
    let mut wb = match cx.load(&path, a)? {
        Loaded::Sheet(wb) => wb,
        _ => return Err(Error::new("recalc works on spreadsheets")),
    };
    let opts = cx.calc_options(a)?;
    let rep = wb.recalc(&opts);
    cx.report_calc(&rep);
    let out = a.opt("out").map(String::from).or_else(|| if a.flag("in-place") { Some(path.clone()) } else { None });
    if let Some(o) = &out {
        let bytes = match ext(o).as_str() {
            "xlsx" | "xlsm" => sheet::xlsx::write(&wb)?,
            "csv" => sheet::csv::write(&wb, sheet_arg(&wb, a)?.unwrap_or(0), ',', true).into_bytes(),
            e => return Err(Error::new(format!("recalc writes .xlsx or .csv, not .{e}"))),
        };
        cx.write_out(o, &bytes, a, if a.flag("in-place") { None } else { Some(&path) })?;
    }
    print_calc(cx, &rep, a, out.as_deref());
    Ok(())
}

fn cmd_eval(cx: &mut Ctx, a: &Args) -> Result<()> {
    let f = a.pos.first().ok_or_else(|| Error::new("usage: tinyoffice eval '=FORMULA' [--file F]"))?;
    let f = f.trim().trim_start_matches('=').to_string();
    let wb = match a.opt("file") {
        Some(p) => match cx.load(p, a)? {
            Loaded::Sheet(mut wb) => {
                cx.ensure_calc(&mut wb, a)?;
                wb
            }
            _ => return Err(Error::new("--file must be a spreadsheet")),
        },
        None => {
            let mut wb = Workbook::new();
            wb.add_sheet("Sheet1");
            wb
        }
    };
    let si = sheet_arg(&wb, a)?.unwrap_or(0);
    let opts = cx.calc_options(a)?;
    let v = formula::eval_formula(&wb, si, &f, &opts)?;
    if a.flag("json") {
        let j = match &v {
            formula::V::Arr(arr) => {
                Json::Arr((0..arr.rows).map(|r| Json::Arr((0..arr.cols).map(|c| sheet::spec::value_json(&arr.get(r, c).to_value())).collect())).collect())
            }
            other => sheet::spec::value_json(&other.to_value()),
        };
        cx.host.print(&format!("{}\n", j.to_text()));
    } else {
        cx.host.print(&format!("{}\n", formula::v_to_string(&v)));
    }
    Ok(())
}

fn cmd_edit(cx: &mut Ctx, a: &Args) -> Result<()> {
    let path = a.pos.first().ok_or_else(|| Error::new("usage: tinyoffice edit FILE -o OUT --replace OLD=NEW --fill data.json --ops ops.json"))?.clone();
    let out = match a.opt("out") {
        Some(o) => o.to_string(),
        None if a.flag("in-place") => path.clone(),
        None => return Err(Error::new("edit needs -o OUT (or --in-place)")),
    };
    let mut ops = Vec::new();
    for r in a.all("replace") {
        let (f, w) = r.split_once('=').ok_or_else(|| Error::new("--replace takes OLD=NEW"))?;
        ops.push(edit::EditOp::Replace { find: f.to_string(), replace: w.to_string() });
    }
    let mut fill = Json::obj();
    let mut has_fill = false;
    for d in a.all("fill") {
        let j = json_arg(cx, d)?;
        if let Json::Obj(m) = j {
            for (k, v) in m {
                fill.set(&k, v);
            }
            has_fill = true;
        } else {
            return Err(Error::new("--fill expects a JSON object"));
        }
    }
    for s in a.all("set") {
        let (k, v) = s.split_once('=').ok_or_else(|| Error::new("--set takes key=value"))?;
        fill.set(k, v);
        has_fill = true;
    }
    if has_fill {
        ops.push(edit::EditOp::Fill(fill));
    }
    if let Some(p) = a.opt("ops") {
        let j = json_arg(cx, p)?;
        ops.extend(edit::ops_from_json(&j)?);
    }
    if ops.is_empty() {
        return Err(Error::new("nothing to do: give --replace, --fill, --set or --ops"));
    }
    let bytes = cx.host.read(&path)?;
    let (data, report) = match ext(&path).as_str() {
        "docx" | "docm" => edit::edit(&bytes, &ops)?,
        "pptx" | "pptm" => crate::pptx::edit(&bytes, &ops)?,
        "xlsx" | "csv" => return Err(Error::new("use `tinyoffice set` to change spreadsheet cells")),
        e => return Err(Error::new(format!("edit works on .docx and .pptx, not .{e}"))),
    };
    if ext(&out) != ext(&path) {
        return Err(Error::new("edit keeps the format: the output must have the same extension as the input"));
    }
    cx.write_out(&out, &data, a, if a.flag("in-place") { None } else { Some(&path) })?;
    for m in &report.missing {
        cx.warnings.push(format!("no value for placeholder {{{{{m}}}}}"));
    }
    if a.flag("json") {
        let j = Json::obj()
            .with("output", out.as_str())
            .with("changes", Json::Arr(report.changes.iter().map(|c| Json::from(c.as_str())).collect()))
            .with("missing", Json::Arr(report.missing.iter().map(|c| Json::from(c.as_str())).collect()));
        cx.host.print(&format!("{}\n", j.pretty()));
        cx.warnings.retain(|w| !w.starts_with("no value for placeholder"));
    } else {
        for c in &report.changes {
            cx.host.print(&format!("{c}\n"));
        }
        cx.host.print(&format!("wrote {out}\n"));
    }
    Ok(())
}

fn cmd_diff(cx: &mut Ctx, a: &Args) -> Result<()> {
    let (pa, pb) = match (a.pos.first(), a.pos.get(1)) {
        (Some(x), Some(y)) => (x.clone(), y.clone()),
        _ => return Err(Error::new("usage: tinyoffice diff A B")),
    };
    let la = cx.load(&pa, a)?;
    let lb = cx.load(&pb, a)?;
    let d = crate::diff::diff(la, lb, &pa, &pb)?;
    if a.flag("json") {
        cx.host.print(&format!("{}\n", d.json.pretty()));
    } else {
        cx.host.print(&d.text);
    }
    if d.changes > 0 {
        return Err(Error::new(format!("{} difference{}", d.changes, if d.changes == 1 { "" } else { "s" })).with_code(3));
    }
    Ok(())
}

fn cmd_chart(cx: &mut Ctx, a: &Args) -> Result<()> {
    let (input, output) = match (a.pos.first(), a.pos.get(1).map(String::as_str).or(a.opt("out"))) {
        (Some(i), Some(o)) => (i.clone(), o.to_string()),
        _ => return Err(Error::new("usage: tinyoffice chart DATA.csv|xlsx|json OUT.svg|png [--type bar] [--title T]")),
    };
    let spec = crate::chart::spec_from_input(cx, &input, a.opt("type"), a.opt("title"), a.opt("x"), a.opt("y"), a.opt("sheet"))?;
    let to = ext(&output);
    let w = a.opt("width").and_then(|x| x.parse::<f32>().ok()).unwrap_or(640.0);
    let h = a.opt("height").and_then(|x| x.parse::<f32>().ok()).unwrap_or(400.0);
    let bytes = match to.as_str() {
        "svg" => crate::chart::to_svg(&spec, w, h).into_bytes(),
        "png" => crate::chart::to_png(cx, &spec, w, h, dpi(a)? / 96.0 * 2.0)?,
        "pdf" => crate::chart::to_pdf(&spec, w, h)?,
        e => return Err(Error::new(format!("chart writes .svg, .png or .pdf, not .{e}"))),
    };
    cx.write_out(&output, &bytes, a, Some(&input))?;
    cx.host.print(&format!("wrote {output}\n"));
    Ok(())
}

impl Error {
    /// Attach an exit code (default 1).
    pub fn with_code(self, code: i32) -> Error {
        Error(format!("\u{0}{code}\u{0}{}", self.0))
    }
    pub fn code(&self) -> (i32, &str) {
        if let Some(rest) = self.0.strip_prefix('\u{0}') {
            if let Some((n, msg)) = rest.split_once('\u{0}') {
                return (n.parse().unwrap_or(1), msg);
            }
        }
        (1, &self.0)
    }
}

/// Run a command line (without the program name). Returns the exit code.
pub fn run(host: &dyn Host, args: &[String]) -> i32 {
    let a = match Args::parse(args) {
        Ok(a) => a,
        Err(e) => {
            host.eprint(&format!("error: {e}\n"));
            return 2;
        }
    };
    if a.flag("version") {
        host.print(&format!("tinyoffice {VERSION}\n"));
        return 0;
    }
    let cmd = match a.pos.first() {
        Some(c) => c.clone(),
        None => {
            host.print(SPEC);
            return if a.flag("help") { 0 } else { 2 };
        }
    };
    let rest = Args { pos: a.pos[1..].to_vec(), opts: a.opts, flags: a.flags };
    if rest.flag("help") {
        host.print(SPEC);
        return 0;
    }
    let mut cx = Ctx::new(host);
    let r = match cmd.as_str() {
        "spec" | "help" => {
            host.print(SPEC);
            Ok(())
        }
        "convert" => cmd_convert(&mut cx, &rest),
        "inspect" => cmd_inspect(&mut cx, &rest),
        "get" => cmd_get(&mut cx, &rest),
        "set" => cmd_set(&mut cx, &rest),
        "recalc" => cmd_recalc(&mut cx, &rest),
        "eval" => cmd_eval(&mut cx, &rest),
        "edit" => cmd_edit(&mut cx, &rest),
        "diff" => cmd_diff(&mut cx, &rest),
        "chart" => cmd_chart(&mut cx, &rest),
        "mcp" => {
            host.eprint("tinyoffice mcp: the MCP server runs from the command-line binary\n");
            return 2;
        }
        "version" => {
            host.print(&format!("tinyoffice {VERSION}\n"));
            Ok(())
        }
        other => {
            host.eprint(&format!("error: unknown command {other:?}; run `tinyoffice spec`\n"));
            return 2;
        }
    };
    let mut seen = Vec::new();
    for w in &cx.warnings {
        if !seen.contains(w) {
            host.eprint(&format!("warning: {w}\n"));
            seen.push(w.clone());
        }
    }
    match r {
        Ok(()) => 0,
        Err(e) => {
            let (code, msg) = e.code();
            if code == 3 {
                // `diff` found differences: not an error message.
                return 3;
            }
            host.eprint(&format!("error: {msg}\n"));
            code
        }
    }
}
