import { call } from '../api/api';
import type { AiTool, Frames, JobView, PeerId, ProjectView } from '../api/types';
import { join, parse } from '../lib/argv';
import { choiceOf, held, jobName, needsProject, pcOf, target, toAsk, TOOLS, WHAT, type Choice } from '../lib/model';
import { go, keep, open, remember, say, set, shut, ui, view } from './app';

/** Commands of render, model and command jobs are kept per project, so the next time is one click. */
const slot = (kind: Choice, project: ProjectView | undefined) => `${kind}:${project?.id ?? ''}`;
export interface Extra { command: string; port: number; frames: Frames }
export const DEFAULTS: Record<'render' | 'model' | 'command', Extra> = {
  render: { command: 'blender -b scene.blend -o out/ -s {first} -e {last} -a', port: 0, frames: { first: 1, last: 240 } },
  model: { command: 'ollama serve', port: 11434, frames: { first: 1, last: 1 } },
  command: { command: '', port: 0, frames: { first: 1, last: 1 } },
};
export function savedExtra(kind: 'render' | 'model' | 'command', project: ProjectView | undefined): Extra | null {
  try {
    const text = remember().commands[slot(kind, project)];
    return text ? { ...DEFAULTS[kind], ...(JSON.parse(text) as Partial<Extra>) } : null;
  } catch {
    return null;
  }
}
export const saveExtra = (kind: Choice, project: ProjectView | undefined, extra: Extra) =>
  keep({ commands: { ...remember().commands, [slot(kind, project)]: JSON.stringify(extra) } });

export const chosenProject = () => view().projects.find((p) => p.id === ui.get().project) ?? view().projects[0];

const SUFFIX: Record<Choice, string> = { agent: '', terminal: ' terminal', tests: ' tests', render: ' render', model: ' model', command: ' command' };
/** Starts a job, or puts it in the queue when no PC has room. Before the first project or AI sign-in goes to a PC, it asks once: its owner can read them. */
export async function start(kind: Choice, project: ProjectView | undefined, wish: PeerId | null, extra: Extra | null, toJobs: boolean): Promise<void> {
  const v = view(), need = WHAT[kind].need, tool: AiTool = project?.tool ?? 'claude';
  const typed = kind === 'agent' || kind === 'terminal';
  const parsed = kind === 'agent' ? { argv: [tool] } : kind === 'terminal' ? { argv: ['bash', '-l'] } : parse(kind === 'tests' ? (project?.test_command ?? '') : (extra?.command ?? ''));
  if ('error' in parsed) throw new Error(parsed.error);
  const reads = !!project || kind === 'agent', to = target(v, need, wish, reads), name = project ? project.name + SUFFIX[kind] : kind === 'agent' ? TOOLS[tool] : WHAT[kind].name;
  const run = async () => {
    const id = await call('start_job', {
      name, kind: kind === 'terminal' ? 'command' : kind, project: project?.id ?? null, argv: parsed.argv, need: null, sharer: kind === 'render' ? null : (pcOf(v, wish)?.peer ?? null),
      interactive: typed, tool: kind === 'agent' ? tool : null, ports: extra?.port ? [extra.port] : [], frames: kind === 'render' ? (extra?.frames ?? null) : null,
    });
    set({ job: id, jobTab: to ? 'run' : 'wait' });
    if (toJobs) go('jobs');
    // A terminal is there to be typed in, so it opens at once.
    if (kind === 'terminal') return open({ d: 'terminal', job: id });
    shut();
    say(to ? `${name} runs on ${kind === 'render' ? 'all PCs with room' : to.name}` : `${name} starts by itself when there is room`);
  };
  const ask = reads ? toAsk(v, (kind === 'render' ? undefined : pcOf(v, wish)) ?? to) : undefined;
  if (ask) return open({ d: 'trust', peer: ask.peer, tool: kind === 'agent' ? tool : null, project: project?.name ?? null, go: async () => { await agree(ask.peer, true); await run(); } });
  await run();
}
/** One click on Get power. Only what is missing is asked. */
export async function startQuick(kind: Choice): Promise<void> {
  const project = chosenProject();
  if (!project && needsProject(kind)) return open({ d: 'addProject' });
  if (kind === 'tests' && !project?.test_command.trim()) return open({ d: 'newJob', kind, note: 'Type the test command once.' });
  const extra = kind === 'render' || kind === 'model' || kind === 'command' ? savedExtra(kind, project) : null;
  if (!extra && (kind === 'render' || kind === 'model' || kind === 'command')) return open({ d: 'newJob', kind, note: 'Check the command once. Next time it is one click.' });
  await start(kind, project, ui.get().wish, extra, false).catch((e: unknown) => say(e instanceof Error ? e.message : String(e), { bad: true }));
}
export async function stop(job: JobView) {
  const mine = job.user === view().me;
  await call('stop_job', { job: job.spec.id });
  say(held(job) ? 'Stopped. Files that had not come in are given up' : job.state.state === 'waiting' ? 'Taken out of the queue' : mine ? 'Stopped, files saved' : `Stopped the job of ${job.user_name || 'a guest'}`, mine ? { undo: async () => { await call('rerun_job', { job: job.spec.id }); say('Started again'); } } : {});
}
/** Says yes, or takes it back: the owner of this PC can read what goes there. */
export const agree = (peer: PeerId, yes: boolean) => call('agree_pc', { peer, yes });
export async function again(job: JobView) {
  await call('rerun_job', { job: job.spec.id });
  set({ jobTab: 'run', job: null });
  say(`${jobName(job)} starts again`);
}
/** Opens the last conversation again, on the PC where it was. */
export async function goOn(job: JobView) {
  const id = await call('continue_job', { job: job.spec.id });
  set({ jobTab: 'run', job: id });
  say(`${jobName(job)} goes on where it stopped`);
}
export const commandOf = (job: JobView) => join(job.spec.argv);
/** The words on the button that opens a job with keys. */
export const openName = (job: JobView) => (choiceOf(job.spec) === 'terminal' ? 'terminal' : TOOLS[job.spec.tool ?? 'claude']);
