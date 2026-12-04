"""Open the files written by examples/run.sh with independent readers and
check their content.

Usage (repository root, venv with openpyxl, python-docx, python-pptx, pypdf, pymupdf):
    bash examples/run.sh
    python tests/readers.py
"""

import os
import sys

import docx
import pymupdf as fitz
import openpyxl
import pypdf
from pptx import Presentation

OUT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "examples", "out")
checks = 0
failed = 0


def check(what, cond):
    global checks, failed
    checks += 1
    if not cond:
        failed += 1
        print("FAIL", what)


def path(name):
    return os.path.join(OUT, name)


# Word, with python-docx.
d = docx.Document(path("report.docx"))
paras = [p.text for p in d.paragraphs]
check("report title", paras[0] == "Regional Sales Report")
check("report heading style", d.paragraphs[0].style.name in ("Title", "Heading 1"))
check("report has a Heading 2", any(p.style.name == "Heading 2" for p in d.paragraphs))
t = d.tables[0]
check("report table size", (len(t.rows), len(t.columns)) == (7, 5))
check("report table cell", t.cell(6, 4).text == "409")
check("report image", len(d.inline_shapes) == 1)

d = docx.Document(path("offer-priya.docx"))
text = "\n".join(p.text for p in d.paragraphs)
check("template filled", "Priya Raman" in text and "{{" not in text)
check("template rows repeated", len(d.tables[0].rows) == 4 and d.tables[0].cell(3, 0).text == "Learning")

d = docx.Document(path("invoice.docx"))
check("invoice total", any("£7,536.00" in c.text for t in d.tables for r in t.rows for c in r.cells))

# Excel, with openpyxl.
wb = openpyxl.load_workbook(path("model-upside.xlsx"))
check("model sheets", wb.sheetnames == ["Inputs", "Model"])
check("model formula kept", wb["Model"]["C2"].value == "=B2*Inputs!$B$3")
check("model defined name", "Growth" in wb.defined_names)
vals = openpyxl.load_workbook(path("model-upside.xlsx"), data_only=True)
check("model cached value", round(vals["Model"]["C7"].value) == 161736)
check("model number format", vals["Inputs"]["B4"].number_format == "0%")

# A dynamic array formula spills H2:H6 and is stored as one (cm + metadata).
ws = openpyxl.load_workbook(path("model-ranked.xlsx"))["Model"]
f = ws["H2"].value
check("dynamic array formula", type(f).__name__ == "ArrayFormula" and f.ref == "H2:H6" and "SORTBY" in f.text)
check("spill reference", getattr(ws["I2"].value, "text", ws["I2"].value) == "=ROWS(_xlfn.ANCHORARRAY(H2))")
vals = openpyxl.load_workbook(path("model-ranked.xlsx"), data_only=True)["Model"]
check("spilled values", [vals.cell(r, 8).value for r in range(2, 7)] == [2030, 2029, 2028, 2027, 2026] and vals["I2"].value == 5)

wb = openpyxl.load_workbook(path("sales.xlsx"), data_only=True)
check("sales workbook sheets", len(wb.sheetnames) >= 2)

# PowerPoint, with python-pptx.
prs = Presentation(path("deck.pptx"))
check("deck slide count", len(prs.slides) >= 5)
titles = [s.shapes.title.text if s.shapes.title is not None else "" for s in prs.slides]
check("deck titles", titles[0] == "Product Launch Plan" and "Why now" in titles)
check("deck notes", prs.slides[1].has_notes_slide and "October survey" in prs.slides[1].notes_slide.notes_text_frame.text)
check("deck table", any(sh.has_table for s in prs.slides for sh in s.shapes))
check("deck picture", any(sh.shape_type == 13 for s in prs.slides for sh in s.shapes))

# Slides added, duplicated, moved and deleted in an existing deck.
prs2 = Presentation(path("deck-edited.pptx"))
t2 = [s.shapes.title.text if s.shapes.title is not None else "" for s in prs2.slides]
check("edited deck order", t2 == ["Product Launch Plan", "Asks", "Why now", "Timeline", "Risks", "Timeline"])
check("edited deck new slide", "Mitigation" in prs2.slides[4].placeholders[1].text_frame.text)
check("edited deck notes kept", "October survey" in prs2.slides[2].notes_slide.notes_text_frame.text)
check("edited deck replace", "Pricing signed off" in str([c.text for sh in prs2.slides[5].shapes if sh.has_table for r in sh.table.rows for c in r.cells]))

# PDF, with pypdf and pymupdf.
r = pypdf.PdfReader(path("report.pdf"))
txt = r.pages[0].extract_text()
check("pdf text (pypdf)", "Regional Sales Report" in txt and "409" in txt)
check("pdf producer", r.metadata.get("/Producer") == "tinyoffice")
doc = fitz.open(path("deck.pdf"))
check("deck pdf pages", doc.page_count == len(prs.slides))
check("deck pdf text (pymupdf)", "Why now" in doc[1].get_text())
doc = fitz.open(path("invoice.pdf"))
check("invoice pdf text", "INVOICE" in doc[0].get_text() and "£7,536.00" in doc[0].get_text())

print(f"{checks - failed} of {checks} checks passed")
sys.exit(1 if failed else 0)
