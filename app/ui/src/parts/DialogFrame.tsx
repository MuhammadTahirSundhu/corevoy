import { useEffect, useRef, type ReactNode } from 'react';
import { shut } from '../state/app';

/** A field that asks for the focus gets it. Otherwise the title has it, so Enter never presses a button that nobody has looked at. */
function top(el: HTMLElement) {
  if (!document.activeElement?.matches('dialog input, dialog .term *')) el.querySelector<HTMLElement>('#dh')?.focus();
}

/** One modal window. The browser keeps the focus inside and gives it back at the end; only this layer has a blur. */
export function DialogFrame({ name, children }: { name: string; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el || el.open) return;
    el.showModal();
    top(el);
  }, []);
  // Another window in the same frame: the focus starts at the top again.
  const first = useRef(true);
  useEffect(() => {
    if (first.current) { first.current = false; return; }
    const el = ref.current;
    if (!el) return;
    if (!el.open) el.showModal();
    top(el);
  }, [name]);
  return (
    <dialog ref={ref} className={`d-${name}`} tabIndex={-1} aria-labelledby="dh" onClose={(e) => { if (e.currentTarget === ref.current && !ref.current.open) shut(); }} onCancel={(e) => { e.preventDefault(); ref.current?.close(); shut(); }}>
      <div className="din" key={name}>{children}</div>
    </dialog>
  );
}
export const Title = ({ children }: { children: ReactNode }) => <h1 id="dh" tabIndex={-1}>{children}</h1>;
