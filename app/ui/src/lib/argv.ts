export type Parsed = { argv: string[] } | { error: string };

/** Splits a typed command into its parts. A line with signs for a shell (&&, |, >, *, $NAME, NAME=1) goes to the shell of the space. */
export function parse(text: string): Parsed {
  const argv: string[] = [];
  let part: string | null = null, quote = '', shell = /^\s*\w+=/.test(text);
  for (const c of text.trim()) {
    if (quote !== "'" && '$`'.includes(c)) shell = true;
    if (quote) {
      if (c === quote) quote = '';
      else part = (part ?? '') + c;
    } else if (c === '"' || c === "'") {
      quote = c;
      part ??= '';
    } else if (/\s/.test(c)) {
      if (part !== null) argv.push(part);
      part = null;
    } else {
      if ('|&;<>*?~()'.includes(c)) shell = true;
      part = (part ?? '') + c;
    }
  }
  if (quote) return { error: 'A quote is not closed' };
  if (part !== null) argv.push(part);
  return shell && argv.length ? { argv: ['bash', '-lc', text.trim()] } : argv.length ? { argv } : { error: 'Type a command first' };
}
export const join = (argv: string[]) => (argv.length === 3 && argv[0] === 'bash' && argv[1] === '-lc') ? (argv[2] ?? '') : argv.map((a) => (!a || /[\s'|&;<>`]/.test(a) ? `"${a}"` : a.includes('"') ? `'${a}'` : a)).join(' ');

/** Plain text of terminal output: without colours and cursor moves. */
export const plain = (s: string) =>
  // eslint-disable-next-line no-control-regex
  s.replace(/\u001b\][^\u0007\u001b]*(?:\u0007|\u001b\\)|\u001b\[[0-?]*[ -/]*[@-~]|\u001b[@-Z\\-_]/g, '').replace(/\r\n/g, '\n').replace(/[^\n]*\r(?!\n)/g, '');
