import { useEffect, useRef } from 'react';
import { set, useUi } from '../state/app';
import { Button } from './controls';

export function Toast() {
  const toast = useUi((u) => u.toast), ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el || !toast) return;
    if (el.matches(':popover-open')) el.hidePopover();
    el.showPopover();
    const id = setTimeout(() => { if (el.matches(':popover-open')) el.hidePopover(); set({ toast: null }); }, toast.undo ? 7000 : toast.bad ? 6000 : 3500);
    return () => clearTimeout(id);
  }, [toast]);
  return (
    <div ref={ref} id="toast" popover="manual" className={toast?.bad ? 'bad' : ''}>
      <span role={toast?.bad ? 'alert' : 'status'}>{toast?.text}</span>
      {toast?.undo && <Button run={async () => { set({ toast: null }); await toast.undo?.(); }} tip="Takes the last step back.">Undo</Button>}
    </div>
  );
}
