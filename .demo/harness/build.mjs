import { readFileSync, writeFileSync, copyFileSync } from 'node:fs';
const html = readFileSync('src/renderer/index.html', 'utf8');
const marker = '<script type="module" src="js/app.js"></script>';
if (!html.includes(marker)) throw new Error('entry script not found');
const out = html.replace(marker, '  <script src="__harness_stub.js"></script>\n  ' + marker);
writeFileSync('src/renderer/__harness.html', out);
copyFileSync('.demo/harness/stub.js', 'src/renderer/__harness_stub.js');
console.log('harness built');
