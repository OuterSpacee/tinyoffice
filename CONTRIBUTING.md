# Contributing

Thanks for helping. tinyoffice aims to stay small, dependency-light and honest about what it does, so a few things matter more than usual.

## Build and test

You need a stable Rust toolchain (1.80 or newer). For the WebAssembly build add the target with `rustup target add wasm32-unknown-unknown`; for the npm package you also need Node.js 18 or newer.

```sh
cargo fmt --all -- --check
cargo build --release
cargo test
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p tinyoffice-wasm --target wasm32-unknown-unknown
node npm/build.js && node npm/test.js
bash examples/run.sh
```

CI runs the same steps on Linux, macOS and Windows.

## Independent checks

Some checks use Python libraries as independent readers. Create a local virtual environment (it is ignored by git):

```sh
python -m venv .venv
.venv/bin/pip install openpyxl python-docx python-pptx pypdf pymupdf formulas pycel   # .venv\Scripts\pip on Windows
```

- **Formulas.** `tests/corpus/cases.txt` holds the formula corpus. `python tests/corpus/build.py` computes every case with the `formulas` and `pycel` packages, `cargo test --release --test formula_corpus` computes them with tinyoffice, and `python tests/corpus/compare.py` compares the three. Where the two engines disagree or are wrong, `overrides.tsv` records the value checked against Microsoft's documentation of the function, with a note; a note that starts with `excel:` means the value was read from Excel itself. A new function needs corpus cases.
- **Written files.** If you change a writer, open its output with openpyxl, python-docx, python-pptx or pypdf, and say in the pull request what you checked.
- **Microsoft Office.** On Windows with Word, Excel and PowerPoint installed, `python bench/office_check.py` opens every example and benchmark output in the real applications with repair switched off, lets Excel recalculate the workbooks and the formula corpus and compares each value with tinyoffice's, and writes `bench/office.md`. It takes about ten minutes; close Office first and leave it alone while the script runs. This check has found faults that every independent reader accepted, so run it after changing a writer or the formula engine if you can.
- **LibreOffice.** `python bench/libreoffice_check.py` does the same with headless LibreOffice on any system (pass `--soffice PATH` if it is not found) and writes `bench/libreoffice.md`. It uses an empty profile of its own, so your LibreOffice settings are not touched. Run it after `office_check.py` when you have both: it then also says how LibreOffice fares on the formulas Excel could not calculate. Where LibreOffice and Excel disagree, Excel is the reference.
- **Rendering.** If you change layout, render a few pages to PNG and look at them. Word's own PDF of the same file (kept by `office_check.py --keep DIR`) is the reference for spacing.

## Benchmarks

Numbers in the README come from `bench/bench.py` (written to `bench/results.md`) `bench/office_check.py` (written to `bench/office.md`) and `bench/libreoffice_check.py` (written to `bench/libreoffice.md`), run on one machine. If a change affects speed or size, re-run it and update both files together. Please don't add numbers that the script does not produce.

## Style

- Pure Rust, no C dependencies, no network access. New dependencies need a good reason.
- The library does no I/O; add a method to `app::Host` if you need something from the environment.
- Written files must be deterministic: same input, same bytes.
- Never overwrite an input file unless the user asked for `--in-place`.
- Keep `tinyoffice spec` under 600 tokens.
- Use your own test documents (made with tinyoffice or a library you run yourself), not documents downloaded from elsewhere.

## Licence

By contributing you agree that your contribution is licensed under the Apache-2.0 licence of this project.
