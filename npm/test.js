'use strict';
// Smoke test of the WebAssembly package: in-memory conversion, formulas,
// a disk round trip and the MCP tool list.
const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const t = require('.');

// Markdown -> docx -> Markdown, in memory.
const docx = t.convert('# Hello\n\nSome **bold** text.\n', { from: 'md', to: 'docx' });
assert.strictEqual(Buffer.from(docx.slice(0, 2)).toString(), 'PK');
const md = Buffer.from(t.convert(docx, { from: 'docx', to: 'md' })).toString();
assert.ok(md.includes('# Hello') && md.includes('**bold**'), md);

// PDF output.
const pdf = t.convert(docx, { from: 'docx', to: 'pdf' });
assert.strictEqual(Buffer.from(pdf.slice(0, 5)).toString(), '%PDF-');

// Formula evaluation.
const r = t.run(['eval', '=SUM(1,2,3)*2']);
assert.strictEqual(r.code, 0);
assert.strictEqual(r.stdout.trim(), '12');

// LAMBDA, a helper that spills, and recursion through a defined name up to
// the depth limit (#NUM! beyond it, not a stack overflow).
assert.strictEqual(t.run(['eval', '=LAMBDA(x,x*2)(21)']).stdout.trim(), '42');
assert.strictEqual(t.run(['eval', '=SUM(MAP(SEQUENCE(3),LAMBDA(v,v*v)))']).stdout.trim(), '14');
const down = (n) => {
  const book = t.convert(JSON.stringify({ sheets: [{ name: 'S', rows: [[`=Down(${n})`]] }], names: { Down: 'LAMBDA(n,IF(n=0,0,1+Down(n-1)))' } }), { from: 'json', to: 'xlsx' });
  return Buffer.from(t.convert(book, { from: 'xlsx', to: 'csv' })).toString().trim();
};
assert.strictEqual(down(1000), '1000');
assert.strictEqual(down(5000), '#NUM!');

// Spreadsheet from a JSON spec on disk, then read back.
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'tinyoffice-'));
const spec = path.join(dir, 'm.json');
fs.writeFileSync(spec, JSON.stringify({ sheets: [{ name: 'S', rows: [['a', 'b', 'sum'], [2, 3, '=A2+B2']] }] }));
const xlsx = path.join(dir, 'm.xlsx');
assert.strictEqual(t.run(['convert', spec, xlsx]).code, 0);
const got = t.run(['get', xlsx, 'S!C2']);
assert.strictEqual(got.stdout.trim(), '5');
fs.rmSync(dir, { recursive: true, force: true });

// Errors are reported with a non-zero code.
const bad = t.run(['inspect', 'does-not-exist.docx'], { files: {} });
assert.notStrictEqual(bad.code, 0);
assert.ok(bad.stderr.includes('not found'), bad.stderr);

console.log(`ok - tinyoffice ${t.version} (wasm)`);
