# tinyoffice

**Word, Excel and PowerPoint for agents and scripts: read, create, edit, recalculate and render office files with one 1.5 MiB binary.**

![Documents rendered by tinyoffice: an invoice, a report with a chart, a slide and a spreadsheet](docs/hero.png)

tinyoffice is a small headless office-document engine written in pure Rust. It reads and writes `.docx`, `.xlsx` and `.pptx`, recalculates spreadsheets with its own formula engine (295 functions, dynamic arrays that spill), and renders documents, sheets and slides to PDF, PNG and SVG. It is a single binary with no runtime dependencies, an npm package built from the same code as WebAssembly, and an MCP server. It is meant for the jobs people otherwise script against a headless office suite: turn Markdown into a Word report, fill a contract template, recalculate a model after changing an input, export a deck to PDF, diff two versions of a document.

Every image above is a page that tinyoffice rendered from the files in [examples/](examples/).

| Measured on one Windows 11 machine ([bench/results.md](bench/results.md)) | tinyoffice | Python libraries |
|---|---|---|
| Size on disk | 1.51 MiB binary (WebAssembly: 1.42 MiB, 0.54 MiB gzipped) | 32.6 MiB for openpyxl, python-docx, python-pptx and their dependencies (lxml, Pillow, XlsxWriter) |
| Recalculate a workbook with 8,006 formulas | **78 ms** (whole process) | pycel 9.5 s, formulas 17.5 s (in-process) |
| Read a 50,000-row `.xlsx` | **0.60 s** (to CSV) | openpyxl 0.87 s (read-only mode) |
| `.docx` to plain text | 28 ms | python-docx 33 ms |
| Render to PDF / PNG / SVG | yes | not in these packages |
| Formula results agree with an independent engine | 840 of 896 corpus formulas; the other 56, and 10 `LET` formulas neither engine supports, checked against Microsoft's documentation or against Excel itself | |

| Checked in the real programs on the same machine | Microsoft Office 2021 ([bench/office.md](bench/office.md)) | LibreOffice 26.8 ([bench/libreoffice.md](bench/libreoffice.md)) |
|---|---|---|
| Every example and benchmark output (20 files) | all open in Word, Excel and PowerPoint without a repair prompt | all load and print (LibreOffice does not say when it repairs a file) |
| Cell values after the program recalculates 7 workbooks | all 228,264 comparable cells equal; 6 more use `SORTBY`, which Excel 2021 does not have | 228,269 of 228,270 equal; 1 uses a spill reference (`H2#`), which LibreOffice does not read |
| Formula corpus (934 formulas), calculated by the program | 855 equal, none different; 71 use functions Excel 2021 does not have, 4 are refused by Excel and tinyoffice alike, 2 agree to 7 digits, 2 are blocked spills | 850 equal, 2 blocked spills alike; in all 72 where LibreOffice gives another value or error code, Excel gives tinyoffice's |
| The 71 formulas Excel 2021 cannot calculate (dynamic arrays, `LET`, `XLOOKUP`, ...) | | 67 equal; 4 use what LibreOffice does not have either (`VALUETOTEXT`, a nested `LET`) |
| Formula text as stored in the file | 858 of 858 the same as Excel writes it | |
| Where lines and page breaks fall | a 60-section report breaks at the same line as in Word on all 18 pages; every baseline within 0.9 pt | |

| Export to PDF, same files, same machine | tinyoffice | Microsoft Office 2021 | LibreOffice 26.8 (headless) |
|---|--:|--:|--:|
| 60-section report (18 pages) | **56 ms** | Word: 4.0 s | 2.0 s |
| Workbook with 8,006 formulas | **165 ms** | Excel: 2.2 s | 1.5 s |
| 20-slide deck | **21 ms** | PowerPoint: 1.4 s | 1.2 s |
| Size on disk | 1,587,200 bytes, 1 file | not measured | 733,873,922 bytes, 13,805 files |

