// The real window and the real background program, connected by the real pipe.
// Needs target/debug/corevoy.exe (tauri build --debug --no-bundle) and target/debug/corevoy-service.exe.
// Uses its own instance name and a temporary folder. Never turns on lending and never installs anything.
import { chromium } from '@playwright/test';
import { spawn, execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

// COREVOY_BIN: another folder with the two programs, such as the installed one.
const bin = process.env.COREVOY_BIN ?? join(import.meta.dirname, '../../../target/debug'), name = `w${process.pid}`, port = 9333, shots = process.argv[2];
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
let good = 0, bad = 0;
const check = (what, ok, more = '') => { if (ok) good++; else bad++; console.log(ok ? 'ok  ' : 'FAIL', what, ok ? '' : more); };
const until = async (f, ms = 20_000) => { const end = Date.now() + ms; for (;;) { try { const v = await f(); if (v) return v; } catch { /* not yet */ } if (Date.now() > end) return null; await wait(250); } };
for (const f of ['corevoy.exe', 'corevoy-service.exe']) if (!existsSync(join(bin, f))) { console.log(`${f} is not built yet`); process.exit(2); }
const dir = mkdtempSync(join(tmpdir(), 'corevoy-window-'));
// A copy, so a build of the other parts is never blocked by the running file.
copyFileSync(join(bin, 'corevoy-service.exe'), join(dir, 'corevoy-service.exe'));
const service = () => spawn(join(dir, 'corevoy-service.exe'), ['--instance', name, '--data-dir', join(dir, 'data'), '--no-discovery', '--bind', '127.0.0.1:0'], { stdio: 'inherit' });
let daemon = service();
const win = spawn(join(bin, 'corevoy.exe'), ['--instance', name, '--no-start'], { stdio: 'inherit', env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`, WEBVIEW2_USER_DATA_FOLDER: join(dir, 'web') } });
let browser;
try {
  browser = await until(() => chromium.connectOverCDP(`http://127.0.0.1:${port}`), 60_000);
  if (!browser) throw new Error('the window did not open');
  const page = await until(() => browser.contexts()[0]?.pages()[0]), errors = [];
  page.setDefaultTimeout(15_000);
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => { if (['error', 'warning'].includes(m.type())) errors.push(m.text()); });
  const invoke = (cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a).then((v) => ({ v }), (e) => ({ e })), [cmd, args]);
  const state = async () => (await invoke('call', { method: 'get_state', params: null })).v;
  const shot = async (n) => { if (shots) await page.screenshot({ path: join(shots, `real-${n}.png`) }); };

  check('the page is the one in the program', await until(() => /^https?:\/\/tauri\.localhost/.test(page.url())), page.url());
  check('the first start opens the setup', await until(() => page.locator('dialog[open]').count()));
  await shot('setup');
  const s = await until(state);
  check('the state arrives over the pipe', s?.me && s?.version, JSON.stringify(s)?.slice(0, 200));
  await page.evaluate(() => { localStorage.setItem('corevoy', JSON.stringify({ setupDone: true, commands: {} })); location.reload(); });
  await until(() => page.locator('nav').isVisible());
  for (const x of ['get', 'give', 'people', 'history', 'settings', 'jobs', 'projects']) {
    await page.evaluate((h) => { location.hash = h; }, x); await wait(700); await shot(x);
    const over = await page.evaluate(() => document.documentElement.scrollHeight > innerHeight || document.documentElement.scrollWidth > innerWidth);
    const cut = await page.evaluate(() => [...document.querySelectorAll('.mx small, .mx b, .bar, h1, h2, button')].filter((e) => e.checkVisibility() && getComputedStyle(e).overflowX !== 'visible' && e.scrollWidth > e.clientWidth + 1 && !e.matches('.bar')).map((e) => e.textContent));
    check(`${x} shows its text in full`, cut.length === 0, cut.join(' | '));
    check(`${x} opens and does not scroll`, !over && (await page.locator('.body').count()) > 0);
  }
  await page.locator('nav a[href="#give"]').click();
  await page.getByRole('button', { name: 'This PC in numbers' }).click();
  const facts = () => page.locator('dialog.d-pc [role="group"][aria-label]').evaluateAll((l) => l.map((e) => e.getAttribute('aria-label')));
  check('real numbers of this PC are shown', await until(async () => { const l = await facts(); return l.length > 3 && l.some((x) => /[1-9][\d.]* (GB|%|threads|GHz)/.test(x)); }, 8000), JSON.stringify(await facts())); await shot('this-pc'); console.log('     ', (await facts()).join(' | '));
  await page.locator('dialog.d-pc').getByRole('button', { name: 'Close' }).first().click();

  const made = await invoke('call', { method: 'create_group', params: { name: 'Window test', personal: false } });
  check('a group can be made', made.v, JSON.stringify(made));
  await page.locator('nav a[href="#people"]').click();
  check('and the window shows it', await until(() => page.getByText('Window test').first().isVisible())); await shot('team-group');
  check('a method that does not exist is refused', (await invoke('call', { method: 'run_anything', params: null })).e);
  check('wrong values are refused', (await invoke('call', { method: 'set_roles', params: { borrow: 'yes' } })).e);
  const none = await invoke('call', { method: 'review_files', params: { job: '00000000-0000-0000-0000-000000000000', paths: [], accept: false } });
  check('answering many files at once is known to the background program', none.e?.code === 'bad_input', JSON.stringify(none));
  check('other Tauri commands are refused', (await invoke('plugin:dialog|open', { options: {} })).e && (await invoke('plugin:window|create', {})).e);
  check('the policy stops requests to other addresses', await page.evaluate(() => fetch('http://127.0.0.1:9/').then(() => false, () => true)) && errors.some((e) => /Content Security Policy/.test(e)));
  errors.splice(0, errors.length, ...errors.filter((e) => !/127\.0\.0\.1:9\b|Content Security Policy/.test(e)));

  daemon.kill(); await wait(3000); await shot('lost');
  check('a stopped background program is noticed', (await invoke('line_open')).v === false);
  daemon = service();
  check('the window connects again by itself', await until(async () => (await invoke('line_open')).v === true && (await state())?.groups?.length === 1, 30_000));
  check('no errors in the page', errors.length === 0, errors.join(' | '));

  const ps = (c) => execFileSync('powershell', ['-NoProfile', '-Command', `$p = Get-Process -Id ${win.pid}; ${c}`]).toString().trim();
  // All windows of the program that a person can see: visible and larger than the untitled 14x14 helper window of the window library.
  const seen = () => ps(`Add-Type 'using System; using System.Text; using System.Runtime.InteropServices; public static class W { delegate bool F(IntPtr h, IntPtr l); struct R { public int a, b, c, d; } [DllImport("user32.dll")] static extern bool EnumWindows(F f, IntPtr l); [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p); [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h); [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r); [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n); public static string All(uint pid) { var o = ""; EnumWindows((h, l) => { uint p; R r; GetWindowThreadProcessId(h, out p); GetWindowRect(h, out r); var s = new StringBuilder(99); GetWindowText(h, s, 99); if (p == pid && IsWindowVisible(h) && r.c - r.a > 40 && r.d - r.b > 40) o += "[" + s + " " + (r.c - r.a) + "x" + (r.d - r.b) + "]"; return true; }, IntPtr.Zero); return o; } }'; [W]::All(${win.pid})`);
  const before = seen(); ps('$p.CloseMainWindow()'); await wait(2000); const after = seen();
  check('closing hides the window and keeps the program running', before.includes('Corevoy') && after === '' && win.exitCode === null, `before: ${before}, after: ${after}, exit ${win.exitCode}`);
} catch (e) { check('the test ran to its end', false, String(e)); } finally {
  await browser?.close().catch(() => {});
  win.kill(); daemon.kill(); await wait(2500);
  try { rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 }); } catch (e) { console.log('left behind:', dir, String(e)); }
  console.log(`${good} ok, ${bad} failed`); process.exit(bad ? 1 : 0);
}
