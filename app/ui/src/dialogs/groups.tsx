import { useEffect, useRef, useState } from 'react';
import { ApiError, call } from '../api/api';
import type { GroupId, InviteView } from '../api/types';
import { LINK } from '../config';
import { artOf, myPc } from '../lib/model';
import { TIPS } from '../lib/tips';
import { countdown, now } from '../lib/time';
import { Pc, PcPicture } from '../parts/art';
import { Button, copyText, Seg, useClock } from '../parts/controls';
import { Title } from '../parts/DialogFrame';
import { Icon } from '../parts/Icon';
import { attempt, open, say, set, setSettings, shut, useApp, useUi } from '../state/app';
import { groupOf } from '../screens/People';

const spaced = (code: string) => (/^\d{6}$/.test(code) ? `${code.slice(0, 3)} ${code.slice(3)}` : code);
const Two = ({ flip = false, far = false }: { flip?: boolean; far?: boolean }) => (
  <svg className="art low" viewBox="0 0 400 110" aria-hidden="true">
    <g transform="translate(90 55) scale(1.2)"><Pc art={flip ? 'lap' : 'desk'} lit="var(--give)" /></g><path className="dash" d="M165 55h70" stroke="var(--give)" strokeWidth="2.6" strokeDasharray="3 6" strokeLinecap="round" />
    {far && <g fill="var(--solid)" stroke="var(--get)" strokeWidth="2"><circle cx="200" cy="55" r="19" /><path d="M181 55h38M200 36c-11 10-11 28 0 38M200 36c11 10 11 28 0 38" fill="none" /></g>}
    <g transform="translate(310 55) scale(1.2)"><Pc art={flip ? 'desk' : 'lap'} /></g>
  </svg>
);

type Place = 'near' | 'far';
const MEET = 'The two PCs meet over the internet. When no direct way works, locked data passes through a public server, which cannot read it.';
const MEET_TIP = 'The server only sees which addresses talk, and how much. You can turn this off in Settings.';
const turnOn = () => setSettings({ relay: { kind: 'public' } });

