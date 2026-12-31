import { APPROVE, LINUX, SPACE, SPACE_NAME, SYSTEM } from '../lib/system';
import { useEffect, useRef, useState } from 'react';
import { call } from '../api/api';
import type { SetupCheck } from '../api/types';
import { PRODUCT } from '../config';
import { myPc } from '../lib/model';
import { TIPS } from '../lib/tips';
import { disk, ram, ramGb } from '../lib/units';
import { PcPicture } from '../parts/art';
import { Button, Range } from '../parts/controls';
import { Title } from '../parts/DialogFrame';
import { byRoom, Disks } from '../parts/Disks';
import { Icon } from '../parts/Icon';
import { attempt, go as show, keep, open, remember, say, set, setPolicy, setSettings, shut, useApp } from '../state/app';

type Role = 'borrow' | 'lend' | 'both';
const STEPS = ['role', 'disk', 'check', 'install'] as const;
type Step = (typeof STEPS)[number];
const arrow = (line: string, heads: string, color: string) => <svg viewBox="0 0 100 60" aria-hidden="true"><path d={line + heads} fill="none" stroke={color} strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" /></svg>;
const ROLES: [Role, string, string, JSX_][] = [
  ['borrow', 'Get power', 'Use other PCs for my work', arrow('M20 30h54', 'M34 16L18 30l16 14', 'var(--get)')],
  ['lend', 'Give power', 'Others may use this PC', arrow('M74 30H20', 'M62 16l16 14-16 14', 'var(--give)')],
  ['both', 'I want both', 'Get and give power', arrow('M20 18h54M74 42H20', 'M30 8L18 18l12 10M66 32l12 10-12 10', 'var(--ok)')],
];
type JSX_ = ReturnType<typeof arrow>;

export function WherePictures() {
  return (
    <div className="pair">
      <Button run={() => undefined} aria-pressed tip={`Jobs of others run in a closed ${LINUX ? 'space' : 'Ubuntu'} that cannot see your files.`}><svg viewBox="0 0 100 60" aria-hidden="true"><rect x="26" y="6" width="48" height="48" rx="10" fill="var(--get)" /><path d="M39 28v-6a11 11 0 0122 0v6" fill="none" stroke="#fff" strokeWidth="5" /><rect x="34" y="27" width="32" height="20" rx="4" fill="#fff" /></svg>{SPACE_NAME}<span className="soft">Your files stay hidden</span></Button>
      <Button run={() => undefined} disabled tip="Not in this version. It is planned only for your own PCs."><svg viewBox="0 0 100 60" aria-hidden="true"><path fill="var(--own)" d="M26 6h22v22H26zM52 6h22v22H52zM26 32h22v22H26zM52 32h22v22H52z" /></svg>Original {SYSTEM}<span className="soft">Not in this version</span></Button>
    </div>
  );
}

/** The last step runs by itself, and only once, also when the window is closed and opened meanwhile. */
let finishing = false;

