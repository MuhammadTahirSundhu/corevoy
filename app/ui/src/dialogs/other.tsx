import { LINUX, SPACE, SYSTEM } from '../lib/system';
import { useState, type ReactNode } from 'react';
import { call, connect } from '../api/api';
import type { Alert as AlertType, Relay as RelayType } from '../api/types';
import { MAKER, PRODUCT } from '../config';
import { lent } from '../lib/model';
import { TIPS } from '../lib/tips';
import { celsius, count, disk } from '../lib/units';
import { clock, lasted } from '../lib/time';
import { Face, Pc } from '../parts/art';
import { Button, Seg } from '../parts/controls';
import { Title } from '../parts/DialogFrame';
import { Icon } from '../parts/Icon';
import { again } from '../state/jobs';
import { TODO, useTodo } from '../state/todo';
import { go, open, remember, say, set, setPolicy, setSettings, shut, ui, useApp } from '../state/app';

const Close = ({ text = 'Close' }: { text?: string }) => <Button run={shut} tip={TIPS.close}>{text}</Button>;

export function Plan() {
  return (
    <>
      <Title>Free and open source</Title>
      <div className="pair facts">
        <div><svg viewBox="-80 -45 160 90" aria-hidden="true"><g transform="translate(-34 0) scale(.6)"><Pc art="lap" /></g><g transform="translate(36 0) scale(.6)"><Pc art="desk" lit="var(--give)" /></g></svg>Your PCs<span className="soft">As many as you like</span></div>
        <div><svg viewBox="-80 -45 160 90" aria-hidden="true"><g transform="translate(-48 0) scale(.52)"><Face name="A" me /></g><g transform="scale(.52)"><Face name="B" /></g><g transform="translate(48 0) scale(.52)"><Face name="C" /></g></svg>Your groups<span className="soft">All people and all PCs</span></div>
      </div>
      <p className="soft">No account, no card, and nothing ends by itself. Everybody may read, use and change the code (Apache-2.0).</p><Close />
    </>
  );
}
const NEVER = [['lock', 'Passwords'], ['split', 'Your code'], ['agent', 'AI chats'], ['team', 'Sign-ins']] as const;
export function Privacy() {
  const days = useApp((v) => v.settings.audit_days);
  return (
    <>
      <Title>Log and privacy</Title>
      <div className="points">{NEVER.map(([i, t]) => <div className="point badp" key={t}><Icon name={i} /><span>{t}</span></div>)}</div><p>These are never written to the log</p>
      <Seg label="Keep the log" value={days} run={(n) => setSettings({ audit_days: n })} list={[30, 90, 180].map((n) => ({ value: n, label: `${n} days`, tip: `Older entries are deleted after ${n} days.` }))} />
      <p className="soft">Your AI sign-in stays in your private space on the PC that runs your job. The owner of that PC could, with technical skill, read it. To sign out, open the AI tool and type /logout. When you leave a group it is wiped.</p><Close />
    </>
  );
}
export function Updates() {
  const version = useApp((s) => s.version);
  return (
    <>
      <svg className="art low" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="var(--get)" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round"><path d="M12 3l7 3v5c0 5-3 8-7 10-4-2-7-5-7-10V6zM12 7.500v6M9.500 11.200l2.500 2.500 2.500-2.500" /></svg>
      <Title>Version {version}</Title><p>This early version does not update itself yet. New versions are at {MAKER.repo}/releases.</p><Close />
    </>
  );
}
export function Remove() {
  const n = useApp((v) => lent(v).length), [done, setDone] = useState(false);
  const remove = async () => { await call('remove_space'); setDone(true); };
  return done ? (
    <><Title>One more step</Title><p>The {SPACE} is deleted. Now remove {PRODUCT} {LINUX ? 'in the app centre, or in a terminal: sudo apt remove corevoy' : 'in the Windows list of apps'}.</p><div className="row"><Button className="go" run={async () => { await (await connect()).openInstalledApps(); shut(); }} tip={LINUX ? 'Opens the app centre.' : 'Opens the list of installed apps in the settings of Windows.'}>Open the list</Button><Close /></div></>
  ) : (
    <>
      <Title>Remove the app?</Title>{n > 0 && <p><b>{count(n, 'job')} of others {n === 1 ? 'runs' : 'run'} here and will stop.</b></p>}<p>The {SPACE} and everything in it is deleted. Your own files stay.</p><p className="soft">Leave your groups first if you want your PC to disappear from them at once.</p>
      <div className="row"><Button className="no" run={remove} tip={TIPS.remove}>Remove</Button><Button className="go" run={shut} tip={TIPS.cancel}>Keep</Button></div>
    </>
  );
}
export function Relay() {
  const relay = useApp((v) => v.settings.relay), [kind, setKind] = useState(relay.kind), [url, setUrl] = useState(relay.kind === 'custom' ? relay.url : ''), good = /^https:\/\/[^\s/]+/.test(url.trim());
  const save = async () => { await setSettings({ relay: (kind === 'custom' ? { kind, url: url.trim() } : { kind }) as RelayType }); shut(); say('Connection setting saved'); };
  return (
    <>
      <Title>PCs in different places</Title>
      <div className="pair tri">
        <Button run={() => setKind('off')} aria-pressed={kind === 'off'} tip="PCs find each other only in the same network or through a VPN."><Icon name="lock" />Off<small>Same network or VPN</small></Button>
        <Button run={() => setKind('public')} aria-pressed={kind === 'public'} tip="Free public relays help two PCs to find each other. They can be slow."><Icon name="net" />Public relay<small>Run by the iroh project</small></Button>
        <Button run={() => setKind('custom')} aria-pressed={kind === 'custom'} tip="The address of a relay that you run yourself."><Icon name="pc" />Own relay<small>Your own server</small></Button>
      </div>
      {kind === 'custom' && <label>Address of your relay<input type="text" value={url} spellCheck={false} placeholder="https://relay.example.com" onChange={(e) => setUrl(e.target.value)} /></label>}
      <p className="soft">A relay passes on locked data and cannot read it. It can see which addresses talk, and how much.</p>
      <div className="row"><Button className="go" disabled={kind === 'custom' && !good} run={save} tip="Saves this choice.">Save</Button><Button run={shut} tip={TIPS.cancel}>Cancel</Button></div>
    </>
  );
}
/** Short texts for every alert: what happened, what it means, what to do. */
export function Alert({ alert: a, k }: { alert: AlertType; k: string }) {
  const v = useApp((s) => s), t = TODO[a.kind], away = () => { set({ away: [...ui.get().away, k] }); shut(); };
  const jobs = a.kind === 'nonstop' ? lent(v).filter((j) => j.user === a.peer) : [], lost = a.kind === 'pc_off' ? v.jobs.filter((j) => j.user === v.me && j.sharer === a.peer && j.state.state === 'stopped') : [];
  const [head, text, buttons]: [string, string, ReactNode] = (() => {
    const ok = (label = 'OK') => <Button className="go" run={away} tip="Puts this message away.">{label}</Button>;
    switch (a.kind) {
      case 'pc_off': return [`${a.name} is off`, a.jobs ? `${count(a.jobs, 'job')} stopped there. Your files on this PC are safe.` : 'No job of yours was running there.', <>{lost[0] && <Button className="go" run={async () => { for (const j of lost) await again(j); shut(); }} tip="Starts them again on another PC with room.">Start again elsewhere</Button>}{ok(lost[0] ? 'Leave it' : 'OK')}</>];
      case 'clock_wrong': return ['Set the clock', `${a.name} is ${lasted(Math.abs(a.secs))} ${a.secs > 0 ? 'ahead of' : 'behind'} this PC, so the two do not trust each other's permissions. On the PC with the wrong time open the settings for date and time and let it set the time by itself (Windows: Time & language, Sync now).`, ok()];
      case 'reconnecting': return ['Your job keeps running', `The connection to ${a.name} was cut. It comes back by itself.`, ok()];
      case 'restart_planned': return [`${SYSTEM} needs a restart`, `${a.at ? `Planned at ${clock(a.at)}. ` : ''}Jobs on this PC stop when it restarts. Let them end first, or pause sharing.`, <><Button className="go" run={async () => { await call('pause', { finish: true, until: null }); away(); say('No new jobs. Restart when the running ones have ended'); }} tip="Running jobs may end. No new ones start.">Finish the jobs</Button>{ok('Not now')}</>];
      case 'nonstop': return ['Is this all right?', `${a.name} has used full power for ${Math.round(a.hours)} hours. This is more than usual.`, <>{ok('Yes, fine')}<Button run={async () => { await setPolicy({ weights: [...v.policy.weights.filter(([p]) => p !== a.peer), [a.peer, 2]] }); away(); say(`${a.name} gets less when others need power`); }} tip="This person gets less than the others when the PC is full.">Give less</Button><Button className="no" disabled={!jobs.length} run={async () => { for (const j of jobs) await call('stop_job', { job: j.spec.id }); away(); say('Stopped. Changed files were sent back'); }} tip={TIPS.stopOther}>Stop it</Button></>];
      case 'hot': return ['Jobs are slowed down', `The processor has ${celsius(a.cpu_c)}. Full speed returns when it cools.`, <>{ok()}<Button run={() => open({ d: 'pause' })} tip={TIPS.pause}>Pause sharing</Button></>];
      case 'on_battery': return ['Sharing waits', 'This laptop runs on battery. Plug it in, and others can use it again.', ok()];
      case 'owner_busy': return ['Others get less now', 'You need your PC, so running jobs of others became slower. They get more when you finish.', ok()];
      case 'lease_old': return ['The group must be refreshed', 'No group owner was online for 24 hours. Members wait until one of the owners is back.', <>{ok()}<Button run={() => open({ d: 'recovery' })} tip={TIPS.recovery}>I have the recovery code</Button></>];
      case 'wsl_stopped': return [`The ${SPACE} was stopped`, `Something on this PC stopped it${LINUX ? '' : ', for example "wsl --shutdown"'}. It starts again by itself. Jobs that ran are marked as stopped.`, ok()];
      case 'log_changed': return ['The log was changed', 'An entry of the log is missing or different. Nobody can do this by accident inside the app.', <><Button className="go" run={() => { away(); go('history'); }} tip="Opens the log.">Open the log</Button><Button run={away} tip="Puts this message away.">Later</Button></>];
      case 'disk_low': return ['Make room', `Only ${disk(a.free_mb)} is free. New jobs wait.`, <Button className="go" run={() => open({ d: 'disk' })} tip={TIPS.disk}>Look</Button>];
      default: return [t.text(a), '', ok()];
    }
  })();
  return <><Icon name={t.icon} className="alerticon" /><Title>{head}</Title><p>{text}</p><div className="row">{buttons}</div></>;
}
export function Todos() {
  const list = useTodo();
  return <><Title>Waiting for you</Title><div className="list">{list.slice(0, 7).map((t) => <div className="lr" key={t.key}><Icon name={t.icon} /><span>{t.text}</span><Button className="go" run={t.run} tip={t.tip}>{t.button}</Button></div>)}{!list.length && <p className="soft">Nothing waits for you.</p>}</div><Close /></>;
}
const TERMS: [string, [string, string][]][] = [
  ['Terms', [
    ['Who makes it', `${MAKER.name} and everybody who helps. Code and questions: ${MAKER.repo}`],
    ['Early version', `${PRODUCT} is an early version for your own PCs and people you know. It comes without a guarantee. Keep a backup of your work.`],
    ['You share, you decide', 'You choose who uses your PC, how much and when. You can stop at any time.'],
    ['Fair use', 'Use a PC of someone else only for work that is legal and that its owner would accept. No attacks, no coin mining without permission.'],
    ['Your accounts', 'You sign in to AI tools with your own account and follow the rules of that company.'],
  ]],
  ['Privacy', [
    ['What we get', 'Nothing. The app has no telemetry and sends no code, files, sign-ins or lists to its maker.'],
    ['What others see', 'Your group sees your name, your PC, its free power, and how much power your jobs use. The names of your jobs stay with you.'],
    ['What an owner could see', 'The owner of a PC controls it. With technical skill, the owner could read files and sign-ins in your space there. You are asked once for each PC before anything goes there. Share only with people you trust.'],
    ['Relay', 'Off at the start. If you turn it on, its operator sees addresses and amounts, never contents.'],
  ]],
];
export function Terms() {
  const [tab, setTab] = useState(0), part = TERMS[tab];
  return (
    <>
      <Title>Terms and privacy</Title><p className="badge w">Draft. No lawyer has checked it</p>
      <Seg label="Part" value={tab} run={setTab} list={TERMS.map(([t], i) => ({ value: i, label: t, tip: `Shows the part "${t}".` }))} />
      <dl className="terms">{part?.[1].map(([h, t]) => <div key={h}><dt>{h}</dt><dd>{t}</dd></div>)}</dl>
      {remember().setup ? <Button className="go" run={() => open({ d: 'setup' })} tip={TIPS.back}>Back to the setup</Button> : <Close />}
    </>
  );
}
