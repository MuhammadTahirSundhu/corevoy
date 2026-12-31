/** Made-up people, PCs and jobs for design work and tests. Never part of a release. */
import type { Alert, Entry, GroupView, JobKind, JobSpec, JobState, JobView, Kind, PcFacts, PcView, PeerId, Power, ProjectView, StateView } from '../api/types';
import { KINDS, sized } from '../lib/model';
import { fits, NONE } from '../lib/units';

export const now = () => Math.floor(Date.now() / 1000);
const DAY = 86400;
export type Who = 'omar' | 'sana';
export interface Options { as: Who; mode: 'borrow' | 'lend' | 'both' | 'none' | 'alone' | 'new'; alerts: string[]; many: boolean; bare: boolean; theme: 'system' | 'light' | 'dark' }

export function options(q: URLSearchParams): Options {
  const mode = (q.get('mode') ?? 'borrow') as Options['mode'];
  return {
    mode, as: mode === 'lend' || mode === 'both' ? 'sana' : 'omar', alerts: (q.get('alerts') ?? '').split(',').filter(Boolean),
    many: q.has('many'), bare: q.has('bare'), theme: (q.get('theme') ?? 'system') as Options['theme'],
  };
}

const facts = (cpu_name: string, cores: number, th: number, mhz: number, ramGb: number, more: Partial<PcFacts> = {}): PcFacts => ({
  cpu_name, cores, threads: th, cpu_max_mhz: mhz, ram_mib: ramGb * 1024, ram_mts: 3200, gpu_name: null, vram_mib: null, disk_total_mb: 512_000, disk_kind: 'SSD', net_kind: 'Wi-Fi', net_link_mbit: 866, is_laptop: false, ...more,
});
export const FACTS: Record<string, PcFacts> = {
  omar: facts('Intel Core i5-1135G7', 4, 8, 4200, 8, { is_laptop: true }),
  sana: facts('AMD Ryzen 7 5700G', 8, 16, 4600, 16, { net_kind: 'Ethernet', net_link_mbit: 1000, disk_total_mb: 1_000_000 }),
  bilal: facts('AMD Ryzen 9 7900', 12, 24, 5400, 32, { ram_mts: 5600, gpu_name: 'NVIDIA GeForce RTX 4070', vram_mib: 12288, net_kind: 'Ethernet', net_link_mbit: 2500, disk_total_mb: 2_000_000 }),
  hana: facts('Intel Core i7-1255U', 10, 12, 4700, 16, { is_laptop: true, ram_mts: null }),
};
export const PEOPLE: Record<string, [string, string]> = { omar: ['Omar', 'Laptop'], sana: ['Sana', 'Office PC'], bilal: ['Bilal', 'Studio PC'], hana: ['Hana', "Hana's laptop"], zain: ['Zain', 'Notebook'], ali: ['Ali', 'Home PC'] };
const LIMIT: Record<string, Power> = {
  sana: { threads: 10, ram_mib: 8192, vram_mib: 0, disk_mib: 40_960 }, bilal: { threads: 18, ram_mib: 20_480, vram_mib: 0, disk_mib: 102_400 },
  omar: { threads: 4, ram_mib: 3072, vram_mib: 0, disk_mib: 20_480 }, hana: NONE,
};

