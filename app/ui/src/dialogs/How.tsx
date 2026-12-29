import { useState, type ReactNode } from 'react';
import { TIPS } from '../lib/tips';
import { Face, Pc, type ArtName } from '../parts/art';
import { Button, Seg } from '../parts/controls';
import { Title } from '../parts/DialogFrame';
import { Moving } from '../parts/Moving';
import { shut } from '../state/app';

const Wire = ({ d, paint, dim = false, w = 4, moves = true }: { d: string; paint: string; dim?: boolean; w?: number; moves?: boolean }) => (
  <g className="fade" opacity={dim ? 0.13 : 1}><path d={d} fill="none" stroke={paint} strokeWidth={w * 3} opacity=".15" strokeLinecap="round" /><path d={d} fill="none" stroke={paint} strokeWidth={w} strokeLinecap="round" />{moves && !dim && <Moving d={d} length={160} />}</g>
);
const Label = ({ x, y, w, a, b, dim = false }: { x: number; y: number; w: number; a: string; b?: string; dim?: boolean }) => (
  <g className="fade" transform={`translate(${x} ${y})`} opacity={dim ? 0.13 : 1}><rect x={-w / 2} y={b ? -24 : -19} width={w} height={b ? 48 : 38} rx="10" fill="var(--solid)" stroke="var(--edge)" /><text textAnchor="middle" y={b ? -4 : 6} fontSize="16" fill="var(--ink)">{a}</text>{b && <text textAnchor="middle" y="15" fontSize="14.5" className="n" fill="var(--soft)">{b}</text>}</g>
);
const Head = ({ x, color, children }: { x: number; color: string; children: string }) => <g><circle cx={x} cy="16" r="6" fill={`var(--${color})`} /><text x={x + 14} y="22" fontSize="18" fill="var(--ink)">{children}</text></g>;
const Paint = ({ from, to }: { from: number; to: number }) => <defs><linearGradient id="gHow" gradientUnits="userSpaceOnUse" x1={from} y1="0" x2={to} y2="0"><stop stopColor="var(--give)" /><stop offset="1" stopColor="var(--get2)" /></linearGradient></defs>;

