import { call, connect, type Event } from '../api/api';
import type { AiTool, Alert, GroupId, InviteView, JobId, PcMetrics, PeerId, ProjectId, SharePolicy, StateView } from '../api/types';
import { calm, SHORT, type Links, type Memo } from '../lib/calm';
import { harmless, noteFault } from '../lib/crash';
import { alertKey, type Choice } from '../lib/model';
import { createStore, keepSame, useStore } from '../lib/store';

/* ---------- what the background program tells us ---------- */
export interface App {
  /** slow: connected, but no news for a while. lost: no line to the background program. Both keep the last picture. */
  line: 'opening' | 'open' | 'slow' | 'lost';
  state: StateView | null; links: Links;
  /** Counts the times the line was opened: text that was missed is then read again. */
  opened: number;
}
export const app = createStore<App>({ line: 'opening', state: null, links: {}, opened: 0 });

/** Only used below <Ready>, where a state is always there. */
export function useApp<R>(pick: (v: StateView) => R): R {
  return useStore(app, (a) => {
    if (!a.state) throw new Error('No state yet');
    return pick(a.state);
  });
}
export const view = (): StateView => {
  const v = app.get().state;
  if (!v) throw new Error('No state yet');
  return v;
};

export interface Seen { now: PcMetrics; own: number[]; shared: number[]; ramOwn: number[]; ramShared: number[] }
export const KEEP = 60;
export const metrics = createStore<ReadonlyMap<PeerId, Seen>>(new Map());
export const useMetric = <R,>(peer: PeerId, pick: (m: PcMetrics | undefined, s: Seen | undefined) => R): R =>
  useStore(metrics, (all) => pick(all.get(peer)?.now, all.get(peer)));
const push = (l: number[] | undefined, n: number) => [...(l ?? []).slice(1 - KEEP), n];

/* ---------- terminal text of running jobs ---------- */
const readers = new Map<JobId, Set<(text: string) => void>>();
export function readOutput(job: JobId, on: (text: string) => void): () => void {
  const set = readers.get(job) ?? new Set();
  readers.set(job, set.add(on));
  return () => {
    set.delete(on);
    if (!set.size) readers.delete(job);
  };
}

/* ---------- what this window shows ---------- */
export type Screen = 'get' | 'give' | 'people' | 'jobs' | 'projects' | 'history' | 'settings';
export const SCREENS: Screen[] = ['get', 'give', 'people', 'jobs', 'projects', 'history', 'settings'];
/** Names of screens before version 0.1.2. */
const OLD: Record<string, Screen> = { live: 'get', share: 'give', team: 'people' };
export type Dialog =
  | { d: 'setup' } | { d: 'invite'; group?: GroupId; pass?: InviteView } | { d: 'join'; text?: string } | { d: 'words'; pair: string }
  | { d: 'newJob'; kind?: Choice; note?: string } | { d: 'pickProject' } | { d: 'addProject' } | { d: 'trust'; peer: PeerId; tool: AiTool | null; project: string | null; go: () => Promise<void> }
  | { d: 'job'; job: JobId } | { d: 'terminal'; job: JobId } | { d: 'files'; job: JobId } | { d: 'conflict' } | { d: 'versions'; project: ProjectId }
  | { d: 'removeProject'; project: ProjectId } | { d: 'givePass' } | { d: 'passInfo'; pass: string } | { d: 'groups' } | { d: 'removed' } | { d: 'newGroup' } | { d: 'leave'; group: GroupId }
  | { d: 'recoveryShown'; code: string; group: GroupId } | { d: 'recovery' } | { d: 'person'; peer: PeerId } | { d: 'fair' } | { d: 'where' } | { d: 'hours' }
  | { d: 'keep' } | { d: 'disk' } | { d: 'pause' } | { d: 'plan' } | { d: 'privacy' } | { d: 'updates' } | { d: 'remove' } | { d: 'how'; tab?: number }
  | { d: 'pc'; peer: PeerId } | { d: 'alert'; key: string; alert: Alert } | { d: 'todos' } | { d: 'claude' } | { d: 'terms' }
  | { d: 'profile' } | { d: 'relay' } | { d: 'receipt'; job: JobId } | { d: 'week' }
  | { d: 'directOn' } | { d: 'directNow' } | { d: 'direct'; peer: PeerId } | { d: 'directTerm'; peer: PeerId; id: JobId } | { d: 'directRun'; peer: PeerId } | { d: 'directFiles'; peer: PeerId; path: string };
