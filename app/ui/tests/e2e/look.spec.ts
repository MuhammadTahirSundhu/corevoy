import { expect, test } from '@playwright/test';
import { contrast, inspect, openApp, show } from './help';

/** Every screen and every dialog, in two colours and three window sizes. */
const SIZES = [[1366, 768], [1280, 640], [1920, 1080]] as const;
const SCREENS: [string, string, string][] = [
  ...['borrow', 'lend', 'both', 'none', 'alone'].map((m) => [`get-${m}`, `mode=${m}`, 'get'] as [string, string, string]),
  ['get-many', 'many&alerts=join,conflict', 'get'], ['get-many-both', 'many&mode=both&alerts=nonstop,busy', 'get'], ['get-off', 'alerts=pc_off', 'get'], ['get-far', 'alerts=far', 'get'], ['get-cut', 'alerts=reconnecting', 'get'], ['get-bare', 'bare', 'get'], ['jobs', '', 'jobs'], ['jobs-many', 'many', 'jobs'], ['jobs-lend', 'mode=lend', 'jobs'], ['jobs-bare', 'bare', 'jobs'],
  ['projects', '', 'projects'], ['projects-many', 'many&alerts=conflict', 'projects'], ['projects-bare', 'bare', 'projects'], ['give', 'mode=lend', 'give'], ['give-off', '', 'give'], ['give-hot', 'mode=lend&alerts=hot,busy', 'give'], ['people', '', 'people'], ['people-lend', 'mode=lend&alerts=join', 'people'], ['people-alone', 'mode=alone', 'people'], ['people-new', 'mode=new', 'people'],
  ['people-many', 'many', 'people'], ['people-far', 'alerts=far', 'people'], ['history', '', 'history'], ['history-many', 'many', 'history'], ['history-broken', 'alerts=log', 'history'], ['settings', '', 'settings'], ['settings-lend', 'mode=lend&alerts=trial', 'settings'],
];
const alert = (kind: string, more: object = {}) => ({ d: 'alert', key: kind, alert: { kind, ...more } });
const DIALOGS: [string, string, object][] = [
  ['setup', 'mode=new', { d: 'setup' }], ['invite', '', { d: 'invite' }], ['join', '', { d: 'join' }], ['join-link', '', { d: 'join', text: 'corevoy://join/8Qm2VxdK7QpLr3' }], ['words', 'alerts=join', { d: 'words', pair: 'pair1' }],
  ...['terminal', 'agent', 'tests', 'render', 'model', 'command'].map((kind) => [`new-${kind}`, 'many', { d: 'newJob', kind, note: 'Check the command once. Next time it is one click.' }] as [string, string, object]), ['pick', 'many', { d: 'pickProject' }], ['add', '', { d: 'addProject' }],
  ['direct-on', 'alerts=own', { d: 'directOn' }], ['direct-on-none', '', { d: 'directOn' }], ['direct', 'alerts=own', { d: 'direct', peer: 'bilal' }], ['direct-refused', 'alerts=own,directoff', { d: 'direct', peer: 'bilal' }], ['direct-now', 'alerts=used', { d: 'directNow' }], ['direct-now-off', '', { d: 'directNow' }],
  ['direct-files', 'alerts=own', { d: 'directFiles', peer: 'bilal', path: 'C:\\Users\\bilal' }], ['direct-run', 'alerts=own', { d: 'directRun', peer: 'bilal' }], ['direct-term', 'alerts=own', { d: 'directTerm', peer: 'bilal', id: 'd9' }], ['pc-own', 'alerts=own', { d: 'pc', peer: 'bilal' }],
  ['trust', '', { d: 'trust', peer: 'bilal', tool: 'claude', project: 'Shop app' }], ['trust-files', '', { d: 'trust', peer: 'bilal', tool: null, project: 'A project with a very long name number 12' }], ['job', '', { d: 'job', job: 'j1' }], ['job-copy', '', { d: 'job', job: 'j2' }], ['job-wait', '', { d: 'job', job: 'j3' }], ['job-done', '', { d: 'job', job: 'j5' }], ['job-failed', '', { d: 'job', job: 'j6' }], ['terminal', '', { d: 'terminal', job: 'j1' }],
  ['receipt', '', { d: 'receipt', job: 'j5' }], ['receipt-failed', '', { d: 'receipt', job: 'j6' }], ['week', '', { d: 'week' }], ['week-give', 'mode=lend', { d: 'week' }], ['week-empty', 'bare', { d: 'week' }],
  ['files', 'alerts=review', { d: 'files', job: 'j5' }], ['files-deletes', 'alerts=deletes', { d: 'files', job: 'j5' }], ['files-many', '', { d: 'files', job: 'j7' }], ['conflict', 'alerts=conflict', { d: 'conflict' }], ['versions', '', { d: 'versions', project: 'p1' }], ['remove-project', '', { d: 'removeProject', project: 'p1' }], ['give-pass', '', { d: 'givePass' }], ['pass', 'mode=lend', { d: 'passInfo', pass: 'pass1' }],
  ['groups', 'many', { d: 'groups' }], ['new-group', '', { d: 'newGroup' }], ['leave', '', { d: 'leave', group: 'g1' }], ['recovery-shown', '', { d: 'recoveryShown', code: 'K7QM 2VXD 9HTR 4WBN PC3F 8LGY', group: 'g1' }], ['recovery', '', { d: 'recovery' }], ['person', '', { d: 'person', peer: 'bilal' }], ['person-me', 'mode=lend', { d: 'person', peer: 'sana' }], ['fair', 'mode=lend', { d: 'fair' }],
  ['where', '', { d: 'where' }], ['hours', 'mode=lend', { d: 'hours' }], ['keep', 'mode=lend', { d: 'keep' }], ['disk', 'mode=lend', { d: 'disk' }], ['pause', 'mode=lend', { d: 'pause' }], ['plan', '', { d: 'plan' }], ['privacy', '', { d: 'privacy' }], ['updates', '', { d: 'updates' }], ['remove', 'mode=lend', { d: 'remove' }],
  ...[0, 1, 2, 3].map((tab) => [`how-${tab}`, '', { d: 'how', tab }] as [string, string, object]), ['pc', '', { d: 'pc', peer: 'bilal' }], ['pc-me', '', { d: 'pc', peer: 'omar' }], ['pc-far', 'alerts=far', { d: 'pc', peer: 'sana' }], ['pc-off', '', { d: 'pc', peer: 'hana' }], ['person-off', '', { d: 'person', peer: 'hana' }], ['todos', 'alerts=join,conflict,review,pc_off,hot,disk_low,restart', { d: 'todos' }], ['claude', '', { d: 'claude' }], ['terms', '', { d: 'terms' }], ['profile', '', { d: 'profile' }], ['relay', '', { d: 'relay' }],
  ['al-off', 'alerts=pc_off', alert('pc_off', { peer: 'bilal', name: 'Studio PC', jobs: 1 })], ['al-cut', '', alert('reconnecting', { peer: 'bilal', name: 'Studio PC' })], ['al-restart', '', alert('restart_planned', { at: 1893500000 })], ['al-nonstop', 'mode=lend', alert('nonstop', { peer: 'omar', name: 'Omar', hours: 6 })], ['al-hot', '', alert('hot', { cpu_c: 94 })],
  ['al-battery', '', alert('on_battery')], ['al-busy', '', alert('owner_busy')], ['al-lease', '', alert('lease_old', { group: 'g1' })], ['al-wsl', '', alert('wsl_stopped')], ['al-clock', '', alert('clock_wrong', { peer: 'bilal', name: 'Studio PC', secs: 18000 })], ['removed', '', { d: 'removed' }], ['al-log', '', alert('log_changed')], ['al-disk', '', alert('disk_low', { free_mb: 9200 })],
];
for (const theme of ['dark', 'light']) for (const [width, height] of SIZES) {
  test.describe(`${theme} ${width}x${height}`, () => {
    test.use({ viewport: { width, height } });
    const pic = (n: string) => ({ path: `test-results/pictures/${theme}-${width}/${n}.png` });
    for (let k = 0; k < SCREENS.length; k += 10) test(`screens ${k / 10 + 1}`, async ({ browser }) => {
      for (const [n, q, screen] of SCREENS.slice(k, k + 10)) {
        const page = await browser.newPage(), errors = await openApp(page, `${q}&theme=${theme}`, screen);
        await page.waitForTimeout(900);
        await page.screenshot(pic(n));
        expect.soft([...errors, ...await inspect(page), ...await contrast(page)], n).toEqual([]);
        await page.close();
      }
    });
    for (let k = 0; k < DIALOGS.length; k += 16) test(`dialogs ${k / 16 + 1}`, async ({ browser }) => {
      for (const [n, q, d] of DIALOGS.slice(k, k + 16)) {
        const page = await browser.newPage(), errors = await openApp(page, `${q}&theme=${theme}`);
        await show(page, d);
        await page.locator('dialog[open]').waitFor();
        await page.waitForTimeout(500);
        await page.screenshot(pic(`d-${n}`));
        expect.soft([...errors, ...await inspect(page), ...await contrast(page)], n).toEqual([]);
        await page.close();
      }
    });
  });
}
