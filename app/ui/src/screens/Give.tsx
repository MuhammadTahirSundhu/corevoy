import { diskAway, SPACE, SPACE_NAME, SYSTEM } from '../lib/system';
import { call } from '../api/api';
import { useMemo } from 'react';
import type { PeerId, SharePolicy } from '../api/types';
import { artOf, jobName, lent, mayUse, myPc, needs, notReady, uniq } from '../lib/model';
import { TIPS } from '../lib/tips';
import { disk, NA, ram, ramGb, threads } from '../lib/units';
import { arc, Face, Pc, polar, Ring } from '../parts/art';
import { Button, Key, Pager, Range, Switch, useDraft, usePages } from '../parts/controls';
import { JobCard } from '../parts/JobCard';
import { Wave } from '../parts/meters';
import { held, phaseOf, RingPc, Stream, type Line } from '../parts/Stream';
import { go, open, setLend, setPolicy, useApp, useMetric } from '../state/app';

const R = 140, WIDTH = 15, END = 2.2;
/** The big dial: all RAM of this PC, what the owner uses, what others use, and the limit. */
function Dial({ all, own, others, max, room }: { all: number; own: number; others: number; max: number; room: number }) {
  const T = (gb: number) => -END + (2 * END * Math.min(gb, all)) / all, step = all <= 16 ? 1 : all <= 32 ? 2 : all / 16, big = step * 4;
  const marks = useMemo(() => Array.from({ length: Math.floor(all / step) + 1 }, (_, i) => i * step), [all, step]);
  const part = (gb: number) => Math.max(0, Math.min(1, gb / all)) * 100;
  // One arc for all parts: a part slides when its numbers change.
  const seg = (a: number, b: number, color: string, opacity = 1) => <path className="arcp" d={arc(R, -END, END)} pathLength={100} fill="none" stroke={color} strokeWidth={WIDTH} style={{ strokeDasharray: `${Math.max(0, part(b) - part(a) - 0.5)} 200`, strokeDashoffset: -part(a) - 0.25, opacity: b - a > 0.05 ? opacity : 0 }} />;
  return (
    <svg viewBox="-190 -180 380 318" role="img" className="dialsvg" data-tip={TIPS.ramMax} aria-label={`You use ${own} GB, others use ${others} GB, up to ${max} GB of ${all} GB RAM can be shared`}>
      <circle r="125" fill="url(#halo2)" />
      {seg(0, all, 'var(--track)')}{seg(0, own, 'var(--own)')}{seg(own, own + room, 'var(--give)', 0.3)}{seg(own, own + Math.min(others, all - own), 'url(#gGive)')}
      {marks.map((m) => {
        const main = Math.abs(m / big - Math.round(m / big)) < 0.01, [x1, y1] = polar(R - 14, T(m)), [x2, y2] = polar(R - (main ? 24 : 19), T(m)), [tx, ty] = polar(R + 30, T(m));
        return <g key={m}><path d={`M${x1} ${y1}L${x2} ${y2}`} stroke="var(--soft)" strokeWidth="1.3" />{main && <text x={tx} y={ty + 5} fontSize="14" textAnchor="middle" fill="var(--soft)">{Math.round(m)}</text>}</g>;
      })}
      <path className="hand" style={{ transform: `rotate(${T(own + room).toFixed(3)}rad)` }} d={`M0 ${13 - R}V${-13 - R}`} stroke="var(--ink)" strokeWidth="3" strokeLinecap="round" />
      <text textAnchor="middle" y="6" fontSize="58" className="b" fill="var(--ink)">{max}</text><text textAnchor="middle" y="32" fontSize="16" fill="var(--soft)">GB RAM at most for others</text>
      <g fontSize="15" textAnchor="middle" fill="var(--ink)"><circle cx="-98" cy="112" r="4.5" fill="var(--own)" /><text x="-48" y="117">You {own} GB</text><circle cx="14" cy="112" r="4.5" fill="var(--give)" /><text x="70" y="117">Others {others} GB</text></g>
    </svg>
  );
}
function Limit({ name, tip, value, max, unit, of, save, off }: { name: string; tip: string; value: number; max: number; unit: string; of: string; save: (n: number) => Promise<unknown>; off?: string }) {
  const [n, setN] = useDraft(value, save);
  return <label><span>{name}</span><Range label={`${name} for others, ${unit}`} tip={tip} min={0} max={max} value={off ? 0 : n} text={`${n} ${unit}`} onChange={setN} disabled={!!off} /><b>{off ?? `${n} ${unit}`}</b><small>{of}</small></label>;
}
const MODES = [
  { mode: 'automatic', name: 'Automatic', sub: 'Less when you work', tip: TIPS.automatic, give: 'M4 52H28C40 52 40 18 54 18H74C88 18 86 46 98 46H116', own: 'M4 20H28C40 20 40 56 54 56H74C88 56 86 26 98 26H116' },
  { mode: 'fixed', name: 'Fixed', sub: 'Always the same', tip: TIPS.fixed, give: 'M4 34H116', own: 'M4 20H28C40 20 40 56 54 56H74C88 56 86 14 98 14H116' },
] as const;

