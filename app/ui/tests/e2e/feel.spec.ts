import { expect, test } from '@playwright/test';
import { calls, openApp, show } from './help';

test('tooltips: 450 ms with the mouse, with the keyboard, Escape closes only them', async ({ page }) => {
  await openApp(page, '');
  const tip = page.locator('#tip'), details = page.getByRole('button', { name: /^Details of .*Studio PC/ });
  // Measured by the clock of the page, so a busy PC cannot make the test look too early or too late.
  await page.evaluate(() => { const w = window as unknown as { shown: number }; let from = 0; document.addEventListener('pointerover', (e) => { if ((e.target as Element).closest('[data-tip]') && !from) from = performance.now(); }, true); document.querySelector('#tip')!.addEventListener('beforetoggle', () => { w.shown ||= performance.now() - from; }); });
  await details.hover(); await expect(tip).toBeVisible(); expect(await page.evaluate(() => (window as unknown as { shown: number }).shown)).toBeGreaterThan(430); expect((await tip.textContent())?.length).toBeGreaterThan(10);
  await page.keyboard.press('Escape'); await expect(tip).toBeHidden();
  await details.click(); await page.mouse.move(2, 400); const dialog = page.locator('dialog[open]'); await expect(dialog).toBeVisible(); await expect(tip).toBeHidden();
  await page.keyboard.press('Tab'); await expect(tip).toBeVisible();
  await page.keyboard.press('Escape'); await expect(tip).toBeHidden(); await expect(dialog).toBeVisible();
  await page.keyboard.press('Escape'); await expect(dialog).toHaveCount(0); await expect(details).toBeFocused();
});
test('keyboard only: walk, start a job, look at it, stop it', async ({ page }) => {
  await openApp(page, 'bare=1&mode=borrow');
  await page.evaluate(() => { const v = window.__mock.state; v.projects.push({ id: 'k', name: 'Keys', path: 'C:\\k', tool: 'claude', test_command: 'npm test', copy_env: false, has_env: false, size_mb: 1, files: 1, copies: [], week_cpu_secs: [0, 0, 0, 0, 0, 0, 0], last_run: null, conflicts: 0 }); window.__mock.push(); });
  const to = async (text: RegExp) => { for (let i = 0; i < 60; i++) { await page.keyboard.press('Tab'); if (text.test(await page.evaluate(() => { const e = document.activeElement; return e?.getAttribute('aria-label') ?? e?.textContent ?? ''; }))) return; } throw new Error(`not reached: ${text}`); };
  await to(/^Tests/);
  expect(await page.evaluate(() => getComputedStyle(document.activeElement!).outlineStyle)).not.toBe('none');
  await page.keyboard.press('Enter'); await expect(page.locator('dialog[open]')).toContainText('Do you trust'); await to(/^Yes/);
  await page.keyboard.press('Enter'); await expect.poll(() => calls(page)).toContain('start_job');
  await to(/^Open Keys tests/); await page.keyboard.press('Enter'); await expect(page.locator('dialog[open]')).toBeVisible();
  for (let i = 0; i < 12; i++) { await page.keyboard.press('Tab'); expect(await page.evaluate(() => !document.activeElement || document.activeElement === document.body || !!document.activeElement.closest('dialog'))).toBe(true); }
  await to(/^Stop/); await page.keyboard.press('Enter'); await expect.poll(() => calls(page)).toContain('stop_job');
});
test('number keys start jobs, but never while someone types', async ({ page }) => {
  await openApp(page, ''); await page.keyboard.press('3'); await expect.poll(() => calls(page)).toContain('start_job');
  const n = (await calls(page)).length; await show(page, { d: 'join' }); await page.keyboard.type('123'); expect((await calls(page)).filter((m) => m === 'start_job')).toHaveLength(1); expect(n).toBeGreaterThan(0);
});
test('reduced motion: nothing moves', async ({ browser }) => {
  const page = await browser.newPage({ reducedMotion: 'reduce' }); await openApp(page, 'mode=both');
  for (const s of ['get', 'jobs', 'give', 'people']) { await page.goto(`${page.url().split('#')[0]}#${s}`); await page.waitForTimeout(300); expect(await page.evaluate(() => document.getAnimations().filter((a) => a.playState === 'running').map((a) => (a as CSSAnimation).animationName ?? 'transition'))).toEqual([]); }
  await page.close();
});
test('colours follow Windows and the choice', async ({ browser }) => {
  const page = await browser.newPage({ colorScheme: 'dark' }), ink = () => page.evaluate(() => getComputedStyle(document.body).color); await openApp(page, 'theme=system', 'settings');
  const dark = await ink(); await page.getByRole('button', { name: 'Light', exact: true }).click(); await expect.poll(ink).not.toBe(dark); await page.getByRole('button', { name: 'Like Windows' }).click(); await expect.poll(ink).toBe(dark); await page.close();
});
test('a number that changes every second draws only the meters again', async ({ page }) => {
  // The memory rings in the stream are meters too: they move in steps of a quarter GB.
  await openApp(page, 'mode=lend', 'give'); await page.waitForTimeout(1500);
  const changed = await page.evaluate(() => new Promise<string[]>((done) => { const seen = new Set<string>(), o = new MutationObserver((l) => l.forEach((m) => { const e = m.target instanceof Element ? m.target : m.target.parentElement; if (e?.closest('.stream svg circle, .stream svg path')) return; seen.add(e?.closest('nav, .job, .mini, .minute, .dialbox, .top, .rules, .list, #tip')?.className.toString() || e?.closest('nav')?.tagName || '?'); })); o.observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true }); setTimeout(() => { o.disconnect(); done([...seen]); }, 2300); }));
  expect(changed.filter((c) => !/mini|minute|dialbox/.test(c))).toEqual([]);
});
test('Get power hardly ever lays out the page again', async ({ page, context }) => {
  // Counts work and not frames, so other programs on the PC do not change the result much.
  // The numbers of the mock are random: 8 to 27 were measured. An animation that lays out every frame gives about 60.
  await openApp(page, 'mode=both'); await page.waitForTimeout(2500);
  const s = await context.newCDPSession(page); await s.send('Performance.enable');
  const layouts = async () => (await s.send('Performance.getMetrics')).metrics.find((m) => m.name === 'LayoutCount')?.value ?? NaN;
  const before = await layouts(); await page.waitForTimeout(4000); const n = ((await layouts()) - before) / 4;
  console.log('layouts per second on Get power', n); expect(n).toBeLessThan(40);
});
test('Get power is smooth', async ({ page }) => {
  await openApp(page, 'mode=both'); await page.waitForTimeout(2500);
  const f = await page.evaluate(() => new Promise<{ fps: number; slow: number; long: number }>((done) => { const t: number[] = []; let long = 0; new PerformanceObserver((l) => { long += l.getEntries().length; }).observe({ type: 'longtask' }); const go = (n: number) => { t.push(n); if (n - t[0]! < 4000) requestAnimationFrame(go); else { const d = t.slice(1).map((x, i) => x - t[i]!); done({ fps: Math.round((d.length / (n - t[0]!)) * 1000), slow: d.filter((x) => x > 34).length, long }); } }; requestAnimationFrame(go); }));
  console.log('frames on Get power', f); expect(f.fps).toBeGreaterThan(50);
});
