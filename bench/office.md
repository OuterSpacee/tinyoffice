# tinyoffice output in Microsoft Office

Measured by `python bench/office_check.py --runs 5` on 2026-12-05, Windows 11.

- Microsoft Word 16.0 build 16.0.20326
- Microsoft Excel 16.0 build 20326
- Microsoft PowerPoint 16.0 build 20326
- Installed product: ProPlus2021Retail

Files are opened through COM automation with alerts off and repair not allowed, so a file that
Office would offer to repair is reported as an error instead of being opened.

## Every file opens

| File | Opens without repair | What Office sees |
|---|---|---|
| examples/out/contract-v1.docx | yes | 1 page(s), 9 paragraphs, 0 table(s), 0 picture(s) |
| examples/out/contract-v2.docx | yes | 1 page(s), 10 paragraphs, 0 table(s), 0 picture(s) |
| examples/out/deck-edited.pptx | yes | 6 slide(s), 0 native chart(s), 2 table(s), 0 picture(s) |
| examples/out/deck.pptx | yes | 5 slide(s), 0 native chart(s), 1 table(s), 1 picture(s) |
| examples/out/invoice.docx | yes | 1 page(s), 58 paragraphs, 2 table(s), 0 picture(s) |
| examples/out/mcp-status.docx | yes | 1 page(s), 3 paragraphs, 0 table(s), 0 picture(s) |
| examples/out/model-lambda.xlsx | yes | 1 sheet(s), 38 cells, 19 formulas |
| examples/out/model-ranked.xlsx | yes | 2 sheet(s), 67 cells, 39 formulas |
| examples/out/model-upside.xlsx | yes | 2 sheet(s), 60 cells, 33 formulas |
| examples/out/model.xlsx | yes | 2 sheet(s), 60 cells, 33 formulas |
| examples/out/offer-priya.docx | yes | 1 page(s), 19 paragraphs, 1 table(s), 0 picture(s) |
| examples/out/offer-template.docx | yes | 1 page(s), 13 paragraphs, 1 table(s), 0 picture(s) |
| examples/out/report.docx | yes | 1 page(s), 57 paragraphs, 1 table(s), 1 picture(s), 1 footnotes |
| examples/out/sales.xlsx | yes | 2 sheet(s), 51 cells, 13 formulas |
| bench/work/big.xlsx | yes | 1 sheet(s), 200,004 cells, 0 formulas |
| bench/work/deck.pptx | yes | 20 slide(s), 0 native chart(s), 19 table(s), 0 picture(s) |
| bench/work/model.xlsx | yes | 1 sheet(s), 14,014 cells, 8,006 formulas |
| bench/work/out.docx | yes | 18 page(s), 1742 paragraphs, 60 table(s), 0 picture(s) |
| bench/work/out.pptx | yes | 20 slide(s), 0 native chart(s), 19 table(s), 0 picture(s) |
| bench/work/out.xlsx | yes | 1 sheet(s), 14,014 cells, 8,006 formulas |
| bench/work/report.docx | yes | 18 page(s), 1742 paragraphs, 60 table(s), 0 picture(s) |

21 of 21 files open without a repair prompt.

Damaged copies, to show that the check can fail (`cut`: the main XML part is cut off half way;
`bad`: an element the format does not allow is added to it or, for the deck, the first slide
loses its relationships):

| Damaged copy | Office's answer |
|---|---|
| damaged-cut.docx | Word experienced an error trying to open the file. Try these suggestions. * Check the file permissions for the document or drive. * Make sure there is sufficient free memory and disk space. * Open the file with the Text Recovery converter. (damaged-cut.docx) |
| damaged-bad.docx | Word experienced an error trying to open the file. Try these suggestions. * Check the file permissions for the document or drive. * Make sure there is sufficient free memory and disk space. * Open the file with the Text Recovery converter. (damaged-bad.docx) |
| damaged-cut.xlsx | Unable to get the Open property of the Workbooks class |
| damaged-bad.xlsx | Unable to get the Open property of the Workbooks class |
| damaged-cut.pptx | The file or directory is corrupted and unreadable. (Exception from HRESULT: 0x80070570) |
| damaged-bad.pptx | The file or directory is corrupted and unreadable. (Exception from HRESULT: 0x80070570) |

