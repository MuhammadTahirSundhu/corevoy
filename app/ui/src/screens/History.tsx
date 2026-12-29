import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { call } from '../api/api';
import type { AuditCheck, Entry, Kind } from '../api/types';
import { pcOf } from '../lib/model';
import { TIPS } from '../lib/tips';
import { clock, when } from '../lib/time';
import { Avatar } from '../parts/art';
import { Bar, Button, copyText, Pager, useFit } from '../parts/controls';
import { Icon } from '../parts/Icon';
import { attempt, open, say, useApp } from '../state/app';

export const KINDS: Record<Kind, [string, string]> = { access: ['Access', '#8a6fe0'], job: ['Jobs', '#1f7fd1'], power: ['Power', '#d9730d'], file: ['Files', '#5b8a90'], problem: ['Problems', '#d8434f'] };
const LIMIT = 200;
export const copyReport = async () => { await copyText(await call('make_report')); say('Report copied, without passwords or code'); };

export function History() {
  const v = useApp((s) => s), [kind, setKind] = useState<Kind | null>(null), [list, setList] = useState<Entry[] | null>(null), [seq, setSeq] = useState<number | null>(null);
  const [check, setCheck] = useState<AuditCheck | null>(null), [end, setEnd] = useState(false), [at, setAt] = useState(0), box = useRef<HTMLDivElement>(null), size = useFit(box, 39, 3);
  const load = useCallback(async (more: Entry[] | null) => {
    const got = await call('list_audit', { kind, before: more?.[more.length - 1]?.seq ?? null, limit: LIMIT });
    got.sort((a, b) => b.seq - a.seq);
    setEnd(got.length < LIMIT);
    setList([...(more ?? []), ...got]);
  }, [kind]);
  useEffect(() => {
    setAt(0);
    void attempt(() => load(null));
    void attempt(async () => setCheck(await call('check_audit')));
  }, [load]);
  const all = list ?? [], pages = Math.max(1, Math.ceil(all.length / size)), page = Math.min(at, pages - 1), rows = all.slice(page * size, page * size + size);
  const sel = all.find((e) => e.seq === seq) ?? rows[0], name = (e: Entry) => (e.pc === v.me ? v.pc_name : (pcOf(v, e.pc)?.name ?? 'Another PC'));
  const show = (e: Entry | undefined) => { if (e) { setSeq(e.seq); setAt(Math.floor(all.indexOf(e) / size)); } };
  const move = async (d: number) => {
    if (d > 0 && page + 1 >= pages - 1 && !end && list) await load(list);
    setAt(Math.max(0, page + d));
    setSeq(null);
  };
  const step = (d: number) => show(all[all.indexOf(sel as Entry) + d]);
  const line = useMemo(() => {
    const to = Math.ceil((Date.now() / 1000 + 60) / 3600) * 3600, first = all[Math.min(all.length, 120) - 1]?.at ?? to, hours = Math.min(24, Math.max(8, Math.ceil((to - first) / 3600))), from = to - hours * 3600;
    const seen = all.filter((e) => e.at >= from), n = new Map<string, number>();
    seen.forEach((e) => n.set(e.pc, (n.get(e.pc) ?? 0) + 1));
    return { from, to, seen, lanes: [...n].sort((a, b) => b[1] - a[1]).slice(0, 3).map(([pc]) => pc) };
  }, [all]);
  const X = (t: number) => 20 + ((t - line.from) / (line.to - line.from)) * 960, lanes = Math.max(1, line.lanes.length), marks = [0, 1, 2, 3, 4].map((i) => line.from + (i * (line.to - line.from)) / 4);
  return (
    <div className="body two">
      <section className="card">
        <div className="tabs" role="group" aria-label="Kind of event">
          <Button run={() => setKind(null)} aria-pressed={kind === null} tip="Shows every event.">All</Button>
          {(Object.keys(KINDS) as Kind[]).map((k) => <Button key={k} run={() => setKind(k)} aria-pressed={kind === k} tip={TIPS.filter}><i style={{ background: KINDS[k][1] }} aria-hidden="true" />{KINDS[k][0]}</Button>)}
          <Button className="end" run={() => open({ d: 'week' })} tip={TIPS.week}>This week</Button>
          <Button run={copyReport} tip={TIPS.report}>Copy report</Button>
        </div>
        <div className="tlw">
          <div className="tln">{line.lanes.map((pc) => <small key={pc}>{pc === v.me ? v.pc_name : (pcOf(v, pc)?.name ?? 'Another PC')}</small>)}{!line.lanes.length && <small>No events</small>}</div>
          <svg className="tl" viewBox={`0 0 1000 ${lanes * 42 + 6}`} preserveAspectRatio="none" role="img" aria-label={`${line.seen.length} events from ${clock(line.from)} to ${clock(line.to)}`}>
            {marks.map((t) => <path key={t} d={`M${X(t)} 4V${lanes * 42 + 2}`} stroke="var(--line)" vectorEffect="non-scaling-stroke" />)}
            {Array.from({ length: lanes }, (_, i) => <path key={i} d={`M20 ${24 + i * 42}H980`} stroke="var(--line)" vectorEffect="non-scaling-stroke" />)}
            {line.seen.map((e) => {
              const i = line.lanes.indexOf(e.pc), on = e === sel;
              return i < 0 ? null : <path key={e.seq} d={`M${X(e.at).toFixed(1)} ${24 + i * 42 - (on ? 16 : 11)}v${on ? 32 : 22}`} stroke={KINDS[e.kind][1]} strokeWidth={on ? 7 : 4} strokeLinecap="round" vectorEffect="non-scaling-stroke" />;
            })}
          </svg>
          <div className="tlh">{marks.map((t) => <small key={t}>{clock(t)}</small>)}</div>
        </div>
        <div className="tb fit" ref={box}>
          {rows.map((e) => (
            <Button key={e.seq} className={`tr ev5 ${e === sel ? 'on' : ''}`} run={() => setSeq(e.seq)} tip={TIPS.event} aria-pressed={e === sel}>
              <span className="soft">{clock(e.at)}</span><i className="dt" style={{ background: KINDS[e.kind][1] }} title={KINDS[e.kind][0]} /><span>{e.what}</span><span>{name(e)}</span><span>{e.who}</span><small>{e.detail}</small>
            </Button>
          ))}
          {list && !list.length && <p className="soft empty">Nothing of this kind yet.</p>}
        </div>
        <Pager at={page} pages={end ? pages : pages + 1} move={(d) => void attempt(() => move(d))} back="Newer" next="Older" />
      </section>
      <section className="card det" aria-label="Details of the chosen event">
        {sel ? (
          <>
            <div className="hd"><Avatar name={sel.who} me={sel.who_peer === v.me} /><span className="who"><b className="h2">{sel.who === 'App' ? 'The app' : sel.who}</b><small>{when(sel.at)}, {name(sel)}</small></span></div>
            <h2 className="bigger">{sel.what}</h2><p className="soft wrap">{sel.detail}</p>
            <dl><dt>Kind</dt><dd>{KINDS[sel.kind][0]}</dd><dt>Result</dt><dd>{sel.ok ? 'Worked' : 'Refused or failed'}</dd>{sel.job && <><dt>Job number</dt><dd>{sel.job.slice(0, 8)}</dd></>}<dt>App version</dt><dd>{sel.app_version}</dd></dl>
            <div data-tip="How busy the PC was at that moment."><small>CPU {sel.cpu_pct} %</small><Bar q={sel.cpu_pct / 100} /></div><div data-tip="How full the RAM was at that moment."><small>RAM {sel.ram_pct} %</small><Bar q={sel.ram_pct / 100} /></div>
            {check && <p className={`seal ${check.ok ? '' : 'broken'}`}><Icon name="lock" />{check.ok ? `Not changed, ${check.entries} entries checked` : `Entry ${check.first_bad ?? ''} was changed or removed`}</p>}
            <div className="row">
              <Button run={() => step(1)} disabled={all.indexOf(sel) >= all.length - 1} tip="Goes to the event before this one.">Earlier</Button>
              <Button run={() => step(-1)} disabled={all.indexOf(sel) <= 0} tip="Goes to the event after this one.">Later</Button>
              <Button run={async () => { const c = await call('check_audit'); setCheck(c); say(c.ok ? 'Checked. Nothing was changed' : 'The log was changed', { bad: !c.ok }); }} tip={TIPS.checkLog}>Check again</Button>
            </div>
          </>
        ) : <p className="soft">Choose an event.</p>}
      </section>
    </div>
  );
}
