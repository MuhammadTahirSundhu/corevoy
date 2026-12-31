const $ = (s, e = document) => e.querySelector(s), $$ = (s, e = document) => [...e.querySelectorAll(s)];
const calm = matchMedia('(prefers-reduced-motion: reduce)');
const wait = (ms) => new Promise((r) => setTimeout(r, calm.matches ? 0 : ms));
const squares = (box, n) => { box.replaceChildren(...Array.from({ length: n }, (_, i) => { const e = document.createElement('i'); e.style.setProperty('--n', i); return e; })); return [...box.children]; };
const fill = (list, n) => list.forEach((e, i) => e.classList.toggle('on', i < n));

/* Downloads: the visitor's own system first */
const mobile = /Android|iPhone|iPad|Mobile/i.test(navigator.userAgent), own = mobile ? null : /Windows/i.test(navigator.userAgent) ? 'windows' : /Linux|X11/i.test(navigator.userAgent) ? 'linux' : null;
if (own) { $(`[data-os=${own}]`).classList.add('first'); $('[data-cta]').textContent = `Get Corevoy for ${{ windows: 'Windows', linux: 'Linux' }[own]}`; }
$$('[data-link]').forEach((a) => a.classList.toggle('go', !own || !!a.closest('.first')));
if (mobile) {
  const box = $('#tell'), say = $('span', box), url = document.querySelector('link[rel=canonical]').href;
  box.hidden = false;
  $('button', box).onclick = async () => {
    try { if (navigator.share) await navigator.share({ title: 'Corevoy', url }); else { await navigator.clipboard.writeText(url); say.textContent = 'The link is copied.'; } }
    catch (e) { if (e.name !== 'AbortError') say.textContent = `Open ${url.replace('https://', '')} on your PC.`; }
  };
}
if (own === 'linux') $('.gets').prepend($('[data-os=linux]')); // also first for the keyboard

/* The film: jump to a part, show which part runs */
{
  const movie = $('#movie'), parts = $$('.parts button');
  // Some servers only send the whole file. iPhones do not play that and jumps fail, so the film is loaded in one piece when it is on the screen.
  const load = async () => {
    try {
      const r = await fetch($('source', movie).src); if (!r.ok) return;
      const film = URL.createObjectURL(await r.blob()), at = movie.currentTime, on = !movie.paused;
      movie.src = film; if (at) movie.currentTime = at; if (on) movie.play().catch(() => {});
    } catch { /* the normal way stays */ }
  };
  if (!navigator.connection?.saveData) new IntersectionObserver((e, o) => { if (e.some((x) => x.isIntersecting)) { o.disconnect(); load(); } }).observe(movie);
  parts.forEach((b) => { b.onclick = () => { const go = () => { movie.currentTime = +b.dataset.at; }; movie.readyState ? go() : movie.addEventListener('loadedmetadata', go, { once: true }); movie.play().catch(() => {}); }; });
  movie.ontimeupdate = () => { const now = parts.filter((b) => +b.dataset.at <= movie.currentTime + .05).at(-1); parts.forEach((b) => (b === now ? b.setAttribute('aria-current', 'true') : b.removeAttribute('aria-current'))); };
}

/* Colours */
/* The menu on small screens */
{
  const nav = $('#menu'), more = $('#more'), show = (on) => { nav.classList.toggle('open', on); more.setAttribute('aria-expanded', on); };
  more.onclick = () => show(!nav.classList.contains('open'));
  nav.onclick = (e) => { if (e.target.closest('a')) show(false); };
  addEventListener('keydown', (e) => { if (e.key === 'Escape' && nav.classList.contains('open')) { show(false); more.focus(); } });
  addEventListener('pointerdown', (e) => { if (!e.target.closest('.top')) show(false); });
}

$('#theme').onclick = () => {
  const dark = getComputedStyle(document.documentElement).colorScheme === 'dark' || (!document.documentElement.dataset.theme && matchMedia('(prefers-color-scheme: dark)').matches);
  const t = dark ? 'light' : 'dark';
  document.documentElement.dataset.theme = t;
  try { localStorage.setItem('theme', t); } catch { /* private window */ }
};

