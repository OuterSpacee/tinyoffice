//! Model Context Protocol server logic (JSON-RPC 2.0 over newline-delimited
//! stdio). Five tools, each a thin wrapper over a CLI command; the binary
//! owns the stdio loop and passes each line to [`handle`].

use crate::app::{run, Host, VERSION};
use crate::json::Json;
use crate::Result;
use std::cell::RefCell;

/// Host wrapper that captures printed output and serves `-` from memory.
struct Capture<'a> {
    inner: &'a dyn Host,
    out: RefCell<String>,
    err: RefCell<String>,
    stdin: Option<Vec<u8>>,
}

impl Host for Capture<'_> {
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        if path == "-" {
            return self.stdin.clone().ok_or_else(|| crate::Error::new("no inline content given"));
        }
        self.inner.read(path)
    }
    fn write(&self, path: &str, data: &[u8]) -> Result<()> {
        if path == "-" {
            self.out.borrow_mut().push_str(&String::from_utf8_lossy(data));
            return Ok(());
        }
        self.inner.write(path, data)
    }
    fn exists(&self, path: &str) -> bool {
        self.inner.exists(path)
    }
    fn print(&self, text: &str) {
        self.out.borrow_mut().push_str(text);
    }
    fn eprint(&self, text: &str) {
        self.err.borrow_mut().push_str(text);
    }
    fn now(&self) -> Option<f64> {
        self.inner.now()
    }
    fn font_files(&self) -> Vec<String> {
        self.inner.font_files()
    }
    fn font_dirs(&self) -> Vec<String> {
        self.inner.font_dirs()
    }
}

fn prop(kind: &str, desc: &str) -> Json {
    Json::obj().with("type", kind).with("description", desc)
}

fn tool(name: &str, desc: &str, props: Vec<(&str, Json)>, required: &[&str]) -> Json {
    let mut p = Json::obj();
    for (k, v) in props {
        p.set(k, v);
    }
    Json::obj().with("name", name).with("description", desc).with(
        "inputSchema",
        Json::obj().with("type", "object").with("properties", p).with("required", Json::Arr(required.iter().map(|r| Json::from(*r)).collect())),
    )
}

