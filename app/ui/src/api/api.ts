import type { Answer, Method, Params } from './methods';
import type { MetricsEvent, Notice, OutputEvent, PsError, StateView } from './types';

export type Event =
  | { event: 'state'; data: StateView }
  | { event: 'metrics'; data: MetricsEvent }
  | { event: 'output'; data: OutputEvent }
  | { event: 'notice'; data: Notice }
  /** Made on this side: the line to the background program is open or lost. */
  | { event: 'line'; data: 'open' | 'lost' };

export interface Transport {
  call(method: string, params: unknown): Promise<unknown>;
  /** Called once. Sends `line: open` when calls can be made. */
  listen(on: (e: Event) => void): Promise<void>;
  /** A `corevoy://` link that opened the window. */
  onLink(on: (link: string) => void): Promise<void>;
  /** null: the person closed the folder window. */
  pickFolder(): Promise<string | null>;
  /** null: the person closed the file window. */
  pickFile(): Promise<string | null>;
  /** Opens the list of installed apps of the system. */
  openInstalledApps(): Promise<void>;
}

export class ApiError extends Error {
  constructor(readonly why: PsError) {
    super(errorText(why));
  }
}

const START: Record<PsError['code'], string> = {
  not_allowed: 'Not allowed', no_room: 'No room', not_reachable: 'Not reachable', not_found: 'Not found', bad_input: 'Please check',
  wrong_code: 'Wrong code', expired: 'Too late', not_ready: 'Not ready yet', internal: 'Something went wrong',
};
export function errorText(e: PsError): string {
  if (e.code === 'wrong_code') {
    const n = e.detail.tries_left;
    return n > 0 ? `Wrong code. ${n} ${n === 1 ? 'try' : 'tries'} left` : 'Wrong code. Ask for a new one';
  }
  const start = START[e.code] ?? START.internal;
  return e.detail ? `${start}: ${e.detail}` : start;
}
export function toPsError(x: unknown): PsError {
  if (typeof x === 'object' && x !== null && 'code' in x) return x as PsError;
  return { code: 'internal', detail: x instanceof Error ? x.message : String(x) };
}

let line: Promise<Transport> | undefined;

export function connect(): Promise<Transport> {
  line ??= import.meta.env.MODE === 'mock'
    ? import('../mock/daemon').then((m) => m.mockTransport())
    : import('./tauri').then((m) => m.tauriTransport());
  return line;
}

/** The only way the window talks to the background program. */
export async function call<M extends Method>(method: M, ...params: Params<M> extends undefined ? [] : [Params<M>]): Promise<Answer<M>> {
  const t = await connect();
  try {
    return (await t.call(method, params[0])) as Answer<M>;
  } catch (e) {
    throw new ApiError(toPsError(e));
  }
}
