import type { DiskChoice, SetupCheck } from '../api/types';
import { SPACE } from '../lib/system';
import { disk } from '../lib/units';
import { Button } from './controls';
import { Icon } from './Icon';

/** The disk with the most room is the first one, and it is chosen until the person takes another. */
export const byRoom = (c: SetupCheck | null) => [...(c?.disks ?? [])].sort((a, b) => b.free_mb - a.free_mb);

/** Which disk the closed place for the jobs of others goes to. It is asked once, before the installation. */
export function Disks({ list, chosen, choose }: { list: DiskChoice[]; chosen: string; choose: (letter: string) => void }) {
  const here = list.find((d) => d.here);
  return (
    <>
      <p className="soft">The {SPACE} goes here and stays here.{here ? ` Corevoy itself is on ${here.letter}` : ''}</p>
      <div className="disks" role="group" aria-label="Disks of this PC">
        {list.map((d, i) => {
          const full = d.total_mb > 0 ? Math.min(1, Math.max(0, 1 - d.free_mb / d.total_mb)) : 0;
          return (
            <Button key={d.letter} run={() => choose(d.letter)} aria-pressed={d.letter === chosen} data-beside="" tip="It cannot be moved to another disk later.">
              <Icon name={d.letter === chosen ? 'check' : 'disk'} /><span><b>{d.letter}</b> {d.name}</span>
              <span className="soft">{i === 0 && list.length > 1 ? 'Most room · ' : ''}{disk(d.free_mb)} free of {disk(d.total_mb)}</span>
              <span className="used" role="img" aria-label={`${Math.round(full * 100)} percent full`}><u style={{ transform: `scaleX(${full})` }} /></span>
            </Button>
          );
        })}
      </div>
    </>
  );
}
