import { describe, expect, it, test } from 'vitest';
import { errorText } from '../../src/api/api';
import { METHODS } from '../../src/api/methods';
import { join, parse, plain } from '../../src/lib/argv';
import { calm, BACK, CUT, LOOK, SHORT, type Memo } from '../../src/lib/calm';
import { faultReport, harmless, noteFault } from '../../src/lib/crash';
import { active, alertKey, artOf, choiceOf, flow, groupFree, headline, KINDS, needsProject, oldEntry, owned, progress, sized, target, title, toAsk, where } from '../../src/lib/model';
import { groupOf } from '../../src/screens/People';
import { bigSend, how, howLong, toSend, whyOff } from '../../src/lib/far';
import { createStore, keepSame, shallow } from '../../src/lib/store';
import { clock, countdown, daysLeft, endOfDay, lasted, nextSunday, until, when } from '../../src/lib/time';
import { bytes, celsius, disk, fits, ghz, mbit, mbs, mts, NA, NONE, pct, power, ram, share, threads, watt } from '../../src/lib/units';
import { job, options, settle, world } from '../../src/mock/world';

describe('units', () => {
  it('writes every number with its right unit', () => {
    expect(ram(16384)).toBe('16 GB'); expect(ram(7373)).toBe('7.2 GB'); expect(ram(512)).toBe('512 MB'); expect(ram(0)).toBe('0 GB');
    expect(disk(1_000_000)).toBe('1 TB'); expect(disk(1_920_000)).toBe('1.92 TB'); expect(disk(215_040)).toBe('215 GB'); expect(disk(6400)).toBe('6.4 GB'); expect(disk(38.4)).toBe('38 MB'); expect(disk(0.4)).toBe('under 1 MB');
    expect(bytes(12)).toBe('12 bytes'); expect(bytes(2400)).toBe('2 KB'); expect(bytes(5e9)).toBe('5 GB');
    expect(ghz(4600)).toBe('4.6 GHz'); expect(mts(3200)).toBe('3200 MT/s'); expect(mbs(4.25)).toBe('4.3 MB/s'); expect(mbit(56.4)).toBe('56 Mbit/s'); expect(celsius(61.2)).toBe('61 °C'); expect(watt(45)).toBe('45 W'); expect(pct(12.6)).toBe('13 %'); expect(threads(1)).toBe('1 thread');
  });
  it('says so when a PC cannot measure', () => { for (const f of [ram, disk, ghz, mts, mbs, mbit, celsius, watt, pct]) { expect(f(null)).toBe(NA); expect(f(NaN)).toBe(NA); } });
  it('compares power and never divides by nothing', () => {
    expect(power({ ...KINDS.model.need, vram_mib: 10240 })).toBe('4 threads, 12 GB RAM, 10 GB VRAM'); expect(fits(KINDS.agent.need, { ...NONE, threads: 2, ram_mib: 3072 })).toBe(true); expect(fits({ ...KINDS.render.need, vram_mib: 6144 }, { ...NONE, threads: 99, ram_mib: 99999 })).toBe(false);
    expect(share(5, 0)).toBe(0); expect(share(null, 4)).toBe(0); expect(share(9, 4)).toBe(1);
  });
});

