// node tests/shot.mjs <out folder> <width>x<height> name=query#screen[!dialog json] ...
import { chromium } from '@playwright/test';
const [, , out, size, ...jobs] = process.argv, [width, height] = size.split('x').map(Number);
const b = await chromium.launch({ channel: 'chrome' });
// Four pages at the same time.
const next = async () => { for (let j; (j = jobs.shift());) {
  const [, name, rest] = j.match(/^([^=]+)=(.*)$/s), [url, dlg] = rest.split('!');
  const p = await b.newPage({ viewport: { width, height } });
  p.on('pageerror', (e) => console.log(name, 'ERROR', e.message)); p.on('console', (m) => m.type() === 'error' && console.log(name, m.text()));
  await p.addInitScript(() => localStorage.setItem('corevoy', JSON.stringify({ setupDone: true })));
  await p.goto(`http://127.0.0.1:5318/?${url}`); await p.waitForTimeout(2600);
  if (dlg) { await p.evaluate((d) => window.__ui.open(JSON.parse(d)), dlg); await p.waitForTimeout(700); }
  await p.screenshot({ path: `${out}/${name}.png` }); await p.close();
} };
await Promise.all([1, 2, 3, 4].map(next));
await b.close();