let n = 0;
export const newId = (p: string) => `${p}${++n}`;
export function job(user: PeerId, sharer: PeerId | null, kind: JobKind, state: JobState, more: Partial<JobView> & { name?: string; project?: string } = {}): JobView {
  const t = now(), need = KINDS[kind].need, { name, project, ...rest } = more;
  const spec: JobSpec = {
    id: newId('j'), name: name ?? '', kind, need, argv: { agent: ['claude'], tests: ['npm', 'test'], command: ['npm', 'run', 'build'], render: ['blender', '-b', 'scene.blend', '-a'], model: ['ollama', 'serve'] }[kind],
    env: [], cwd: '', project: project ?? null, interactive: kind === 'agent', tool: kind === 'agent' ? 'claude' : null, ports: kind === 'model' ? [11434] : [],
  };
  const over = ['done', 'failed', 'stopped'].includes(state.state), waits = state.state === 'waiting';
  return {
    spec, user, user_name: PEOPLE[user]?.[0] ?? 'Guest', sharer, sharer_name: sharer ? (PEOPLE[sharer]?.[1] ?? sharer) : null, state, created: t - 2400, started: waits ? null : t - 1452, ended: over ? t - 600 : null,
    ram_used_mib: waits || over ? null : Math.round(need.ram_mib * 0.7), sent_mb: waits ? 0 : 38.4, secs_left: state.state === 'copying' ? 12 : null, changed_files: 0, review_files: 0, local_ports: [], parts: null, cpu_secs: waits ? 0 : Math.round((over ? 852 : 1452) * need.threads * 0.7), start_sent: !waits && state.state !== 'copying', ...rest,
  };
}
const project = (id: string, name: string, path: string, more: Partial<ProjectView> = {}): ProjectView => ({
  id, name, path, tool: 'claude', test_command: 'npm test', copy_env: false, has_env: true, size_mb: 38.4, files: 1240, copies: [], week_cpu_secs: [2400, 5400, 1800, 7200, 9000, 600, 3600], last_run: now() - 1452, conflicts: 0, ...more,
});

const ALERTS: Record<string, (v: StateView) => Alert> = {
  join: () => ({ kind: 'join_request', pair: 'pair1', name: 'Home PC' }), conflict: () => ({ kind: 'conflict', count: 1 }), pc_off: () => ({ kind: 'pc_off', peer: 'bilal', name: 'Studio PC', jobs: 1 }),
  reconnecting: () => ({ kind: 'reconnecting', peer: 'bilal', name: 'Studio PC' }), disk_low: () => ({ kind: 'disk_low', free_mb: 9200 }), hot: () => ({ kind: 'hot', cpu_c: 94 }), nonstop: () => ({ kind: 'nonstop', peer: 'omar', name: 'Omar', hours: 6 }),
  restart: () => ({ kind: 'restart_planned', at: now() + 7200 }), battery: () => ({ kind: 'on_battery' }), busy: () => ({ kind: 'owner_busy' }), lease: () => ({ kind: 'lease_old', group: 'g1' }), wsl: () => ({ kind: 'wsl_stopped' }),
  deletes: (v) => ({ kind: 'review_files', job: v.jobs.find((j) => j.review_files)?.spec.id ?? '', count: 413 }),
  review: (v) => ({ kind: 'review_files', job: v.jobs.find((j) => j.review_files)?.spec.id ?? '', count: 1 }), log: () => ({ kind: 'log_changed' }), clock: () => ({ kind: 'clock_wrong', peer: 'bilal', name: 'Studio PC', secs: 18000 }),
};

