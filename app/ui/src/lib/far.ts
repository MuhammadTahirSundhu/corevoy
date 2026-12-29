import type { PcView, ProjectView } from '../api/types';
import { lasted } from './time';
import { disk, mbit, ms } from './units';

/** How a PC is connected, in a few words. Empty when it is not known. */
export const how = (p: PcView | undefined, speed = false): string => (p?.online && p.link ? `${p.link.relay ? 'Through relay' : 'Direct'}, ${ms(p.link.delay_ms)}${speed && p.link.mbit ? `, ${mbit(p.link.mbit)}` : ''}` : '');
export const howLong = (p: PcView): string => (p.link ? `${p.link.relay ? 'Through relay: a server in the middle passes on locked data and cannot read it' : p.link.near ? 'Direct, in the same network' : 'Direct, over the internet'}. Delay ${ms(p.link.delay_ms)}.${p.link.mbit ? ` Speed of the last copy: ${mbit(p.link.mbit)}.` : ''}` : '');

/** Why a PC cannot be reached, and what to do. */
export const WHY = {
  only_here: { short: 'Not in this network', long: 'It is off, or in another network. If it is somewhere else, turn on "Over the internet" on both PCs.' },
  no_internet: { short: 'No way to the internet', long: 'No server on the internet answers this PC. Check your internet. The app tries again by itself.' },
  off_there: { short: 'Not found', long: 'It is off, or "Over the internet" is not turned on there. Ask the owner to look.' },
  gone: { short: 'Off', long: 'It is off or has no internet. The app connects by itself when it is back.' },
} as const;
export const whyOff = (p: PcView | undefined) => (p && !p.online && p.why_off ? WHY[p.why_off] : null);

/** An expected time: "8 s", "6 min". Whole minutes are rounded, not cut. */
export const roughly = (secs: number): string => lasted(secs < 60 ? Math.ceil(secs) : Math.round(secs / 60) * 60);
/** Has this PC a copy of the project already? */
const there = (project: ProjectView, p: PcView) => project.copies.some(([peer, mb]) => peer === p.peer && mb > 0);
const about = (project: ProjectView, p: PcView): string => {
  const secs = p.link?.mbit ? (project.size_mb * 8) / p.link.mbit : null;
  return secs === null ? '' : secs < 5 ? ', a few seconds' : `, about ${roughly(secs)}`;
};
/** What still has to go to this PC before a job starts. The time is only known after a first copy. */
export function toSend(project: ProjectView | undefined, p: PcView | undefined): string {
  if (!project || !p || p.mine) return '';
  return there(project, p) ? 'Only changed files are sent' : `Sends up to ${disk(project.size_mb)}${about(project, p)}`;
}
/** From this size on a person waits, so it is told before the click. */
export const BIG_MB = 100;
export const bigSend = (project: ProjectView | undefined, p: PcView | undefined): string => (project && p && !p.mine && project.size_mb >= BIG_MB && !there(project, p) ? `${disk(project.size_mb)} to send` : '');