/** Shows a code for the same network, or a link for a PC somewhere else. When it was used, the three words appear here by themselves. */
export function Invite({ group, pass }: { group?: GroupId; pass?: InviteView }) {
  const v = useApp((s) => s), g = groupOf(v, group ?? null), [inv, setMade] = useState<InviteView | null>(pass ?? null), t = useClock(1), asked = useRef(false), turned = useRef(false);
  const [place, setPlace] = useState<Place>('near'), [busy, setBusy] = useState(false), far = place === 'far', on = v.settings.relay.kind !== 'off';
  const left = inv ? (far ? inv.link_expires : inv.expires) - t : 0, pair = v.pairs.find((p) => p.state === 'compare' && p.mine_to_approve);
  useEffect(() => { if (pair && !pass) open({ d: 'words', pair: pair.id }); }, [pair, pass]);
  const ask = async () => { if (g) setMade(await call('invite', { group: g.id })); };
  /** A new link, after the first one had no address for other networks. */
  const find = async (first?: () => Promise<unknown>) => { setBusy(true); try { await first?.(); await ask(); } finally { setBusy(false); } };
  useEffect(() => {
    if (pass || asked.current || !g) return;
    asked.current = true;
    const old = v.invite && !v.invite.for_pass ? v.invite : null;
    if (old && old.expires > now() + 30) setMade(old);
    // The code has ended, but a link that was sent still works. A new code would end it.
    else if (old?.everywhere && old.link_expires > now() + 30) { setMade(old); setPlace('far'); }
    else void attempt(ask);
  });
  if (!g && !pass) return <NewGroup />;
  const late = !!inv && left <= 0, ready = !!inv && !late && (!far || inv.everywhere) && !busy;
  const again = async () => { await call('cancel_invite'); open({ d: 'givePass' }); };
  return (
    <>
      <Title>{pass ? 'Invite your guest' : 'Add a PC'}</Title>
      <Seg label="Where is the other PC?" value={place} run={(p: Place) => { setPlace(p); if (p === 'far' && on && inv && !inv.everywhere && !pass) return find(); }} list={[{ value: 'near', label: 'Same Wi-Fi', tip: 'Both PCs are in the same network, by Wi-Fi or cable.' }, { value: 'far', label: 'Somewhere else', tip: 'The other PC is in another house, office or country.' }]} />
      <Two far={far} />
      <div className="way2">
        {!far ? (
          <>
            <p className="soft">{pass ? 'Your guest types this code' : 'Type this code on the other PC'}</p>
            <p className={`big ${late ? 'late' : ''}`} aria-live="polite">{inv && !busy ? (late ? 'Too late' : spaced(inv.code)) : '... ...'}</p>
            <p className="soft">{inv && !busy ? (late ? 'This code has ended' : `Works once, for ${countdown(left)} more. ${pass ? 'It gives only this pass' : 'Then check the 3 words'}`) : 'Making a code'}</p>
          </>
        ) : busy ? <p className="soft" role="status">Looking for a way over the internet. This takes a few seconds.</p>
          : !on ? <><p>{MEET}</p><p className="soft">It stays off until you turn it on. The other PC needs it too.</p></>
            : !inv ? <p className="soft">Making a link</p>
              : !inv.everywhere ? (pass ? <><p>This link was made before “Over the internet” was ready.</p><p className="soft">Make the pass again, then the link works from everywhere.</p></>
                : <><p role="alert" className="bad">No server on the internet answered</p><p className="soft">Check the internet of this PC, then try again. The code for the same Wi-Fi still works.</p></>)
                : late ? <p className="soft">This link has ended. {pass ? 'Make the pass again' : 'Make a new one'}.</p> : (
                  <>
                    <p>Send this link to the other person. They open it and click Connect.</p>
                    <input className="code long" type="text" readOnly value={inv.link} aria-label="Invite link" onFocus={(e) => e.target.select()} />
                    <p className="soft">Works once, for {countdown(left)} more. {pass ? 'It gives only this pass' : 'Then check the 3 words'}</p>
                  </>
                )}
      </div>
      <div className="row">
        {far && (!on || (busy && turned.current)) ? <Button key="on" className="go" disabled={busy} run={() => { turned.current = true; return pass ? turnOn() : find(turnOn); }} tip={MEET_TIP}>Turn on “Over the internet”</Button>
          : (far && inv && !inv.everywhere) || (pass && late) ? (pass ? <Button key="pass" className="go" run={again} tip="Ends this code and opens the window for a guest pass again.">Make the pass again</Button> : <Button key="try" className="go" disabled={busy} run={() => find()} tip="Looks for a server again and makes a new link.">Try again</Button>)
            : late ? <Button key="new" className="go" run={ask} tip={far ? 'Makes a new link for one hour.' : 'Makes a new code for 10 minutes. A link sent before stops working.'}>{far ? 'New link' : 'New code'}</Button>
              : far && ready ? <Button key="copy" className="go" autoFocus={turned.current} run={async () => { await copyText(inv.link); say('Link copied. Send it only to this person'); }} tip="Copies the link. Send it only to this person.">Copy link</Button>
                : null}
        <Button className={far || late ? '' : 'go'} run={shut} tip="Closes this window. The code and the link go on working.">Done</Button>
        {ready && <Button className="no" run={async () => { await call('cancel_invite'); shut(); say('The code and the link no longer work'); }} tip="The code and the link stop working at once.">{far ? 'Cancel link' : 'Cancel code'}</Button>}
      </div>
    </>
  );
}

