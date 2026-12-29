// Two windows of the installed program on one PC, used only by clicks and keys: setup, code, three words, a job, its files.
// COREVOY_BIN: the folder with the programs. One copy lends its power to the other, in a private Ubuntu made only for this test:
// COREVOY_TEST_DISTRO is its name and LOCALAPPDATA an own folder. Only a service built with the feature `fake` obeys that name;
// a released one would change the private Ubuntu of the user, so the test does not start with it.
// Both copies get new names, so the data of the user's own copy is never touched. "--keep" leaves both open.
import { chromium } from '@playwright/test';
import { spawn, execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const bin = process.env.COREVOY_BIN ?? join(process.env.LOCALAPPDATA, 'Corevoy'), shots = process.argv[2], keep = process.argv.includes('--keep');
const t0 = Date.now(), wait = (ms) => new Promise((r) => setTimeout(r, ms));
let good = 0, bad = 0;
const check = (what, ok, more = '') => { if (ok) good++; else bad++; console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), ok ? 'ok  ' : 'FAIL', what, ok ? '' : more); return ok; };
const until = async (f, ms = 20_000) => { const end = Date.now() + ms; for (;;) { try { const v = await f(); if (v) return v; } catch { /* not yet */ } if (Date.now() > end) return null; await wait(250); } };
const distro = process.env.COREVOY_TEST_DISTRO;
if (!distro || distro.toLowerCase() === 'corevoy' || !readFileSync(join(bin, 'corevoy-service.exe')).includes('COREVOY_TEST_DISTRO')) { console.log('Not started: this needs COREVOY_TEST_DISTRO (not Corevoy) and a service built with --features ps-daemon/fake.'); process.exit(2); }
if (shots) mkdirSync(shots, { recursive: true });

