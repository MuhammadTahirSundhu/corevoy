import { LINUX } from './lib/system';
import { useEffect, useLayoutEffect, useRef, type ReactNode } from 'react';
import { PRODUCT } from './config';
import { MakerLine } from './parts/Maker';
import { active, and, borrowed, giving as isGiving, groupFree, lent, myPc, needs, notReady, oldEntry, pcOf, uniq, usable } from './lib/model';
import { TIPS } from './lib/tips';
import { ram, threads } from './lib/units';
import { Avatar, Defs } from './parts/art';
import { Button, Switch } from './parts/controls';
import { DialogFrame } from './parts/DialogFrame';
import { Guard } from './parts/Guard';
import { Icon } from './parts/Icon';
import { Mini } from './parts/meters';
import { Toast } from './parts/Toast';
import { Tooltip } from './parts/Tooltip';
import { Groups, Invite, Join, Leave, NewGroup, Profile, Recovery, RecoveryShown, Words } from './dialogs/groups';
import { Receipt, Week } from './dialogs/numbers';
import { How } from './dialogs/How';
import { Alert, Plan, Privacy, Relay, Remove, Terms, Todos, Updates } from './dialogs/other';
import { Direct, DirectFiles, DirectNow, DirectOn, DirectRun, DirectTerm } from './dialogs/direct';
import { Disk, Fair, GivePass, Hours, Keep, PassInfo, Pause, PcDetails, Person, Removed, Where } from './dialogs/pcs';
import { Setup } from './dialogs/Setup';
import { AddProject, ClaudeOpen, Conflict, Files, Job, NewJob, PickProject, RemoveProject, TerminalDialog, Trust, Versions } from './dialogs/work';
import { Get } from './screens/Get';
import { Give, PauseButton } from './screens/Give';
import { History } from './screens/History';
import { Jobs } from './screens/Jobs';
import { groupOf, People, removedOf } from './screens/People';
import { Projects } from './screens/Projects';
import { Settings } from './screens/Settings';
import { app, go, open, set, setBorrow, setLend, ui, useApp, useUi, type Dialog, type Screen } from './state/app';
import { firstStart, useTodo } from './state/todo';
import { useStore } from './lib/store';

const HOME: Partial<Record<Screen, Screen>> = { jobs: 'get', projects: 'get' };