/** First start: two clicks. The steps are kept, so it goes on after a restart of the PC. */
export function Setup() {
  const v = useApp((s) => s), pc = myPc(v), saved = remember().setup;
  const [role, setRole] = useState<Role>(saved?.role ?? 'both'), [group, setGroup] = useState<'new' | 'code'>(saved?.group ?? 'new'), [step, setStep] = useState<Step>(STEPS.find((s) => s === saved?.step) ?? 'role');
  const all = pc?.facts.ram_mib ?? 0, top = Math.max(1, Math.floor((all - v.policy.reserve_ram_mib) / 1024)), [gb, setGb] = useState(Math.min(top, ramGb(v.policy.max.ram_mib)));
  const [person, setPerson] = useState(v.person), [pcName, setPcName] = useState(v.pc_name), [check, setCheck] = useState<SetupCheck | null>(null), [boot, setBoot] = useState(true), [stuck, setStuck] = useState(''), [drive, setDrive] = useState(saved?.disk ?? '');
  const lend = role !== 'borrow', hasGroup = v.groups.length > 0;
  // The question for the disk comes only if this PC has more than one and nothing is installed yet.
  const list = byRoom(check), chosen = list.find((d) => d.letter === drive) ?? list[0], asks = (n: number, r = role) => r !== 'borrow' && v.setup.state !== 'ready' && v.setup.state !== 'disk_away' && n > 1;
  const steps = STEPS.filter((s) => s !== 'disk' || step === 'disk' || (step === 'install' ? !!drive : asks(list.length))), at = steps.indexOf(step);
  const to = (s: Step, r = role, g = group, d = drive) => { setStep(s); keep({ setup: { step: s, role: r, group: g, disk: d } }); };
  useEffect(() => { if (step !== 'install') void attempt(async () => setCheck(await call('check_pc'))); }, [step]);
  const start = async (r: Role) => {
    setRole(r);
    const c = r === 'borrow' ? check : check ?? await call('check_pc').catch(() => null);
    if (c) setCheck(c);
    to(asks(c?.disks.length ?? 0, r) ? 'disk' : 'check', r);
  };
  const put = () => (drive ? call('install_space_on', { disk: drive }) : call('install_space'));
  const install = async (g: 'new' | 'code') => {
    await call('set_profile', { person: person.trim() || 'Me', pc_name: pcName.trim() || 'This PC' });
    await setSettings({ start_with_windows: boot });
    if (lend) {
      await setPolicy({ enabled: true, max: { ...v.policy.max, ram_mib: gb * 1024 } });
      if (v.setup.state !== 'ready') await put();
    }
    setGroup(g); to('install', role, g);
  };
  const finish = async () => {
    if (finishing) return;
    finishing = true; setStuck('');
    try {
      await call('set_roles', { borrow: role !== 'lend', lend });
      const made = hasGroup || group === 'code' ? null : await call('create_group', { name: person.trim() ? `${person.trim()}'s group` : 'Our group', personal: false });
      keep({ setup: null, setupDone: true });
      if (made) { show(role === 'lend' ? 'give' : 'get'); set({ group: made.id }); open({ d: 'recoveryShown', code: made.recovery_code, group: made.id }); } else if (hasGroup) { shut(); show(role === 'lend' ? 'give' : 'get'); say(role === 'lend' ? 'Ready. Here you decide what you share' : 'Ready. Choose a PC and start your work'); } else open({ d: 'join' });
    } catch (e) {
      setStuck(e instanceof Error ? e.message : String(e));
    } finally {
      finishing = false;
    }
  };
  const s = v.setup, ready = !lend || s.state === 'ready', go = useRef(finish);
  useEffect(() => { go.current = finish; });
  useEffect(() => { if (step === 'install' && ready) void go.current(); }, [step, ready]);
  const Point = ({ icon, ok, children }: { icon: string; ok: boolean; children: string }) => <div className={`point ${ok ? 'good' : 'badp'}`}><Icon name={icon} /><span>{children}</span></div>;
  const room = (drive && chosen ? chosen.free_mb : check?.disk_free_mb) ?? 0, full = !!check && lend && s.state !== 'ready' && room < 15_000;
  const off = full || !person.trim() || !pcName.trim() || (!!check && lend && (!check.windows_ok || !check.virtualization)), more = lend ? ` Installs the ${SPACE}. ${APPROVE}` : '';
  const body = {
    role: () => ['What do you want to do?', <div className="pair tri" key="r">{ROLES.map(([r, name, sub, pic]) => <Button key={r} run={() => start(r)} aria-pressed={role === r} tip="You can change this later.">{pic}{name}<span className="soft">{sub}</span></Button>)}</div>],
    disk: () => [check ? 'Which disk should others use?' : 'Looking at this PC', (
      <div className="stack" key="d">
        {check && <Disks list={list} chosen={chosen?.letter ?? ''} choose={setDrive} />}
        <Button className="go" disabled={!chosen} run={() => { const d = chosen?.letter ?? ''; setDrive(d); to('check', role, group, d); }} tip="Goes on with this disk. Nothing is installed yet.">Continue</Button>
      </div>
    )],
    check: () => [check?.ready === false || full ? 'Something is missing' : check ? 'This PC is ready' : 'Looking at this PC', (
      <div className="stack" key="c">
        <div className="points">
          <Point icon="pc" ok={!check || (check.windows_ok && (check.wsl || !lend))}>{!check ? SYSTEM : !check.windows_ok ? `${SYSTEM} is too old` : LINUX ? (check.wsl || !lend ? 'Linux is ready' : 'Giving power needs Ubuntu or Debian') : check.wsl ? 'Windows and WSL ready' : lend ? 'WSL is installed next' : 'Windows is ready'}</Point>
          <Point icon="chip" ok={!check || check.virtualization || !lend}>{check && !check.virtualization && lend ? 'Virtualization is off in the BIOS' : pc ? `${pc.facts.cores} cores, ${pc.facts.threads} threads` : 'Processor'}</Point>
          <Point icon="live" ok>{pc ? `${ram(all)} RAM` : 'RAM'}</Point>
          <Point icon="share" ok={!full}>{check ? `${disk(room)} free${drive && chosen ? ` on ${chosen.letter}` : ' disk'}${full ? ', 15 GB needed' : ''}` : 'Disk'}</Point>
        </div>
        <div className="names"><label>Your name<input type="text" value={person} maxLength={40} onChange={(e) => setPerson(e.target.value)} /></label><label>Name of this PC<input type="text" value={pcName} maxLength={40} onChange={(e) => setPcName(e.target.value)} /></label></div>
        {lend && <label className="wide">Others may use up to {gb} GB RAM<Range label="Share up to, GB RAM" tip={TIPS.ramMax} min={1} max={top} value={gb} text={`${gb} GB RAM`} onChange={setGb} /></label>}
        <div className="pair">
          <Button disabled={off} run={() => install('new')} tip={`Makes a group with you as its owner.${more}`}><PcPicture art="desk" lit="var(--give)" box="-50 -45 100 90" />New group</Button>
          <Button disabled={off} run={() => install('code')} tip={`${TIPS.join}${more}`}><svg viewBox="0 0 100 60" aria-hidden="true"><rect x="4" y="14" width="92" height="32" rx="8" fill="none" stroke="var(--get)" strokeWidth="2" /><text x="50" y="37" fontSize="20" textAnchor="middle" fill="var(--ink)">000 000</text></svg>I have a code</Button>
        </div>
        <label className="tick"><input type="checkbox" checked={boot} onChange={(e) => setBoot(e.target.checked)} />Start with {SYSTEM}</label>
        {full && <p role="alert">Giving power needs 15 GB of free disk. Make room{asks(list.length) ? ' or go back and choose another disk' : ''}, then <Button className="chip" run={async () => setCheck(await call('check_pc'))} tip="Checks this PC again.">look again</Button></p>}
        <p className="soft">{lend ? `Your choice installs a ${SPACE}, about 3 GB (more with projects), and accepts the ` : 'Your choice accepts the '}<Button className="chip" run={() => open({ d: 'terms' })} tip="The rules for using the app. Then come back here.">terms and privacy</Button></p>
      </div>
    )],
    install: () => [stuck ? 'It did not work' : ready ? 'Ready' : s.state === 'needs_restart' ? 'One restart is needed' : s.state === 'failed' ? 'It did not work' : 'Installing', (
      <div className="stack" key="i">
        {lend && <div className="load" role="progressbar" aria-label="Installing" aria-valuemin={0} aria-valuemax={100} aria-valuenow={s.state === 'installing' ? s.pct : ready ? 100 : 0}><u style={{ transform: `scaleX(${s.state === 'installing' ? s.pct / 100 : ready ? 1 : 0.02})` }} /></div>}
        <p>{stuck || (ready ? `${PRODUCT} is set up on this PC.` : s.state === 'installing' ? `${s.step}, ${s.pct} %` : s.state === 'needs_restart' ? `Restart ${SYSTEM} once. This window goes on afterwards.` : s.state === 'failed' ? s.message : `Preparing the ${SPACE}.`)}</p>
        {stuck ? <Button className="go" run={finish} tip="Tries the last step again.">Try again</Button> : s.state === 'failed' && !ready ? <Button className="go" run={put} tip="Tries the installation again.">Try again</Button> : !ready && <Button run={shut} tip="It goes on in the background.">Hide</Button>}
      </div>
    )],
  }[step]() as [string, JSX_];
  return (
    <>
      <Title>{body[0]}</Title>{body[1]}
      <div className="foot">{step === 'check' || step === 'disk' ? <Button run={() => to(step === 'check' && asks(list.length) ? 'disk' : 'role')} tip={TIPS.back}>Back</Button> : <Button run={shut} tip="You can go on later. The steps are kept.">Later</Button>}
        <div className="dots" role="img" aria-label={`Step ${at + 1} of ${steps.length}`}>{steps.map((x, i) => <i key={x} className={i <= at ? 'u' : ''} />)}</div></div>
    </>
  );
}
