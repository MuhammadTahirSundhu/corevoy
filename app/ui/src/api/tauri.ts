import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Event, Transport } from './api';

/** The Rust side (src-tauri) holds the named pipe. It passes lines on and does not look for meaning in them. */
export function tauriTransport(): Transport {
  return {
    call: (method, params) => invoke('call', { method, params: params ?? null }),
    async listen(on) {
      await listen<Event>('daemon', (e) => on(e.payload));
      // The line may have opened before we listened.
      if (await invoke<boolean>('line_open')) on({ event: 'line', data: 'open' });
    },
    async onLink(on) {
      await listen<string>('link', (e) => on(e.payload));
      const waiting = await invoke<string | null>('take_link');
      if (waiting) on(waiting);
    },
    pickFolder: () => invoke<string | null>('pick_folder'),
    pickFile: () => invoke<string | null>('pick_file'),
    openInstalledApps: () => invoke('open_installed_apps'),
  };
}
