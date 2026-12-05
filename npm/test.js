'use strict';
// Smoke test of the WebAssembly package: in-memory conversion, formulas,
// a disk round trip and the MCP tool list.
const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const t = require('.');
const { spawnSync } = require('child_process');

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

// LAMBDA, a helper that spills, and recursion through a defined name. In
// WebAssembly the limit is 128 nested calls (Down(n) makes n+1), and a body
// that nests deeply stops sooner; both end in #NUM!, never in a stack
// overflow of the JavaScript engine.
assert.strictEqual(t.run(['eval', '=LAMBDA(x,x*2)(21)']).stdout.trim(), '42');
assert.strictEqual(t.run(['eval', '=SUM(MAP(SEQUENCE(3),LAMBDA(v,v*v)))']).stdout.trim(), '14');
const recurse = (body, n) => {
  const book = t.convert(JSON.stringify({ sheets: [{ name: 'S', rows: [[`=Down(${n})`]] }], names: { Down: body } }), { from: 'json', to: 'xlsx' });
  return Buffer.from(t.convert(book, { from: 'xlsx', to: 'csv' })).toString().trim();
};
const down = 'LAMBDA(n,IF(n=0,0,1+Down(n-1)))';
assert.strictEqual(recurse(down, 127), '127');
assert.strictEqual(recurse(down, 128), '#NUM!');
assert.strictEqual(recurse(down, 5000), '#NUM!');
const deep = 'LAMBDA(n,IF(n=0,"",TEXTJOIN(",",TRUE,1+(1+(1+(1+(1+(1+(1+(1+n))))))),Down(n-1))))';
assert.strictEqual(recurse(deep, 5000), '#NUM!');