tinyoffice and LibreOffice are timed as whole processes, one start per file. Office is timed inside its automation script: starting the application, opening the file and exporting, without the time to start the script. Office's times moved between runs of the script (Word 3.3 to 4.8 s, Excel 1.7 to 2.2 s, PowerPoint 1.0 to 1.4 s); the table has the run that is in `bench/office.md`. tinyoffice's times are from that run too; in the LibreOffice run they were 54, 163 and 20 ms.

## Features

- **Word (.docx).** Read to Markdown (tables, lists, task lists, footnotes, images, comments and tracked changes as CriticMarkup) or an outline with paragraph numbers. Word's Title style becomes `title:` in the Markdown front matter, as pandoc does, so `#` is always Heading 1; converting that Markdown back gives the Title paragraph again. Create from Markdown or a JSON spec with headers, footers and page numbers (`"left | centre | right"` footers use tab stops). Left, centre, right and decimal tab stops, with dot leaders, are laid out when rendering. Edit a copy while keeping its formatting: replace text, fill `{{placeholders}}`, repeat table rows for arrays, insert and delete paragraphs (an inserted paragraph is body text unless you give a style, even next to a heading or a list item), add, delete and set table rows and cells.
- **Excel (.xlsx, .csv).** Read values, formulas, number formats, defined names and styles. Create from a JSON spec. Set cells and recalculate: 295 functions, including XLOOKUP, FILTER, SORT, UNIQUE, SEQUENCE, LET, SUMIFS, INDEX/MATCH, OFFSET, INDIRECT, NPV, IRR, XIRR, PMT and the date and text functions. Array results spill into neighbouring cells as in Excel 365, with `#SPILL!` when a cell is in the way, `A1#` for a whole spill range, and recalculation that grows or shrinks spills when inputs change; they are saved as dynamic-array formulas (openpyxl reads them as array formulas with the spill range). Circular references are reported and their cells show 0, as in Excel with iteration off; unknown functions are reported, not hidden. Charts, conditional formats and data validation in an edited workbook are kept.
- **PowerPoint (.pptx).** Read slides, bullets, tables, charts and speaker notes, with layout, master and theme inheritance; tables are drawn with their table style (header row, banded rows, first column). Create decks from a Markdown outline or a JSON spec, with native, editable charts. Edit an existing deck: add a slide on one of its layouts, delete, duplicate (with notes and charts) and reorder slides, keeping the rest of the file as it was (PowerPoint sections follow); replace text and fill placeholders.
- **Rendering.** Documents, sheets and slides to PDF (text stays selectable and searchable), PNG and SVG. The standard PDF fonts (Helvetica, Times, Courier) are built in; other scripts (Greek, Cyrillic, CJK, symbols) use system TrueType fonts, embedded as subsets.
- **Charts.** Bar, horizontal bar, line, pie and scatter, from CSV or a sheet, to SVG, PNG or PDF.
- **Diff.** Paragraph-level diff for Word and PowerPoint, cell-level (values and formulas) for spreadsheets, as text or JSON.
- **Safe by default.** Inputs are never overwritten unless you pass `--in-place`, and then the file is replaced atomically. Output is deterministic: the same input gives the same bytes, on native and WebAssembly alike.

## Quickstart

```sh
npx tinyoffice convert report.md report.docx
npx tinyoffice convert report.docx report.pdf
```

The package is not on npm or crates.io yet. Until it is, `npx tinyoffice` works after building
it from a clone (`node npm/build.js && cd npm && npm pack`, then
`npm install -g ./tinyoffice-0.1.0.tgz`).

Or build the native binary (Rust 1.80 or newer):

```sh
git clone https://github.com/OuterSpacee/tinyoffice
cd tinyoffice
cargo build --release          # target/release/tinyoffice
```

A first session:

```sh
tinyoffice inspect report.docx                     # what is in it
tinyoffice convert report.docx - --to md           # all of it, as Markdown
tinyoffice eval '=PMT(5%/12,360,-250000)'          # 1342.05405753035
tinyoffice set model.xlsx 'Inputs!B4=0.15' -o upside.xlsx
tinyoffice diff model.xlsx upside.xlsx             # every changed cell, with formulas
```

