"""Open tinyoffice's output in Microsoft Word, Excel and PowerPoint and compare.

Usage (Windows with Microsoft Office installed; from the repository root,
after `cargo build --release`, `examples/run.sh` and `python bench/bench.py`):

    python bench/office_check.py [--runs 5] [--keep DIR]

What it does, through COM automation (bench/office_check.ps1):

1. Opens every .docx, .xlsx and .pptx in examples/out and bench/work with
   alerts off and repair not allowed, so a file Office would want to repair
   counts as a failure. Deliberately damaged copies are opened the same way
   to show that the check can fail.
2. Excel recalculates every workbook from scratch; each cell is compared
   with the value tinyoffice calculated for it.
3. tinyoffice writes the formula corpus (tests/corpus/cases.txt) into a
   workbook; Excel opens it and recalculates, and every value is compared.
   The same formulas are also typed into Excel and saved, to compare how
   Excel and tinyoffice store them.
4. Times Word, Excel and PowerPoint exporting the benchmark inputs to PDF
   (application start + open + export) next to tinyoffice doing the same.

Writes bench/office.md and bench/office_corpus.tsv.
"""

import argparse
import atexit
import datetime
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = os.path.join(ROOT, "target", "release", "tinyoffice.exe")
PS1 = os.path.join(ROOT, "bench", "office_check.ps1")
CORPUS = os.path.join(ROOT, "tests", "corpus")
MAIN_PART = {".docx": "word/document.xml", ".xlsx": "xl/worksheets/sheet1.xml", ".pptx": "ppt/slides/slide1.xml"}
APP = {".docx": "word", ".xlsx": "excel", ".pptx": "powerpoint"}
VOLATILE = re.compile(r"\b(NOW|TODAY|RAND|RANDBETWEEN|RANDARRAY)\(", re.I)


def office(manifest, work):
    """Run the PowerShell script on a manifest and return its JSON result."""
    mpath = os.path.join(work, "manifest.json")
    opath = os.path.join(work, "office.json")
    with open(mpath, "w", encoding="utf-8") as f:
        json.dump(manifest, f)
    if os.path.exists(opath):
        os.remove(opath)
    r = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", PS1,
                        "-Manifest", mpath, "-Out", opath], capture_output=True, text=True)
    if r.returncode != 0 or not os.path.exists(opath):
        sys.exit(f"office_check.ps1 failed:\n{r.stdout}\n{r.stderr}")
    with open(opath, encoding="utf-8") as f:
        return json.load(f)


def as_list(v):
    """PowerShell writes a one-element array as a bare object."""
    return v if isinstance(v, list) else ([] if v is None else [v])


