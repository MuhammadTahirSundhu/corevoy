import { memo, useEffect, useMemo, useRef } from 'react';
import type { PcFacts, PcMetrics, PeerId } from '../api/types';
import { TIPS } from '../lib/tips';
import { celsius, disk, ghz, mbit, mbs, NA, pct, ram, ramGb, share } from '../lib/units';
import { KEEP, useMetric } from '../state/app';
import { arc, polar } from './art';
import { Bar, Key, still } from './controls';

const A = 2.1, angle = (q: number) => -A + 2 * A * q;
const Ticks = memo(function Ticks() {
  const d = Array.from({ length: 21 }, (_, i) => {
    const [a, b] = polar(72, angle(i / 20)), [c, e] = polar(i % 5 ? 68 : 63, angle(i / 20));
    return `M${a.toFixed(1)} ${b.toFixed(1)}L${c.toFixed(1)} ${e.toFixed(1)}`;
  }).join('');
  return <path d={d} stroke="var(--soft)" strokeWidth="1.2" />;
});
const TRACK = arc(84, -A, A);

/** A speedometer. Only this drawing changes when its number changes. */
export function Meter({ peer, name, tip, pick }: { peer: PeerId; name: string; tip: string; pick: (m: PcMetrics) => { q: number; text: string } }) {
  const { q, text } = useMetric(peer, (m) => (m ? pick(m) : { q: 0, text: '...' }));
  return (
    <div role="img" aria-label={`${name}: ${text}`} data-tip={tip} className="meter">
      <svg viewBox="-110 -98 220 172" aria-hidden="true">
        <circle r="78" fill="url(#halo)" opacity=".7" />
        <path d={TRACK} fill="none" stroke="var(--track)" strokeWidth="7" strokeLinecap="round" />
        <path className="ar" d={TRACK} pathLength={100} fill="none" stroke={q > 0.9 ? 'var(--bad)' : 'url(#gGet)'} strokeWidth="7" strokeLinecap="round" strokeDasharray="100 200" style={{ strokeDashoffset: 100 - q * 100, opacity: q > 0.005 ? 1 : 0 }} />
        <Ticks />
        <text textAnchor="middle" y="42" fontSize="27" className="b" fill="var(--ink)">{text}</text>
        <text textAnchor="middle" y="62" fontSize="15" className="n" fill="var(--soft)">{name}</text>
      </svg>
      {/* The needle is a picture of its own: turning it inside the drawing above lays out the whole page for every frame. */}
      <svg viewBox="-60 -60 120 120" aria-hidden="true" className="nd" style={{ transform: `rotate(${angle(q).toFixed(3)}rad)` }}><path d="M-1.8 6L0 -57 1.8 6z" fill="var(--ink)" /><circle r="4.5" fill="var(--ink)" /></svg>
    </div>
  );
}
export function Meters({ peer, facts }: { peer: PeerId; facts: PcFacts }) {
  const all = facts.ram_mib;
  return (
    <div className="ms">
      <Meter peer={peer} name={`CPU, ${facts.threads} threads`} tip={TIPS.m_cpu} pick={(m) => ({ q: share(Math.round(m.cpu_pct), 100), text: pct(m.cpu_pct) })} />
      <Meter peer={peer} name={`RAM, of ${ramGb(all)} GB`} tip={TIPS.m_ram} pick={(m) => ({ q: Math.round(share(m.ram_used_mib, all) * 200) / 200, text: ram(m.ram_used_mib) })} />
    </div>
  );
}

interface CellProps { peer: PeerId; name: string; tip: string; pick: (m: PcMetrics) => { big: string; small: string; q: number } }
function Cell({ peer, name, tip, pick }: CellProps) {
  const { big, small, q } = useMetric(peer, (m) => (m ? pick(m) : { big: '...', small: '', q: 0 }));
  return (
    <div data-tip={tip} tabIndex={0} role="group" aria-label={`${name}: ${big}, ${small}`}>
      <small>{name}</small><b className={big === NA ? 'na' : ''}>{big}</b><small>{small}</small><Bar q={Math.round(q * 200) / 200} />
    </div>
  );
}
/** The six small numbers under the meters. */
export function Cells({ peer, facts: f }: { peer: PeerId; facts: PcFacts }) {
  return (
    <div className="mx">
      <Cell peer={peer} name="GPU" tip={TIPS.m_gpu} pick={(m) => ({
        big: pct(m.gpu_pct), q: share(m.gpu_pct, 100),
        // Graphics built into the processor have only some MB of their own: the total says enough there.
        small: f.vram_mib ? (m.vram_used_mib === null || f.vram_mib < 1024 ? `${ram(f.vram_mib)} VRAM` : `${(m.vram_used_mib / 1024).toFixed(1)}/${ramGb(f.vram_mib)} GB VRAM`) : f.gpu_name ? 'shares the RAM' : 'no graphics card',
      })} />
      <Cell peer={peer} name="CPU clock" tip={TIPS.m_clk} pick={(m) => ({ big: ghz(m.cpu_mhz), small: f.cpu_max_mhz ? `up to ${ghz(f.cpu_max_mhz)}` : 'top speed not known', q: share(m.cpu_mhz, f.cpu_max_mhz) })} />
      <Cell peer={peer} name="Disk free" tip={TIPS.m_dsk} pick={(m) => ({ big: disk(m.disk_free_mb), small: `of ${disk(f.disk_total_mb)}`, q: share(m.disk_free_mb, f.disk_total_mb) })} />
      <Cell peer={peer} name="Disk speed" tip={TIPS.m_dio} pick={(m) => ({ big: mbs(m.disk_read_mbs), small: `write ${mbs(m.disk_write_mbs)}`, q: share(m.disk_read_mbs + m.disk_write_mbs, 500) })} />
      <Cell peer={peer} name="Network" tip={TIPS.m_net} pick={(m) => ({ big: mbit(m.net_down_mbit), small: `up ${mbit(m.net_up_mbit)}`, q: share(m.net_down_mbit + m.net_up_mbit, f.net_link_mbit) })} />
      <Cell peer={peer} name="CPU heat" tip={TIPS.m_tmp} pick={(m) => ({ big: celsius(m.cpu_c), small: m.cpu_c === null ? 'no sensor' : 'slows at 95 °C', q: share(m.cpu_c, 100) })} />
    </div>
  );
}