describe('time', () => {
  const at = (y: number, m: number, d: number, h = 0, n = 0) => Math.floor(new Date(y, m - 1, d, h, n).getTime() / 1000), noon = at(2026, 11, 18, 12);
  it('names days as people do', () => {
    expect(clock(at(2026, 11, 18, 9, 5))).toBe('09:05'); expect(when(at(2026, 11, 18, 9, 5), noon)).toBe('09:05'); expect(when(at(2026, 11, 17, 23, 59), noon)).toBe('yesterday 23:59'); expect(when(at(2026, 11, 15, 8), noon)).toBe('Sunday 08:00'); expect(when(at(2026, 10, 1), noon)).toBe('2026-10-01');
    expect(until(at(2026, 11, 18, 23), noon)).toBe('today 23:00'); expect(until(at(2026, 11, 19, 8), noon)).toBe('tomorrow 08:00'); expect(until(at(2026, 11, 22, 8), noon)).toBe('Sunday'); expect(until(at(2026, 12, 22, 8), noon)).toBe('2026-12-22');
  });
  it('counts', () => { expect(lasted(8)).toBe('8 s'); expect(lasted(1452)).toBe('24 min'); expect(lasted(7500)).toBe('2 h 5 min'); expect(lasted(260000)).toBe('3 days'); expect(countdown(65)).toBe('1:05'); expect(countdown(-3)).toBe('0:00'); expect(daysLeft(noon + 86401, noon)).toBe(2); expect(daysLeft(noon - 5, noon)).toBe(0); });
  it('ends passes at the end of a day', () => { expect(clock(endOfDay(0, noon))).toBe('23:59'); expect(new Date(nextSunday(noon) * 1000).getDay()).toBe(0); expect(nextSunday(at(2026, 11, 22, 9))).toBe(endOfDay(0, at(2026, 11, 22, 9))); });
});

describe('commands', () => {
  it('splits without a shell', () => {
    expect(parse('npm  run "my test" --x=\'a b\'')).toEqual({ argv: ['npm', 'run', 'my test', '--x=a b'] }); expect(parse('echo ""')).toEqual({ argv: ['echo', ''] }); expect(parse('C:\\a\\b.exe')).toEqual({ argv: ['C:\\a\\b.exe'] });
    for (const t of ['a | b', 'a && b', 'a; b', 'a > "b c"', 'a `b`', 'a *.ts', 'a "$HOME"', 'CI=1 npm test']) { expect(parse(t)).toEqual({ argv: ['bash', '-lc', t] }); expect(join(['bash', '-lc', t])).toBe(t); }
    expect(parse("a '$b | c'")).toEqual({ argv: ['a', '$b | c'] }); expect(parse('"a')).toHaveProperty('error'); expect(parse('  ')).toHaveProperty('error');
  });
  it('goes there and back', () => { for (const argv of [['npm', 'test'], ['a b', 'c'], ['x', ''], ['say', "it's"], ['q', 'a"b']]) expect(parse(join(argv))).toEqual({ argv }); });
  it('makes terminal text plain', () => { expect(plain('\u001b[1mHi\u001b[0m\r\nold\rnew\r\n\u001b]0;title\u0007x')).toBe('Hi\nnew\nx'); });
});