async function copy(name, port) {
  const inst = `${name}${process.pid}`;
  // The background program listens only on this PC, so Windows makes no firewall rule for a program that is built anew each time.
  spawn(join(bin, 'corevoy-service.exe'), ['--instance', inst, '--no-discovery', '--bind', '127.0.0.1:0'], { stdio: 'ignore' });
  const win = spawn(join(bin, 'corevoy.exe'), ['--instance', inst, '--no-start'], { stdio: 'ignore', env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` } });
  const browser = await until(() => chromium.connectOverCDP(`http://127.0.0.1:${port}`), 60_000);
  if (!browser) throw new Error(`${name}: the window did not open`);
  const page = await until(() => browser.contexts()[0]?.pages()[0]), errors = [];
  page.setDefaultTimeout(20_000);
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
  // With Claude open on this PC the window asks about it once, whenever it finds it.
  await page.addLocatorHandler(page.getByText('Claude is open on this PC', { exact: true }).and(page.locator('dialog h1, dialog h2')), () => page.locator('dialog[open]').getByRole('button', { name: 'Not now' }).click());
  const invoke = (method, params = null) => page.evaluate(([m, p]) => window.__TAURI_INTERNALS__.invoke('call', { method: m, params: p }), [method, params]);
  return { name, inst, win, browser, page, errors, d: page.locator('dialog[open]'), state: () => invoke('get_state'), invoke, shot: async (n) => { if (shots) await page.screenshot({ path: join(shots, `${name}-${n}.png`) }); } };
}
const click = (where, name) => where.getByRole('button', { name }).first().click();
const names = async (c, person, pc) => { await c.d.getByLabel('Your name').fill(person); await c.d.getByLabel('Name of this PC').fill(pc); await c.d.getByRole('checkbox').uncheck(); };
const stop = (c) => {
  // Only the two programs that belong to this copy, found by its own name.
  try { execFileSync('powershell', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process -Filter "Name='corevoy-service.exe' or Name='corevoy.exe'" | Where-Object { $_.CommandLine -match '--instance"? "?${c.inst}' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`]); } catch (e) { console.log(String(e)); }
};
const open = [], work = mkdtempSync(join(tmpdir(), 'corevoy-work-'));
writeFileSync(join(work, 'numbers.txt'), '3\n1\n2\n');
try {
  const a = await copy('giver', 9341); open.push(a);
  const b = await copy('user', 9342); open.push(b);
  check('both copies start with the setup', (await until(() => a.d.getByText('What do you want to do?').isVisible())) && (await until(() => b.d.getByText('What do you want to do?').isVisible())));
  await click(a.d, /^Give power/); await until(() => a.d.getByLabel('Your name').isVisible()); await names(a, 'Ann', 'Ann-PC'); await a.shot('1-check');
  await click(a.d, 'New group');
  check('the private Ubuntu is ready and the group is made', await until(() => a.d.getByText('Write this code on paper').isVisible(), 900_000), JSON.stringify((await a.state()).setup)); await a.shot('2-recovery');
  await a.d.getByRole('checkbox').check(); await click(a.d, 'Add a PC');
  const code = await until(async () => (await a.d.locator('.big').textContent())?.match(/\d{3} \d{3}/)?.[0]);
  check('a code with 6 numbers is shown', code); await a.shot('3-code');
  await click(b.d, /^Get power/); await until(() => b.d.getByLabel('Your name').isVisible()); await names(b, 'Bob', 'Bob-PC');
  await click(b.d, 'I have a code'); await until(() => b.d.getByText('Type the code').isVisible());
  // Without the search in the network the link is the way: it holds the address.
  await b.d.getByRole('textbox').fill((await a.state()).invite.link); await click(b.d, 'Connect');
  const words = async (c) => (await c.d.getByRole('img', { name: /^The words are/ }).getAttribute('aria-label', { timeout: 1000 }));
  const [wa, wb] = await Promise.all([until(() => words(a), 60_000), until(() => words(b), 60_000)]);
  await a.shot('4-words'); await b.shot('4-words');
  if (!check('the code finds the other copy and both show the same words', wa && wa === wb, `${wa} / ${wb} / ${await b.d.textContent().catch(() => '')}`)) throw new Error('not connected');
  await click(a.d, 'Yes, let it in');
  if (await until(async () => { const s = await a.state(); return s.pcs.find((p) => p.peer === s.me)?.offer.why_not?.includes('battery'); }, 4000)) {
    await until(() => a.d.isHidden(), 5000); await a.page.locator('nav a[href="#give"]').click();
    await a.page.getByRole('switch', { name: /Only plugged in/ }).click();
    check('the rule "Only plugged in" can be switched off', await until(async () => (await a.state()).policy.only_plugged_in === false));
  }
  if (!check('the user copy sees the power of Ann-PC', await until(async () => { const s = await b.state(); return s.pcs.some((p) => p.online && p.offer.sharing && p.peer !== s.me); }, 25_000), JSON.stringify((await b.state()).pcs).slice(0, 900))) throw new Error('no power to use');
  await wait(1500); await a.shot('5-live'); await b.shot('5-live');
  await b.page.locator('nav a[href="#get"]').click(); await click(b.page, 'New job'); await wait(800); await b.shot('6-new-job');
  await b.page.keyboard.press('Escape');
  await b.page.locator('nav a[href="#get"]').click(); await click(b.page, 'Change project');
  await b.d.getByLabel(/Folder on this PC/).fill(work); await click(b.d, 'Add project'); await b.d.waitFor({ state: 'hidden' });
  await b.page.locator('nav a[href="#get"]').click(); await click(b.page, 'New job'); await click(b.d, /^Command|^Program/);
  await b.d.getByLabel('Command').fill('sort -n numbers.txt > sorted.txt; nproc; echo done'); await b.shot('6-command'); await click(b.d, /^Start/);
  check('before the first files go, the window says who can read them', await until(() => b.d.getByText(/can read the files/).isVisible())); await b.shot('6-trust'); await click(b.d, /^Yes/);
  const file = join(work, 'sorted.txt');
  check('a job runs on Ann-PC and its file comes back by itself', await until(() => existsSync(file) && readFileSync(file, 'utf8').replace(/\r/g, '') === '1\n2\n3\n', 90_000), JSON.stringify((await b.state()).jobs).slice(0, 1200));
  await wait(1000); await b.shot('6-job-done'); await b.page.keyboard.press('Escape');
  await b.page.locator('nav a[href="#get"]').click(); await click(b.page, /Open a terminal|^Terminal/);
  const term = b.page.locator('.xterm-rows');
  check('a terminal on Ann-PC opens', await until(async () => /[$#]/.test(await term.textContent()), 60_000), await b.page.locator('body').innerText());
  await b.page.locator('.xterm').click(); await b.page.keyboard.type('echo $((6*7))-$(uname -s); nproc'); await b.page.keyboard.press('Enter');
  check('it answers', await until(async () => /42-Linux/.test(await term.textContent()), 20_000), await term.textContent()); await b.shot('7-terminal');
  await a.page.locator('nav a[href="#give"]').click(); await wait(1500); await a.shot('8-gives');
  check('the giver shows who uses its power', /Bob/.test(await a.page.locator('body').innerText()));
  { const s = await a.state(), g = s.groups[0].id, bob = s.pcs.find((p) => p.peer !== s.me).peer; await a.invoke('remove_member', { group: g, peer: bob }); await wait(8000); check('Bob is out, and the space goes with them', !(await a.state()).pcs.some((p) => p.peer === bob && p.online)); }
  for (const c of open) check(`no errors in the window of the ${c.name}`, c.errors.length === 0, c.errors.join(' | '));
} catch (e) { check('ran to the end', false, e.stack); for (const c of open) await c.shot('failed').catch(() => {}); } finally {
  if (!keep) for (const c of open) stop(c);
  if (!keep) rmSync(work, { recursive: true, force: true });
  console.log(`${good} ok, ${bad} failed; copies: ${open.map((c) => c.inst).join(', ')}`);
  process.exit(bad ? 1 : 0);
}