pub fn tools() -> Json {
    Json::Arr(vec![
        tool(
            "office_read",
            "Read a .docx, .xlsx, .csv, .pptx or .md file. Default: Markdown of the whole document (tables, lists, footnotes, comments, tracked changes; sheets as tables; slides with notes). outline=true gives the structure (headings with paragraph indexes, tables, sheets with used ranges and formula counts, slide titles). For spreadsheets, range (e.g. 'Sheet1!A1:D20' or a defined name) returns cell values.",
            vec![
                ("path", prop("string", "File to read")),
                ("format", prop("string", "md (default), text, json or csv")),
                ("outline", prop("boolean", "Return the document outline instead of its content")),
                ("range", prop("string", "Spreadsheet range or name, e.g. Sheet1!B2:D9")),
                ("sheet", prop("string", "Spreadsheet sheet name (default: all sheets, or the first for csv)")),
                ("formulas", prop("boolean", "With range: show formulas next to values")),
            ],
            &["path"],
        ),
        tool(
            "office_convert",
            "Create or convert a document; the output format follows the output extension. Markdown or a JSON spec -> .docx/.xlsx/.pptx; any input -> .pdf/.png/.svg (rendered pages), .md, .txt, .csv, .json. Give content (inline Markdown or JSON spec, with from='md'|'json') instead of input to create from scratch. Specs: doc {title, header, footer:'Page {PAGE} of {NUMPAGES}', blocks:['markdown', {heading, level}, {table:[[..]]}, {image}, {list:[..]}, {pagebreak:true}]}; sheet {sheets:[{name, rows:[['Item',2,'=B2*C2']], widths, styles:{'A1:C1':{bold:true, num_fmt:'#,##0.00'}}}], names}; deck {title, slides:[{title, bullets, notes, image, table, chart}]} or Markdown with '---' between slides. chart={type, title, x, y} draws a bar/line/pie/scatter chart from CSV/XLSX data to .svg/.png/.pdf.",
            vec![
                ("input", prop("string", "Input file path")),
                ("content", prop("string", "Inline input instead of a file (Markdown or JSON spec)")),
                ("from", prop("string", "Format of content: md (default) or json")),
                ("output", prop("string", "Output file path; its extension selects the format")),
                ("sheet", prop("string", "Sheet to use from a workbook")),
                ("page", prop("string", "Page size: A4, Letter, Legal, A3, A5")),
                ("landscape", prop("boolean", "Landscape pages")),
                ("pages", prop("string", "Pages to render, e.g. 1-3")),
                ("dpi", prop("number", "PNG resolution (default 96)")),
                ("recalc", prop("boolean", "Recalculate formulas before writing")),
                ("chart", prop("object", "Draw a chart from tabular input: {type: bar|hbar|line|pie|scatter, title, x: column, y: 'col1,col2'}")),
            ],
            &["output"],
        ),
        tool(
            "office_edit",
            "Edit a copy of a document, keeping its formatting. .docx/.pptx: replace {old: new}, fill {key: value} for {{key}} placeholders (an array value repeats the table row holding its placeholders), ops [{insert:'**md**', after:'text'|index:3, style:'Heading2'}, {delete:true, contains:'x'}, {table:0, add_row:['a','b']}, {table:0, delete_row:2}, {table:0, set_cell:[1,2], text:'x'}]; .pptx slides (numbered from 1): {add_slide:{title, body:[..], layout}, at:2}, {delete_slide:3}, {duplicate_slide:1, to:4}, {move_slide:5, to:1}. .xlsx/.csv: cells {'A1': 5, 'Sheet2!B3': '=SUM(A1:A9)'} then recalculation.",
            vec![
                ("path", prop("string", "Document to edit")),
                ("output", prop("string", "Where to write the edited copy (same extension)")),
                ("replace", prop("object", "Text replacements, old -> new")),
                ("fill", prop("object", "Template values for {{placeholders}}")),
                ("ops", prop("array", "Structural edits (Word paragraphs and tables, PowerPoint slides)")),
                ("cells", prop("object", "Spreadsheet cell values or formulas")),
                ("in_place", prop("boolean", "Allow output to be the input file (written atomically)")),
            ],
            &["path", "output"],
        ),
        tool(
            "office_calc",
            "Spreadsheet formulas. With formula: evaluate it (alone, or against path/sheet), e.g. '=PMT(5%/12,360,-250000)' or '=SUM(Sales!B2:B99)'. Without formula: recalculate the workbook at path, report error cells, circular references and unknown functions, and save to output if given.",
            vec![
                ("formula", prop("string", "Formula to evaluate")),
                ("path", prop("string", "Workbook (.xlsx/.csv)")),
                ("sheet", prop("string", "Sheet for unqualified references")),
                ("output", prop("string", "Recalculated workbook to write")),
            ],
            &[],
        ),
        tool(
            "office_diff",
            "Compare two documents of the same kind: paragraph-level diff for .docx/.pptx/.md, cell-level (values and formulas) for .xlsx/.csv.",
            vec![("a", prop("string", "Old file")), ("b", prop("string", "New file"))],
            &["a", "b"],
        ),
    ])
}

fn s(v: &Json, k: &str) -> Option<String> {
    v.get(k).map(|x| match x {
        Json::Str(s) => s.clone(),
        other => other.to_text(),
    })
}

fn b(v: &Json, k: &str) -> bool {
    v.get_bool(k).unwrap_or(false)
}