## For AI agents

- [SKILL.md](SKILL.md): a task-by-task guide with examples.
- [llms.txt](llms.txt): a short index of the docs.
- [AGENTS.md](AGENTS.md): repository layout and checks, for agents that change this code.
- `tinyoffice spec` prints the whole command reference in 600 tokens.

MCP server (stdio):

```json
{
  "mcpServers": {
    "tinyoffice": { "command": "npx", "args": ["-y", "tinyoffice", "mcp"] }
  }
}
```

With the native binary, use `"command": "tinyoffice", "args": ["mcp"]`. The server has five tools (their descriptions total 1,491 tokens):

| Tool | What it does |
|---|---|
| `office_read` | A document, workbook or deck as Markdown, text, JSON or CSV; or its outline; or a cell range |
| `office_convert` | Create from inline Markdown or a JSON spec, or convert between formats; render to PDF, PNG, SVG; draw a chart |
| `office_edit` | Edit a copy: replace text, fill placeholders, structural Word edits, add/delete/duplicate/move slides, spreadsheet cells (then recalculate) |
| `office_calc` | Evaluate a formula, alone or against a workbook; recalculate a workbook and report errors |
| `office_diff` | Compare two documents of the same kind |

## Command line

```text
tinyoffice <command> - read, create, edit and render docx, xlsx and pptx
 convert IN OUT    by extension; in: docx xlsx pptx csv tsv md json(spec); out: those + pdf png svg txt
   OUT '-' prints (--to md); IN '-' reads stdin (--from md); --sheet S --page A4|Letter
   --landscape --pages 1-3 --dpi 96 --recalc --accept (tracked changes)
 inspect FILE      outline: sheets, headings + paragraph #, tables, slides
 get FILE [RANGE]  values of Sheet!A1:C9 or a name (--formulas)
 set FILE A1=5 B2==A1*2 'S!C1=text' -o OUT   set cells, recalc, save (arrays spill, A1#)
 recalc FILE [-o OUT]   report errors, cycles
 eval '=FORMULA' [--file F --sheet S]
 edit FILE -o OUT  docx/pptx: --replace OLD=NEW --fill data.json ({{key}}; arrays repeat rows)
   docx: --ops '[{"insert":"**md**","after":"text"|"index":3,"style":"Heading2"},{"delete":true,"contains":"x"},
   {"replace":"a","with":"b"},{"table":0,"add_row":[..]|"delete_row":2|"set_cell":[1,2],"text":"x"}]'
   pptx: {"add_slide":{"title","body":[..]},"at":2} {"delete_slide"|"duplicate_slide"|"move_slide":3,"to":1}
 diff A B          text diff (docx pptx), cell diff (xlsx csv)
 chart DATA OUT    svg/png; --type bar|line|pie|scatter --title T --x COL --y COLS
 mcp               MCP server on stdio
--fill/--ops: file or inline JSON. --json: JSON output.
JSON specs
 doc:   {"title","page":{"size":"A4"},"footer":"left|centre|Page {PAGE}",
   "blocks":["markdown",{"table":[[..]]},{"image":"a.png"}]}
 sheet: {"sheets":[{"name","rows":[["Item",2,"=B2*C2"]],
   "styles":{"A1:D1":{"bold":true,"fill":"#DDEBF7","num_fmt":"0.0%"}}}],"names":{"Rate":"S!$B$1"}}
 deck:  {"slides":[{"title","bullets":[..],"notes","image","table","chart"}]}, or Markdown with '---' between slides
Markdown: GFM, footnotes, <!-- pagebreak -->, front matter title/header/footer; CriticMarkup changes.
Exit 0 ok, 1 error, 2 usage, 3 diff found changes. Inputs are kept unless --in-place.
```

This is the output of `tinyoffice spec`.

