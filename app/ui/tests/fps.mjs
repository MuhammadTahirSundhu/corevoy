// Frames per second of Live beside an empty page, so load from other programs shows. Needs the preview server.
// node tests/fps.mjs [css selector to hide]...
import { chromium } from '@playwright/test';
const b = await chromium.launch({ channel: 'chrome' });
const mem = JSON.stringify({ setupDone: true, commands: {} });
for (const hide of [null, '', ...process.argv.slice(2)]) {
  const c = await b.newContext({ viewport: { width: 1366, height: 768 }, bypassCSP: true, baseURL: 'http://127.0.0.1:5318' }), p = await c.newPage();
  if (hide === null) await p.goto('about:blank');
  else {
    await p.addInitScript((m) => localStorage.setItem('corevoy', m), mem);
    await p.goto('/?mode=both#get');
    if (hide) await p.addStyleTag({ content: `${hide} { animation: none !important; transition: none !important; }` });
  }
  await p.waitForTimeout(2500);
  const s = await c.newCDPSession(p); await s.send('Performance.enable');
  const get = async () => Object.fromEntries((await s.send('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
  const a = await get();
  const n = await p.evaluate(() => new Promise((ok) => { let n = 0; const t = performance.now(); const go = () => { n++; if (performance.now() - t < 4000) requestAnimationFrame(go); else ok(Math.round(n / 4)); }; requestAnimationFrame(go); }));
  const z = await get(), ms = (k) => Math.round(((z[k] - a[k]) * 1000) / 4);
  console.log(hide === null ? 'empty page' : `Live, off: ${hide || 'nothing'}`, '|', n, 'fps | ms per second: all', ms('TaskDuration'), 'layout', ms('LayoutDuration'), 'style', ms('RecalcStyleDuration'));
  await c.close();
}
await b.close();
