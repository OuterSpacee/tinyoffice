"""Compose docs/hero.png from pages that tinyoffice itself rendered.

Run examples/run.sh first, then:  python docs/make_hero.py
Needs pymupdf (pip install pymupdf). Only lays out existing PNGs; every
document image in the hero is real tinyoffice output.
"""

import os
import subprocess

import pymupdf

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "examples", "out")
EXE = os.path.join(ROOT, "target", "release", "tinyoffice" + (".exe" if os.name == "nt" else ""))


def render(args):
    subprocess.run([EXE] + args, cwd=os.path.join(ROOT, "examples"), check=True, capture_output=True)


render(["convert", "invoice/invoice.json", "out/hero-invoice.png", "--dpi", "120"])
render(["convert", "out/report.docx", "out/hero-report.png", "--pages", "1", "--dpi", "120"])
render(["convert", "out/deck.pptx", "out/hero-deck.png", "--pages", "4", "--dpi", "110"])
render(["convert", "out/model-upside.xlsx", "out/hero-sheet.png", "--sheet", "Model", "--landscape", "--dpi", "120"])

W, H = 1600, 860
doc = pymupdf.open()
page = doc.new_page(width=W, height=H)
page.draw_rect(page.rect, color=None, fill=(0.96, 0.97, 0.98))


def card(path, rect, crop=None):
    """Place an image in rect with a soft shadow; crop = (x0, y0, x1, y1)
    fractions of the image to keep."""
    x0, y0, x1, y1 = rect
    for i, a in enumerate((0.10, 0.06, 0.03)):
        d = 3 + i * 3
        page.draw_rect(pymupdf.Rect(x0 + d, y0 + d, x1 + d, y1 + d), color=None, fill=(0, 0, 0), fill_opacity=a)
    page.draw_rect(pymupdf.Rect(rect), color=(0.82, 0.84, 0.87), fill=(1, 1, 1), width=0.8)
    pix = pymupdf.Pixmap(path)
    if crop:
        src = pymupdf.open()
        p = src.new_page(width=pix.width, height=pix.height)
        p.insert_image(p.rect, filename=path)
        c = pymupdf.Rect(crop[0] * pix.width, crop[1] * pix.height, crop[2] * pix.width, crop[3] * pix.height)
        pix = p.get_pixmap(clip=c)
    page.insert_image(pymupdf.Rect(rect), pixmap=pix, keep_proportion=True)


card(os.path.join(OUT, "hero-invoice.png"), (70, 150, 470, 716))
card(os.path.join(OUT, "hero-report.png"), (440, 110, 840, 676))
card(os.path.join(OUT, "hero-deck.png"), (800, 80, 1530, 490))
card(os.path.join(OUT, "hero-sheet.png"), (900, 540, 1530, 790), crop=(0.04, 0.075, 0.70, 0.285))

out = os.path.join(ROOT, "docs", "hero.png")
page.get_pixmap(dpi=72).save(out)
print("wrote", out)
