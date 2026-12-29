import { memo, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import type { JobId, JobView, PeerId, Power, SharedJob } from '../api/types';
import { artOf, badCode, ended, myPc } from '../lib/model';
import { TIPS } from '../lib/tips';
import { set, useApp, useMetric } from '../state/app';
import { Pc, Ring, type ArtName } from './art';
import { Lights } from './Moving';

/** What a job would take, drawn as a pulsing part of the ring before it starts. */
export interface Ghost { peer: PeerId; need: Power }
/** One cable: `job` = power moves, `ready` = connected, `off` = no connection. */
export interface Line { id: PeerId; state: 'job' | 'ready' | 'off'; ram: number; phase: 'copy' | 'run' | 'back'; ghost?: boolean }

const gb = (mib: number) => Number((mib / 1024).toFixed(1)), GAP = 8, HIGH = 104;
export const phaseOf = (l: JobView[]): Line['phase'] => (l.some((j) => j.state.state === 'copying') ? 'copy' : l.some((j) => j.state.state === 'returning') ? 'back' : 'run');
/** RAM of a PC that my jobs and the jobs of others hold now. */
export function held(jobs: SharedJob[], me: PeerId) {
  const run = jobs.filter((j) => !ended(j) && j.state.state !== 'waiting'), sum = (l: SharedJob[]) => l.reduce((n, j) => n + j.power.ram_mib, 0);
  return { mine: sum(run.filter((j) => j.user === me)), others: sum(run.filter((j) => j.user !== me)) };
}

interface RingPcProps { peer: PeerId; all: number; mine: number; others: number; ghost?: number; art: ArtName | null; off?: boolean; lit: string; done?: boolean; children?: ReactNode }
/** A PC inside a ring; the whole ring is all its RAM. */
export function RingPc({ peer, all, mine, others, ghost = 0, art, off, lit, done, children }: RingPcProps) {
  // Steps of a quarter GB: the ring moves when it means something, not every second.
  const own = useMetric(peer, (m) => (m ? Math.round(Math.max(0, m.ram_used_mib - m.ram_shared_mib) / 256) * 256 : 0));
  return (
    <>
      <circle r="38" fill="var(--field)" />
      <Ring all={all} r={45} width={7} parts={[{ value: own, color: 'var(--own)' }, { value: mine, color: 'url(#gGet)' }, { value: others, color: 'url(#gGive)' }, { value: ghost, color: 'var(--get)', className: 'pulse' }]} />
      {art ? <g transform="scale(.66)"><Pc art={art} lit={lit} off={off} /></g> : children}
      {done && <path className="done" pathLength={100} d="M-22 2L-6 18 24 -16" fill="none" stroke="var(--ok)" strokeWidth="8" strokeLinecap="round" strokeLinejoin="round" />}
    </>
  );
}

interface Ends { x1: number; y1: number; x2: number; y2: number }
const curve = ({ x1, y1, x2, y2 }: Ends) => { const m = (x1 + x2) / 2; return `M${x1} ${y1}C${m} ${y1} ${m} ${y2} ${x2} ${y2}`; };
/** Half the width of the label in the middle of a cable. */
const halfOf = (text: string) => text.length * 4.2 + 11;
interface CableProps { line: Line; x1: number; y1: number; x2: number; y2: number; hot: boolean }
const Cable = memo(function Cable({ line, x1, y1, x2, y2, hot }: CableProps) {
  const m = (x1 + x2) / 2, d = curve({ x1, y1, x2, y2 });
  if (line.state !== 'job') return <path className={`wire ${line.ghost ? 'soon' : ''}`} d={d} fill="none" stroke={line.ghost || hot ? 'var(--get)' : 'var(--own)'} opacity={line.ghost || hot ? 0.95 : line.state === 'off' ? 0.28 : 0.6} strokeWidth={line.ghost || hot ? 2.4 : 1.6} strokeDasharray={line.state === 'off' ? '2 9' : '3 7'} />;
  const w = Math.min(9, 3.5 + gb(line.ram) * 0.35), text = `${gb(line.ram)} GB`, half = halfOf(text);
  return (
    <g className="wire">
      <path className="cable" pathLength={100} d={d} stroke="url(#gStream)" opacity={hot ? 0.34 : 0.17} strokeWidth={w * 4} />
      <path className="cable" pathLength={100} d={d} stroke="url(#gStream)" strokeWidth={w} />
      <path d={`M${x2 - 3} ${y2 - 9}L${x2 + 11} ${y2}L${x2 - 3} ${y2 + 9}z`} fill="var(--get2)" />
      {line.phase !== 'run' && [0, 1, 2].map((i) => <path key={i} className={`paper ${line.phase}`} d="M-7 -9H3L8 -4V9H-7z" style={{ offsetPath: `path('${d}')`, animationDelay: `${i * 0.28}s` }} />)}
      <g transform={`translate(${m} ${(y1 + y2) / 2})`}><rect x={-half} y="-13" width={half * 2} height="26" rx="13" fill="var(--solid)" stroke="var(--edge)" /><text textAnchor="middle" y="5" fontSize="14" fill="var(--ink)">{text}</text></g>
    </g>
  );
});

/** PCs where a job of mine has just ended well: they show a check mark for a moment. */
export function useDone(): PeerId[] {
  const done = useApp((v) => v.jobs.filter((j) => j.state.state === 'done' && badCode(j) === null && j.sharer).map((j) => `${j.spec.id} ${j.sharer}`).join('\n'));
  const before = useRef<Set<JobId> | null>(null), [now, setNow] = useState<PeerId[]>([]);
  useEffect(() => {
    const all = done.split('\n').filter(Boolean).map((x) => x.split(' ') as [JobId, PeerId]);
    const fresh = before.current ? all.filter(([id]) => !before.current?.has(id)).map(([, peer]) => peer) : [];
    before.current = new Set(all.map(([id]) => id));
    if (!fresh.length) return;
    setNow(fresh);
    const id = setTimeout(() => setNow([]), 2600);
    return () => clearTimeout(id);
  }, [done]);
  return now;
}

/**
 * The live picture: the cards of the other PCs on one side, this PC on the other, power moves between them.
 * `get`: from the cards on the left into this PC. `give`: from this PC to the cards on the right.
 */
export function Stream({ side, lines, note, children }: { side: 'get' | 'give'; lines: Line[]; note: string; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null), [[w, h], setSize] = useState([0, 0]), [hot, setHot] = useState<PeerId | null>(null);
  const v = useApp((s) => s), pc = myPc(v), busy = v.alerts.some((a) => a.kind === 'owner_busy'), n = Math.max(1, lines.length);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const look = () => setSize([el.clientWidth, el.clientHeight]);
    look();
    const watch = new ResizeObserver(look);
    watch.observe(el);
    return () => watch.disconnect();
  }, []);
  const get = side === 'get', col = Math.min(330, w * 0.5), row = Math.min(HIGH, (h - GAP * (n - 1)) / n), size = Math.min(1.5, (h - 62) / 110, w / 420), r = 50 * size, mx = get ? w - Math.max(r, 62) - 14 : Math.max(r, 62) + 14, my = (h - 44) / 2 + 2;
  const ends = lines.map((_, i): Ends => {
    const y = h / 2 + (i - (n - 1) / 2) * (row + GAP);
    return get ? { x1: col, y1: y, x2: mx - r - 14, y2: my } : { x1: mx + r + 4, y1: my, x2: w - col - 13, y2: y };
  });
  const over = (e: { target: EventTarget }) => setHot((e.target instanceof Element && e.target.closest('[data-line]')?.getAttribute('data-line')) || null);
  const used = pc ? held(pc.jobs, v.me) : { mine: 0, others: 0 };
  return (
    <div ref={box} className={`stream ${side}`} onPointerOver={over} onPointerLeave={() => setHot(null)} onFocus={over} onBlur={() => setHot(null)}>
      {w > 0 && (
        <svg width={w} height={h} role="group" aria-label={get ? 'Power flows from the PCs on the left into this PC' : 'Power flows from this PC to the PCs on the right'}>
          <defs><linearGradient id="gStream" gradientUnits="userSpaceOnUse" x1={get ? col : mx} x2={get ? mx : w - col} y1="0" y2="0"><stop stopColor="var(--give)" /><stop offset="1" stopColor="var(--get2)" /></linearGradient></defs>
          {lines.map((l, i) => <Cable key={`${l.id}-${l.state}`} line={l} {...ends[i]!} hot={hot === l.id} />)}
          {pc && (
            <g transform={`translate(${mx} ${my})`}>
              <g className="node" role="button" tabIndex={0} data-tip={TIPS.selectPc} aria-label={`This PC. ${note}`} onClick={() => set({ pc: v.me })} onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); set({ pc: v.me }); } }}>
                <circle className="hit" r={r + 16} fill={get ? 'url(#halo)' : 'url(#halo2)'} />
                <g transform={`scale(${size})`} className={busy ? 'busyring' : ''}><RingPc peer={v.me} all={pc.facts.ram_mib} {...used} art={artOf(pc.facts)} lit={get ? 'var(--get)' : 'var(--give)'} /></g>
                <text textAnchor="middle" y={r + 24} fontSize="15" className="b" fill="var(--ink)">This PC</text>
                <text textAnchor="middle" y={r + 42} fontSize="13.5" fill="var(--soft)">{note}</text>
              </g>
            </g>
          )}
        </svg>
      )}
      {w > 0 && lines.map((l, i) => {
        const e = ends[i]!, m = (e.x1 + e.x2) / 2, half = halfOf(`${gb(l.ram)} GB`);
        return l.state === 'job' && <Lights key={l.id} d={curve(e)} length={Math.hypot(e.x2 - e.x1, e.y2 - e.y1)} from={m - half} to={m + half} />;
      })}
      {w > 0 && <div className="cards" style={{ width: col, gridAutoRows: row, gap: GAP }}>{children}</div>}
    </div>
  );
}
