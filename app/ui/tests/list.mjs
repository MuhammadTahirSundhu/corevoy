// Short list of what the look tests found: node tests/list.mjs results.json
import { readFileSync } from 'node:fs';
const seen = new Map(), walk = (s) => { for (const x of s.suites ?? []) walk(x); for (const sp of s.specs ?? []) for (const t of sp.tests) for (const r of t.results) for (const e of r.errors) {
  const m = e.message.replace(/\u001b\[[0-9;]*m/g, ''), n = m.match(/Error: ([\w-]+)/)?.[1] ?? '?';
  const l = [...m.matchAll(/^\+ {2,}"(.*)",?$/gm)].map((q) => q[1]); if (!l.length) l.push(m.slice(0, 200).replace(/\n/g, ' '));
  for (const q of l) { const k = q.slice(0, 170); if (!seen.has(k)) seen.set(k, new Set()); seen.get(k).add(n); } } };
const j = JSON.parse(readFileSync(process.argv[2], 'utf8')); walk(j); console.log(j.stats);
for (const [k, v] of [...seen].sort((a, b) => b[1].size - a[1].size)) console.log(v.size, [...v].slice(0, 5).join(' '), '|', k);
