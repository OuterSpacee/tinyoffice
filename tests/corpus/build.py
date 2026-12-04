"""Build the formula corpus workbook and compute it with independent engines.

Usage (from the repository root, with a venv that has openpyxl, formulas, pycel):
    python tests/corpus/build.py

Writes:
    tests/corpus/corpus.xlsx       data sheets + one formula per row on "Cases"
    tests/corpus/independent.tsv   each formula's value according to the Python
                                   `formulas` package and `pycel`
The Rust test `tests/formula_corpus.rs` reads both files.
"""

import datetime as dt
import os
import sys

import openpyxl

HERE = os.path.dirname(os.path.abspath(__file__))
XLSX = os.path.join(HERE, "corpus.xlsx")
OUT = os.path.join(HERE, "independent.tsv")

NUMS = [10, 20, 30, 40, 50, 5, -3, 2.5, 0, 100]
NAMES = ["apple", "banana", "cherry", "date", "elder", "fig", "grape", "apple", "Banana", "kiwi"]
DATES = [
    dt.datetime(2024, 1, 15), dt.datetime(2024, 2, 29), dt.datetime(2024, 3, 31), dt.datetime(2023, 12, 25),
    dt.datetime(2024, 7, 4), dt.datetime(2024, 11, 28), dt.datetime(2025, 1, 1), dt.datetime(2024, 5, 5),
    dt.datetime(2024, 6, 30), dt.datetime(2024, 9, 15),
]
REGIONS = ["East", "West", "East", "North", "West", "East", "South", "North", "East", "West"]
QTY = [3, 7, 2, 9, 4, 6, 1, 8, 5, 10]
MIXED = [1, "two", True, None, 5, "6", 7, False, 9, None]
YS = [12, 25, 31, 47, 52, 8, -1, 5, 2, 98]


def cases():
    out = []
    with open(os.path.join(HERE, "cases.txt"), encoding="utf-8") as f:
        for line in f:
            line = line.rstrip("\n")
            if not line.strip() or line.startswith("#"):
                continue
            out.append(line)
    return out


def build(formulas, path=XLSX, skip=()):
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "Cases"
    data = wb.create_sheet("Data")
    data.append(["Num", "Name", "Date", "Region", "Qty", "Mixed", "Y"])
    for i in range(10):
        data.append([NUMS[i], NAMES[i], DATES[i], REGIONS[i], QTY[i], MIXED[i], YS[i]])
    for i in range(10):
        data.cell(row=i + 2, column=3).number_format = "yyyy-mm-dd"
    tbl = wb.create_sheet("Tbl")
    tbl.append(["Score", "Grade", "Rank"])
    for row in [(0, "F", 5), (60, "D", 4), (70, "C", 3), (80, "B", 2), (90, "A", 1)]:
        tbl.append(list(row))
    for r, row in enumerate([("Axles", "Bearings", "Bolts"), (4, 4, 9), (5, 7, 10)], start=1):
        for c, v in enumerate(row):
            tbl.cell(row=r, column=5 + c, value=v)
    ws.append(["Formula", "Value"])
    for i, f in enumerate(formulas, start=2):
        ws.cell(row=i, column=1, value=f).data_type = "s"
        if i not in skip:
            ws.cell(row=i, column=2, value="=" + f)
    wb.save(path)


def enc(v):
    """Encode a value as kind:text."""
    import numpy as np  # noqa: F401  (formulas depends on numpy)

    if v is None:
        return "blank"
    if isinstance(v, bool):
        return "b:" + ("TRUE" if v else "FALSE")
    if isinstance(v, (int, float)):
        return "n:" + repr(float(v))
    s = str(v)
    if s.startswith("#") and (s.endswith("!") or s.endswith("?") or s == "#N/A"):
        return "e:" + s
    if s == "empty" or s == "":
        return "blank"
    return "s:" + s.replace("\t", "\\t").replace("\n", "\\n")


def run_formulas(fs):
    """The formulas package refuses a whole workbook when it cannot parse one
    formula, so formulas it rejects are dropped one by one and marked."""
    import formulas
    import numpy as np

    res = {}
    skip = set()
    tmp = os.path.join(HERE, "corpus.formulas.tmp.xlsx")
    while True:
        build(fs, tmp, skip)
        try:
            xl = formulas.ExcelModel().loads(tmp).finish()
            sol = xl.calculate()
            break
        except Exception as e:
            text = str(e.args[1]) if len(e.args) > 1 else str(e)
            bad = [i for i, f in enumerate(fs, start=2) if "=" + f == text.strip() and i not in skip]
            if not bad:
                # "Function LET is not implemented": drop every case using it.
                import re

                m = re.search(r"Function ([A-Z][A-Z0-9.]*) is not implemented", str(e)) or re.search(
                    r"name '([A-Za-z_][A-Za-z0-9_]*)' is not defined", str(e)
                )
                if not m:
                    # "Failed DISPATCHING 'LET' due to ...": the name is the second argument.
                    m = re.fullmatch(r"([A-Z][A-Z0-9.]*)", text.strip())
                if m:
                    name = m.group(1).upper() + "("
                    bad = [i for i, f in enumerate(fs, start=2) if name in f.upper() and i not in skip]
            if not bad:
                print("formulas failed:", e, file=sys.stderr)
                os.remove(tmp)
                return res
            for i in bad:
                skip.add(i)
                res[i] = "x:unsupported"
    os.remove(tmp)
    for key, val in sol.items():
        k = key.upper()
        if "'!B" not in k and "!B" not in k or "CASES" not in k:
            continue
        cell = k.rsplit("!", 1)[1]
        if not cell.startswith("B") or ":" in cell:
            continue
        try:
            row = int(cell[1:])
        except ValueError:
            continue
        try:
            arr = getattr(val, "value", val)
            v = arr[0, 0] if hasattr(arr, "shape") else arr
            if isinstance(v, np.generic):
                v = v.item()
            if str(v) in ("empty", ""):
                v = None
            res[row] = enc(v)
        except Exception as e:  # pragma: no cover
            res[row] = "x:" + str(e)[:60]
    return res


def run_pycel(n):
    from pycel import ExcelCompiler

    res = {}
    xc = ExcelCompiler(filename=XLSX)
    for row in range(2, n + 2):
        try:
            v = xc.evaluate(f"Cases!B{row}")
            if isinstance(v, tuple):
                v = v[0][0] if v and isinstance(v[0], tuple) else v[0]
            res[row] = enc(v)
        except Exception as e:
            res[row] = "x:" + type(e).__name__
    return res


def main():
    fs = cases()
    build(fs)
    a = run_formulas(fs)
    b = run_pycel(len(fs))
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write("row\tformula\tformulas\tpycel\n")
        for i, fx in enumerate(fs, start=2):
            f.write(f"{i}\t{fx}\t{a.get(i, 'x:missing')}\t{b.get(i, 'x:missing')}\n")
    print(f"{len(fs)} formulas written to {XLSX} and {OUT}")


if __name__ == "__main__":
    main()
