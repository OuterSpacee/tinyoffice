"""Measure tinyoffice on this machine and write bench/results.md.

Usage (from the repository root, after `cargo build --release` and
`node npm/build.js`):

    python bench/bench.py              # tinyoffice only
    python bench/bench.py --compare    # also time Python libraries (formulas, pycel,
                                       # openpyxl, python-docx) on the same inputs

Every number in the README comes from this script. Inputs are generated
here; nothing is downloaded.
"""

import gzip
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WORK = os.path.join(ROOT, "bench", "work")
EXE = os.path.join(ROOT, "target", "release", "tinyoffice" + (".exe" if os.name == "nt" else ""))
WASM = os.path.join(ROOT, "target", "wasm32-unknown-unknown", "release", "tinyoffice_wasm.wasm")
NODE_PKG = os.path.join(ROOT, "npm")


def run(args, cwd=WORK):
    r = subprocess.run(args, cwd=cwd, capture_output=True)
    if r.returncode not in (0, 3):
        raise SystemExit(f"failed: {args}\n{r.stderr.decode(errors='replace')}")
    return r


def timed(args, repeat=5):
    """Median wall time in milliseconds of running a command."""
    times = []
    for _ in range(repeat):
        t = time.perf_counter()
        run(args)
        times.append((time.perf_counter() - t) * 1000)
    return statistics.median(times)


def timed_py(fn, repeat=3):
    times = []
    for _ in range(repeat):
        t = time.perf_counter()
        fn()
        times.append((time.perf_counter() - t) * 1000)
    return statistics.median(times)


def make_inputs():
    os.makedirs(WORK, exist_ok=True)
    # A long report: 60 sections with paragraphs, lists and tables.
    md = ["---\ntitle: Benchmark report\n---\n# Benchmark report\n"]
    for i in range(1, 61):
        md.append(f"\n## Section {i}\n\nThis paragraph has **bold**, *italic* and `code` text, and it is long enough to wrap over two or three lines on an A4 page with normal margins. Section {i} repeats it.\n")
        md.append("\n- first point\n- second point\n  - nested point\n")
        md.append("\n| Item | Qty | Price |\n|---|--:|--:|\n" + "".join(f"| Item {k} | {k} | {k * 1.5:.2f} |\n" for k in range(1, 6)))
    with open(os.path.join(WORK, "report.md"), "w", encoding="utf-8") as f:
        f.write("".join(md))
    # A workbook with 8,006 formulas over 2,000 rows.
    rows = [["id", "qty", "price", "amount", "taxed", "band", "running"]]
    for r in range(2, 2002):
        rows.append([r - 1, (r * 7) % 13 + 1, round(((r * 31) % 97) / 3 + 1, 2), f"=B{r}*C{r}", f"=ROUND(D{r}*1.2,2)", f'=IF(D{r}>100,"high",IF(D{r}>40,"mid","low"))', f"=SUM($D$2:D{r})" if r < 300 else f"=G{r-1}+D{r}"])
    rows.append(["total", "=SUM(B2:B2001)", "=AVERAGE(C2:C2001)", "=SUM(D2:D2001)", "=SUMIF(F2:F2001,\"high\",E2:E2001)", '=COUNTIF(F2:F2001,"mid")', "=MAX(G2:G2001)"])
    with open(os.path.join(WORK, "model.json"), "w") as f:
        json.dump({"sheets": [{"name": "Data", "rows": rows}]}, f)
    # A 50,000-row CSV.
    with open(os.path.join(WORK, "big.csv"), "w") as f:
        f.write("date,region,units,price\n")
        for i in range(50000):
            f.write(f"2026-{i % 12 + 1:02d}-{i % 28 + 1:02d},R{i % 7},{i % 50},{(i % 97) / 4:.2f}\n")
    # A 20-slide deck.
    deck = ["# Benchmark deck\n## generated\n"]
    for i in range(2, 21):
        deck.append(f"\n---\n\n# Slide {i}\n\n- Point one with **bold**\n- Point two\n  - detail\n- Point three\n\n| a | b |\n|---|--:|\n| x | {i} |\n")
    with open(os.path.join(WORK, "deck.md"), "w") as f:
        f.write("".join(deck))
    run([EXE, "convert", "report.md", "report.docx"])
    run([EXE, "convert", "model.json", "model.xlsx"])
    run([EXE, "convert", "deck.md", "deck.pptx"])


