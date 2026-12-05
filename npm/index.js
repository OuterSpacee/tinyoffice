'use strict';
// tinyoffice for Node.js: the same engine as the native binary, compiled to
// WebAssembly. Files come from the disk, or from an in-memory map.

const fs = require('fs');
const path = require('path');

const WASM_PATH = path.join(__dirname, 'tinyoffice.wasm');
let compiled = null;

function module_() {
  if (!compiled) compiled = new WebAssembly.Module(fs.readFileSync(WASM_PATH));
  return compiled;
}

function fontDirs() {
  const out = [];
  const sep = process.platform === 'win32' ? ';' : ':';
  for (const p of (process.env.TINYOFFICE_FONTS || '').split(sep)) {
    if (p && isDir(p)) out.push(p);
  }
  const roots = [];
  if (process.platform === 'win32') {
    roots.push(path.join(process.env.WINDIR || 'C:\\Windows', 'Fonts'));
    if (process.env.LOCALAPPDATA) roots.push(path.join(process.env.LOCALAPPDATA, 'Microsoft', 'Windows', 'Fonts'));
  } else if (process.platform === 'darwin') {
    roots.push('/System/Library/Fonts', '/System/Library/Fonts/Supplemental', '/Library/Fonts');
    if (process.env.HOME) roots.push(path.join(process.env.HOME, 'Library', 'Fonts'));
  } else {
    roots.push('/usr/share/fonts', '/usr/local/share/fonts');
    if (process.env.HOME) roots.push(path.join(process.env.HOME, '.local', 'share', 'fonts'), path.join(process.env.HOME, '.fonts'));
  }
  const walk = (dir, depth) => {
    if (!isDir(dir)) return;
    out.push(dir);
    if (depth === 0) return;
    let entries = [];
    try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch (_) { return; }
    for (const e of entries.filter((e) => e.isDirectory()).map((e) => e.name).sort()) walk(path.join(dir, e), depth - 1);
  };
  for (const r of roots) walk(r, process.platform === 'win32' ? 0 : 3);
  return out;
}

function isDir(p) {
  try { return fs.statSync(p).isDirectory(); } catch (_) { return false; }
}

function bytes(x) {
  if (x == null) return null;
  if (typeof x === 'string') return Buffer.from(x, 'utf8');
  if (x instanceof Uint8Array) return x;
  if (x instanceof ArrayBuffer) return new Uint8Array(x);
  throw new TypeError('file contents must be a string, Uint8Array or ArrayBuffer');
}

// File access on the real disk. Writes go to a temporary file first and
// are renamed into place, so a failure never leaves a partial file.
function diskIO(stdio) {
  return {
    read(p) {
      if (p === '-') { try { return fs.readFileSync(0); } catch (_) { return null; } }
      try { return fs.readFileSync(p); } catch (_) { return null; }
    },
    write(p, data) {
      if (p === '-') { stdio.out(data); return; }
      const dir = path.dirname(p);
      const tmp = path.join(dir, `.${path.basename(p)}.${process.pid}.tmp`);
      try {
        fs.writeFileSync(tmp, data);
        fs.renameSync(tmp, p);
      } catch (e) {
        try { fs.unlinkSync(tmp); } catch (_) { /* nothing to clean up */ }
        throw e;
      }
    },
    exists(p) { return fs.existsSync(p); },
    fontDirs,
  };
}

// File access in memory: `files` maps names to contents; written files are
// added to the same map.
function memoryIO(files, stdin, stdio) {
  return {
    read(p) { return p === '-' ? bytes(stdin) : bytes(files[p]); },
    write(p, data) { if (p === '-') stdio.out(data); else files[p] = data; },
    exists(p) { return Object.prototype.hasOwnProperty.call(files, p); },
    fontDirs: () => [],
  };
}

// Why a call into the module threw. The engine's own call stack running out
// is the one expected case: formulas that nest very deeply.
function failure(e) {
  if (e instanceof RangeError) {
    return 'the calculation nests too deeply for the stack of the JavaScript engine '
      + '(start Node.js with a larger --stack-size to allow more)';
  }
  return `the WebAssembly module failed: ${e && e.message ? e.message : e}`;
}