const W = 400, H = 100, X = (i: number, n: number) => ((KEEP - n + i) * W) / (KEEP - 1);
/** Two layers of the last minute, the owner below. The picture glides to the left between two samples, so it never jumps. */
export function Wave({ own, shared, max, color, label }: { own: number[]; shared: number[]; max: number; color: 'get' | 'give'; label: string }) {
  const ref = useRef<SVGSVGElement>(null);
  const paths = useMemo(() => {
    if (own.length < 2 || max <= 0) return null;
    const line = (l: number[]) => l.map((v, i) => `${X(i, l.length).toFixed(1)} ${(H - Math.min(H, (v / max) * H)).toFixed(1)}`);
    const lo = line(own), hi = line(own.map((v, i) => v + (shared[i] ?? 0)));
    return { lo: `M${lo.join('L')}`, area: `M${lo.join('L')}L${W} ${H}L${X(0, lo.length)} ${H}z`, hi: `M${hi.join('L')}`, more: `M${hi.join('L')}L${[...lo].reverse().join('L')}z`, any: shared.some((v) => v > max * 0.004) };
  }, [own, shared, max]);
  useEffect(() => {
    if (!paths || still()) return;
    const run = ref.current?.animate([{ transform: `translateX(${100 / (KEEP - 1)}%)` }, { transform: 'none' }], { duration: 1000, easing: 'linear' });
    return () => run?.cancel();
  }, [paths]);
  return (
    <div className="wave">
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" aria-hidden="true"><path d={`M0 .5H${W}M0 50H${W}M0 99.5H${W}`} stroke="var(--line)" strokeWidth="1.5" /></svg>
      <svg ref={ref} viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={label}>
        {paths && <><path d={paths.area} fill="var(--own)" opacity=".42" /><path d={paths.lo} fill="none" stroke="var(--own)" strokeWidth="1.6" /></>}
        {paths?.any && <><path d={paths.more} fill={`var(--${color})`} opacity=".34" /><path d={paths.hi} fill="none" stroke={`var(--${color})`} strokeWidth="2" /></>}
      </svg>
    </div>
  );
}
const NONE: number[] = [];
/** CPU of the last minute: the owner below, shared jobs on top. */
export function Plot({ peer, owner, color }: { peer: PeerId; owner: string; color: 'get' | 'give' }) {
  const seen = useMetric(peer, (_, s) => s);
  return (
    <div className="plotbox" data-tip={TIPS.plot}>
      <div className="hd"><h2>CPU, last minute (%)</h2><div className="lg"><Key color="own">{owner}</Key><Key color={color}>Shared jobs</Key></div></div>
      <div className="plot">
        <div aria-hidden="true"><small>100</small><small>50</small><small>0</small></div>
        <Wave own={seen?.own ?? NONE} shared={seen?.shared ?? NONE} max={100} color={color} label="Processor use in the last minute, percent" />
      </div>
    </div>
  );
}
/** Two thin bars at the top of the other screens. */
export function Mini({ peer, all }: { peer: PeerId; all: number }) {
  const { cpu, mem } = useMetric(peer, (m) => ({ cpu: m ? Math.round(m.cpu_pct) : 0, mem: m ? Math.round(share(m.ram_used_mib, all) * 100) : 0 }));
  return (
    <div className="mini">
      <span data-tip={TIPS.m_cpu} role="img" aria-label={`CPU of this PC: ${cpu} %`}>CPU {cpu} %<Bar q={cpu / 100} /></span>
      <span data-tip={TIPS.m_ram} role="img" aria-label={`RAM of this PC: ${mem} %`}>RAM {mem} %<Bar q={mem / 100} /></span>
    </div>
  );
}
