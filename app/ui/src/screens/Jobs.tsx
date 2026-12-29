import { useRef } from 'react';
import type { JobView } from '../api/types';
import { active, choiceOf, ended, jobName, WHAT, pcOf, userName, waiting } from '../lib/model';
import { TIPS } from '../lib/tips';
import { ram, threads } from '../lib/units';
import { lasted, when } from '../lib/time';
import { Button, Pager, useFit, usePages } from '../parts/controls';
import { Icon } from '../parts/Icon';
import { JobBody, JobButtons, JobFacts, JobProgress, kindIcon } from '../parts/JobParts';
import { again, stop } from '../state/jobs';
import { open, set, useApp, useUi } from '../state/app';

const TABS = [['run', 'Running'], ['wait', 'Waiting'], ['done', 'Finished']] as const;

function Line({ job, on }: { job: JobView; on: boolean }) {
  const v = useApp((s) => s), pc = pcOf(v, job.sharer), mine = job.user === v.me, name = jobName(job), pick = () => set({ job: job.spec.id });
  return (
    <div className={`tr ${on ? 'on' : ''}`} role="row" onClick={pick}>
      <span role="cell"><Icon name={kindIcon(job)} /></span>
      <span role="cell"><Button className="nm" run={pick} tip={TIPS.pick} aria-pressed={on}>{name}<small>{WHAT[choiceOf(job.spec)].name}{job.ended ? `, ${when(job.ended)}` : ''}</small></Button></span>
      <span role="cell">{job.sharer ? <>{job.sharer_name ?? pc?.name}<small>{job.sharer === v.me || pc?.mine ? 'yours' : pc?.person}</small></> : 'Not chosen yet'}</span>
      <span role="cell">{userName(v, job)}</span>
      <span role="cell">{threads(job.spec.need.threads)}</span>
      <span role="cell">{ram(job.spec.need.ram_mib)}</span>
      <span role="cell"><JobProgress job={job} mine={mine} />{job.ended !== null && job.started !== null ? <small>{lasted(job.ended - job.started)}</small> : null}</span>
      <span role="cell" onClick={(e) => e.stopPropagation()}>
        {ended(job) ? mine && <Button run={() => again(job)} tip={TIPS.again} aria-label={`Run ${name} again`}>Again</Button> : <Button className="no" run={() => stop(job)} tip={mine ? TIPS.stop : TIPS.stopOther} aria-label={`Stop ${name}`}>Stop</Button>}
      </span>
    </div>
  );
}
export function Jobs() {
  const v = useApp((s) => s), tab = useUi((u) => u.jobTab), chosen = useUi((u) => u.job), box = useRef<HTMLDivElement>(null);
  const mine = v.jobs.filter((j) => j.user === v.me || j.sharer === v.me);
  const lists = { run: mine.filter(active), wait: mine.filter(waiting), done: mine.filter(ended).sort((a, b) => (b.ended ?? 0) - (a.ended ?? 0)) };
  const list = lists[tab], size = useFit(box, 55), { page, ...pager } = usePages(list, size), job = list.find((j) => j.spec.id === chosen) ?? page[0];
  return (
    <div className="body two">
      <section className="card">
        <div className="tabs" role="group" aria-label="Which jobs">
          {TABS.map(([k, t]) => <Button key={k} run={() => set({ jobTab: k, job: null })} aria-pressed={tab === k} tip={TIPS.tab}>{t} <small>{lists[k].length}</small></Button>)}
          {v.borrow && <Button className="go end" run={() => open({ d: 'newJob' })} tip={TIPS.newJob}>New job</Button>}
        </div>
        <div className="tb" role="table" aria-label="Jobs">
          <div className="tr th" role="row"><span role="columnheader" aria-label="Kind" /><span role="columnheader">Job</span><span role="columnheader">Gives power</span><span role="columnheader">Uses it</span><span role="columnheader">CPU</span><span role="columnheader">RAM</span><span role="columnheader">{tab === 'done' ? 'Result' : 'Progress'}</span><span role="columnheader" aria-label="Action" /></div>
          <div className="fit" ref={box} role="rowgroup">
            {page.map((j) => <Line key={j.spec.id} job={j} on={j === job} />)}
            {!list.length && (
              <div className="empty"><p className="soft">{tab === 'wait' ? 'Nothing waits. There is room for new jobs.' : tab === 'run' ? 'No job is running.' : 'No finished jobs yet.'}</p>
                {tab === 'run' && v.borrow && <Button className="go" run={() => open({ d: 'newJob' })} tip={TIPS.newJob}>Start a job</Button>}</div>
            )}
          </div>
        </div>
        <Pager {...pager} back="Newer" next="Older" />
      </section>
      <section className="card det" aria-label="Details of the chosen job">
        {job ? <><h2>{jobName(job)}</h2><JobBody key={job.spec.id} job={job} /><JobFacts job={job} /><div className="row"><JobButtons job={job} /></div></> : <p className="soft">Choose a job to see what it does.</p>}
      </section>
    </div>
  );
}
