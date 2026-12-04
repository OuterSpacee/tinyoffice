# tinyoffice (npm)

Read, create, edit and render Word, Excel and PowerPoint files from Node.js, with a spreadsheet formula engine. This package is the [tinyoffice](https://github.com/OuterSpacee/tinyoffice) engine compiled to one WebAssembly module, with no native dependencies and no office suite.

```sh
npx tinyoffice convert report.md report.docx
npx tinyoffice convert report.docx report.pdf
npx tinyoffice recalc model.xlsx -o model.xlsx --in-place
npx tinyoffice spec          # the full command reference
npx tinyoffice mcp           # MCP server on stdio
```

```js
const fs = require('fs');
const tinyoffice = require('tinyoffice');

// In memory: bytes in, bytes out.
const pdf = tinyoffice.convert(fs.readFileSync('report.docx'), { from: 'docx', to: 'pdf' });
fs.writeFileSync('report.pdf', pdf);

// Any command line, on disk.
const { code, stdout } = tinyoffice.run(['get', 'model.xlsx', 'Summary!A1:D10', '--json']);

// Any command line, on an in-memory file map.
const files = { 'data.csv': 'region,sales\nNorth,120\nSouth,80\n' };
tinyoffice.run(['chart', 'data.csv', 'chart.svg', '--title', 'Sales'], { files });
fs.writeFileSync('chart.svg', files['chart.svg']);
```

Text outside the standard PDF fonts (Greek, Cyrillic, CJK, symbols) is drawn with system fonts found on disk; in memory mode there are none, so such characters are drawn as `?` and reported as a warning.

Apache-2.0 licence; see LICENSE and NOTICE.
