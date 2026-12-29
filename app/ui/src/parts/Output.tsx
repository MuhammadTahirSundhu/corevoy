import { useEffect, useRef, useState } from 'react';
import { call } from '../api/api';
import type { JobId } from '../api/types';
import { plain } from '../lib/argv';
import { useStore } from '../lib/store';
import { app, readOutput } from '../state/app';

const MAX = 20_000;
/** The last lines a job has written, as plain text. Output of another PC is never shown as anything but text. */
export function Output({ job, lines = 4, live }: { job: JobId; lines?: number; live: boolean }) {
  const [text, setText] = useState(''), buffer = useRef(''), frame = useRef(0), opened = useStore(app, (a) => a.opened);
  useEffect(() => {
    let on = true, seen = false, early = '';
    const add = (t: string) => {
      buffer.current = (buffer.current + t).slice(-MAX);
      frame.current ||= requestAnimationFrame(() => { frame.current = 0; if (on) setText(buffer.current); });
    };
    buffer.current = '';
    const off = readOutput(job, (t) => { if (seen) add(t); else early += t; });
    call('job_output', { job }).then((t) => {
      if (!on) return;
      seen = true;
      // The answer already holds what arrived just before it.
      add(early && t.endsWith(early) ? t : t + early);
    }, () => { seen = true; });
    return () => { on = false; off(); cancelAnimationFrame(frame.current); frame.current = 0; };
  }, [job, opened]);
  const last = plain(text).split('\n').filter((l) => l.trim()).slice(-lines);
  return <pre className={`out ${live ? 'live' : ''}`} style={{ minHeight: `${lines * 1.6 + 1.7}em` }}>{last.length ? last.join('\n') : live ? 'No output yet' : 'No output was kept'}</pre>;
}