Files written by other libraries, opened the same way:

| File | Office's answer |
|---|---|
| tests/fixtures/python-docx.docx | opens |
| tests/fixtures/openpyxl.xlsx | opens |
| tests/fixtures/python-pptx.pptx | opens |

## Cell values: tinyoffice and Excel

Excel recalculates each workbook from scratch (`CalculateFullRebuild`). Every non-empty cell is
compared with the value tinyoffice calculated: same kind, numbers equal to 1e-9 relative.

| Workbook | Sheets | Cells compared | Formulas | Different | `#NAME?` in Excel |
|---|--:|--:|--:|--:|--:|
| examples/out/model-lambda.xlsx | 1 | 38 | 19 | 0 | 19 |
| examples/out/model-ranked.xlsx | 2 | 67 | 39 | 0 | 6 |
| examples/out/model-upside.xlsx | 2 | 60 | 33 | 0 | 0 |
| examples/out/model.xlsx | 2 | 60 | 33 | 0 | 0 |
| examples/out/sales.xlsx | 2 | 51 | 13 | 0 | 0 |
| bench/work/big.xlsx | 1 | 200,004 | 0 | 0 | 0 |
| bench/work/model.xlsx | 1 | 14,014 | 8,006 | 0 | 0 |
| bench/work/out.xlsx | 1 | 14,014 | 8,006 | 0 | 0 |

`#NAME?` in Excel: the cell uses a function this Excel does not have (see the corpus section),
or belongs to the spill range of one, so there is no Excel value to compare with.

## Formula corpus: written by tinyoffice, recalculated by Excel

tinyoffice entered the 959 formulas of `tests/corpus/cases.txt` into a workbook with the corpus data
sheets (`tinyoffice set`) and saved it with its own results. Excel opened that file, recalculated
it from scratch, and each result was compared with tinyoffice's.

| Result | Formulas |
|---|--:|
| same value in Excel and tinyoffice | 855 |
| same to 7 significant digits (iterative financial functions) | 2 |
| the result is an array that does not fit (see below) | 2 |
| different value | 0 |
| depends on the clock or on random numbers | 0 |
| uses a function this Excel does not have | 96 |
| not accepted by tinyoffice (4 of them not accepted by Excel either, when typed) | 4 |

All rows are in `bench/office_corpus.tsv`.

Functions in the corpus that this Excel does not know (29): `BYCOL`, `BYROW`, `CHOOSECOLS`, `CHOOSEROWS`, `DROP`, `F`, `HSTACK`, `ISOMITTED`, `LAMBDA`, `LET`, `MAKEARRAY`, `MAP`, `NOTAFUNCTION`, `REDUCE`, `SCAN`, `SEQUENCE`, `SORTBY`, `TAKE`, `TAX`, `TEXTAFTER`, `TEXTBEFORE`, `TEXTSPLIT`, `TOCOL`, `TOROW`, `UNIQUE`, `VALUETOTEXT`, `VSTACK`, `XLOOKUP`, `XMATCH`.

It recognises these names but does not accept a formula that uses them, and shows `#NAME?` for them in a file: `FILTER`, `SORT`.

Same to 7 digits only:

| Formula | tinyoffice | Excel |
|---|---|---|
| `RATE(10,-100,1000)` | `n:1.2345334901032218e-17` | `n:-1.9633517072925619E-10` |
| `XIRR({-10000,2750,4250,3250,2750},{39448,39508,39751,39859,39904},0.1)` | `n:0.3733625335188316` | `n:0.3733625352382659` |

The result is an array of several values and the cells below are taken. tinyoffice gives `#SPILL!`, as Excel with dynamic arrays does (it is saved as `#VALUE!`, which older Excel can read). This Excel has no dynamic arrays and shows the first value of the array:

| Formula | tinyoffice | Excel |
|---|---|---|
| `IF(Data!F2:F3="two",1,0)` | `e:#VALUE!` | `n:0` |
| `ROW(Data!A5:B9)` | `e:#VALUE!` | `n:5` |

Not accepted by tinyoffice:

| Formula | tinyoffice's answer | Excel |
|---|---|---|
| `RANK.AVG(3,{1,3,3,5})` | argument 2 of RANK.AVG must be a cell range, not '{1,3,3,5}' (Excel does not accept the formula either) | refused when typed |
| `RANK.AVG(3,{1,3,3,5},1)` | argument 2 of RANK.AVG must be a cell range, not '{1,3,3,5}' (Excel does not accept the formula either) | refused when typed |
| `TEXT(0,"0;-0;\"zero\"")` | expected ',' or ')' in argument list in 'TEXT(0,"0;-0;\"zero\"")' | refused when typed |
| `TEXT(1234567,"#,##0,\"K\"")` | expected ',' or ')' in argument list in 'TEXT(1234567,"#,##0,\"K\"")' | refused when typed |

### How formulas are stored

The same formulas were typed into Excel and saved by Excel. Of the 858 formulas that only use functions this Excel knows, tinyoffice stores 858 with exactly the same text as Excel.

## Layout: where the lines are, against Word

Word exported each document to PDF; tinyoffice converted the same file to PDF. The text lines of
the two PDFs are paired in reading order (PyMuPDF) and their baselines compared. "On another page"
counts lines that tinyoffice puts on a different page than Word does.

| Document | Pages (Word / tinyoffice) | Lines (Word / tinyoffice) | On another page | Largest baseline difference |
|---|--:|--:|--:|--:|
| examples/out/contract-v1.docx | 1 / 1 | 9 / 9 | 0 | 0.4 pt |
| examples/out/contract-v2.docx | 1 / 1 | 11 / 11 | 0 | 0.3 pt |
| examples/out/invoice.docx | 1 / 1 | 23 / 23 | 0 | 0.4 pt |
| examples/out/mcp-status.docx | 1 / 1 | 3 / 3 | 0 | 0.3 pt |
| examples/out/offer-priya.docx | 1 / 1 | 12 / 12 | 0 | 0.3 pt |
| examples/out/offer-template.docx | 1 / 1 | 10 / 10 | 0 | 0.4 pt |
| examples/out/report.docx | 1 / 1 | 23 / 23 | 0 | 0.4 pt |
| bench/work/out.docx | 18 / 18 | 721 / 721 | 0 | 0.9 pt |
| bench/work/report.docx | 18 / 18 | 721 / 721 | 0 | 0.9 pt |

These documents use Arial, which tinyoffice draws as Helvetica (the same character widths).
Other fonts, justified text and documents with floating objects were not compared.

## Speed: export to PDF

Median of 5 runs after one warm-up run. tinyoffice: wall time of the whole process.
Office: time to start the application through COM, open the file and export the PDF, measured
inside the script (starting PowerShell is not counted).

| Task | tinyoffice | Office: start | open | export | Office total | Pages and paper (tinyoffice / Office) |
|---|--:|--:|--:|--:|--:|--:|
| DOCX → PDF (60-section report) | 56 ms | 604 ms | 471 ms | 2,203 ms | 3,278 ms | 18, A4 / 18, A4 |
| XLSX → PDF (2,000 rows, 8,006 formulas) | 164 ms | 511 ms | 164 ms | 1,020 ms | 1,695 ms | 42, A4 / 43, Letter |
| PPTX → PDF (20 slides) | 21 ms | 393 ms | 94 ms | 520 ms | 1,007 ms | 20, 540 x 960 pt / 20, 540 x 960 pt |

The benchmark workbook names no paper size. Excel then prints on the default paper of the machine
and tinyoffice on A4, and the two lay a sheet out in their own way (font size, row height,
header), so the page counts of the workbook are not expected to be equal.