/* ---------- the way of one job, 5 pictures ---------- */
const STEPS: [string, string, string][] = [
  ['You type on your laptop', 'Your laptop only shows the window. It stays fast.', 'a'],
  ['Claude runs on Studio PC', 'In your own private space there.', 'ab'],
  ["The thinking happens in Claude's cloud", 'With your own Claude account. No other PC is needed for that.', 'bc'],
  ['Studio PC does the heavy work', 'Tests, builds and servers use its CPU and RAM.', 'b'],
  ['Changed files come back', 'Your laptop has the finished work.', 'ab'],
];
function Way({ i }: { i: number }) {
  const lit = STEPS[i]?.[2] ?? '', see = (n: string) => (lit.includes(n) ? 1 : 0.28), d = 'M362 150C290 158 220 158 152 150';
  const pc = (x: number, n: string, name: string, art: ArtName, color: string) => <g className="fade" opacity={see(n)}><circle cx={x} cy="148" r="62" fill={lit.includes(n) ? 'url(#halo)' : 'var(--field)'} /><g transform={`translate(${x} 148) scale(1.15)`}><Pc art={art} lit={`var(--${color})`} /></g><text x={x} y="222" textAnchor="middle" fontSize="14.5" fill="var(--ink)">{name}</text></g>;
  return (
    <svg className="art tall" viewBox="0 0 520 236" role="img" aria-label={STEPS[i]?.[0]}>
      {(i === 1 || i === 3) && <Wire d={d} paint="var(--give)" w={2.5} />}{i === 2 && <Wire d="M404 92C385 72 350 66 300 62" paint="var(--get)" w={2.5} />}{i === 4 && <Wire d={d} paint="var(--ok)" w={2.5} />}
      {pc(95, 'a', 'Your laptop uses', 'lap', 'get')}{pc(425, 'b', 'Studio PC gives', 'tower', 'give')}
      <g className="fade" opacity={see('c')}><path d="M225 82a20 20 0 012-39 29 29 0 0155-5 23 23 0 019 44z" fill="var(--field)" stroke="var(--ink)" strokeWidth="1.7" /><text x="257" y="68" textAnchor="middle" fontSize="14" fill="var(--ink)">Claude</text></g>
      {i === 3 && <circle className="pulse" cx="425" cy="148" r="62" fill="none" stroke="url(#gGive)" strokeWidth="5" strokeDasharray="250 140" strokeLinecap="round" />}
    </svg>
  );
}
/* ---------- many to many ---------- */
type Who = 'all' | 'omar' | 'sana' | 'hana';
const MANY: Record<Who, [string, string]> = {
  all: ['Everyone', 'Omar uses two PCs at the same time. Office PC works for two people at the same time.'], omar: ['Omar', 'Omar has 2 jobs. Each one went to the PC with the most room for it.'],
  sana: ['Sana', 'Sana gives Office PC and uses Studio PC. One person can do both.'], hana: ['Hana', 'Hana uses a part of Office PC. Nobody sees the work of another person.'],
};
const LINKS: { who: Who; d: string; end: number; x: number; y: number; a: string; b: string }[] = [
  { who: 'omar', d: 'M330 76C480 76 540 78 690 78', end: 78, x: 456, y: 77, a: 'AI agent', b: '2 threads, 3 GB RAM' }, { who: 'omar', d: 'M330 201C480 201 540 102 690 102', end: 102, x: 430, y: 189, a: 'Tests', b: '4 threads, 5 GB RAM' },
  { who: 'sana', d: 'M330 229C480 229 540 215 690 215', end: 215, x: 602, y: 216, a: 'Render', b: '6 threads, 8 GB RAM' }, { who: 'hana', d: 'M330 104C480 104 540 340 690 340', end: 340, x: 581, y: 295, a: 'AI agent', b: '2 threads, 2 GB RAM' },
];
function Many({ who }: { who: Who }) {
  const dim = (w: Who) => who !== 'all' && who !== w;
  const pc = (y: number, name: string, sub: string, art: ArtName, off = false) => <g transform={`translate(88 ${y})`} opacity={off ? 0.6 : 1}><circle r="44" fill="var(--field)" stroke={off ? 'var(--own)' : 'var(--give)'} strokeWidth="3" /><g transform="scale(.68)"><Pc art={art} lit="var(--give)" off={off} /></g><text x="60" y="-3" fontSize="18" fill="var(--ink)">{name}</text><text x="60" y="19" fontSize="15" className="n" fill="var(--soft)">{sub}</text></g>;
  const person = (y: number, w: Who, name: string, sub: string) => <g className="fade" transform={`translate(760 ${y})`} opacity={dim(w) ? 0.13 : 1}><g transform="scale(.75)"><Face name={name} /></g><text x="46" y="-3" fontSize="18" fill="var(--ink)">{name}</text><text x="46" y="19" fontSize="15" className="n" fill="var(--soft)">{sub}</text></g>;
  return (
    <svg className="art tall" viewBox="0 0 960 400" role="img" aria-label="Three PCs give power to three people at the same time"><Paint from={330} to={690} /><Head x={40} color="give">Give power</Head><Head x={748} color="get">Use power</Head>
      {LINKS.map((l) => <g key={l.d}><Wire d={l.d} paint="url(#gHow)" dim={dim(l.who)} /><path className="fade" opacity={dim(l.who) ? 0.13 : 1} d={`M688 ${l.end - 9}l14 9-14 9z`} fill="var(--get2)" /></g>)}{LINKS.map((l) => <Label key={l.d} x={l.x} y={l.y} w={164} a={l.a} b={l.b} dim={dim(l.who)} />)}
      {pc(90, 'Office PC', 'Sana, 3 GB RAM free', 'desk')}{pc(215, 'Studio PC', 'Bilal, 7 GB RAM free', 'tower')}{pc(340, "Hana's laptop", 'gives nothing', 'lap', true)}{person(90, 'omar', 'Omar', 'uses 2 PCs')}{person(215, 'sana', 'Sana', 'gives and uses')}{person(340, 'hana', 'Hana', 'uses 1 PC')}</svg>
  );
}
/* ---------- chain: a pass for a guest ---------- */
const CHAIN: [string, string][] = [
  ['Sana gives', 'Sana lets Omar use up to 8 GB RAM of Office PC.'], ['Omar makes a pass', 'Omar gives Zain a pass for 2 GB RAM, until Sunday.'], ['Zain connects', 'Zain connects straight to Office PC. It counts as a part of the 8 GB of Omar.'],
  ['Omar goes off', 'The laptop of Omar is off. Zain can still work.'], ['Sana removes Omar', 'The pass of Zain stops at the same moment.'],
];
function Chain({ i }: { i: number }) {
  const pass = i >= 1 && i <= 3, link = i === 2 || i === 3, person = (y: number, name: string, sub: string, op: number, more?: ReactNode) => <g className="fade" transform={`translate(700 ${y})`} opacity={op}><g transform="scale(.75)"><Face name={name} /></g><text x="48" y="-4" fontSize="19" fill="var(--ink)">{name}</text><text x="48" y="18" fontSize="16" className="n" fill="var(--soft)">{sub}</text>{more}</g>;
  return (
    <svg className="art tall" viewBox="0 0 960 400" role="img" aria-label="Sana gives power to Omar, Omar gives Zain a pass, Zain connects directly to the PC of Sana"><Paint from={250} to={640} /><Head x={60} color="give">Gives power</Head><Head x={650} color="get">Use power</Head>
      <Wire d="M250 150C400 150 470 100 640 100" paint="url(#gHow)" dim={i === 4} moves={i < 3} w={5} /><Label x={440} y={128} w={160} a="up to 8 GB RAM" dim={i === 4} />
      {link && <><Wire d="M250 230C400 230 470 330 640 330" paint="url(#gHow)" w={5} /><Label x={440} y={278} w={184} a="direct, up to 2 GB RAM" /></>}
      <g transform="translate(150 190)"><circle r="82" fill="var(--field)" stroke="var(--give)" strokeWidth="4" /><g transform="scale(1.25)"><Pc art="desk" lit="var(--give)" /></g><text textAnchor="middle" y="112" fontSize="19" fill="var(--ink)">Office PC</text><text textAnchor="middle" y="134" fontSize="16" className="n" fill="var(--soft)">Sana</text></g>
      {person(100, 'Omar', i === 3 ? 'laptop is off' : i === 4 ? 'removed' : 'may use 8 GB RAM', i === 4 ? 0.3 : i === 3 ? 0.5 : 1, <g transform="translate(48 30)"><rect width="170" height="9" rx="4.5" fill="var(--track)" /><rect width="75" height="9" rx="4.5" fill="var(--get)" />{link && <rect x="77" width="42" height="9" rx="2" fill="var(--give)" />}</g>)}
      {pass && <><path d="M700 142V288" stroke="var(--give)" strokeWidth="2.5" strokeDasharray="4 6" /><g transform="translate(700 214)"><rect x="-68" y="-19" width="136" height="38" rx="10" fill="var(--solid)" stroke="var(--give)" /><text textAnchor="middle" y="6" fontSize="16" fill="var(--ink)">Pass, 2 GB</text></g></>}
      {person(330, 'Zain', i === 4 ? 'no access any more' : 'guest, cannot pass it on', pass ? 1 : 0.25)}</svg>
  );
}
/* ---------- an open Claude session ---------- */
const CLAUDE: [string, string][] = [
  ['Sana installs', 'Sana chooses Give power and gets a code.'], ['Omar joins', 'Omar chooses Get power and types the code. Sana approves once.'], ['Claude is open', 'Omar already has Claude open. Tests make this laptop slow.'],
  ['App tells Claude', 'The app asks once, then tells the open chat about Office PC.'], ['Work moves', 'Claude runs the tests. The app sends them to Office PC.'], ['Result back', 'The result is back in the same chat. The laptop stays free.'],
];
const LEFT: [number, string, string?][] = [[0, 'Shares 10 threads, 8 GB RAM'], [0, 'Code 482 917'], [1, "Omar's laptop approved", 'ok'], [1, 'Private space ready'], [4, 'Files copied'], [4, 'npm test is running'], [5, 'Finished, 5 GB RAM free again', 'ok']];
const RIGHT: [number, string, string?][] = [[2, '> check the checkout page'], [2, 'Claude: I run the tests.'], [2, 'npm test on this laptop, slow', 'slow'], [3, 'Office PC: 8 threads, 5 GB RAM free', 'info'], [4, 'npm test on Office PC', 'ok'], [5, '140 passed', 'ok'], [5, 'Claude: All good, page is ready.']];
function Session({ i }: { i: number }) {
  const side = (name: string, does: string, color: string, art: ArtName, cpu: number, lines: typeof LEFT) => (
    <div className="card"><div className="hd"><svg className="av" viewBox="-50 -45 100 90" aria-hidden="true"><Pc art={art} lit={`var(--${color})`} /></svg><span className="who"><b className="h2">{name}</b><small className={`is-${color}`}>{does}</small></span></div><small>CPU {cpu} %</small><span className={`bar ${cpu > 80 ? 'hotbar' : ''}`}><u style={{ transform: `scaleX(${cpu / 100})` }} /></span>
      <div className="out lines">{lines.filter(([n]) => n <= i).map(([, t, c]) => <span key={t} className={c ?? ''}>{t}</span>)}</div></div>
  );
  const d = 'M10 60C60 56 120 64 170 60';
  return <div className="session">{side("Sana's Office PC", 'Gives power', 'give', 'desk', i === 4 ? 74 : 15, LEFT)}<svg viewBox="0 0 180 120" aria-hidden="true">{i >= 1 && <path className="cable" pathLength={100} d={d} stroke={i === 4 ? 'url(#gGive)' : 'var(--own)'} strokeWidth={i === 4 ? 5 : 2} />}{i === 4 && <Moving d={d} length={160} />}</svg>{side("Omar's laptop", 'Uses power', 'get', 'lap', i === 2 || i === 3 ? 92 : i === 4 ? 28 : 20, RIGHT)}</div>;
}
const TABS = ['One job', 'Many PCs', 'Pass for a guest', 'Open Claude'];
export function How({ tab: first = 0 }: { tab?: number }) {
  const [tab, setTab] = useState(first), [step, setStep] = useState(0), [who, setWho] = useState<Who>('all');
  const lists = [STEPS.map(([a, b]) => [a, b] as [string, string]), [], CHAIN, CLAUDE], list = lists[tab] ?? [], [head, text] = tab === 1 ? ['Many PCs give, many people use', MANY[who][1]] : (list[step] ?? ['', '']);
  const go = (t: number) => { setTab(t); setStep(0); };
  return (
    <>
      <Seg className="tabs" label="Which picture" value={tab} run={go} list={TABS.map((label, value) => ({ value, label, tip: ['How a job moves to another PC and back.', 'How several PCs work for several people.', 'How a part of the power goes to a guest.', 'How an open Claude chat gets more power.'][value] ?? '' }))} />
      <div className="stage">{tab === 0 ? <Way i={step} /> : tab === 1 ? <Many who={who} /> : tab === 2 ? <Chain i={step} /> : <Session i={step} />}</div>
      <Title>{head}</Title><p className="soft two-lines">{text}</p>
      {tab === 1 ? <><Seg label="Whose jobs" value={who} run={setWho} list={(Object.keys(MANY) as Who[]).map((w) => ({ value: w, label: MANY[w][0], tip: 'Shows only these jobs.' }))} /><Button className="go" run={() => go(2)} tip={TIPS.next}>Next</Button></> : (
        <div className="row"><Button run={() => setStep(step - 1)} disabled={step === 0} tip={TIPS.back}>Back</Button><div className="dots" role="img" aria-label={`Step ${step + 1} of ${list.length}`}>{list.map((_, i) => <i key={i} className={i <= step ? 'u' : ''} />)}</div>
          {step < list.length - 1 ? <Button className="go" run={() => setStep(step + 1)} tip={TIPS.next}>Next</Button> : tab < 3 ? <Button className="go" run={() => go(tab + 1)} tip="Goes to the next subject.">Next subject</Button> : <Button className="go" run={shut} tip={TIPS.close}>Done</Button>}</div>
      )}
      {tab !== 3 || step < list.length - 1 ? <Button className="chip" run={shut} tip={TIPS.close}>Close</Button> : null}
    </>
  );
}
