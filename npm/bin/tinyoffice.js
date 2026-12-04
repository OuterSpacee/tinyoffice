#!/usr/bin/env node
'use strict';
const tinyoffice = require('..');

const args = process.argv.slice(2);
if (args[0] === 'mcp') {
  tinyoffice.serveMcp();
} else {
  process.exitCode = tinyoffice.run(args, { inherit: true }).code;
}
