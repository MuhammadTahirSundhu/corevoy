import type { ReactNode } from 'react';

/** Thin line drawings, 24 x 24. */
const ICONS = {
  live: 'M4 15a8 8 0 1116 0M12 15l4-5M3 19h18',
  term: 'M5 4h14a2 2 0 012 2v12a2 2 0 01-2 2H5a2 2 0 01-2-2V6a2 2 0 012-2zM7 9l3 3-3 3M12.5 15H17',
  run: 'M7 4.5v15l12-7.5z',
  disk: 'M5.500 5h13A2.500 2.500 0 0121 7.500v9a2.500 2.500 0 01-2.500 2.500h-13A2.500 2.500 0 013 16.500v-9A2.500 2.500 0 015.500 5zM3 14h18M7 16.500h.01M10.500 16.500h.01',
  share: 'M12 3v9M6.5 7a8 8 0 1011 0',
  team: 'M15 6a3 3 0 11-6 0 3 3 0 016 0zM8 17a3 3 0 11-6 0 3 3 0 016 0zM22 17a3 3 0 11-6 0 3 3 0 016 0zM10.5 8.6L6.6 14.4M13.5 8.6l3.9 5.8M8 17h8',
  gear: 'M15.2 12a3.2 3.2 0 11-6.4 0 3.2 3.2 0 016.4 0zM12 2.8v3M12 18.2v3M2.8 12h3M18.2 12h3M5.5 5.5l2.1 2.1M16.4 16.4l2.1 2.1M18.5 5.5l-2.1 2.1M7.6 16.4l-2.1 2.1',
  net: 'M21 12a9 9 0 11-18 0 9 9 0 0118 0zM3 12h18M12 3c5 5 5 13 0 18M12 3c-5 5-5 13 0 18',
  awake: 'M16 12a4 4 0 11-8 0 4 4 0 018 0zM12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2',
  plug: 'M8 3v5M16 3v5M6 8h12v3a6 6 0 01-12 0zM12 17v4',
  down: 'M12 4v10M7 9l5 5 5-5M5 20h14',
  pc: 'M5 5h14a2 2 0 012 2v7a2 2 0 01-2 2H5a2 2 0 01-2-2V7a2 2 0 012-2zM9 20h6M12 16v4',
  history: 'M3.5 12a8.5 8.5 0 108.5-8.500A9 9 0 005 7M4.500 3v4.500H9M12 7.500V12l3 2',
  lock: 'M7 11h10a2 2 0 012 2v5a2 2 0 01-2 2H7a2 2 0 01-2-2v-5a2 2 0 012-2zM8 11V8a4 4 0 018 0v3',
  agent: 'M12 3l2.2 6.300L20.500 11.500l-6.300 2.200L12 20l-2.200-6.300L3.500 11.500l6.300-2.200zM19 3v4M17 5h4',
  flask: 'M9.500 3h5M10.500 3v6.500L5 18.500A1.700 1.700 0 006.500 21h11a1.700 1.700 0 001.500-2.500L13.500 9.500V3M7.800 15h8.400',
  cube: 'M12 3l8 4.500v9L12 21l-8-4.500v-9zM4 7.500l8 4.500 8-4.500M12 12v9',
  chip: 'M8 6h8a2 2 0 012 2v8a2 2 0 01-2 2H8a2 2 0 01-2-2V8a2 2 0 012-2zM10 10h4v4h-4zM9 2.500V6M15 2.500V6M9 18v3.500M15 18v3.500M2.500 9H6M2.500 15H6M18 9h3.500M18 15h3.500',
  folder: 'M3 7a2 2 0 012-2h4l2 2.500h8a2 2 0 012 2V17a2 2 0 01-2 2H5a2 2 0 01-2-2z',
  jobs: 'M9 6h11M9 12h11M9 18h11M4 6h.1M4 12h.1M4 18h.1',
  plus: 'M12 5v14M5 12h14',
  bell: 'M6 16V11a6 6 0 0112 0v5l1.500 2h-15zM10 21h4',
  shield: 'M12 3l7 3v5c0 5-3 8-7 10-4-2-7-5-7-10V6zM8.500 12l2.500 2.500 4.500-5',
  plan: 'M5 6h14a2 2 0 012 2v9a2 2 0 01-2 2H5a2 2 0 01-2-2V8a2 2 0 012-2zM3 10.500h18M7 15h4',
  file: 'M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6',
  split: 'M12 21v-7L5 7V3M12 14l7-7V3',
  check: 'M5 12.500l4.500 5L19 7',
  person: 'M16 8a4 4 0 11-8 0 4 4 0 018 0zM4.500 21c.5-4.500 3.500-7 7.500-7s7 2.500 7.500 7',
  theme: 'M21 12a9 9 0 11-18 0 9 9 0 0118 0zM12 3v18M15 5v14M18 8v8',
  copy: 'M9 9h10v11H9zM5 15V4h10',
  battery: 'M4 8h14v8H4zM18 11h2.500v2H18M7 11v2M10 11v2',
} as const;
export type IconName = keyof typeof ICONS;

export function Icon({ name, className = '' }: { name: string; className?: string }): ReactNode {
  return (
    <svg className={`i ${className}`} viewBox="0 0 24 24" aria-hidden="true">
      <path d={ICONS[name as IconName] ?? ICONS.run} />
    </svg>
  );
}
