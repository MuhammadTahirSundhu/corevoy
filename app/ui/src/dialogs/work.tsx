import { lazy, Suspense, useEffect, useState } from 'react';
import { call, connect, errorText } from '../api/api';
import type { AiTool, Conflict as ConflictType, FileChange, FileVersion, JobId, PeerId, ProjectId, ReviewDone } from '../api/types';
import { active, choiceOf, held, jobName, needsProject, pcOf, sized, target, TOOLS, usable, waiting, WHAT, where, type Choice } from '../lib/model';
import { toSend } from '../lib/far';
import { TIPS } from '../lib/tips';
import { bytes, count, disk, fits, power, ram, threads } from '../lib/units';
import { when } from '../lib/time';
import { Face, Pc } from '../parts/art';
import { Button, Pager, Seg, usePages } from '../parts/controls';
import { Title } from '../parts/DialogFrame';
import { Icon } from '../parts/Icon';
import { JobBody, JobButtons } from '../parts/JobParts';
import { Moving } from '../parts/Moving';
import { changeProject, EnvSwitch, TestCommand, ToolSeg } from '../screens/Projects';
import { DEFAULTS, saveExtra, savedExtra, start, type Extra } from '../state/jobs';
import { attempt, go, open, say, set, shut, useApp, useUi, view } from '../state/app';

const Terminal = lazy(() => import('../parts/Terminal'));
const Close = ({ text = 'Close' }: { text?: string }) => <Button run={shut} tip={TIPS.close}>{text}</Button>;
const ALL: Choice[] = ['terminal', 'agent', 'command', 'tests', 'render', 'model'];

