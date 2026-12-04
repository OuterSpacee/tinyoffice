'use strict';
// Builds the WebAssembly module and copies it next to index.js.
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
execFileSync('cargo', ['build', '--release', '--target', 'wasm32-unknown-unknown', '-p', 'tinyoffice-wasm'], { cwd: root, stdio: 'inherit' });
const src = path.join(root, 'target', 'wasm32-unknown-unknown', 'release', 'tinyoffice_wasm.wasm');
fs.copyFileSync(src, path.join(__dirname, 'tinyoffice.wasm'));
fs.copyFileSync(path.join(root, 'LICENSE'), path.join(__dirname, 'LICENSE'));
fs.copyFileSync(path.join(root, 'NOTICE'), path.join(__dirname, 'NOTICE'));
console.log(`tinyoffice.wasm: ${fs.statSync(src).size} bytes`);
