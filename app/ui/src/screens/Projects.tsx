import { useEffect, useState } from 'react';
import { call } from '../api/api';
import type { ProjectView } from '../api/types';
import { active, pcOf, TOOLS } from '../lib/model';
import { TIPS } from '../lib/tips';
import { count, disk } from '../lib/units';
import { when } from '../lib/time';
import { Button, Pager, Row, Seg, Switch, usePages } from '../parts/controls';
import { Icon } from '../parts/Icon';
import { attempt, open, say, set, setBorrow, useApp, useUi } from '../state/app';

export const changeProject = (p: ProjectView, part: Partial<Pick<ProjectView, 'tool' | 'test_command' | 'copy_env'>>) =>
  call('set_project', { project: p.id, tool: part.tool ?? p.tool, test_command: part.test_command ?? p.test_command, copy_env: part.copy_env ?? p.copy_env });
export const ToolSeg = ({ project: p }: { project: ProjectView }) => (
  <Seg label="AI tool" value={p.tool} run={(tool) => changeProject(p, { tool })} list={[{ value: 'claude', label: TOOLS.claude, tip: TIPS.tool }, { value: 'codex', label: TOOLS.codex, tip: TIPS.tool }]} />
);
/** Saved when the field is left or Enter is pressed. */
export function TestCommand({ project: p }: { project: ProjectView }) {
  const [text, setText] = useState(p.test_command);
  useEffect(() => setText(p.test_command), [p.id, p.test_command]);
  const save = () => { if (text.trim() !== p.test_command) void attempt(async () => { await changeProject(p, { test_command: text.trim() }); say('Test command saved'); }); };
  return (
    <label className="f"><small>Test command</small>
      <input type="text" value={text} spellCheck={false} placeholder="npm test" data-tip="This command runs when you press Tests." onChange={(e) => setText(e.target.value)} onBlur={save} onKeyDown={(e) => { if (e.key === 'Enter') save(); }} /></label>
  );
}
export const EnvSwitch = ({ project: p }: { project: ProjectView }) => (
  <Switch icon="lock" title="Copy passwords (.env)" sub={!p.has_env ? 'This project has no .env file' : p.copy_env ? 'Goes only to your private space' : 'Stays on this PC'} on={p.copy_env} run={() => changeProject(p, { copy_env: !p.copy_env })} tip={TIPS.env} />
);
/** CPU time per day; the highest day fills the height. */
function Week({ secs }: { secs: number[] }) {
  const top = Math.max(1, ...secs);
  return (
    <span className="wk" role="img" aria-label={`CPU hours per day this week: ${secs.map((s) => (s / 3600).toFixed(1)).join(', ')}`}>
      {secs.map((s, i) => <span key={i}><u style={{ height: `${(s / top) * 100}%` }} /><small>{'MTWTFSS'[i]}</small></span>)}
    </span>
  );
}
function Card({ p, on }: { p: ProjectView; on: boolean }) {
  const run = useApp((v) => v.jobs.filter((j) => j.spec.project === p.id && active(j)).length), hours = p.week_cpu_secs.reduce((a, b) => a + b, 0) / 3600;
  return (
    <Button className="card pc" run={() => set({ project: p.id })} aria-pressed={on} tip="Shows this project: copies, files and test command. The bars are its CPU time per day.">
      <span className="hd"><Icon name="folder" /><b className="h2">{p.name}</b><span className={`badge ${p.conflicts ? 'w' : run ? '' : 'o'}`}>{p.conflicts ? `${count(p.conflicts, 'file')} to choose` : run ? `${run} running` : 'Up to date'}</span></span>
      <small className="cut">{p.path}</small><Week secs={p.week_cpu_secs} />
      <span className="ft"><small>{hours < 0.05 && hours > 0 ? 'Under 0.1' : Number(hours.toFixed(1))} CPU hours this week. {TOOLS[p.tool]}, {p.last_run ? `ran ${when(p.last_run)}` : 'not run yet'}</small></span>
    </Button>
  );
}
export function Projects() {
  const v = useApp((s) => s), id = useUi((u) => u.project), cells: (ProjectView | null)[] = [...v.projects, null], { page, ...pager } = usePages(cells, 6);
  const q = v.projects.find((p) => p.id === id) ?? v.projects[0];
  if (!v.borrow) {
    return <div className="body"><section className="card middle"><Icon name="folder" className="huge" /><p>Turn on Get power to run projects on other PCs.</p><Button className="go" run={() => setBorrow(true)} tip={TIPS.borrow}>Turn on Get power</Button></section></div>;
  }
  return (
    <div className="body two">
      <div className="paged">
        <div className="body pj">
          {page.map((p) => p ? <Card key={p.id} p={p} on={p === q} /> : (
            <Button key="add" className="card pc dash" run={() => open({ d: 'addProject' })} tip={TIPS.addProject}><Icon name="plus" /><span>Add a project</span><small>Choose any folder on this PC</small></Button>
          ))}
        </div>
        <Pager {...pager} />
      </div>
      <section className="card det" aria-label="Details of the chosen project">
        {q ? (
          <>
            <div><h2>{q.name}</h2><small>{count(q.files, 'file')}, {disk(q.size_mb)}</small></div>
            <div className="hd"><span className="soft">AI tool</span><ToolSeg project={q} /></div><TestCommand project={q} />
            <div className="rows"><EnvSwitch project={q} />
              {q.copies.slice(0, 2).map(([peer, mb]) => (
                <Row key={peer} icon="pc" title={pcOf(v, peer)?.name ?? 'A PC'} sub={`Copy, ${disk(mb)} on disk`}>
                  <Button run={async () => { await call('delete_copy', { project: q.id, sharer: peer }); say('Copy deleted. Your folder stays'); }} tip={TIPS.deleteCopy} aria-label={`Delete the copy on ${pcOf(v, peer)?.name ?? 'this PC'}`}>Delete</Button>
                </Row>
              ))}
              {q.copies.length > 2 && <small>Copies on {q.copies.length - 2} more PCs</small>}
              {!q.copies.length && <Row icon="pc" title="No copies yet" sub="Made when the first job starts" />}
            </div>
            <div className="row">
              <Button className="go" run={() => { set({ project: q.id }); open({ d: 'newJob' }); }} tip={TIPS.newJob}>New job</Button>
              {q.conflicts > 0 && <Button run={() => open({ d: 'conflict' })} tip={TIPS.conflict}>Choose</Button>}
              <Button run={() => open({ d: 'versions', project: q.id })} tip={TIPS.versions}>Versions</Button>
              <Button className="no" run={() => open({ d: 'removeProject', project: q.id })} tip={TIPS.removeProject}>Remove</Button>
            </div>
          </>
        ) : <p className="soft">Add a project to begin.</p>}
      </section>
    </div>
  );
}
