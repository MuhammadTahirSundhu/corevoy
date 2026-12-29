// Puts pictures side by side: node tests/sheet.mjs <out.png> <columns> <width each> a.png b.png ...
import { chromium } from '@playwright/test';
import { readFileSync } from 'node:fs';
const [, , out, cols, w, ...files] = process.argv, b = await chromium.launch({ channel: 'chrome' }), p = await b.newPage({ viewport: { width: cols * w, height: 400 } });
await p.setContent(`<body style="margin:0;display:grid;grid-template-columns:repeat(${cols},1fr);gap:4px;background:#888">${files.map((f) => `<img style="width:100%;display:block" src="data:image/png;base64,${readFileSync(f, 'base64')}">`).join('')}`);
await p.screenshot({ path: out, fullPage: true }); await b.close();
