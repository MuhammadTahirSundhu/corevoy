import { lazy, Suspense, useEffect, useRef, useState } from 'react';
import { call, connect } from '../api/api';
import type { DirectFolder, DirectHello, DirectItem, DirectUse, JobId, PeerId, StateView } from '../api/types';
import { pcOf } from '../lib/model';
import { count, bytes } from '../lib/units';
import { lasted, now, when } from '../lib/time';
import { TIPS } from '../lib/tips';
import { Bar, Button, Pager, Switch, useClock, usePages } from '../parts/controls';
import { Title } from '../parts/DialogFrame';
import { Icon } from '../parts/Icon';
import { Output } from '../parts/Output';
import { open, say, shut, useApp } from '../state/app';

const Terminal = lazy(() => import('../parts/Terminal'));
const Close = () => <Button run={shut} tip={TIPS.close}>Close</Button>;
const textOf = (e: unknown) => (e instanceof Error ? e.message : String(e));
const nameOf = (v: StateView, peer: PeerId) => pcOf(v, peer)?.name ?? 'The other PC';
const ownOthers = (v: StateView) => v.pcs.filter((p) => p.mine && p.peer !== v.me);
const last = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;
const Failed = ({ text }: { text: string }) => <p id="direct-bad" className="soft bad" role="alert">{text}</p>;

/** At the PC that is to be used: which own PC may use all of it. */
export function DirectOn() {
  const v = useApp((s) => s), list = ownOthers(v), [peer, setPeer] = useState<PeerId | null>(v.direct.allowed?.peer ?? list[0]?.peer ?? null), [agents, setAgents] = useState(v.direct.allowed?.agents ?? false), pages = usePages(list, 4), me = nameOf(v, v.me);
  if (!list.length) {
    return (
      <>
        <Title>No other PC of yours yet</Title>
        <p className="soft">Only your own PCs can use this whole PC. Put them in a group of your own PCs first.</p>
        <div className="row"><Button className="go" run={() => open({ d: 'newGroup' })} tip="Makes a group. Choose that all its PCs are yours.">New group</Button><Close /></div>
      </>
    );
  }
  const on = async () => { if (!peer) return; await call('direct_on', { peer, agents }); shut(); say(`${nameOf(v, peer)} may use this whole PC now.`); };
  return (
    <>
      <Title>Which PC may use this whole PC?</Title>
      <p className="soft">It can open, change and delete your files and start your programs, as if you sat here. Only your own PCs are listed.</p>
      <div className="disks given" role="group" aria-label="Your other PCs">
        {pages.page.map((p) => (
          <Button key={p.peer} aria-pressed={p.peer === peer} run={() => setPeer(p.peer)} tip={`${p.name} may use ${me} directly.`}>
            <Icon name={p.peer === peer ? 'check' : 'pc'} /><b>{p.name}</b><span className="soft">Yours, {p.online ? 'on' : 'off'} now</span>
          </Button>
        ))}
      </div>
      <Pager {...pages} small />
      <Switch on={agents} run={() => setAgents(!agents)} title="AI agents may use it too" sub="An agent can make mistakes with your real files" tip="Off: only you, by hand. On: also AI agents on that PC." />
      <div className="row"><Button className="go" run={on} disabled={!peer} tip="This stays on until you turn it off here.">Turn on</Button><Button run={shut} tip={TIPS.close}>Cancel</Button></div>
    </>
  );
}

