import type { Time } from '../api/types';

export const now = (): Time => Math.floor(Date.now() / 1000);
const two = (n: number) => String(n).padStart(2, '0');
const at = (t: Time) => new Date(t * 1000);
export const clock = (t: Time) => `${two(at(t).getHours())}:${two(at(t).getMinutes())}`;
const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
const DAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];

/** "13:10", "yesterday 13:10", "Monday 13:10", then a date. */
export function when(t: Time, today = now()): string {
  const gap = Math.round((day(at(today)) - day(at(t))) / 864e5);
  if (gap <= 0) return clock(t);
  if (gap === 1) return `yesterday ${clock(t)}`;
  if (gap < 7) return `${DAYS[at(t).getDay()]} ${clock(t)}`;
  return date(t);
}
/** An end in the future: "today 23:00", "Sunday", then a date. */
export function until(t: Time, today = now()): string {
  const gap = Math.round((day(at(t)) - day(at(today))) / 864e5);
  if (gap <= 0) return `today ${clock(t)}`;
  if (gap === 1) return `tomorrow ${clock(t)}`;
  return gap < 7 ? (DAYS[at(t).getDay()] ?? date(t)) : date(t);
}
export const date = (t: Time) => `${at(t).getFullYear()}-${two(at(t).getMonth() + 1)}-${two(at(t).getDate())}`;
/** "8 s", "12 min", "2 h 5 min", "3 days". */
export function lasted(secs: number): string {
  const s = Math.max(0, Math.round(secs)), m = Math.floor((s % 3600) / 60);
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${m} min`;
  if (s < 172800) return `${Math.floor(s / 3600)} h${m ? ` ${m} min` : ''}`;
  return `${Math.floor(s / 86400)} days`;
}
export const countdown = (secs: number) => `${Math.floor(Math.max(0, secs) / 60)}:${two(Math.max(0, secs) % 60)}`;
export const daysLeft = (t: Time, today = now()) => Math.max(0, Math.ceil((t - today) / 86400));
/** End of the day `days` from today, for passes. */
export function endOfDay(days: number, today = now()): Time {
  const d = at(today);
  return Math.floor(new Date(d.getFullYear(), d.getMonth(), d.getDate() + days, 23, 59, 59).getTime() / 1000);
}
/** The next Sunday; on a Sunday this same day. */
export const nextSunday = (today = now()) => endOfDay((7 - at(today).getDay()) % 7, today);
