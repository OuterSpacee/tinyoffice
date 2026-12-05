# Examples

Every example uses only files in this folder. Run them all with the release binary:

```sh
cargo build --release
bash examples/run.sh          # outputs go to examples/out/
```

| # | Folder | What it shows | Commands |
|---|---|---|---|
| 1 | [invoice](invoice/) | A document from a JSON spec: header block, line-item table, totals, footer with page numbers | `convert invoice.json invoice.pdf` (also `.docx`, `.png`) |
| 2 | [financial-model](financial-model/) | A two-sheet model with cross-sheet formulas, a defined name (`Growth`), NPV and number formats; change inputs and recalculate; diff the two versions; a dynamic array (`SORTBY`) that spills, read through `H2#`; a second workbook (`lambda.json`) with functions defined by `LAMBDA` as names, one recursive, and `MAP`, `SCAN`, `REDUCE`, `BYCOL`, `MAKEARRAY` | `convert`, `get`, `set`, `diff --json`, `convert --sheet Model --landscape` |
| 3 | [chart](chart/) | Line and bar charts from a CSV | `chart sales.csv sales.svg --type line` |
| 4 | [report](report/) | Markdown with front matter, a list, a footnote, a table and the chart image, to Word and PDF | `convert report.md report.docx`, `convert report.docx report.pdf`, `inspect` |
| 5 | [template](template/) | An offer letter with `{{placeholders}}` and a table row repeated once per item | `edit offer-template.docx -o offer.docx --fill data.json` |
| 6 | [deck](deck/) | A slide deck from a Markdown outline: title slide, bullets, speaker notes, a table, an image; then slides duplicated, moved, deleted and added in the saved deck | `convert outline.md deck.pptx`, `convert deck.pptx deck.pdf`, `edit deck.pptx --ops edits.json` |
| 7 | [workbook-export](workbook-export/) | A workbook to CSV (one sheet) and Markdown (all sheets) | `convert sales.xlsx orders.csv --sheet Orders` |
| 8 | [docx-diff](docx-diff/) | Two versions of a contract compared paragraph by paragraph | `diff contract-v1.docx contract-v2.docx` |
| 9 | [mcp](mcp/) | A scripted MCP session over stdio: initialize, list tools, create a document, read it back, evaluate a formula | `tinyoffice mcp < session.jsonl` |

`run.sh` uses `../target/release/tinyoffice`; set `TINYOFFICE=/path/to/binary` to use another build. Every command also works as `npx tinyoffice ...`.