export function world(o: Options): StateView {
  const t = now(), me = o.as, fresh = o.mode === 'new', alone = o.mode === 'alone' || fresh, member = (peer: string, role: 'owner' | 'member', d: number) => ({ peer, person: PEOPLE[peer]?.[0] ?? '', pc_name: PEOPLE[peer]?.[1] ?? '', role, joined: t - d * DAY, removed: null });
  const groups: GroupView[] = fresh ? [] : [
    { id: 'g1', name: 'Our team', personal: false, i_am_owner: true, valid_until: t + 7 * DAY, members: alone ? [member(me, 'owner', 1)] : [member('sana', 'owner', 60), member('omar', me === 'omar' ? 'owner' : 'member', 58), member('bilal', 'member', 30), member('hana', 'member', 12)] },
    ...(o.many ? [{ id: 'g2', name: 'My PCs', personal: true, i_am_owner: true, valid_until: t + 7 * DAY, members: [member(me, 'owner', 60)] }] : []),
  ];
  const projects: ProjectView[] = fresh || o.bare ? [] : [
    project('p1', 'My website', 'C:\\Work\\my-website', { copies: [['bilal', 38.4], ['sana', 38.4]] }), project('p2', 'Shop app', 'C:\\Work\\shop-app', { tool: 'codex', test_command: 'pnpm test', has_env: false, size_mb: 112, files: 3310, last_run: t - 2 * DAY }),
    project('p3', 'Product film', 'D:\\Films\\product', { test_command: '', has_env: false, size_mb: 940, files: 84, week_cpu_secs: [0, 0, 14000, 21000, 0, 0, 0], last_run: null }),
    ...(o.many ? Array.from({ length: 6 }, (_, i) => project(`q${i}`, `A project with a very long name number ${i + 1}`, `C:\\Users\\omar\\Documents\\Work\\Customers\\Year 2026\\a-project-with-a-very-long-name-${i + 1}`)) : []),
  ];
  const run: JobState = { state: 'running' }, jobs: JobView[] = [];
  if (!alone && !o.bare && o.mode !== 'none') {
    if (me === 'omar') {
      jobs.push(
        job('omar', 'bilal', 'agent', run, { name: 'My website', project: 'p1' }), job('omar', 'sana', 'tests', { state: 'copying', sent_mb: 12, total_mb: 38.4 }, { name: 'My website tests', project: 'p1', started: null }),
        job('omar', null, 'model', { state: 'waiting', reason: 'Waits for 12 GB RAM' }, { name: 'Shop app model', project: 'p2' }), job('omar', null, 'render', { state: 'waiting', reason: 'Waits for room on Studio PC' }, { name: 'Product film render', project: 'p3' }),
      );
    } else {
      jobs.push(job('omar', 'sana', 'agent', run), job('hana', 'sana', 'command', run), job('zain', 'sana', 'command', run));
      if (o.mode === 'both') jobs.push(job('sana', 'bilal', 'render', run, { name: 'Product film render', project: 'p3', parts: [112, 240], sharer_name: 'Studio PC' }));
    }
    jobs.push(
      job(me, 'bilal', 'tests', { state: 'done', exit_code: 0 }, { name: 'Shop app tests', project: 'p2', changed_files: 3, review_files: o.alerts.includes('deletes') ? 413 : o.alerts.includes('review') ? 1 : 0 }),
      job(me, 'bilal', 'command', { state: 'done', exit_code: 1 }, { name: 'My website command', project: 'p1' }), job(me, 'bilal', 'agent', { state: 'stopped', message: 'You stopped it' }, { name: 'Shop app', project: 'p2', changed_files: 12 }),
    );
    if (o.many) for (let i = 0; i < 14; i++) jobs.push(i % 3 ? job(me, 'bilal', 'tests', { state: 'done', exit_code: 0 }, { name: `A project with a very long name number ${i} tests`, project: 'p1', changed_files: i }) : job(me, 'sana', 'command', run, { name: `Nightly build of the big shop ${i}`, project: 'p2' }));
    if (o.alerts.includes('pc_off')) for (const j of jobs) if (j.sharer === 'bilal' && j.state.state === 'running') Object.assign(j, { state: { state: 'stopped', message: 'Studio PC went off' }, ended: t - 60 });
  }
  const pcs: PcView[] = (alone ? [me] : ['omar', 'sana', 'bilal', 'hana']).map((peer) => {
    const share = peer === me ? o.mode === 'lend' || o.mode === 'both' : peer === 'bilal' || peer === 'sana', off = peer === 'bilal' && o.alerts.includes('pc_off'), limit = LIMIT[peer] ?? NONE, away = off || (peer === 'hana' && me === 'omar');
    // `alerts=far`: one PC is reached through a relay.
    const link = peer === me || away ? null : peer === 'sana' && o.alerts.includes('far') ? { relay: true, near: false, delay_ms: 48, mbit: 21 } : { relay: false, near: true, delay_ms: peer === 'bilal' ? 4 : 7, mbit: peer === 'bilal' ? 412 : null };
    return {
      peer, name: PEOPLE[peer]?.[1] ?? '', person: PEOPLE[peer]?.[0] ?? '', mine: peer === me || (peer === 'bilal' && (o.alerts.includes('own') || o.alerts.includes('used'))), agreed: peer === me || !o.bare, online: !away, link, why_off: off ? 'gone' : away ? (o.alerts.includes('far') ? 'off_there' : 'only_here') : null, last_seen: off ? t - 300 : peer === 'hana' && me === 'omar' ? t - DAY : t, facts: FACTS[peer] ?? FACTS['omar']!,
      offer: { sharing: share && !off, why_not: share && !off ? null : off ? 'Off' : 'Shares nothing now', limit: share ? limit : NONE, free: share && !off ? limit : NONE, internet: true }, jobs: [],
    };
  });
  // The work of other people on the PCs that I can use.
  const bilal = pcs.find((p) => p.peer === 'bilal');
  if (bilal?.online && o.mode !== 'none' && !o.bare) bilal.jobs.push({ id: 'x1', user: me === 'omar' ? 'sana' : 'omar', person: me === 'omar' ? 'Sana' : 'Omar', name: '', kind: 'tests', power: KINDS.tests.need, state: run, started: t - 500, ram_used_mib: 3600, cpu_secs: 800 });
  const v: StateView = {
    direct: o.alerts.includes('used') ? {
      allowed: { peer: 'bilal', agents: false, since: t - 86400 },
      uses: [
        { id: 'd1', peer: 'bilal', here: true, kind: 'terminal', text: '', agent: false, since: t - 720, ended: null, code: null, why: null, percent: null },
        { id: 'd2', peer: 'bilal', here: true, kind: 'command', text: 'npm run build', agent: false, since: t - 40, ended: null, code: null, why: null, percent: null },
        { id: 'd3', peer: 'bilal', here: true, kind: 'get', text: 'C:\\Users\\omar\\Documents\\report.pdf', agent: false, since: t - 64, ended: t - 60, code: null, why: null, percent: 100 },
      ],
    } : { allowed: null, uses: [] },
    me, person: PEOPLE[me]?.[0] ?? '', pc_name: PEOPLE[me]?.[1] ?? '', version: '0.1.0', borrow: !fresh && (o.mode === 'borrow' || o.mode === 'both' || o.mode === 'alone'), lend: !fresh && me === 'sana', paused_until: null, paused: false,
    setup: o.alerts.includes('away') ? { state: 'disk_away', disk: 'D:' } : me === 'sana' && !o.alerts.includes('setup') ? { state: 'ready', space_version: '1' } : { state: 'missing', wsl: true, virtualization: true, disk_ok: true },
    settings: { start_with_windows: true, notices: true, auto_update: true, theme: o.theme, audit_days: 90, relay: { kind: o.alerts.includes('far') ? 'public' : 'off' }, agents: true },
    policy: { enabled: me === 'sana', mode: 'automatic', max: LIMIT[me] ?? NONE, gpu_pct: 90, reserve_ram_mib: me === 'sana' ? 4096 : 3072, internet: true, stay_awake: true, only_plugged_in: true, hours: Array<boolean>(24).fill(true), min_disk_free_mb: 20_000, weights: [], no_internet: [] },
    groups, passes: me === 'sana' && !alone ? [{ pass: { id: 'pass1', group: 'g1', giver: 'omar', guest: 'zain', guest_name: 'Zain', sharer: 'sana', limit: { threads: 2, ram_mib: 2048, vram_mib: 0, disk_mib: 5120 }, not_before: t - DAY, expires: t + 3 * DAY }, giver: 'Omar', sharer_name: 'Office PC', cancelled: false, used: { ...NONE, threads: 2, ram_mib: 1433 } }] : [],
    invite: null, pairs: [], pcs, jobs, projects, conflicts: 0, alerts: [], plan: { kind: 'testing', trial_ends: null, team_allowed: true }, claude: { installed: true, hook_on: !o.alerts.includes('claude'), asked: !o.alerts.includes('claude'), open_sessions: 1 },
    week: fresh || o.bare ? [] : [
      ...(o.mode === 'lend' ? [] : [{ peer: 'bilal', name: 'Studio PC', gave: false, done: 14, failed: 2, cpu_secs: [2400, 5400, 1800, 7200, 9000, 0, 0] }, ...(me === 'sana' ? [] : [{ peer: 'sana', name: 'Office PC', gave: false, done: 5, failed: 0, cpu_secs: [0, 1800, 0, 3600, 900, 0, 0] }])]),
      ...(me === 'sana' ? [{ peer: 'omar', name: 'Laptop', gave: true, done: 9, failed: 1, cpu_secs: [3600, 1200, 5400, 0, 6300, 0, 0] }] : []),
    ] as StateView['week'],
    agents: ['Claude Code', 'Codex', 'Cursor'].map(name => ({ name, added: true, problem: null })),
  };
  if (o.alerts.includes('join')) v.pairs.push({ id: 'pair1', words: ['river', 'lamp', 'tiger'], person: 'Ali', pc_name: 'Home PC', mine_to_approve: true, state: 'compare' });
  if (o.alerts.includes('conflict')) { v.conflicts = 1; const p = v.projects[0]; if (p) p.conflicts = 1; }
  v.alerts = o.alerts.flatMap((a) => { const f = ALERTS[a]; return f ? [f(v)] : []; });
  return settle(v);
}

