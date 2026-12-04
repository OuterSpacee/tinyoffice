"""Write the fixture files in this folder with independent libraries, so the
tests read documents that tinyoffice did not write itself.

Usage (repository root, venv with python-docx, python-pptx, openpyxl):
    python tests/fixtures/make.py
"""

import os

import docx
import openpyxl
from docx.enum.text import WD_ALIGN_PARAGRAPH
from pptx import Presentation
from pptx.chart.data import CategoryChartData
from pptx.enum.chart import XL_CHART_TYPE
from pptx.util import Inches

HERE = os.path.dirname(os.path.abspath(__file__))

# Word: python-docx default template, headings, styles, a table, a list.
d = docx.Document()
d.core_properties.author = "fixture"
d.add_heading("Quarterly update", 0)
d.add_heading("Highlights", level=1)
p = d.add_paragraph("Revenue grew ")
p.add_run("12%").bold = True
p.add_run(" on the ")
p.add_run("previous quarter").italic = True
p.add_run(".")
d.add_paragraph("Hire two engineers", style="List Bullet")
d.add_paragraph("Open the Leeds office", style="List Bullet")
t = d.add_table(rows=3, cols=2)
t.style = "Table Grid"
for r, (a, b) in enumerate([("Region", "Sales"), ("North", "120"), ("South", "95")]):
    t.cell(r, 0).text = a
    t.cell(r, 1).text = b
c = d.add_paragraph("Dear {{name}}, see you on {{date}}.")
c.alignment = WD_ALIGN_PARAGRAPH.CENTER
d.save(os.path.join(HERE, "python-docx.docx"))

# Excel: openpyxl formulas without cached values, a defined name, two sheets.
wb = openpyxl.Workbook()
ws = wb.active
ws.title = "Data"
ws.append(["Item", "Qty", "Price", "Total"])
for i, (name, q, pr) in enumerate([("Pens", 3, 1.5), ("Ink", 2, 4.25), ("Pads", 10, 0.8)], start=2):
    ws.append([name, q, pr, f"=B{i}*C{i}"])
ws["D5"] = "=SUM(D2:D4)"
s2 = wb.create_sheet("Summary")
s2["A1"] = "Grand total"
s2["B1"] = "=Data!D5*(1+Rate)"
s2["A2"] = "Rate"
s2["B2"] = 0.2
wb.defined_names["Rate"] = openpyxl.workbook.defined_name.DefinedName("Rate", attr_text="Summary!$B$2")
wb.save(os.path.join(HERE, "openpyxl.xlsx"))

# PowerPoint: python-pptx default template, title + bullets + table + chart.
prs = Presentation()
s = prs.slides.add_slide(prs.slide_layouts[0])
s.shapes.title.text = "Launch plan"
s.placeholders[1].text = "Northwind"
s = prs.slides.add_slide(prs.slide_layouts[1])
s.shapes.title.text = "Goals"
tf = s.placeholders[1].text_frame
tf.text = "Ship in March"
para = tf.add_paragraph()
para.text = "Two pilot customers"
para.level = 1
s.notes_slide.notes_text_frame.text = "Mention the survey."
s = prs.slides.add_slide(prs.slide_layouts[5])
s.shapes.title.text = "Numbers"
tbl = s.shapes.add_table(3, 2, Inches(1), Inches(2), Inches(6), Inches(1.5)).table
for r, (a, b) in enumerate([("Week", "Teams"), ("1", "12"), ("2", "25")]):
    tbl.cell(r, 0).text = a
    tbl.cell(r, 1).text = b
s = prs.slides.add_slide(prs.slide_layouts[5])
s.shapes.title.text = "Trend"
cd = CategoryChartData()
cd.categories = ["Jan", "Feb", "Mar"]
cd.add_series("Teams", (12, 25, 41))
s.shapes.add_chart(XL_CHART_TYPE.LINE, Inches(1), Inches(1.5), Inches(8), Inches(5), cd)
prs.save(os.path.join(HERE, "python-pptx.pptx"))
print("wrote fixtures")
