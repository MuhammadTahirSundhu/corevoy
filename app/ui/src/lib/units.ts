import type { Power } from '../api/types';

/** Shown when a PC cannot measure a number. */
export const NA = 'Not available';
type N = number | null | undefined;
const known = (n: N): n is number => typeof n === 'number' && Number.isFinite(n);
/** At most `d` digits after the point, no zeros at the end. */
const cut = (n: number, d: number) => String(Number(n.toFixed(d)));

/** RAM and VRAM. 1 GB = 1024 MiB here, as Windows shows it. */
export const ramGb = (mib: number) => (mib / 1024 >= 10 ? Math.round(mib / 1024) : Number((mib / 1024).toFixed(1)));
export const ram = (mib: N) => (known(mib) ? (mib > 0 && mib < 1024 ? `${Math.round(mib)} MB` : `${ramGb(mib)} GB`) : NA);
/** Disk space and file sizes. 1 GB = 1000 MB. */
export function disk(mb: N): string {
  if (!known(mb)) return NA;
  if (mb >= 1e6) return `${cut(mb / 1e6, 2)} TB`;
  if (mb >= 1e4) return `${Math.round(mb / 1000)} GB`;
  if (mb >= 1000) return `${cut(mb / 1000, 1)} GB`;
  return mb > 0 && mb < 1 ? 'under 1 MB' : `${Math.round(mb)} MB`;
}
export const bytes = (b: number) => (b < 1000 ? `${b} bytes` : b < 1e6 ? `${Math.round(b / 1000)} KB` : disk(b / 1e6));
export const pct = (n: N) => (known(n) ? `${Math.round(n)} %` : NA);
export const ghz = (mhz: N) => (known(mhz) ? `${(mhz / 1000).toFixed(1)} GHz` : NA);
export const mts = (n: N) => (known(n) ? `${n} MT/s` : NA);
const speed = (n: N, unit: string) => (known(n) ? `${n > 0 && n < 10 ? cut(n, 1) : Math.round(n)} ${unit}` : NA);
export const mbs = (n: N) => speed(n, 'MB/s');
export const mbit = (n: N) => speed(n, 'Mbit/s');
export const celsius = (n: N) => (known(n) ? `${Math.round(n)} °C` : NA);
export const watt = (n: N) => (known(n) ? `${Math.round(n)} W` : NA);
export const ms = (n: N) => (known(n) ? `${Math.round(n)} ms` : NA);
export const threads = (n: number) => `${n} ${n === 1 ? 'thread' : 'threads'}`;
export const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** "2 threads, 3 GB RAM", and VRAM when it is needed. */
export const power = (p: Power) => `${threads(p.threads)}, ${ram(p.ram_mib)} RAM${p.vram_mib ? `, ${ram(p.vram_mib)} VRAM` : ''}`;
export const NONE: Power = { threads: 0, ram_mib: 0, vram_mib: 0, disk_mib: 0 };
export const add = (a: Power, b: Power): Power => ({
  threads: a.threads + b.threads, ram_mib: a.ram_mib + b.ram_mib, vram_mib: a.vram_mib + b.vram_mib, disk_mib: a.disk_mib + b.disk_mib,
});
export const sum = (l: Power[]) => l.reduce(add, NONE);
export const fits = (need: Power, free: Power) =>
  need.threads <= free.threads && need.ram_mib <= free.ram_mib && need.vram_mib <= free.vram_mib && need.disk_mib <= free.disk_mib;
/** How full, 0 to 1. */
export const share = (part: N, all: N) => (known(part) && known(all) && all > 0 ? Math.max(0, Math.min(1, part / all)) : 0);