/* The live picture: squares move from the PCs that give into the laptop */
{
  const scene = $('#scene'), svg = $('.cables', scene), flow = $('.flow', scene), mine = $('.mine', scene), givers = $$('.pc', scene);
  const NS = 'http://www.w3.org/2000/svg', memory = squares($('.own', scene), 16), more = squares($('.more', scene), givers.reduce((n, g) => n + +g.dataset.gb, 0));
  givers.forEach((g) => { g.cells = squares($('.bl', g), +g.dataset.gb); });
  fill(memory, 15);
  let paused = false, seen = true;
  const path = (d, cls, stroke) => { const p = document.createElementNS(NS, 'path'); p.setAttribute('d', d); p.setAttribute('class', cls); if (stroke) p.setAttribute('stroke', stroke); svg.append(p); return p; };
  const play = () => { const go = !paused && seen && !document.hidden; scene.classList.toggle('paused', !go); flow.getAnimations({ subtree: true }).forEach((a) => (go ? a.play() : a.pause())); };
  function draw() {
    const box = scene.getBoundingClientRect(), to = mine.getBoundingClientRect(), down = to.top > givers[0].getBoundingClientRect().bottom;
    svg.replaceChildren(); flow.replaceChildren(); svg.setAttribute('viewBox', `0 0 ${box.width} ${box.height}`);
    const defs = document.createElementNS(NS, 'defs');
    defs.innerHTML = `<linearGradient id="stream" gradientUnits="userSpaceOnUse" x1="${down ? 0 : givers[0].offsetWidth}" y1="${down ? givers[0].offsetHeight : 0}" x2="${down ? 0 : to.left - box.left}" y2="${down ? to.top - box.top : 0}"><stop stop-color="var(--give)"/><stop offset=".45" stop-color="var(--give2)"/><stop offset="1" stop-color="var(--get)"/></linearGradient>`;
    svg.append(defs);
    givers.forEach((g, i) => {
      const r = g.getBoundingClientRect(), on = g.getAttribute('aria-pressed') === 'true', part = (i + 1) / (givers.length + 1);
      const x1 = (down ? r.left + r.width / 2 : r.right) - box.left, y1 = (down ? r.bottom : r.top + r.height / 2) - box.top;
      const x2 = (down ? to.left + to.width * (0.25 + part / 2) : to.left) - box.left, y2 = (down ? to.top : to.top + to.height * (0.2 + part * 0.6)) - box.top;
      const mx = (x1 + x2) / 2, my = (y1 + y2) / 2, d = down ? `M${x1} ${y1}C${x1} ${my} ${x2} ${my} ${x2} ${y2}` : `M${x1} ${y1}C${mx} ${y1} ${mx} ${y2} ${x2} ${y2}`;
      if (!on) return void path(d, 'off');
      path(d, 'glow', 'url(#stream)');
      const line = path(d, 'line', 'url(#stream)');
      if (calm.matches) return;
      const len = line.getTotalLength(), time = 1500 + len * 5, n = Math.max(2, Math.round(+g.dataset.gb / 4));
      const steps = Array.from({ length: 25 }, (_, k) => { const p = line.getPointAtLength((len * k) / 24); return { transform: `translate(${p.x.toFixed(1)}px, ${p.y.toFixed(1)}px)`, opacity: k === 0 || k === 24 ? 0 : 1 }; });
      for (let k = 0; k < n; k++) {
        const e = document.createElement('i');
        e.style.setProperty('--t', `${time}ms`); e.style.animationDelay = `${(-time * k) / n - i * 300}ms`;
        flow.append(e);
        e.animate(steps, { duration: time, iterations: Infinity, delay: (-time * k) / n - i * 300 });
      }
    });
    play();
  }
  function show() {
    let sum = 0, count = 0;
    for (const g of givers) {
      const on = g.getAttribute('aria-pressed') === 'true', gb = +g.dataset.gb;
      fill(g.cells, on ? gb : 0); $('[data-state]', g).textContent = on ? `Gives ${gb} GB` : 'Off';
      if (on) { sum += gb; count++; }
    }
    fill(more, sum);
    $('[data-sum]').textContent = `${sum} GB`; $('[data-sumtext]').textContent = count ? `for your work, on ${count} ${count === 1 ? 'PC' : 'PCs'}` : 'for your work, no PC gives';
  }
  givers.forEach((g) => { g.onclick = () => { g.setAttribute('aria-pressed', g.getAttribute('aria-pressed') !== 'true'); show(); draw(); }; });
  const still = $('#still'); still.hidden = calm.matches;
  still.onclick = () => { paused = !paused; still.textContent = paused ? 'Play the motion' : 'Pause the motion'; play(); };
  new IntersectionObserver(([e]) => { seen = e.isIntersecting; play(); }).observe(scene);
  document.addEventListener('visibilitychange', play);
  show(); new ResizeObserver(draw).observe(scene); calm.addEventListener('change', () => { still.hidden = calm.matches; draw(); });
}