const make = (q: string) => world(options(new URLSearchParams(q)));
describe('who gives and who uses', () => {
  it('borrow: givers left, me right', () => {
    const v = make('mode=borrow'), f = flow(v);
    expect(f.mode).toBe('borrow'); expect(f.uses).toEqual([]); expect(f.gives.map((n) => n.name)).toEqual(expect.arrayContaining(["Bilal's Studio PC", "Sana's Office PC"])); expect(f.gives[0]?.link.state).toBe('job'); expect(f.me.name).toBe('Your laptop');
    expect(headline(v)[0]).toMatch(/^You use /); expect(headline(v)[1]).toMatch(/Bilal|Sana/);
  });
  it('lend: me left, users right, a guest with a pass has no PC', () => {
    const v = make('mode=lend'), f = flow(v);
    expect(f.mode).toBe('lend'); expect(f.gives).toEqual([]); expect(f.uses).toHaveLength(3); expect(f.uses.find((n) => n.letter === 'Z')).toMatchObject({ art: null, name: 'Zain, guest' }); expect(headline(v)).toEqual(['Omar, Hana and Zain use your Office PC', 'You give 6 threads, 7 GB RAM. Your own work comes first']);
  });
  it('both, none, alone', () => { const b = flow(make('mode=both')); expect([b.mode, b.gives.length, b.uses.length]).toEqual(['both', 1, 3]); expect(flow(make('mode=none')).mode).toBe('none'); expect(headline(make('mode=none'))[0]).toBe('Sharing is paused'); expect(flow(make('mode=alone')).mode).toBe('alone'); });
  it('a PC that went off stays in the picture with its stopped job', () => { const v = make('alerts=pc_off'), n = flow(v).gives.find((x) => x.peer === 'bilal'); expect(n).toMatchObject({ off: true, link: { state: 'gone' } }); });
  it('shows a cut line while reconnecting', () => { expect(flow(make('alerts=reconnecting')).gives.find((x) => x.peer === 'bilal')).toMatchObject({ off: false, sub: 'Reconnecting', link: { state: 'cut' } }); });
  it('shows who is connected and may use this PC, also while nothing runs', () => {
    const v = make('mode=lend'), all = flow(v).uses.length + flow(v).moreUses; v.jobs = [];
    const f = flow(settle(v)), may = [...f.uses]; expect(may.length).toBeGreaterThan(0); expect(all).toBeGreaterThanOrEqual(3);
    for (const n of may) expect(n).toMatchObject({ off: false, sub: 'Uses nothing now', link: { state: 'may', jobs: 0 } });
    const gone = may[0]!.peer; v.pcs.find((p) => p.peer === gone)!.online = false; expect(flow(v).uses.some((n) => n.peer === gone)).toBe(false);
    v.pcs.find((p) => p.peer === gone)!.online = true; for (const g of v.groups) g.members = g.members.filter((m) => m.peer !== gone); expect(flow(v).uses.some((n) => n.peer === gone)).toBe(false);
    v.lend = false; expect(flow(v).uses).toEqual([]);
  });
  it('a PC that was set up again: the old entry has its own word, the new group is shown first', () => {
    const v = make('mode=borrow'), g = v.groups.find((x) => !x.personal)!, m = g.members.find((x) => x.peer === 'sana')!, me = g.members.find((x) => x.peer === v.me)!, t = Math.max(m.joined, me.joined) + 60;
    const old = { ...m, peer: 'sana-old' }; g.members = [me, old];
    expect(oldEntry(v, old)).toBe(false);
    v.groups.push({ ...g, id: 'new', members: [{ ...me, joined: t }, { ...m, joined: t }] });
    expect(oldEntry(v, old)).toBe(true); expect(oldEntry(v, m)).toBe(false); expect(groupOf(v, null)?.id).toBe('new'); expect(groupOf(v, g.id)?.id).toBe(g.id);
  });
  it('a long list is counted, not drawn', () => {
    const v = make('mode=lend');
    for (let i = 0; i < 5; i++) v.jobs.push({ ...job(`u${i}`, 'sana', 'command', { state: 'running' }), user_name: `User ${i}` });
    const f = flow(settle(v)); expect(f.uses).toHaveLength(3); expect(f.uses.every((n) => n.link.jobs > 0)).toBe(true); expect(f.moreUses).toBe(6); // 5 more who use it, and 1 who may.
  });
  it('sends a job to the PC with the most free RAM, or to the chosen one', () => {
    const v = make('bare'); expect(target(v, KINDS.agent.need, null)?.peer).toBe('bilal'); expect(target(v, KINDS.agent.need, 'sana')?.peer).toBe('sana'); // A PC that lends less than the usual size gets the job with what it lends, but only while that is free.
    const less = { ...KINDS.render.need, ram_mib: 1e6 }, sana = v.pcs.find((p) => p.peer === 'sana')!; expect(target(v, less, 'sana')?.peer).toBe('sana'); expect(sized(less, sana).ram_mib).toBe(sana.offer.limit.ram_mib); sana.offer.free = { ...sana.offer.free, ram_mib: 1024 }; expect(target(v, less, 'sana')?.peer).toBe('bilal'); expect(Object.values(KINDS).every((k) => k.need.vram_mib === 0)).toBe(true); expect(groupFree(v).biggest).toBe(20480); v.pcs.forEach((p) => { p.offer = { ...p.offer, free: NONE }; }); expect(target(v, KINDS.agent.need, null)).toBeUndefined();
  });
  it('asks before the owner of a PC can read something', () => {
    const v = make('bare'), pc = (n: string) => v.pcs.find((p) => p.peer === n)!, best = target(v, KINDS.agent.need, null, true);
    expect(best?.peer).toBe('bilal'); expect(toAsk(v, best)?.peer).toBe('bilal'); // Nobody is agreed yet: the question is about the best PC.
    pc('sana').agreed = true;
    expect(target(v, KINDS.agent.need, null, true)?.peer).toBe('sana'); expect(target(v, KINDS.agent.need, null)?.peer).toBe('bilal'); expect(toAsk(v, pc('sana'))).toBeUndefined();
    expect(toAsk(v, target(v, KINDS.agent.need, 'bilal', true))?.peer).toBe('bilal'); // The chosen PC wins, but it is asked about.
    expect(toAsk(v, undefined)).toBeUndefined(); // No room now, but the job can wait for the agreed PC.
  });
  it('hides the work of others', () => { const v = make('mode=lend'), j = v.jobs.find((x) => x.user === 'omar' && active(x)); expect(j?.spec.name).toBe(''); expect(j && where(v, j)).toBe('Omar uses your Office PC'); });
  it('knows how far only when it can know', () => { const v = make(''), [a, b] = v.jobs; expect(a && progress(a)).toBeNull(); expect(b && progress(b)).toBeCloseTo(12 / 38.4); });
  it('names PCs', () => { expect(owned('Hana', "Hana's laptop")).toBe("Hana's laptop"); expect(owned('Omar', 'Laptop')).toBe("Omar's laptop"); const v = make(''); expect(title(v, v.pcs[0]!)).toBe('Your laptop'); expect(artOf(v.pcs.find((p) => p.peer === 'bilal')?.facts)).toBe('tower'); });
  it('tells alerts apart', () => { expect(alertKey({ kind: 'pc_off', peer: 'a', name: '', jobs: 0 })).not.toBe(alertKey({ kind: 'pc_off', peer: 'b', name: '', jobs: 0 })); });
});