/** At the other own PC: what can be done with the whole PC. */
export function Direct({ peer }: { peer: PeerId }) {
  const v = useApp((s) => s), name = nameOf(v, peer), [hello, setHello] = useState<DirectHello | null>(null), [bad, setBad] = useState('');
  const ask = async () => { setBad(''); await call('direct_hello', { peer, agent: false }).then(setHello, (e: unknown) => setBad(textOf(e))); };
  useEffect(() => { void ask(); }, [peer]); // eslint-disable-line react-hooks/exhaustive-deps
  const terminal = async () => open({ d: 'directTerm', peer, id: await call('direct_run', { peer, command: null, folder: null, cols: 100, rows: 28, agent: false }) });
  return (
    <>
      <Title>{name}, the whole PC</Title>
      {bad ? <><Failed text={bad} /><p className="soft">At {name}, open Corevoy, click {name} itself and choose “Direct use”.</p></>
        : <p className="soft" role="status">{hello ? `Works as ${hello.user} on ${name}. No private space and no limits.` : `Asking ${name}.`}</p>}
      <div className="pair tri">
        <Button disabled={!hello} run={terminal} tip={hello?.windows ? `Opens PowerShell on ${name}.` : `Opens a terminal on ${name}.`}><Icon name="term" />Terminal<span className="soft">Type commands there</span></Button>
        <Button disabled={!hello} run={() => open({ d: 'directFiles', peer, path: hello?.home ?? '' })} tip={`Shows the files on ${name}.`}><Icon name="folder" />Files<span className="soft">Look, get and send</span></Button>
        <Button disabled={!hello} run={() => open({ d: 'directRun', peer })} tip={`Runs one command on ${name}.`}><Icon name="run" />Run<span className="soft">One command, output here</span></Button>
      </div>
      <p className="soft small">Both PCs write every terminal, command and file into the history. What you type inside a terminal is not written down.</p>
      <div className="row">{bad ? <><Button className="go" run={ask} tip="Asks the other PC once more.">Try again</Button><Close /></> : <Button className="go" run={shut} tip={TIPS.close}>Close</Button>}</div>
    </>
  );
}

/** One direct use of this window. It is remembered after it ended, and it ends when the window closes. */
function useMine(id: JobId | null): DirectUse | null {
  const found = useApp((v) => v.direct.uses.find((u) => u.id === id)), kept = useRef<DirectUse | null>(null);
  if (found) kept.current = found;
  const here = useRef(true);
  useEffect(() => {
    here.current = true;
    // Later, because React runs an effect twice while developing.
    return () => { here.current = false; if (id) setTimeout(() => { if (!here.current && !kept.current?.ended) void call('direct_stop', { id }).catch(() => undefined); }, 50); };
  }, [id]);
  return kept.current?.id === id ? kept.current : null;
}
const endText = (u: DirectUse) => u.why ?? (u.code === null ? 'It has ended.' : u.code === 0 ? 'Finished.' : `Ended with error code ${u.code}.`);

export function DirectTerm({ peer, id }: { peer: PeerId; id: JobId }) {
  const v = useApp((s) => s), use = useMine(id), over = !!use && use.ended !== null;
  return (
    <>
      <div className="hd wide"><Title>Terminal</Title><small>on {nameOf(v, peer)}, the whole PC</small><Close /></div>
      <Suspense fallback={<div className="term" />}><Terminal key={id} job={id} type={!over} /></Suspense>
      <p className="soft small" role="status">{over ? endText(use) : 'Type here as usual. Closing this window ends the terminal. Press Ctrl and Shift and Q to leave the text.'}</p>
    </>
  );
}