/** The groups are always in sight. The open one is marked, also when two have the same name. */
function GroupList() {
  const v = useApp((s) => s), screen = useUi((u) => u.screen), gid = useUi((u) => u.group), here = groupOf(v, gid);
  return (
    <div className="groups" role="group" aria-label="Your groups">
      <div className="glist">
        {v.groups.map((g) => {
          const l = g.members.filter((m) => !m.removed && !oldEntry(v, m)), on = l.filter((m) => m.peer === v.me || v.pcs.some((p) => p.peer === m.peer && p.online)).length, shown = screen === 'people' && here?.id === g.id;
          return <Button key={g.id} className="gi" run={() => { set({ group: g.id }); go('people'); }} tip={`${g.name}: ${on} of ${l.length} PCs are on. ${TIPS.group}`} aria-current={shown ? 'true' : undefined} aria-label={`Group ${g.name}, ${on} of ${l.length} PCs on`}><i aria-hidden="true" /><span>{g.name}</span><small>{on} of {l.length}</small></Button>;
        })}
      </div>
      <div className="gadd"><Button run={() => open({ d: 'newGroup' })} tip={TIPS.newGroup}>New group</Button><Button run={() => open({ d: 'join' })} tip={TIPS.join}>Join</Button></div>
    </div>
  );
}
function Nav() {
  const v = useApp((s) => s), screen = useUi((u) => u.screen), at = HOME[screen] ?? screen, mine = v.jobs.filter((j) => j.user === v.me && active(j)).length, users = uniq(lent(v).map((j) => j.user_name || 'A guest'));
  const asks = v.pairs.filter((p) => p.mine_to_approve && p.state === 'compare').length, gives = v.pcs.some((p) => usable(v, p));
  const getLine = !v.borrow ? 'Off' : mine ? `${mine} ${mine === 1 ? 'job' : 'jobs'} running` : gives ? 'Ready' : 'No PC gives power';
  const giveLine = !v.lend ? 'Off' : v.paused ? 'Paused' : notReady(v) ? 'One step is missing' : users.length ? `${users.length > 1 ? `${users.length} people use` : `${users[0]} uses`} your PC` : 'On, nobody uses it';
  const item = (s: Screen, name: string, icon: string, line?: string, n = 0, more = '') => (
    <a href={`#${s}`} className={line === undefined ? more : `big2 ${more}`} aria-current={at === s ? 'page' : undefined}><Icon name={icon} /><span>{name}{line !== undefined && <small title={line}>{line}</small>}</span>{n > 0 && <b className="w" aria-label={`${n} waits for you`}>{n}</b>}</a>
  );
  // The mark of the open tab slides over from the tab before.
  const box = useRef<HTMLElement>(null), was = useRef<number | null>(null);
  useLayoutEffect(() => {
    const now = box.current?.querySelector<HTMLElement>('a[aria-current]');
    if (!now) return;
    now.style.setProperty('--from', `${was.current === null ? 0 : was.current - now.offsetTop}px`);
    was.current = now.offsetTop;
  }, [at]);
  return (
    <nav aria-label={PRODUCT} ref={box}>
      <Button className="meid" run={() => open({ d: 'profile' })} tip={TIPS.profile} aria-label={`${v.person}, ${v.pc_name}. Change names`}><Avatar name={v.person} me /><span>{v.person || 'You'}<small>{v.pc_name}</small></span></Button>
      {item('get', 'Get power', 'down', getLine, v.conflicts, 'nget')}
      {item('give', 'Give power', 'share', giveLine, 0, 'ngive')}
      {item('people', 'People', 'team', `${v.groups.length} ${v.groups.length === 1 ? 'group' : 'groups'}`, asks)}
      <GroupList />
      <div className="nend">{item('history', 'History', 'history')}{item('settings', 'Settings', 'gear')}</div>
      <MakerLine />
    </nav>
  );
}

const SCREEN: Record<Screen, () => ReactNode> = { get: () => <Get />, give: () => <Give />, people: () => <People />, jobs: () => <Jobs />, projects: () => <Projects />, history: () => <History />, settings: () => <Settings /> };