/** A link only fills the field. Nothing happens before a click on Connect. */
export function Join({ text = '' }: { text?: string }) {
  const [code, setCode] = useState(text), [error, setError] = useState(''), [away, setAway] = useState(false), [shake, setShake] = useState(0), field = useRef<HTMLInputElement>(null), on = useApp((v) => v.settings.relay.kind !== 'off');
  useEffect(() => { setCode(text); setError(''); setAway(false); field.current?.focus(); }, [text]);
  const isLink = code.trim().toLowerCase().startsWith(LINK), digits = code.replace(/\D/g, '');
  const go = async (reach = on) => {
    if (!isLink && digits.length !== 6) { setError('The code has 6 numbers. Or paste the whole link'); setShake((n) => n + 1); return field.current?.focus(); }
    try {
      const pair = await call('join', { code_or_link: isLink ? code.trim() : digits });
      open({ d: 'words', pair: pair.id });
    } catch (e) {
      // Not in this network, and this PC does not look outside of it: one click helps.
      const outside = isLink && !reach && e instanceof ApiError && e.why.code === 'not_reachable';
      setAway(outside); setError(outside ? 'The other PC is not in your network' : e instanceof Error ? e.message : String(e));
      setShake((n) => n + 1);
      field.current?.focus();
    }
  };
  return (
    <>
      <Title>{isLink ? 'Connect with a link' : 'Type the code'}</Title><Two far={away} />
      <label>{text ? 'From the link you opened' : 'From the other PC, a code or a link'}
        <input key={shake} ref={field} autoFocus className={`code ${error ? 'bad shake' : ''} ${isLink ? 'long' : ''}`} type="text" inputMode={isLink ? 'text' : 'numeric'} placeholder="000 000" autoComplete="off" spellCheck={false} value={code} aria-describedby="cer"
          onChange={(e) => { setCode(e.target.value); setError(''); setAway(false); }} onKeyDown={(e) => { if (e.key === 'Enter' && !away) void attempt(() => go()); }} /></label>
      <p id="cer" role={error ? 'alert' : undefined} className={error ? 'bad' : 'soft'}>{error || (text ? 'Connect only if you know who sent this link' : '5 tries, then a new code is needed')}</p>
      {away && <p>{MEET}</p>}
      <div className="row">{away ? <Button key="on" className="go" run={async () => { await turnOn(); await go(true); }} tip={`Turns on “Over the internet” on this PC and connects. ${MEET_TIP}`}>Turn on and connect</Button> : <Button key="go" className="go" run={() => go()} tip="Connects to the other PC. Then both screens show 3 words.">Connect</Button>}<Button run={shut} tip={TIPS.cancel}>Cancel</Button></div>
    </>
  );
}