export function DirectRun({ peer }: { peer: PeerId }) {
  const v = useApp((s) => s), name = nameOf(v, peer), [command, setCommand] = useState(''), [id, setId] = useState<JobId | null>(null), [bad, setBad] = useState(''), use = useMine(id), going = !!id && !(use && use.ended !== null), busy = useRef(false);
  const run = async () => {
    if (!command.trim() || going || busy.current) return;
    busy.current = true; setBad('');
    try { setId(await call('direct_run', { peer, command, folder: null, cols: 120, rows: 30, agent: false })); } catch (e) { setBad(textOf(e)); } finally { busy.current = false; }
  };
  return (
    <>
      <Title>Run on {name}</Title>
      <label>Command<input type="text" value={command} spellCheck={false} autoComplete="off" placeholder="git pull" aria-invalid={!!bad} aria-describedby={bad ? 'direct-bad' : undefined} disabled={going} onChange={(e) => setCommand(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') void run(); }} /></label>
      {bad && <Failed text={bad} />}
      {id ? <Output key={id} job={id} lines={10} live={going} /> : <pre className="out" style={{ minHeight: '17.7em' }}>The output appears here</pre>}
      <p className="soft small" role="status">{going ? 'Runs now. Closing this window stops it.' : use ? endText(use) : 'The command starts in your home folder there.'}</p>
      <div className="row">
        {going ? <Button run={() => call('direct_stop', { id: id! })} tip="Ends this command now.">Stop</Button> : <Button className="go" run={run} disabled={!command.trim()} tip={`Runs this command on ${name}.`}>Run</Button>}
        <Button run={() => open({ d: 'direct', peer })} tip={TIPS.back}>Back</Button><Close />
      </div>
    </>
  );
}

function Items({ list, get }: { list: DirectItem[]; get: (i: DirectItem) => unknown }) {
  const { page, ...pager } = usePages(list, 6);
  if (!list.length) return <p className="none soft">This folder is empty.</p>;
  return (
    <>
      <div className="list dlist">
        {page.map((i) => (
          <div className="lr" key={i.path}>
            <Icon name={i.folder ? 'folder' : 'file'} />
            <span>{i.name}<small>{[i.folder ? 'Folder' : bytes(i.size), i.changed === null ? '' : `changed ${when(i.changed)}`].filter(Boolean).join(', ')}</small></span>
            <Button run={() => get(i)} tip={i.folder ? 'Shows what is inside.' : 'Copies this file to this PC, into Downloads.'} aria-label={`${i.folder ? 'Open' : 'Get'} ${i.name}`}>{i.folder ? 'Open' : 'Get'}</Button>
          </div>
        ))}
      </div>
      <Pager {...pager} small />
    </>
  );
}
export function DirectFiles({ peer, path: first }: { peer: PeerId; path: string }) {
  const v = useApp((s) => s), name = nameOf(v, peer), [dir, setDir] = useState<DirectFolder | null>(null), [bad, setBad] = useState(''), [twice, setTwice] = useState<string | null>(null), turn = useRef(0);
  const look = async (path: string) => {
    const mine = ++turn.current;
    try { const d = await call('direct_list', { peer, path: path || null, agent: false }); if (mine === turn.current) { setDir(d); setBad(''); setTwice(null); } } catch (e) { if (mine === turn.current) setBad(textOf(e)); }
  };
  useEffect(() => { void look(first); return () => { turn.current++; }; }, [peer, first]); // eslint-disable-line react-hooks/exhaustive-deps
  const moving = v.direct.uses.find((u) => !u.here && u.peer === peer && u.ended === null && (u.kind === 'get' || u.kind === 'put'));
  const get = async (i: DirectItem) => {
    if (i.folder) return look(i.path);
    setBad('');
    try { say(`Saved as ${await call('direct_get', { peer, path: i.path, to: null, agent: false })}`); } catch (e) { setBad(textOf(e)); }
  };
  const put = async (path: string, replace: boolean) => {
    if (!dir) return;
    setBad(''); setTwice(null);
    try {
      if (!(await call('direct_put', { peer, path, folder: dir.path, replace, agent: false }))) return setTwice(path);
      say(`${last(path)} is on ${name} now.`);
      await look(dir.path);
    } catch (e) { setBad(textOf(e)); }
  };
  const send = async () => { const p = await (await connect()).pickFile(); if (p) await put(p, false); };
  return (
    <>
      <Title>Files on {name}</Title>
      <div className="dpath">
        <Button disabled={!dir || dir.up === null} run={() => look(dir?.up ?? '')} tip="One folder up.">Up</Button>
        <span>{dir ? dir.path || 'All disks' : `Asking ${name}`}</span>
        <Button disabled={!dir?.path} run={send} tip="Sends a file from this PC into this folder.">Send a file here</Button>
      </div>
      {bad && <Failed text={bad} />}
      {twice && (
        <div className="lr why" role="alert"><Icon name="split" /><span>{last(twice)} is already there<small>Replacing deletes the file on {name}.</small></span>
          <Button className="bad" run={() => put(twice, true)} tip="The file there is gone afterwards.">Replace</Button><Button run={() => setTwice(null)} tip="Nothing is sent.">Keep it</Button></div>
      )}
      {moving && <div className="lr" role="status"><Icon name="file" /><span>{moving.kind === 'get' ? 'Getting' : 'Sending'} {last(moving.text)}<Bar q={(moving.percent ?? 0) / 100} /></span><Button run={() => call('direct_stop', { id: moving.id })} tip="Stops this file. Nothing half finished is left.">Stop</Button></div>}
      {dir ? <Items key={dir.path} list={dir.items} get={get} /> : !bad && <div className="none" />}
      <p className="soft small">{dir?.more ? `Only the first ${count(dir.items.length, 'entry', 'entries')} are shown. ` : ''}A file with the same name is never replaced without asking.</p>
      <div className="row"><Button run={() => open({ d: 'direct', peer })} tip={TIPS.back}>Back</Button><Button className="go" run={shut} tip={TIPS.close}>Close</Button></div>
    </>
  );
}

const KIND = { terminal: 'term', command: 'run', get: 'file', put: 'file' } as const;
function what(u: DirectUse): [string, string] {
  const on = u.ended === null, by = u.agent ? ', by an AI agent' : '', since = lasted(now() - u.since), size = u.percent === null || !on ? '' : `, ${u.percent}%`;
  if (u.kind === 'terminal') return ['Terminal', on ? `Open for ${since}${by}` : `Closed ${when(u.ended!)}${by}`];
  if (u.kind === 'command') return [u.text, on ? `Running for ${since}${by}` : `Ended ${when(u.ended!)}${by}`];
  const file = last(u.text), word = u.kind === 'get' ? (on ? 'Sending' : 'Sent') : on ? 'Receiving' : 'Received';
  return [u.why && !on ? file : `${word} ${file}`, on ? `For ${since}${size}${by}` : `${u.why ? `${u.why}, ` : ''}${when(u.ended!)}${by}`];
}
/** At the PC in use: what the other PC does here, and the way to end it. */
export function DirectNow() {
  const v = useApp((s) => s); useClock(1);
  const uses = v.direct.uses.filter((u) => u.here).sort((a, b) => Number(a.ended !== null) - Number(b.ended !== null) || b.since - a.since), going = uses.filter((u) => u.ended === null), allowed = v.direct.allowed, { page, ...pager } = usePages(uses, 5);
  const peer = going[0]?.peer ?? allowed?.peer, name = peer ? nameOf(v, peer) : '';
  const off = async () => { await call('direct_off'); shut(); say('Direct use of this PC is off.'); };
  return (
    <>
      <Title>{going.length ? `${name} uses this PC now` : allowed ? `${name} may use this whole PC` : 'Direct use of this PC is off'}</Title>
      {allowed && <p className="soft">{allowed.agents ? 'You there, and AI agents on that PC.' : 'Only you there, no AI agents.'}{going.length ? '' : ' Nothing is open now.'}</p>}
      {page.length > 0 && (
        <div className="list dlist">
          {page.map((u) => { const [a, b] = what(u); return (
            <div className="lr" key={u.id}><Icon name={KIND[u.kind]} /><span>{a}<small>{b}</small></span>
              {u.ended === null && <Button run={() => call('direct_stop', { id: u.id })} tip={u.kind === 'terminal' ? 'Ends this terminal now.' : u.kind === 'command' ? 'Ends this command now.' : 'Stops this file now.'} aria-label={`Stop ${a}`}>Stop</Button>}</div>
          ); })}
        </div>
      )}
      <Pager {...pager} small />
      <div className="row">{allowed ? <Button className="bad" run={off} tip={`Ends everything of ${name} here and turns direct use off.`}>{going.length ? 'Stop all and turn off' : 'Turn off'}</Button> : <Button className="go" run={() => open({ d: 'directOn' })} tip="Choose the PC that may use this one.">Turn on</Button>}<Close /></div>
    </>
  );
}