export function NewJob({ kind: first = 'terminal', note }: { kind?: Choice; note?: string }) {
  const v = useApp((s) => s), wish = useUi((u) => u.wish), chosen = useUi((u) => u.project), [kind, setKind] = useState<Choice>(first), [bare, setBare] = useState(false), free = !needsProject(kind);
  const project = bare && free ? undefined : (v.projects.find((p) => p.id === chosen) ?? v.projects[0]), missing = !project && !free;
  const extraKind = kind === 'render' || kind === 'model' || kind === 'command' ? kind : null, [command, setCommand] = useState(project?.test_command ?? '');
  const [extra, setExtra] = useState<Extra>(() => (extraKind ? (savedExtra(extraKind, project) ?? DEFAULTS[extraKind]) : DEFAULTS.command));
  useEffect(() => { if (extraKind) setExtra(savedExtra(extraKind, project) ?? DEFAULTS[extraKind]); }, [extraKind, project?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => setCommand(project?.test_command ?? ''), [project?.id, project?.test_command]);
  const need = WHAT[kind].need, to = target(v, need, wish, !!project || kind === 'agent'), choose = v.pcs.filter((p) => usable(v, p)).sort((a, b) => b.offer.free.ram_mib - a.offer.free.ram_mib).slice(0, 2);
  const begin = async () => {
    let p = project;
    if (kind === 'tests' && p && command.trim() !== p.test_command) { await changeProject(p, { test_command: command.trim() }); p = { ...p, test_command: command.trim() }; }
    if (extraKind) saveExtra(kind, p, extra);
    await start(kind, p, wish, extraKind ? extra : null, true);
  };
  return (
    <>
      <Title>New job</Title>{note && <p className="soft">{note}</p>}
      <div className="pair six" role="group" aria-label="What to run">{ALL.map((k) => <Button key={k} run={() => setKind(k)} aria-pressed={kind === k} tip={`${TIPS[k === 'terminal' ? 'shell' : k]} Takes up to ${power(WHAT[k].need)}.`}><Icon name={WHAT[k].icon} />{WHAT[k].name}<small>{threads(WHAT[k].need.threads)}<br />{ram(WHAT[k].need.ram_mib)} RAM{WHAT[k].need.vram_mib ? <><br />{ram(WHAT[k].need.vram_mib)} VRAM</> : null}</small></Button>)}</div>
      {missing ? <div className="lr"><span>{WHAT[kind].name} work on the files of a folder</span><Button run={() => open({ d: 'addProject' })} tip={TIPS.addProject}>Add a project</Button></div> : <label>Project<select className="s" value={project?.id ?? ''} data-tip={free ? 'The files go with the job. Without a project it starts in an empty folder.' : TIPS.project} onChange={(e) => { setBare(!e.target.value); if (e.target.value) set({ project: e.target.value }); }}>{v.projects.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}{free && <option value="">No project, empty folder</option>}</select></label>}
      {kind === 'tests' && <label>Command<input type="text" value={command} spellCheck={false} placeholder="npm test" onChange={(e) => setCommand(e.target.value)} /></label>}
      {extraKind && <label>Command<input type="text" value={extra.command} spellCheck={false} onChange={(e) => setExtra({ ...extra, command: e.target.value })} /></label>}
      {kind === 'render' && (
        <div className="names"><label>First frame<input type="number" min={0} value={extra.frames.first} data-tip="{first} in the command becomes this number." onChange={(e) => setExtra({ ...extra, frames: { ...extra.frames, first: Number(e.target.value) } })} /></label>
          <label>Last frame<input type="number" min={extra.frames.first} value={extra.frames.last} data-tip="{last} in the command becomes this number." onChange={(e) => setExtra({ ...extra, frames: { ...extra.frames, last: Number(e.target.value) } })} /></label></div>
      )}
      {kind === 'command' && <label>Web port, if a web app starts<input type="number" min={1} max={65535} value={extra.port || ''} placeholder="for example 3000" data-tip={TIPS.webPort} onChange={(e) => setExtra({ ...extra, port: Number(e.target.value) })} /></label>}
      {kind === 'model' && <label>Port of the model<input type="number" min={1} max={65535} value={extra.port} data-tip="The app opens this port as localhost on this PC." onChange={(e) => setExtra({ ...extra, port: Number(e.target.value) })} /></label>}
      {kind !== 'render' ? (
        <div className="pair tri" role="group" aria-label="Which PC">
          <Button run={() => set({ wish: null })} aria-pressed={!wish || !choose.some((p) => p.peer === wish)} tip="The PC with the most free RAM.">Best PC<small>{to ? `Now ${to.name}` : 'Waits for room'}</small></Button>
          {choose.map((p) => { const ok = fits(sized(need, p), p.offer.free); return <Button key={p.peer} run={() => set({ wish: p.peer })} disabled={!ok} aria-pressed={wish === p.peer} tip={`From ${p.person}. The job waits if this PC has no room.`}>{p.name}<small>{ok ? `${threads(p.offer.free.threads)}, ${ram(p.offer.free.ram_mib)} free` : 'No room now'}</small></Button>; })}
        </div>
      ) : <p className="soft small">The frames go to every PC with room. The pictures come back into one folder.</p>}
      {project && (kind === 'render' ? choose.some((p) => toSend(project, p).startsWith('Sends')) : to && !to.mine) && <p className="soft small" data-tip="Unchanged files are never sent twice. The time is counted from the speed of the last copy.">{kind === 'render' ? `A PC without a copy of the project gets up to ${disk(project.size_mb)} first` : toSend(project, to ?? undefined)}</p>}
      <div className="row"><Button className="go" run={begin} disabled={missing || (kind === 'command' && !extra.command.trim()) || (!!extraKind && !(Number.isInteger(extra.port) && extra.port >= 0 && extra.port <= 65535)) || (kind === 'render' && extra.frames.last < extra.frames.first)} tip={to ? 'Starts the job now.' : 'The job starts by itself when there is room.'}>{to ? (kind === 'terminal' ? 'Open the terminal' : 'Start') : 'Put in the queue'}</Button><Button run={shut} tip={TIPS.cancel}>Cancel</Button></div>
    </>
  );
}

export function PickProject() {
  const v = useApp((s) => s), wish = useUi((u) => u.wish), chosen = useUi((u) => u.project), p = v.projects.find((x) => x.id === chosen) ?? v.projects[0], { page, ...pager } = usePages(v.projects, 5);
  if (!p) return <AddProject />;
  const pcs = v.pcs.filter((x) => usable(v, x)).slice(0, 3);
  return (
    <>
      <Title>Which project?</Title>
      <div className="pair tri">{page.map((x) => <Button key={x.id} run={() => set({ project: x.id })} aria-pressed={x === p} tip="New jobs work on this folder."><Icon name="folder" /><span className="cut">{x.name}</span><small>{TOOLS[x.tool]}</small></Button>)}
        <Button run={() => open({ d: 'addProject' })} tip={TIPS.addProject}><Icon name="plus" />Add project<small>Any folder</small></Button></div>
      <Pager {...pager} />
      <div className="lr"><span>AI tool</span><ToolSeg project={p} /></div>
      <div className="lr"><span>Run on</span><Seg label="Which PC" value={pcs.some((x) => x.peer === wish) ? (wish ?? '') : ''} run={(w: string) => set({ wish: w || null })} list={[{ value: '', label: 'Best PC', tip: 'The PC with the most free RAM.' }, ...pcs.map((x) => ({ value: x.peer, label: x.name, tip: `From ${x.person}.` }))]} /></div>
      <TestCommand project={p} /><EnvSwitch project={p} /><Button className="go" run={shut} tip={TIPS.close}>Done</Button>
    </>
  );
}
export function AddProject() {
  const [path, setPath] = useState('');
  const add = async () => {
    const before = new Set(view().projects.map((p) => p.path));
    await call('add_project', { path: path.trim() });
    const made = view().projects.find((p) => !before.has(p.path));
    if (made) set({ project: made.id });
    shut(); go('projects'); say('Project added. Nothing was copied yet');
  };
  return (
    <>
      <Title>Add a project</Title>
      <label>Folder on this PC<span className="join"><input type="text" value={path} spellCheck={false} placeholder="C:\Work\my-project" onChange={(e) => setPath(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter' && path.trim()) void attempt(add); }} />
        <Button run={async () => { const p = await (await connect()).pickFolder(); if (p) setPath(p); }} tip="Opens the window to choose a folder.">Choose</Button></span></label>
      <p className="seal"><Icon name="lock" />Passwords (.env) stay here unless you allow it</p>
      <div className="row"><Button className="go" disabled={!path.trim()} run={add} tip={TIPS.addProject}>Add project</Button><Button run={shut} tip={TIPS.cancel}>Cancel</Button></div>
    </>
  );
}
export function RemoveProject({ project }: { project: ProjectId }) {
  const p = useApp((v) => v.projects.find((x) => x.id === project)), run = useApp((v) => v.jobs.filter((j) => j.spec.project === project && active(j)).length);
  return (
    <>
      <Title>Remove {p?.name ?? 'the project'}?</Title>{run > 0 && <p><b>{count(run, 'job')} of this project will stop.</b></p>}<p>The app forgets this project and deletes its copies on other PCs.</p><p className="soft">Your own folder stays as it is.</p>
      <div className="row"><Button className="no" run={async () => { await call('remove_project', { project }); set({ project: null }); shut(); say('Removed. Your folder stays'); }} tip={TIPS.removeProject}>Remove</Button><Button className="go" run={shut} tip={TIPS.cancel}>Keep</Button></div>
    </>
  );
}
export function Trust({ peer, tool, project, go: run }: { peer: PeerId; tool: AiTool | null; project: string | null; go: () => Promise<void> }) {
  const v = useApp((s) => s), pc = pcOf(v, peer), who = pc?.person ?? 'the owner', where = pc?.name ?? 'the other PC';
  return (
    <>
      <svg className="art" viewBox="0 0 460 190" aria-hidden="true"><rect x="150" y="14" width="296" height="162" rx="20" fill="var(--field)" /><g transform="translate(66 92) scale(1.2)"><Face name={v.person} me /></g><path d="M122 92h66" stroke="var(--get)" strokeWidth="2.6" strokeLinecap="round" />
        <g transform="translate(245 95)"><rect x="-44" y="-30" width="88" height="70" rx="12" fill="var(--get)" /><path d="M-22 -30v-14a22 22 0 0144 0v14" fill="none" stroke="var(--get)" strokeWidth="2.6" /><circle cy="2" r="9" fill="#fff" /><path d="M0 4v18" stroke="#fff" strokeWidth="2.6" strokeLinecap="round" /></g>
        <g transform="translate(384 95)"><Face name={who} /></g><path d="M300 95h34" stroke="var(--give)" strokeWidth="2.6" strokeDasharray="3 6" strokeLinecap="round" /></svg>
      <Title>Do you trust {who}?</Title><p>{who} owns {where} and can read {project ? `the files of ${project}` : ''}{project && tool ? ' and ' : ''}{tool ? `your ${TOOLS[tool]} sign-in` : ''} there. Other users can't.</p><p className="soft small">{project ? 'Files that Git ignores stay on this PC. ' : ''}This question comes once for each PC. You can take it back in its details.</p>
      <div className="row"><Button className="go" run={run} tip={tool ? 'Starts the job. You sign in once in the window that opens.' : `Copies the project to ${where} and starts the job.`}>Yes, go on</Button><Button run={shut} tip="Nothing starts.">No</Button></div>
    </>
  );
}
export function Job({ job: id }: { job: JobId }) {
  const v = useApp((s) => s), job = v.jobs.find((j) => j.spec.id === id);
  if (!job) return <><Title>This job is gone</Title><p className="soft">It is no longer in the list.</p><Close /></>;
  return <><Title>{jobName(job)}</Title><p className="soft">{where(v, job)}. {power(job.spec.need)}</p><JobBody job={job} /><div className="row"><JobButtons job={job} /><Close /></div></>;
}
export function TerminalDialog({ job: id }: { job: JobId }) {
  const job = useApp((v) => v.jobs.find((j) => j.spec.id === id));
  if (!job) return <><Title>This job is gone</Title><Close /></>;
  const st = job.state.state, soon = (st === 'waiting' && !held(job)) || st === 'copying', type = st === 'running' && job.spec.interactive, shell = choiceOf(job.spec) === 'terminal';
  return (
    <>
      <div className="hd wide"><Title>{jobName(job)}</Title><small>{job.sharer_name ? `on ${job.sharer_name}` : held(job) ? 'Waiting' : waiting(job) ? 'Waiting for room' : ''}</small><Close /></div>
      {soon ? <div className="term soon" role="status"><span className="bar run"><u /></span><p>{st === 'waiting' ? 'No PC has room now. It opens here by itself.' : `Getting ready on ${job.sharer_name ?? 'the other PC'}.`}</p></div>
        : <Suspense fallback={<div className="term" />}><Terminal key={id} job={id} type={type} /></Suspense>}
      <p className="soft small">{soon ? 'You can close this window. The job goes on.' : type ? 'Type here as usual. Closing this window does not stop the job. Press Ctrl and Shift and Q to leave the text.' : shell ? 'This terminal has ended.' : 'Text only. You cannot type in it.'}</p>
    </>
  );
}

const CHANGE = { added: ['New', 'o'], changed: ['Changed', ''], deleted: ['Deleted', 'x'], merged: ['Joined', 'o'], conflict: ['Two versions', 'w'] } as const;
export function Files({ job: id }: { job: JobId }) {
  const job = useApp((v) => v.jobs.find((j) => j.spec.id === id)), [list, setList] = useState<FileChange[] | null>(null);
  const load = async () => setList(await call('list_changes', { job: id }));
  useEffect(() => { void attempt(load); }, [id, job?.changed_files, job?.review_files]); // eslint-disable-line react-hooks/exhaustive-deps
  /** Many deletions are one question. Everything else is answered one by one. */
  const gone = (list ?? []).filter((f) => f.needs_review && f.kind === 'deleted'), many = gone.length > 1, [showGone, setShowGone] = useState(false);
  const all = (many ? (showGone ? gone : (list ?? []).filter((f) => !gone.includes(f))) : [...(list ?? [])]).sort((a, b) => Number(b.needs_review) - Number(a.needs_review) || Number(b.kind === 'conflict') - Number(a.kind === 'conflict')), { page, ...pager } = usePages(all, 5), hold = all.filter((f) => f.needs_review && f.kind !== 'deleted').length;
  const review = async (f: FileChange, accept: boolean) => { await call('review_file', { job: id, path: f.path, accept }); await load(); const del = f.kind === 'deleted'; say(accept ? (del ? 'Deleted. It is still in Earlier versions' : 'Written to your folder. It is not started') : del ? 'Kept in your folder' : 'Left out. Your folder is unchanged'); };
  const [far, setFar] = useState<number | null>(null);
  const answerGone = async (accept: boolean) => {
    const paths = gone.map((f) => f.path), failed: ReviewDone['failed'] = [];
    let done = 0;
    try {
      // One request holds at most 1000 files. Smaller groups show earlier how far it is.
      for (let i = 0; i < paths.length; i += 500) {
        setFar(i);
        const r = await call('review_files', { job: id, paths: paths.slice(i, i + 500), accept });
        done += r.done; failed.push(...r.failed);
      }
    } finally {
      setFar(null); setShowGone(false); await load();
    }
    const said = `${count(done, 'file')} ${accept ? 'deleted' : 'kept'}`, first = failed[0];
    if (first) say(`${said}. Still waiting: ${count(failed.length, 'file')}. ${first.path}: ${errorText(first.error)}`, { bad: true });
    else say(accept ? `${said}. You find them in Earlier versions` : said);
  };
  return (
    <>
      <Title>{list ? (many ? `This job wants to delete ${count(gone.length, 'file')}` : list.length ? `${count(list.length, 'file')} came back` : 'No files changed') : 'Files'}</Title>
      {many && <><p className="soft" role="status">{far === null ? 'Nothing is deleted before you choose.' : `Working, ${far} of ${count(gone.length, 'file')} done`}</p><div className="row"><Button className="go" disabled={far !== null} run={() => answerGone(false)} tip="Your folder stays as it is. This is the safe choice.">Keep all files</Button><Button className="no" disabled={far !== null} run={() => answerGone(true)} tip="Deletes these files from your folder. They stay in Earlier versions for a while.">Delete them</Button>
        <Button run={() => setShowGone(!showGone)} aria-expanded={showGone} tip={showGone ? 'Back to the other files of this job.' : 'Shows the names of the files, a few at a time.'}>{showGone ? 'Hide the list' : 'Show the list'}</Button></div></>}
      {!many && all.length > 0 && <div className="fl" role="img" aria-label={`${all.length} files, ${hold} wait for you`}>{all.slice(0, 14).map((f) => <span key={f.path} className={f.needs_review ? 'x' : f.kind === 'conflict' ? 'w' : ''}><Icon name={f.needs_review ? 'lock' : f.kind === 'conflict' ? 'split' : 'check'} /></span>)}</div>}
      {hold > 0 && <p className="soft small">Programs and files that start by themselves wait until you look at them.</p>}
      <div className="list">{page.map((f) => (
        <div className="lr" key={f.path}><span className="cut" title={f.path}>{f.path}<small>{f.added !== null || f.removed !== null ? `+${f.added ?? 0} and -${f.removed ?? 0} lines` : 'Not a text file'}</small></span>
          {many && f.kind === 'deleted' && f.needs_review ? <span className="badge x">Waits</span> : f.needs_review && f.kind === 'deleted' ? <><Button className="go" run={() => review(f, false)} tip="The file stays in your folder.">Keep</Button><Button className="no" run={() => review(f, true)} tip="Deletes this file from your folder. It stays in Earlier versions for a while.">Delete</Button></>
            : f.needs_review ? <><Button run={() => review(f, true)} tip="Writes this file to your folder. The app never starts it.">Allow</Button><Button className="no" run={() => review(f, false)} tip="This file does not come to your folder.">Leave out</Button></>
            : f.kind === 'conflict' ? <Button className="go" run={() => open({ d: 'conflict' })} tip={TIPS.conflict}>Choose</Button> : <span className={`badge ${CHANGE[f.kind][1]}`}>{CHANGE[f.kind][0]}</span>}</div>
      ))}</div>
      <Pager {...pager} />
      <div className="row">{job?.spec.project && <Button run={() => open({ d: 'versions', project: job.spec.project ?? '' })} tip={TIPS.versions}>Earlier versions</Button>}<Close /></div>
    </>
  );
}
/** The first line where the two texts differ, with a little around it. */
function part(text: string | null, other: string | null): string {
  if (text === null) return 'Deleted, or not a text file';
  const a = text.split('\n'), b = (other ?? '').split('\n'), i = Math.max(0, a.findIndex((l, n) => l !== b[n]));
  return a.slice(i, i + 4).join('\n').slice(0, 400) || '(empty)';
}
export function Conflict() {
  const left = useApp((v) => v.conflicts), [list, setList] = useState<ConflictType[] | null>(null);
  const load = async () => setList(await call('list_conflicts'));
  useEffect(() => { void attempt(load); }, [left]);
  const c = list?.[0];
  const take = async (choice: 'mine' | 'theirs' | 'both') => {
    if (!c) return;
    await call('resolve_conflict', { conflict: c.id, choice });
    say(`${{ mine: 'Kept your version', theirs: 'Took the version of the job', both: 'Kept both' }[choice]}. The other one is in Versions`);
    const rest = (list ?? []).slice(1);
    if (rest.length) setList(rest); else shut();
  };
  if (!list) return <><Title>Two versions of one file</Title><p className="soft">Reading the files.</p></>;
  if (!c) return <><Title>Nothing to choose</Title><p className="soft">All files are joined.</p><Close /></>;
  const page = (color: string, w: number) => <svg viewBox="0 0 120 90" aria-hidden="true"><path d="M28 4h44l20 20v62H28z" fill="var(--field)" stroke="var(--own)" strokeWidth="2" /><path d="M40 34h40M40 70h30" stroke="var(--own)" strokeWidth="2" strokeLinecap="round" /><path d={`M40 52h${w}`} stroke={color} strokeWidth="2.6" strokeLinecap="round" /></svg>;
  return (
    <>
      <Title>Which version of this file?</Title><p className="soft cut">{c.path}{list.length > 1 ? `, 1 of ${list.length}` : ''}</p>
      <div className="pair">
        <Button run={() => take('mine')} tip="Keeps the lines from this PC.">{page('var(--own)', 22)}Yours<code>{part(c.mine, c.theirs)}</code></Button><Button run={() => take('theirs')} tip="Takes the lines from the job.">{page('var(--get)', 42)}From the job<code>{part(c.theirs, c.mine)}</code></Button>
      </div>
      <div className="row"><Button run={() => take('both')} tip="Keeps your file and puts the other version beside it.">Keep both</Button><Button run={() => open({ d: 'files', job: c.job })} tip={TIPS.files}>See all files</Button><Button run={shut} tip="You can choose later.">Later</Button></div>
    </>
  );
}
export function Versions({ project }: { project: ProjectId }) {
  const p = useApp((v) => v.projects.find((x) => x.id === project)), [list, setList] = useState<FileVersion[] | null>(null), { page, ...pager } = usePages(list ?? [], 5);
  useEffect(() => { void attempt(async () => setList((await call('list_versions', { project })).sort((a, b) => b.at - a.at))); }, [project]);
  return (
    <>
      <Title>Go back to an earlier version</Title><p className="soft">{p?.name}. The file you have now is kept as a version too.</p>
      <div className="list">{page.map((f) => <div className="lr" key={f.id}><Icon name="file" /><span className="cut" title={f.path}>{f.path}<small>{when(f.at)}, {bytes(f.size)}</small></span><Button run={async () => { await call('restore_version', { version: f.id }); shut(); say('The earlier version is back'); }} tip="Puts this version in your folder." aria-label={`Go back to ${f.path} from ${when(f.at)}`}>Go back</Button></div>)}
        {list && !list.length && <p className="soft">No earlier versions yet. The app keeps one before a job changes a file.</p>}</div>
      <Pager {...pager} /><Close />
    </>
  );
}
/** Asked once, when Claude Code is open on this PC. */
export function ClaudeOpen() {
  const v = useApp((s) => s), pc = target(v, WHAT.tests.need, null), [stay, setStay] = useState(true), name = pc?.name ?? 'another PC', d = 'M145 46C190 44 230 48 270 46';
  return (
    <>
      <svg className="art low" viewBox="0 0 420 92" aria-hidden="true"><g transform="translate(90 46)"><Pc art="lap" /></g><path d={d} fill="none" stroke="url(#gGet)" strokeWidth="3" strokeLinecap="round" /><Moving d={d} length={160} /><g transform="translate(330 46)"><Pc art="desk" lit="var(--give)" /></g></svg>
      <Title>Claude is open on this PC</Title><p className="soft">Let it do heavy work on {name}?</p>
      <div className="pair"><Button run={() => setStay(true)} aria-pressed={stay} tip="The app adds a small setting to Claude Code. Your chat goes on.">Keep my chat here<small>Tests and builds run there</small></Button><Button run={() => setStay(false)} aria-pressed={!stay} tip="Opens a new job. Claude itself runs on the other PC.">Start a new chat there<small>Everything runs there</small></Button></div>
      <div className="row">
        <Button className="go" run={async () => { if (!stay) { await call('claude_hook', { enable: false, project: null }); return open({ d: 'newJob', kind: 'agent' }); } await call('claude_hook', { enable: true, project: null }); shut(); say('Claude knows now which PC has free power'); }} tip="You can change this in Settings.">Allow</Button>
        <Button run={async () => { await call('claude_hook', { enable: false, project: null }); shut(); }} tip="You are not asked again. Settings can turn it on.">Not now</Button>
      </div>
    </>
  );
}
