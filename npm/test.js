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

// If the engine's stack runs out anyway (here: a tiny --stack-size), the
// call fails with a clear error and the next call works.
const { spawnSync } = require('child_process');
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