// Nesting: Excel's own limits as measured in Excel 2021 (65 nested
// functions, 256 nested parentheses, 1,024 signs in a row; `%` signs and
// chains of operators only by the formula's length). Formulas within them
// work, here on whatever stack Node.js was started with; deeper ones are
// refused at once, with the place and a fix.
const nest = (open, n, inner, close) => open.repeat(n) + inner + close.repeat(n);
const evalOut = (f) => { const x = t.run(['eval', '=' + f]); return x.code === 0 ? x.stdout.trim() : x.stderr; };
assert.strictEqual(evalOut(nest('ABS(', 65, '-1', ')')), '1');
assert.strictEqual(evalOut(nest('IF(TRUE,', 65, '2', ')')), '2');
assert.strictEqual(evalOut(nest('(', 256, '1', ')')), '1');
assert.strictEqual(evalOut(nest('1+(', 256, '1', ')')), '257');
assert.strictEqual(evalOut(nest('1=1&1+1*1^(', 256, '1', ')')), 'FALSE');
assert.strictEqual(evalOut(nest('-(', 256, '3', ')')), '3');
assert.strictEqual(evalOut(nest('ABS(', 65, nest('1+(', 256, '-1', ')'), ')')), '255');
assert.strictEqual(evalOut(nest('-ABS(-', 65, nest('-(', 256, '1', ')'), ')')), '-1');
assert.strictEqual(evalOut('-'.repeat(1024) + '3'), '3');
assert.strictEqual(evalOut('1' + '%'.repeat(8190)), '0');
assert.strictEqual(evalOut(Array(4096).fill('1').join('+')), '4096');
let msg = evalOut(nest('ABS(', 66, '1', ')'));
assert.ok(msg.includes("functions nested more than 65 levels deep (Excel's limit) at character 261") && msg.includes('Move an inner part to another cell'), msg);
msg = evalOut(nest('(', 257, '1', ')'));
assert.ok(msg.includes("parentheses nested more than 256 levels deep (Excel's limit) at character 257"), msg);
msg = evalOut(nest('1+(', 257, '1', ')'));
assert.ok(msg.includes("parentheses nested more than 256 levels deep (Excel's limit) at character 771"), msg);
msg = evalOut('-'.repeat(1025) + '1');
assert.ok(msg.includes("more than 1024 `+` and `-` signs in a row (Excel's limit) at character 1025"), msg);
for (const f of [nest('(', 100000, '1', ')'), nest('ABS(', 100000, '1', ')'), '-'.repeat(100000) + '1', nest('-(', 100000, '1', ')')]) {
  const start = Date.now();
  msg = evalOut(f);
  assert.ok(msg.includes("(Excel's limit)") && !msg.includes('nests too deeply'), msg);
  assert.ok(Date.now() - start < 5000, `${Date.now() - start} ms for ${f.slice(0, 10)}`);
}
assert.strictEqual(evalOut('1' + '%'.repeat(100000)), '0');
// A workbook that holds such a formula loads: the cell gives #NAME? and the
// formula is kept. The file is made by replacing the sheet of a new workbook.
const zlib = require('zlib');
const crcTable = Array.from({ length: 256 }, (_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1; return n >>> 0; });
const crc32 = (b) => { let c = 0xffffffff; for (const x of b) c = crcTable[(c ^ x) & 0xff] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
const unzip = (z) => {
  z = Buffer.from(z);
  const end = z.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  const files = {};
  for (let i = 0, p = z.readUInt32LE(end + 16); i < z.readUInt16LE(end + 10); i++) {
    const name = z.toString('utf8', p + 46, p + 46 + z.readUInt16LE(p + 28));
    const at = z.readUInt32LE(p + 42);
    const start = at + 30 + z.readUInt16LE(at + 26) + z.readUInt16LE(at + 28);
    const data = z.subarray(start, start + z.readUInt32LE(p + 20));
    files[name] = z.readUInt16LE(p + 10) === 8 ? zlib.inflateRawSync(data) : data;
    p += 46 + z.readUInt16LE(p + 28) + z.readUInt16LE(p + 30) + z.readUInt16LE(p + 32);
  }
  return files;
};
const zip = (files) => {
  const local = [], central = [];
  let offset = 0;
  for (const [name, data] of Object.entries(files)) {
    const n = Buffer.from(name);
    const h = Buffer.alloc(30); h.writeUInt32LE(0x04034b50, 0); h.writeUInt16LE(20, 4);
    h.writeUInt32LE(crc32(data), 14); h.writeUInt32LE(data.length, 18); h.writeUInt32LE(data.length, 22); h.writeUInt16LE(n.length, 26);
    const c = Buffer.alloc(46); c.writeUInt32LE(0x02014b50, 0); c.writeUInt16LE(20, 4); c.writeUInt16LE(20, 6);
    h.copy(c, 16, 14, 26); c.writeUInt16LE(n.length, 28); c.writeUInt32LE(offset, 42);
    local.push(h, n, data); central.push(c, n);
    offset += 30 + n.length + data.length;
  }
  const size = central.reduce((s, b) => s + b.length, 0);
  const e = Buffer.alloc(22); e.writeUInt32LE(0x06054b50, 0); e.writeUInt16LE(central.length / 2, 8); e.writeUInt16LE(central.length / 2, 10);
  e.writeUInt32LE(size, 12); e.writeUInt32LE(offset, 16);
  return Buffer.concat([...local, ...central, e]);
};
const deepFormula = nest('(', 100000, 'A1', ')');
const parts = unzip(t.convert(JSON.stringify({ sheets: [{ name: 'S', rows: [[2, '=A1*3']] }] }), { from: 'json', to: 'xlsx' }));
parts['xl/worksheets/sheet1.xml'] = Buffer.from('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>'
  + `<row r="1"><c r="A1"><v>2</v></c><c r="B1"><f>${deepFormula}</f><v>2</v></c><c r="C1"><f>A1*3</f><v>6</v></c></row></sheetData></worksheet>`);
const files = { 'd.xlsx': zip(parts) };
const recalc = t.run(['recalc', 'd.xlsx', '-o', 'e.xlsx'], { files });
assert.strictEqual(recalc.code, 0, recalc.stderr);
assert.ok((recalc.stdout + recalc.stderr).includes('parentheses nested more than 256 levels deep'), recalc.stdout + recalc.stderr);
assert.strictEqual(Buffer.from(t.convert(files['e.xlsx'], { from: 'xlsx', to: 'csv' })).toString().trim(), '2,#NAME?,6');
assert.ok(unzip(files['e.xlsx'])['xl/worksheets/sheet1.xml'].toString().includes(`<f>${deepFormula}</f>`));
// Through the MCP server, the same formula is refused with the message.
const mcpDeep = spawnSync(process.execPath, [path.join(__dirname, 'bin', 'tinyoffice.js'), 'mcp'],
  { input: `${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'office_calc', arguments: { formula: '=' + deepFormula } } })}
`, encoding: 'utf8' });
assert.ok(mcpDeep.stdout.includes('parentheses nested more than 256 levels deep') && mcpDeep.stdout.includes('"isError":true'), mcpDeep.stdout + mcpDeep.stderr);

// If the engine's stack runs out anyway (here: a tiny --stack-size), the
// call fails with a clear error and the next call works.
const tiny = (args, input) => spawnSync(process.execPath, ['--stack-size=64', ...args], { input, encoding: 'utf8' });
const deepCall = '=LET(f,LAMBDA(g,n,IF(n=0,0,1+g(g,n-1))),f(f,120))';
const child = tiny(['-e', `
  const t = require(${JSON.stringify(__dirname)});
  const a = t.run(['eval', ${JSON.stringify(deepCall)}]);
  const b = t.run(['eval', '=1+1']);
  console.log(JSON.stringify([a.code, a.stderr, b.code, b.stdout]));
`]);
const [aCode, aErr, bCode, bOut] = JSON.parse(child.stdout);
assert.strictEqual(aCode, 1, aErr);
assert.ok(aErr.includes('nests too deeply'), aErr);
assert.strictEqual(bCode, 0);
assert.strictEqual(bOut.trim(), '2');
// The MCP server keeps one module: after the failure it answers with a
// JSON-RPC error and carries on with a new one.
const calc = (id, formula) => JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/call', params: { name: 'office_calc', arguments: { formula } } });
// How small a stack the engine itself can start a server on differs between
// platforms and Node versions, so several sizes are tried: a size at which the
// server cannot run at all is skipped, at every other size the second request
// must be answered, and at one size at least the first must have run out of stack.
const heavyCall = '=LET(f,LAMBDA(g,n,IF(n=0,"",TEXTJOIN(",",TRUE,1+(1+(1+(1+(1+(1+(1+(1+n))))))),g(g,n-1)))),LEN(f(f,127)))';
let recovered = 0;
const seen = [];
for (const kb of [64, 96, 128, 160, 192]) {
  const server = spawnSync(process.execPath, [`--stack-size=${kb}`, '--no-liftoff', path.join(__dirname, 'bin', 'tinyoffice.js'), 'mcp'],
    { input: `${calc(1, heavyCall)}\n${calc(2, '=1+1')}\n`, encoding: 'utf8' });
  seen.push(`${kb}: ${server.stdout}${server.stderr}`);
  if (!server.stdout.trim()) continue;
  const replies = server.stdout.trim().split('\n').map((l) => JSON.parse(l));
  assert.strictEqual(replies.length, 2, seen.join('\n'));
  assert.strictEqual(replies[0].id, 1, seen.join('\n'));
  if (replies[0].error) {
    assert.ok(replies[0].error.message.includes('nests too deeply'), seen.join('\n'));
    recovered++;
  }
  assert.ok(replies[1].id === 2 && replies[1].result.content[0].text.trim() === '2', seen.join('\n'));
}
assert.ok(recovered > 0, `the server never ran out of stack:\n${seen.join('\n')}`);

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