## npm

```sh
npm install tinyoffice
```

```js
const fs = require('fs');
const tinyoffice = require('tinyoffice');

// In memory: bytes in, bytes out.
const pdf = tinyoffice.convert(fs.readFileSync('report.docx'), { from: 'docx', to: 'pdf' });
fs.writeFileSync('report.pdf', pdf);

// Any command line, on disk.
const { code, stdout } = tinyoffice.run(['get', 'model.xlsx', 'Summary!A1:D10', '--json']);

// Any command line, on an in-memory file map.
const files = { 'data.csv': 'region,sales\nNorth,120\nSouth,80\n' };
tinyoffice.run(['chart', 'data.csv', 'chart.svg', '--title', 'Sales'], { files });
fs.writeFileSync('chart.svg', files['chart.svg']);
```

The package is the WebAssembly build (1.41 MiB, no native code, no install scripts) plus a small JavaScript wrapper.

## Where it runs

| Platform | How | Status |
|---|---|---|
| Windows x64 | native binary | built and tested on Windows 11 |
| Linux, macOS | native binary | the CI workflow builds and tests on both; not run on a local machine |
| Node.js 18+ | npm package (WebAssembly) | tested with Node 26.2, on disk and in memory |
| Other WebAssembly hosts (browsers, Deno, Bun) | `tinyoffice.wasm` with the 7 imports in [npm/index.js](npm/index.js) | possible, not tested |

Characters outside Latin-1 are drawn with system fonts found in the usual font folders (Arial, Liberation, DejaVu, Noto, Segoe, the Windows CJK fonts and others). To choose fonts yourself, set `TINYOFFICE_FONTS` to a list of `.ttf`/`.ttc` files, separated by `;` on Windows and `:` elsewhere; they are tried first. Characters no font covers are drawn as `?` and listed in a warning.

## What it does not do yet

