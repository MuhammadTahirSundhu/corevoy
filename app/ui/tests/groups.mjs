// node tests/groups.mjs <out folder> [port]: pictures with 10 groups, dark theme and small windows; says what is cut off.
import { chromium } from '@playwright/test';
const [, , out, port = '5318'] = process.argv, b = await chromium.launch({ channel: 'chrome' });
await Promise.all([['g-dark', 'mode=both&theme=dark#people', 1366, 728], ['g-get-small', 'mode=both&theme=light#get', 1120, 640], ['g-give-dark', 'mode=lend&theme=dark#give', 1120, 640], ['g-get-dark', 'many&mode=both&theme=dark#get', 1366, 728]].map(async ([n, u, width, height]) => {
  const p = await b.newPage({ viewport: { width, height } }); p.on('pageerror', (e) => console.log(n, e.message));
  await p.addInitScript(() => localStorage.setItem('corevoy', JSON.stringify({ setupDone: true })));
  await p.goto(`http://127.0.0.1:${port}/?${u}`); await p.waitForFunction(() => window.__mock, null, { timeout: 20000 }); await p.waitForTimeout(500);
  await p.evaluate(() => { const v = window.__mock.state, g = v.groups[0]; ['Office', 'Family', 'Uni project', 'Room', 'Clients 2026 with a long name', 'Lab', 'Friends', 'Night renders', 'Test PCs'].forEach((name, i) => v.groups.push({ ...g, id: 'x' + i, name })); window.__mock.push(); });
  await p.waitForTimeout(900);
  console.log(n, await p.evaluate(() => [document.documentElement.scrollHeight - innerHeight, ...[...document.querySelectorAll('.card, .card .rows, .body')].filter((e) => e.scrollHeight > e.clientHeight + 2).map((e) => `${e.className} +${e.scrollHeight - e.clientHeight}`)].join('; ')));
  await p.screenshot({ path: `${out}/${n}.png` });
}));
await b.close();
