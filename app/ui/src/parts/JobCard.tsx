import { memo } from 'react';
import type { JobView } from '../api/types';
import { active, ended, jobName, progress, waiting, where } from '../lib/model';
import { TIPS } from '../lib/tips';
import { again, stop } from '../state/jobs';
import { open, useApp } from '../state/app';
import { Button } from './controls';

/** A ring: full part = done; it turns while nobody can know how far the job is. */
export function JobRing({ job, mine }: { job: JobView; mine: boolean }) {
  const q = progress(job), turn = q === null && active(job);
  const color = job.state.state === 'failed' || job.state.state === 'stopped' ? 'var(--bad)' : mine ? 'var(--get)' : 'var(--give)';
  return (
    <svg className={`r ${turn ? 'turn' : ''}`} viewBox="-24 -24 48 48" aria-hidden="true">
      <circle r="19" fill="none" stroke="var(--track)" strokeWidth="3.5" />
      <circle r="19" pathLength={100} fill="none" stroke={color} strokeWidth="3.5" strokeLinecap="round" transform="rotate(-90)" className="rp" style={{ strokeDasharray: `${turn ? 28 : Math.max(2, (q ?? 0) * 100)} 100`, opacity: waiting(job) ? 0 : 1 }} />
    </svg>
  );
}
export const JobCard = memo(function JobCard({ job }: { job: JobView }) {
  const { text, mine } = useApp((v) => ({ text: where(v, job).replace(/^(You use .*), from .*$/, '$1'), mine: job.user === v.me })), name = jobName(job);
  return (
    <div className="job">
      <Button className="jb" run={() => open({ d: 'job', job: job.spec.id })} tip={TIPS.job} aria-label={`Open ${name}. ${text}`}>
        <JobRing job={job} mine={mine} /><span>{name}<small>{text}</small></span>
      </Button>
      {ended(job) && mine ? <Button className="go" run={() => again(job)} tip={TIPS.again}>Restart</Button> : <Button className="no" run={() => stop(job)} tip={mine ? TIPS.stop : TIPS.stopOther} aria-label={`Stop ${name}`}>Stop</Button>}
    </div>
  );
});
