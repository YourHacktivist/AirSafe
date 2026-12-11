// The only module that talks to Tauri. Outside Tauri (plain browser, `vite` dev server)
// it loads a simulated backend from ./mock.ts on demand, so production never ships it.
import { invoke as tauriInvoke } from '@tauri-apps/api/core'
import { listen as tauriListen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type { Context, Device, Progress, ScanDone, ScanOptions } from './types'
import { EV } from './types'

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

interface Backend {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>
  listen<T>(event: string, cb: (payload: T) => void): Promise<() => void>
}

let backend: Promise<Backend> | undefined
function be(): Promise<Backend> {
  backend ??= inTauri
    ? Promise.resolve({
        invoke: <T>(cmd: string, args?: Record<string, unknown>) => tauriInvoke<T>(cmd, args),
        listen: <T>(event: string, cb: (p: T) => void) => tauriListen<T>(event, (e) => cb(e.payload)),
      })
    : import('./mock').then((m) => m.mock as Backend)
  return backend
}

const call = async <T>(cmd: string, args?: Record<string, unknown>) => (await be()).invoke<T>(cmd, args)
let locateQueue: Promise<void> = Promise.resolve()

export const api = {
  context: () => call<Context>('context'),
  startScan: (opts: ScanOptions) => call<void>('start_scan', { opts }),
  cancelScan: () => call<void>('cancel_scan'),
  // Serialized: a stop followed by a start must reach the backend in that order.
  locate: (id: string | null) => (locateQueue = locateQueue.catch(() => {}).then(() => call<void>('locate', { id }))),
  refreshWifi: () => call<void>('refresh_wifi'),
  openLocationSettings: () => call<boolean>('open_location_settings'),
  openWeb: (url: string) => call<void>('open_web', { url }),
  openSentry: () => call<void>('open_sentry'),
  saveReport: (name: string, content: string) => call<string>('save_report', { name, content }),
  reveal: (path: string) => call<void>('reveal', { path }),

  async subscribe(h: { device: (d: Device) => void; progress: (p: Progress) => void; done: (d: ScanDone) => void }) {
    const b = await be()
    await Promise.all([b.listen(EV.device, h.device), b.listen(EV.progress, h.progress), b.listen(EV.done, h.done)])
  },
}

export const win = {
  minimize: () => inTauri && getCurrentWindow().minimize(),
  toggleMaximize: () => inTauri && getCurrentWindow().toggleMaximize(),
  close: () => (inTauri ? getCurrentWindow().close() : undefined),
  show: () => inTauri && getCurrentWindow().show(),
}
