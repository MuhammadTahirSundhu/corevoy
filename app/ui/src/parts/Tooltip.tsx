import { useEffect, useRef } from 'react';

/** One tooltip for the whole window. Everything with `data-tip` gets it: mouse after 450 ms, Tab almost at once, Escape closes. */
export function Tooltip() {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const tip = ref.current;
    if (!tip) return;
    let timer = 0, on: Element | null = null, walk = false;
    const hide = () => {
      clearTimeout(timer);
      on?.removeAttribute('aria-describedby');
      on = null;
      if (tip.matches(':popover-open')) tip.hidePopover();
    };
    const show = (el: Element) => {
      const text = el.getAttribute('data-tip');
      if (!el.isConnected || !text) return hide();
      tip.textContent = text;
      tip.showPopover();
      const q = el.getBoundingClientRect(), w = tip.offsetWidth, h = tip.offsetHeight;
      const x = Math.max(8, Math.min(innerWidth - w - 8, q.left + q.width / 2 - w / 2));
      const y = q.top - h - 10 > 4 ? q.top - h - 10 : Math.min(innerHeight - h - 8, q.bottom + 10);
      // In a list the next row must stay readable: beside it, if there is room.
      const beside = el.hasAttribute('data-beside') && q.right + 10 + w <= innerWidth - 8;
      tip.style.left = `${beside ? q.right + 10 : x}px`;
      tip.style.top = `${beside ? q.top + q.height / 2 - h / 2 : y}px`;
      el.setAttribute('aria-describedby', 'tip');
    };
    const plan = (e: globalThis.Event, ms: number) => {
      const el = e.target instanceof Element ? e.target.closest('[data-tip]') : null;
      if (el && el === on) return;
      hide();
      if (!el) return;
      on = el;
      timer = window.setTimeout(() => show(el), ms);
    };
    const over = (e: PointerEvent) => { if (e.pointerType !== 'touch') plan(e, 450); };
    const focus = (e: FocusEvent) => { if (walk && e.target instanceof Element && e.target.matches(':focus-visible')) plan(e, 150); };
    const key = (e: KeyboardEvent) => {
      // Only a walk with the keyboard shows tooltips, not a focus that the app itself moves.
      walk = ['Tab', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key);
      if (e.key !== 'Escape' || !tip.matches(':popover-open')) return;
      hide();
      // The first Escape only closes the tooltip, the second one the dialog.
      e.preventDefault();
      e.stopPropagation();
    };
    const all: [string, (e: never) => void][] = [['pointerover', over], ['focusin', focus], ['focusout', hide], ['pointerdown', hide], ['keydown', key]];
    all.forEach(([n, f]) => document.addEventListener(n, f as EventListener, true));
    addEventListener('blur', hide);
    return () => {
      all.forEach(([n, f]) => document.removeEventListener(n, f as EventListener, true));
      removeEventListener('blur', hide);
      clearTimeout(timer);
    };
  }, []);
  return <div ref={ref} id="tip" role="tooltip" popover="manual" />;
}
