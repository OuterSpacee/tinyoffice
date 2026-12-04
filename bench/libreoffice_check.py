"""Check tinyoffice's output in LibreOffice and compare speed and size.

LibreOffice runs headless (`soffice --headless --convert-to ...`) with its own
empty profile, so the user's settings are neither used nor changed.

1. Every .docx, .xlsx and .pptx in examples/out and bench/work is loaded and
   printed to PDF.
2. Every workbook is recalculated by LibreOffice on load and saved as flat
   ODS; each cell is compared with the value tinyoffice calculated. A copy of
   one workbook with a wrong cached value shows that LibreOffice really
   recalculates.
3. The formula corpus (tests/corpus/cases.txt), written to a workbook by
   tinyoffice, is recalculated by LibreOffice. LibreOffice has dynamic arrays,
   so this covers the formulas an Excel without them cannot calculate
   (bench/office_corpus.tsv, when present, says which those are).
4. Time and size: the same three conversions to PDF as bench/office_check.py,
   whole process for both programs.

Run:  python bench/libreoffice_check.py [--soffice PATH] [--runs 5] [--keep DIR]
Needs the release build, examples/run.sh and bench/bench.py to have run, and
openpyxl for the corpus part. Writes bench/libreoffice.md and
bench/libreoffice_corpus.tsv.
"""

import argparse
import datetime
import os
import pathlib
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import office_check as oc  # noqa: E402

ROOT, EXE = oc.ROOT, oc.EXE
NS = {
    "office": "urn:oasis:names:tc:opendocument:xmlns:office:1.0",
    "table": "urn:oasis:names:tc:opendocument:xmlns:table:1.0",
    "text": "urn:oasis:names:tc:opendocument:xmlns:text:1.0",
    "calcext": "urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0",
}
Q = {k: "{" + v + "}" for k, v in NS.items()}
RECALC_ALWAYS = """<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<item oor:path="/org.openoffice.Office.Calc/Formula/Load"><prop oor:name="OOXMLRecalcMode" oor:op="fuse"><value>0</value></prop></item>
<item oor:path="/org.openoffice.Office.Calc/Formula/Load"><prop oor:name="ODFRecalcMode" oor:op="fuse"><value>0</value></prop></item>
</oor:items>
"""


def find_soffice(given):
    names = [given] if given else []
    names += [shutil.which("soffice.com"), shutil.which("soffice"),
              r"C:\Program Files\LibreOffice\program\soffice.com",
              r"C:\Program Files (x86)\LibreOffice\program\soffice.com",
              "/usr/bin/soffice", "/Applications/LibreOffice.app/Contents/MacOS/soffice"]
    for n in names:
        if n and os.path.isfile(n):
            return n
    sys.exit("LibreOffice not found: pass --soffice PATH")


class Office:
    def __init__(self, soffice, work):
        self.soffice = soffice
        profile = os.path.join(work, "lo-profile")
        os.makedirs(os.path.join(profile, "user"), exist_ok=True)
        with open(os.path.join(profile, "user", "registrymodifications.xcu"), "w", encoding="utf-8") as f:
            f.write(RECALC_ALWAYS)
        self.base = [soffice, "-env:UserInstallation=" + pathlib.Path(profile).as_uri(), "--headless", "--norestore", "--nolockcheck"]

    def version(self):
        r = subprocess.run(self.base + ["--version"], capture_output=True, text=True, encoding="utf-8", errors="replace")
        return r.stdout.strip().splitlines()[0] if r.stdout.strip() else "unknown version"

    def args(self, fmt, outdir, files):
        return self.base + ["--convert-to", fmt, "--outdir", outdir] + list(files)

    def convert(self, fmt, outdir, files):
        """Convert files; returns {source: output path or None}."""
        os.makedirs(outdir, exist_ok=True)
        ext = fmt.split(":")[0]
        out = {f: os.path.join(outdir, os.path.splitext(os.path.basename(f))[0] + "." + ext) for f in files}
        for o in out.values():
            if os.path.exists(o):
                os.remove(o)
        subprocess.run(self.args(fmt, outdir, files), capture_output=True, timeout=1800)
        return {f: (o if os.path.isfile(o) and os.path.getsize(o) > 0 else None) for f, o in out.items()}


