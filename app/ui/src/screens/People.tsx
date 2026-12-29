import { useRef } from 'react';
import type { GroupView, Member, PairView, PassView, StateView } from '../api/types';
import { active, and, artOf, giving, oldEntry, pcOf, uniq } from '../lib/model';
import { how as linked, howLong, whyOff } from '../lib/far';
import { TIPS } from '../lib/tips';
import { power, ram, share } from '../lib/units';
import { now, until, when } from '../lib/time';
import { Avatar, PcPicture } from '../parts/art';
import { Button, Pager, usePages } from '../parts/controls';
import { Icon } from '../parts/Icon';
import { open, useApp, useMetric, useUi } from '../state/app';

/** Removed not long ago: their files are still there, so they can come back. */
export const removedOf = (g: GroupView) => g.members.filter((m) => m.removed && m.removed > now() - 7 * 86400);
const joinedAt = (v: StateView, g: GroupView) => g.members.find((m) => m.peer === v.me)?.joined ?? 0;
/** The chosen group, else the one joined last: an old group must not hide the one in use. */
export const groupOf = (v: StateView, id: string | null): GroupView | undefined => v.groups.find((g) => g.id === id) ?? v.groups.filter((g) => !g.personal).sort((a, b) => joinedAt(v, b) - joinedAt(v, a))[0] ?? v.groups[0];
export const ownersOf = (g: GroupView) => g.members.filter((m) => m.role === 'owner' && !m.removed);
/** "Group owner" for the first one, "Second owner" for the others. */
export function roleOf(g: GroupView, m: Member): string {
  if (m.role !== 'owner') return 'Member';
  const first = ownersOf(g).sort((a, b) => a.joined - b.joined)[0];
  return first?.peer === m.peer ? 'Group owner' : 'Second owner';
}
function Use({ peer, all, others }: { peer: string; all: number; others: number }) {
  const own = useMetric(peer, (m) => (m ? Math.round(share(m.ram_used_mib - m.ram_shared_mib, all) * 100) : 0)), more = Math.round(share(others, all) * 100);
  return <span className="st3" role="img" aria-label={`RAM: the owner uses ${own} %, others ${more} %`}><u style={{ width: `${own}%`, background: 'var(--own)' }} /><u style={{ width: `${more}%`, background: 'var(--give)' }} /></span>;
}
function MemberCard({ g, m }: { g: GroupView; m: Member }) {
  const v = useApp((s) => s), me = m.peer === v.me, pc = pcOf(v, m.peer), off = !me && !pc?.online, old = oldEntry(v, m);
  const gives = me ? giving(v) : !!pc?.online && pc.offer.sharing;
  const users = uniq((pc?.jobs ?? []).filter((j) => j.user !== m.peer && !['waiting', 'done', 'failed', 'stopped'].includes(j.state.state)).map((j) => (j.user === v.me ? 'you' : j.person || 'a guest')));
  const from = uniq([...v.jobs.filter((j) => j.user === m.peer && active(j)).map((j) => j.sharer_name ?? ''), ...v.pcs.filter((p) => p.jobs.some((j) => j.user === m.peer && !['waiting', 'done', 'failed', 'stopped'].includes(j.state.state))).map((p) => p.name)]).filter(Boolean);
  const word = old ? 'Old entry' : off ? 'Off' : gives && from.length ? 'Gives and uses' : gives ? 'Gives' : from.length ? 'Uses' : 'Not sharing', f = pc?.facts;
  const why = pc?.offer.why_not, how = why && !/not sharing/i.test(why) ? why : me ? 'Turn on Give power to share it' : `To use it, turn on Give power on ${m.pc_name}`;
  return (
    <Button className="card pc" run={() => open({ d: 'person', peer: m.peer })} tip={off ? `${(!old && whyOff(pc)?.long) || ''} ${TIPS.person}`.trim() : `${gives ? '' : `${how}. `}${pc?.link ? `${howLong(pc)} ` : ''}${TIPS.person}`}>
      <span className="hd"><Avatar name={m.person} me={me} /><span className="who"><b className="h2">{m.person}{me ? ' (you)' : ''}</b><small>{roleOf(g, m)}</small></span><span className={`badge ${off ? 'x' : gives ? 'w' : ''}`}>{word}</span></span>
      <PcPicture className="dv0" art={artOf(f)} lit={gives ? 'var(--give)' : 'var(--get)'} off={off} />
      <span className="ft">
        <span className="way"><b className="pcname">{m.pc_name}</b>{!old && linked(pc) && <small>{linked(pc, true)}</small>}</span>
            <small>{f ? `${f.cores} cores, ${f.threads} threads, ${ram(f.ram_mib)} RAM${f.vram_mib ? `, ${ram(f.vram_mib)} VRAM` : ''}` : 'Not seen yet'}</small>
            <small>{old ? 'This PC was set up again' : off ? [whyOff(pc)?.short, pc?.last_seen ? `last seen ${when(pc.last_seen)}` : ''].filter(Boolean).join(', ').replace(/^l/, 'L') || 'Not connected' : gives && pc ? `Free now: ${pc.offer.free.threads} threads, ${ram(pc.offer.free.ram_mib)} RAM` : how}</small>
            <small className="wh"><i style={{ background: `var(--${users.length ? 'give' : from.length ? 'get' : 'track'})` }} aria-hidden="true" />{users.length ? `Used by ${and(users)}` : from.length ? `Uses ${and(from)}` : old ? 'It is in your list a second time' : gives ? 'Nobody uses it now' : 'Uses nothing now'}</small>
            {f && <Use peer={m.peer} all={f.ram_mib} others={(pc?.jobs ?? []).filter((j) => j.user !== m.peer).reduce((n, j) => n + j.power.ram_mib, 0)} />}
      </span>
    </Button>
  );
}
const PassCard = ({ p }: { p: PassView }) => (
  <Button className="card pc" run={() => open({ d: 'passInfo', pass: p.pass.id })} tip={TIPS.passInfo}>
    <span className="hd"><Avatar name={p.pass.guest_name || 'Guest'} /><span className="who"><b className="h2">{p.pass.guest_name || 'Code not used yet'}</b><small>Guest of {p.giver}</small></span><span className="badge">Pass</span></span>
    <svg className="dv0" viewBox="-60 -40 120 80" aria-hidden="true"><path d="M-50 0h100" stroke="var(--get)" strokeWidth="2" strokeDasharray="3 5" /><circle cx="-50" r="6" fill="var(--give)" /><path d="M-10 -9h20v18h-20z" fill="var(--solid)" stroke="var(--ink)" /><circle cx="50" r="6" fill="var(--get)" /></svg>
    <span className="ft">Up to {power(p.pass.limit)} on {p.sharer_name}<small>Ends {until(p.pass.expires)}</small></span>
  </Button>
);
const AskCard = ({ p }: { p: PairView }) => (
  <Button className="card pc ask" run={() => open({ d: 'words', pair: p.id })} tip={TIPS.request}>
    <span className="hd"><b className="h2">New PC</b><span className="badge w">Waits</span></span><PcPicture className="dv0" art="lap" lit="var(--give)" />
    <span className="ft">{p.person || 'Someone'}, {p.pc_name || 'a PC'}, wants to join<small>{p.mine_to_approve ? 'Click to check its 3 words' : 'The group owner decides'}</small></span>
  </Button>
);
export function People() {
  const v = useApp((s) => s), id = useUi((u) => u.group), g = groupOf(v, id), box = useRef<HTMLDivElement>(null);
  const cells = g ? [
    ...v.pairs.filter((p) => p.state === 'compare' && p.mine_to_approve).map((p) => <AskCard key={p.id} p={p} />),
    ...g.members.filter((m) => !m.removed).map((m) => <MemberCard key={m.peer} g={g} m={m} />),
    ...v.passes.filter((p) => p.pass.group === g.id && !p.cancelled && p.pass.expires > now()).map((p) => <PassCard key={p.pass.id} p={p} />),
    ...(g.i_am_owner ? [<Button key="add" className="card pc dash" run={() => open({ d: 'invite', group: g.id })} tip={TIPS.invite}><Icon name="plus" /><span>Add a PC</span><small>With a code or a link</small></Button>] : []),
  ] : [];
  const { page, ...pager } = usePages(cells, 6);
  if (!g) {
    return (
      <div className="body"><section className="card middle"><Icon name="team" className="huge" /><p>You are in no group yet. A group is PCs that trust each other.</p>
        <div className="row"><Button className="go" run={() => open({ d: 'newGroup' })} tip="Makes a group with you as its owner.">Make a group</Button><Button run={() => open({ d: 'join' })} tip={TIPS.join}>I have a code</Button></div></section></div>
    );
  }
  return <div className="paged" ref={box}><div className="body grid">{page}</div><Pager {...pager} /></div>;
}