/** Jobs decide what is free. The same rule as in the real program: the limit less what runs. */
export function settle(v: StateView): StateView {
  const live = v.jobs.filter((j) => !['waiting', 'done', 'failed', 'stopped'].includes(j.state.state));
  for (const pc of v.pcs) {
    const others = pc.jobs.filter((j) => j.id.startsWith('x'));
    pc.jobs = [...others, ...live.filter((j) => j.sharer === pc.peer).map((j) => ({ id: j.spec.id, user: j.user, person: j.user_name, name: j.user === v.me ? j.spec.name : '', kind: j.spec.kind, power: j.spec.need, state: j.state, started: j.started, ram_used_mib: j.ram_used_mib, cpu_secs: 600 }))];
    if (pc.peer === v.me) {
      const on = v.lend && !v.paused && v.policy.enabled;
      pc.offer = { ...pc.offer, sharing: on, why_not: on ? null : v.paused ? 'Paused' : 'Shares nothing now', limit: on ? v.policy.max : NONE, internet: v.policy.internet };
    }
    const used = pc.jobs.reduce((s, j) => ({ threads: s.threads + j.power.threads, ram_mib: s.ram_mib + j.power.ram_mib, vram_mib: s.vram_mib + j.power.vram_mib, disk_mib: 0 }), NONE), l = pc.offer.limit;
    pc.offer = { ...pc.offer, free: pc.offer.sharing ? { threads: Math.max(0, l.threads - used.threads), ram_mib: Math.max(0, l.ram_mib - used.ram_mib), vram_mib: Math.max(0, l.vram_mib - used.vram_mib), disk_mib: l.disk_mib } : NONE };
  }
  return v;
}
export const room = (v: StateView, need: Power, wish: PeerId | null) => v.pcs.filter((p) => p.peer !== v.me && p.online && p.offer.sharing && fits(sized(need, p), p.offer.free) && (!wish || p.peer === wish)).sort((a, b) => b.offer.free.ram_mib - a.offer.free.ram_mib)[0];