function Head() {
  const v = useApp((s) => s), line = useStore(app, (a) => a.line), screen = useUi((u) => u.screen), gid = useUi((u) => u.group), todo = useTodo(), first = todo[0], g = groupOf(v, gid), giving = isGiving(v), wait = notReady(v);
  const pc = myPc(v), all = groupFree(v), users = uniq(lent(v).map((j) => j.user_name || 'A guest')), from = borrowed(v), got = needs(from), alone = !v.pcs.some((p) => p.peer !== v.me);
  const pcs = uniq(from.map((j) => pcOf(v, j.sharer)?.name ?? j.sharer_name ?? 'another PC'));
  const [title, sub] = {
    get: () => ['Get power', !v.borrow ? 'Off. Your jobs stay on this PC' : pcs.length ? `You use ${and(pcs)}: ${got.threads} threads, ${ram(got.ram_mib)} RAM` : 'Use the power of other PCs for your work'],
    give: () => ['Give power', giving ? `${users.length ? `${and(users)} ${users.length > 1 ? 'use' : 'uses'} your PC now` : 'Nobody uses your PC now'}. You always come first` : wait ? 'One step is missing. Nobody can use this PC yet' : v.lend ? 'Paused. Nobody can use this PC now' : 'Off. Nobody can use this PC now'],
    people: () => (g ? [g.name, g.personal ? 'Only your own PCs' : 'People who trust each other'] : ['People', 'PCs that trust each other']),
    jobs: () => ['All jobs', 'Everything that runs, waits or is finished'], projects: () => ['All projects', 'Folders on this PC. Copies go out, changes come back'],
    history: () => ['History', 'Who did what, on which PC. Changes would show'], settings: () => ['Settings', 'Everything can be changed later'],
  }[screen]();
  const canPass = !!g && !g.personal && v.pcs.some((p) => p.peer !== v.me && p.offer.limit.ram_mib > 0), back = HOME[screen];
  return (
    <header className="top">
      {back && <Button className="backb" run={() => (history.length > 1 ? history.back() : go(back))} tip={TIPS.back}>Back</Button>}
      <div className="what"><h1>{title}</h1>{line === 'open' ? <p key="sub">{sub}</p> : <p key="lost" className="lost" role="alert">{line === 'slow' ? 'The background program is slow. The numbers are old' : 'No connection to the background program. The numbers are old'}</p>}</div>
      {screen === 'get' ? v.borrow && !alone && (
        <div className="fig"><span data-tip={TIPS.teamCpu} tabIndex={0}><b>{threads(all.threads)}</b>free on all PCs</span><span data-tip={TIPS.teamRam} tabIndex={0}><b>{ram(all.ram_mib)}</b>RAM free</span><span data-tip={TIPS.biggest} tabIndex={0}><b>{ram(all.biggest)}</b>biggest job</span></div>
      ) : screen !== 'people' && <Mini peer={v.me} all={pc?.facts.ram_mib ?? 0} />}
      {screen === 'give' && v.lend && !wait && <PauseButton on={giving} />}
      {screen === 'get' && <Switch className="hsw" title={v.borrow ? 'On' : 'Off'} label="Get power" on={v.borrow} run={() => setBorrow(!v.borrow)} tip={TIPS.borrow} />}
      {screen === 'give' && <Switch className="hsw ld" title={giving ? 'On' : wait ? 'Not ready' : v.lend ? 'Paused' : 'Off'} label="Give power" on={giving} run={() => setLend(!giving)} tip={TIPS.lend} />}
      {screen === 'people' && g && <><Button run={() => open({ d: 'groups' })} tip={TIPS.groups}>All groups</Button>{g.i_am_owner && removedOf(g).length > 0 && <Button run={() => open({ d: 'removed' })} tip={TIPS.removed}>Removed</Button>}<Button className="no" run={() => open({ d: 'leave', group: g.id })} tip={TIPS.leave}>Leave group</Button>{canPass && <Button run={() => open({ d: 'givePass' })} tip={TIPS.givePass}>Guest pass</Button>}{g.i_am_owner && <Button className={first ? '' : 'go'} run={() => open({ d: 'invite', group: g.id })} tip={TIPS.invite}>Add a PC</Button>}</>}
      {first && <div className="now" role="group" aria-label="Waits for you"><Icon name={first.icon} /><span>{first.text}</span><Button className="go" run={first.run} tip={first.tip}>{first.button}</Button>{todo.length > 1 && <Button run={() => open({ d: 'todos' })} tip="Shows everything that waits for you." aria-label={`${todo.length - 1} more`}>+{todo.length - 1}</Button>}</div>}
    </header>
  );
}

