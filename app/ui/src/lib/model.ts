/** Turns the state of the background program into what the screens show. Pure, so it can be tested. */
import type { Alert, AiTool, JobKind, JobView, PcFacts, PcView, Member, PeerId, Power, SharedJob, StateView } from '../api/types';
import type { Links } from './calm';
import { now } from './time';
import { fits, NONE, sum, threads } from './units';

/** No kind asks for graphics memory: a private Ubuntu cannot use the graphics card yet. */
export const KINDS: Record<JobKind, { name: string; icon: string; need: Power }> = {
  agent: { name: 'AI agent', icon: 'agent', need: { ...NONE, threads: 2, ram_mib: 3072 } },
  tests: { name: 'Tests', icon: 'flask', need: { ...NONE, threads: 4, ram_mib: 5120 } },
  render: { name: 'Render', icon: 'cube', need: { ...NONE, threads: 6, ram_mib: 8192 } },
  model: { name: 'AI model', icon: 'chip', need: { ...NONE, threads: 4, ram_mib: 12288 } },
  command: { name: 'Command', icon: 'run', need: { ...NONE, threads: 2, ram_mib: 2048 } },
};
/** What a person can start. A terminal is a command job with a shell that takes keys. */
export type Choice = JobKind | 'terminal';
export const WHAT: Record<Choice, { name: string; icon: string; need: Power }> = { ...KINDS, terminal: { name: 'Terminal', icon: 'term', need: KINDS.command.need } };
export const QUICK: Choice[] = ['terminal', 'agent', 'tests', 'render', 'model'];
export const choiceOf = (spec: { kind: JobKind; interactive: boolean }): Choice => (spec.kind === 'command' && spec.interactive ? 'terminal' : spec.kind);
/** These work on files of a folder, so they need one. All others also run without a project. */
export const needsProject = (c: Choice) => c === 'tests' || c === 'render';
export const TOOLS: Record<AiTool, string> = { claude: 'Claude', codex: 'Codex' };

export const ended = (j: { state: JobView['state'] }) => ['done', 'failed', 'stopped'].includes(j.state.state);
/** The command itself said that something is wrong, for example failed tests. A closed terminal or AI agent means nothing by its code. */
export const badCode = (j: JobView) => (j.state.state === 'done' && j.state.exit_code !== 0 && !j.spec.tool && !j.spec.interactive && j.spec.argv.length > 0 ? j.state.exit_code : null);
export const waiting = (j: JobView) => j.state.state === 'waiting';
/** It ran already, and now its files cannot come in, or its PC is away. It has a reason of its own, not "no room". */
export const held = (j: JobView) => waiting(j) && j.start_sent;
export const active = (j: JobView) => !ended(j) && !waiting(j);
/** Jobs of others on this PC have no name: their work is private. */
export const jobName = (j: JobView) => j.spec.name || WHAT[choiceOf(j.spec)].name;

export const and = (l: string[]) => (l.length < 2 ? l.join('') : `${l.slice(0, -1).join(', ')} and ${l[l.length - 1]}`);
export const uniq = <T>(l: T[]) => [...new Set(l)];
export const s = (word: string, n: number) => (n === 1 ? word : `${word}s`);

type Art = 'lap' | 'desk' | 'tower';
export const artOf = (f: PcFacts | undefined): Art => (!f || f.is_laptop ? 'lap' : f.threads >= 24 ? 'tower' : 'desk');
const low = (name: string) => (/^(laptop|pc|computer)$/i.test(name) ? (name.toLowerCase() === 'pc' ? 'PC' : name.toLowerCase()) : name);
export const yours = (name: string) => `Your ${low(name)}`;
/** "Sana's Office PC"; a name that already starts with the person stays as it is. */
export const owned = (person: string, name: string) => (!person || name.toLowerCase().startsWith(person.toLowerCase()) ? name : `${person}'s ${low(name)}`);

export const myPc = (v: StateView): PcView | undefined => v.pcs.find((p) => p.peer === v.me);
export const pcOf = (v: StateView, peer: PeerId | null) => v.pcs.find((p) => p.peer === peer);
export const title = (v: StateView, p: PcView) => (p.peer === v.me ? yours(p.name) : p.mine ? yours(p.name) : owned(p.person, p.name));
export const giver = (v: StateView, j: JobView) => (j.sharer === v.me ? 'you' : (pcOf(v, j.sharer)?.person ?? ''));
export const userName = (v: StateView, j: JobView) => (j.user === v.me ? 'You' : j.user_name || 'Someone');