- **Old and other formats.** No `.doc`, `.xls`, `.ppt` (binary Office formats), no OpenDocument (`.odt`, `.ods`, `.odp`), no reading PDF.
- **Office compatibility.** Written files are checked with independent readers (openpyxl, python-docx, python-pptx, pypdf, PyMuPDF) and opened in Microsoft Word, Excel and PowerPoint 2021 ([bench/office.md](bench/office.md)) and in LibreOffice 26.8 ([bench/libreoffice.md](bench/libreoffice.md)). That is one version of each on one Windows machine: Office 365, Office for Mac, Google Docs and Apple's programs were not tried. Excel 2021 has no dynamic arrays, so formulas that spill or use newer functions (`SEQUENCE`, `UNIQUE`, `SORTBY`, `XLOOKUP`, `LET` and others) could not be compared with Excel; 67 of the 71 such formulas in the corpus give the same value in LibreOffice, and the other 4 are checked against Microsoft's documentation only. LibreOffice does not read a reference to a whole spilled range (`H2#`) and shows `#NAME?` for it. A formula whose spill is blocked is saved with the value `#VALUE!` instead of `#SPILL!`, because older Excel treats a stored `#SPILL!` as a damaged file; it shows `#SPILL!` again when recalculated.
- **Rendering.** For the example documents, text lines land within 1 pt of where Word puts them and pages break at the same lines. That was measured for Arial text, lists, tables, a picture and footnotes; other fonts are drawn with the nearest available one, and charts, slides and sheets follow tinyoffice's own drawing, not a pixel match of Office's.
- **Layout.** No hyphenation, no right-to-left or complex-script shaping (Arabic, Hebrew, Indic), no floating text boxes or wrap-around images, no column sections. Bar tab stops are ignored.
- **Spreadsheets.** No `LAMBDA` (nor `MAP`, `REDUCE`, `BYROW` and the other functions that take one), `LINEST`/`TREND`, distribution functions beyond normal, exponential, Poisson and binomial, or pivot tables. No iterative calculation: circular cells show 0. Conditional formats are kept but not rendered.
- **PowerPoint.** A slide added to an existing deck has a title and bullet text; for pictures, tables or charts build the deck from Markdown or JSON. No animations, transitions, SmartArt rendering or embedded video. Table styles defined in the file are drawn; of the built-in styles that are not, the "Medium Style 2" family (PowerPoint's default) is drawn as such and others are drawn like it.

## Docs

| Document | For |
|---|---|
| [SKILL.md](SKILL.md) | Agents using tinyoffice: tasks and examples |
| [llms.txt](llms.txt) | Agents: index of the docs |
| [AGENTS.md](AGENTS.md) | Agents changing the code: layout, rules, checks |
| [examples/](examples/README.md) | Nine runnable examples (`bash examples/run.sh`) |
| [bench/results.md](bench/results.md) | Measured speed and size |
| [bench/office.md](bench/office.md) | The check in Microsoft Word, Excel and PowerPoint |
| [bench/libreoffice.md](bench/libreoffice.md) | The check in LibreOffice, with speed and size |
| [npm/README.md](npm/README.md) | The npm package |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Building, testing, independent checks |

## Benchmarks

Measured by [bench/bench.py](bench/bench.py) on one Windows 11 x64 machine (Intel, family 6 model 165), median of 5 runs, including process start-up. Inputs are generated by the script.

| Task | Native | Node + WebAssembly |
|---|--:|--:|
| Start-up (`tinyoffice spec`) | 5.9 ms | 53 ms |
| Markdown → DOCX (60-section report) | 18 ms | |
| DOCX → PDF (same report, 18 pages) | 56 ms | 140 ms |
| DOCX → Markdown | 30 ms | |
| DOCX → PNG (page 1, 96 dpi) | 158 ms | |
| XLSX recalculation (2,000 rows, 8,006 formulas) | 78 ms | 176 ms |
| XLSX → PDF (2,000 rows) | 164 ms | |
| CSV → XLSX (50,000 rows) | 634 ms | |
| Markdown → PPTX (20 slides) | 19 ms | |
| PPTX → PDF (20 slides) | 20 ms | |

The PDF written by the WebAssembly build is byte-identical to the native one. The Python timings in the table at the top come from `python bench/bench.py --compare` on the same inputs; they are measured in-process, so Python start-up is not counted against them. tinyoffice's recalculated values for that workbook were checked against pycel.

**Formula engine.** The corpus in [tests/corpus](tests/corpus) has 934 formulas over typed test data. Each was also computed by two independent Python engines, `formulas` and `pycel`: tinyoffice agrees with `formulas` on 802 of the 884 it supports, with pycel on 479 of 534, and with at least one of them on 840 of 896. Where the engines disagree with each other or with tinyoffice, or support neither formula (the 10 `LET` cases), the expected value was checked against Microsoft's documentation of the function or read from Excel (127 reviewed cases, listed with notes in `overrides.tsv`; a note that starts with `excel:` is a value Excel gave). tinyoffice matches all 906 expected values. The whole corpus was then written to a workbook by tinyoffice and recalculated by Excel 2021: 855 of the 934 results are equal and none is different (the rest are listed in the table at the top and, one by one, in [bench/office_corpus.tsv](bench/office_corpus.tsv)). LibreOffice 26.8 recalculated the same workbook: 850 results are equal, among them 67 of the 71 that Excel 2021 cannot calculate, and wherever LibreOffice differs from tinyoffice, Excel gives tinyoffice's value ([bench/libreoffice_corpus.tsv](bench/libreoffice_corpus.tsv)). Doing this changed eight expected values where Excel disagreed with both Python engines or with our reading of the documentation. Spilling, `#SPILL!`, spill references and their recalculation are covered by the tests in `tests/sheet.rs`, and the saved form by `tests/readers.py` with openpyxl.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the build, the test suites and the independent checks.

## Licence

Apache-2.0. See [LICENSE](LICENSE). Copies you pass on, changed or not, keep the [NOTICE](NOTICE) file, which names the author.