export interface Toast { id: number; text: string; bad?: boolean; undo?: () => Promise<void> }
export interface Ui {
  screen: Screen; dialog: Dialog | null; toast: Toast | null;
  /** Alerts the person has put away. They come back when the reason goes and comes again. */
  away: string[];
  pc: PeerId | null; group: GroupId | null; project: ProjectId | null; jobTab: 'run' | 'wait' | 'done'; job: JobId | null; wish: PeerId | null;
}
const fromHash = (): Screen => { const h = location.hash.slice(1); return SCREENS.find((s) => s === h) ?? OLD[h] ?? 'get'; };
export const ui = createStore<Ui>({
  screen: 'get', dialog: null, toast: null, away: [], pc: null, group: null, project: null, jobTab: 'run', job: null, wish: null,
});
export const useUi = <R,>(pick: (u: Ui) => R): R => useStore(ui, pick);
export const set = (part: Partial<Ui>) => ui.set((u) => ({ ...u, ...part }));
export const go = (screen: Screen) => { location.hash = screen; };
export const open = (dialog: Dialog) => set({ dialog });
export const shut = () => set({ dialog: null });

let toasts = 0;
export const say = (text: string, more: Omit<Toast, 'id' | 'text'> = {}) => set({ toast: { id: ++toasts, text, ...more } });
/** Runs an action; a refusal is told in words and never thrown further. */
export async function attempt(run: () => Promise<unknown>): Promise<boolean> {
  try {
    await run();
    return true;
  } catch (e) {
    say(e instanceof Error ? e.message : String(e), { bad: true });
    return false;
  }
}

/* ---------- things this window remembers itself ---------- */
const box = 'corevoy';
type Memory = {
  /** Commands of render, model and command jobs per project. */
  commands: Record<string, string>;
  /** "peer:tool" where the person has agreed to sign in once. */
  /** How far the first start is. */
  setup: { step: string; role: 'borrow' | 'lend' | 'both'; group: 'new' | 'code'; disk?: string } | null;
  setupDone: boolean;
};
const EMPTY: Memory = { commands: {}, setup: null, setupDone: false };
export function remember(): Memory {
  try {
    return { ...EMPTY, ...(JSON.parse(localStorage.getItem(box) ?? '{}') as Partial<Memory>) };
  } catch {
    return EMPTY;
  }
}
export function keep(part: Partial<Memory>) {
  try {
    localStorage.setItem(box, JSON.stringify({ ...remember(), ...part }));
  } catch { /* A window without storage only forgets. */ }
}

/* ---------- actions used in more than one place ---------- */
export const setPolicy = (change: Partial<SharePolicy>) => call('set_policy', { policy: { ...view().policy, ...change } });
export const setSettings = (change: Partial<StateView['settings']>) => call('set_settings', { settings: { ...view().settings, ...change } });

export async function setBorrow(on: boolean) {
  await call('set_roles', { borrow: on, lend: view().lend });
}
export async function setLend(on: boolean) {
  const v = view();
  if (!on) {
    if (v.jobs.some((j) => j.sharer === v.me && j.user !== v.me && !['done', 'failed', 'stopped', 'waiting'].includes(j.state.state))) return open({ d: 'pause' });
    await call('pause', { finish: true, until: null });
    return say('Paused. Nobody can use this PC now');
  }
  if (v.setup.state !== 'ready') return open({ d: 'where' });
  if (!v.lend) await call('set_roles', { borrow: v.borrow, lend: true });
  if (!v.policy.enabled) await setPolicy({ enabled: true });
  if (v.paused) await call('resume');
  say('Your group can use this PC now');
}

