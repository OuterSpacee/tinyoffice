# AGENTS.md

Notes for coding agents working on this repository. For *using* tinyoffice from an agent, see [SKILL.md](SKILL.md) and [llms.txt](llms.txt).

## Layout

| Path | What it is |
|---|---|
| `src/lib.rs` | Library root. The library does no I/O: everything goes through `app::Host`. |
| `src/app.rs` | Command-line logic (`run(host, args) -> exit code`) and the `spec` text. |
| `src/main.rs` | Native host: files (atomic writes), stdout, clock, system fonts, MCP stdio loop. |
| `src/mcp.rs` | MCP server: 5 tools mapped onto CLI commands. |
| `src/formula/` | Formula parser, evaluator and the 295 functions (`functions.rs` lists them). |
| `src/sheet/` | Workbook model, xlsx/csv read and write, number formats, dates, JSON spec. |
| `src/docx/` | Word model, reader, writer, Markdown in/out, template fill and structural edits. |
| `src/pptx/` | PowerPoint model, reader (layout/master/theme inheritance, table styles), writer, slide edits (`slides.rs`), renderer. |
| `src/render/` | Page layout and the PDF, SVG and PNG back ends; fonts (standard 14 + TrueType embedding). |
| `src/chart.rs` | Bar, line, pie and scatter charts to the render display list. |
| `src/diff.rs` | Paragraph and cell diffs. |
| `src/zip.rs`, `src/xml.rs`, `src/json.rs`, `src/opc.rs` | Small in-house formats; no external parser crates. |
| `wasm/` | WebAssembly build: a C ABI over `app::run` and `mcp::handle`. |
| `npm/` | Node wrapper around the WebAssembly module (disk mode and in-memory mode). |
| `tests/` | Integration tests. `tests/corpus/`: formula corpus and independent results. `tests/fixtures/`: files written by python-docx, openpyxl and python-pptx. `tests/readers.py`: opens the example outputs with independent readers. |
| `bench/bench.py` | Produces the speed and size numbers in the README (writes `bench/results.md`). |
| `bench/libreoffice_check.py` | Needs LibreOffice: loads every output with headless `soffice`, compares its recalculated values with tinyoffice's (it has dynamic arrays, which Excel 2021 lacks), and times PDF export (writes `bench/libreoffice.md`). |
| `bench/office_check.py` | Windows with Microsoft Office only: opens every output in Word, Excel and PowerPoint, compares Excel's recalculated values with tinyoffice's, and times PDF export (writes `bench/office.md`). |
| `examples/` | Runnable examples; `examples/run.sh` runs them all. |

## Rules

- Dependencies stay pure Rust and few (`miniz_oxide`, `ttf-parser`, `zune-jpeg`). No C libraries, no network.
- The library never touches the file system, clock or environment directly; add a `Host` method instead.
- Output is deterministic: no timestamps, random IDs or hash-map ordering in written files. `tests/cli.rs` checks byte-identical output.
- Never write over an input file unless the user passed `--in-place`; the native host writes through a temporary file and renames.
- Every command or option documented in the README or `spec` has a test or an example.
- `tinyoffice spec` must stay at or under 600 tokens (cl100k). `bench/bench.py` reports the count.

## Checks before a change is done

```sh
cargo build --release
cargo test
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p tinyoffice-wasm --target wasm32-unknown-unknown
node npm/build.js && node npm/test.js
bash examples/run.sh
```

For formula work, also run the corpus comparison:

```sh
cargo test --release --test formula_corpus
python tests/corpus/compare.py     # needs a venv with openpyxl, formulas, pycel
```

When you change a writer, run `bash examples/run.sh && python tests/readers.py` (openpyxl, python-docx, python-pptx, pypdf, pymupdf). With LibreOffice installed, run `python bench/libreoffice_check.py`. On a Windows machine with Microsoft Office, also run `python bench/office_check.py`: independent readers accept files that Word and Excel refuse. Do not use Word, Excel or PowerPoint while it runs. When you change layout, render pages to PNG and look at them.