export function Words({ pair: id }: { pair: string }) {
  const p = useApp((v) => v.pairs.find((x) => x.id === id)), seen = useRef(false);
  const state = p?.state, refused = typeof state === 'object' ? state.refused : null;
  useEffect(() => {
    if (p) seen.current = true;
    if (state === 'approved' || (!p && seen.current)) { shut(); if (state === 'approved') say(p?.mine_to_approve ? `${p.person || 'The new PC'} joined` : 'Connected'); }
  }, [p, state]);
  if (!p) return <><Title>Connecting</Title><p className="soft">Looking for the other PC.</p><Button run={shut} tip={TIPS.close}>Close</Button></>;
  if (refused !== null) return <><Title>Not connected</Title><p>{refused || 'The other PC refused.'}</p><p className="soft">Ask for a new code and try again.</p><div className="row"><Button className="go" run={() => open({ d: 'join' })} tip={TIPS.join}>Type a code</Button><Button run={shut} tip={TIPS.close}>Close</Button></div></>;
  const screen = (x: number, name: string) => (
    <g transform={`translate(${x} 0)`}><rect x="-85" y="12" width="170" height="112" rx="10" fill="var(--field)" stroke="var(--ink)" strokeWidth="1.7" /><path d="M-108 134H108" stroke="var(--ink)" strokeWidth="2" strokeLinecap="round" />
      {p.words.map((w, i) => <text key={i} y={48 + i * 28} fontSize="21" textAnchor="middle" fill="var(--ink)">{w}</text>)}<text y="158" fontSize="15" fill="var(--soft)" textAnchor="middle">{name}</text></g>
  );
  const no = async () => { await call('approve_pair', { pair: id, yes: false }); shut(); say('Refused. The code no longer works'); };
  if (state === 'connecting') return <><Title>Connecting</Title><Two /><p className="soft">Looking for the other PC. Keep it on.</p><Button run={no} tip="Stops connecting.">Cancel</Button></>;
  return (
    <>
      <Title>Same words on both?</Title>
      <svg className="art" viewBox="0 0 520 168" role="img" aria-label={`The words are ${p.words.join(', ')}`}>{screen(130, 'This PC')}{screen(390, p.pc_name || 'New PC')}</svg>
      <p className="soft">{p.mine_to_approve ? `${p.person || 'Someone'} wants to join with ${p.pc_name || 'a PC'}. Compare the words by phone or side by side.` : 'Read these words to the group owner. The owner lets you in.'}</p>
      <div className="row">
        {p.mine_to_approve ? <Button className="go" run={async () => { await call('approve_pair', { pair: id, yes: true }); shut(); say(`${p.person || 'The new PC'} joined`); }} tip="Lets this PC into the group. You do this once.">Yes, let it in</Button> : <Button className="go" run={shut} tip="Closes this window. You get a message when the owner lets you in.">They are the same</Button>}
        <Button className="no" run={no} tip="The other PC is not let in, and the code stops working.">{p.mine_to_approve ? 'No, refuse' : 'They are different'}</Button>
      </div>
    </>
  );
}