const NONE: number[] = [];
/** RAM of the last minute, yours below and that of others on top. */
function RamMinute({ peer, all }: { peer: PeerId; all: number }) {
  const seen = useMetric(peer, (_, s) => s), top = Math.round(ramGb(all));
  return (
    <section className="card minute" data-tip="RAM of this PC in the last minute. Others get less when you need more.">
      <div className="hd"><h2><i className="beat g" aria-hidden="true" />RAM in GB</h2><div className="lg"><Key color="own">You</Key><Key color="give">Others</Key></div></div>
      <div className="plot"><div aria-hidden="true"><small>{top}</small><small>{top / 2}</small><small>0</small></div><Wave own={seen?.ramOwn ?? NONE} shared={seen?.ramShared ?? NONE} max={all} color="give" label="RAM used by you and by others in the last minute" /></div>
      <div className="hours"><span>1 min ago</span><span>30 s</span><span>now</span></div>
    </section>
  );
}
export const PauseButton = ({ on }: { on: boolean }) =>
  on ? <Button run={() => setLend(false)} tip={TIPS.pause}>Pause</Button> : <Button className="go" run={() => setLend(true)} tip={TIPS.resume}>Share</Button>;

/** Everyone in a group with me, and guests with a pass. Who uses this PC now comes first, with a cable that shows the power. */
function Users({ others }: { others: number }) {
  const v = useApp((s) => s), jobs = lent(v), busy = uniq(jobs.map((j) => j.user));
  const may = v.pcs.filter((p) => p.peer !== v.me && !busy.includes(p.peer) && mayUse(v, p.peer)).sort((a, b) => Number(b.online) - Number(a.online) || a.name.localeCompare(b.name));
  const list = [
    ...busy.map((peer) => { const p = v.pcs.find((x) => x.peer === peer), l = jobs.filter((j) => j.user === peer); return { peer, name: p?.mine ? 'You' : (l[0]?.user_name || p?.person || 'A guest'), pc: p?.name ?? 'Guest', now: `${ram(needs(l).ram_mib)} RAM`, jobs: l, on: true, p }; }),
    ...may.map((p) => ({ peer: p.peer, name: p.mine ? 'You' : p.person || 'Someone', pc: p.name, now: '', jobs: [], on: p.online, p })),
  ];
  const { page, ...pager } = usePages(list, 3);
  const lines = page.map((x): Line => ({ id: x.peer, state: x.jobs.length ? 'job' : x.on ? 'ready' : 'off', ram: needs(x.jobs).ram_mib, phase: phaseOf(x.jobs) }));
  return (
    <section className="card list" aria-label="Who can use this PC">
      <div className="hd"><h2>Who can use it</h2><div className="row"><Pager small {...pager} /><Button className="chip" run={() => open({ d: 'invite' })} tip={TIPS.invite}>Add a PC</Button></div></div>
      <Stream side="give" lines={lines} note={others ? `gives ${others} GB RAM` : 'nobody uses it'}>
        {page.map((x) => (
          <Button key={x.peer} className={`pick ${x.on ? '' : 'dim'}`} data-line={x.peer} run={() => open(x.p ? { d: 'person', peer: x.peer } : { d: 'pause' })} tip={x.p ? TIPS.person : TIPS.pause} aria-label={`${x.name}, ${x.pc}. ${x.now ? `Uses ${x.now} now` : x.on ? 'Can use it' : 'Off'}`}>
            <svg viewBox="-50 -50 100 100" aria-hidden="true">{x.p ? <RingPc peer={x.peer} all={x.p.facts.ram_mib} {...held(x.p.jobs, v.me)} art={artOf(x.p.facts)} lit="var(--get)" off={!x.on} /> : <Face name={x.name} />}</svg>
            <span className="who"><b>{x.name}</b><small>{x.pc}</small><small className={x.now || x.on ? 'inkish' : ''}>{x.jobs[0] ? `${jobName(x.jobs[0])}${x.jobs.length > 1 ? ` +${x.jobs.length - 1}` : ''}, ${needs(x.jobs).threads} threads` : x.on ? 'Can use it' : 'Off'}</small></span>
          </Button>
        ))}
        {!list.length && <p className="soft none">Nobody yet. Add a PC, then its owner can use your power.</p>}
      </Stream>
    </section>
  );
}
function Running({ all }: { all: number }) {
  const v = useApp((s) => s), jobs = lent(v), { page, ...pager } = usePages(jobs, 2);
  return (
    <div className="duo">
      <section className="card list" aria-label="Running on this PC now">
        <div className="hd"><h2>Running now</h2>{jobs.length > 2 && <Pager small {...pager} />}{jobs.length > 0 && <Button className="no chip" run={() => open({ d: 'pause' })} tip={TIPS.stopAll} aria-label="Stop everything">Stop all</Button>}<Button className="chip" run={() => go('jobs')} tip={TIPS.allJobs}>All jobs</Button></div>
        <div className="rows">{page.map((j) => <JobCard key={j.spec.id} job={j} />)}</div>
        {!jobs.length && <p className="soft none">Nobody uses this PC now. All its power is yours.</p>}
      </section>
      <RamMinute peer={v.me} all={all} />
    </div>
  );
}
export function Give() {
  const v = useApp((s) => s), pc = myPc(v), p = v.policy, all = pc?.facts.ram_mib ?? 0;
  const own = useMetric(v.me, (m) => (m ? ramGb(Math.round(Math.max(0, m.ram_used_mib - m.ram_shared_mib) / 512) * 512) : 0));
  const patch = (part: Partial<SharePolicy>) => setPolicy(part), others = ramGb(needs(lent(v)).ram_mib);
  const [gb, setGb] = useDraft(ramGb(p.max.ram_mib), (n) => patch({ max: { ...p.max, ram_mib: n * 1024 } }));
  if (!pc) return <div className="body"><section className="card middle"><p className="soft">This PC is still being read.</p></section></div>;
  if (!v.lend || v.paused) {
    return (
      <div className="body"><section className="card middle">
        <svg viewBox="-170 -170 340 340" className="bigpc" role="img" aria-label="This PC is not sharing"><Ring all={ramGb(all)} r={140} width={12} parts={[{ value: own, color: 'var(--own)' }]} /><g transform="scale(2)"><Pc art={artOf(pc.facts)} /></g></svg>
        <p className="soft">Your work always comes first, also when you share.</p><div className="row"><Button className="go" run={() => setLend(true)} tip={TIPS.resume}>Share this PC</Button><Button run={() => open({ d: 'pc', peer: v.me })} tip={TIPS.details}>This PC in numbers</Button></div>
      </section></div>
    );
  }
  if (notReady(v)) {
    const s = v.setup, busy = s.state === 'installing', text = busy ? `${s.step}, ${s.pct} %` : s.state === 'needs_restart' ? `Restart ${SYSTEM} once, then others can use this PC.` : s.state === 'failed' ? s.message : s.state === 'disk_away' ? diskAway(s.disk) : `The ${SPACE} for the jobs of others is not ready.`;
    return (
      <div className="body"><section className="card middle">
        <svg viewBox="-170 -170 340 340" className="bigpc" role="img" aria-label="This PC is not ready to share"><Ring all={ramGb(all)} r={140} width={12} parts={[{ value: own, color: 'var(--own)' }]} /><g transform="scale(2)"><Pc art={artOf(pc.facts)} /></g></svg>
        <p className="soft" role="status">{text}</p><div className="row">{s.state === 'disk_away' ? <Button className="go" run={() => call('install_space')} tip={TIPS.lookAgain}>Look again</Button> : <Button className="go" run={() => open({ d: 'where' })} tip={TIPS.where}>{busy || s.state === 'needs_restart' ? 'Show' : 'Set it up'}</Button>}<Button run={() => setLend(false)} tip={TIPS.lend}>Do not share now</Button></div>
      </section></div>
    );
  }
  const f = pc.facts, hours = p.hours.filter(Boolean).length, top = Math.max(1, Math.floor((all - p.reserve_ram_mib) / 1024)), total = ramGb(all);
  return (
    <div className="body give">
      <section className="card dialbox" aria-label="How much you share">
        <div className="hd"><h2>How much you share</h2><Button className="chip" run={() => open({ d: 'pc', peer: v.me })} tip={TIPS.details}>This PC</Button></div>
        <Dial all={total} own={own} others={others} max={gb} room={Math.max(others, Math.min(gb, Math.max(0, total - own - ramGb(p.reserve_ram_mib))))} />
        <Range label="Share up to, GB RAM" tip={TIPS.ramMax} text={`${gb} GB RAM`} min={1} max={top} value={gb} onChange={setGb} />
        <div className="lims">
          <Limit name="CPU" tip={TIPS.cpuMax} value={p.max.threads} max={Math.max(1, f.threads - 1)} unit="threads" of={`of ${threads(f.threads)}`} save={(n) => patch({ max: { ...p.max, threads: n } })} />
          <Limit name="GPU" tip={TIPS.gpuMax} value={0} max={100} unit="%" of="Only yours" off="Not yet" save={async () => {}} />
          <Limit name="Disk" tip={TIPS.diskMax} value={Math.round(p.max.disk_mib / 1024)} max={Math.max(20, Math.min(500, Math.round(f.disk_total_mb / 2000)))} unit="GB" of={f.disk_total_mb ? `of ${disk(f.disk_total_mb)}` : NA} save={(n) => patch({ max: { ...p.max, disk_mib: n * 1024 } })} />
        </div>
      </section>
      <Users others={others} /><Running all={all} />
      <section className="card rules" aria-label="Your rules">
        <div className="modes" role="group" aria-label="How the limit works">
          {MODES.map((m) => (
            <Button key={m.mode} run={() => patch({ mode: m.mode })} tip={m.tip} aria-pressed={p.mode === m.mode}>
              <span className="draw"><svg viewBox="0 0 120 70" aria-hidden="true"><path d={m.give} fill="none" stroke="var(--give)" strokeWidth="3" strokeLinecap="round" /><path d={m.own} fill="none" stroke="var(--own)" strokeWidth="2" strokeDasharray="3 4" /></svg></span>{m.name}<small>{m.sub}</small>
            </Button>
          ))}
        </div>
        <div className="rows">
          <Switch icon="net" title="Internet" sub="Jobs may go online" on={p.internet} run={() => patch({ internet: !p.internet })} tip={TIPS.internet} />
          <Switch icon="awake" title="Stay awake" sub="While jobs run" on={p.stay_awake} run={() => patch({ stay_awake: !p.stay_awake })} tip={TIPS.awake} />
          <Switch icon="plug" title="Only plugged in" sub="Pause on battery" on={p.only_plugged_in} run={() => patch({ only_plugged_in: !p.only_plugged_in })} tip={TIPS.plugged} />
        </div>
        <div className="set">
          <Button run={() => open({ d: 'where' })} tip={TIPS.where}><small>Runs in</small>{SPACE_NAME}</Button>
          <Button run={() => open({ d: 'hours' })} tip={TIPS.hours}><small>Hours</small>{hours === 24 ? 'Any time' : `${hours} of 24`}</Button>
          <Button run={() => open({ d: 'fair' })} tip={TIPS.fair}><small>People</small>{p.weights.some(([, w]) => w !== 5) ? 'Changed' : 'Fair share'}</Button>
          <Button run={() => open({ d: 'keep' })} tip={TIPS.mine}><small>Always mine</small>{ram(p.reserve_ram_mib)} RAM</Button>
        </div>
      </section>
    </div>
  );
}
