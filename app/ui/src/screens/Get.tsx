import { useEffect, useRef, useState } from 'react';
import type { JobView, PcView } from '../api/types';
import type { Links } from '../lib/calm';
import { active, artOf, borrowed, jobName, myPc, needs, pcOf, QUICK, sized, stoppedOn, target, title, usable, waiting, WHAT } from '../lib/model';
import { bigSend, how, howLong, toSend, whyOff } from '../lib/far';
import { useStore } from '../lib/store';
import { TIPS } from '../lib/tips';
import { ram } from '../lib/units';
import { PcPicture } from '../parts/art';
import { Button, Pager, usePages } from '../parts/controls';
import { Icon } from '../parts/Icon';
import { JobCard } from '../parts/JobCard';
import { Meters, Plot } from '../parts/meters';
import { held, phaseOf, RingPc, Stream, useDone, type Ghost, type Line } from '../parts/Stream';
import { startQuick } from '../state/jobs';
import { app, go, open, set, setBorrow, useApp, useUi } from '../state/app';

/** Jobs that run, wait, or stopped because that PC went off. */
export const openJobs = (jobs: JobView[], lost: (j: JobView) => boolean) => jobs.filter((j) => active(j) || waiting(j) || (j.state.state === 'stopped' && lost(j)));

function word(p: PcView, links: Links): string {
  const link = links[p.peer];
  if (link === 'cut' || (p.online && link === 'gone')) return 'Reconnecting';
  if (link === 'look') return 'Looking for it';
  if (!p.online) return whyOff(p)?.short ?? 'Off';
  if (!p.offer.sharing) return p.offer.why_not ?? 'Gives no power now';
  return p.offer.free.ram_mib && p.offer.free.threads ? '' : 'Nothing free now';
}
function PcCard({ p, on, no, ghost, done }: { p: PcView; on: boolean; no: string; ghost: number; done: boolean }) {
  const v = useApp((s) => s), mine = p.jobs.filter((j) => j.user === v.me && ['running', 'copying', 'returning'].includes(j.state.state));
  const why = no === 'Reconnecting' ? TIPS.linkCut : no === 'Looking for it' ? TIPS.linkLook : !p.online ? (whyOff(p)?.long ?? TIPS.linkGone) : undefined;
  const sub = no || `${ram(p.offer.free.ram_mib)} of ${ram(p.facts.ram_mib)} RAM free`, first = v.jobs.find((j) => j.spec.id === mine[0]?.id);
  return (
    <Button className={`pick ${on ? 'on' : ''} ${no ? 'dim' : ''}`} data-line={p.peer} run={() => set({ wish: on ? null : p.peer, pc: p.peer })} aria-pressed={on} tip={no ? `${no}. ${why ?? TIPS.pickPc}` : `${p.name}. ${howLong(p)} ${TIPS.pickPc}`} aria-label={`${title(v, p)}. ${sub}`}>
      <svg viewBox="-50 -50 100 100" aria-hidden="true"><RingPc peer={p.peer} all={p.facts.ram_mib} {...held(p.jobs, v.me)} ghost={ghost} art={artOf(p.facts)} lit={no ? 'var(--soft)' : 'var(--give)'} off={!p.online} done={done} /></svg>
      <span className="who"><span className="way"><b>{p.name}</b>{how(p) && <small>{how(p)}</small>}</span><small className={no ? '' : 'inkish'}>{sub}</small><small>{mine.length ? `Runs your ${first ? jobName(first) : 'job'}${mine.length > 1 ? ` +${mine.length - 1}` : ''}` : p.mine ? 'Your own PC' : `${p.person} gives it`}</small></span>
    </Button>
  );
}

