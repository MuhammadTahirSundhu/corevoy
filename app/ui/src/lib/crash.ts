/** Remembers what went wrong in this window, so that a person can copy it. Nothing is sent anywhere. */
export interface Fault { at: string; where: string; text: string }
const faults: Fault[] = [];
/** Paths and long values could hold private things: only the first lines of our own text are kept. */
export function noteFault(where: string, e: unknown): Fault {
  const text = (e instanceof Error ? `${e.name}: ${e.message}\n${(e.stack ?? '').split('\n').filter((l) => /^\s*at /.test(l)).slice(0, 8).join('\n')}` : String(e)).replace(/[A-Za-z]:\\[^\s"']+/g, '(path)').slice(0, 1500);
  const f = { at: new Date().toISOString(), where, text };
  faults.push(f);
  if (faults.length > 5) faults.shift();
  return f;
}
export const faultReport = (version: string) => [`Corevoy window ${version}`, navigator.userAgent, ...faults.map((f) => `\n${f.at}  ${f.where}\n${f.text}`)].join('\n');
/** The browser reports this when a box changes its size while it is measured. It is harmless. */
export const harmless = (text: string) => text.startsWith('ResizeObserver loop');
