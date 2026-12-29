import { FitAddon } from '@xterm/addon-fit';
import { Terminal as Xterm } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { useEffect, useRef } from 'react';
import { call } from '../api/api';
import type { JobId } from '../api/types';
import { useStore } from '../lib/store';
import { app, readOutput, say } from '../state/app';

/** The real terminal of a job. Loaded only when it is opened. Links in the text are not clickable, and the text cannot reach the clipboard. */
export default function Terminal({ job, type }: { job: JobId; type: boolean }) {
  const box = useRef<HTMLDivElement>(null), can = useRef(type), read = useRef<() => void>(() => undefined);
  const { on: line, opened } = useStore(app, (a) => ({ on: a.line !== 'lost', opened: a.opened }));
  can.current = type && line;
  // The line was cut for a moment: what was written meanwhile is read again.
  const first = useRef(opened);
  useEffect(() => { if (opened !== first.current) { first.current = opened; read.current(); } }, [opened]);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const term = new Xterm({
      fontFamily: 'Consolas, "Cascadia Mono", monospace', fontSize: 14, cursorBlink: !matchMedia('(prefers-reduced-motion: reduce)').matches, scrollback: 5000, 
      linkHandler: { activate: () => undefined }, screenReaderMode: true, theme: { background: '#070c1a', foreground: '#c6d6f5', cursor: '#4b9bff', selectionBackground: '#2a4a8a' },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    let on = true, seen = false, early = '', typed = '', sending = false, size = '';
    const send = async () => {
      if (sending) return;
      sending = true;
      while (typed && on) {
        const data = typed;
        typed = '';
        await call('job_input', { job, data }).catch((e: unknown) => { typed = ''; if (on) say(e instanceof Error ? e.message : String(e), { bad: true }); });
      }
      sending = false;
    };
    term.onData((d) => { if (can.current) { typed += d; void send(); } });
    // A way out for people who use only the keyboard: Tab belongs to the program inside.
    term.attachCustomKeyEventHandler((e) => {
      if (e.ctrlKey && e.shiftKey && e.code === 'KeyQ') { if (e.type === 'keydown') el.closest('dialog')?.querySelector('button')?.focus(); return false; }
      return true;
    });
    const resize = () => {
      fit.fit();
      const now = `${term.cols}x${term.rows}`;
      if (can.current && now !== size) void call('resize_job', { job, cols: term.cols, rows: term.rows }).catch(() => undefined);
      size = now;
    };
    const off = readOutput(job, (t) => { if (seen) term.write(t); else early += t; });
    read.current = () => {
      seen = false; early = '';
      call('job_output', { job }).then((t) => { if (on) { seen = true; term.reset(); term.write(early && t.endsWith(early) ? t : t + early); } }, () => { seen = true; });
    };
    read.current();
    const watch = new ResizeObserver(resize);
    watch.observe(el);
    term.focus();
    return () => { on = false; off(); watch.disconnect(); term.dispose(); };
  }, [job]);
  return <div className="term" ref={box} />;
}
