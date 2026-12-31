/** A stand-in for the background program. Used by `npm run dev` and the window tests. Never part of a release. */
import type { Event, Transport } from '../api/api';
import type { Answer, Method, Params } from '../api/methods';
import type { Conflict, DirectUse, DiskView, FileChange, FileVersion, JobView, PcMetrics, PsError, StateView } from '../api/types';
import { KINDS, sized } from '../lib/model';
import { job, log, newId, now, options, PEOPLE, room, settle, world } from './world';
const DISKS = [
  { letter: 'C:', name: 'Windows', total_mb: 512_000, free_mb: 214_000, here: true }, { letter: 'D:', name: 'Data', total_mb: 1_000_000, free_mb: 612_000, here: false }, { letter: 'E:', name: 'Backup', total_mb: 500_000, free_mb: 300_000, here: false },
];

type Handlers = { [M in Method]: (p: Params<M>) => Answer<M> };
const fail = (code: 'not_allowed' | 'no_room' | 'not_found' | 'bad_input' | 'not_ready', detail: string): never => { throw { code, detail } satisfies PsError; };
const copy = <T>(x: T): T => structuredClone(x);
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

export function mockTransport(q = new URLSearchParams(location.search)): Transport {
  const o = options(q), speed = Number(q.get('speed') ?? 1), v: StateView = world(o), entries = log(v, o.many ? 240 : 36), output = new Map<string, string>(), calls: { method: string; params: unknown }[] = [], tick: Record<string, PcMetrics> = {};
  let send: (e: Event) => void = () => undefined, link: (l: string) => void = () => undefined, tries = 5, up = true, slow = false, cleanable = 6400;
  const files = new Map<string, FileChange[]>();
  let conflicts: Conflict[] = v.conflicts ? [{ id: 'c1', job: v.jobs[0]?.spec.id ?? 'j1', project: 'p1', path: 'src/pages/checkout.tsx', mine: 'export const limit = 10;\nexport const pay = true;\n', theirs: 'export const limit = 25;\nexport const pay = true;\n', at: now() }] : [];
  const push = () => { settle(v); if (up) send({ event: 'state', data: copy(v) }); };
  const note = (text: string, good = true) => send({ event: 'notice', data: { text, good, at: now() } });
  const find = (id: string): JobView => v.jobs.find((j) => j.spec.id === id) ?? fail('not_found', 'this job');
  const group = (id: string) => v.groups.find((g) => g.id === id) ?? fail('not_found', 'this group');
  const write = (id: string, data: string) => { output.set(id, ((output.get(id) ?? '') + data).slice(-200_000)); send({ event: 'output', data: { job: id, data, err: false } }); };
  const over = (j: JobView) => ['done', 'failed', 'stopped'].includes(j.state.state);
  const invite = (for_pass: boolean) => (v.invite = { code: '482917', link: 'corevoy://join/8Qm2VxdK7QpLr3', expires: now() + 600, link_expires: now() + 3600, everywhere: v.settings.relay.kind !== 'off' && !o.alerts.includes('noserver'), for_pass });
  const clear = (kind: string) => { v.alerts = v.alerts.filter((a) => a.kind !== kind); };

  const TEXT: Record<string, string> = {
    agent: '\u001b[1mClaude Code\u001b[0m\r\nWorking in /work/my-website\r\n\r\n> fix the checkout page\r\nI read 4 files and run the tests now.\r\n', tests: '\u001b[36m> npm test\u001b[0m\r\n\r\n \u001b[32m✓\u001b[0m cart.test.ts (12 tests)\r\n \u001b[32m✓\u001b[0m checkout.test.ts (31 tests)\r\n',
    render: 'Fra:112 Mem:4210M | Sample 64/128\r\n', model: 'Listening on 0.0.0.0:11434\r\n', command: '> npm run build\r\nbuilding for production...\r\n',
  };
  const prompt = (j: JobView) => `\u001b[32mdev@${(j.sharer_name ?? 'pc').toLowerCase().replace(/ /g, '-')}\u001b[0m:${j.spec.project ? '/work' : '~'}$ `, shell = (j: JobView) => j.spec.kind === 'command' && j.spec.interactive, typed = new Map<string, string>();
  const directEnd = (id: string, code: number | null, why: string | null = null) => { const u = v.direct.uses.find((x) => x.id === id); if (u && u.ended === null) { Object.assign(u, { ended: now(), code, why }); push(); } };
  const direct = (peer: string, kind: DirectUse['kind'], text: string, ended = false): string => {
    const id = newId('d');
    v.direct.uses.unshift({ id, peer, here: false, kind, text, agent: false, since: now(), ended: ended ? now() : null, code: null, why: null, percent: ended ? 100 : null });
    return id;
  };
  const there = (peer: string) => { if (!v.pcs.find((p) => p.peer === peer)?.mine) fail('not_allowed', 'This is not one of your own PCs. Only those can be used directly'); if (o.alerts.includes('directoff')) fail('not_allowed', 'Direct use is off there'); };
  const sent = new Set(['report.pdf']);
  /** A made-up shell: it only knows a few words. */
  const key = (id: string, data: string) => {
    if (v.direct.uses.some((u) => u.id === id)) {
      for (const c of data) {
        if (c !== '\r') { typed.set(id, (typed.get(id) ?? '') + c); write(id, c); continue; }
        const line = (typed.get(id) ?? '').trim(); typed.delete(id);
        if (line === 'exit') { write(id, '\r\n'); return directEnd(id, 0); }
        write(id, `\r\n${line ? `${line}: done\r\n` : ''}PS C:\\Users\\bilal> `);
      }
      return;
    }
    const j = find(id);
    if (!shell(j)) return write(id, data === '\r' ? '\r\n' : data);
    for (const c of data) {
      if (c !== '\r') { typed.set(id, (typed.get(id) ?? '') + c); write(id, c); continue; }
      const line = (typed.get(id) ?? '').trim(); typed.delete(id);
      write(id, '\r\n');
      if (line === 'exit') { Object.assign(j, { state: { state: 'done', exit_code: 0 }, ended: now(), ram_used_mib: null }); return push(); }
      write(id, (line === 'nproc' ? '2\r\n' : line ? `${line}: done\r\n` : '') + prompt(j));
    }
  };
  for (const j of v.jobs) if (j.user === v.me && j.state.state !== 'waiting') output.set(j.spec.id, (TEXT[j.spec.kind] ?? '') + (j.state.state === 'done' ? '\r\n140 passed (24.1 s)\r\n' : ''));
  const changes = (id: string) => {
    const j = find(id), names: [string, FileChange['kind'], boolean][] = [['src/pages/checkout.tsx', 'merged', false], ['src/cart/total.ts', 'changed', false], ['src/cart/total.test.ts', 'added', false], ['tools/build.exe', 'added', true], ['old/list.ts', 'deleted', false]];
    if (!files.has(id)) files.set(id, Array.from({ length: j.changed_files }, (_, i) => { const [path, kind] = names[i % 3]!; return { path: i < 3 ? path : path.replace('src', `src/part${i}`), kind, needs_review: false, added: 12, removed: 3 } as FileChange; }).concat(j.review_files ? [{ path: names[3]![0], kind: 'added', needs_review: true, added: null, removed: null }] : []).concat(Array.from({ length: Math.max(0, j.review_files - 1) }, (_, i) => ({ path: `src/old/part${i + 1}.ts`, kind: 'deleted', needs_review: true, added: 0, removed: 20 }) as FileChange)));
    return files.get(id) ?? [];
  };
  const answer = (id: string, paths: string[], accept: boolean) => {
    const all = new Set(paths);
    files.set(id, changes(id).flatMap((f) => (!all.has(f.path) ? [f] : accept ? [{ ...f, needs_review: false }] : [])));
    const n = changes(id).filter((f) => f.needs_review).length; find(id).review_files = n; for (const a of v.alerts) if (a.kind === 'review_files') a.count = n; if (!n) clear('review_files');
  };
  const begin = (j: JobView, wish: string | null) => {
    const pc = room(v, j.spec.need, wish);
    if (!pc) { j.state = { state: 'waiting', reason: wish ? `Waits for room on ${PEOPLE[wish]?.[1] ?? wish}` : 'Waits for room' }; return; }
    j.spec.need = sized(j.spec.need, pc);
    Object.assign(j, { sharer: pc.peer, sharer_name: pc.name, state: { state: 'copying', sent_mb: 0, total_mb: 38.4 }, secs_left: null });
    settle(v);
  };
  /** One step of every job, once a second. */
  const step = () => {
    let moved = false;
    for (const j of v.jobs) {
      if (j.user !== v.me || over(j)) continue;
      const age = now() - (j.started ?? j.created);
      if (j.state.state === 'copying') {
        const sent = j.state.sent_mb + 8 * speed;
        j.start_sent ||= sent >= j.state.total_mb; j.state = sent < j.state.total_mb ? { ...j.state, sent_mb: Number(sent.toFixed(1)) } : { state: 'running' };
        j.secs_left = j.state.state === 'copying' ? Math.ceil((j.state.total_mb - sent) / (8 * speed)) : null;
        if (j.state.state === 'running') { j.started = now(); j.ram_used_mib = Math.round(j.spec.need.ram_mib * 0.6); if (j.spec.ports[0]) j.local_ports = [[j.spec.ports[0], j.spec.ports[0]]]; write(j.spec.id, shell(j) ? prompt(j) : (TEXT[j.spec.kind] ?? '')); }
        moved = true;
      } else if (j.state.state === 'running' && j.parts) { j.parts = [Math.min(j.parts[1], j.parts[0] + 1), j.parts[1]]; moved = true; if (j.parts[0] === j.parts[1]) j.state = { state: 'returning' }; }
      else if (j.state.state === 'running' && j.spec.kind === 'tests' && age * speed > 14) { j.state = { state: 'returning' }; moved = true; }
      else if (j.state.state === 'returning') { Object.assign(j, { state: { state: 'done', exit_code: 0 }, ended: now(), changed_files: 3, ram_used_mib: null }); write(j.spec.id, '\r\n140 passed (24.1 s)\r\n'); note(`${j.spec.name || 'Job'} finished`); moved = true; }
      else if (j.state.state === 'waiting' && !j.start_sent && room(v, j.spec.need, j.sharer)) { begin(j, j.sharer); moved = true; }
    }
    if (v.setup.state === 'installing') {
      const pct = Math.min(100, v.setup.pct + 20 * speed);
      v.setup = pct >= 100 ? { state: 'ready', space_version: '1' } : { state: 'installing', pct, step: pct < 40 ? 'Loading Ubuntu' : pct < 80 ? 'Setting it up' : 'Testing it' };
      moved = true;
    }
    if (moved) push();
  };
  const measure = () => {
    const t = now(), wave = (i: number, a: number, b: number) => a + (b - a) * (0.5 + 0.35 * Math.sin(t / 7 + i) + 0.15 * Math.sin(t / 2.3 + i * 2));
    const list = v.pcs.filter((p) => p.online).map((p, i): [string, PcMetrics] => {
      const f = p.facts, th = p.jobs.reduce((s, j) => s + j.power.threads, 0), shared = Math.min(95, (th / f.threads) * 100 * wave(i, 0.6, 0.95)), ramShared = Math.round(p.jobs.reduce((s, j) => s + (j.ram_used_mib ?? 0), 0)), cpu = Math.min(100, shared + wave(i, 6, 22)), known = p.peer !== 'omar';
      return [p.peer, {
        at: t, cpu_pct: Math.round(cpu * 10) / 10, cpu_shared_pct: Math.round(shared * 10) / 10, cpu_mhz: Math.round(wave(i, 2100, (f.cpu_max_mhz ?? 4000) * 0.9)), cpu_c: known ? Math.round(wave(i, 48, 66)) : null, ram_used_mib: Math.round(Math.min(f.ram_mib * 0.97, f.ram_mib * 0.34 + ramShared + wave(i, 0, 300))), ram_shared_mib: ramShared,
        gpu_pct: f.gpu_name ? Math.round(wave(i, 20, 70)) : null, vram_used_mib: f.vram_mib ? Math.round(wave(i, 1500, 6400)) : null, gpu_c: f.gpu_name ? 61 : null, disk_free_mb: Math.round(f.disk_total_mb * 0.42), disk_read_mbs: Math.round(wave(i, 0, 60) * 10) / 10, disk_write_mbs: Math.round(wave(i + 1, 0, 30) * 10) / 10,
        net_down_mbit: Math.round(wave(i, 1, 90) * 10) / 10, net_up_mbit: Math.round(wave(i + 2, 0, 25) * 10) / 10, delay_ms: p.peer === v.me ? null : Math.round(wave(i, 2, 9)), power_w: known ? Math.round(wave(i, 45, 120)) : null, battery_pct: f.is_laptop ? 74 : null, on_battery: false,
      }];
    });
    for (const [k, m] of list) tick[k] = m;
    if (up && !slow) send({ event: 'metrics', data: { pcs: list } });
  };

  const disk = (): DiskView => ({ total_mb: 1_000_000, free_mb: 412_000 + (6400 - cleanable), space_file_mb: 24_600, people: v.lend ? [['omar', 'Omar', 5200], ['hana', 'Hana', 2100]] : [], cleanable_mb: cleanable });
  const nothing = () => null;
  const h: Handlers = {
    subscribe: () => copy(settle(v)), get_state: () => copy(v), resize_job: nothing, agents_on: () => v.settings.agents, make_report: () => `Corevoy ${v.version}\nWindows 11\nSpace: ${v.setup.state}\nPCs: ${v.pcs.length}\nNo names, no files, no code.`,
    set_profile: (p) => { if (!p.person.trim() || !p.pc_name.trim()) fail('bad_input', 'a name is empty'); v.person = p.person; v.pc_name = p.pc_name; const m = v.pcs.find((x) => x.peer === v.me); if (m) Object.assign(m, { person: p.person, name: p.pc_name }); for (const g of v.groups) for (const x of g.members) if (x.peer === v.me) Object.assign(x, p); return null; },
    set_roles: (p) => { if (p.lend && v.setup.state !== 'ready') fail('not_ready', 'install the private Ubuntu first'); v.borrow = p.borrow; v.lend = p.lend; return null; },
    set_policy: (p) => { v.policy = p.policy; return null; },
    pause: (p) => { v.paused = true; v.paused_until = p.until; if (!p.finish) v.jobs = v.jobs.filter((j) => j.user === v.me); return null; }, resume: () => { v.paused = false; v.paused_until = null; return null; },
    set_settings: (p) => { v.settings = p.settings; return null; }, check_pc: () => ({ windows_ok: true, wsl: true, virtualization: !q.has('novt'), disk_free_mb: q.has('nodisk') ? 9_000 : 214_000, ready: !q.has('novt'), disks: DISKS.slice(0, Number(q.get('disks') ?? 1)).map((d) => (d.here && q.has('nodisk') ? { ...d, free_mb: 9_000 } : d)) }),
    install_space_on: (p) => { if (!DISKS.some((d) => d.letter === p.disk)) fail('not_allowed', 'this disk cannot be used'); v.setup = { state: 'installing', step: 'Loading Ubuntu', pct: 0 }; return null; },
    install_space: () => { if (v.setup.state === 'disk_away' && q.has('stillaway')) fail('not_ready', `disk ${v.setup.disk} is not here yet`); v.setup = { state: 'installing', step: 'Loading Ubuntu', pct: 0 }; return null; }, remove_space: () => { v.setup = { state: 'missing', wsl: true, virtualization: true, disk_ok: true }; v.lend = false; return null; },
    create_group: (p) => { const id = newId('g'); v.groups.push({ id, name: p.name, personal: p.personal, i_am_owner: true, valid_until: now() + 604_800, members: [{ peer: v.me, person: v.person, pc_name: v.pc_name, role: 'owner', joined: now(), removed: null }] }); return { id, recovery_code: 'K7QM 2VXD 9HTR 4WBN PC3F 8LGY' }; },
    invite: (p) => { group(p.group); return copy(invite(false)); }, cancel_invite: () => { v.invite = null; return null; },
    join: (p) => {
      const text = p.code_or_link.trim();
      if (text !== '482917' && !text.startsWith('corevoy://')) { tries--; throw { code: 'wrong_code', detail: { tries_left: Math.max(0, tries) } } satisfies PsError; }
      // Two links for tests: a PC in another network, and one that cannot be reached from outside.
      if (text.includes('/far') && v.settings.relay.kind === 'off') throw { code: 'not_reachable', detail: 'the PC of the invite is not in this network. Turn on "Over the internet" here' } satisfies PsError;
      if (text.includes('/closed')) throw { code: 'not_reachable', detail: 'the PC of the invite is not in this network. Turn on "Over the internet" there and make a new link' } satisfies PsError;
      const pair = { id: newId('pair'), words: ['river', 'lamp', 'tiger'] as [string, string, string], person: 'Sana', pc_name: 'Office PC', mine_to_approve: false, state: 'compare' as const };
      v.pairs = [...v.pairs, pair];
      return copy(pair);
    },
    approve_pair: (p) => {
      const pair = v.pairs.find((x) => x.id === p.pair) ?? fail('not_found', 'this request');
      if (p.yes && !pair.mine_to_approve) fail('not_allowed', 'the group owner does this');
      if (p.yes) v.groups[0]?.members.push({ peer: 'ali', person: pair.person, pc_name: pair.pc_name, role: 'member', joined: now(), removed: null });
      v.pairs = v.pairs.filter((x) => x !== pair); v.invite = null; clear('join_request');
      return null;
    },
    remove_member: (p) => { const m = group(p.group).members.find((x) => x.peer === p.peer); if (m) m.removed = now(); return null; }, restore_member: (p) => { const m = group(p.group).members.find((x) => x.peer === p.peer); if (m) m.removed = null; return null; },
    set_owner: (p) => { const m = group(p.group).members.find((x) => x.peer === p.peer); if (m) m.role = p.owner ? 'owner' : 'member'; return null; }, leave_group: (p) => { v.groups = v.groups.filter((g) => g.id !== p.group); return null; },
    use_recovery: (p) => { if (!p.code.startsWith('K7QM')) fail('bad_input', 'this is not the code of this group'); group(p.group).i_am_owner = true; clear('lease_old'); return null; },
    create_pass: (p) => { v.passes.push({ pass: { id: newId('pass'), group: p.group, giver: v.me, guest: '', guest_name: '', sharer: p.sharer, limit: p.limit, not_before: now(), expires: p.expires }, giver: v.person, sharer_name: PEOPLE[p.sharer]?.[1] ?? '', cancelled: false, used: { threads: 0, ram_mib: 0, vram_mib: 0, disk_mib: 0 } }); return { ...copy(invite(true)), for_pass: true }; },
    cancel_pass: (p) => { v.passes = v.passes.filter((x) => x.pass.id !== p.pass); v.jobs = v.jobs.filter((j) => j.user !== 'zain'); return null; },
    add_project: (p) => {
      if (!/^[a-z]:\\/i.test(p.path)) fail('bad_input', 'this folder does not exist');
      if (v.projects.some((x) => x.path === p.path)) fail('bad_input', 'this folder is already a project');
      v.projects.push({ id: newId('p'), name: p.path.split('\\').pop() || p.path, path: p.path, tool: 'claude', test_command: 'npm test', copy_env: false, has_env: false, size_mb: 12, files: 210, copies: [], week_cpu_secs: [0, 0, 0, 0, 0, 0, 0], last_run: null, conflicts: 0 });
      return null;
    },
    remove_project: (p) => { v.projects = v.projects.filter((x) => x.id !== p.project); return null; }, set_project: (p) => { const x = v.projects.find((y) => y.id === p.project) ?? fail('not_found', 'this project'); Object.assign(x, { tool: p.tool, test_command: p.test_command, copy_env: p.copy_env }); return null; },
    delete_copy: (p) => { const x = v.projects.find((y) => y.id === p.project); if (x) x.copies = x.copies.filter(([peer]) => peer !== p.sharer); return null; },
    list_changes: (p) => copy(changes(p.job)), list_conflicts: () => copy(conflicts), resolve_conflict: (p) => { conflicts = conflicts.filter((c) => c.id !== p.conflict); v.conflicts = conflicts.length; for (const x of v.projects) x.conflicts = 0; if (!conflicts.length) clear('conflict'); return null; },
    list_versions: () => Array.from({ length: 7 }, (_, i): FileVersion => ({ id: `v${i}`, path: ['src/pages/checkout.tsx', 'src/cart/total.ts', 'README.md'][i % 3]!, at: now() - 4000 * (i + 1), size: 2400 + i * 311, job: null })), restore_version: nothing,
    review_file: (p) => { answer(p.job, [p.path], p.accept); return null; },
    review_files: (p) => {
      if (!p.paths.length || p.paths.length > 1000) fail('bad_input', '1 to 1000 files in one request');
      // One file is in use, so that this case is seen too.
      const stuck = p.accept ? p.paths.filter((x) => x.endsWith('/part7.ts')) : [], all = p.paths.filter((x) => !stuck.includes(x));
      answer(p.job, all, p.accept);
      return { done: all.length, failed: stuck.map((path) => ({ path, error: { code: 'internal', detail: 'the file is in use' } })) };
    },
    agree_pc: (p) => { const pc = v.pcs.find((x) => x.peer === p.peer); if (pc) pc.agreed = p.yes; return null; },
    start_job: (p) => {
      const to = v.pcs.filter((x) => x.peer !== v.me && x.offer.sharing && (!p.sharer || x.peer === p.sharer));
      if ((p.project || p.tool) && to.length && !to.some((x) => x.agreed)) fail('not_allowed', `Not sent yet: the owner of "${to[0]!.name}" can read what you send there`);
      if (!p.argv.length) fail('bad_input', 'the command is empty');
      if (p.frames && !p.argv.some((a) => /\{(first|last|frame)\}/.test(a)) && !/^blender/.test(p.argv[0] ?? '')) fail('bad_input', 'write {first} and {last} in the command');
      const j = job(v.me, p.sharer, p.kind, { state: 'waiting', reason: 'Waits for room' }, { name: p.name, project: p.project ?? undefined, created: now(), started: null, sent_mb: 0, parts: p.frames ? [0, p.frames.last - p.frames.first + 1] : null });
      Object.assign(j.spec, { argv: p.argv, interactive: p.interactive, tool: p.tool, ports: p.ports, need: p.need ?? KINDS[p.kind].need });
      begin(j, p.sharer);
      v.jobs.unshift(j);
      return j.spec.id;
    },
    stop_job: (p) => { const j = find(p.job); if (j.user !== v.me) v.jobs = v.jobs.filter((x) => x !== j); else if (j.state.state === 'waiting' && !j.start_sent) v.jobs = v.jobs.filter((x) => x !== j); else Object.assign(j, { state: { state: 'stopped', message: 'You stopped it' }, ended: now(), ram_used_mib: null }); return null; },
    continue_job: (p) => { const j = find(p.job); Object.assign(j, { started: null, ended: null, created: now() }); begin(j, j.sharer); return p.job; },
    rerun_job: (p) => { const j = find(p.job); Object.assign(j, { started: null, ended: null, sharer: null, sharer_name: null, created: now() }); begin(j, null); return null; },
    job_output: (p) => output.get(p.job) ?? '', job_input: (p) => { key(p.job, p.data); return null; },
    list_audit: (p) => entries.filter((e) => (!p.kind || e.kind === p.kind) && (p.before === null || e.seq < p.before)).slice(0, p.limit), check_audit: () => (o.alerts.includes('log') ? { ok: false, entries: entries.length, first_bad: 12 } : { ok: true, entries: entries.length, first_bad: null }),
    direct_on: (p) => { v.direct.allowed = { ...p, since: now() }; return null; },
    direct_off: () => { v.direct.allowed = null; for (const u of v.direct.uses) if (u.here) directEnd(u.id, null, 'Stopped here'); return null; },
    direct_hello: (p) => { there(p.peer); return { user: 'bilal', home: 'C:\\Users\\bilal', windows: true, agents: false }; },
    direct_run: (p) => {
      there(p.peer);
      const id = direct(p.peer, p.command === null ? 'terminal' : 'command', p.command ?? '');
      if (p.command === null) write(id, 'PS C:\\Users\\bilal> '); else { write(id, `${p.command}: works\r\n`); if (!p.command.startsWith('sleep')) setTimeout(() => directEnd(id, 0), 400); }
      return id;
    },
    direct_list: (p) => {
      there(p.peer);
      if (!p.path) return { path: '', up: null, items: ['C:\\', 'D:\\'].map((path) => ({ name: path, path, folder: true, size: 0, changed: null })), more: false };
      const root = p.path.replace(/\\$/, ''), cut = root.lastIndexOf('\\'), item = (name: string, folder: boolean, size = 0) => ({ name, path: `${root}\\${name}`, folder, size, changed: now() - 3600 });
      return { path: p.path, up: cut < 0 ? '' : cut === 2 ? root.slice(0, 3) : root.slice(0, cut), items: [...['Desktop', 'Documents', 'Downloads', 'Pictures', 'projects'].map((n) => item(n, true)), item('notes.txt', false, 1840), item('report.pdf', false, 2_400_000), item('holiday-pictures-of-the-whole-family-in-the-north-2026.zip', false, 812_000_000)], more: false };
    },
    direct_get: (p) => { there(p.peer); direct(p.peer, 'get', p.path, true); return `C:\\Users\\omar\\Downloads\\${p.path.split('\\').pop()}`; },
    direct_put: (p) => { there(p.peer); const name = p.path.split('\\').pop() ?? ''; if (sent.has(name) && !p.replace) return false; direct(p.peer, 'put', p.path, true); return true; },
    direct_stop: (p) => { directEnd(p.id, null, 'Stopped'); return null; },
    disk_use: disk, clean_disk: () => { cleanable = 0; clear('disk_low'); return disk(); }, claude_hook: (p) => { v.claude = { ...v.claude, asked: true, hook_on: p.enable }; return null; },
  };
  const READS = new Set<string>(['subscribe', 'get_state', 'resize_job', 'job_input', 'job_output', 'list_audit', 'check_audit', 'disk_use', 'list_changes', 'list_conflicts', 'list_versions', 'check_pc', 'direct_hello', 'direct_list', 'make_report', 'restore_version']);

  Object.assign(window, {
    __calls: calls,
    __mock: {
      state: v, push, note, link: (l: string) => link(l), end: (id: string) => { Object.assign(find(id), { state: { state: 'done', exit_code: 0 }, ended: now() }); push(); }, tick,
      slow: (on: boolean) => { slow = on; },
      line: (open: boolean) => { up = open; send({ event: 'line', data: open ? 'open' : 'lost' }); },
    },
  });
  return {
    async call(method, params) {
      await wait(Number(q.get('wait') ?? 25));
      if (!up) throw { code: 'not_ready', detail: 'the background program does not answer' } satisfies PsError;
      calls.push({ method, params: copy(params ?? null) });
      const f = h[method as Method] as ((p: unknown) => unknown) | undefined;
      if (!f) fail('bad_input', `unknown method ${method}`);
      const answer = f?.(copy(params));
      if (!READS.has(method)) push();
      return answer;
    },
    async listen(on) {
      send = on;
      if (q.has('lost')) return on({ event: 'line', data: 'lost' });
      on({ event: 'line', data: 'open' });
      // Numbers from the last minute, so the lines are not empty in a picture.
      const real = Date.now;
      for (let i = 60; i > 0; i--) { Date.now = () => real() - i * 1000; measure(); }
      Date.now = real;
      if (!q.has('still')) { setInterval(measure, 1000); setInterval(step, 1000); } else setInterval(() => { if (up) send({ event: 'metrics', data: { pcs: [] } }); }, 1000);
    },
    async onLink(on) { link = on; const l = q.get('link'); if (l) setTimeout(() => on(l), 60); },
    pickFile: async () => 'C:\\Work\\report.pdf', pickFolder: async () => 'C:\\Work\\new-project', openInstalledApps: async () => { calls.push({ method: 'openInstalledApps', params: null }); },
  };
}
