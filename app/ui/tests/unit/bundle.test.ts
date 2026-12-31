import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { userInfo } from 'node:os';
import { expect, test } from 'vitest';
import { MAKER } from '../../src/config';

const files = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(`${dir}/${e.name}`) : [`${dir}/${e.name}`]));

/** Runs after `npm run build`. */
test.skipIf(!existsSync('dist/index.html'))('the release holds no stand-in program, no eval and no remote address', () => {
  for (const f of files('dist').filter((x) => /\.(js|css|html)$/.test(x))) {
    const text = readFileSync(f, 'utf8');
    for (const word of ['__mock', '__calls', '__ui', 'K7QM 2VXD 9HTR']) expect(text.includes(word), `${word} in ${f}`).toBe(false);
    expect(/\beval\(|new Function\(/.test(text), `eval in ${f}`).toBe(false);
    if (!f.endsWith('.js')) expect(/https?:\/\//.test(text), `address in ${f}`).toBe(false);
  }
});
test.skipIf(!existsSync('dist/index.html'))('the release tells nothing about how it was made', () => {
  const all = files('dist'), user = userInfo().username;
  expect(all.filter((f) => f.endsWith('.map'))).toEqual([]);
  for (const f of all.filter((x) => /\.(js|css|html)$/.test(x))) {
    const text = readFileSync(f, 'utf8');
    for (const word of ['sourceMappingURL', '/*!', '@license', '@preserve', 'node_modules', '<!--', '/Users/', ':\\Users', 'jsxDEV', '_debugSource']) expect(text.includes(word), `${word} in ${f}`).toBe(false);
    // The public name and address of the maker may be in it, and nothing else with the name of this PC's user.
    const rest = text.replaceAll(MAKER.repo, '').replaceAll(MAKER.name, '');
    if (user.length > 3) expect(rest.toLowerCase().includes(user.toLowerCase()), `user name in ${f}`).toBe(false);
    if (f.endsWith('.css')) expect(text.includes('/*'), `comment in ${f}`).toBe(false);
  }
});
test('the tools for developers stay closed in a release', () => {
  expect(readFileSync('../src-tauri/Cargo.toml', 'utf8')).not.toMatch(/devtools/); expect(readFileSync('../src-tauri/src/main.rs', 'utf8')).not.toMatch(/devtools/); expect(readFileSync('../src-tauri/tauri.conf.json', 'utf8')).not.toMatch(/devtools/);
});
