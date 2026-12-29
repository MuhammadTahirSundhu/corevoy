import { useEffect, useLayoutEffect, useRef, useState, type ComponentProps, type ReactNode, type RefObject } from 'react';
import { attempt } from '../state/app';
import { Icon } from './Icon';

type Native = Omit<ComponentProps<'button'>, 'onClick' | 'type'>;
export interface ButtonProps extends Native {
  /** Runs once per click. While a promise runs, the button cannot be pressed again; a refusal is told in words. */
  run: () => unknown;
  /** What the action means. Shown after 450 ms, or with the keyboard. */
  tip: string;
}
export function Button({ run, tip, disabled, className = '', children, ...rest }: ButtonProps) {
  const [busy, setBusy] = useState(false), live = useRef(true), lock = useRef(false);
  useEffect(() => { live.current = true; return () => { live.current = false; }; }, []);
  const click = () => {
    if (lock.current) return;
    lock.current = true;
    void attempt(async () => {
      const work = run();
      if (work instanceof Promise) { setBusy(true); await work; }
    }).finally(() => { lock.current = false; if (live.current) setBusy(false); });
  };
  return (
    <button type="button" {...rest} className={`${className}${busy ? ' busy' : ''}`} data-tip={tip} disabled={disabled} aria-busy={busy || undefined} onClick={click}>
      {children}
    </button>
  );
}

export function Switch({ on, run, tip, title, sub, icon, label, className = '' }: { on: boolean; label?: string; run: () => unknown; tip: string; title: ReactNode; sub?: ReactNode; icon?: string; className?: string }) {
  return (
    <Button run={run} tip={tip} role="switch" aria-checked={on} aria-label={label} className={`sw ${className}`}>
      {icon && <Icon name={icon} />}
      <span>{title}{sub !== undefined && <small>{sub}</small>}</span>
      <i aria-hidden="true" />
    </Button>
  );
}

export interface Choice<T> { value: T; label: ReactNode; tip: string; disabled?: boolean }
/** One of a few. */
export function Seg<T extends string | number>({ label, value, list, run, className = 'seg' }: { label: string; value: T | null; list: Choice<T>[]; run: (v: T) => unknown; className?: string }) {
  return (
    <div className={className} role="group" aria-label={label}>
      {list.map((c) => (
        <Button key={c.value} run={() => run(c.value)} tip={c.tip} aria-pressed={value === c.value} disabled={c.disabled}>{c.label}</Button>
      ))}
    </div>
  );
}

/** A slider that follows the hand at once and saves shortly after it rests. */
export function useDraft<T>(value: T, save: (v: T) => Promise<unknown>): [T, (v: T) => void] {
  const [draft, setDraft] = useState<T | null>(null), timer = useRef(0), pending = useRef<(() => void) | null>(null);
  useEffect(() => () => { clearTimeout(timer.current); pending.current?.(); }, []);
  const change = (v: T) => {
    setDraft(v);
    clearTimeout(timer.current);
    pending.current = () => {
      pending.current = null;
      void attempt(() => save(v)).then(() => setDraft((d) => (Object.is(d, v) ? null : d)));
    };
    timer.current = window.setTimeout(() => pending.current?.(), 300);
  };
  return [draft ?? value, change];
}
export function Range({ label, tip, value, text, min, max, step = 1, onChange, id, disabled }: { label: string; tip: string; value: number; text?: string; min: number; max: number; step?: number; onChange: (n: number) => void; id?: string; disabled?: boolean }) {
  return (
    <input
      type="range" id={id} aria-label={label} aria-valuetext={text} data-tip={tip} min={min} max={max} step={step} value={Math.min(max, Math.max(min, value))}
      disabled={disabled} onChange={(e) => onChange(Number(e.target.value))}
    />
  );
}
export const Bar = ({ q, give = false, own = false }: { q: number; give?: boolean; own?: boolean }) => (
  <span className={`bar ${give ? 'g' : ''} ${own ? 'o' : ''}`}><u style={{ transform: `scaleX(${q})` }} /></span>
);
export const Key = ({ color, children }: { color: string; children: ReactNode }) => <span><i style={{ background: `var(--${color})` }} aria-hidden="true" />{children}</span>;
export const Row = ({ icon, title, sub, children }: { icon: string; title: ReactNode; sub: ReactNode; children?: ReactNode }) => (
  <div className="rw"><Icon name={icon} /><span>{title}<small>{sub}</small></span>{children}</div>
);

/** How many rows of a height fit into a box, so that lists use pages and never scroll. */
export function useFit(ref: RefObject<HTMLElement | null>, row: number, least = 2): number {
  const [n, setN] = useState(least);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const look = () => setN(Math.max(least, Math.floor((el.clientHeight + 1) / row)));
    look();
    const watch = new ResizeObserver(look);
    watch.observe(el);
    return () => watch.disconnect();
  }, [ref, row, least]);
  return n;
}
export function usePages<T>(list: T[], size: number): { page: T[]; at: number; pages: number; move: (d: number) => void } {
  const [at, setAt] = useState(0), pages = Math.max(1, Math.ceil(list.length / size)), here = Math.min(at, pages - 1);
  return { page: list.slice(here * size, here * size + size), at: here, pages, move: (d) => setAt(Math.max(0, Math.min(pages - 1, here + d))) };
}
export function Pager({ at, pages, move, back = 'Back', next = 'Next', small }: { at: number; pages: number; move: (d: number) => void; back?: string; next?: string; small?: boolean }) {
  const face = (name: string, d: string) => (small ? <svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={d} /></svg> : name);
  if (pages < 2) return null;
  return (
    <div className={small ? 'pager sm' : 'pager'}>
      <Button run={() => move(-1)} disabled={at === 0} tip="Shows the page before this one." aria-label={back}>{face(back, 'M10 3L5 8l5 5')}</Button>
      <small>{at + 1} of {pages}</small>
      <Button run={() => move(1)} disabled={at >= pages - 1} tip="Shows the next page." aria-label={next}>{face(next, 'M6 3l5 5-5 5')}</Button>
    </div>
  );
}
/** Draws again every `secs` seconds, for "2 min ago" and count downs. */
export function useClock(secs: number): number {
  const [t, setT] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    const id = setInterval(() => setT(Math.floor(Date.now() / 1000)), secs * 1000);
    return () => clearInterval(id);
  }, [secs]);
  return t;
}
export const still = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
export async function copyText(text: string) {
  await navigator.clipboard.writeText(text);
}
