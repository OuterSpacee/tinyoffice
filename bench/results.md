# Benchmark results

Machine: Windows-11-10.0.26320-SP0, Intel64 Family 6 Model 165 Stepping 5, GenuineIntel, Python 3.12.10.

Native binary: 1,587,200 bytes (1.51 MiB).
WebAssembly module: 1,488,370 bytes (1.42 MiB), 561,099 bytes gzipped.

Median wall time of 5 runs, including process start-up.

| Task | Native |
|---|--:|
| startup (`tinyoffice spec`) | 5.9 ms |
| Markdown → DOCX (60-section report) | 17.8 ms |
| DOCX → PDF (same report, 18 pages) | 55.5 ms |
| DOCX → Markdown | 29.8 ms |
| DOCX → PNG (page 1, 96 dpi) | 158.3 ms |
| XLSX recalc (2,000 rows, 8,006 formulas) | 78.3 ms |
| XLSX → PDF (2,000 rows) | 163.9 ms |
| CSV → XLSX (50,000 rows) | 634.0 ms |
| PPTX → PDF (20 slides) | 20.2 ms |
| Markdown → PPTX (20 slides) | 19.2 ms |

Node.js package (WebAssembly), same inputs:

| Task | Node + WASM |
|---|--:|
| XLSX recalc (2,000 rows, 8,006 formulas) | 176.0 ms |
| DOCX → PDF (60-section report) | 139.6 ms |
| startup (`spec`) | 53.4 ms |

Same inputs with Python libraries (timed in-process; their interpreter start-up is not included):

| Task | Tool | Time |
|---|---|--:|
| XLSX recalc (8,006 formulas) | formulas (Python) | 17,505.1 ms |
| XLSX recalc (8,006 formulas) | pycel (Python) | 9,535.8 ms |
| read 50,000-row XLSX | openpyxl (Python) | 865.8 ms |
| DOCX → text | python-docx (Python) | 33.1 ms |
| XLSX recalc (8,006 formulas) | tinyoffice | 78.5 ms |
| read 50,000-row XLSX | tinyoffice (XLSX → CSV) | 601.6 ms |
| DOCX → text | tinyoffice | 28.0 ms |

PDF from the WebAssembly build is byte-identical to the native one: yes.

What an agent reads (tiktoken cl100k_base): `tinyoffice spec` 600 tokens; MCP tool list 1491 tokens.

Python packages for the same formats (openpyxl, et_xmlfile, docx, pptx, lxml, PIL, xlsxwriter; folders in site-packages): 34,193,618 bytes (32.6 MiB).