export function log(v: StateView, count: number): Entry[] {
  const t = now(), rows: [Kind, string, string, string, string, boolean][] = [
    ['job', 'omar', 'Omar started a job', '2 threads, 3 GB RAM', 'bilal', true], ['file', 'omar', 'Files copied', '1240 files, 38.4 MB', 'bilal', true], ['power', 'sana', 'Power limit changed', '8 GB RAM', 'sana', true],
    ['access', 'sana', 'Bilal joined', 'Approved by Sana', 'sana', true], ['job', 'omar', 'Omar finished a job', 'Code 0, 24 min', 'bilal', true], ['problem', 'omar', 'A job failed', 'Code 1', 'bilal', false], ['access', 'omar', 'Omar gave Zain a pass', '2 GB RAM, until Sunday', 'sana', true], ['file', 'omar', '3 files came back', 'One was joined', 'omar', true],
  ];
  return Array.from({ length: count }, (_, i) => {
    const [kind, who, what, detail, pc, ok] = rows[i % rows.length]!;
    return { seq: count - i, at: t - 300 - i * 2300, kind, who: PEOPLE[who]?.[0] ?? who, who_peer: who, pc, what, detail, ok, job: kind === 'job' ? 'j1' : null, cpu_pct: 20 + ((i * 17) % 60), ram_pct: 40 + ((i * 7) % 40), app_version: v.version, prev: 'a'.repeat(64), hash: 'b'.repeat(64) };
  });
}