/** Give power is on, but the closed place for the jobs is not there. Nobody can use this PC then. */
export const notReady = (v: StateView) => v.lend && !v.paused && ['missing', 'installing', 'needs_restart', 'failed', 'disk_away'].includes(v.setup.state);
export const giving = (v: StateView) => v.lend && !v.paused && !notReady(v);
/** Can I start jobs there now? */
export const usable = (v: StateView, p: PcView) => p.peer !== v.me && p.online && p.offer.sharing;
export const borrowed = (v: StateView) => v.jobs.filter((j) => j.user === v.me && active(j) && j.sharer !== null && j.sharer !== v.me);
export const lent = (v: StateView) => v.jobs.filter((j) => j.sharer === v.me && j.user !== v.me && active(j));
export const needs = (l: JobView[]) => sum(l.map((j) => j.spec.need));

/** What a job gets on this PC: the usual size, or less where the PC lends less. The service does the same. */
export const sized = (need: Power, p: PcView): Power => ({ ...need, threads: Math.max(1, Math.min(need.threads, p.offer.limit.threads)), ram_mib: Math.max(512, Math.min(need.ram_mib, p.offer.limit.ram_mib)) });
/** The PC a new job would go to: the chosen one when it has room, else the one with the most free RAM.
 * `reads`: the job brings files or an AI sign-in, so PCs whose owner may read them come first. */
export function target(v: StateView, need: Power, wish: PeerId | null, reads = false): PcView | undefined {
  const can = v.pcs.filter((p) => usable(v, p) && fits(sized(need, p), p.offer.free));
  return can.find((p) => p.peer === wish) ?? can.sort((a, b) => (reads ? Number(b.agreed) - Number(a.agreed) : 0) || b.offer.free.ram_mib - a.offer.free.ram_mib)[0];
}
/** The PC whose owner could read this job and was not agreed to yet. None: nothing has to be asked. */
export function toAsk(v: StateView, to: PcView | undefined): PcView | undefined {
  if (to) return to.agreed ? undefined : to;
  const others = v.pcs.filter((p) => p.peer !== v.me && p.offer.sharing);
  return others.some((p) => p.agreed) ? undefined : others[0];
}

/** What the whole group has free now, and the biggest single job. */
export function groupFree(v: StateView) {
  const free = v.pcs.filter((p) => p.online && p.offer.sharing).map((p) => p.offer.free);
  return { ...sum(free), biggest: Math.max(0, ...free.map((f) => f.ram_mib)) };
}

export type Phase = 'copy' | 'run' | 'back';
export interface FlowLink {
  id: string;
  /** Words on the cable. */
  title: string;
  need: Power;
  jobs: number;
  state: 'job' | 'ready' | 'may' | 'back' | 'look' | 'cut' | 'gone';
  phase: Phase;
}
export interface FlowNode {
  peer: PeerId;
  name: string;
  sub: string;
  art: Art | null;
  /** First letter, for a guest whose PC we do not see. */
  letter: string;
  off: boolean;
  /** Parts of the RAM ring, in MiB. */
  ramAll: number;
  mine: number;
  others: number;
  link: FlowLink;
}
export interface Flow {
  mode: 'borrow' | 'lend' | 'both' | 'none' | 'alone';
  me: { peer: PeerId; name: string; sub: string; art: Art; ramAll: number; mine: number; others: number };
  gives: FlowNode[];
  uses: FlowNode[];
  moreGives: number;
  moreUses: number;
}

const phase = (l: JobView[]): Phase => (l.some((j) => j.state.state === 'copying') ? 'copy' : l.some((j) => j.state.state === 'returning') ? 'back' : 'run');
const split = (jobs: SharedJob[], me: PeerId) => {
  const run = jobs.filter((j) => !ended(j) && j.state.state !== 'waiting');
  const mib = (l: SharedJob[]) => l.reduce((n, j) => n + j.power.ram_mib, 0);
  return { mine: mib(run.filter((j) => j.user === me)), others: mib(run.filter((j) => j.user !== me)) };
};
const freeText = (p: PcView, short: boolean) => {
  if (!p.online) return 'Off';
  if (!p.offer.sharing) return p.offer.why_not ?? 'Shares nothing now';
  const f = p.offer.free;
  if (!f.ram_mib || !f.threads) return 'Nothing free now';
  const gb = `${Number((f.ram_mib / 1024).toFixed(1))} GB RAM free`;
  return short ? gb : `${threads(f.threads)}, ${gb}`;
};