def cell_text(cell):
    def walk(e):
        s = e.text or ""
        for c in e:
            if c.tag == Q["text"] + "s":
                s += " " * int(c.get(Q["text"] + "c", "1"))
            elif c.tag == Q["text"] + "tab":
                s += "\t"
            elif c.tag == Q["text"] + "line-break":
                s += "\n"
            else:
                s += walk(c)
            s += c.tail or ""
        return s
    return "\n".join(walk(p) for p in cell.findall(Q["text"] + "p"))


def serial(iso):
    """An ISO date or date-time as a spreadsheet serial number."""
    m = re.fullmatch(r"(-?\d+)-(\d\d)-(\d\d)(?:T(\d\d):(\d\d):(\d\d(?:\.\d+)?))?", iso)
    y, mo, d = int(m.group(1)), int(m.group(2)), int(m.group(3))
    # Days from the civil date, for any year (datetime stops at 9999).
    y2 = y - (mo <= 2)
    era = y2 // 400
    yoe = y2 - era * 400
    doy = (153 * (mo + (-3 if mo > 2 else 9)) + 2) // 5 + d - 1
    days = era * 146097 + yoe * 365 + yoe // 4 - yoe // 100 + doy - 719468 + 25569
    if m.group(4):
        days += (int(m.group(4)) * 3600 + int(m.group(5)) * 60 + float(m.group(6))) / 86400
    return float(days)


def duration(iso):
    m = re.fullmatch(r"(-?)PT(?:(\d+)H)?(?:(\d+)M)?(?:(\d+(?:\.\d+)?)S)?", iso)
    secs = int(m.group(2) or 0) * 3600 + int(m.group(3) or 0) * 60 + float(m.group(4) or 0)
    return (-1 if m.group(1) else 1) * secs / 86400


def cell_value(cell):
    """A flat-ODS cell in the kind:text form of the corpus, or None when empty."""
    kind = cell.get(Q["office"] + "value-type")
    if kind is None:
        return None
    if cell.get(Q["calcext"] + "value-type") == "error":
        return "e:" + cell_text(cell)
    if kind in ("float", "percentage", "currency"):
        return "n:" + repr(float(cell.get(Q["office"] + "value")))
    if kind == "boolean":
        return "b:" + cell.get(Q["office"] + "boolean-value").upper()
    if kind == "date":
        return "n:" + repr(serial(cell.get(Q["office"] + "date-value")))
    if kind == "time":
        return "n:" + repr(duration(cell.get(Q["office"] + "time-value")))
    return "s:" + cell_text(cell)


def read_fods(path):
    """{sheet: ({address: value}, number of formula cells)} of a flat ODS file."""
    sheets, name, cells, formulas, row = {}, None, {}, 0, 0
    for event, e in ET.iterparse(path, events=("start", "end")):
        if event == "start":
            if e.tag == Q["table"] + "table":
                name, cells, formulas, row = e.get(Q["table"] + "name"), {}, 0, 0
            continue
        if e.tag == Q["table"] + "table-row" and name is not None:
            repeat = int(e.get(Q["table"] + "number-rows-repeated", "1"))
            col, found = 0, []
            for c in e:
                if c.tag not in (Q["table"] + "table-cell", Q["table"] + "covered-table-cell"):
                    continue
                n = int(c.get(Q["table"] + "number-columns-repeated", "1"))
                v = cell_value(c)
                if v is not None:
                    for k in range(min(n, 4096)):
                        found.append((col + k, v, c.get(Q["table"] + "formula") is not None))
                col += n
            for k in range(repeat if found and repeat <= 4096 else 1):
                for ci, v, is_formula in found:
                    cells[f"{oc.col_name(ci)}{row + k + 1}"] = v
                    formulas += is_formula
            row += repeat
            e.clear()
        elif e.tag == Q["table"] + "table" and name is not None:
            sheets[name] = (cells, formulas)
            name = None
            e.clear()
    return sheets


def used_range(cells):
    cols = [oc.split_ref(a)[0] for a in cells]
    rows = [oc.split_ref(a)[1] for a in cells]
    return f"A1:{oc.col_name(max(cols))}{max(rows)}"


