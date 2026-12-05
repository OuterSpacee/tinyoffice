# Benchmark results

Machine: Windows-11-10.0.26320-SP0, Intel64 Family 6 Model 165 Stepping 5, GenuineIntel, Python 3.12.10.

Spreadsheet functions implemented: 303 (the names in `ALL` in src/formula/functions.rs).

Native binary: 1,622,528 bytes (1.55 MiB).
WebAssembly module: 1,513,021 bytes (1.44 MiB), 571,469 bytes gzipped.

Median wall time of 5 runs, including process start-up.

| Task | Native |
|---|--:|
| startup (`tinyoffice spec`) | 5.8 ms |
| Markdown → DOCX (60-section report) | 17.7 ms |
| DOCX → PDF (same report, 18 pages) | 53.4 ms |
| DOCX → Markdown | 28.8 ms |
| DOCX → PNG (page 1, 96 dpi) | 146.7 ms |
| XLSX recalc (2,000 rows, 8,006 formulas) | 83.4 ms |
| XLSX → PDF (2,000 rows) | 162.3 ms |
| CSV → XLSX (50,000 rows) | 620.8 ms |
| PPTX → PDF (20 slides) | 19.8 ms |
| Markdown → PPTX (20 slides) | 17.8 ms |

Node.js package (WebAssembly), same inputs:

| Task | Node + WASM |
|---|--:|
| XLSX recalc (2,000 rows, 8,006 formulas) | 178.6 ms |
| DOCX → PDF (60-section report) | 136.3 ms |
| startup (`spec`) | 52.4 ms |

Same inputs with Python libraries (timed in-process; their interpreter start-up is not included):

| Task | Tool | Time |
|---|---|--:|
| XLSX recalc (8,006 formulas) | formulas (Python) | 15,992.4 ms |
| XLSX recalc (8,006 formulas) | pycel (Python) | 8,457.2 ms |
| read 50,000-row XLSX | openpyxl (Python) | 855.0 ms |
| DOCX → text | python-docx (Python) | 27.8 ms |
| XLSX recalc (8,006 formulas) | tinyoffice | 82.3 ms |
| read 50,000-row XLSX | tinyoffice (XLSX → CSV) | 593.4 ms |
| DOCX → text | tinyoffice | 32.4 ms |

PDF from the WebAssembly build is byte-identical to the native one: yes.

What an agent reads (tiktoken cl100k_base): `tinyoffice spec` 600 tokens; MCP tool list 1491 tokens.

Python packages for the same formats (openpyxl, et_xmlfile, docx, pptx, lxml, PIL, xlsxwriter; folders in site-packages): 34,193,618 bytes (32.6 MiB).
