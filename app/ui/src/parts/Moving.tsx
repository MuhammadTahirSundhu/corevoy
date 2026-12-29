import { memo, useEffect, useRef } from 'react';
import { still } from './controls';

const GAP = 40, SPEED = 26, STEPS = 14;
const count = (length: number) => Math.max(2, Math.min(10, Math.round(length / GAP)));
function run(g: Element, d: string, n: number, hidden: (x: number) => boolean) {
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  path.setAttribute('d', d);
  const all = path.getTotalLength(), duration = (all / SPEED) * 1000;
  const frames = Array.from({ length: STEPS + 1 }, (_, i) => {
    const at = (all * i) / STEPS, a = path.getPointAtLength(Math.max(0, at - 1)), b = path.getPointAtLength(Math.min(all, at + 1)), p = path.getPointAtLength(at);
    const turn = (Math.atan2(b.y - a.y, b.x - a.x) * 180) / Math.PI;
    return { transform: `translate(${p.x.toFixed(1)}px, ${p.y.toFixed(1)}px) rotate(${turn.toFixed(1)}deg)`, opacity: i === 0 || i === STEPS || hidden(p.x) ? 0 : 1 };
  });
  const runs = [...g.children].map((e, i) => e.animate(frames, { duration, iterations: Infinity, delay: (-duration * i) / n }));
  return () => runs.forEach((r) => r.cancel());
}
/**
 * Small lights that move along a cable, from the giver to the user.
 * Only `transform` changes, so the graphics card moves them. A moving dash pattern looks the same,
 * but the browser must then lay out and paint the whole drawing for every frame.
 */
/** The same lights as plain boxes over the drawing: inside a drawing the browser lays all of it out for every frame. `from` and `to`: where they are hidden, under a label. */
export const Lights = memo(function Lights({ d, length, from, to }: { d: string; length: number; from: number; to: number }) {
  const ref = useRef<HTMLDivElement>(null), n = count(length);
  useEffect(() => (ref.current && !still() ? run(ref.current, d, n, (x) => x > from && x < to) : undefined), [d, n, from, to]);
  return <div ref={ref} className="lights" aria-hidden="true">{Array.from({ length: n }, (_, i) => <i key={i} />)}</div>;
});
export const Moving = memo(function Moving({ d, length }: { d: string; length: number }) {
  const ref = useRef<SVGGElement>(null), n = count(length);
  useEffect(() => (ref.current && !still() ? run(ref.current, d, n, () => false) : undefined), [d, n]);
  return <g ref={ref} className="moving">{Array.from({ length: n }, (_, i) => <rect key={i} x="-2.5" y="-1.2" width="5" height="2.4" rx="1.2" />)}</g>;
});