export function NewGroup() {
  const [name, setName] = useState(''), [personal, setPersonal] = useState(false);
  const make = async () => {
    const made = await call('create_group', { name: personal ? 'My PCs' : name.trim(), personal });
    set({ group: made.id });
    open({ d: 'recoveryShown', code: made.recovery_code, group: made.id });
  };
  return (
    <>
      <Title>New group</Title>
      <div className="pair">
        <Button run={() => setPersonal(false)} aria-pressed={!personal} tip="Other people join. You set how much they may use."><PcPicture art="tower" lit="var(--give)" box="-50 -45 100 90" />A team<span className="soft">People you trust</span></Button>
        <Button run={() => setPersonal(true)} aria-pressed={personal} tip="Only for your own PCs."><PcPicture art="lap" box="-50 -45 100 90" />My PCs<span className="soft">Only your own</span></Button>
      </div>
      {!personal && <label>Name of the group<input type="text" value={name} maxLength={40} autoFocus onChange={(e) => setName(e.target.value)} placeholder="Our team" /></label>}
      <div className="row"><Button className="go" disabled={!personal && !name.trim()} run={make} tip="Makes the group. You are its owner.">Make the group</Button><Button run={shut} tip={TIPS.cancel}>Cancel</Button></div>
    </>
  );
}
export function RecoveryShown({ code, group }: { code: string; group: GroupId }) {
  const [sure, setSure] = useState(false);
  return (
    <>
      <Title>Write this code on paper</Title><p className="big code2">{code}</p>
      <p className="soft">It is shown only now. If your PC breaks, this code lets you manage the group again. Anyone with it can take over the group.</p>
      <label className="tick"><input type="checkbox" checked={sure} onChange={(e) => setSure(e.target.checked)} />I have written it down</label>
      <div className="row"><Button className="go" disabled={!sure} run={() => open({ d: 'invite', group })} tip="Goes on to the code for the next PC.">Add a PC</Button><Button disabled={!sure} run={shut} tip={TIPS.close}>Later</Button><Button run={async () => { await copyText(code); say('Copied. Keep it safe'); }} tip="Copies the code, for example to print it.">Copy</Button></div>
    </>
  );
}
export function Recovery() {
  const v = useApp((s) => s), [group, setGroup] = useState(groupOf(v, null)?.id ?? ''), [code, setCode] = useState('');
  return (
    <>
      <Title>If the owner's PC breaks</Title><p className="soft">The recovery code was shown once, when the group was made. Type it here to become an owner of the group.</p>
      {v.groups.length > 1 && <Seg label="Group" value={group} run={setGroup} list={v.groups.slice(0, 3).map((g) => ({ value: g.id, label: g.name, tip: 'The group of this code.' }))} />}
      <label>Recovery code<input type="text" className="mono" value={code} autoComplete="off" spellCheck={false} onChange={(e) => setCode(e.target.value.toUpperCase())} placeholder="K7QM 2VXD ..." /></label>
      <div className="row"><Button className="go" disabled={code.replace(/[^0-9A-Z]/g, '').length < 8} run={async () => { await call('use_recovery', { group, code: code.trim() }); shut(); say('You are an owner of the group now'); }} tip="Makes you an owner of this group.">Use the code</Button><Button run={shut} tip={TIPS.cancel}>Close</Button></div>
    </>
  );
}
export function Groups() {
  const v = useApp((s) => s), id = useUi((u) => u.group), now_ = groupOf(v, id);
  return (
    <>
      <Title>Your groups</Title>
      <div className="pair four">
        {v.groups.slice(0, 6).map((g) => <Button key={g.id} aria-pressed={g === now_} run={() => { set({ group: g.id }); shut(); }} tip={g.personal ? 'Only your own PCs.' : 'People who trust each other, and their PCs.'}><PcPicture art={g.personal ? artOf(myPc(v)?.facts) : 'tower'} box="-50 -45 100 90" />{g.name}</Button>)}
        <Button run={() => open({ d: 'newGroup' })} tip="Makes a group with you as its owner."><Icon name="team" />New group</Button><Button run={() => open({ d: 'join' })} tip={TIPS.join}><Icon name="lock" />I have a code</Button>
      </div>
      <div className="row">{now_ && <Button className="no" run={() => open({ d: 'leave', group: now_.id })} tip="You and this group can no longer use each other's PCs.">Leave {now_.name}</Button>}<Button run={shut} tip={TIPS.close}>Close</Button></div>
    </>
  );
}
export function Leave({ group }: { group: GroupId }) {
  const g = useApp((v) => v.groups.find((x) => x.id === group));
  return (
    <>
      <Title>Leave {g?.name ?? 'the group'}?</Title><p>You can no longer use the PCs of this group, and they cannot use yours.</p><p className="soft">Your AI sign-ins on their PCs are wiped. To come back you need a new code.</p>
      <div className="row"><Button className="no" run={async () => { await call('leave_group', { group }); set({ group: null }); shut(); say('You left the group'); }} tip="Leaves the group at once.">Leave</Button><Button className="go" run={shut} tip={TIPS.cancel}>Stay</Button></div>
    </>
  );
}
export function Profile() {
  const v = useApp((s) => ({ person: s.person, pc: s.pc_name })), [person, setPerson] = useState(v.person), [pc, setPc] = useState(v.pc);
  return (
    <>
      <Title>What others see</Title>
      <label>Your name<input type="text" value={person} maxLength={40} autoFocus onChange={(e) => setPerson(e.target.value)} /></label><label>Name of this PC<input type="text" value={pc} maxLength={40} onChange={(e) => setPc(e.target.value)} /></label>
      <div className="row"><Button className="go" disabled={!person.trim() || !pc.trim()} run={async () => { await call('set_profile', { person: person.trim(), pc_name: pc.trim() }); shut(); say('Names saved'); }} tip="Saves both names. Your group sees them.">Save</Button><Button run={shut} tip={TIPS.cancel}>Cancel</Button></div>
    </>
  );
}