/* The answer to each pain comes in once */
{
  const o = new IntersectionObserver((l) => l.forEach((e) => { if (e.isIntersecting) { e.target.classList.add('seen'); o.unobserve(e.target); } }), { rootMargin: '0px 0px -12% 0px' });
  $$('.rows li').forEach((e) => o.observe(e));
  const links = $$('nav a:not(.only)'), at = new IntersectionObserver((l) => l.forEach((e) => { const a = links.find((x) => x.hash === `#${e.target.id}`); a.classList.toggle('here', e.isIntersecting); if (e.isIntersecting) a.setAttribute('aria-current', 'true'); else a.removeAttribute('aria-current'); }), { rootMargin: '-45% 0px -54% 0px' });
  links.forEach((a) => at.observe($(a.hash)));
}

/* Example job */
{
  const JOBS = {
    tests: { cmd: 'npm test', out: ['Running all tests ...', 'login: passed', 'cart: passed', 'payment: passed', 'All tests passed.'], back: '1 changed file came back: the test report.' },
    build: { cmd: 'cargo build --release', out: ['Compiling 214 parts ...', 'Compiling the app ...', 'Finished.'], back: 'The finished build came back.' },
    agent: { cmd: 'claude', out: ['You: fix the slow search and test it', 'Reading the project ...', 'Changing search.ts ...', 'Running the tests ... passed'], back: '2 changed files came back.' },
  };
  const demo = $('#demo'), run = $('#run'), out = $('#out'), res = $('#res'), steps = $('.steps', demo), list = $$('li', steps);
  const pc = Object.fromEntries($$('.load', demo).map((e) => [e.dataset.pc, { cells: squares($('.cores', e), 12), note: $('[data-note]', e) }]));
  let turn = 0;
  const load = (p, own, job, note) => { p.cells.forEach((c, i) => { c.classList.toggle('on', i < own + job); c.classList.toggle('job', i >= own && i < own + job); }); p.note.textContent = note; };
  const rest = () => { load(pc.lap, 3, 0, 'Your editor and browser'); load(pc.far, 0, 0, 'Free'); list.forEach((e) => { e.className = ''; }); };
  const value = (n) => $(`input[name=${n}]:checked`, demo).value;
  const say = (t) => { out.textContent += `${t}\n`; out.scrollTop = out.scrollHeight; };
  function reset() { turn++; rest(); run.removeAttribute('aria-disabled'); run.textContent = 'Run it'; out.textContent = 'Press "Run it".'; const far = value('where') === 'there'; steps.classList.toggle('off', !far); res.textContent = 'Squares show how busy each processor is.'; }
  async function start() {
    if (run.getAttribute('aria-disabled')) return;
    const me = ++turn, job = JOBS[value('job')], far = value('where') === 'there', step = async (i, ms) => { list.slice(0, i).forEach((e) => { e.className = 'done'; }); if (list[i]) { list[i].style.setProperty('--len', `${ms}ms`); list[i].className = 'now'; } };
    run.setAttribute('aria-disabled', 'true'); run.textContent = 'It runs ...'; rest(); out.textContent = ''; res.textContent = far ? 'Your laptop stays free. Go on working.' : 'Your laptop does all of it.'; say(`$ ${job.cmd}`);
    if (far) { step(0, 900); say('Studio PC has the most room. Sending the project ...'); await wait(1000); if (me !== turn) return; step(1, job.out.length * 650); load(pc.far, 0, 10, 'Runs your job'); } else load(pc.lap, 3, 9, 'Your editor and browser wait');
    for (const l of job.out) { await wait(650); if (me !== turn) return; say(l); }
    if (far) { load(pc.far, 0, 0, 'Free again'); step(2, 700); await wait(800); if (me !== turn) return; step(3); say(job.back); } else { await wait(500); if (me !== turn) return; load(pc.lap, 3, 0, 'Your editor and browser'); }
    res.textContent = far ? 'Done, and your laptop never got full.' : 'Done, but nothing else ran well meanwhile. Now try it with Corevoy.';
    run.removeAttribute('aria-disabled'); run.textContent = 'Run it again';
  }
  run.onclick = start; $$('input', demo).forEach((e) => { e.onchange = reset; }); rest();
}

