import { expect, test, type Page } from '@playwright/test';
import { METHODS, type Method } from '../../src/api/methods';
import { calls, contrast, inspect, last, openApp, show } from './help';

const press = (p: Page, name: string | RegExp, exact = true) => p.getByRole('button', { name, exact: typeof name === 'string' && exact }).first().click();
const nav = (p: Page, name: string) => p.locator(`nav a[href="#${name}"]`).click();
const inDialog = (p: Page) => p.locator('dialog[open]');
const slide = async (p: Page, name: string, to: number) => { await p.getByLabel(name).first().fill(String(to)); await p.waitForTimeout(500); };

/** Only clicks and keys, as a person does it. Each step names the methods that it must have called. */
const STEPS: { name: string; query: string; screen?: string; fresh?: boolean; must: Method[]; run: (p: Page) => Promise<void> }[] = [
  { name: 'first start, lend, new group, recovery code, invitation', query: 'mode=new&speed=5', fresh: true, must: ['subscribe', 'check_pc', 'set_profile', 'set_settings', 'set_policy', 'install_space', 'set_roles', 'create_group', 'invite', 'cancel_invite'], run: async (p) => {
    const d = inDialog(p);
    await d.getByRole('button', { name: /^Give power/ }).click();
    await expect(d.getByText('This PC is ready')).toBeVisible(); await p.waitForTimeout(400); await p.setViewportSize({ width: 1366, height: 768 }); await p.screenshot({ path: 'test-results/setup-2.png' }); expect(await d.evaluate((e) => e.scrollHeight <= e.clientHeight + 1)).toBe(true);
    await d.getByRole('button', { name: 'New group' }).click();
    await expect(d.getByText('K7QM 2VXD 9HTR 4WBN PC3F 8LGY')).toBeVisible();
    await expect(d.getByRole('button', { name: 'Add a PC' })).toBeDisabled();
    await d.getByRole('checkbox').check(); await d.getByRole('button', { name: 'Add a PC' }).click();
    await expect(d.getByText('482 917')).toBeVisible();
    await d.getByRole('button', { name: 'Cancel code' }).click();
  } },
  { name: 'first start, borrow, with a code', query: 'mode=new&speed=5', fresh: true, must: ['set_profile', 'set_roles', 'join'], run: async (p) => {
    const d = inDialog(p);
    await d.getByRole('button', { name: /^Get power/ }).click(); await d.getByRole('button', { name: 'I have a code' }).click();
    await expect(d.getByText('Type the code')).toBeVisible(); await p.keyboard.type('482917'); await p.keyboard.press('Enter');
    await expect.poll(() => calls(p)).toContain('join'); expect(await calls(p)).not.toContain('install_space');
  } },
  { name: 'a later installation asks for the disk too', query: 'mode=both&alerts=setup&disks=2', screen: 'give', must: ['install_space_on'], run: async (p) => {
    const d = inDialog(p);
    await p.getByRole('button', { name: 'Set it up' }).click(); await d.getByRole('button', { name: 'Install', exact: true }).click(); await expect(d.getByRole('button', { name: /^D: Data/ })).toBeVisible();
    await d.getByRole('button', { name: 'Install', exact: true }).click(); await expect.poll(() => last(p, 'install_space_on')).toEqual({ disk: 'D:' });
  } },
  { name: 'a terminal in one click, without a project, and any command', query: '', must: ['start_job', 'job_input'], run: async (p) => {
    await p.getByRole('button', { name: /Open a terminal|^Terminal/ }).first().click();
    await expect.poll(() => last(p, 'start_job')).toMatchObject({ kind: 'command', interactive: true, argv: ['bash', '-l'], project: 'p1' });
    await expect(p.locator('.xterm-rows')).toContainText('$', { timeout: 15000 }); await p.locator('.xterm').click(); await p.keyboard.type('nproc'); await p.keyboard.press('Enter');
    await expect(p.locator('.xterm-rows')).toContainText('nproc'); await expect.poll(async () => (await calls(p)).includes('job_input')).toBe(true);
    // A cut of the line: the text is there again afterwards, and nothing is sent meanwhile.
    await p.evaluate(() => window.__mock.line(false)); await p.waitForTimeout(2600); const n = (await calls(p)).filter((x) => x === 'job_input').length;
    await p.keyboard.type('zz'); await p.waitForTimeout(200); expect((await calls(p)).filter((x) => x === 'job_input')).toHaveLength(n);
    await p.evaluate(() => window.__mock.line(true)); await expect(p.locator('.xterm-rows')).toContainText('nproc');
  } },
  { name: 'a terminal and a command without a project', query: '', screen: 'jobs', must: ['start_job'], run: async (p) => {
    const d = inDialog(p); await p.getByRole('button', { name: 'New job' }).click(); await d.getByLabel('Project').selectOption(''); await d.getByRole('button', { name: 'Open the terminal' }).click();
    await expect.poll(() => last(p, 'start_job')).toMatchObject({ kind: 'command', interactive: true, argv: ['bash', '-l'], project: null }); await p.keyboard.press('Escape');
    await p.evaluate(() => window.__ui.open({ d: 'newJob', kind: 'command' })); await d.getByLabel('Project').selectOption(''); await d.getByLabel('Command').fill('python3 -V'); await d.getByRole('button', { name: /^(Start|Put in the queue)$/ }).click();
    await expect.poll(() => last(p, 'start_job')).toMatchObject({ kind: 'command', argv: ['python3', '-V'], project: null });
  } },
  { name: 'the whole PC: terminal, one command, files', query: 'alerts=own', screen: 'people', must: ['direct_hello', 'direct_run', 'direct_stop', 'direct_list', 'direct_get', 'direct_put'], run: async (p) => {
    const d = inDialog(p); await p.evaluate(() => window.__ui.open({ d: 'pc', peer: 'bilal' })); await d.getByRole('button', { name: 'Use the whole PC' }).click(); await expect(d).toContainText('Works as bilal');
    await d.getByRole('button', { name: /^Terminal/ }).click(); await expect(p.locator('.xterm-rows')).toContainText('PS C:'); await p.keyboard.type('hostname'); await p.keyboard.press('Enter'); await expect(p.locator('.xterm-rows')).toContainText('hostname: done');
    expect(await last(p, 'direct_run')).toMatchObject({ peer: 'bilal', command: null, agent: false });
    await d.getByRole('button', { name: 'Close' }).click(); await expect.poll(async () => (await calls(p)).filter((x) => x === 'direct_stop').length).toBe(1);
    await p.evaluate(() => window.__ui.open({ d: 'direct', peer: 'bilal' })); await d.getByRole('button', { name: /^Run/ }).click(); await d.getByLabel('Command').fill('git pull'); await p.keyboard.press('Enter');
    await expect(d.locator('.out')).toContainText('git pull: works'); await expect(d).toContainText('Finished.');
    await d.getByLabel('Command').fill('sleep 99'); await d.getByRole('button', { name: 'Run', exact: true }).click(); await d.getByRole('button', { name: 'Stop' }).click(); await expect(d.getByRole('button', { name: 'Run', exact: true })).toBeVisible();
    await d.getByRole('button', { name: 'Back' }).click(); await d.getByRole('button', { name: /^Files/ }).click(); await d.getByRole('button', { name: 'Open Documents' }).click(); await expect(d.locator('.dpath')).toContainText('Documents');
    await d.getByRole('button', { name: 'Up' }).click(); await expect(d.locator('.dpath')).not.toContainText('Documents'); await d.getByRole('button', { name: 'Get notes.txt' }).click(); await expect.poll(() => last(p, 'direct_get')).toMatchObject({ to: null });
    await d.getByRole('button', { name: 'Send a file here' }).click(); await expect(d).toContainText('report.pdf is already there'); expect(await last(p, 'direct_put')).toMatchObject({ replace: false });
    await d.getByRole('button', { name: 'Replace' }).click(); await expect.poll(() => last(p, 'direct_put')).toMatchObject({ replace: true });
  } },
  { name: 'who may use this whole PC', query: 'alerts=own', screen: 'people', must: ['direct_on', 'direct_off'], run: async (p) => {
    const d = inDialog(p); await p.evaluate(() => window.__ui.open({ d: 'pc', peer: window.__mock.state.me })); await d.getByRole('button', { name: 'Direct use' }).click(); await d.getByRole('switch', { name: /AI agents/ }).click(); await d.getByRole('button', { name: 'Turn on' }).click();
    await expect.poll(() => last(p, 'direct_on')).toEqual({ peer: 'bilal', agents: true });
    await p.evaluate(() => window.__ui.open({ d: 'directNow' })); await expect(d).toContainText('AI agents on that PC'); await d.getByRole('button', { name: 'Turn off' }).click(); await expect.poll(() => p.evaluate(() => window.__mock.state.direct.allowed)).toBeNull();
  } },
  { name: 'another PC uses this one: always visible, and it can be ended', query: 'alerts=used', screen: 'get', must: ['direct_stop', 'direct_off'], run: async (p) => {
    const d = inDialog(p); await expect(p.getByRole('group', { name: 'Waits for you' })).toContainText('Studio PC uses this PC now'); await p.getByRole('button', { name: 'Look', exact: true }).click();
    await d.getByRole('button', { name: 'Stop Terminal' }).click(); await expect.poll(() => last(p, 'direct_stop')).toEqual({ id: 'd1' });
    await d.getByRole('button', { name: 'Stop all and turn off' }).click(); await expect(p.getByText('uses this PC now')).toHaveCount(0);
  } },
  { name: 'join with a code, a wrong one first', query: '', screen: 'people', must: ['join', 'approve_pair'], run: async (p) => {
    await press(p, 'All groups'); await inDialog(p).getByRole('button', { name: 'I have a code' }).click();
    await p.keyboard.type('111111'); await p.keyboard.press('Enter');
    await expect(inDialog(p).getByRole('alert')).toHaveText('Wrong code. 4 tries left');
    await inDialog(p).getByRole('textbox').fill('482 917'); await inDialog(p).getByRole('button', { name: 'Connect' }).click();
    await expect(inDialog(p).getByRole('img', { name: 'river, lamp, tiger' })).toBeVisible();
    await expect(inDialog(p).getByRole('button', { name: 'Yes, let it in' })).toHaveCount(0);
    await inDialog(p).getByRole('button', { name: 'They are different' }).click();
  } },
  { name: 'a PC somewhere else: turned on with one click, then a link', query: '', must: ['invite', 'set_settings', 'cancel_invite'], run: async (p) => {
    const d = inDialog(p); await press(p, 'Add a PC'); await expect(d.getByText('482 917')).toBeVisible();
    await d.getByRole('button', { name: 'Somewhere else' }).click(); await expect(d.getByText(/public server, which cannot read it/)).toBeVisible(); await expect(d.getByLabel('Invite link')).toHaveCount(0);
    // Nothing is turned on before the person agrees.
    expect(await calls(p)).not.toContain('set_settings');
    await d.getByRole('button', { name: /^Turn on/ }).click(); await expect(d.getByLabel('Invite link')).toHaveValue(/^corevoy:\/\/join\//);
    expect(await last(p, 'set_settings')).toMatchObject({ settings: { relay: { kind: 'public' } } }); expect((await calls(p)).filter((m) => m === 'invite')).toHaveLength(2);
    await expect(d.getByRole('button', { name: 'Copy link' })).toBeFocused(); expect(await inspect(p)).toEqual([]);
    await d.getByRole('button', { name: 'Cancel link' }).click();
  } },
  { name: 'no server on the internet answers', query: 'alerts=noserver', must: ['invite', 'set_settings'], run: async (p) => {
    const d = inDialog(p); await press(p, 'Add a PC'); await d.getByRole('button', { name: 'Somewhere else' }).click(); await d.getByRole('button', { name: /^Turn on/ }).click();
    await expect(d.getByRole('alert')).toHaveText('No server on the internet answered'); await expect(d.getByLabel('Invite link')).toHaveCount(0);
    const n = (await calls(p)).filter((m) => m === 'invite').length; await d.getByRole('button', { name: 'Try again' }).click(); await expect.poll(async () => (await calls(p)).filter((m) => m === 'invite').length).toBe(n + 1);
    await d.getByRole('button', { name: 'Same Wi-Fi' }).click(); await expect(d.getByText('482 917')).toBeVisible();
  } },
  { name: 'a link from another network, one click turns it on', query: '', must: ['join', 'set_settings'], run: async (p) => {
    const d = inDialog(p); await show(p, { d: 'join', text: 'corevoy://join/closed1' }); await d.getByRole('button', { name: 'Connect' }).click(); await d.getByRole('button', { name: /^Turn on and connect/ }).click();
    await expect(d.getByRole('alert')).toContainText('there and make a new link');
    await p.evaluate(() => { window.__mock.state.settings.relay = { kind: 'off' }; window.__mock.push(); });
    await show(p, { d: 'join', text: 'corevoy://join/far1' }); await d.getByRole('button', { name: 'Connect' }).click();
    await expect(d.getByRole('alert')).toHaveText('The other PC is not in your network'); expect(await inspect(p)).toEqual([]); await d.getByRole('button', { name: 'Turn on and connect' }).click();
    await expect(d.getByRole('img', { name: 'river, lamp, tiger' })).toBeVisible();
  } },
  { name: 'how each PC is connected, why one is off, and what is sent', query: 'alerts=far&speed=0.2', must: ['start_job'], run: async (p) => {
    await expect(p.locator('.pick', { hasText: 'Studio PC' })).toContainText('Direct, 4 ms'); await expect(p.locator('.pick', { hasText: 'Office PC' })).toContainText('Through relay, 48 ms');
    await p.evaluate(() => window.__ui.set({ project: 'p2' })); await press(p, 'New job'); await expect(inDialog(p).getByText(/^Sends up to 112 MB/)).toBeVisible(); await inDialog(p).getByRole('button', { name: 'Open the terminal' }).click(); await expect(inDialog(p).getByText(/^Getting ready on/)).toBeVisible();
    await p.evaluate(() => window.__ui.open({ d: 'job', job: 'j2' })); await expect(inDialog(p).getByText(/MB copied, about \d+ s left/)).toBeVisible(); await p.keyboard.press('Escape');
    await nav(p, 'people'); await expect(p.locator('.pc', { hasText: "Hana's laptop" })).toContainText('Not found, last seen'); await p.locator('.pc', { hasText: "Hana's laptop" }).click(); await expect(inDialog(p).getByText(/"Over the internet" is not turned on there/)).toBeVisible();
  } },
  { name: 'an ended agent goes on, a web app there opens here', query: 'speed=5', must: ['continue_job', 'start_job'], run: async (p) => {
    const d = inDialog(p), agent = () => window.__mock.state.jobs.find((j) => j.spec.interactive && j.state.state === 'stopped')?.spec.id;
    const id = await p.evaluate(agent); expect(id).toBeTruthy(); await show(p, { d: 'job', job: id });
    await expect(d.getByRole('button', { name: 'Start new' })).toBeVisible(); expect(await inspect(p)).toEqual([]);
    await d.getByRole('button', { name: 'Go on' }).click(); await expect.poll(() => last(p, 'continue_job')).toEqual({ job: id });
    await expect(p.locator('#toast')).toContainText('goes on where it stopped'); await p.keyboard.press('Escape');
    await press(p, 'New job'); await d.getByRole('button', { name: /^Command/ }).click(); await d.getByLabel('Command').fill('npm run dev'); await d.getByLabel(/^Web port/).fill('70000'); await expect(d.getByRole('button', { name: 'Start', exact: true })).toBeDisabled();
    await d.getByLabel(/^Web port/).fill('3000'); expect(await inspect(p)).toEqual([]); await d.getByRole('button', { name: 'Start', exact: true }).click();
    await expect.poll(async () => ((await last(p, 'start_job')) as { ports: number[] } | undefined)?.ports).toEqual([3000]);
    const web = await p.evaluate(() => window.__mock.state.jobs.find((j) => j.spec.ports[0] === 3000)?.spec.id); await show(p, { d: 'job', job: web });
    await expect(d.getByText('http://localhost:3000')).toBeVisible({ timeout: 15000 }); expect(await inspect(p)).toEqual([]); await p.screenshot({ path: 'test-results/web-port.png' });
  } },
  { name: 'approve, second owner, remove, undo', query: 'mode=lend&alerts=join', screen: 'people', must: ['approve_pair', 'set_owner', 'remove_member', 'restore_member'], run: async (p) => {
    await p.locator('.now').getByRole('button', { name: 'Look' }).click(); await inDialog(p).getByRole('button', { name: 'Yes, let it in' }).click();
    await p.locator('.pc', { hasText: 'Bilal' }).first().click(); await inDialog(p).getByRole('switch', { name: /Can approve/ }).click();
    await inDialog(p).getByRole('button', { name: 'Remove' }).click(); await p.locator('#toast').getByRole('button', { name: 'Undo' }).click();
    await expect(p.locator('.pc', { hasText: 'Bilal' }).first()).toBeVisible();
    // The other way back, up to 7 days later.
    await p.locator('.pc', { hasText: "Hana's laptop" }).click(); await inDialog(p).getByRole('button', { name: 'Remove' }).click(); await expect(p.locator('.pc', { hasText: "Hana's laptop" })).toHaveCount(0);
    await press(p, 'Removed'); await inDialog(p).getByRole('button', { name: 'Bring back' }).click(); await expect(p.locator('.pc', { hasText: "Hana's laptop" })).toHaveCount(1);
  } },
  { name: 'passes, leaving, recovery', query: '', screen: 'people', must: ['create_pass', 'cancel_pass', 'leave_group', 'use_recovery'], run: async (p) => {
    await press(p, 'Guest pass'); await inDialog(p).getByRole('button', { name: 'Make pass' }).click(); await inDialog(p).getByRole('button', { name: 'Done' }).click();
    await p.locator('.pc', { hasText: 'Guest of Omar' }).click(); await inDialog(p).getByRole('button', { name: 'Cancel pass' }).click();
    await nav(p, 'settings'); await press(p, 'Open'); await expect(inDialog(p)).toBeVisible(); await p.keyboard.press('Escape'); await expect(inDialog(p)).toHaveCount(0);
    await p.locator('.rw', { hasText: 'Recovery code' }).getByRole('button').click(); await inDialog(p).getByRole('textbox').fill('K7QM 2VXD 9HTR 4WBN PC3F 8LGY'); await inDialog(p).getByRole('button', { name: 'Use the code' }).click();
    await nav(p, 'people'); await p.locator('.gi', { hasText: 'Our team' }).click(); await press(p, 'Leave group'); await inDialog(p).getByRole('button', { name: 'Leave' }).click();
  } },
  { name: 'one click starts, stops and starts again', query: 'bare=1&speed=3', must: ['add_project', 'set_project', 'agree_pc', 'start_job', 'stop_job', 'rerun_job', 'job_output', 'job_input', 'resize_job'], run: async (p) => {
    await press(p, 'Change project'); await inDialog(p).getByRole('button', { name: 'Choose' }).click(); await inDialog(p).getByRole('button', { name: 'Add project' }).click();
    await p.getByLabel('Test command').fill('npm run check'); await p.keyboard.press('Enter');
    await nav(p, 'get'); await press(p, /^AI agent/);
    await expect(inDialog(p)).toContainText('Do you trust Bilal?'); await expect(inDialog(p)).toContainText('can read the files of'); await expect(inDialog(p)).toContainText('Claude sign-in'); expect(await calls(p)).not.toContain('start_job'); await inDialog(p).getByRole('button', { name: 'Yes, go on' }).click();
    await p.locator('.job .jb').first().click(); await inDialog(p).getByRole('button', { name: 'Open Claude' }).click({ timeout: 15000 });
    await inDialog(p).locator('.xterm').waitFor(); await expect(inDialog(p).locator('.xterm-rows')).toContainText('run the tests now'); await p.keyboard.type('hello'); await expect(inDialog(p).locator('.xterm-rows')).toContainText('hello');
    await p.keyboard.press('Control+Shift+Q'); await expect(inDialog(p).getByRole('button', { name: 'Close' })).toBeFocused(); await p.keyboard.press('Enter');
    await p.locator('.job').getByRole('button', { name: /^Stop/ }).first().click(); await p.locator('#toast').getByRole('button', { name: 'Undo' }).click();
    // The second time nobody asks about trust.
    await press(p, /^AI agent/); await expect.poll(async () => (await calls(p)).filter((m) => m === 'start_job').length).toBe(2);
  } },
  { name: 'render on many PCs and an AI model', query: 'mode=both', must: ['start_job'], run: async (p) => {
    await press(p, /^Render/); await inDialog(p).getByLabel('Last frame').fill('60'); await inDialog(p).getByRole('button', { name: /Start|queue/ }).click();
    await expect.poll(() => last(p, 'start_job')).toMatchObject({ kind: 'render', frames: { first: 1, last: 60 }, sharer: null, argv: ['blender', '-b', 'scene.blend', '-o', 'out/', '-s', '{first}', '-e', '{last}', '-a'] });
    await nav(p, 'get'); await press(p, /^AI model/); await inDialog(p).getByRole('button', { name: /Start|queue/ }).click(); await expect.poll(() => last(p, 'start_job')).toMatchObject({ kind: 'model', ports: [11434] });
  } },
  { name: 'many deletions are one question, programs are not', query: 'alerts=deletes', screen: 'jobs', must: ['review_files', 'review_file'], run: async (p) => {
    const d = inDialog(p); await p.evaluate(() => window.__ui.open({ d: 'files', job: 'j5' })); await expect(d.getByText('This job wants to delete 412 files')).toBeVisible();
    await expect(d.getByText('tools/build.exe')).toBeVisible(); await d.getByRole('button', { name: 'Show the list' }).click(); await expect(d.getByText('src/old/part1.ts')).toBeVisible();
    await d.getByRole('button', { name: 'Keep all files' }).click(); await expect(d.getByText('wants to delete')).toHaveCount(0);
    const sent = await last(p, 'review_files') as { paths: string[]; accept: boolean }; expect([sent.paths.length, sent.accept, sent.paths.includes('tools/build.exe')]).toEqual([412, false, false]);
    await expect(d.getByText('tools/build.exe')).toBeVisible(); await d.getByRole('button', { name: 'Leave out' }).click(); await expect(d.getByText('tools/build.exe')).toHaveCount(0);
  } },
  { name: 'a deletion that fails is told and still waits', query: 'alerts=deletes', screen: 'jobs', must: ['review_files'], run: async (p) => {
    const d = inDialog(p); await p.evaluate(() => window.__ui.open({ d: 'files', job: 'j5' })); await d.getByRole('button', { name: 'Delete them' }).click();
    await expect(p.getByText(/411 files deleted\. Still waiting: 1 file/)).toBeVisible(); await expect(d.getByText('src/old/part7.ts')).toBeVisible(); await d.getByRole('button', { name: 'Keep', exact: true }).click(); await expect(d.getByText('src/old/part7.ts')).toHaveCount(0);
  } },
  { name: 'files, conflict, versions, copies', query: 'alerts=conflict,review', screen: 'jobs', must: ['list_changes', 'review_file', 'list_conflicts', 'resolve_conflict', 'list_versions', 'restore_version', 'delete_copy', 'remove_project'], run: async (p) => {
    await press(p, /^Finished/); await p.locator('.nm', { hasText: 'Shop app tests' }).click(); await press(p, 'Files'); await inDialog(p).getByRole('button', { name: 'Allow' }).click(); await expect(inDialog(p).getByRole('button', { name: 'Allow' })).toHaveCount(0); await inDialog(p).getByRole('button', { name: 'Close' }).click();
    await p.locator('.now').getByRole('button', { name: 'Choose' }).click(); await inDialog(p).getByRole('button', { name: /^From the job/ }).click(); await expect(p.locator('.now')).toHaveCount(0);
    await nav(p, 'get'); await press(p, 'All projects'); await press(p, 'Versions'); await inDialog(p).getByRole('button', { name: /^Go back/ }).first().click();
    await press(p, 'Delete the copy on Studio PC'); await press(p, 'Remove'); await inDialog(p).getByRole('button', { name: 'Remove' }).click(); await expect(p.locator('.pc', { hasText: 'My website' })).toHaveCount(0);
  } },
  { name: 'share: limits, hours, people, pause, disk', query: 'mode=lend', screen: 'give', must: ['set_policy', 'pause', 'resume', 'disk_use', 'clean_disk'], run: async (p) => {
    const pol = async () => ((await last(p, 'set_policy')) as { policy: { max: { ram_mib: number; threads: number }; mode: string; hours: boolean[]; weights: unknown[]; reserve_ram_mib: number; internet: boolean } }).policy;
    await slide(p, 'Share up to, GB RAM', 5); await expect.poll(async () => (await pol()).max.ram_mib).toBe(5120);
    await slide(p, 'CPU for others, threads', 6); await expect.poll(async () => (await pol()).max).toMatchObject({ threads: 6, ram_mib: 5120 });
    await press(p, /^Fixed/); await expect.poll(async () => (await pol()).mode).toBe('fixed'); await p.getByRole('switch', { name: /^Internet/ }).click(); await expect.poll(async () => (await pol()).internet).toBe(false);
    await press(p, /^Hours/); await inDialog(p).getByRole('button', { name: '9:00 to 10:00' }).click(); await expect.poll(async () => (await pol()).hours[9]).toBe(false); await inDialog(p).getByRole('button', { name: 'Done' }).click();
    await press(p, /^People/); await inDialog(p).getByRole('button', { name: 'More' }).first().click(); await expect.poll(async () => (await pol()).weights).toHaveLength(1); await inDialog(p).getByRole('button', { name: 'Done' }).click();
    await press(p, /^Always mine/); await slide(p, 'RAM that is never lent, GB', 6); await expect.poll(async () => (await pol()).reserve_ram_mib).toBe(6144); await inDialog(p).getByRole('button', { name: 'Done' }).click();
    await press(p, 'Pause'); await inDialog(p).getByRole('button', { name: 'For 1 hour' }).click(); await inDialog(p).getByRole('button', { name: /^Let them finish/ }).click(); await expect.poll(() => last(p, 'pause')).toMatchObject({ finish: true, until: expect.any(Number) }); await press(p, 'Share this PC'); await expect(p.locator('.dialsvg')).toBeVisible();
    await nav(p, 'give'); await press(p, 'This PC'); await inDialog(p).getByRole('button', { name: 'Clean disk' }).click(); await inDialog(p).getByRole('button', { name: 'Clean old files' }).click();
  } },
  { name: 'history, settings, Claude, report, removal', query: 'mode=lend&many&alerts=claude', screen: 'history', must: ['list_audit', 'check_audit', 'make_report', 'claude_hook', 'set_settings', 'remove_space'], run: async (p) => {
    await press(p, 'Problems'); await expect(p.locator('.ev5').first()).toContainText('A job failed'); await press(p, 'All'); await press(p, 'Older'); await press(p, 'Check again'); await press(p, 'Copy report');
    await press(p, 'This week'); await expect(inDialog(p)).toContainText('of CPU time'); await inDialog(p).getByRole('button', { name: 'Close' }).click();
    await nav(p, 'settings'); await p.getByRole('switch', { name: /^Open Claude chats/ }).click(); await press(p, 'Dark'); await expect(p.locator('html')).toHaveAttribute('data-theme', 'dark');
    await p.locator('.rw', { hasText: 'Remove the app' }).getByRole('button').click(); await inDialog(p).getByRole('button', { name: 'Remove' }).click(); await inDialog(p).getByRole('button', { name: 'Open the list' }).click(); await expect.poll(() => calls(p)).toContain('openInstalledApps');
  } },
  { name: 'an open Claude chat waits in the bar and opens no window', query: 'alerts=claude', fresh: true, must: ['claude_hook'], run: async (p) => { const bar = p.getByRole('group', { name: 'Waits for you' }); await expect(bar).toContainText('Claude is open on this PC'); await expect(inDialog(p)).toHaveCount(0); await bar.getByRole('button', { name: 'Look' }).click(); await expect(inDialog(p)).toContainText('Claude is open on this PC'); await inDialog(p).getByRole('button', { name: 'Allow' }).click(); await expect.poll(() => last(p, 'claude_hook')).toEqual({ enable: true, project: null }); await expect(inDialog(p)).toHaveCount(0); } },
];
const reached = new Set<string>();
test.describe.serial('every action of the background program', () => {
  test.use({ permissions: ['clipboard-read', 'clipboard-write'] });
  for (const s of STEPS) test(s.name, async ({ page }) => {
    page.setDefaultTimeout(8000);
    const errors = await openApp(page, s.query, s.screen, s.fresh ? null : undefined);
    await s.run(page);
    await page.waitForTimeout(150);
    const seen = await calls(page);
    seen.forEach((m) => reached.add(m));
    expect(seen).toEqual(expect.arrayContaining(s.must));
    expect(errors).toEqual([]);
  });
  // Only other programs ask these: `get_state` is the same answer as `subscribe`, `agents_on` is for the `voy` command.
  test('nothing of the API is left out', () => { expect(METHODS.filter((m) => !['get_state', 'agents_on'].includes(m) && !reached.has(m))).toEqual([]); });
});

test('a link only fills in the text', async ({ page }) => {
  await openApp(page, 'link=corevoy://join/8Qm2VxdK7QpLr3');
  await expect(inDialog(page).getByRole('textbox')).toHaveValue('corevoy://join/8Qm2VxdK7QpLr3');
  await page.waitForTimeout(1500);
  expect(await calls(page)).not.toContain('join');
});
test('a refusal is told in words and the window goes on', async ({ page }) => {
  await openApp(page, 'mode=both');
  await show(page, { d: 'recovery' });
  await inDialog(page).getByRole('textbox').fill('AAAA BBBB CCCC'); await inDialog(page).getByRole('button', { name: 'Use the code' }).click();
  await expect(page.locator('#toast')).toContainText('this is not the code of this group'); await expect(inDialog(page)).toBeVisible();
});
test('a double click starts one job', async ({ page }) => { await openApp(page, 'wait=300'); await page.locator('.starts button', { hasText: 'Tests' }).dblclick(); await page.waitForTimeout(900); expect((await calls(page)).filter((m) => m === 'start_job')).toHaveLength(1); });
test('a cut under two seconds is not shown, a longer one is', async ({ page }) => {
  await openApp(page, ''); const set = (on: boolean) => page.evaluate((x) => { for (const p of window.__mock.state.pcs) if (p.peer === 'bilal') p.online = x; window.__mock.push(); }, on);
  await set(false); await page.waitForTimeout(1000); await expect(page.locator('.stream')).not.toContainText('Reconnecting'); await set(true); await page.waitForTimeout(1500); await expect(page.locator('.stream')).not.toContainText('Reconnecting');
  await page.evaluate(() => window.__mock.line(false)); await page.waitForTimeout(900); await page.evaluate(() => window.__mock.line(true)); await page.waitForTimeout(1500); await expect(page.locator('.lost')).toHaveCount(0);
});
test('slow answers mark the picture as old, and it heals', async ({ page }) => {
  await openApp(page, ''); await page.evaluate(() => window.__mock.slow(true)); await expect(page.locator('.lost')).toContainText('slow', { timeout: 15000 }); await expect(page.locator('main.old')).toHaveCount(1);
  await page.evaluate(() => window.__mock.slow(false)); await expect(page.locator('main.old')).toHaveCount(0);
});
test('a fault stays in its own part', async ({ page }) => {
  await openApp(page, 'mode=lend', 'give');
  await page.evaluate(() => { const v = window.__mock.state as unknown as { policy: { hours: unknown } }; (window as unknown as { keep: unknown }).keep = v.policy.hours; v.policy.hours = null; window.__mock.push(); });
  const box = page.locator('.fault'); await expect(box).toContainText('This part has a problem'); await expect(page.locator('nav')).toBeVisible(); await expect(box.getByRole('button', { name: 'Copy report' })).toBeVisible();
  await page.evaluate(() => { const w = window as unknown as { keep: unknown; __mock: { state: { policy: { hours: unknown } }; push(): void } }; w.__mock.state.policy.hours = w.keep; w.__mock.push(); });
  await box.getByRole('button', { name: 'Try again' }).click(); await expect(box).toHaveCount(0);
  await page.evaluate(() => void Promise.reject(new Error('test'))); await expect(page.getByText('Something did not work')).toBeVisible();
});
test('a fault around everything never leaves an empty window', async ({ page }) => {
  await openApp(page, ''); await page.evaluate(() => { const v = window.__mock.state as unknown as { pcs: unknown; keep: unknown }; v.keep = v.pcs; (window.__mock.state as unknown as { pcs: unknown[] }).pcs = [null]; try { window.__mock.push(); } catch { /* the stand-in fails too */ } });
  await page.waitForTimeout(500); expect((await page.locator('body').innerText()).trim().length).toBeGreaterThan(20);
});
test('a job that ended and waits for its files says why, and can be given up', async ({ page }) => {
  const errors = await openApp(page, '', 'jobs'), why = 'in.txt is open in another program. Close it there, then the files come in';
  const id = await page.evaluate((reason) => { const v = window.__mock.state, j = v.jobs.find((x) => x.user === v.me && x.state.state === 'running')!; j.state = { state: 'waiting', reason }; j.start_sent = true; window.__mock.push(); window.__ui.set({ job: j.spec.id, jobTab: 'wait' }); return j.spec.id; }, why);
  await expect(page.locator('main').getByText(why).first()).toBeVisible(); await expect(page.getByText(/^Needs /)).toHaveCount(0); await page.waitForTimeout(1500);
  expect(await page.evaluate((x) => window.__mock.state.jobs.find((j) => j.spec.id === x)!.state.state, id)).toBe('waiting');
  expect(await inspect(page)).toEqual([]); await page.screenshot({ path: 'test-results/held.png' });
  await page.locator('main').getByRole('button', { name: /^Stop/ }).first().click(); await expect(page.locator('#toast')).toContainText('given up'); expect(await last(page, 'stop_job')).toMatchObject({ job: id }); expect(errors).toEqual([]);
});
test('the line is lost and comes back', async ({ page }) => {
  await openApp(page, '');
  await page.evaluate(() => window.__mock.line(false)); await expect(page.getByRole('alert')).toContainText('No connection to the background program');
  await page.evaluate(() => window.__mock.line(true)); await expect(page.getByRole('alert')).toHaveCount(0); expect((await calls(page)).filter((m) => m === 'subscribe')).toHaveLength(2);
});
test('without the background program the window says so', async ({ page }) => { await page.goto('/?lost'); await expect(page.locator('h1')).toHaveText('The background program does not answer'); });
test('text from other PCs is never read as HTML', async ({ page }) => {
  const errors = await openApp(page, '');
  await page.evaluate(() => { const v = window.__mock.state, x = '<img src=x onerror=alert(1)>'; for (const p of v.pcs) { p.name = x; p.person = x; } for (const j of v.jobs) { j.spec.name = x; j.sharer_name = x; } window.__mock.push(); window.__mock.note(x); });
  await page.waitForTimeout(400); expect(await page.locator('img:not([src="icon.svg"])').count()).toBe(0); expect(errors).toEqual([]);
});
test('setup says when the disk is too full, and looks again', async ({ page }) => {
  const errors = await openApp(page, 'mode=new&nodisk=1', 'get', {}), d = inDialog(page), looks = async () => (await calls(page)).filter((m) => m === 'check_pc').length;
  await d.getByRole('button', { name: /^Give power/ }).click();
  await expect(d.getByRole('alert')).toContainText('15 GB of free disk'); await expect(d.getByRole('button', { name: 'New group' })).toBeDisabled();
  const before = await looks(); await d.getByRole('button', { name: 'look again' }).click(); await expect.poll(looks).toBe(before + 1);
  expect([...errors, ...await inspect(page), ...await contrast(page)]).toEqual([]); await page.screenshot({ path: 'test-results/setup-full.png' });
});
test('setup asks for the disk when there is more than one', async ({ page }) => {
  const errors = await openApp(page, 'mode=new&disks=3&nodisk=1&speed=5', 'get', {}), d = inDialog(page);
  await d.getByRole('button', { name: /^Give power/ }).click(); await expect(d.locator('h1')).toHaveText('Which disk should others use?');
  await expect(d.getByRole('button', { name: /^D: Data/ })).toHaveAttribute('aria-pressed', 'true'); await expect(d.getByRole('img', { name: 'Step 2 of 4' })).toBeVisible();
  await page.setViewportSize({ width: 1366, height: 768 }); await page.waitForTimeout(300); expect(await d.evaluate((e) => e.scrollHeight <= e.clientHeight + 1)).toBe(true);
  expect([...errors, ...await inspect(page), ...await contrast(page)]).toEqual([]); await page.screenshot({ path: 'test-results/setup-disk.png' });
  await d.getByRole('button', { name: /^C: Windows/ }).click(); await d.getByRole('button', { name: 'Continue' }).click(); await expect(d.getByRole('alert')).toContainText('choose another disk');
  await d.getByRole('button', { name: 'Back' }).click(); await d.getByRole('button', { name: /^E: Backup/ }).click(); await d.getByRole('button', { name: 'Continue' }).click();
  await expect(d.getByText('300 GB free on E:')).toBeVisible(); await d.getByRole('button', { name: 'New group' }).click();
  await expect.poll(() => last(page, 'install_space_on')).toEqual({ disk: 'E:' }); await expect(d.getByText('K7QM 2VXD 9HTR 4WBN PC3F 8LGY')).toBeVisible(); expect(await calls(page)).not.toContain('install_space');
});
test('who only gets power is not asked for a disk', async ({ page }) => {
  await openApp(page, 'mode=new&disks=3', 'get', {}); const d = inDialog(page);
  await d.getByRole('button', { name: /^Get power/ }).click(); await expect(d.getByRole('button', { name: 'New group' })).toBeVisible(); await expect(d.getByRole('img', { name: 'Step 2 of 3' })).toBeVisible();
});
test('a missing disk is one line on Give power, and it looks again', async ({ page }) => {
  const errors = await openApp(page, 'mode=both&alerts=away&stillaway=1', 'give');
  await expect(page.locator('main')).toContainText('Disk D: with the private Ubuntu is not here. Connect or unlock it.'); await expect(page.locator('header.top')).toContainText('Nobody can use this PC yet');
  await page.waitForTimeout(300); expect([...errors, ...await inspect(page), ...await contrast(page)]).toEqual([]); await page.screenshot({ path: 'test-results/disk-away.png' });
  await page.getByRole('button', { name: 'Look again' }).click(); await expect.poll(() => calls(page)).toContain('install_space'); await expect(page.getByText(/is not here yet/)).toBeVisible();
});
test('the agreement for a PC can be taken back', async ({ page }) => {
  await openApp(page, 'mode=both'); await show(page, { d: 'pc', peer: 'bilal' }); const d = inDialog(page);
  await d.getByRole('button', { name: 'Send nothing new here' }).click(); await expect(d.getByRole('button', { name: 'Let my projects go here' })).toBeVisible();
  expect(await last(page, 'agree_pc')).toEqual({ peer: 'bilal', yes: false });
});
test('Give power does not say On while the place for the jobs is missing', async ({ page }) => {
  await openApp(page, 'mode=both&alerts=setup', 'give');
  await expect(page.locator('header.top')).toContainText('Nobody can use this PC yet'); await expect(page.locator('header.top')).toContainText('Not ready');
  await page.getByRole('button', { name: 'Set it up' }).click(); await page.getByRole('button', { name: 'Install', exact: true }).click();
  await expect.poll(() => calls(page)).toContain('install_space');
});
