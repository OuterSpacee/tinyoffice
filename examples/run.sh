#!/usr/bin/env bash
# Runs every example with the release binary. Outputs go to examples/out/.
# Usage: examples/run.sh   (TINYOFFICE=/path/to/binary to override)
set -euo pipefail
cd "$(dirname "$0")"
T="${TINYOFFICE:-../target/release/tinyoffice}"
[ -x "$T" ] || T="$T.exe"
mkdir -p out
step() { printf '\n== %s\n' "$*"; }

step "1. Invoice: JSON spec -> PDF, PNG and DOCX"
"$T" convert invoice/invoice.json out/invoice.pdf
"$T" convert invoice/invoice.json out/invoice.docx
"$T" convert invoice/invoice.json out/invoice.png --dpi 110

step "2. Financial model: JSON -> XLSX, change inputs, recalculate, compare"
"$T" convert financial-model/model.json out/model.xlsx
"$T" get out/model.xlsx 'Model!A1:F7'
"$T" set out/model.xlsx 'Inputs!B4=0.15' 'Inputs!B5=0.5' -o out/model-upside.xlsx
"$T" get out/model-upside.xlsx 'Model!A9:C11'
# A dynamic array: years ranked by profit spill down from H2.
"$T" set out/model-upside.xlsx 'Model!H1=Ranked' 'Model!H2==SORTBY(A2:A6,E2:E6,-1)' 'Model!I2==ROWS(H2#)' -o out/model-ranked.xlsx
"$T" get out/model-ranked.xlsx 'Model!H1:I6'
"$T" diff out/model.xlsx out/model-upside.xlsx --json > out/model-diff.json || [ $? -eq 3 ]
"$T" convert out/model-upside.xlsx out/model-upside.pdf --sheet Model --landscape
# LAMBDA: functions defined as workbook names (one recursive), MAP, SCAN,
# REDUCE, BYCOL and MAKEARRAY.
"$T" convert financial-model/lambda.json out/model-lambda.xlsx
"$T" get out/model-lambda.xlsx 'Plan!A1:F12'

step "3. Chart from CSV data -> SVG and PNG"
"$T" chart chart/sales.csv out/sales.svg --type line --title "Monthly units by region"
"$T" chart chart/sales.csv out/sales.png --type bar --title "Monthly units by region"

step "4. Report: Markdown (with a chart image) -> DOCX and PDF"
cp out/sales.png report/chart.png
"$T" convert report/report.md out/report.docx
"$T" convert out/report.docx out/report.pdf
"$T" convert out/report.docx out/report.png --pages 1 --dpi 110
"$T" inspect out/report.docx

step "5. Template: fill placeholders and repeat a table row"
"$T" convert template/template.md out/offer-template.docx
"$T" inspect out/offer-template.docx
"$T" edit out/offer-template.docx -o out/offer-priya.docx --fill template/data.json
"$T" convert out/offer-priya.docx - --to md

step "6. Deck: Markdown outline -> PPTX -> PDF and PNG"
"$T" chart deck/adoption.csv deck/adoption.png --type line --title "Projected weekly active teams" --width 560 --height 330
"$T" convert deck/outline.md out/deck.pptx
"$T" convert out/deck.pptx out/deck.pdf
"$T" convert out/deck.pptx out/deck.png --pages 2 --dpi 72
"$T" inspect out/deck.pptx
# Structural edits on the existing deck: duplicate, move, delete, add slides.
"$T" edit out/deck.pptx -o out/deck-edited.pptx --ops deck/edits.json
"$T" convert out/deck-edited.pptx - --to md | head -12

step "7. Workbook -> CSV and Markdown"
"$T" convert workbook-export/sales.json out/sales.xlsx
"$T" convert out/sales.xlsx out/orders.csv --sheet Orders
"$T" convert out/sales.xlsx out/sales.md
cat out/sales.md

step "8. Diff two versions of a contract"
"$T" convert docx-diff/v1.md out/contract-v1.docx
"$T" convert docx-diff/v2.md out/contract-v2.docx
"$T" diff out/contract-v1.docx out/contract-v2.docx || [ $? -eq 3 ]

step "9. MCP session over stdio"
"$T" mcp < mcp/session.jsonl | cut -c1-160

printf '\nAll examples ran. Outputs are in examples/out/\n'
