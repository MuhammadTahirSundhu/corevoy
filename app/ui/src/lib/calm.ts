/** Makes the picture calm: a cut shorter than two seconds is never shown, and every longer change has one word. Pure, so it can be tested. */
import type { PeerId, StateView } from '../api/types';

/** look: not seen yet since the window opened. cut: gone a moment ago. back: just connected again. gone: off or without network. */
export type Link = 'look' | 'ok' | 'cut' | 'back' | 'gone';
export type Links = Readonly<Record<PeerId, Link>>;
export const SHORT = 2000, LOOK = 10_000, CUT = 60_000, BACK = 4000;

export interface Memo { bad?: number; shown?: boolean; back?: number; met?: boolean }
export interface Calm { state: StateView; links: Links; /** When the picture may change without news, in ms. */ next: number | null }

/** `raw` is the news, `shown` what the window shows now, `memo` what is remembered about each PC (changed here). */
export function calm(raw: StateView, shown: StateView | null, memo: Map<PeerId, Memo>, now: number, began: number): Calm {
  const links: Record<PeerId, Link> = {}, hold = new Set<PeerId>();
  let next = Infinity;
  const at = (t: number) => { if (t > now) next = Math.min(next, t); };
  const retry = new Set(raw.alerts.flatMap((a) => (a.kind === 'reconnecting' ? [a.peer] : [])));
  for (const p of raw.pcs) {
    if (p.peer === raw.me) continue;
    const m = memo.get(p.peer) ?? {}, bad = !p.online || retry.has(p.peer);
    memo.set(p.peer, m);
    if (!bad) {
      if (m.shown && m.met) m.back = now;
      m.bad = undefined; m.shown = false; m.met = true;
      const until = (m.back ?? -Infinity) + BACK;
      links[p.peer] = now < until ? 'back' : 'ok';
      at(until);
      continue;
    }
    m.bad ??= now;
    m.back = undefined;
    const before = shown?.pcs.some((x) => x.peer === p.peer && x.online);
    if (m.met && before && !m.shown && now - m.bad < SHORT) {
      hold.add(p.peer); links[p.peer] = 'ok'; at(m.bad + SHORT);
      continue;
    }
    m.shown = true;
    const until = m.met ? m.bad + CUT : began + LOOK;
    links[p.peer] = now < until ? (m.met ? 'cut' : 'look') : 'gone';
    at(until);
  }
  for (const k of memo.keys()) if (!raw.pcs.some((p) => p.peer === k)) memo.delete(k);
  const state = hold.size ? {
    ...raw,
    pcs: raw.pcs.map((p) => (hold.has(p.peer) ? (shown?.pcs.find((x) => x.peer === p.peer) ?? p) : p)),
    alerts: raw.alerts.filter((a) => !((a.kind === 'reconnecting' || a.kind === 'pc_off') && hold.has(a.peer))),
  } : raw;
  return { state, links, next: next === Infinity ? null : next };
}
