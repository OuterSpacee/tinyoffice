---
name: tinyoffice
description: Read, create, edit and render Word (.docx), Excel (.xlsx, .csv) and PowerPoint (.pptx) files from the command line, recalculate spreadsheet formulas, and export PDF, PNG or SVG. Use when a task involves an office document and no office suite is available.
---

# tinyoffice

One binary (`tinyoffice`, or `npx tinyoffice`) that reads, writes and renders office documents. It does no network access and never overwrites its input unless you pass `--in-place`.

Run `tinyoffice spec` once: it prints the whole command reference in under 600 tokens.

## Read a document

```sh
tinyoffice inspect report.docx          # outline: headings with paragraph numbers, tables, images
tinyoffice convert report.docx - --to md   # full content as Markdown (tracked changes as CriticMarkup)
tinyoffice inspect model.xlsx           # sheets, used ranges, formula counts
tinyoffice get model.xlsx 'Summary!A1:D20'  # cell values as a Markdown table (--json, --formulas)
tinyoffice convert deck.pptx - --to md  # slides, bullets, tables and speaker notes
```

Start with `inspect`; it is short and tells you where things are.

## Create a document

Write Markdown or a JSON spec, then convert. The output extension picks the format.

```sh
tinyoffice convert notes.md notes.docx        # headings, lists, task lists, tables, footnotes, images
tinyoffice convert outline.md deck.pptx       # '---' between slides, "Notes:" for speaker notes
tinyoffice convert model.json model.xlsx      # sheets, formulas, styles, defined names
tinyoffice convert notes.docx notes.pdf       # render any of them to PDF, PNG or SVG
```

Markdown front matter can set `title:` (shown as the Word Title when no heading repeats it), `header:` and `footer:`; `footer: "ACME | Confidential | Page {PAGE} of {NUMPAGES}"` puts the parts left, centre and right. Reading a Word file back, its Title paragraph becomes `title:` in the front matter, so `#` is always Heading 1.

Spreadsheet spec (formulas are computed when the file is written):

```json
{"sheets":[{"name":"Model","rows":[["Item","Qty","Price","Total"],["Pens",3,1.5,"=B2*C2"]],
  "styles":{"A1:D1":{"bold":true},"C2:D2":{"num_fmt":"$#,##0.00"}}}],
 "names":{"Total":"Model!$D$2"}}
```

## Edit a document

Edits always go to a new file (`-o`). Formatting of untouched text is kept.

```sh
tinyoffice edit offer.docx -o offer-ada.docx --fill '{"name":"Ada","items":[{"what":"Pen","price":"2.00"}]}'
tinyoffice edit report.docx -o report2.docx --replace 'Q3=Q4'
tinyoffice edit report.docx -o report2.docx --ops '[{"insert":"New paragraph","after":"Summary"},{"table":0,"add_row":["Jul","190"]}]'
tinyoffice set model.xlsx 'Inputs!B4=0.15' 'Model!G2==F2*2' -o model2.xlsx   # recalculates
tinyoffice edit deck.pptx -o deck2.pptx --ops '[{"duplicate_slide":2},{"move_slide":5,"to":1},{"delete_slide":4},{"add_slide":{"title":"Risks","body":["Hiring","  Backend first"]},"at":3}]'
```

`--fill` replaces `{{key}}` placeholders; an array value repeats the table row that holds `{{items.what}}`-style placeholders.

Inserted Word paragraphs are plain body text, even next to a heading or a list item; give `"style"` (`"Heading2"`, `"ListParagraph"`) to make them a heading or another item of the list.

Slide edits run in order and count slides from 1 as they stand at that point. A new slide uses the deck's own layout (title and bullet placeholders; `"layout":"Title Only"` picks one by name); indent a body line by two spaces per level. A duplicated slide keeps its notes and charts.

## Formulas

```sh
tinyoffice eval '=PMT(5%/12,360,-250000)'
tinyoffice eval '=SUM(Sales!B2:B99)' --file model.xlsx
tinyoffice recalc model.xlsx                 # dry run: reports #errors, circular references, unknown functions
tinyoffice recalc model.xlsx -o model.xlsx --in-place
```

303 functions are implemented. Unknown functions give `#NAME?` and are listed by `recalc`.

Formulas that return arrays spill into the cells below and to the right, as in Excel 365: `=SEQUENCE(3)`, `=SORT(FILTER(A2:B99,B2:B99>0),2,-1)`, `=UNIQUE(A2:A99)`. `A1#` is the whole spill range of A1 (`=SUM(A1#)`). If a value is in the way the formula shows `#SPILL!`. Spills are saved as dynamic-array formulas that Excel and openpyxl read as such. `LET(x, value, ..., result)` names intermediate values. `LAMBDA(x, y, body)` makes a function: call it in place (`=LAMBDA(x,x*2)(5)`), name it with LET (`=LET(f,LAMBDA(x,x+1),f(3))`), or define it as a workbook name (spec `"names":{"Tax":"LAMBDA(v,v*0.2)"}`, then `=Tax(B2)`; a name may call itself, up to 1024 nested calls, then `#NUM!`; in the npm package 128, fewer if the body nests deeply). `MAP`, `REDUCE`, `SCAN`, `BYROW`, `BYCOL` and `MAKEARRAY` take a LAMBDA; `ISOMITTED` tests for an argument left empty. A LAMBDA left uncalled in a cell gives `#CALC!`; a wrong number of arguments gives `#VALUE!`. Formulas have Excel's own limits, as measured in Excel 2021: 65 nested functions, 256 nested parentheses, 1,024 `+`/`-` signs in a row; a formula beyond them is refused with the place to fix (move the inner part to another cell), and one read from a file shows `#NAME?`. A cell in a circular reference shows 0 (Excel with iteration off) and `recalc` names the cycle.

## Compare

```sh
tinyoffice diff contract-v1.docx contract-v2.docx   # exit code 3 when they differ
tinyoffice diff model.xlsx model2.xlsx --json       # cell-by-cell, values and formulas
```

## Charts

```sh
tinyoffice chart sales.csv sales.png --type line --title "Units" --x Month --y North,South
```

Put the PNG in Markdown (`![](sales.png)`) to place it in a document, or use a `"chart"` entry in a deck spec for a native PowerPoint chart.

## Things to know

- Exit codes: 0 ok, 1 error, 2 usage, 3 `diff` found differences. Warnings go to stderr.
- Text outside Latin-1 (Greek, Cyrillic, CJK, symbols) is drawn with a system font. If a warning says characters are missing, set `TINYOFFICE_FONTS` to font files that cover them (`;`-separated on Windows, `:` elsewhere).
- Rendering is a faithful approximation, not a pixel match of Microsoft Office. Check a PNG of the page if layout matters.
- Not supported yet: macros, pivot tables, conditional formatting rendering, embedded OLE objects, slide animations, .doc/.xls/.ppt (old binary formats).