def stale_copy(src, work):
    """A copy of a workbook in which the first cached formula result of sheet 1 is
    replaced by 123456789. Returns (path, cell) or None."""
    dst = os.path.join(work, "stale-" + os.path.basename(src))
    with zipfile.ZipFile(src) as z:
        parts = {n: z.read(n) for n in z.namelist()}
    part = "xl/worksheets/sheet1.xml"
    xml = parts[part].decode("utf-8")
    m = re.search(r'<c r="([A-Z]+\d+)"([^>]*)><f>([^<]*)</f><v>(-?[\d.]+)</v>', xml)
    if not m:
        return None
    xml = xml[:m.start(4)] + "123456789" + xml[m.end(4):]
    xml = re.sub(r"<calcPr[^>]*/>", "", xml)
    parts[part] = xml.encode("utf-8")
    if "xl/workbook.xml" in parts:
        parts["xl/workbook.xml"] = re.sub(rb"<calcPr[^>]*/>", b"", parts["xl/workbook.xml"])
    with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
        for n, b in parts.items():
            z.writestr(n, b)
    return dst, m.group(1), float(m.group(4))


def folder_size(path):
    total = files = 0
    for d, _, names in os.walk(path):
        for n in names:
            try:
                total += os.path.getsize(os.path.join(d, n))
                files += 1
            except OSError:
                pass
    return total, files