def main():
    # The results have characters the Windows console code page cannot print.
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    compare = "--compare" in sys.argv
    if not os.path.exists(EXE):
        raise SystemExit("build first: cargo build --release")
    if os.path.exists(WORK):
        shutil.rmtree(WORK)
    make_inputs()
    res = {}
    res["native_bytes"] = os.path.getsize(EXE)
    if os.path.exists(WASM):
        data = open(WASM, "rb").read()
        res["wasm_bytes"] = len(data)
        res["wasm_gzip_bytes"] = len(gzip.compress(data, 9))

    report_pages = run([EXE, "convert", "report.docx", "report.pdf"]).stdout.decode()
    nf = run([EXE, "recalc", "model.xlsx"]).stdout.decode().split()[1]
    res["formulas"] = int(nf)
    tasks = [
        ("startup (`tinyoffice spec`)", [EXE, "spec"]),
        ("Markdown → DOCX (60-section report)", [EXE, "convert", "report.md", "out.docx"]),
        (f"DOCX → PDF (same report, {report_pages.split('(')[-1].split(')')[0]})", [EXE, "convert", "report.docx", "out.pdf"]),
        ("DOCX → Markdown", [EXE, "convert", "report.docx", "out.md"]),
        ("DOCX → PNG (page 1, 96 dpi)", [EXE, "convert", "report.docx", "out.png", "--pages", "1"]),
        (f"XLSX recalc (2,000 rows, {int(nf):,} formulas)", [EXE, "recalc", "model.xlsx", "-o", "out.xlsx"]),
        ("XLSX → PDF (2,000 rows)", [EXE, "convert", "model.xlsx", "out2.pdf"]),
        ("CSV → XLSX (50,000 rows)", [EXE, "convert", "big.csv", "big.xlsx"]),
        ("PPTX → PDF (20 slides)", [EXE, "convert", "deck.pptx", "deck.pdf"]),
        ("Markdown → PPTX (20 slides)", [EXE, "convert", "deck.md", "out.pptx"]),
    ]
    res["native"] = [(name, round(timed(args), 1)) for name, args in tasks]

    node = shutil.which("node")
    if node and os.path.exists(os.path.join(NODE_PKG, "tinyoffice.wasm")):
        cli = os.path.join(NODE_PKG, "bin", "tinyoffice.js")
        res["wasm"] = [
            (f"XLSX recalc (2,000 rows, {res['formulas']:,} formulas)", round(timed([node, cli, "recalc", "model.xlsx", "-o", "out.xlsx"]), 1)),
            ("DOCX → PDF (60-section report)", round(timed([node, cli, "convert", "report.docx", "out.pdf"]), 1)),
            ("startup (`spec`)", round(timed([node, cli, "spec"]), 1)),
        ]

        # Same input, same output: the WebAssembly build is byte-identical to native.
        run([node, cli, "convert", "report.docx", "wasm.pdf"])
        run([EXE, "convert", "report.docx", "native.pdf"])
        res["wasm_pdf_identical"] = open(os.path.join(WORK, "wasm.pdf"), "rb").read() == open(os.path.join(WORK, "native.pdf"), "rb").read()

    res["agent_tokens"] = agent_tokens()
    if compare:
        res["compare"] = compare_python(res["formulas"])
        res["python_footprint"] = python_footprint()

    write_results(res)
    print(json.dumps(res, indent=2, ensure_ascii=False))


