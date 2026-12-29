import type { JobId, JobView, StateView, WeekUse } from '../api/types';
import { badCode, choiceOf, giver, jobName, pcOf, TOOLS, WHAT } from '../lib/model';
import { TIPS } from '../lib/tips';
import { count, disk, ram, threads } from '../lib/units';
import { date, lasted, when } from '../lib/time';
import { Button, copyText } from '../parts/controls';
import { Title } from '../parts/DialogFrame';
import { say, shut, useApp } from '../state/app';

const Close = () => <Button run={shut} tip={TIPS.close}>Close</Button>;
const quote = (a: string) => (/^[\w@%+=:,./-]+$/.test(a) ? a : `'${a}'`);
/** Only what this PC recorded. Whether the work is good is not known here, and the text says so. */
export function facts(v: StateView, j: JobView): [string, string][] {
  const st = j.state, by = giver(v, j), need = j.spec.need, name = j.sharer_name ?? pcOf(v, j.sharer)?.name ?? 'No PC';
  const code = st.state === 'done' || st.state === 'failed' ? st.exit_code : null;
  const end = st.state === 'done' ? (badCode(j) === null ? 'Finished' : 'Ended with an error') : st.state === 'failed' ? 'Failed' : 'Stopped';
  return [
    ['Command', j.spec.tool ? TOOLS[j.spec.tool] : j.spec.argv.map(quote).join(' ') || WHAT[choiceOf(j.spec)].name],
    ['Ran on', `${name}${by ? `, ${by === 'you' || pcOf(v, j.sharer)?.mine ? 'yours' : by}` : ''}`],
    ['Result', code === null ? `${end}${'message' in st && st.message ? `. ${st.message}` : ''}` : `${end}, exit code ${code}`],
    ['Started', j.started === null ? 'It did not start' : `${date(j.started)}, ${when(j.started)}`],
    ['Time taken', j.started === null || j.ended === null ? 'Not known' : lasted(j.ended - j.started)],
    ['CPU time', `${lasted(j.cpu_secs)}, up to ${threads(need.threads)}`],
    ['RAM', `Up to ${ram(need.ram_mib)}`],
    ['Files', `${disk(j.sent_mb)} copied there, ${count(j.changed_files, 'file')} came back${j.review_files ? `, ${j.review_files} wait for you` : ''}`],
    ['Job number', j.spec.id.slice(0, 8)],
  ];
}
export function Receipt({ job: id }: { job: JobId }) {
  const v = useApp((s) => s), job = v.jobs.find((j) => j.spec.id === id);
  if (!job) return <><Title>This job is gone</Title><p className="soft">It is no longer in the list.</p><Close /></>;
  const list = facts(v, job), note = 'Corevoy knows how the command ended, not if the work is right.';
  const copy = async () => { await copyText([jobName(job), ...list.map(([k, x]) => `${k}: ${x}`), note].join('\n')); say('Receipt copied'); };
  return (
    <>
      <Title>{jobName(job)}</Title>
      <dl className="receipt">{list.map(([k, x]) => <div key={k}><dt>{k}</dt><dd>{x}</dd></div>)}</dl>
      <p className="soft small">{note}</p>
      <div className="row"><Button className="go" run={copy} tip="Copies these lines as text.">Copy receipt</Button><Close /></div>
    </>
  );
}

const DAYS = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];
const total = (l: number[]) => l.reduce((a, b) => a + b, 0);
/** "6.3 h", and minutes below one hour. */
export const cpu = (secs: number) => (secs >= 3600 ? `${Number((secs / 3600).toFixed(1))} h` : lasted(secs));
export function side(week: WeekUse[], gave: boolean) {
  const l = week.filter((w) => w.gave === gave).sort((a, b) => total(b.cpu_secs) - total(a.cpu_secs));
  return { l, days: DAYS.map((_, i) => total(l.map((w) => w.cpu_secs[i] ?? 0))), done: total(l.map((w) => w.done)), failed: total(l.map((w) => w.failed)) };
}
function Side({ gave, top, d }: { gave: boolean; top: number; d: ReturnType<typeof side> }) {
  const all = total(d.days), word = gave ? 'Power you gave' : 'Power you got', l = d.l.slice(0, 3), rest = d.l.slice(3);
  return (
    <section className={`wside ${gave ? 'g' : ''}`}>
      <h3 className={gave ? 'is-give' : 'is-get'}>{word}</h3>
      <p><b className="bigger">{cpu(all)}</b> <span className="soft">of CPU time</span></p>
      <p className="soft small">{count(d.done, 'job')} finished, {d.failed} failed</p>
      <span className="wk" role="img" aria-label={`${word}, CPU time per day: ${d.days.map((n, i) => `${DAYS[i]} ${cpu(n)}`).join(', ')}`}>
        {d.days.map((n, i) => <span key={DAYS[i]} data-tip={`${DAYS[i]}: ${cpu(n)}`}><u style={{ height: `${(n / top) * 100}%` }} /><small>{DAYS[i]?.[0]}</small></span>)}
      </span>
      <ul className="wpc">{l.map((w) => <li key={w.peer}><span className="cut">{gave ? 'To' : 'From'} {w.name}</span><span>{cpu(total(w.cpu_secs))}</span></li>)}{rest.length > 0 && <li><span>{count(rest.length, 'more PC')}</span><span>{cpu(total(rest.flatMap((w) => w.cpu_secs)))}</span></li>}</ul>
    </section>
  );
}
export function Week() {
  const v = useApp((s) => s), got = side(v.week, false), gave = side(v.week, true), both = [got, gave].filter((d) => d.l.length), top = Math.max(1, ...got.days, ...gave.days);
  if (!both.length) return <><Title>This week</Title><p>No job on another PC has ended since Monday.</p><p className="soft">Start one under Get power. Its CPU time shows here when it ends.</p><Close /></>;
  return (
    <>
      <Title>This week</Title>
      <div className={`wsides n${both.length}`}>{both.map((d) => <Side key={d === gave ? 'g' : 'b'} gave={d === gave} top={top} d={d} />)}</div>
      <p className="soft small">Since Monday. 2 threads busy for 1 hour are 2 h of CPU time.</p>
      <div className="row"><Close /></div>
    </>
  );
}