/* ---------- start ---------- */
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
/** After this time without an answer the first question is asked again. */
const ANSWER = 10_000;
/** The background program sends numbers every second. So many checks of 2 s without any news mean that it is slow. */
const QUIET = 4;
let run = 0, news: StateView | null = null, quiet = 0, lostAt = 0, told = false;
const memo = new Map<PeerId, Memo>(), began = performance.now();
let timer = 0;
/** Shows the news, without cuts that are shorter than two seconds. */
function paint(line?: App['line']) {
  if (!news) return;
  const raw = news, now = performance.now();
  clearTimeout(timer);
  app.set((a) => {
    const c = calm(raw, a.state, memo, now, began);
    if (c.next !== null) timer = window.setTimeout(paint, Math.max(50, c.next - now + 20));
    return { ...a, line: line ?? a.line, state: keepSame(a.state, c.state), links: keepSame(a.links, c.links) };
  });
}
function lineOpen() {
  quiet = 0; lostAt = 0;
  if (told) { told = false; say('Connected again'); }
}
async function subscribe() {
  const mine = ++run;
  while (mine === run) {
    try {
      const state = await Promise.race([call('subscribe'), wait(ANSWER).then(() => { throw new Error('no answer'); })]);
      if (mine !== run) return;
      news = state;
      lineOpen(); paint('open');
      app.set((a) => ({ ...a, opened: a.opened + 1 }));
      return;
    } catch {
      await wait(1000);
    }
  }
}
/** Only a cut that lasts is told. Shorter ones pass without a word. */
function lost(as: 'lost' | 'slow') {
  lostAt ||= performance.now();
  if (app.get().state && performance.now() - lostAt < SHORT - 20) return void setTimeout(() => { if (lostAt) lost(as); }, SHORT);
  told = !!app.get().state;
  app.set((a) => ({ ...a, line: as }));
}
function hear(e: Event) {
  if (e.event === 'state' || e.event === 'metrics') {
    quiet = 0;
    if (app.get().line === 'slow') { lineOpen(); app.set((a) => ({ ...a, line: 'open' })); }
  }
  switch (e.event) {
    case 'state': {
      news = e.data;
      paint();
      // An alert that ended is forgotten, so it is shown again when it comes back.
      const now = new Set(e.data.alerts.map(alertKey));
      return ui.set((u) => (u.away.some((k) => k !== 'claude' && !now.has(k)) ? { ...u, away: u.away.filter((k) => k === 'claude' || now.has(k)) } : u));
    }
    case 'metrics': return metrics.set((old) => {
      const next = new Map(old);
      for (const [peer, m] of e.data.pcs) {
        const o = old.get(peer);
        next.set(peer, {
          now: m, own: push(o?.own, Math.max(0, m.cpu_pct - m.cpu_shared_pct)), shared: push(o?.shared, m.cpu_shared_pct),
          ramOwn: push(o?.ramOwn, Math.max(0, m.ram_used_mib - m.ram_shared_mib)), ramShared: push(o?.ramShared, m.ram_shared_mib),
        });
      }
      return next;
    });
    case 'output': return readers.get(e.data.job)?.forEach((f) => f(e.data.data));
    case 'notice': return say(e.data.text, { bad: !e.data.good });
    case 'line':
      if (e.data === 'open') void subscribe();
      else { run++; lost('lost'); }
  }
}
/** A mistake nobody has caught is written down and told once in a while. The window goes on. */
let toldAt = -Infinity;
function fault(where: string, e: unknown) {
  if (harmless(e instanceof Error ? e.message : String(e))) return;
  noteFault(where, e);
  if (performance.now() - toldAt < 10_000) return;
  toldAt = performance.now();
  say('Something did not work. The app goes on', { bad: true });
}
export async function start() {
  addEventListener('unhandledrejection', (e) => { e.preventDefault(); fault('promise', e.reason); });
  addEventListener('error', (e) => fault('window', e.error ?? e.message));
  set({ screen: fromHash() });
  addEventListener('hashchange', () => set({ screen: fromHash() }));
  setInterval(() => { if (app.get().line === 'open' && ++quiet >= QUIET) { lostAt = 1; lost('slow'); } }, 2000);
  for (;;) {
    try {
      const t = await connect();
      // A link only fills in the text. Joining needs a click by the person.
      await t.onLink((text) => open({ d: 'join', text }));
      return await t.listen(hear);
    } catch (e) {
      noteFault('start', e);
      app.set((a) => ({ ...a, line: 'lost' }));
      await wait(1000);
    }
  }
}