test('the store keeps equal parts and tells only about changes', () => {
  const old = { a: { b: 1 }, l: [{ x: 1 }, { x: 2 }] }, next = keepSame(old, { a: { b: 1 }, l: [{ x: 1 }, { x: 3 }] });
  expect(next.a).toBe(old.a); expect(next.l[0]).toBe(old.l[0]); expect(next.l[1]).toEqual({ x: 3 }); expect(keepSame(old, structuredClone(old))).toBe(old); expect(keepSame(old, { a: old.a } as object)).toEqual({ a: { b: 1 } });
  expect(shallow([1, 2], [1, 2])).toBe(true); expect(shallow({ a: 1 }, { b: 1 })).toBe(false);
  const s = createStore(1); let n = 0; const off = s.subscribe(() => n++); s.set(1); s.set(2); off(); s.set(3); expect(n).toBe(1);
});
test('errors are told in words', () => {
  expect(errorText({ code: 'wrong_code', detail: { tries_left: 1 } })).toBe('Wrong code. 1 try left'); expect(errorText({ code: 'wrong_code', detail: { tries_left: 0 } })).toContain('new one'); expect(errorText({ code: 'no_room', detail: 'needs 8 GB' })).toBe('No room: needs 8 GB');
  expect(new Set(METHODS).size).toBe(METHODS.length);
});

