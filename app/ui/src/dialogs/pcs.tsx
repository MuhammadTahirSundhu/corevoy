import { APPROVE, diskAway, LINUX, SPACE, SPACE_NAME, SYSTEM } from '../lib/system';
import { useEffect, useState } from 'react';
import { call } from '../api/api';
import type { DiskChoice, DiskView, PcMetrics, PcView, PeerId, Time } from '../api/types';
import { active, and, artOf, giving, lent, myPc, oldEntry, pcOf, title, uniq } from '../lib/model';
import { how, whyOff } from '../lib/far';
import { TIPS } from '../lib/tips';
import { celsius, count, disk, ghz, mbit, mbs, ms, mts, NA, pct, power, ram, share, threads, watt } from '../lib/units';
import { agree } from '../state/jobs';
import { daysLeft, endOfDay, nextSunday, now, until, when } from '../lib/time';
import { Avatar, Face, Pc } from '../parts/art';
import { Button, Key, Pager, Range, Seg, Switch, useDraft, usePages } from '../parts/controls';
import { Title } from '../parts/DialogFrame';
import { byRoom, Disks } from '../parts/Disks';
import { Icon } from '../parts/Icon';
import { Plot } from '../parts/meters';
import { groupOf, ownersOf, removedOf, roleOf } from '../screens/People';
import { WherePictures } from './Setup';
import { open, say, setPolicy, shut, useApp, useMetric, useUi } from '../state/app';

const Close = () => <Button run={shut} tip={TIPS.close}>Close</Button>;

