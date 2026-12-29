import type { JobView } from '../api/types';
import { active, badCode, choiceOf, ended, giver, held, jobName, WHAT, pcOf, progress, target, userName, waiting } from '../lib/model';
import { TIPS } from '../lib/tips';
import { power, ram, threads } from '../lib/units';
import { roughly } from '../lib/far';
import { lasted, when } from '../lib/time';
import { again, agree, goOn, openName, stop } from '../state/jobs';
import { open, say, useApp } from '../state/app';
import { Bar, Button, copyText, useClock } from './controls';
import { Icon } from './Icon';
import { Output } from './Output';

function Steps({ job }: { job: JobView }) {
  const at = { waiting: 0, copying: 0, running: 1, returning: 2, done: 3, failed: 3, stopped: 3 }[job.state.state];
  return (
    <ol className="steps" aria-label="Steps of this job">
      {['Copy files', 'Run', 'Files back'].map((t, i) => <li key={t} className={i <= at ? 'on' : ''} aria-current={i === at ? 'step' : undefined}>{t}</li>)}
    </ol>
  );
}
function Parts({ done, all }: { done: number; all: number }) {
  const cells = Math.max(1, Math.min(36, all)), full = all ? Math.floor((done / all) * cells) : 0;
  return (
    <div>
      <div className="frames" role="img" aria-label={`${done} of ${all} frames are finished`}>{Array.from({ length: cells }, (_, i) => <i key={i} className={i < full ? 'on' : i === full && done < all ? 'now' : ''} />)}</div>
      <p className="soft small">{done} of {all} frames are finished</p>
    </div>
  );
}
function Address({ job }: { job: JobView }) {
  const port = job.local_ports[0]?.[0], model = job.spec.kind === 'model';
  if (!port) return <p className="soft">The address appears when the {model ? 'model' : 'job'} runs.</p>;
  const url = `http://localhost:${port}`;
  return (
    <div className="stack">
      <p className="soft">{model ? 'Use this address in your tools.' : 'Open this address in your browser to see the app that runs there.'} It works only on this PC.</p>
      <div className="row"><code className="address">{url}</code><Button run={async () => { await copyText(url); say('Address copied'); }} tip="Copies the address, to paste it in the browser or in a tool.">Copy address</Button></div>
    </div>
  );
}
/** The middle part of a job: what it does now, in one picture or a few lines. */
export function JobBody({ job, lines = 4 }: { job: JobView; lines?: number }) {
  const v = useApp((s) => s), st = job.state;
  if (job.user !== v.me) {
    return <><p className="seal quiet"><Icon name="lock" />Private to {userName(v, job)}</p><p className="soft">You see how much power it uses, not what is inside.</p></>;
  }
  if (st.state === 'waiting' && held(job)) return <><p>{st.reason || 'Its files have not come in yet.'}</p><p className="soft">The app keeps trying by itself.</p></>;
  if (st.state === 'waiting' && st.reason.startsWith('Not sent yet')) {
    const pc = v.pcs.find((p) => !p.agreed && st.reason.includes(`"${p.name}"`));
    return <><p>Not sent yet. {pc ? `${pc.person} owns ${pc.name}` : 'The owner of the other PC'} and can read what you send there.</p>{pc && <div className="row"><Button className="go" run={() => agree(pc.peer, true)} tip={TIPS.agree}>Yes, send it</Button></div>}</>;
  }
  if (st.state === 'waiting') {
    const room = target(v, job.spec.need, null), most = Math.max(0, ...v.pcs.filter((p) => p.online && p.offer.sharing && p.peer !== v.me).map((p) => p.offer.free.ram_mib));
    return <><p>Needs {power(job.spec.need)}.</p><p className="soft">{room ? 'There is room now. It starts in a moment.' : `The most free on one PC now is ${ram(most)} RAM. It starts by itself when there is room.`}</p></>;
  }
  const mid = job.parts ? <Parts done={job.parts[0]} all={job.parts[1]} /> : null;
  if (ended(job)) {
    return (
      <>
        {mid}<Output job={job.spec.id} lines={lines} live={false} />
        <p className="soft">{st.state === 'done' ? (badCode(job) === null ? 'Everything came back to your PC.' : `The command ended with code ${st.exit_code}. Its last lines say why. The files came back.`) : st.state === 'failed' ? st.message || 'It ended with an error. Nothing was lost.' : st.state === 'stopped' ? st.message || 'You can run it again.' : ''}</p>
      </>
    );
  }
  return (
    <>
      <Steps job={job} />{st.state === 'copying' && <p className="soft small">{Math.round(st.sent_mb)} of {Math.round(st.total_mb)} MB copied{job.secs_left ? `, about ${roughly(job.secs_left)} left` : ''}</p>}
      {mid}{job.spec.ports.length > 0 && <Address job={job} />}{job.spec.kind === 'model' && job.spec.ports.length > 0 ? null : <Output job={job.spec.id} lines={mid ? 2 : lines} live />}
    </>
  );
}
export function JobButtons({ job }: { job: JobView }) {
  const mine = useApp((v) => job.user === v.me), id = job.spec.id, type = active(job) && job.spec.interactive;
  // An AI agent keeps its conversation in the space on that PC, also when that PC was restarted.
  const talk = ended(job) && mine && job.spec.interactive && !!job.spec.tool && !!job.started;
  return (
    <>
      {talk && <Button className="go" run={() => goOn(job)} tip={TIPS.goOn}>Go on</Button>}
      {ended(job) && mine && <Button className={talk ? '' : 'go'} run={() => again(job)} tip={TIPS.again}>{talk ? 'Start new' : 'Run again'}</Button>}
      {ended(job) && mine && <Button run={() => open({ d: 'receipt', job: id })} tip={TIPS.receipt}>Receipt</Button>}
      {mine && type && <Button className="go" run={() => open({ d: 'terminal', job: id })} tip={choiceOf(job.spec) === 'terminal' ? TIPS.openShell : TIPS.terminal}>Open {openName(job)}</Button>}
      {mine && (!waiting(job) || held(job)) && !type && <Button run={() => open({ d: 'terminal', job: id })} tip={TIPS.output}>Output</Button>}
      {mine && !waiting(job) && <Button run={() => open({ d: 'files', job: id })} tip={TIPS.files}>Files</Button>}
      {!ended(job) && <Button className="no" run={() => stop(job)} tip={held(job) ? TIPS.stopHeld : mine ? TIPS.stop : TIPS.stopOther} aria-label={`Stop ${jobName(job)}`}>Stop</Button>}
    </>
  );
}
export function JobFacts({ job }: { job: JobView }) {
  const v = useApp((s) => s), t = useClock(5), pc = pcOf(v, job.sharer), mine = job.user === v.me, by = giver(v, job), need = job.spec.need;
  return (
    <dl>
      <dt>Gives power</dt><dd>{job.sharer ? `${job.sharer_name ?? pc?.name ?? 'A PC'}${by ? `, ${by === 'you' || pc?.mine ? 'yours' : by}` : ''}` : 'Not chosen yet'}</dd>
      <dt>Uses it</dt><dd>{userName(v, job)}</dd>
      <dt>CPU</dt><dd>{threads(need.threads)}</dd>
      <dt>RAM</dt><dd>{job.ram_used_mib !== null && active(job) ? `${ram(job.ram_used_mib)} of ${ram(need.ram_mib)} used` : ram(need.ram_mib)}</dd>
      {need.vram_mib > 0 && <><dt>GPU memory</dt><dd>{ram(need.vram_mib)} VRAM</dd></>}
      {job.started !== null && <><dt>{ended(job) ? 'Time taken' : 'Runs for'}</dt><dd>{lasted((job.ended ?? t) - job.started)}</dd></>}
      {job.ended !== null && <><dt>Ended</dt><dd>{when(job.ended)}</dd></>}
      {mine && !waiting(job) && <><dt>Files copied</dt><dd>{Math.round(job.sent_mb)} MB</dd></>}
      <dt>Job number</dt><dd data-tip="The same number on both PCs. Useful when you report a problem.">{job.spec.id.slice(0, 8)}</dd>
    </dl>
  );
}
export function JobProgress({ job, mine }: { job: JobView; mine: boolean }) {
  const st = job.state, q = progress(job), t = useClock(5);
  if (st.state === 'waiting') return <span className="badge w">Waiting</span>;
  if (st.state === 'done') return badCode(job) === null ? <span className="badge o">Done</span> : <span className="badge x">Code {st.exit_code}</span>;
  if (st.state === 'failed') return <span className="badge x">Failed</span>;
  if (st.state === 'stopped') return <span className="badge x">Stopped</span>;
  const label = st.state === 'copying' ? 'Copying' : st.state === 'returning' ? 'Files back' : job.parts ? `${job.parts[0]} of ${job.parts[1]}` : lasted(t - (job.started ?? t));
  return <><small>{label}</small>{q === null ? <span className={`bar run ${mine ? '' : 'g'}`}><u /></span> : <Bar q={q} give={!mine} />}</>;
}
export const kindIcon = (job: JobView) => WHAT[choiceOf(job.spec)].icon;
