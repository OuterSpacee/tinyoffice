"""Compare tinyoffice's corpus results with the independent engines and write
tests/corpus/expected.tsv.

Usage (repository root):
    cargo test --test formula_corpus      # writes target/corpus-ours.tsv
    python tests/corpus/compare.py        # writes expected.tsv, prints a summary

Expected values are chosen per formula:
  * a line in overrides.tsv wins: a value checked against Microsoft's
    documentation of the function, or (note starting with "excel:") read
    from Excel by bench/office_check.py;
  * otherwise the value both `formulas` and `pycel` give, when they agree;
  * otherwise the value of the one engine that supports the formula.
When the engines disagree with each other and there is no override, the
formula has no expectation and is listed as unresolved.
"""

import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))


def read_tsv(path):
    with open(path, encoding="utf-8") as f:
        lines = f.read().split("\n")
    head = lines[0].split("\t")
    out = []
    for line in lines[1:]:
        if not line:
            continue
        out.append(dict(zip(head, line.split("\t"))))
    return out


def valid(v, formula):
    if v is None or v.startswith("x:"):
        return False
    if v == "e:#NAME?" and "NOTAFUNCTION" not in formula:
        return False  # the engine does not implement a function used here
    return True


def same(a, b):
    if a == b:
        return True
    if a.startswith("n:") and b.startswith("n:"):
        x, y = float(a[2:]), float(b[2:])
        return abs(x - y) <= 1e-9 * max(abs(x), abs(y), 1e-3)
    return False


def main():
    ind = {int(r["row"]): r for r in read_tsv(os.path.join(HERE, "independent.tsv"))}
    ours = {int(r["row"]): r for r in read_tsv(os.path.join(ROOT, "target", "corpus-ours.tsv"))}
    overrides = {}
    opath = os.path.join(HERE, "overrides.tsv")
    if os.path.exists(opath):
        for r in read_tsv(opath):
            overrides[r["formula"]] = (r["expected"], r["note"])

    rows = []
    stats = dict(total=0, f_valid=0, p_valid=0, ours_eq_f=0, ours_eq_p=0, either=0, any_valid=0, overrides=0)
    unresolved, mismatches = [], []
    for row in sorted(ind):
        r = ind[row]
        f = r["formula"]
        fv, pv = r["formulas"], r["pycel"]
        ov = ours.get(row, {}).get("ours")
        stats["total"] += 1
        fok, pok = valid(fv, f), valid(pv, f)
        stats["f_valid"] += fok
        stats["p_valid"] += pok
        if fok or pok:
            stats["any_valid"] += 1
        if fok and ov and same(ov, fv):
            stats["ours_eq_f"] += 1
        if pok and ov and same(ov, pv):
            stats["ours_eq_p"] += 1
        if ov and ((fok and same(ov, fv)) or (pok and same(ov, pv))):
            stats["either"] += 1
        exp = src = None
        if f in overrides:
            exp, note = overrides[f]
            # Notes that start with "excel:" are values read from Excel itself.
            src = note if note.startswith("excel:") else "doc: " + note
            stats["overrides"] += 1
        elif fok and pok and same(fv, pv):
            exp, src = fv, "formulas+pycel"
        elif fok and not pok:
            exp, src = fv, "formulas"
        elif pok and not fok:
            exp, src = pv, "pycel"
        elif fok and pok:
            unresolved.append((row, f, fv, pv, ov))
        if exp is not None:
            rows.append((row, f, exp, src))
            if ov is None or not same(ov, exp):
                mismatches.append((row, f, ov, exp, src))

    with open(os.path.join(HERE, "expected.tsv"), "w", encoding="utf-8", newline="\n") as out:
        out.write("row\tformula\texpected\tsource\n")
        for row, f, exp, src in rows:
            out.write(f"{row}\t{f}\t{exp}\t{src}\n")

    s = stats
    print(f"formulas in corpus:                         {s['total']}")
    print(f"supported by `formulas` package:            {s['f_valid']}")
    print(f"supported by pycel:                         {s['p_valid']}")
    print(f"supported by at least one:                  {s['any_valid']}")
    print(f"tinyoffice == `formulas`:                   {s['ours_eq_f']} of {s['f_valid']}")
    print(f"tinyoffice == pycel:                        {s['ours_eq_p']} of {s['p_valid']}")
    print(f"tinyoffice == at least one engine:          {s['either']} of {s['any_valid']}")
    print(f"reviewed overrides (overrides.tsv):          {s['overrides']}")
    print(f"expectations written:                       {len(rows)}")
    print(f"engines disagree, no override (unchecked):  {len(unresolved)}")
    print(f"tinyoffice differs from expectation:        {len(mismatches)}")
    if "-v" in sys.argv:
        for row, f, fv, pv, ov in unresolved:
            print(f"UNRESOLVED {row}: {f}\n    formulas {fv}\n    pycel    {pv}\n    ours     {ov}")
        for row, f, ov, exp, src in mismatches:
            print(f"MISMATCH {row}: {f}\n    ours     {ov}\n    expected {exp} ({src})")


if __name__ == "__main__":
    main()