def agent_tokens():
    """Size of what an agent reads: `spec` and the MCP tool list, in tokens
    (tiktoken cl100k_base when installed, otherwise characters / 4)."""
    spec = run([EXE, "spec"]).stdout.decode()
    msg = '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' + chr(10)
    tools = subprocess.run([EXE, "mcp"], input=msg.encode(), capture_output=True, cwd=WORK).stdout.decode()
    tools = json.dumps(json.loads(tools)["result"]["tools"])
    try:
        import tiktoken

        enc = tiktoken.get_encoding("cl100k_base")
        count, how = (lambda t: len(enc.encode(t))), "tiktoken cl100k_base"
    except ImportError:
        count, how = (lambda t: len(t) // 4), "characters / 4"
    return {"spec": count(spec), "mcp_tools": count(tools), "how": how}


def python_footprint():
    """Disk size of the Python packages one would install to read and write
    the same three formats (no rendering, no recalculation): their folders
    in this venv's site-packages."""
    import importlib.util

    total, names = 0, []
    for mod in ["openpyxl", "et_xmlfile", "docx", "pptx", "lxml", "PIL", "xlsxwriter"]:
        spec = importlib.util.find_spec(mod)
        if spec is None or not spec.submodule_search_locations:
            continue
        for d in spec.submodule_search_locations:
            for root, _, files in os.walk(d):
                total += sum(os.path.getsize(os.path.join(root, f)) for f in files)
        names.append(mod)
    return {"bytes": total, "packages": names}


def compare_python(nf):
    """Time Python libraries on the same inputs (in-process, so their
    interpreter start-up is not counted; tinyoffice times include process
    start-up)."""
    out = []
    model = os.path.join(WORK, "model.xlsx")
    try:
        import formulas  # noqa: F401

        def f_formulas():
            xl = formulas.ExcelModel().loads(model).finish()
            xl.calculate()

        out.append((f"XLSX recalc ({nf:,} formulas)", "formulas (Python)", round(timed_py(f_formulas, 1), 1)))
    except ImportError:
        pass
    try:
        from pycel import ExcelCompiler

        def f_pycel():
            xl = ExcelCompiler(filename=model)
            for r in range(2, 2003):
                for c in "BCDEFG":
                    xl.evaluate(f"Data!{c}{r}")

        out.append((f"XLSX recalc ({nf:,} formulas)", "pycel (Python)", round(timed_py(f_pycel, 1), 1)))
    except ImportError:
        pass
    try:
        import openpyxl

        def f_openpyxl():
            wb = openpyxl.load_workbook(os.path.join(WORK, "big.xlsx"), read_only=True)
            for _ in wb.active.iter_rows(values_only=True):
                pass

        out.append(("read 50,000-row XLSX", "openpyxl (Python)", round(timed_py(f_openpyxl), 1)))
    except ImportError:
        pass
    try:
        import docx

        def f_docx():
            d = docx.Document(os.path.join(WORK, "report.docx"))
            "\n".join(p.text for p in d.paragraphs)

        out.append(("DOCX → text", "python-docx (Python)", round(timed_py(f_docx), 1)))
    except ImportError:
        pass
    out.append((f"XLSX recalc ({nf:,} formulas)", "tinyoffice", round(timed([EXE, "recalc", "model.xlsx", "-o", "out.xlsx"]), 1)))
    out.append(("read 50,000-row XLSX", "tinyoffice (XLSX → CSV)", round(timed([EXE, "convert", "big.xlsx", "big2.csv"]), 1)))
    out.append(("DOCX → text", "tinyoffice", round(timed([EXE, "convert", "report.docx", "out.txt"]), 1)))
    return out


def function_count():
    """Number of spreadsheet functions: the names in `ALL` in src/formula/functions.rs."""
    import re
    src = open(os.path.join(ROOT, "src", "formula", "functions.rs"), encoding="utf-8").read()
    body = src.split("pub const ALL: &[&str] = &[", 1)[1].split("];", 1)[0]
    names = re.findall(r'"([A-Z0-9.]+)"', body)
    assert len(names) == len(set(names)), "duplicate names in ALL"
    return len(names)


def write_results(res):
    lines = ["# Benchmark results", "", f"Machine: {platform.platform()}, {platform.processor() or platform.machine()}, Python {platform.python_version()}.", ""]
    lines.append(f"Spreadsheet functions implemented: {function_count()} (the names in `ALL` in src/formula/functions.rs).")
    lines.append("")
    lines.append(f"Native binary: {res['native_bytes']:,} bytes ({res['native_bytes'] / 1048576:.2f} MiB).")
    if "wasm_bytes" in res:
        lines.append(f"WebAssembly module: {res['wasm_bytes']:,} bytes ({res['wasm_bytes'] / 1048576:.2f} MiB), {res['wasm_gzip_bytes']:,} bytes gzipped.")
    lines += ["", "Median wall time of 5 runs, including process start-up.", "", "| Task | Native |", "|---|--:|"]
    for name, ms in res["native"]:
        lines.append(f"| {name} | {ms:,.1f} ms |")
    if "wasm" in res:
        lines += ["", "Node.js package (WebAssembly), same inputs:", "", "| Task | Node + WASM |", "|---|--:|"]
        for name, ms in res["wasm"]:
            lines.append(f"| {name} | {ms:,.1f} ms |")
    if "compare" in res:
        lines += ["", "Same inputs with Python libraries (timed in-process; their interpreter start-up is not included):", "", "| Task | Tool | Time |", "|---|---|--:|"]
        for task, tool, ms in res["compare"]:
            lines.append(f"| {task} | {tool} | {ms:,.1f} ms |")
    if "wasm_pdf_identical" in res:
        lines += ["", f"PDF from the WebAssembly build is byte-identical to the native one: {'yes' if res['wasm_pdf_identical'] else 'NO'}."]
    t = res["agent_tokens"]
    lines += ["", f"What an agent reads ({t['how']}): `tinyoffice spec` {t['spec']} tokens; MCP tool list {t['mcp_tools']} tokens."]
    if "python_footprint" in res:
        fp = res["python_footprint"]
        lines += ["", f"Python packages for the same formats ({', '.join(fp['packages'])}; folders in site-packages): {fp['bytes']:,} bytes ({fp['bytes'] / 1048576:.1f} MiB)."]
    with open(os.path.join(ROOT, "bench", "results.md"), "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