/* Coding agents: on and off */
{
  const log = $('#chat .log'), on = log.innerHTML, off = '<p class="me">check my power</p><p>I see only this laptop: 16 GB of memory, almost full.</p><p class="me">run the whole test suite</p><p>It runs here. This can make the laptop slow.</p>';
  $('#find').onchange = (e) => { log.innerHTML = e.target.checked ? on : off; $$('p', log).forEach((p, i) => { p.classList.add('come'); p.style.animationDelay = `${i * 110}ms`; }); $('#findtext').textContent = e.target.checked ? 'On: they find Corevoy' : 'Off: they cannot find Corevoy'; };
}

/* How much sooner: jobs divided by PCs. One block = one job of 10 minutes. */
{
  const box = $('#calc'), jobs = $('#jobs'), lanes = $('.lanes', box), put = (k, v) => { $(`[data-${k}]`, box).textContent = v; };
  const NAMES = { me: ['Laptop alone', 'Your laptop', 'Studio PC', 'Office PC', 'Linux PC'], them: ['Laptop alone', 'Their laptop', 'Your PC', 'Office PC', 'Linux PC'] };
  const rows = NAMES.me.map((_, i) => { const e = document.createElement('div'); e.className = i > 1 ? 'give' : i ? 'get' : 'alone'; e.innerHTML = '<small></small><i class="bl"></i>'; lanes.append(e); return { e, name: $('small', e), cells: squares($('i', e), 12) }; });
  const show = () => {
    const n = +jobs.value, who = $('input[name=who]:checked', box).value, pcs = 1 + +$('input[name=help]:checked', box).value, rounds = Math.ceil(n / pcs), x = Math.round(n / rounds * 10) / 10;
    lanes.style.setProperty('--jobs', n);
    rows.forEach((r, i) => {
      const off = i > pcs, mine = i ? Math.floor(n / pcs) + (i <= n % pcs ? 1 : 0) : n;
      r.name.textContent = NAMES[who][i]; r.e.classList.toggle('off', off);
      r.cells.forEach((c, k) => { c.hidden = k >= n; c.classList.toggle('on', !off && k < mine); });
    });
    $('#jobsay').textContent = n; put('j', n); put('p', pcs); put('r', `${rounds} round${rounds > 1 ? 's' : ''}`); put('t', `${rounds * 10} min`);
    put('x', `${x} times faster.`); put('say', `${who === 'me' ? 'Your' : 'Their'} laptop alone needs ${n * 10} min.`);
  };
  $$('input', box).forEach((e) => { e.oninput = show; }); show();
}

/* Limits of the giver */
{
  const cells = squares($('#lend .cores'), 12), much = $('#much'), busy = $('#busy');
  const show = () => { const n = +much.value, now = busy.checked ? Math.min(n, 2) : n; cells.forEach((c, i) => { const mine = busy.checked && i >= 12 - 8; c.classList.toggle('me', mine); c.classList.toggle('on', mine || i < now); }); const t = n ? `${n} of 12 threads` : 'nothing'; $('#muchtext').textContent = t; much.setAttribute('aria-valuetext', t); $('#busytext').textContent = busy.checked ? 'On: your work comes first, others get less' : 'Off: others get up to your limit'; };
  much.oninput = busy.onchange = show; show();
}

/* Windows and Linux */
{
  const v = (n) => $(`#os input[name=${n}]:checked`).value;
  $$('#os input').forEach((e) => { e.onchange = () => { $('#ostext').textContent = `Your ${v('a')} PC gets power from a ${v('b')} PC. The command runs in ${v('b') === 'Linux' ? 'Linux there' : 'the private Linux space there'}.`; }; });
}

/* Three words */
{
  const box = $('#words'), far = $('[data-far]', box), b = $('#fake');
  b.onclick = () => {
    const bad = b.getAttribute('aria-pressed') !== 'true';
    b.setAttribute('aria-pressed', bad); box.classList.toggle('bad', bad); far.classList.remove('come');
    far.innerHTML = (bad ? ['anchor', 'maple', 'seven'] : ['river', 'candle', 'north']).map((w) => `<span>${w}</span>`).join(''); void far.offsetWidth; far.classList.add('come');
    $('.verdict span', box).textContent = bad ? 'Different words: this is not the PC you mean. Do not approve it.' : 'The same words: it is really the PC you mean. Approve it.'; b.textContent = bad ? 'Show the right PC again' : 'What if a stranger is in between?';
    $('.verdict use', box).setAttribute('href', bad ? '#no' : '#ok');
  };
}

/* A jump to a part needs the true height of everything above it. */
const all = () => document.querySelector('main').classList.add('all');
if (location.hash) all();
addEventListener('click', (e) => { if (e.target.closest?.('a[href^="#"]')) all(); }, true);
addEventListener('hashchange', all);