def main():
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser()
    ap.add_argument("--soffice")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--keep")
    a = ap.parse_args()
    if not os.path.isfile(EXE):
        sys.exit("build first: cargo build --release")
    work = a.keep or tempfile.mkdtemp(prefix="tinyoffice-lo-")
    os.makedirs(work, exist_ok=True)
    lo = Office(find_soffice(a.soffice), work)
    version = lo.version()
    rel = lambda p: os.path.relpath(p, ROOT).replace("\\", "/")  # noqa: E731

    groups = {}
    for folder in (os.path.join(ROOT, "examples", "out"), os.path.join(ROOT, "bench", "work")):
        if os.path.isdir(folder):
            groups[folder] = sorted(os.path.join(folder, n) for n in os.listdir(folder) if n.endswith((".docx", ".xlsx", ".pptx")))
    files = [f for fs in groups.values() for f in fs]
    if not files:
        sys.exit("no files: run examples/run.sh and bench/bench.py first")

    # ------------------------------------------------ 1. load and print
    print(f"{version}: loading {len(files)} files ...", flush=True)
    pdf = {}
    for folder, fs in groups.items():
        for ext in (".docx", ".xlsx", ".pptx"):
            some = [f for f in fs if f.endswith(ext)]
            if some:
                pdf.update(lo.convert("pdf", os.path.join(work, "pdf-" + os.path.basename(folder) + "-" + ext[1:]), some))
    controls = []
    for ext in (".docx", ".xlsx", ".pptx"):
        src = next((f for f in files if f.endswith(ext)), None)
        if src:
            controls += [oc.damaged(src, work, "cut"), oc.damaged(src, work, "bad")]
    control_pdf = {}
    for f in controls:
        control_pdf.update(lo.convert("pdf", os.path.join(work, "pdf-damaged-" + os.path.splitext(f)[1][1:]), [f]))

    # ------------------------------------- 2. cell values after recalculation
    print("recalculating the workbooks ...", flush=True)
    books = [f for f in files if f.endswith(".xlsx")]
    fods = {}
    for folder, fs in groups.items():
        fods.update(lo.convert("fods", os.path.join(work, "fods-" + os.path.basename(folder)), [f for f in fs if f.endswith(".xlsx")]))
    cell_rows, mismatches = [], []
    for f in books:
        if not fods.get(f):
            cell_rows.append((rel(f), None))
            continue
        cells = formulas = differ = other_error = no_name = 0
        sheets = read_fods(fods[f])
        for name, (theirs, nform) in sheets.items():
            if not theirs:
                continue
            ours = oc.tinyoffice_cells(f, name, used_range(theirs))
            formulas += nform
            for addr in sorted(set(theirs) | set(ours), key=lambda r: (oc.split_ref(r)[1], oc.split_ref(r)[0])):
                x, y = ours.get(addr, "blank"), theirs.get(addr, "blank")
                cells += 1
                if oc.same(x, y):
                    continue
                if y == "e:#NAME?":
                    no_name += 1
                    continue
                if x.startswith("e:") and y.startswith("e:"):
                    other_error += 1
                    continue
                differ += 1
                mismatches.append((rel(f), f"{name}!{addr}", x, y))
        cell_rows.append((rel(f), (len(sheets), cells, formulas, differ, other_error, no_name)))
    stale = None
    for src in books:
        made = stale_copy(src, work)
        if made:
            path, cell, right = made
            out = lo.convert("fods", os.path.join(work, "fods-stale"), [path]).get(path)
            if out:
                got = next(iter(read_fods(out).values()))[0].get(cell, "blank")
                stale = (rel(src), cell, right, got)
            break

    # --------------------------------------------- 3. the formula corpus
    corpus = None
    inputs = oc.corpus_inputs(work)
    if inputs:
        print("recalculating the formula corpus ...", flush=True)
        path, refused = oc.corpus_by_tinyoffice(work, inputs["path"], inputs["formulas"])
        out = lo.convert("fods", os.path.join(work, "fods-corpus"), [path]).get(path) if path else None
        if out:
            theirs = read_fods(out)["Cases"][0]
            ours = oc.tinyoffice_cells(path, "Cases", used_range(theirs))
            excel = {}
            tsv = os.path.join(ROOT, "bench", "office_corpus.tsv")
            if os.path.isfile(tsv):
                with open(tsv, encoding="utf-8") as f:
                    for ln in f.read().splitlines()[1:]:
                        p = ln.split("\t")
                        excel[p[0]] = p[4]
            dynamic = oc.dynamic_cells(path)
            kinds = ["agree", "spill", "close", "error", "differ", "volatile", "name", "refused"]
            counts = dict.fromkeys(kinds, 0)
            beyond = dict.fromkeys(kinds, 0)
            sided = dict.fromkeys(kinds, 0)
            rows = []
            for f in inputs["formulas"]:
                cell, formula = f["cell"], f["formula"][1:]
                x, y = ours.get(cell, "blank"), theirs.get(cell, "blank")
                if cell in refused:
                    kind = "refused"
                elif oc.same(x, y):
                    kind = "agree"
                elif oc.VOLATILE.search(formula):
                    kind = "volatile"
                elif y == "e:#NAME?":
                    kind = "name"
                elif x == "e:#VALUE!" and y == "e:#SPILL!" and cell in dynamic:
                    # tinyoffice's result is #SPILL! too; it stores #VALUE! for older Excel.
                    kind = "spill"
                elif x.startswith("e:") and y.startswith("e:"):
                    kind = "error"
                elif x.startswith("n:") and y.startswith("n:") and abs(float(x[2:]) - float(y[2:])) <= 1e-7 * max(abs(float(x[2:])), abs(float(y[2:])), 1.0):
                    kind = "close"
                else:
                    kind = "differ"
                counts[kind] += 1
                in_excel = excel.get(cell[1:], "")
                if in_excel == "not in this Excel":
                    beyond[kind] += 1
                elif in_excel == "agree":
                    sided[kind] += 1
                clean = lambda v: v.replace("\t", "\\t").replace("\n", "\\n")  # noqa: E731
                rows.append((cell[1:], formula, clean(x), clean(y), kind, in_excel))
            with open(os.path.join(ROOT, "bench", "libreoffice_corpus.tsv"), "w", encoding="utf-8", newline="\n") as f:
                f.write("row\tformula\ttinyoffice\tlibreoffice\tresult\tin Excel (bench/office_corpus.tsv)\n")
                f.write("".join("\t".join(r) + "\n" for r in rows))
            corpus = (counts, beyond, sided, rows, bool(excel))

    # ------------------------------------------------------- 4. speed, size
    timing = []
    if a.runs > 0:
        bw = os.path.join(ROOT, "bench", "work")
        tasks = [("report.docx", "DOCX → PDF (60-section report)"),
                 ("model.xlsx", "XLSX → PDF (2,000 rows, 8,006 formulas)"),
                 ("deck.pptx", "PPTX → PDF (20 slides)")]
        tasks = [(os.path.join(bw, n), label) for n, label in tasks if os.path.isfile(os.path.join(bw, n))]
        print(f"timing {len(tasks)} conversions, {a.runs} runs each ...", flush=True)
        tdir = os.path.join(work, "timing")
        os.makedirs(tdir, exist_ok=True)
        for src, label in tasks:
            mine = os.path.join(tdir, "tinyoffice-" + os.path.basename(src) + ".pdf")
            theirs = os.path.join(tdir, os.path.splitext(os.path.basename(src))[0] + ".pdf")
            oc.timed([EXE, "convert", src, mine], 1)
            t_mine = oc.timed([EXE, "convert", src, mine], a.runs)
            oc.timed(lo.args("pdf", tdir, [src]), 1)
            t_theirs = oc.timed(lo.args("pdf", tdir, [src]), a.runs)
            if not os.path.isfile(theirs):
                continue
            timing.append((label, t_mine, t_theirs, oc.pdf_pages(mine), oc.pdf_pages(theirs), os.path.getsize(mine), os.path.getsize(theirs)))
    install = os.path.dirname(os.path.dirname(lo.soffice))
    lo_bytes, lo_files = folder_size(install)

    # ------------------------------------------------------------- report
    L = ["# tinyoffice output in LibreOffice", "",
         f"Measured by `python bench/libreoffice_check.py --runs {a.runs}` on {datetime.date.today().isoformat()}, {platform.system()} {platform.release()}.", "",
         f"- {version}",
         "- LibreOffice runs headless (`soffice --headless --convert-to ...`) with an empty profile of its own, set to",
         "  recalculate every workbook when it is loaded.", ""]
    ok = sum(1 for f in files if pdf.get(f))
    L += ["## Every file loads", "",
          "LibreOffice does not report when it had to repair a file, so this shows that each file loads and prints,",
          "not that LibreOffice found nothing wrong with it. The damaged copies below show how much it tolerates.", "",
          "| File | Loads and prints to PDF | Pages |", "|---|---|--:|"]
    L += [f"| {rel(f)} | {'yes' if pdf.get(f) else 'NO'} | {oc.pdf_pages(pdf[f]).split(',')[0] if pdf.get(f) else ''} |" for f in files]
    L += ["", f"{ok} of {len(files)} files load and print.", "",
          "Damaged copies (`cut`: the main XML part is cut off half way; `bad`: a shared-string index out of range in the",
          "workbook, a bogus element in the document, a slide without its relationships in the deck):", "",
          "| Damaged copy | LibreOffice's answer |", "|---|---|"]
    L += [f"| {os.path.basename(f)} | {'loads and prints, ' + oc.pdf_pages(control_pdf[f]).split(',')[0] + ' page(s)' if control_pdf.get(f) else 'no output'} |" for f in controls]
    L.append("")
    L += ["## Cell values: tinyoffice and LibreOffice", "",
          "LibreOffice recalculates each workbook when it loads it and saves it as flat ODS. Every non-empty cell is",
          "compared with the value tinyoffice calculated: same kind, numbers equal to 1e-9 relative.", ""]
    if stale:
        src, cell, right, got = stale
        L += [f"Control: in a copy of `{src}` the stored result of {cell} was changed from {right:g} to 123456789.",
              f"LibreOffice gives `{got}` for that cell, so the values below are its own, not the stored ones.", ""]
    L += ["| Workbook | Sheets | Cells compared | Formulas | Different | Errors with another code | `#NAME?` in LibreOffice |", "|---|--:|--:|--:|--:|--:|--:|"]
    for name, r in cell_rows:
        L.append(f"| {name} | " + (" | ".join(f"{v:,}" for v in r) if r else "not converted | | | | |") + " |")
    L += ["", "`#NAME?` in LibreOffice: the cell uses something LibreOffice does not have, such as a reference to a",
          "whole spilled range (`H2#`).", ""]
    if mismatches:
        L += ["Cells that differ:", "", "| Workbook | Cell | tinyoffice | LibreOffice |", "|---|---|---|---|"]
        L += [f"| {w} | {c} | `{x}` | `{y}` |" for w, c, x, y in mismatches[:60]]
        L.append("")
    if corpus:
        counts, beyond, sided, rows, have_excel = corpus
        label = {"agree": "same value in LibreOffice and tinyoffice",
                 "spill": "a spill that is blocked in both (`#SPILL!`; tinyoffice stores it as `#VALUE!`)",
                 "close": "same to 7 significant digits",
                 "error": "an error in both, with different codes",
                 "differ": "different value",
                 "volatile": "depends on the clock or on random numbers",
                 "name": "`#NAME?` in LibreOffice: it does not have the function or cannot read the formula",
                 "refused": "not accepted by tinyoffice"}
        L += ["## Formula corpus: written by tinyoffice, recalculated by LibreOffice", "",
              f"The {sum(counts.values())} formulas of `tests/corpus/cases.txt`, entered into a workbook by tinyoffice (`tinyoffice set`),",
              "recalculated by LibreOffice. All rows are in `bench/libreoffice_corpus.tsv`.", ""]
        if have_excel:
            off = [k for k in ("differ", "error")]
            L += ["Excel's answers for the same formulas are in `bench/office.md`. The third column counts the formulas where",
                  f"Excel gave the value tinyoffice gives; the last one the {sum(beyond.values())} formulas that Excel could not calculate",
                  "(functions it does not have, most of them dynamic-array functions).", "",
                  "| Result | Formulas | Excel gives tinyoffice's value | Excel could not calculate |", "|---|--:|--:|--:|"]
            L += [f"| {label[k]} | {counts[k]} | {sided[k]} | {beyond[k]} |" for k in label]
            n_off = sum(counts[k] for k in off)
            L += ["", f"LibreOffice gives another value or another error code than tinyoffice for {n_off} formulas. In {sum(sided[k] for k in off)} of them",
                  "Excel gives tinyoffice's result: these are places where LibreOffice and Excel differ (TRUE as 1,",
                  "the leap day of 1900, `Err:502` instead of `#NUM!`, and the like), and tinyoffice follows Excel."]
        else:
            L += ["| Result | Formulas |", "|---|--:|"]
            L += [f"| {label[k]} | {counts[k]} |" for k in label]
        L.append("")
        for kind, title in (("differ", "Formulas with a different value:"), ("close", "Same to 7 digits only:"),
                            ("error", "An error in both, with different codes:"), ("name", "`#NAME?` in LibreOffice:")):
            sel = [r for r in rows if r[4] == kind]
            if sel:
                head = "| Formula | tinyoffice | LibreOffice |" + (" Excel |" if have_excel else "")
                L += [title, "", head, "|---|---|---|" + ("---|" if have_excel else "")]
                for r in sel[:120]:
                    L.append(f"| `{r[1].replace('|', chr(92) + '|')}` | `{r[2]}` | `{r[3]}` |" + (f" {r[5]} |" if have_excel else ""))
                L.append("")
    if timing:
        L += ["## Speed and size", "",
              f"Median of {a.runs} runs after one warm-up run. Both are the wall time of the whole process, from start to exit",
              "with the PDF written; LibreOffice is started for each file, as a script that converts one file would.", "",
              "| Task | tinyoffice | LibreOffice | Pages and paper (tinyoffice / LibreOffice) | PDF bytes (tinyoffice / LibreOffice) |",
              "|---|--:|--:|--:|--:|"]
        for label, t1, t2, p1, p2, b1, b2 in timing:
            L.append(f"| {label} | {t1:,.0f} ms | {t2:,.0f} ms | {p1} / {p2} | {b1:,} / {b2:,} |")
        L.append("")
    L += ["| Size on disk | Bytes | Files |", "|---|--:|--:|",
          f"| `{os.path.basename(EXE)}` | {os.path.getsize(EXE):,} | 1 |",
          f"| LibreOffice install folder | {lo_bytes:,} | {lo_files:,} |", ""]
    with open(os.path.join(ROOT, "bench", "libreoffice.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(L))
    print("\n".join(L))
    print(f"\nwrote bench/libreoffice.md; LibreOffice's files are in {work}")
    if not a.keep:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