describe('calm connections', () => {
  const pc = (online: boolean) => { const v = make('bare'); for (const p of v.pcs) if (p.peer === 'bilal') p.online = online; return v; };
  const on = (v: ReturnType<typeof make>) => v.pcs.find((p) => p.peer === 'bilal')?.online;
  it('never shows a cut under two seconds', () => {
    const memo = new Map<string, Memo>(), a = calm(pc(true), null, memo, 0, 0); expect(a.links['bilal']).toBe('ok');
    const b = calm(pc(false), a.state, memo, 1000, 0); expect([on(b.state), b.links['bilal'], b.next]).toEqual([true, 'ok', 1000 + SHORT]);
    const c = calm(pc(true), b.state, memo, 2500, 0); expect([on(c.state), c.links['bilal']]).toEqual([true, 'ok']);
  });
  it('tells a longer cut, the return and the end', () => {
    const memo = new Map<string, Memo>(); let s = calm(pc(true), null, memo, 0, 0).state;
    s = calm(pc(false), s, memo, 1000, 0).state;
    const cut = calm(pc(false), s, memo, 1000 + SHORT, 0); expect([on(cut.state), cut.links['bilal']]).toEqual([false, 'cut']);
    expect(calm(pc(false), cut.state, memo, 1000 + CUT, 0).links['bilal']).toBe('gone');
    const back = calm(pc(true), cut.state, memo, 70_000, 0); expect([on(back.state), back.links['bilal'], back.next]).toEqual([true, 'back', 70_000 + BACK]);
    expect(calm(pc(true), back.state, memo, 70_000 + BACK, 0).links['bilal']).toBe('ok');
  });
  it('looks for a PC at the start, then says it is not there', () => {
    const memo = new Map<string, Memo>(), a = calm(pc(false), null, memo, 0, 0); expect([on(a.state), a.links['bilal']]).toEqual([false, 'look']);
    expect(calm(pc(false), a.state, memo, LOOK, 0).links['bilal']).toBe('gone'); expect(calm(pc(true), a.state, memo, LOOK + 1, 0).links['bilal']).toBe('ok');
  });
});
describe('PCs in different networks', () => {
  const v = world(options(new URLSearchParams('alerts=far'))), pc = (id: string) => v.pcs.find((p) => p.peer === id)!, near = pc('bilal'), relay = pc('sana'), off = pc('hana'), me = pc('omar');
  it('tells how a PC is connected', () => {
    expect(how(near)).toBe('Direct, 4 ms'); expect(how(near, true)).toBe('Direct, 4 ms, 412 Mbit/s'); expect(how(relay, true)).toBe('Through relay, 48 ms, 21 Mbit/s'); expect([how(off), how(me), how(undefined)]).toEqual(['', '', '']);
    expect(howLong(near)).toContain('in the same network'); expect(howLong({ ...near, link: { ...near.link!, near: false, mbit: null } })).toBe('Direct, over the internet. Delay 4 ms.'); expect(howLong(relay)).toContain('cannot read it');
  });
  it('tells why a PC is off only when it is off', () => {
    expect(whyOff(near)).toBeNull(); expect(whyOff({ ...near, why_off: 'gone' })).toBeNull(); expect(whyOff({ ...off, why_off: null })).toBeNull();
    for (const w of ['only_here', 'no_internet', 'off_there', 'gone'] as const) expect(whyOff({ ...off, why_off: w })!.long.length).toBeGreaterThan(20);
  });
  it('tells the size and time before a copy', () => {
    const [site, shop, film] = v.projects;
    expect(toSend(site, near)).toBe('Only changed files are sent'); expect(toSend(shop, near)).toBe('Sends up to 112 MB, a few seconds'); expect(toSend(film, relay)).toBe('Sends up to 940 MB, about 6 min'); expect(toSend(film, { ...near, link: null })).toBe('Sends up to 940 MB');
    expect([toSend(undefined, near), toSend(shop, me)]).toEqual(['', '']); expect([bigSend(site, near), bigSend(shop, near), bigSend({ ...shop!, size_mb: 99 }, near)]).toEqual(['', '112 MB to send', '']);
  });
});
it('knows a terminal and what needs a project', () => {
  expect(choiceOf({ kind: 'command', interactive: true })).toBe('terminal'); expect(choiceOf({ kind: 'command', interactive: false })).toBe('command');
  expect((['terminal', 'command', 'agent', 'model', 'tests', 'render'] as const).filter(needsProject)).toEqual(['tests', 'render']);
});
it('writes down a fault without private paths', () => { noteFault('screen live', new Error('bad C:\\Users\\someone\\x.txt')); const r = faultReport('1'); expect(r).toContain('screen live'); expect(r).not.toContain('someone'); expect(harmless('ResizeObserver loop completed')).toBe(true); });