function Choose({ others, ghost }: { others: PcView[]; ghost: Ghost | null }) {
  const wish = useUi((u) => u.wish), v = useApp((s) => s), links = useStore(app, (a) => a.links), done = useDone(), from = borrowed(v), got = needs(from);
  const rank = (p: PcView) => (from.some((j) => j.sharer === p.peer) ? 0 : usable(v, p) ? 1 : p.online ? 2 : 3);
  const list = [...others].sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name) || (a.peer < b.peer ? -1 : 1));
  const { page, ...pager } = usePages(list, 3);
  const lines = page.map((p): Line => {
    const jobs = from.filter((j) => j.sharer === p.peer), no = word(p, links);
    return { id: p.peer, state: !p.online ? 'off' : jobs.length ? 'job' : no ? 'off' : 'ready', ram: needs(jobs).ram_mib, phase: phaseOf(jobs), ghost: ghost?.peer === p.peer };
  });
  return (
    <section className="card step" aria-labelledby="s1">
      <div className="hd"><h2 id="s1"><i className="num">1</i>Choose a PC</h2><div className="row"><Pager small {...pager} /><Button className="chip" run={() => open({ d: 'invite' })} tip={TIPS.invite}>Add a PC</Button><Button className="chip best" run={() => set({ wish: null })} aria-pressed={!pcOf(v, wish)} tip={TIPS.best}>Best PC</Button></div></div>
      <Stream side="get" lines={lines} note={from.length ? `uses ${got.threads} threads` : 'uses no other PC'}>
        {page.map((p) => <PcCard key={p.peer} p={p} on={wish === p.peer} no={word(p, links)} ghost={ghost?.peer === p.peer ? ghost.need.ram_mib : 0} done={done.includes(p.peer)} />)}
      </Stream>
    </section>
  );
}

/** Live numbers of the PC that is chosen in the picture. */
function Side() {
  const v = useApp((s) => s), wish = useUi((u) => u.wish), seen = useUi((u) => u.pc), last = useRef<string | null>(null);
  // Nothing chosen: stay with one PC while it can be used, so the numbers do not jump from PC to PC.
  const old = pcOf(v, last.current), p = pcOf(v, seen ?? wish) ?? (old && old.peer !== v.me && usable(v, old) ? old : null) ?? target(v, WHAT.terminal.need, null) ?? myPc(v);
  useEffect(() => { last.current = p?.peer ?? null; });
  if (!p) return null;
  return (
    <section className="card live" aria-label={`Live numbers of ${title(v, p)}`}>
      <div className="hd"><h2><i className={`beat ${p.online ? '' : 'no'}`} aria-hidden="true" />{p.peer === v.me ? 'This PC' : p.name}</h2><Button className="chip" run={() => open({ d: 'pc', peer: p.peer })} tip={TIPS.details} aria-label={`Details of ${title(v, p)}`}>Details</Button></div>
      <Meters peer={p.peer} facts={p.facts} />
      <Plot peer={p.peer} owner={p.peer === v.me ? 'You' : p.person || 'Owner'} color={p.peer === v.me ? 'give' : 'get'} />
    </section>
  );
}

function StartWork({ show }: { show: (g: Ghost | null) => void }) {
  const v = useApp((s) => s), wish = useUi((u) => u.wish), chosen = useUi((u) => u.project), project = v.projects.find((p) => p.id === chosen) ?? v.projects[0], pc = pcOf(v, wish);
  return (
    <section className="card step" aria-labelledby="s2">
      <div className="hd"><h2 id="s2"><i className="num">2</i>Start your work on {pc ? pc.name : 'the best PC'}</h2>
        <Button className="prj" run={() => open(project ? { d: 'pickProject' } : { d: 'addProject' })} tip={TIPS.project} aria-label="Change project"><Icon name="folder" /><span className="cut">{project?.name ?? 'Add a project'}</span><small>{project ? 'Change' : ''}</small></Button></div>
      <div className="starts" role="group" aria-label="Start a job with one click">
        {QUICK.map((k, i) => {
          const room = target(v, WHAT[k].need, wish, !!project || k === 'agent'), other = pc && room && room.peer !== pc.peer;
          const on = () => show(room ? { peer: room.peer, need: sized(WHAT[k].need, room) } : null), off = () => show(null);
          return (
            <Button key={k} run={() => { off(); return startQuick(k); }} tip={`${TIPS[k === 'terminal' ? 'shell' : k]} ${toSend(project, room ?? undefined).replace(/.$/, "$&.")}`.trim()} onPointerEnter={on} onPointerLeave={off} onFocus={on} onBlur={off}>
              <Icon name={WHAT[k].icon} /><span>{WHAT[k].name}<small>{!room ? 'will wait' : bigSend(project, room) || (other ? `on ${room.name}` : `${ram(sized(WHAT[k].need, room).ram_mib)} RAM`)}</small></span><kbd aria-hidden="true">{i + 1}</kbd>
            </Button>
          );
        })}
        <Button run={() => open({ d: 'newJob', kind: 'command' })} tip={TIPS.anyCommand}><Icon name="run" /><span>Any command<small>you type it</small></span></Button>
      </div>
    </section>
  );
}