function instantiate(io, stdio, now) {
  let inst = null;
  let memory = null;
  let stash = null;
  const dec = new TextDecoder();
  const view = () => new Uint8Array(memory.buffer);
  const str = (p, l) => dec.decode(new Uint8Array(memory.buffer, p, l));
  const prepare = (b) => { stash = b; return b.length; };
  const imports = {
    tinyoffice: {
      js_read(p, l) {
        const d = io.read(str(p, l));
        return d == null ? -1 : prepare(d);
      },
      js_take(dst) { view().set(stash, dst); stash = null; },
      js_write(p, l, d, dl) {
        try { io.write(str(p, l), new Uint8Array(memory.buffer, d, dl).slice()); return 0; } catch (_) { return 1; }
      },
      js_exists(p, l) { return io.exists(str(p, l)) ? 1 : 0; },
      js_print(p, l, toErr) {
        const b = new Uint8Array(memory.buffer, p, l).slice();
        if (toErr === 1) stdio.err(b); else stdio.out(b);
      },
      js_now() { return now != null ? now : Date.now() / 86400000 + 25569; },
      js_font_dirs() { return prepare(Buffer.from(io.fontDirs().join('\n'), 'utf8')); },
    },
  };
  // Returns { value } or { error }. When the module throws, its stack
  // pointer and heap are left as they were at that moment, so the instance
  // is dropped and the next call starts with a new one.
  const call = (fn, text) => {
    if (!inst) {
      inst = new WebAssembly.Instance(module_(), imports);
      memory = inst.exports.memory;
    }
    const b = Buffer.from(text, 'utf8');
    try {
      const p = inst.exports.alloc(b.length);
      new Uint8Array(memory.buffer).set(b, p);
      const value = inst.exports[fn](p, b.length);
      inst.exports.dealloc(p);
      return { value };
    } catch (e) {
      inst = null;
      memory = null;
      stash = null;
      return { error: failure(e) };
    }
  };
  return {
    run(args) {
      const r = call('run', JSON.stringify(args));
      if (r.error == null) return r.value;
      stdio.err(Buffer.from(`error: ${r.error}\n`, 'utf8'));
      return 1;
    },
    mcp(line) {
      const r = call('mcp', line);
      if (r.error == null) return r.value;
      let id = null;
      try { id = JSON.parse(line).id; } catch (_) { /* not JSON: no id to answer */ }
      if (id === undefined || id === null) return 0;
      stdio.out(Buffer.from(JSON.stringify({ jsonrpc: '2.0', id, error: { code: -32603, message: r.error } }) + '\n', 'utf8'));
      return 1;
    },
  };
}

function collector() {
  const out = [];
  const err = [];
  return {
    stdio: { out: (b) => out.push(Buffer.from(b)), err: (b) => err.push(Buffer.from(b)) },
    stdout: () => Buffer.concat(out),
    stderr: () => Buffer.concat(err).toString('utf8'),
  };
}

/**
 * Run a tinyoffice command line, e.g. run(['convert', 'a.docx', 'a.pdf']).
 * options.files: {name: contents} to work in memory instead of on disk
 *   (files written by the command are added to it).
 * options.stdin: contents for the input path '-'.
 * options.now: spreadsheet serial for NOW()/TODAY().
 * options.inherit: write output straight to this process's stdout/stderr.
 * Returns {code, stdout (string), stdoutBytes, stderr, files}.
 */
function run(args, options = {}) {
  const c = collector();
  const stdio = options.inherit
    ? { out: (b) => fs.writeSync(1, b), err: (b) => fs.writeSync(2, b) }
    : c.stdio;
  const io = options.files ? memoryIO(options.files, options.stdin, stdio) : diskIO(stdio);
  const code = instantiate(io, stdio, options.now).run(args.map(String));
  const out = c.stdout();
  return { code, stdout: out.toString('utf8'), stdoutBytes: out, stderr: c.stderr(), files: options.files };
}

/**
 * Convert document bytes in memory, e.g.
 *   convert(fs.readFileSync('report.docx'), { from: 'docx', to: 'pdf' })
 * Extra options become flags: { sheet: 'Data', page: 'Letter', landscape: true }.
 * For PNG/SVG of several pages, only the first page is returned unless
 * `pages` selects one. Returns a Uint8Array; throws on failure.
 */
function convert(input, { from, to, ...flags } = {}) {
  if (!from || !to) throw new TypeError('convert needs { from, to } formats, e.g. { from: "docx", to: "pdf" }');
  const inName = `input.${from.replace(/^\./, '')}`;
  const outName = `output.${to.replace(/^\./, '')}`;
  const files = { [inName]: bytes(input) };
  const args = ['convert', inName, outName];
  for (const [k, v] of Object.entries(flags)) {
    if (v === true) args.push(`--${k}`);
    else if (v !== false && v != null) args.push(`--${k}`, String(v));
  }
  const r = run(args, { files });
  if (r.code !== 0) throw new Error(r.stderr.trim() || `tinyoffice exited with ${r.code}`);
  return files[outName];
}

/** Serve MCP over this process's stdin/stdout (newline-delimited JSON-RPC). */
function serveMcp() {
  const stdio = { out: (b) => fs.writeSync(1, b), err: (b) => fs.writeSync(2, b) };
  const engine = instantiate(diskIO(stdio), stdio, null);
  const rl = require('readline').createInterface({ input: process.stdin, terminal: false });
  rl.on('line', (line) => { if (line.trim()) engine.mcp(line); });
}

const version = require('./package.json').version;

module.exports = { run, convert, serveMcp, version };