function dialog(d: Dialog): ReactNode {
  switch (d.d) {
    case 'setup': return <Setup />; case 'invite': return <Invite group={d.group} pass={d.pass} />; case 'join': return <Join text={d.text} />; case 'words': return <Words pair={d.pair} />;
    case 'newJob': return <NewJob kind={d.kind} note={d.note} />; case 'pickProject': return <PickProject />; case 'addProject': return <AddProject />; case 'trust': return <Trust peer={d.peer} tool={d.tool} project={d.project} go={d.go} />;
    case 'job': return <Job job={d.job} />; case 'terminal': return <TerminalDialog job={d.job} />; case 'files': return <Files job={d.job} />; case 'conflict': return <Conflict />; case 'versions': return <Versions project={d.project} />;
    case 'removeProject': return <RemoveProject project={d.project} />; case 'givePass': return <GivePass />; case 'passInfo': return <PassInfo pass={d.pass} />; case 'groups': return <Groups />; case 'removed': return <Removed />; case 'newGroup': return <NewGroup />; case 'leave': return <Leave group={d.group} />;
    case 'recoveryShown': return <RecoveryShown code={d.code} group={d.group} />; case 'recovery': return <Recovery />; case 'person': return <Person peer={d.peer} />; case 'fair': return <Fair />; case 'where': return <Where />; case 'hours': return <Hours />;
    case 'keep': return <Keep />; case 'disk': return <Disk />; case 'pause': return <Pause />; case 'plan': return <Plan />; case 'privacy': return <Privacy />; case 'updates': return <Updates />; case 'remove': return <Remove />; case 'how': return <How tab={d.tab} />;
    case 'directOn': return <DirectOn />; case 'directNow': return <DirectNow />; case 'direct': return <Direct peer={d.peer} />; case 'directTerm': return <DirectTerm key={d.id} peer={d.peer} id={d.id} />; case 'directRun': return <DirectRun peer={d.peer} />; case 'directFiles': return <DirectFiles peer={d.peer} path={d.path} />;
    case 'pc': return <PcDetails peer={d.peer} />; case 'alert': return <Alert k={d.key} alert={d.alert} />; case 'todos': return <Todos />; case 'claude': return <ClaudeOpen />; case 'terms': return <Terms />; case 'profile': return <Profile />; case 'relay': return <Relay />; case 'receipt': return <Receipt job={d.job} />; case 'week': return <Week />;
  }
}

/** Opens by itself: only the first start. Everything else waits in the bar at the top. */
function Auto() {
  const first = useApp(firstStart), busy = useUi((u) => u.dialog !== null), done = useRef(false);
  useEffect(() => {
    if (first && !busy && !done.current) { done.current = true; open({ d: 'setup' }); }
  }, [first, busy]);
  return null;
}
function Themed() {
  const theme = useApp((v) => v.settings.theme);
  useEffect(() => {
    if (theme === 'system') delete document.documentElement.dataset['theme'];
    else document.documentElement.dataset['theme'] = theme;
  }, [theme]);
  return null;
}

function Opening({ lost }: { lost: boolean }) {
  return (
    <main className="opening"><svg viewBox="-60 -40 120 80" aria-hidden="true"><circle r="34" fill="none" stroke="var(--track)" strokeWidth="5" /><circle className="spin" r="34" pathLength={100} fill="none" stroke="url(#gGet)" strokeWidth="5" strokeLinecap="round" strokeDasharray="28 100" /></svg>
      <h1>{lost ? 'The background program does not answer' : `Starting ${PRODUCT}`}</h1><p className="soft" role="status">{lost ? `The app starts it and tries again every second. If this stays, restart ${LINUX ? 'this PC' : 'Windows'}.` : 'One moment.'}</p><MakerLine /></main>
  );
}
export function App() {
  const { line, ready, old } = useStore(app, (a) => ({ line: a.line, ready: a.state !== null, old: a.state !== null && (a.line === 'lost' || a.line === 'slow') })), screen = useUi((u) => u.screen), d = useUi((u) => u.dialog), main = useRef<HTMLElement>(null), before = useRef(screen);
  useEffect(() => {
    if (before.current === screen) return;
    before.current = screen;
    main.current?.focus({ preventScroll: true });
  }, [screen]);
  if (!ready) return <><Defs /><Opening lost={line === 'lost'} /></>;
  return (
    <>
      <Defs /><Themed /><Guard name="start" as="quiet"><Auto /></Guard><Nav />
      <main ref={main} tabIndex={-1} className={old ? 'old' : ''}>
        <Guard name="head" as="quiet"><Head /></Guard>
        <div className="screen" key={screen}><Guard name={`screen ${screen}`} as="part">{SCREEN[screen]()}</Guard></div>
      </main>
      {d && <DialogFrame name={d.d}><Guard key={d.d} name={`dialog ${d.d}`} as="part">{dialog(d)}</Guard></DialogFrame>}
      <Guard name="message" as="quiet"><Toast /></Guard><Guard name="tooltip" as="quiet"><Tooltip /></Guard>
    </>
  );
}
if (import.meta.env.MODE === 'mock') Object.assign(window, { __ui: { open, set, get: () => ui.get() } });