function MyJobs() {
  const v = useApp((s) => s), jobs = openJobs(v.jobs.filter((j) => j.user === v.me), (j) => j.sharer !== null && stoppedOn(v, j.sharer)), { page, ...pager } = usePages(jobs, 2);
  return (
    <section className="card list" aria-label="Your jobs">
      <div className="hd"><h2>Your jobs</h2><div className="row"><Pager small {...pager} /><Button className="chip" run={() => open({ d: 'newJob' })} tip={TIPS.newJob}>New job</Button><Button className="chip" run={() => go('jobs')} tip={TIPS.allJobs}>All jobs</Button></div></div>
      <div className="rows">{page.map((j) => <JobCard key={j.spec.id} job={j} />)}</div>
      {!jobs.length && <p className="soft none">No jobs running. Press a button above to start one.</p>}
    </section>
  );
}
function MyProjects() {
  const v = useApp((s) => s), { page, ...pager } = usePages(v.projects, 2);
  return (
    <section className="card list" aria-label="Your projects">
      <div className="hd"><h2>Your projects</h2><div className="row"><Pager small {...pager} />{v.conflicts > 0 && <Button className="chip warn" run={() => open({ d: 'conflict' })} tip="Files changed on both sides. You choose which one stays.">{v.conflicts} to decide</Button>}<Button className="chip" run={() => open({ d: 'addProject' })} tip="Adds a folder of this PC.">Add</Button><Button className="chip" run={() => go('projects')} tip={TIPS.allProjects} aria-label="All projects">{v.conflicts > 0 ? 'All' : 'All projects'}</Button></div></div>
      <div className="rows">
        {page.map((p) => <Button key={p.id} className="prow" run={() => { set({ project: p.id }); go('projects'); }} tip="Opens this project with all its options." aria-label={`Open project ${p.name}`}><Icon name="folder" /><span>{p.name}<small>{p.path}</small></span></Button>)}
      </div>
      {!v.projects.length && <p className="soft none">Add a folder, then your work runs on another PC and the changes come back.</p>}
    </section>
  );
}

export function Get() {
  const v = useApp((s) => s), others = v.pcs.filter((p) => p.peer !== v.me), alone = others.length === 0, on = v.borrow && !alone, [ghost, setGhost] = useState<Ghost | null>(null);
  useEffect(() => {
    if (!on) return;
    const key = (e: KeyboardEvent) => {
      const kind = QUICK[Number(e.key) - 1];
      if (!kind || e.ctrlKey || e.metaKey || e.altKey || e.repeat || document.querySelector('dialog[open]') || (e.target instanceof Element && e.target.closest('input,textarea,select'))) return;
      void startQuick(kind);
    };
    document.addEventListener('keydown', key);
    return () => document.removeEventListener('keydown', key);
  }, [on]);
  if (!v.borrow) {
    return <div className="body"><section className="card middle"><PcPicture className="bigpc" art="desk" off /><p>You use no other PC. Your own jobs stay on this PC.</p><Button className="go" run={() => setBorrow(true)} tip={TIPS.borrow}>Turn on Get power</Button></section></div>;
  }
  if (alone) {
    return (
      <div className="body"><section className="card middle empty1">
        <PcPicture className="bigpc" art="desk" lit="var(--give)" /><h2>No PC gives you power yet</h2>
        <div className="row"><Button className="go" run={() => open({ d: 'invite' })} tip={TIPS.invite}>Add a PC</Button><Button run={() => open({ d: 'join' })} tip={TIPS.join}>I have a code</Button></div>
        <ol className="how3"><li><i className="num">1</i><span>Install the app on the other PC<small>The same setup file</small></span></li><li><i className="num">2</i><span>Type the code there<small>Then compare three words</small></span></li><li><i className="num">3</i><span>Turn on Give power there<small>Its power shows up here</small></span></li></ol>
      </section></div>
    );
  }
  return <div className="body get"><div className="duo wide"><Choose others={others} ghost={ghost} /><Side /></div><StartWork show={setGhost} /><div className="duo"><MyJobs /><MyProjects /></div></div>;
}