def damaged(src, work, kind):
    """A copy of an office file with its main part damaged.
    'cut': the XML is cut off half way (not well-formed).
    'bad': well-formed, but breaks the format: an element that is not allowed
    there (docx), a cell that points at a shared string that does not exist
    (xlsx), or a slide without its relationships (pptx)."""
    ext = os.path.splitext(src)[1]
    dst = os.path.join(work, f"damaged-{kind}{ext}")
    with zipfile.ZipFile(src) as zin, zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as zout:
        for item in zin.infolist():
            data = zin.read(item.filename)
            if kind == "bad" and item.filename == "ppt/slides/_rels/slide1.xml.rels":
                continue
            if item.filename == MAIN_PART[ext]:
                text = data.decode("utf-8")
                if kind == "cut":
                    data = data[: len(data) // 2]
                elif ext == ".docx":
                    data = text.replace("</w:body>", "<bogus xmlns=\"urn:not-office\"><child/></bogus></w:body>", 1).encode("utf-8")
                elif ext == ".xlsx":
                    data = re.sub(r'(t="s"><v>)\d+(</v>)', r"\g<1>999999\g<2>", text, count=1).encode("utf-8")
            zout.writestr(item, data)
    return dst


def corpus_inputs(work):
    """A copy of the corpus workbook without the formulas, and the formulas
    to enter into it: Excel gets them the way a user would type them."""
    try:
        import openpyxl
    except ImportError:
        return None
    src = os.path.join(CORPUS, "corpus.xlsx")
    wb = openpyxl.load_workbook(src)
    ws = wb["Cases"]
    formulas = []
    for row in range(2, ws.max_row + 1):
        text = ws.cell(row=row, column=1).value
        cell = ws.cell(row=row, column=2)
        if text is None:
            continue
        formulas.append({"cell": f"B{row}", "formula": "=" + str(text)})
        cell.value = None
    data = os.path.join(work, "corpus-data.xlsx")
    wb.save(data)
    return {"path": data, "sheet": "Cases", "formulas": formulas, "save": os.path.join(work, "corpus-excel.xlsx")}


def corpus_by_tinyoffice(work, data, formulas):
    """Let tinyoffice enter the corpus formulas (`tinyoffice set`) and save.
    Returns (path, {cell: tinyoffice's reason for refusing the formula})."""
    why = []

    def step(src, dst, chunk):
        args = [EXE, "set", src] + [f"Cases!{f['cell']}={f['formula']}" for f in chunk] + ["-o", dst]
        r = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace")
        why[:] = [r.stderr.strip().splitlines()[-1] if r.stderr.strip() else ""]
        return r.returncode == 0 and os.path.isfile(dst)

    cur, refused, n = data, {}, 0
    chunks, chunk, size = [], [], 0
    for f in formulas:
        chunk.append(f)
        size += len(f["formula"]) + 16
        if size > 12000:
            chunks.append(chunk)
            chunk, size = [], 0
    if chunk:
        chunks.append(chunk)
    for chunk in chunks:
        n += 1
        dst = os.path.join(work, f"corpus-step{n}.xlsx")
        if step(cur, dst, chunk):
            cur = dst
            continue
        for f in chunk:  # find the formula tinyoffice does not accept
            n += 1
            dst = os.path.join(work, f"corpus-step{n}.xlsx")
            if step(cur, dst, [f]):
                cur = dst
            else:
                refused[f["cell"]] = re.sub(r"^error: Cases![A-Z]+[0-9]+: (formula: )?", "", why[0])
    out = os.path.join(work, "corpus-tinyoffice.xlsx")
    shutil.copyfile(cur, out)
    for name in os.listdir(work):
        if name.startswith("corpus-step"):
            os.remove(os.path.join(work, name))
    return out, refused


def dynamic_cells(path):
    """Cells of the first worksheet stored as dynamic-array formulas (cm attribute)."""
    with zipfile.ZipFile(path) as z:
        xml = z.read("xl/worksheets/sheet1.xml").decode("utf-8")
    return set(re.findall(r'<c r="([A-Z]+[0-9]+)"[^>]* cm="1"', xml))


def function_names(formula):
    """Function names used in a formula (text in quotes is skipped)."""
    return set(re.findall(r"([A-Z][A-Z0-9.]*)\(", re.sub(r'"[^"]*"', '""', formula).upper()))


def stored_formulas(path):
    """{cell: formula text as stored} for the first worksheet of an .xlsx."""
    import html
    with zipfile.ZipFile(path) as z:
        xml = z.read("xl/worksheets/sheet1.xml").decode("utf-8")
    out = {}
    for m in re.finditer(r'<c r="([A-Z]+\d+)"[^>]*>\s*<f[^>]*>([^<]*)</f>', xml):
        out[m.group(1)] = html.unescape(m.group(2))
    return out


def enc(v):
    """tinyoffice's JSON value in the kind:text form used by the corpus."""
    if v is None:
        return "blank"
    if isinstance(v, bool):
        return "b:" + ("TRUE" if v else "FALSE")
    if isinstance(v, (int, float)):
        return "n:" + repr(float(v))
    if isinstance(v, dict) and "error" in v:
        return "e:" + v["error"]
    s = str(v)
    if re.fullmatch(r"#[A-Z0-9/_]+[!?]?", s):
        return "e:" + s
    return "s:" + s


def same(a, b):
    """Same kind and, for numbers, equal to 1e-9 relative (as tests/formula_corpus.rs)."""
    if a == b or {a, b} == {"blank", "s:"}:
        return True
    if a.startswith("n:") and b.startswith("n:"):
        x, y = float(a[2:]), float(b[2:])
        return abs(x - y) <= 1e-9 * max(abs(x), abs(y), 1e-3)
    return False


def col_name(i):
    s = ""
    i += 1
    while i:
        i, r = divmod(i - 1, 26)
        s = chr(65 + r) + s
    return s


def split_ref(ref):
    m = re.fullmatch(r"([A-Z]+)(\d+)", ref)
    c = 0
    for ch in m.group(1):
        c = c * 26 + ord(ch) - 64
    return c - 1, int(m.group(2))


def tinyoffice_cells(path, sheet, rng):
    """{address: encoded value} for a range, as tinyoffice reads the file."""
    r = subprocess.run([EXE, "get", path, f"{sheet}!{rng}", "--json"], capture_output=True, text=True, encoding="utf-8")
    if r.returncode != 0:
        sys.exit(f"tinyoffice get failed on {path} {sheet}!{rng}: {r.stderr}")
    data = json.loads(r.stdout)
    c0, r0 = split_ref(data["range"].split(":")[0])
    out = {}
    for i, row in enumerate(data["rows"]):
        for j, v in enumerate(row):
            e = enc(v)
            if e != "blank":
                out[f"{col_name(c0 + j)}{r0 + i}"] = e
    return out


def timed(args, repeat):
    times = []
    for _ in range(repeat):
        t = time.perf_counter()
        r = subprocess.run(args, capture_output=True)
        if r.returncode != 0:
            sys.exit(f"failed: {args}\n{r.stderr.decode(errors='replace')}")
        times.append((time.perf_counter() - t) * 1000)
    return statistics.median(times)


def pdf_pages(path):
    """Number of pages and the paper of the first one, as text: `18, A4`."""
    with open(path, "rb") as f:
        data = f.read()
    pages = len(re.findall(rb"/Type\s*/Page\b(?!s)", data))
    m = re.search(rb"/MediaBox\s*\[\s*[\d.]+\s+[\d.]+\s+([\d.]+)\s+([\d.]+)", data)
    if not m:
        return str(pages)
    w, h = sorted((float(m.group(1)), float(m.group(2))))
    paper = "A4" if abs(w - 595.3) < 1 and abs(h - 841.9) < 1 else "Letter" if abs(w - 612) < 1 and abs(h - 792) < 1 else f"{w:.0f} x {h:.0f} pt"
    return f"{pages}, {paper}"


def pdf_lines(path):
    """(page, baseline, text) of every text line in a PDF, in reading order. Needs PyMuPDF."""
    import pymupdf
    out = []
    for pn, page in enumerate(pymupdf.open(path)):
        rows = {}
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                text = "".join(s["text"] for s in line["spans"]).strip()
                if text:
                    rows.setdefault(round(line["spans"][0]["origin"][1], 1), []).append((line["bbox"][0], text))
        out += [(pn, y, " ".join(t for _, t in sorted(rows[y]))) for y in sorted(rows)]
    return out


def layout_against_word(word_pdf, docx, work):
    """Convert `docx` with tinyoffice and compare where its lines are with Word's PDF of the
    same file. Returns (pages Word, pages tinyoffice, lines Word, lines tinyoffice,
    lines on another page, largest baseline difference in points)."""
    ours = word_pdf[:-4] + "-tinyoffice.pdf"
    subprocess.run([EXE, "convert", docx, ours], check=True, capture_output=True)
    a, b = pdf_lines(word_pdf), pdf_lines(ours)
    moved = sum(1 for x, y in zip(a, b) if x[0] != y[0])
    worst = max((abs(x[1] - y[1]) for x, y in zip(a, b) if x[0] == y[0]), default=0.0)
    return (a[-1][0] + 1 if a else 0, b[-1][0] + 1 if b else 0, len(a), len(b), moved, worst)


def main():
    # The report has characters the Windows console code page cannot print.
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=5, help="timed runs per application")
    ap.add_argument("--keep", help="folder to keep Office's PDF and PNG exports in")
    a = ap.parse_args()
    if os.name != "nt":
        sys.exit("This check drives Microsoft Office through COM and only runs on Windows.")
    if not os.path.isfile(EXE):
        sys.exit("build first: cargo build --release")
    work = a.keep or tempfile.mkdtemp(prefix="tinyoffice-office-")
    if not a.keep:
        atexit.register(shutil.rmtree, work, ignore_errors=True)  # do not leave the outputs in the temp folder
    os.makedirs(work, exist_ok=True)
    work = os.path.abspath(work)

    # ------------------------------------------------ 1. open everything
    files = []
    for folder in ("examples/out", "bench/work"):
        d = os.path.join(ROOT, folder)
        for name in sorted(os.listdir(d)) if os.path.isdir(d) else []:
            if os.path.splitext(name)[1] in APP and not name.startswith("~$"):
                files.append(os.path.join(d, name))
    if not files:
        sys.exit("no office files found: run examples/run.sh and python bench/bench.py first")
    # Files written by python-docx, openpyxl and python-pptx: the check must pass these.
    fixtures = [os.path.join(ROOT, "tests", "fixtures", n) for n in ("python-docx.docx", "openpyxl.xlsx", "python-pptx.pptx")]
    fixtures = [f for f in fixtures if os.path.isfile(f)]
    controls = []
    for ext in APP:
        src = next((f for f in files if f.endswith(ext)), None)
        if src:
            controls += [damaged(src, work, "cut"), damaged(src, work, "bad")]
    manifest = {"word": [], "excel": [], "powerpoint": []}
    for f in files + controls + fixtures:
        ext = os.path.splitext(f)[1]
        entry = {"path": f}
        if f in files and ext != ".xlsx":
            entry["pdf"] = os.path.join(work, os.path.basename(os.path.dirname(f)) + "-" + os.path.basename(f) + ".pdf")
        if f in files and ext == ".pptx":
            entry["png"] = entry["pdf"][:-4] + "-slide2.png"
            entry["png_slide"] = 2
        manifest[APP[ext]].append(entry)
    corpus_entry = corpus_inputs(work)
    corpus_ours = None
    if corpus_entry:
        manifest["excel"].append(corpus_entry)
        corpus_ours, corpus_refused = corpus_by_tinyoffice(work, corpus_entry["path"], corpus_entry["formulas"])
        manifest["excel"].append({"path": corpus_ours})
        manifest["probe_functions"] = sorted(set().union(*(function_names(f["formula"]) for f in corpus_entry["formulas"])))
    print(f"opening {len(files)} files, {len(controls)} damaged copies, {len(fixtures)} files from other libraries and the formula corpus in Office ...", flush=True)
    res = office(manifest, work)
    by_path = {}
    for app in APP.values():
        for r in as_list(res.get(app)):
            by_path[os.path.normcase(r["path"])] = r

    def result(path):
        return by_path[os.path.normcase(path)]

    # --------------------------------- 2. cell values: tinyoffice vs Excel
    cell_rows, mismatches = [], []
    for f in files:
        if not f.endswith(".xlsx"):
            continue
        r = result(f)
        if not r.get("ok"):
            continue
        cells = formulas = differ = unknown = 0
        for sheet in as_list(r["sheets"]):
            ours = tinyoffice_cells(f, sheet["name"], sheet["range"])
            theirs = {k: v.replace("\t", "\\t").replace("\n", "\\n") for k, v in sheet["cells"].items()}
            formulas += sheet["formulas"]
            for addr in sorted(set(ours) | set(theirs), key=lambda x: (split_ref(x)[1], split_ref(x)[0])):
                cells += 1
                x, y = ours.get(addr, "blank"), theirs.get(addr, "blank")
                if same(x, y):
                    continue
                if y == "e:#NAME?":
                    unknown += 1  # a function this Excel does not have
                    continue
                differ += 1
                mismatches.append((os.path.relpath(f, ROOT).replace("\\", "/"), f"{sheet['name']}!{addr}", x, y))
        cell_rows.append((os.path.relpath(f, ROOT).replace("\\", "/"), len(as_list(r["sheets"])), cells, formulas, differ, unknown))

    # --------------------------------------- 3. formula corpus in Excel
    corpus_summary = None
    if corpus_ours and result(corpus_ours).get("ok"):
        typed = result(corpus_entry["path"])
        unknown = set(as_list(res.get("unknown_functions")))
        rejected = set(as_list(typed.get("rejected")))
        sheet = next(s for s in as_list(result(corpus_ours)["sheets"]) if s["name"] == "Cases")
        excel = {k: v.replace("\t", "\\t").replace("\n", "\\n") for k, v in sheet["cells"].items()}
        ours = tinyoffice_cells(corpus_ours, "Cases", sheet["range"])
        dynamic = dynamic_cells(corpus_ours)
        counts = {"agree": 0, "close": 0, "spill": 0, "differ": 0, "volatile": 0, "not in this Excel": 0, "refused": 0}
        lines = ["row\tformula\ttinyoffice\texcel\tresult"]
        for f in corpus_entry["formulas"]:
            cell, formula = f["cell"], f["formula"][1:]
            x, y = ours.get(cell, "blank"), excel.get(cell, "blank")
            if cell in corpus_refused:
                kind = "refused"
            elif same(x, y):
                kind = "agree"
            elif VOLATILE.search(formula):
                kind = "volatile"
            elif function_names(formula) & unknown or cell in rejected:
                kind = "not in this Excel"
            elif x == "e:#VALUE!" and cell in dynamic and not y.startswith("e:"):
                # tinyoffice's result is #SPILL! (saved as #VALUE!): the array does not fit.
                kind = "spill"
            elif x.startswith("n:") and y.startswith("n:") and abs(float(x[2:]) - float(y[2:])) <= 1e-7 * max(abs(float(x[2:])), abs(float(y[2:])), 1.0):
                kind = "close"
            else:
                kind = "differ"
            counts[kind] += 1
            if kind == "refused":
                x, y = "refused: " + corpus_refused[cell], ("refused when typed" if cell in rejected else "accepted when typed")
            lines.append(f"{cell[1:]}\t{formula}\t{x}\t{y}\t{kind}")
        with open(os.path.join(ROOT, "bench", "office_corpus.tsv"), "w", encoding="utf-8", newline="\n") as f:
            f.write("\n".join(lines) + "\n")
        # How Excel stores the formulas it accepted when typed, against how tinyoffice stores them.
        stored = None
        if os.path.isfile(corpus_entry["save"]):
            theirs, mine = stored_formulas(corpus_entry["save"]), stored_formulas(corpus_ours)
            by_cell = {f["cell"]: f["formula"] for f in corpus_entry["formulas"]}
            known = [c for c in theirs if c in by_cell and not (function_names(by_cell[c]) & unknown) and c not in corpus_refused]
            diff = [(c, theirs[c], mine.get(c, "")) for c in known if theirs[c] != mine.get(c, "")]
            stored = (len(known), diff)
        corpus_summary = (counts, [ln.split("\t") for ln in lines[1:]], stored, sorted(unknown))

    # ----------------------------------------- layout: tinyoffice vs Word
    layout = []
    try:
        import pymupdf  # noqa: F401
        for e in manifest["word"]:
            if e.get("pdf") and result(e["path"]).get("ok") and os.path.isfile(e["pdf"]):
                layout.append((os.path.relpath(e["path"], ROOT).replace("\\", "/"),) + layout_against_word(e["pdf"], e["path"], work))
    except ImportError:
        print("PyMuPDF is not installed: the layout comparison is skipped")

    # ------------------------------------------------------- 4. timing
    timing = []
    inputs = [("word", "report.docx", "DOCX → PDF (60-section report)"),
              ("excel", "model.xlsx", "XLSX → PDF (2,000 rows, 8,006 formulas)"),
              ("powerpoint", "deck.pptx", "PPTX → PDF (20 slides)")]
    inputs = [(app, os.path.join(ROOT, "bench", "work", name), label) for app, name, label in inputs
              if os.path.isfile(os.path.join(ROOT, "bench", "work", name))]
    if inputs and a.runs > 0:
        print(f"timing {len(inputs)} conversions, {a.runs} runs each ...", flush=True)
        samples = {app: [] for app, _, _ in inputs}
        for i in range(a.runs + 1):  # the first run warms the file cache and is dropped
            m = {"word": [], "excel": [], "powerpoint": []}
            for app, path, _ in inputs:
                m[app].append({"path": path, "pdf": os.path.join(work, f"timing-{app}.pdf")})
            t = office(m, work)
            if i == 0:
                continue
            for app, _, _ in inputs:
                r = as_list(t[app])[0]
                if not r.get("ok"):
                    sys.exit(f"timing run failed for {app}: {r.get('error')}")
                samples[app].append((t["start_ms"][app], r["open_ms"], r["pdf_ms"]))
        for app, path, label in inputs:
            ours_pdf = os.path.join(work, f"timing-tinyoffice-{app}.pdf")
            ours = timed([EXE, "convert", path, ours_pdf], a.runs)
            start, opened, export = (statistics.median(s[k] for s in samples[app]) for k in range(3))
            timing.append((label, ours, start, opened, export, pdf_pages(ours_pdf),
                           pdf_pages(os.path.join(work, f"timing-{app}.pdf"))))

    # ------------------------------------------------------- report
    office_dir = os.path.dirname(shutil.which("winword") or "") or None
    L = ["# tinyoffice output in Microsoft Office", "",
         f"Measured by `python bench/office_check.py --runs {a.runs}` on {datetime.date.today().isoformat()}, "
         f"{platform.system()} {platform.release()}.", ""]
    for app, v in res["versions"].items():
        L.append(f"- {v}")
    if res.get("product"):
        L.append(f"- Installed product: {res['product']}")
    L += ["", "Files are opened through COM automation with alerts off and repair not allowed, so a file that",
          "Office would offer to repair is reported as an error instead of being opened.", "",
          "## Every file opens", "",
          "| File | Opens without repair | What Office sees |", "|---|---|---|"]
    opened_ok = 0
    for f in files:
        r = result(f)
        ext = os.path.splitext(f)[1]
        if r.get("ok"):
            opened_ok += 1
            if ext == ".docx":
                seen = f"{r['pages']} page(s), {r['paragraphs']} paragraphs, {r['tables']} table(s), {r['pictures']} picture(s)"
                extra = [f"{r[k]} {k}" for k in ("footnotes", "revisions", "comments") if r.get(k)]
                seen += "".join(", " + e for e in extra)
            elif ext == ".xlsx":
                sheets = as_list(r["sheets"])
                seen = f"{len(sheets)} sheet(s), {sum(len(s['cells']) for s in sheets):,} cells, {sum(s['formulas'] for s in sheets):,} formulas"
                if r.get("charts"):
                    seen += f", {r['charts']} chart(s)"
            else:
                sl = as_list(r["slide_list"])
                seen = f"{r['slides']} slide(s), {sum(s['charts'] for s in sl)} native chart(s), {sum(s['tables'] for s in sl)} table(s), {sum(s['pictures'] for s in sl)} picture(s)"
            L.append(f"| {os.path.relpath(f, ROOT).replace(os.sep, '/')} | yes | {seen} |")
        else:
            L.append(f"| {os.path.relpath(f, ROOT).replace(os.sep, '/')} | **no** | {r.get('error') or 'repaired on open'} |")
    L += ["", f"{opened_ok} of {len(files)} files open without a repair prompt.", "",
          "Damaged copies, to show that the check can fail (`cut`: the main XML part is cut off half way;",
          "`bad`: an element the format does not allow is added to it or, for the deck, the first slide",
          "loses its relationships):", "",
          "| Damaged copy | Office's answer |", "|---|---|"]
    for f in controls:
        r = result(f)
        answer = "opened without complaint (the check missed it)" if r.get("ok") else (r.get("error") or "repaired on open")
        L.append(f"| {os.path.basename(f)} | {answer} |")
    if fixtures:
        L += ["", "Files written by other libraries, opened the same way:", "", "| File | Office's answer |", "|---|---|"]
        for f in fixtures:
            r = result(f)
            L.append(f"| tests/fixtures/{os.path.basename(f)} | {'opens' if r.get('ok') else (r.get('error') or 'repaired on open')} |")
    L += ["", "## Cell values: tinyoffice and Excel", "",
          "Excel recalculates each workbook from scratch (`CalculateFullRebuild`). Every non-empty cell is",
          "compared with the value tinyoffice calculated: same kind, numbers equal to 1e-9 relative.", "",
          "| Workbook | Sheets | Cells compared | Formulas | Different | `#NAME?` in Excel |", "|---|--:|--:|--:|--:|--:|"]
    for name, sheets, cells, formulas, differ, unknown in cell_rows:
        L.append(f"| {name} | {sheets} | {cells:,} | {formulas:,} | {differ} | {unknown} |")
    L.append("")
    if any(row[5] for row in cell_rows):
        L += ["`#NAME?` in Excel: the cell uses a function this Excel does not have (see the corpus section),",
              "or belongs to the spill range of one, so there is no Excel value to compare with.", ""]
    if mismatches:
        L += ["Cells that differ:", "", "| Workbook | Cell | tinyoffice | Excel |", "|---|---|---|---|"]
        L += [f"| {w} | {c} | `{x}` | `{y}` |" for w, c, x, y in mismatches[:60]]
        L.append("")
    if corpus_summary:
        counts, rows, stored, unknown = corpus_summary
        both = sum(1 for r in rows if r[4] == "refused" and r[3] == "refused when typed")
        total = sum(counts.values())
        L += ["## Formula corpus: written by tinyoffice, recalculated by Excel", "",
              f"tinyoffice entered the {total} formulas of `tests/corpus/cases.txt` into a workbook with the corpus data",
              "sheets (`tinyoffice set`) and saved it with its own results. Excel opened that file, recalculated",
              "it from scratch, and each result was compared with tinyoffice's.", "",
              "| Result | Formulas |", "|---|--:|",
              f"| same value in Excel and tinyoffice | {counts['agree']} |",
              f"| same to 7 significant digits (iterative financial functions) | {counts['close']} |",
              f"| the result is an array that does not fit (see below) | {counts['spill']} |",
              f"| different value | {counts['differ']} |",
              f"| depends on the clock or on random numbers | {counts['volatile']} |",
              f"| uses a function this Excel does not have | {counts['not in this Excel']} |",
              f"| not accepted by tinyoffice ({both} of them not accepted by Excel either, when typed) | {counts['refused']} |", "",
              "All rows are in `bench/office_corpus.tsv`.", ""]
        if unknown:
            L += [f"Functions in the corpus that this Excel does not know ({len(unknown)}): " + ", ".join(f"`{u}`" for u in unknown) + ".", ""]
            # Names Excel recognises but cannot calculate: they only occur in formulas it gave no
            # value for, never in one that agreed.
            works = set().union(*[function_names(r[1]) for r in rows if r[4] == "agree"])
            dead = set().union(*[function_names(r[1]) for r in rows if r[4] == "not in this Excel"]) - works - set(unknown)
            if dead:
                L += ["It recognises these names but does not accept a formula that uses them, and shows `#NAME?` for them in a file: "
                      + ", ".join(f"`{u}`" for u in sorted(dead)) + ".", ""]
        for kind, title in (("differ", "Formulas with a different value:"), ("close", "Same to 7 digits only:"),
                            ("spill", "The result is an array of several values and the cells below are taken. tinyoffice gives "
                                      "`#SPILL!`, as Excel with dynamic arrays does (it is saved as `#VALUE!`, which older Excel "
                                      "can read). This Excel has no dynamic arrays and shows the first value of the array:")):
            sel = [r for r in rows if r[4] == kind]
            if sel:
                L += [title, "", "| Formula | tinyoffice | Excel |", "|---|---|---|"]
                L += [f"| `{r[1].replace('|', chr(92) + '|')}` | `{r[2]}` | `{r[3]}` |" for r in sel[:80]]
                L.append("")
        sel = [r for r in rows if r[4] == "refused"]
        if sel:
            L += ["Not accepted by tinyoffice:", "", "| Formula | tinyoffice's answer | Excel |", "|---|---|---|"]
            L += [f"| `{r[1].replace('|', chr(92) + '|')}` | {r[2][9:].replace('|', chr(92) + '|').replace(chr(96), chr(39))} | {r[3]} |" for r in sel]
            L.append("")
        if stored:
            known, diff = stored
            L += ["### How formulas are stored", "",
                  "The same formulas were typed into Excel and saved by Excel. Of the "
                  f"{known:,} formulas that only use functions this Excel knows, tinyoffice stores "
                  f"{known - len(diff):,} with exactly the same text as Excel" + (":" if diff else "."), ""]
            if diff:
                L += ["| Cell | Excel stores | tinyoffice stores |", "|---|---|---|"]
                L += [f"| {c} | `{a.replace('|', chr(92) + '|')}` | `{b.replace('|', chr(92) + '|')}` |" for c, a, b in diff[:40]]
                L.append("")
    if layout:
        L += ["## Layout: where the lines are, against Word", "",
              "Word exported each document to PDF; tinyoffice converted the same file to PDF. The text lines of",
              "the two PDFs are paired in reading order (PyMuPDF) and their baselines compared. \"On another page\"",
              "counts lines that tinyoffice puts on a different page than Word does.", "",
              "| Document | Pages (Word / tinyoffice) | Lines (Word / tinyoffice) | On another page | Largest baseline difference |",
              "|---|--:|--:|--:|--:|"]
        L += [f"| {n} | {pw} / {po} | {lw:,} / {lo:,} | {moved} | {worst:.1f} pt |" for n, pw, po, lw, lo, moved, worst in layout]
        L += ["", "These documents use Arial, which tinyoffice draws as Helvetica (the same character widths).",
              "Other fonts, justified text and documents with floating objects were not compared.", ""]
    if timing:
        L += ["## Speed: export to PDF", "",
              f"Median of {a.runs} runs after one warm-up run. tinyoffice: wall time of the whole process.",
              "Office: time to start the application through COM, open the file and export the PDF, measured",
              "inside the script (starting PowerShell is not counted).", "",
              "| Task | tinyoffice | Office: start | open | export | Office total | Pages and paper (tinyoffice / Office) |",
              "|---|--:|--:|--:|--:|--:|--:|"]
        for label, ours, start, opened, export, p1, p2 in timing:
            L.append(f"| {label} | {ours:,.0f} ms | {start:,.0f} ms | {opened:,.0f} ms | {export:,.0f} ms | "
                     f"{start + opened + export:,.0f} ms | {p1} / {p2} |")
        L += ["", "The benchmark workbook names no paper size. Excel then prints on the default paper of the machine",
              "and tinyoffice on A4, and the two lay a sheet out in their own way (font size, row height,",
              "header), so the page counts of the workbook are not expected to be equal.", ""]
    with open(os.path.join(ROOT, "bench", "office.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(L))
    print("\n".join(L))
    print("\nwrote bench/office.md" + (f"; Office's exports are in {work}" if a.keep else " (pass --keep DIR to keep Office's exports)"))


if __name__ == "__main__":
    main()
