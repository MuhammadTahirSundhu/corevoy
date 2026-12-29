import type { Page } from '@playwright/test';
import type { Dialog } from '../../src/state/app';
import type { StateView } from '../../src/api/types';

declare global {
  interface Window {
    __calls: { method: string; params: unknown }[];
    __mock: { state: StateView; push(): void; note(t: string, good?: boolean): void; link(l: string): void; end(id: string): void; line(open: boolean): void; slow(on: boolean): void };
    __ui: { open(d: Dialog): void; set(p: object): void; get(): { dialog: Dialog | null; screen: string } };
  }
}
export const memory = { setupDone: true, commands: {} };
/** Opens the window with a made-up background program. Errors of the page are collected. */
export async function openApp(page: Page, query: string, screen = 'get', mem: object | null = memory): Promise<string[]> {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => { if (m.type() === 'error' || m.type() === 'warning') errors.push(m.text()); });
  page.on('request', (r) => { if (!/^(http:\/\/127\.0\.0\.1:5318|data:|blob:)/.test(r.url())) errors.push(`remote request ${r.url()}`); });
  if (mem) await page.addInitScript((m) => { if (!localStorage.getItem('corevoy')) localStorage.setItem('corevoy', m); }, JSON.stringify(mem));
  await page.goto(`/?${query}#${screen}`);
  await page.locator('nav').waitFor();
  return errors;
}
export const show = (page: Page, d: unknown) => page.evaluate((x) => window.__ui.open(x as Dialog), d);
export const calls = (page: Page) => page.evaluate(() => window.__calls.map((c) => c.method));
export const last = (page: Page, method: string) => page.evaluate((m) => window.__calls.filter((c) => c.method === m).pop()?.params, method);

/** Looks for text that is cut, things outside the window, unnamed or unexplained buttons, and weak contrast. */
export const inspect = (page: Page) => page.evaluate(() => {
  const bad: string[] = [], dialog = document.querySelector('dialog[open]'), root = dialog ?? document.body;
  const name = (e: Element) => `${e.tagName.toLowerCase()}.${typeof e.className === 'string' ? e.className : ''} "${(e.textContent ?? '').trim().slice(0, 40)}"`;
  if (document.documentElement.scrollHeight > innerHeight || document.documentElement.scrollWidth > innerWidth) bad.push('the page scrolls');
  if (dialog && dialog.scrollHeight > dialog.clientHeight + 1) bad.push(`the dialog scrolls, ${dialog.scrollHeight} > ${dialog.clientHeight}`);
  // Names given by people may be shortened with dots; the whole text is in the tooltip or in the details.
  const free = '.cut, .out, .term, .pc, .nm, .ev5, .tr, .jb, .meid, .tln, .now span, .who, .prj span, .prow, .gi, nav small, .pick, code';
  for (const e of root.querySelectorAll('*')) {
    // The glow of a live dot and the moving line are pictures without text.
    if (e.matches('.beat, .wave') || e.closest('svg') || e.closest('.term') || !(e instanceof HTMLElement) || !e.checkVisibility()) continue;
    const s = getComputedStyle(e), r = e.getBoundingClientRect();
    if (r.width && (r.right > innerWidth + 1 || r.bottom > innerHeight + 1 || r.left < -1 || r.top < -1) && !e.closest('#toast, #tip')) bad.push(`outside the window: ${name(e)}`);
    if (s.overflowX !== 'visible' && e.scrollWidth > e.clientWidth + 1 && !e.closest(free) && e.clientWidth > 1) bad.push(`cut text: ${name(e)}`);
    if (s.overflowY === 'hidden' && e.scrollHeight > e.clientHeight + 3 && !e.closest('.fit, .glist, .out, code, .st3, .bar') && e.clientHeight > 1) bad.push(`cut below ${e.scrollHeight} > ${e.clientHeight}: ${name(e)}`);
    if (s.overflowX === 'visible' && e.childElementCount === 0 && e.scrollWidth > e.clientWidth + 2 && s.display !== 'inline' && e.clientWidth > 0) bad.push(`wider than its box: ${name(e)}`);
  }
  for (const b of root.querySelectorAll('button, [role=button], input, select')) {
    if (!b.checkVisibility() || b.closest('.term')) continue;
    const label = b.getAttribute('aria-label') || b.textContent?.trim() || (b as HTMLInputElement).labels?.[0]?.textContent;
    if (!label) bad.push(`no name: ${b.outerHTML.slice(0, 90)}`);
    if (b.matches('button, [role=button], select, input[type=range]') && !b.getAttribute('data-tip')) bad.push(`no tooltip: ${name(b)}`);
  }
  return [...new Set(bad)];
});
/** Contrast of all visible text against the solid colours behind it. White letters on a drawn blue circle are left out: 5.5 to 1. */
export const contrast = (page: Page) => page.evaluate(() => {
  const cv = document.createElement('canvas'); cv.width = cv.height = 1;
  const c = cv.getContext('2d', { willReadFrequently: true })!, bad: string[] = [], root = document.querySelector('dialog[open]') ?? document.body;
  const rgba = (s: string) => { c.clearRect(0, 0, 1, 1); c.fillStyle = s; c.fillRect(0, 0, 1, 1); const d = c.getImageData(0, 0, 1, 1).data; return [d[0]!, d[1]!, d[2]!, d[3]! / 255] as const; };
  const over = (f: readonly number[], b: readonly number[]) => [0, 1, 2].map((i) => f[i]! * f[3]! + b[i]! * (1 - f[3]!));
  const lum = (x: number[]) => { const [r, g, b] = x.map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }) as [number, number, number]; return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    const e = n.parentElement;
    if (!n.textContent?.trim() || !e?.checkVisibility() || e.closest('.term, button:disabled, option, title, [fill="#fff"], [opacity], .off, .dim')) continue;
    const s = getComputedStyle(e), svg = !!e.closest('svg'), chain: Element[] = [];
    for (let p: Element | null = e; p; p = p.parentElement) chain.push(p);
    let back: number[] = rgba(getComputedStyle(document.body).backgroundColor).slice(0, 3), skip = false;
    for (const p of chain.reverse()) { const q = getComputedStyle(p); if (q.backgroundImage.includes('gradient') && p.id !== 'root') skip = p !== e || !p.matches('.go'); if (q.backgroundImage.includes('rgb(36, 88, 230)')) back = [12, 116, 171]; else back = over(rgba(q.backgroundColor), back); }
    const color = over(rgba(svg ? s.fill : s.color), back), a = lum(color), b = lum(back), ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05), need = parseFloat(s.fontSize) >= 24 ? 3 : 4.5;
    if (!skip && ratio < need) bad.push(`${ratio.toFixed(2)} ${e.tagName}.${e.className} "${n.textContent.trim().slice(0, 30)}"`);
  }
  return [...new Set(bad)];
});