/// Command line for a tool call, plus inline stdin content.
fn command(name: &str, a: &Json) -> std::result::Result<(Vec<String>, Option<Vec<u8>>), String> {
    let need = |k: &str| s(a, k).ok_or_else(|| format!("missing argument {k:?}"));
    let mut v: Vec<String> = Vec::new();
    let mut stdin = None;
    let push_opt = |v: &mut Vec<String>, flag: &str, key: &str| {
        if let Some(x) = s(a, key) {
            v.push(format!("--{flag}"));
            v.push(x);
        }
    };
    match name {
        "office_read" => {
            let path = need("path")?;
            let fmt = s(a, "format").unwrap_or_else(|| "md".into());
            if b(a, "outline") {
                v.extend(["inspect".into(), path]);
                if fmt == "json" {
                    v.push("--json".into());
                }
            } else if let Some(r) = s(a, "range") {
                v.extend(["get".into(), path, r]);
                if fmt == "json" {
                    v.push("--json".into());
                }
                if b(a, "formulas") {
                    v.push("--formulas".into());
                }
            } else {
                let to = match fmt.as_str() {
                    "text" | "txt" => "txt",
                    "md" | "markdown" => "md",
                    "json" => "json",
                    "csv" => "csv",
                    o => return Err(format!("unknown format {o:?} (md, text, json, csv)")),
                };
                v.extend(["convert".into(), path, "-".into(), "--to".into(), to.into()]);
                push_opt(&mut v, "sheet", "sheet");
            }
        }
        "office_convert" => {
            let output = need("output")?;
            let input = match (s(a, "input"), s(a, "content")) {
                (Some(i), _) => i,
                (None, Some(c)) => {
                    stdin = Some(c.into_bytes());
                    let from = s(a, "from").unwrap_or_else(|| {
                        if stdin.as_ref().is_some_and(|c| c.trim_ascii_start().first() == Some(&b'{')) {
                            "json".into()
                        } else {
                            "md".into()
                        }
                    });
                    v.extend(["--from".into(), from]);
                    "-".into()
                }
                _ => return Err("give input (a file) or content (inline Markdown/JSON)".into()),
            };
            if let Some(ch) = a.get("chart").filter(|c| !c.is_null()) {
                v.extend(["chart".into(), input, output]);
                for k in ["type", "title", "x", "y", "width", "height"] {
                    if let Some(x) = s(ch, k) {
                        v.push(format!("--{k}"));
                        v.push(x);
                    }
                }
                push_opt(&mut v, "sheet", "sheet");
            } else {
                v.extend(["convert".into(), input, output]);
                for k in ["sheet", "page", "pages", "dpi"] {
                    push_opt(&mut v, k, k);
                }
                for k in ["landscape", "recalc"] {
                    if b(a, k) {
                        v.push(format!("--{k}"));
                    }
                }
            }
        }
        "office_edit" => {
            let path = need("path")?;
            let output = need("output")?;
            if let Some(cells) = a.get("cells").and_then(|c| c.entries()) {
                v.extend(["set".into(), path, "-o".into(), output]);
                for (k, val) in cells {
                    let t = match val {
                        Json::Str(x) => x.clone(),
                        Json::Bool(x) => {
                            if *x {
                                "TRUE".into()
                            } else {
                                "FALSE".into()
                            }
                        }
                        Json::Null => String::new(),
                        o => o.to_text(),
                    };
                    v.push(format!("{k}={t}"));
                }
            } else {
                v.extend(["edit".into(), path, "-o".into(), output]);
                let mut ops: Vec<Json> = Vec::new();
                if let Some(r) = a.get("replace").and_then(|r| r.entries()) {
                    for (k, val) in r {
                        ops.push(Json::obj().with("replace", k.as_str()).with("with", val.to_text()));
                    }
                }
                if let Some(o) = a.get("ops").and_then(|o| o.arr()) {
                    ops.extend(o.iter().cloned());
                }
                if !ops.is_empty() {
                    v.extend(["--ops".into(), Json::Arr(ops).to_string()]);
                }
                if let Some(f) = a.get("fill").filter(|f| f.entries().is_some()) {
                    v.extend(["--fill".into(), f.to_string()]);
                }
            }
            if b(a, "in_place") {
                v.push("--in-place".into());
            }
        }
        "office_calc" => {
            if let Some(f) = s(a, "formula") {
                v.extend(["eval".into(), f]);
                push_opt(&mut v, "file", "path");
                push_opt(&mut v, "sheet", "sheet");
            } else {
                v.extend(["recalc".into(), need("path")?]);
                push_opt(&mut v, "out", "output");
                push_opt(&mut v, "sheet", "sheet");
                v.push("--json".into());
            }
        }
        "office_diff" => {
            v.extend(["diff".into(), need("a")?, need("b")?]);
        }
        other => return Err(format!("unknown tool {other:?}")),
    }
    Ok((v, stdin))
}

/// Run one tool call; returns (text, is_error).
pub fn call(host: &dyn Host, name: &str, args: &Json) -> (String, bool) {
    let (argv, stdin) = match command(name, args) {
        Ok(x) => x,
        Err(e) => return (e, true),
    };
    let cap = Capture { inner: host, out: RefCell::new(String::new()), err: RefCell::new(String::new()), stdin };
    let code = run(&cap, &argv);
    let mut text = cap.out.into_inner();
    let err = cap.err.into_inner();
    if !err.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err);
    }
    if text.is_empty() {
        text = if code == 0 { "ok".into() } else { format!("failed (exit {code})") };
    }
    // Exit 3 = diff found differences: a result, not an error.
    (text, code != 0 && code != 3)
}