interface TileProps { icon: string; name: string; tip: string; peer: PeerId; pick: (m: PcMetrics) => { big: string; sub: string[]; own: number; more?: number } }
function Tile({ icon, name, tip, peer, pick }: TileProps) {
  const x = useMetric(peer, (m) => JSON.stringify(m ? pick(m) : { big: '...', sub: [], own: 0 })), { big, sub, own, more = 0 } = JSON.parse(x) as ReturnType<TileProps['pick']>;
  return (
    <div className="mt1" data-tip={tip} tabIndex={0} role="group" aria-label={`${name}: ${[big, ...sub].join(', ')}`}>
      <span className="hd"><Icon name={icon} /><b className="h2">{name}</b></span><strong className={big === NA ? 'na' : ''}>{big}</strong>
      <span className="st3"><u style={{ width: `${own * 100}%`, background: 'var(--own)' }} /><u style={{ width: `${more * 100}%`, background: 'var(--give)' }} /></span>{sub.map((s, i) => <small key={i}>{s}</small>)}
    </div>
  );
}
/** Why a PC cannot be reached and what to do next. */
const Why = ({ pc }: { pc: PcView }) => { const w = whyOff(pc); return w && <div className="lr why" role="status"><Icon name="net" /><span>{w.short}<small>{w.long}</small></span>{pc.why_off === 'only_here' && <Button run={() => open({ d: 'relay' })} tip={TIPS.relay}>Over the internet</Button>}</div>; };
/** Everything about one PC. What a PC cannot measure says so. */
export function PcDetails({ peer }: { peer: PeerId }) {
  const v = useApp((s) => s), pc = pcOf(v, peer);
  if (!pc) return <><Title>This PC is gone</Title><Close /></>;
  const f = pc.facts, here = peer === v.me, all = f.ram_mib;
  return (
    <>
      <Title>{here ? title(v, pc) : `${pc.name}, from ${pc.mine ? 'you' : pc.person}`}</Title>
      <div className="mgrid">
        <Tile peer={peer} icon="chip" name="CPU" tip={TIPS.m_cpu} pick={(m) => ({ big: pct(m.cpu_pct), own: share(m.cpu_pct - m.cpu_shared_pct, 100), more: share(m.cpu_shared_pct, 100), sub: [f.cpu_name || NA, `${count(f.cores, 'core')}, ${threads(f.threads)}`, `Clock ${ghz(m.cpu_mhz)}${f.cpu_max_mhz ? `, up to ${ghz(f.cpu_max_mhz)}` : ''}`] })} />
        <Tile peer={peer} icon="live" name="RAM" tip={TIPS.m_ram} pick={(m) => ({ big: `${ram(m.ram_used_mib)} of ${ram(all)}`, own: share(m.ram_used_mib - m.ram_shared_mib, all), more: share(m.ram_shared_mib, all), sub: [`${ram(Math.max(0, all - m.ram_used_mib))} free`, `Speed ${mts(f.ram_mts)}`, `Others use ${ram(m.ram_shared_mib)}`] })} />
        <Tile peer={peer} icon="cube" name="GPU" tip={TIPS.m_gpu} pick={(m) => ({ big: f.gpu_name ? pct(m.gpu_pct) : 'No card', own: share(m.gpu_pct, 100), sub: [f.gpu_name ?? 'No graphics card found', f.vram_mib ? `${m.vram_used_mib === null ? '' : `${ram(m.vram_used_mib)} of `}${ram(f.vram_mib)} VRAM` : 'Uses the normal RAM', `Heat ${celsius(m.gpu_c)}`] })} />
        <Tile peer={peer} icon="folder" name="Disk" tip={`${TIPS.m_dsk} ${TIPS.m_dio}`} pick={(m) => ({ big: `${disk(m.disk_free_mb)} free`, own: 1 - share(m.disk_free_mb, f.disk_total_mb), sub: [`${disk(f.disk_total_mb)}${f.disk_kind ? ` ${f.disk_kind}` : ''}`, `Read ${mbs(m.disk_read_mbs)}`, `Write ${mbs(m.disk_write_mbs)}`] })} />
        <Tile peer={peer} icon="net" name="Network" tip={pc.link?.relay ? `${TIPS.m_net} The data takes the way over a relay: a server in the middle that cannot read it.` : TIPS.m_net} pick={(m) => ({ big: mbit(m.net_down_mbit), own: share(m.net_down_mbit, f.net_link_mbit), sub: [`${f.net_kind ?? 'Kind not known'}${f.net_link_mbit ? `, link ${f.net_link_mbit} Mbit/s` : ''}`, `Upload ${mbit(m.net_up_mbit)}`, here ? 'This PC' : how(pc) || `Delay ${ms(m.delay_ms)}`, ...(pc.link?.mbit ? [`Last copy ${mbit(pc.link.mbit)}`] : [])] })} />
        <Tile peer={peer} icon="awake" name="Heat and power" tip={`${TIPS.m_tmp} ${TIPS.m_pow}`} pick={(m) => ({ big: celsius(m.cpu_c), own: share(m.cpu_c, 100), sub: ['CPU slows down near 95 °C', `Power use ${watt(m.power_w)}`, m.battery_pct === null ? 'On mains power' : `Battery ${m.battery_pct} %, ${m.on_battery ? 'not plugged in' : 'plugged in'}`] })} />
      </div>
      {whyOff(pc) ? <Why pc={pc} /> : <div className="row2"><Plot peer={peer} owner={here || pc.mine ? 'You' : pc.person} color="give" /></div>}
      <div className="row">{here && <Button run={() => open({ d: 'disk' })} tip={TIPS.disk}>Clean disk</Button>}{here && <Button run={() => open({ d: v.direct.allowed ? 'directNow' : 'directOn' })} tip="Another PC of yours can use this whole PC, without a private space.">Direct use</Button>}{!here && pc.mine && <Button run={() => open({ d: 'direct', peer })} tip="Terminal, files and programs of that PC, without limits.">Use the whole PC</Button>}{!here && !pc.mine && <Button run={() => agree(peer, !pc.agreed)} tip={pc.agreed ? TIPS.disagree : TIPS.agree}>{pc.agreed ? 'Send nothing new here' : 'Let my projects go here'}</Button>}<Button className="go" run={shut} tip={TIPS.close}>Close</Button></div>
    </>
  );
}
export function Where() {
  const v = useApp((s) => s), s = v.setup, ready = s.state === 'ready', busy = s.state === 'installing', [list, setList] = useState<DiskChoice[]>([]), [drive, setDrive] = useState('');
  const install = async () => {
    const l = byRoom(await call('check_pc'));
    if (l.length > 1) { setDrive(l[0]?.letter ?? ''); setList(l); } else await call('install_space');
  };
  if (list.length > 1) return (
    <>
      <Title>Which disk should others use?</Title><Disks list={list} chosen={drive} choose={setDrive} />
      <div className="row"><Button run={() => setList([])} tip={TIPS.back}>Back</Button><Button className="go" run={async () => { await call('install_space_on', { disk: drive }); setList([]); }} tip={`Installs the ${SPACE}. ${APPROVE}`}>Install</Button></div>
    </>
  );
  return (
    <>
      <Title>Where may others work?</Title><WherePictures />
      <p className="soft">{ready ? LINUX ? 'Ready. Others cannot see your files.' : `Installed, version ${s.space_version}. It is separate from any Ubuntu of your own.` : busy ? `${s.step}, ${s.pct} %` : s.state === 'needs_restart' ? `Restart ${SYSTEM} once, then sharing can start.` : s.state === 'failed' ? s.message : s.state === 'disk_away' ? diskAway(s.disk) : s.state === 'missing' && !s.disk_ok ? `This PC has less than 15 GB free. Make room first, then install the ${SPACE}.` : `The ${SPACE} is not installed yet. It needs about 3 GB of disk, more with projects.`}</p>
      {busy && <div className="load" role="progressbar" aria-label="Installing" aria-valuenow={s.pct} aria-valuemin={0} aria-valuemax={100}><u style={{ transform: `scaleX(${s.pct / 100})` }} /></div>}
      <div className="row">{s.state === 'disk_away' ? <Button className="go" run={() => call('install_space')} tip={TIPS.lookAgain}>Look again</Button> : !ready && !busy && s.state !== 'needs_restart' && <Button className="go" run={install} tip={`Installs the ${SPACE}. ${APPROVE}`}>Install</Button>}<Close /></div>
    </>
  );
}
export function Hours() {
  const hours = useApp((v) => v.policy.hours), set = (h: boolean[]) => setPolicy({ hours: h });
  return (
    <>
      <Title>When may others use it?</Title><p className="soft">Each number is one hour of the day. 9 is from 9:00 to 10:00.</p>
      <div className="day24" role="group" aria-label="Hours">{hours.map((on, i) => <Button key={i} aria-pressed={on} aria-label={`${i}:00 to ${i + 1}:00`} run={() => set(hours.map((h, j) => (j === i ? !h : h)))} tip={on ? 'Others may use this PC in this hour.' : 'Nobody else may use this PC in this hour.'}>{i}</Button>)}</div>
      <div className="row"><Button run={() => set(hours.map(() => true))} tip="All 24 hours.">Any time</Button><Button run={() => set(hours.map((_, i) => i >= 19 || i < 8))} tip="From 19:00 to 8:00.">Only at night</Button><Button className="go" run={shut} tip={TIPS.close}>Done</Button></div>
    </>
  );
}
export function Keep() {
  const v = useApp((s) => s), p = v.policy, all = Math.floor((myPc(v)?.facts.ram_mib ?? 8192) / 1024);
  const [gb, setGb] = useDraft(Math.round(p.reserve_ram_mib / 1024), (n) => setPolicy({ reserve_ram_mib: n * 1024, max: { ...p.max, ram_mib: Math.min(p.max.ram_mib, Math.max(1, all - n) * 1024) } })), [free, setFree] = useDraft(Math.round(p.min_disk_free_mb / 1000), (n) => setPolicy({ min_disk_free_mb: n * 1000 }));
  return (
    <>
      <Title>Always mine</Title><p className="soft">This part is never lent, also when you do not use it.</p>
      <label><span>RAM for me, <b>{gb} GB</b></span><Range label="RAM that is never lent, GB" tip="Others never get this part of your RAM." min={2} max={Math.max(3, all - 1)} value={gb} text={`${gb} GB`} onChange={setGb} /></label>
      <label><span>Free disk space, <b>{free} GB</b></span><Range label="Disk space that stays free, GB" tip="New jobs of others wait below this free space." min={5} max={100} value={free} text={`${free} GB`} onChange={setFree} /></label>
      <Button className="go" run={shut} tip={TIPS.close}>Done</Button>
    </>
  );
}
const WEIGHTS = [['Less', 2], ['Equal', 5], ['More', 8]] as const;
export function Fair() {
  const v = useApp((s) => s), p = v.policy, people = uniq([...v.groups.flatMap((g) => g.members.filter((m) => !m.removed && m.peer !== v.me).map((m) => m.peer)), ...v.passes.filter((x) => !x.cancelled && x.pass.guest).map((x) => x.pass.guest)]);
  const name = (peer: PeerId) => v.groups.flatMap((g) => g.members).find((m) => m.peer === peer)?.person ?? v.passes.find((x) => x.pass.guest === peer)?.pass.guest_name ?? 'Guest', { page, ...pager } = usePages(people, 4);
  return (
    <>
      <Title>Who gets more when it is full?</Title>
      <div className="list">{page.map((peer) => {
        const w = p.weights.find(([x]) => x === peer)?.[1] ?? 5, net = !p.no_internet.includes(peer);
        return (
          <div className="lr" key={peer}><Avatar name={name(peer)} /><span>{name(peer)}<small>{pcOf(v, peer)?.name ?? 'Guest'}</small></span>
            <Seg label={`Part for ${name(peer)}`} value={w < 5 ? 2 : w > 5 ? 8 : 5} run={(n) => setPolicy({ weights: [...p.weights.filter(([x]) => x !== peer), [peer, n]] })} list={WEIGHTS.map(([label, value]) => ({ value, label, tip: { 2: 'Gets less than the others when this PC is full.', 5: 'Gets the same as the others.', 8: 'Gets more than the others when this PC is full.' }[value] }))} />
            <Switch title="Internet" on={net} run={() => setPolicy({ no_internet: net ? [...p.no_internet, peer] : p.no_internet.filter((x) => x !== peer) })} tip={`Off: jobs of ${name(peer)} on this PC cannot use the internet.`} /></div>
        );
      })}{!people.length && <p className="soft">Nobody uses this PC yet</p>}</div>
      <Pager {...pager} /><Button className="go" run={shut} tip={TIPS.close}>Done</Button>
    </>
  );
}
export function Disk() {
  const [d, setD] = useState<DiskView | null>(null), min = useApp((v) => v.policy.min_disk_free_mb), [bad, setBad] = useState('');
  useEffect(() => { call('disk_use').then(setD, (e: Error) => setBad(e.message)); }, []);
  const others = d ? d.people.reduce((n, [, , mb]) => n + mb, 0) : 0, used = d ? d.total_mb - d.free_mb : 0;
  return (
    <>
      <Title>Disk</Title>
      {d ? (
        <>
          <div className="bar2" role="img" aria-label={`${disk(used)} of ${disk(d.total_mb)} used, others use ${disk(others)}`}><u style={{ width: `${share(used - others, d.total_mb) * 100}%`, background: 'var(--own)' }} /><u style={{ width: `${share(others, d.total_mb) * 100}%`, background: 'var(--give)' }} /></div>
          <div className="lg"><Key color="own">You {disk(used - others)}</Key><Key color="give">Others {disk(others)}</Key><Key color="track">Free {disk(d.free_mb)} of {disk(d.total_mb)}</Key></div>
          <div className="list">{d.people.slice(0, 4).map(([peer, name, mb]) => <div className="lr" key={peer}><Avatar name={name} /><span>{name}</span><b>{disk(mb)}</b></div>)}<div className="lr"><Icon name="lock" /><span>{SPACE_NAME}{LINUX ? '' : ', all in one file'}</span><b>{disk(d.space_file_mb)}</b></div></div>
          <p className="soft">New jobs wait below {disk(min)} free. {d.cleanable_mb > 0 ? `${disk(d.cleanable_mb)} can be cleaned.` : 'There is nothing to clean.'}</p>
        </>
      ) : <p className="soft">{bad || 'Reading the disk.'}</p>}
      <div className="row"><Button className="go" disabled={!d?.cleanable_mb} run={async () => { const x = await call('clean_disk'); say(`${disk(Math.max(0, x.free_mb - (d?.free_mb ?? 0)))} is free again`); setD(x); }} tip="Deletes old copies and unused parts. Files of running jobs stay.">Clean old files</Button><Close /></div>
    </>
  );
}
const HOUR = 3600;
export function Pause() {
  const n = useApp((v) => lent(v).length), [till, setTill] = useState<'open' | 'hour' | 'morning'>('open');
  const end = (): Time | null => (till === 'open' ? null : till === 'hour' ? now() + HOUR : endOfDay(0) + 1 + 8 * HOUR);
  const pause = async (finish: boolean) => { await call('pause', { finish, until: end() }); shut(); say(finish && n ? 'Paused. Running jobs may end first' : 'Paused. Nobody can use this PC now'); };
  return (
    <>
      <Title>{n ? `${count(n, 'job')} of others ${n === 1 ? 'is' : 'are'} running` : 'Pause sharing'}</Title>
      <div className="pair">
        <Button run={() => pause(true)} tip="No new jobs. Running jobs may end first."><svg viewBox="0 0 100 60" aria-hidden="true"><path d="M8 30h58" stroke="var(--get)" strokeWidth="2.6" strokeLinecap="round" /><path d="M72 30l9 10 15-20" fill="none" stroke="var(--ok)" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" /></svg>Let them finish</Button>
        <Button run={() => pause(false)} tip="Running jobs stop at once. Their changed files are kept, but the work of the last minutes can be lost."><svg viewBox="0 0 100 60" aria-hidden="true"><path d="M8 30h38" stroke="var(--get)" strokeWidth="2.6" strokeLinecap="round" /><rect x="62" y="14" width="32" height="32" rx="7" fill="var(--bad)" /></svg>Stop them now</Button>
      </div>
      <Seg label="How long" value={till} run={setTill} list={[{ value: 'open', label: 'Until I turn it on', tip: 'Stays paused until you share again.' }, { value: 'hour', label: 'For 1 hour', tip: 'Shares again by itself after 1 hour.' }, { value: 'morning', label: 'Until tomorrow 8:00', tip: 'Shares again by itself tomorrow at 8:00.' }]} />
      <Button run={shut} tip={TIPS.cancel}>Cancel</Button>
    </>
  );
}
export function Person({ peer }: { peer: PeerId }) {
  const v = useApp((s) => s), id = useUi((u) => u.group), g = v.groups.find((x) => x.id === groupOf(v, id)?.id && x.members.some((m) => m.peer === peer)) ?? v.groups.find((x) => x.members.some((m) => m.peer === peer)), m = g?.members.find((x) => x.peer === peer), pc = pcOf(v, peer);
  if (!g || !m) return <><Title>Not in this group</Title><Close /></>;
  const me = peer === v.me, gives = me ? giving(v) : !!pc?.offer.sharing, uses = uniq(v.jobs.filter((j) => j.user === peer && active(j)).map((j) => j.sharer_name ?? '')).filter(Boolean), owners = ownersOf(g).length, old = oldEntry(v, m), dead = old && g.members.every((x) => x.removed || x.peer === v.me || oldEntry(v, x));
  const remove = async () => {
    await call('remove_member', { group: g.id, peer });
    shut();
    say(`${m.person} removed`, { undo: async () => { await call('restore_member', { group: g.id, peer }); say(`${m.person} is back`); } });
  };
  return (
    <>
      <svg className="art low" viewBox="-60 -45 120 90" aria-hidden="true"><Face name={m.person} me={me} /></svg><Title>{m.person}{me ? ' (you)' : ''}</Title>
      {old ? <p className="soft">Another PC with the same names joined later, so {m.pc_name} was most likely set up again. This is its old entry, and it does not connect any more. {g.i_am_owner ? 'You can remove it.' : dead ? `You can leave this old group "${g.name}".` : 'The group owner can remove it.'}</p> : <p className="soft">{roleOf(g, m)}, joined {when(m.joined)}. {gives ? `Gives ${m.pc_name}` : `Does not give ${m.pc_name} now`}{uses.length ? `, uses ${and(uses)}` : ''}.</p>}
      {!me && !old && pc && <Why pc={pc} />}{!old && how(pc) && <p className="soft small">{how(pc, true)}</p>}
      {g.i_am_owner && !me && !old && !g.personal && <Switch title="Can approve new PCs" sub="A second owner helps when your PC breaks" on={m.role === 'owner'} run={() => { if (m.role === 'owner' && owners < 2) return say('A group needs one owner'); return call('set_owner', { group: g.id, peer, owner: m.role !== 'owner' }); }} tip="An owner can let new PCs in and remove people." />}
      <div className="row">
        {pc && !old && <Button run={() => open({ d: 'pc', peer })} tip={TIPS.details}>All details</Button>}{!me && !old && giving(v) && <Button run={() => open({ d: 'fair' })} tip={TIPS.fair}>Fair share</Button>}
        {me && <Button run={() => open({ d: 'profile' })} tip={TIPS.profile}>Change names</Button>}
        {dead && !g.i_am_owner && <Button className="no" run={() => open({ d: 'leave', group: g.id })} tip="Leaves only this old group. Your other groups stay.">Leave old group</Button>}
        {g.i_am_owner && !me && <Button className="no" run={remove} tip="Ends access at once. Its private space on the other PCs is deleted, with files, AI sign-ins and results not fetched yet.">Remove</Button>}<Close />
      </div>
    </>
  );
}
export function Removed() {
  const v = useApp((s) => s), id = useUi((u) => u.group), g = groupOf(v, id), list = g ? removedOf(g) : [];
  const { page, ...pager } = usePages(list, 5);
  return (
    <>
      <Title>Removed PCs</Title><p className="soft">They have no access, and their private spaces are deleted. If you bring one back, it starts with an empty space.</p>
      <div className="list">{page.map((m) => <div className="lr" key={m.peer}><span>{m.person}, {m.pc_name}<small>Removed {when(m.removed ?? 0)}</small></span><Button className="go" run={async () => { await call('restore_member', { group: g!.id, peer: m.peer }); say(`${m.person} is back. A new AI sign-in is needed`); if (list.length < 2) shut(); }} tip="Gives access again.">Bring back</Button></div>)}{!list.length && <p className="soft">Nobody was removed.</p>}</div>
      <Pager {...pager} /><Close />
    </>
  );
}
export function GivePass() {
  const v = useApp((s) => s), id = useUi((u) => u.group), g = groupOf(v, id), list = v.pcs.filter((p) => p.peer !== v.me && p.offer.limit.ram_mib > 0 && g?.members.some((m) => m.peer === p.peer && !m.removed)), [pick, setPick] = useState<PeerId | null>(null);
  const pc = list.find((p) => p.peer === pick) ?? list[0], top = Math.max(1, Math.floor((pc?.offer.limit.ram_mib ?? 1024) / 1024)), cpu = Math.max(1, pc?.offer.limit.threads ?? 1);
  const [gb, setGb] = useState(2), [th, setTh] = useState(2), [end, setEnd] = useState<'tonight' | 'sunday' | 'month'>('sunday'), ends = { tonight: endOfDay(0), sunday: nextSunday(), month: endOfDay(30) };
  if (!g || !pc) return <><Title>No PC to pass on</Title><p className="soft">You can pass on a part of a PC that somebody shares with you now.</p><Close /></>;
  const make = async () => {
    const pass = await call('create_pass', { group: g.id, sharer: pc.peer, limit: { threads: Math.min(th, cpu), ram_mib: Math.min(gb, top) * 1024, vram_mib: 0, disk_mib: 5120 }, expires: ends[end] });
    open({ d: 'invite', pass });
  };
  return (
    <>
      <Title>Lend part of your share</Title>
      <svg className="art low" viewBox="0 0 420 100" aria-hidden="true"><path className="dash" d="M112 50h46M262 50h46" stroke="var(--give)" strokeWidth="2.6" strokeDasharray="3 6" strokeLinecap="round" /><g transform="translate(60 50)"><Pc art={artOf(pc.facts)} lit="var(--give)" /></g><g transform="translate(210 50)"><Face name={v.person} me /></g><g transform="translate(360 50)"><Face name="?" /></g></svg>
      <p className="soft">{pc.person} gives you {pc.name}. A guest may use a part of it. It counts as yours, and the guest cannot pass it on.</p>
      {list.length > 1 && <Seg label="Which PC" value={pc.peer} run={setPick} list={list.slice(0, 3).map((p) => ({ value: p.peer, label: p.name, tip: `From ${p.person}.` }))} />}
      <label><span>RAM, up to <b>{Math.min(gb, top)} GB</b></span><Range label="RAM for the guest, GB" tip="The most RAM your guest may use." min={1} max={top} value={gb} text={`${gb} GB`} onChange={setGb} /></label>
      <label><span>CPU, up to <b>{threads(Math.min(th, cpu))}</b></span><Range label="Threads for the guest" tip="The most CPU threads your guest may use." min={1} max={cpu} value={th} text={threads(th)} onChange={setTh} /></label>
      <Seg label="Ends" value={end} run={setEnd} list={[{ value: 'tonight', label: 'Tonight', tip: `Ends ${until(ends.tonight)}.` }, { value: 'sunday', label: 'Sunday', tip: `Ends ${until(ends.sunday)}.` }, { value: 'month', label: '30 days', tip: `Ends ${until(ends.month)}.` }]} />
      <div className="row"><Button className="go" run={make} tip="Shows a code for your guest.">Make pass</Button><Button run={shut} tip={TIPS.cancel}>Cancel</Button></div>
    </>
  );
}
export function PassInfo({ pass: id }: { pass: string }) {
  const p = useApp((v) => v.passes.find((x) => x.pass.id === id));
  if (!p || p.cancelled) return <><Title>This pass has ended</Title><Close /></>;
  const q = p.pass, name = q.guest_name || 'Guest';
  return (
    <>
      <svg className="art low" viewBox="-60 -45 120 90" aria-hidden="true"><Face name={name} /></svg><Title>{name}, through {p.giver}</Title>
      <p>Up to {power(q.limit)} on {p.sharer_name}, until {until(q.expires)}.</p><p className="soft">Uses {power(p.used)} now. Counts as the part of {p.giver}. Cannot be passed on. {daysLeft(q.expires) > 1 ? `${daysLeft(q.expires)} days left.` : ''}</p>
      <div className="row"><Button className="no" run={async () => { await call('cancel_pass', { pass: id }); shut(); say('Pass cancelled. The guest has no access now'); }} tip="The guest loses access at once. Make a new pass to give it again.">Cancel pass</Button><Close /></div>
    </>
  );
}
