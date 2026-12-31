import { SPACE, SYSTEM } from '../lib/system';
import type { Alert, StateView } from '../api/types';
import { alertKey, pcOf } from '../lib/model';
import { disk } from '../lib/units';
import { clock } from '../lib/time';
import { open, remember, useApp, useUi, type Dialog } from './app';

type Kind = Alert['kind'];
type Of<K extends Kind> = Extract<Alert, { kind: K }>;
type Entry<K extends Kind> = { icon: string; text: (a: Of<K>) => string; button: string; to?: (a: Of<K>) => Dialog };
const one = <K extends Kind>(e: Entry<K>) => e as unknown as { icon: string; text: (a: Alert) => string; button: string; to?: (a: Alert) => Dialog };

/** Every alert of the background program: its words at the top of the window and where it leads. */
export const TODO: Record<Kind, ReturnType<typeof one>> = {
  join_request: one<'join_request'>({ icon: 'pc', text: () => 'New PC wants to join', button: 'Look', to: (a) => ({ d: 'words', pair: a.pair }) }),
  conflict: one<'conflict'>({ icon: 'split', text: (a) => (a.count > 1 ? `${a.count} files have two versions` : 'Two versions of one file'), button: 'Choose', to: () => ({ d: 'conflict' }) }),
  review_files: one<'review_files'>({ icon: 'lock', text: (a) => (a.count > 1 ? `${a.count} files wait for you` : 'A file waits for you'), button: 'Look', to: (a) => ({ d: 'files', job: a.job }) }),
  log_changed: one<'log_changed'>({ icon: 'history', text: () => 'The log was changed', button: 'Look' }),
  clock_wrong: one<'clock_wrong'>({ icon: 'awake', text: (a) => `Clock of ${a.name} or this PC is wrong`, button: 'Fix' }),
  pc_off: one<'pc_off'>({ icon: 'pc', text: (a) => `${a.name} is off`, button: 'Look' }),
  reconnecting: one<'reconnecting'>({ icon: 'net', text: (a) => `Reconnecting to ${a.name}`, button: 'Look' }),
  disk_low: one<'disk_low'>({ icon: 'folder', text: (a) => `Disk almost full, ${disk(a.free_mb)} free`, button: 'Look', to: () => ({ d: 'disk' }) }),
  hot: one<'hot'>({ icon: 'awake', text: () => 'This PC is hot', button: 'Look' }),
  nonstop: one<'nonstop'>({ icon: 'live', text: (a) => `${a.name}: full power for ${Math.round(a.hours)} hours`, button: 'Look' }),
  restart_planned: one<'restart_planned'>({ icon: 'pc', text: (a) => (a.at ? `${SYSTEM} restarts at ${clock(a.at)}` : `${SYSTEM} wants to restart`), button: 'Look' }),
  on_battery: one<'on_battery'>({ icon: 'battery', text: () => 'On battery, sharing waits', button: 'Look' }),
  owner_busy: one<'owner_busy'>({ icon: 'live', text: () => 'You are busy, others get less', button: 'Look' }),
  lease_old: one<'lease_old'>({ icon: 'team', text: () => 'The group must be refreshed', button: 'Look' }),
  wsl_stopped: one<'wsl_stopped'>({ icon: 'lock', text: () => `The ${SPACE} was stopped`, button: 'Look' }),
};
const ORDER = Object.keys(TODO) as Kind[];
export interface Todo { key: string; icon: string; text: string; button: string; tip: string; run: () => unknown }

export const firstStart = (v: StateView) => !remember().setupDone && !v.groups.length && !v.borrow && !v.lend;

/** Everything that waits for the person, the most pressing first. */
export function useTodo(): Todo[] {
  const v = useApp((s) => s), away = useUi((u) => u.away), dialog = useUi((u) => u.dialog), list: Todo[] = [];
  // Always visible while another PC uses this one, and it cannot be put away.
  const user = v.direct.uses.find((u) => u.here && u.ended === null);
  if (user && dialog?.d !== 'directNow') list.push({ key: 'direct', icon: 'live', text: `${pcOf(v, user.peer)?.name ?? 'Another PC'} uses this PC now`, button: 'Look', tip: 'Shows what it does here. You can stop it.', run: () => open({ d: 'directNow' }) });
  if ((firstStart(v) || remember().setup) && dialog?.d !== 'setup') list.push({ key: 'setup', icon: 'gear', text: 'The setup is not finished', button: 'Continue', tip: 'Goes on where you stopped.', run: () => open({ d: 'setup' }) });
  const alerts = v.alerts.filter((a) => !away.includes(alertKey(a))).sort((a, b) => ORDER.indexOf(a.kind) - ORDER.indexOf(b.kind));
  for (const a of alerts) {
    const t = TODO[a.kind], key = alertKey(a);
    list.push({ key, icon: t.icon, text: t.text(a), button: t.button, tip: 'Shows what happened and what you can do.', run: () => open(t.to?.(a) ?? { d: 'alert', key, alert: a }) });
  }
  if (v.claude.installed && v.claude.open_sessions > 0 && !v.claude.asked && !v.claude.hook_on && v.borrow && v.pcs.some((p) => p.peer !== v.me && p.offer.sharing)) {
    list.push({ key: 'claude', icon: 'agent', text: 'Claude is open on this PC', button: 'Look', tip: 'Heavy work of this chat can run on another PC.', run: () => open({ d: 'claude' }) });
  }
  return list;
}
