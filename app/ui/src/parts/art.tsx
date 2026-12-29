import type { ReactNode } from 'react';

export type ArtName = 'lap' | 'desk' | 'tower';
const LINES: Record<ArtName, { body: ReactNode; lit: ReactNode }> = {
  lap: {
    body: <><rect x="-30" y="-25" width="60" height="40" rx="4" fill="var(--field)" /><path d="M-41 21H41" /></>,
    lit: <path d="M-19 -13h22M-19 -5h34M-19 3h15" />,
  },
  desk: {
    body: (
      <>
        <rect x="-42" y="-27" width="58" height="38" rx="4" fill="var(--field)" /><path d="M-13 11v11M-25 22H-1" />
        <rect x="25" y="-27" width="19" height="49" rx="3" fill="var(--field)" /><path d="M31 -18h7M31 -12h7" />
      </>
    ),
    lit: <><path d="M-32 -16h20M-32 -8h32M-32 0h14" /><path d="M34.5 13v.1" strokeWidth="4" /></>,
  },
  tower: {
    body: (
      <>
        <rect x="-24" y="-36" width="48" height="70" rx="5" fill="var(--field)" /><path d="M-15 -26H4M-15 -18H4M-17 34v4M17 34v4" />
        <path d="M-15 1H15M-15 8H15M-15 15H15M-15 22H15" opacity=".55" />
      </>
    ),
    lit: <path d="M14 -22v.1" strokeWidth="6" />,
  },
};
/** A PC, about 100 wide, centred on 0,0. */
export function Pc({ art, lit = 'var(--get)', off = false }: { art: ArtName; lit?: string; off?: boolean }) {
  return (
    <g className="dv" fill="none" stroke={off ? 'var(--soft)' : 'var(--ink)'} strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
      {LINES[art].body}
      <g stroke={off ? 'var(--soft)' : lit}>{LINES[art].lit}</g>
    </g>
  );
}
export function PcPicture({ art, lit, off, box = '-60 -40 120 80', className }: { art: ArtName; lit?: string; off?: boolean; box?: string; className?: string }) {
  return <svg viewBox={box} className={className} aria-hidden="true"><Pc art={art} lit={lit} off={off} /></svg>;
}
/** A person, as the first letter in a circle. */
export function Face({ name, me = false }: { name: string; me?: boolean }) {
  return (
    <g>
      <circle r="40" fill={me ? '#2458e6' : 'var(--field)'} stroke="var(--edge)" strokeWidth="2" />
      <text textAnchor="middle" y="12" fontSize="34" fill={me ? '#fff' : 'var(--ink)'}>{(name || '?').slice(0, 1).toUpperCase()}</text>
    </g>
  );
}
export const Avatar = ({ name, me }: { name: string; me?: boolean }) => (
  <svg className="av" viewBox="-42 -42 84 84" aria-hidden="true"><Face name={name} me={me} /></svg>
);

const at = (r: number, a: number): [number, number] => [r * Math.sin(a), -r * Math.cos(a)];
/** Part of a circle, from angle a to b in radians, 0 is up. */
export function arc(r: number, a: number, b: number): string {
  const [x, y] = at(r, a), [u, v] = at(r, b);
  return `M${x.toFixed(1)} ${y.toFixed(1)}A${r} ${r} 0 ${b - a > Math.PI ? 1 : 0} 1 ${u.toFixed(1)} ${v.toFixed(1)}`;
}
export const polar = at;

export interface Part { value: number; color: string; className?: string }
/** The whole circle is all the RAM of a PC; each part slides when it changes. */
export function Ring({ all, parts, r, width = 8 }: { all: number; parts: Part[]; r: number; width?: number }) {
  let from = 0;
  return (
    <g className="ring" fill="none" strokeWidth={width}>
      <circle r={r} stroke="var(--track)" />
      {parts.map((p, i) => {
        const size = all > 0 ? Math.min(100 - from, (p.value / all) * 100) : 0, start = from;
        from += size;
        return (
          <circle key={i} r={r} pathLength={100} stroke={p.color} className={`sg ${p.className ?? ''}`} style={{ strokeDasharray: `${Math.max(0, size - 0.8)} 100`, strokeDashoffset: -start, opacity: size > 0.8 ? undefined : 0 }} />
        );
      })}
    </g>
  );
}
/** Gradients used by all drawings. Once per window. */
export const Defs = () => (
  <svg width="0" height="0" className="defs" aria-hidden="true">
    <defs>
      <linearGradient id="gGet"><stop stopColor="var(--get)" /><stop offset="1" stopColor="var(--get2)" /></linearGradient>
      <linearGradient id="gGive"><stop stopColor="var(--give)" /><stop offset="1" stopColor="var(--give2)" /></linearGradient>
      <radialGradient id="halo"><stop offset=".35" stopColor="var(--get)" stopOpacity=".24" /><stop offset="1" stopColor="var(--get)" stopOpacity="0" /></radialGradient>
      <radialGradient id="halo2"><stop stopColor="var(--give)" stopOpacity=".2" /><stop offset="1" stopColor="var(--give)" stopOpacity="0" /></radialGradient>
    </defs>
  </svg>
);