fn reply(id: &Json, result: Json) -> String {
    Json::obj().with("jsonrpc", "2.0").with("id", id.clone()).with("result", result).to_string()
}

fn error(id: &Json, code: i32, msg: &str) -> String {
    Json::obj().with("jsonrpc", "2.0").with("id", id.clone()).with("error", Json::obj().with("code", code).with("message", msg)).to_string()
}

/// Handle one JSON-RPC message; returns the response line, if any.
pub fn handle(host: &dyn Host, line: &str) -> Option<String> {
    let msg = match Json::parse(line) {
        Ok(m) => m,
        Err(e) => return Some(error(&Json::Null, -32700, &format!("parse error: {e}"))),
    };
    let id = msg.get("id").cloned();
    let method = msg.get_str("method").unwrap_or("");
    let id = id?;
    let params = msg.get("params").cloned().unwrap_or(Json::obj());
    Some(match method {
        "initialize" => {
            let version = params.get_str("protocolVersion").unwrap_or("2025-06-18").to_string();
            reply(
                &id,
                Json::obj()
                    .with("protocolVersion", version)
                    .with("capabilities", Json::obj().with("tools", Json::obj()))
                    .with("serverInfo", Json::obj().with("name", "tinyoffice").with("version", VERSION))
                    .with("instructions", "Office documents without an office suite: read, create, edit and render .docx/.xlsx/.pptx, and evaluate spreadsheet formulas. Paths are relative to the server's working directory. Outputs are always written to the output path you give; inputs are never modified unless in_place is set."),
            )
        }
        "ping" => reply(&id, Json::obj()),
        "tools/list" => reply(&id, Json::obj().with("tools", tools())),
        "tools/call" => {
            let name = params.get_str("name").unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(Json::obj());
            let (text, is_error) = call(host, name, &args);
            reply(&id, Json::obj().with("content", Json::Arr(vec![Json::obj().with("type", "text").with("text", text)])).with("isError", is_error))
        }
        "resources/list" => reply(&id, Json::obj().with("resources", Json::Arr(Vec::new()))),
        "prompts/list" => reply(&id, Json::obj().with("prompts", Json::Arr(Vec::new()))),
        _ => error(&id, -32601, &format!("method not found: {method}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem {
        files: RefCell<std::collections::BTreeMap<String, Vec<u8>>>,
    }
    impl Host for Mem {
        fn read(&self, p: &str) -> Result<Vec<u8>> {
            self.files.borrow().get(p).cloned().ok_or_else(|| crate::Error::new(format!("{p}: not found")))
        }
        fn write(&self, p: &str, d: &[u8]) -> Result<()> {
            self.files.borrow_mut().insert(p.into(), d.to_vec());
            Ok(())
        }
        fn exists(&self, p: &str) -> bool {
            self.files.borrow().contains_key(p)
        }
        fn print(&self, _: &str) {}
        fn eprint(&self, _: &str) {}
        fn now(&self) -> Option<f64> {
            None
        }
    }

    #[test]
    fn protocol_and_tools() {
        let h = Mem { files: RefCell::new(Default::default()) };
        let r = handle(&h, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#).unwrap();
        assert!(r.contains("\"protocolVersion\":\"2025-03-26\""), "{r}");
        assert!(handle(&h, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        let r = handle(&h, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap();
        let j = Json::parse(&r).unwrap();
        assert_eq!(j.get("result").unwrap().get("tools").unwrap().arr().unwrap().len(), 5);
        // Create a workbook from inline JSON, then evaluate against it.
        let r = handle(&h, r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"office_convert","arguments":{"content":"{\"sheets\":[{\"name\":\"S\",\"rows\":[[1,2,\"=A1+B1\"]]}]}","output":"t.xlsx"}}}"#).unwrap();
        assert!(r.contains("\"isError\":false"), "{r}");
        let r =
            handle(&h, r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"office_calc","arguments":{"formula":"=C1*10","path":"t.xlsx"}}}"#)
                .unwrap();
        assert!(r.contains("\"text\":\"30\\n\""), "{r}");
        let r = handle(&h, r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"office_read","arguments":{"path":"missing.docx"}}}"#).unwrap();
        assert!(r.contains("\"isError\":true"), "{r}");
        let r = handle(&h, r#"{"jsonrpc":"2.0","id":6,"method":"nope"}"#).unwrap();
        assert!(r.contains("-32601"), "{r}");
    }
}
