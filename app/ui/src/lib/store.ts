import { useRef, useSyncExternalStore } from 'react';

export interface Store<T> {
  get(): T;
  set(next: T | ((now: T) => T)): void;
  subscribe(on: () => void): () => void;
}

export function createStore<T>(first: T): Store<T> {
  let now = first;
  const all = new Set<() => void>();
  return {
    get: () => now,
    set(next) {
      const v = typeof next === 'function' ? (next as (n: T) => T)(now) : next;
      if (Object.is(v, now)) return;
      now = v;
      all.forEach((f) => f());
    },
    subscribe(on) {
      all.add(on);
      return () => all.delete(on);
    },
  };
}

/** Draws again only when the picked value changes (shallow for lists and objects). */
export function useStore<T, R>(store: Store<T>, pick: (t: T) => R): R {
  const last = useRef<{ v: R } | null>(null);
  const get = () => {
    const v = pick(store.get());
    if (last.current && shallow(last.current.v, v)) return last.current.v;
    last.current = { v };
    return v;
  };
  return useSyncExternalStore(store.subscribe, get);
}

export function shallow(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || !a || !b) return false;
  const x = Object.entries(a), y = b as Record<string, unknown>;
  return x.length === Object.keys(b).length && x.every(([k, v]) => k in y && Object.is(v, y[k]));
}

/** Keeps the parts of `old` that did not change, so that equal parts stay the same object. */
export function keepSame<T>(old: unknown, next: T): T {
  if (Object.is(old, next)) return next;
  if (Array.isArray(next)) {
    if (!Array.isArray(old)) return next;
    const out = next.map((v, i) => keepSame(old[i], v));
    return (out.length === old.length && out.every((v, i) => Object.is(v, old[i])) ? old : out) as T;
  }
  if (typeof next === 'object' && next !== null && typeof old === 'object' && old !== null && !Array.isArray(old)) {
    const o = old as Record<string, unknown>, keys = Object.keys(next);
    const out: Record<string, unknown> = {};
    let same = keys.length === Object.keys(o).length;
    for (const k of keys) {
      out[k] = keepSame(o[k], (next as Record<string, unknown>)[k]);
      if (!Object.is(out[k], o[k])) same = false;
    }
    return (same ? o : out) as T;
  }
  return next;
}