/** In a group with me, or a guest with a pass for this PC. */
export const mayUse = (v: StateView, peer: PeerId) =>
  v.groups.some((g) => [peer, v.me].every((x) => g.members.some((m) => m.peer === x && !m.removed)))
  || v.passes.some((x) => !x.cancelled && x.pass.guest === peer && x.pass.sharer === v.me && x.pass.expires > now());
/** A PC that was set up again has a new identity. Its old entry stays off for ever, so it gets its own word. */
export const oldEntry = (v: StateView, m: Member): boolean =>
  m.peer !== v.me && !pcOf(v, m.peer)?.online
  && v.groups.some((g) => g.members.some((x) => x.peer !== m.peer && x.peer !== v.me && !x.removed && x.joined > m.joined && x.person === m.person && x.pc_name === m.pc_name));

/** Who gives (left), who uses (right), and every cable between them. */
export function flow(v: StateView, max = 3, links: Links = {}): Flow {
  const mine = myPc(v), others = v.pcs.filter((p) => p.peer !== v.me);
  const back = v.alerts.flatMap((a) => (a.kind === 'reconnecting' ? [a.peer] : []));
  const b = v.borrow, l = giving(v), both = b && l;
  const mode = others.length === 0 && lent(v).length === 0 ? 'alone' : both ? 'both' : b ? 'borrow' : l ? 'lend' : 'none';
  const from = borrowed(v), to = lent(v);

  const givers = b
    ? others
        .filter((p) => p.offer.sharing || !p.online || from.some((j) => j.sharer === p.peer))
        .filter((p) => p.online || from.some((j) => j.sharer === p.peer) || p.offer.limit.ram_mib > 0 || stoppedOn(v, p.peer))
        .map((p) => ({ p, jobs: from.filter((j) => j.sharer === p.peer) }))
        .sort((x, y) => y.jobs.length - x.jobs.length || Number(y.p.online) - Number(x.p.online) || y.p.offer.free.ram_mib - x.p.offer.free.ram_mib)
    : [];
  const busy = uniq(to.map((j) => j.user));
  // Who is connected and may use this PC is shown too, also while nothing of theirs runs. A PC that is already on the left is not drawn twice.
  const idle = l ? others.filter((p) => p.online && !busy.includes(p.peer) && !givers.some((x) => x.p.peer === p.peer) && mayUse(v, p.peer)).map((p) => p.peer) : [];
  const users = [...busy, ...idle].map((peer) => ({ peer, p: pcOf(v, peer), jobs: to.filter((j) => j.user === peer) }));

  const gives = givers.slice(0, max).map(({ p, jobs }): FlowNode => {
    const word = links[p.peer], cut = p.online && !back.includes(p.peer) ? null : word === 'look' || word === 'gone' ? word : word === 'cut' || p.online ? 'cut' : 'gone';
    return {
      peer: p.peer, name: title(v, p), sub: cut === 'cut' ? 'Reconnecting' : cut === 'look' ? 'Not found yet' : freeText(p, both), art: artOf(p.facts), letter: p.person.slice(0, 1),
      off: !p.online, ramAll: p.facts.ram_mib, ...split(p.jobs, v.me),
      link: {
        id: `g-${p.peer}`, title: jobs[0] ? jobName(jobs[0]) + (jobs.length > 1 ? ` +${jobs.length - 1}` : '') : '', need: needs(jobs),
        jobs: jobs.length, state: cut ?? (jobs.length ? 'job' : word === 'back' ? 'back' : 'ready'), phase: phase(jobs),
      },
    };
  });
  const uses = users.slice(0, max).map(({ peer, p, jobs }): FlowNode => {
    const need = needs(jobs), kind = jobs[0] ? KINDS[jobs[0].spec.kind].name : '';
    return {
      peer, name: p ? title(v, p) : `${jobs[0]?.user_name ?? 'Guest'}, guest`,
      sub: !jobs.length ? 'Uses nothing now' : both ? `${Number((need.ram_mib / 1024).toFixed(1))} GB RAM used` : `Uses ${need.threads} threads, ${Number((need.ram_mib / 1024).toFixed(1))} GB RAM`,
      art: p ? artOf(p.facts) : null, letter: (jobs[0]?.user_name ?? 'G').slice(0, 1), off: p ? !p.online : false,
      ramAll: p?.facts.ram_mib ?? 0, ...(p ? split(p.jobs, v.me) : { mine: 0, others: 0 }),
      link: { id: `u-${peer}`, title: kind + (jobs.length > 1 ? ` +${jobs.length - 1}` : ''), need, jobs: jobs.length, state: jobs.length ? 'job' : 'may', phase: phase(jobs) },
    };
  });
  const got = needs(from);
  const sub =
    mode === 'both' ? `${v.person || 'You'}, this PC`
    : mode === 'borrow' ? (from.length ? `You use ${got.threads} threads, ${Number((got.ram_mib / 1024).toFixed(1))} GB RAM` : 'You use no other PC')
    : mode === 'lend' ? (mine ? freeText(mine, false) : '')
    : 'Not giving, not using';
  return {
    mode, gives, uses, moreGives: Math.max(0, givers.length - max), moreUses: Math.max(0, users.length - max),
    me: { peer: v.me, name: yours(mine?.name ?? v.pc_name), sub, art: artOf(mine?.facts), ramAll: mine?.facts.ram_mib ?? 0, ...split(mine?.jobs ?? [], v.me) },
  };
}
/** My jobs that stopped because that PC went off. */
export const stoppedOn = (v: StateView, peer: PeerId) => v.jobs.some((j) => j.user === v.me && j.sharer === peer && j.state.state === 'stopped' && !pcOf(v, peer)?.online);

