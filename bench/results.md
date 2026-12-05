# Benchmark results

Machine: Windows-11-10.0.26320-SP0, Intel64 Family 6 Model 165 Stepping 5, GenuineIntel, Python 3.12.10.

Spreadsheet functions implemented: 303 (the names in `ALL` in src/formula/functions.rs).

Native binary: 1,612,288 bytes (1.54 MiB).
WebAssembly module: 1,504,167 bytes (1.43 MiB), 567,844 bytes gzipped.

Median wall time of 5 runs, including process start-up.

| Task | Native |
|---|--:|
| startup (`tinyoffice spec`) | 8.5 ms |
| Markdown → DOCX (60-section report) | 21.9 ms |
| DOCX → PDF (same report, 18 pages) | 62.0 ms |
| DOCX → Markdown | 34.9 ms |
| DOCX → PNG (page 1, 96 dpi) | 156.3 ms |
| XLSX recalc (2,000 rows, 8,006 formulas) | 82.8 ms |
| XLSX → PDF (2,000 rows) | 164.8 ms |
| CSV → XLSX (50,000 rows) | 640.7 ms |
| PPTX → PDF (20 slides) | 21.3 ms |
| Markdown → PPTX (20 slides) | 19.1 ms |

Node.js package (WebAssembly), same inputs:

| Task | Node + WASM |
|---|--:|
| XLSX recalc (2,000 rows, 8,006 formulas) | 188.9 ms |
| DOCX → PDF (60-section report) | 150.9 ms |
| startup (`spec`) | 56.0 ms |

Same inputs with Python libraries (timed in-process; their interpreter start-up is not included):

| Task | Tool | Time |
|---|---|--:|
| XLSX recalc (8,006 formulas) | formulas (Python) | 17,151.9 ms |
| XLSX recalc (8,006 formulas) | pycel (Python) | 10,033.5 ms |
| read 50,000-row XLSX | openpyxl (Python) | 998.5 ms |
| DOCX → text | python-docx (Python) | 30.8 ms |
| XLSX recalc (8,006 formulas) | tinyoffice | 89.1 ms |
| read 50,000-row XLSX | tinyoffice (XLSX → CSV) | 621.8 ms |
| DOCX → text | tinyoffice | 30.4 ms |

PDF from the WebAssembly build is byte-identical to the native one: yes.

What an agent reads (tiktoken cl100k_base): `tinyoffice spec` 600 tokens; MCP tool list 1491 tokens.

Python packages for the same formats (openpyxl, et_xmlfile, docx, pptx, lxml, PIL, xlsxwriter; folders in site-packages): 34,193,618 bytes (32.6 MiB).
