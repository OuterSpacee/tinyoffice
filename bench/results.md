# Benchmark results

Machine: Windows-11-10.0.26320-SP0, Intel64 Family 6 Model 165 Stepping 5, GenuineIntel, Python 3.12.10.

Spreadsheet functions implemented: 303 (the names in `ALL` in src/formula/functions.rs).

Native binary: 1,611,776 bytes (1.54 MiB).
WebAssembly module: 1,504,135 bytes (1.43 MiB), 568,068 bytes gzipped.

Median wall time of 5 runs, including process start-up.

| Task | Native |
|---|--:|
| startup (`tinyoffice spec`) | 6.2 ms |
| Markdown → DOCX (60-section report) | 18.9 ms |
| DOCX → PDF (same report, 18 pages) | 55.4 ms |
| DOCX → Markdown | 32.4 ms |
| DOCX → PNG (page 1, 96 dpi) | 168.8 ms |
| XLSX recalc (2,000 rows, 8,006 formulas) | 83.3 ms |
| XLSX → PDF (2,000 rows) | 164.1 ms |
| CSV → XLSX (50,000 rows) | 621.8 ms |
| PPTX → PDF (20 slides) | 21.3 ms |
| Markdown → PPTX (20 slides) | 18.7 ms |

Node.js package (WebAssembly), same inputs:

| Task | Node + WASM |
|---|--:|
| XLSX recalc (2,000 rows, 8,006 formulas) | 181.7 ms |
| DOCX → PDF (60-section report) | 139.6 ms |
| startup (`spec`) | 52.5 ms |

Same inputs with Python libraries (timed in-process; their interpreter start-up is not included):

| Task | Tool | Time |
|---|---|--:|
| XLSX recalc (8,006 formulas) | formulas (Python) | 16,140.0 ms |
| XLSX recalc (8,006 formulas) | pycel (Python) | 8,542.2 ms |
| read 50,000-row XLSX | openpyxl (Python) | 881.5 ms |
| DOCX → text | python-docx (Python) | 28.6 ms |
| XLSX recalc (8,006 formulas) | tinyoffice | 79.6 ms |
| read 50,000-row XLSX | tinyoffice (XLSX → CSV) | 598.5 ms |
| DOCX → text | tinyoffice | 27.5 ms |

PDF from the WebAssembly build is byte-identical to the native one: yes.

What an agent reads (tiktoken cl100k_base): `tinyoffice spec` 600 tokens; MCP tool list 1491 tokens.

Python packages for the same formats (openpyxl, et_xmlfile, docx, pptx, lxml, PIL, xlsxwriter; folders in site-packages): 34,193,618 bytes (32.6 MiB).