/** The two lines above Live, always in words: who gives, who uses, what. */
export function headline(v: StateView, f = flow(v)): [string, string] {
  const from = borrowed(v), to = lent(v), got = needs(from), out = needs(to);
  const gb = (p: Power) => `${p.threads} threads, ${Number((p.ram_mib / 1024).toFixed(1))} GB RAM`;
  const pcs = uniq(from.map((j) => pcOf(v, j.sharer)?.name ?? j.sharer_name ?? 'another PC'));
  const people = uniq(from.map((j) => (pcOf(v, j.sharer)?.mine ? 'Your own PC' : (pcOf(v, j.sharer)?.person ?? '')))).filter(Boolean);
  const users = uniq(to.map((j) => j.user_name || 'A guest')), here = low(myPc(v)?.name ?? v.pc_name);
  const givers = `${and(people)} ${people.length > 1 ? 'give' : 'gives'} you ${gb(got)}`;
  switch (f.mode) {
    case 'alone': return ['Add your second PC', 'Then power can move between them'];
    case 'both': return ['You use other PCs and give yours', `You use ${from.length ? gb(got) : 'nothing now'}. You give ${to.length ? gb(out) : 'nothing now'}`];
    case 'lend': return [users.length ? `${and(users)} ${users.length > 1 ? 'use' : 'uses'} your ${here}` : `Your ${here} is ready for others`, `You give ${to.length ? gb(out) : 'nothing now'}. Your own work comes first`];
    case 'borrow': return [pcs.length ? `You use ${and(pcs)}` : 'You use no other PC now', pcs.length ? givers : 'Pick a job below. It runs on another PC'];
    default: return ['Sharing is paused', 'You use no other PC and nobody uses this one'];
  }
}

/** "You use Office PC, from Sana" and so on. */
export function where(v: StateView, j: JobView): string {
  const st = j.state, pc = pcOf(v, j.sharer), name = j.sharer_name ?? pc?.name ?? 'another PC';
  if (st.state === 'waiting') return st.reason || 'Waiting for room';
  if (st.state === 'done') return badCode(j) === null ? 'Finished' : `The command ended with code ${st.exit_code}`;
  if (st.state === 'failed' || st.state === 'stopped') return st.message || (st.state === 'failed' ? 'Failed' : 'Stopped');
  if (j.user !== v.me) return `${j.user_name || 'A guest'} uses your ${low(myPc(v)?.name ?? v.pc_name)}`;
  if (st.state === 'copying') return `Copying to ${name}`;
  if (st.state === 'returning') return `Files come back from ${name}`;
  return `You use ${name}${pc?.person && !pc.mine && !name.includes(',') ? `, from ${pc.person}` : ''}`;
}

/** 0 to 1, or null while nobody can know how far it is. */
export function progress(j: JobView): number | null {
  if (j.parts && j.parts[1] > 0) return j.parts[0] / j.parts[1];
  if (j.state.state === 'copying') return j.state.total_mb > 0 ? Math.min(1, j.state.sent_mb / j.state.total_mb) : 0;
  return ended(j) ? 1 : null;
}

export function alertKey(a: Alert): string {
  switch (a.kind) {
    case 'join_request': return `join:${a.pair}`;
    case 'pc_off': case 'reconnecting': case 'nonstop': case 'clock_wrong': return `${a.kind}:${a.peer}`;
    case 'review_files': return `review:${a.job}:${a.count}`;
    case 'lease_old': return `lease:${a.group}`;
    case 'conflict': return `conflict:${a.count}`;
    default: return a.kind;
  }
}
