import { api } from './api'
import { type UiDevice } from './display'
import { t } from './i18n'
import { load, save } from './prefs.svelte'
import { CHECKLIST } from './checklist'
import { buildHtml, buildJson, fileName, type ReportInput } from './report'
import type { BleState, Context, Lane, Progress, Verdict, WifiState } from './types'

export type Page = 'overview' | 'lan' | 'ble' | 'wifi' | 'checklist' | 'about'
export type Phase = 'idle' | 'scanning' | 'done'
type Lanes = Record<Lane, boolean>

export const BLE_SECONDS = 20

export const app = $state({
  ctx: null as Context | null,
  devices: {} as Record<string, UiDevice>,
  progress: {} as Partial<Record<Lane, Progress>>,
  lanes: { lan: false, ble: false, wifi: false } as Lanes,
  phase: 'idle' as Phase,
  startedAt: 0,
  elapsedMs: 0,
  cancelled: false,
  page: 'overview' as Page,
  deep: false,
  known: load<string[]>('airsafe.known', []),
  checks: load<Record<string, boolean>>('airsafe.checklist', {}),
  report: load('airsafe.report', { known: true, mask: false }),
  toast: null as null | { text: string; path?: string; id: number },
  wifiAt: 0,
  refreshing: false,
  locating: null as string | null,
  /** Device to select when opening the Bluetooth page. */
  bleSel: null as string | null,
})

export const verdictOf = (d: UiDevice): Verdict => (app.known.includes(d.id) ? 'known' : d.verdict)
export const isMarked = (d: UiDevice) => app.known.includes(d.id)

export function lanesFor(c: Context | null): Lanes {
  return { lan: !!c?.net && !c.netError, ble: c?.ble === 'ready', wifi: c?.wifi === 'ready' }
}

let toastTimer = 0
export function toast(text: string, path?: string) {
  clearTimeout(toastTimer)
  app.toast = { text, path, id: Date.now() }
  toastTimer = window.setTimeout(() => (app.toast = null), path ? 8000 : 3500)
}

export async function readContext() {
  try {
    app.ctx = await api.context()
  } catch {
    /* keep the previous context */
  }
}

export async function init() {
  await api.subscribe({
    device: (d) => {
      const prev = app.devices[d.id]
      // Locator updates come from a fresh listening session: they carry the live signal
      // but may lack data the scan already merged, so they never lower a verdict.
      if (prev && d.source === 'ble' && app.phase !== 'scanning' && d.score < prev.score) {
        prev.rssi = d.rssi
        prev.lastSeen = d.lastSeen
      } else {
        app.devices[d.id] = prev ? { ...d, firstSeen: Math.min(prev.firstSeen, d.firstSeen) } : d
      }
    },
    progress: (p) => {
      app.progress[p.lane] = p
      if (p.lane === 'wifi' && p.finished) {
        app.refreshing = false
        if (!p.error) app.wifiAt = Date.now()
        else if (app.ctx) app.ctx.wifi = p.error as WifiState
      }
      if (p.lane === 'ble' && p.error && app.ctx) app.ctx.ble = p.error as BleState
    },
    done: (s) => {
      app.phase = 'done'
      app.elapsedMs = s.elapsedMs
      app.cancelled = s.cancelled
      if (s.cancelled) for (const d of Object.values(app.devices)) d.pending = false
    },
  })
  await readContext()
  // The user may come back from Windows settings: read the context again.
  window.addEventListener('focus', () => app.phase !== 'scanning' && readContext())
}

export async function startScan(only?: Lane) {
  const l = lanesFor(app.ctx)
  const lanes: Lanes = only ? { lan: false, ble: false, wifi: false, [only]: l[only] } : l
  if (!lanes.lan && !lanes.ble && !lanes.wifi) return
  if (!only) app.devices = {}
  app.progress = {}
  app.lanes = lanes
  app.phase = 'scanning'
  app.startedAt = Date.now()
  app.cancelled = false
  if (!only) app.page = 'overview'
  try {
    await api.startScan({ ...lanes, deep: app.deep, bleSeconds: BLE_SECONDS })
  } catch {
    app.phase = Object.keys(app.devices).length ? 'done' : 'idle'
    toast(t('toast.scanError'))
  }
}

export const stopScan = () => api.cancelScan().catch(() => {})

export async function openLocationSettings() {
  await api.openLocationSettings().catch(() => false)
  await readContext()
}

export async function refreshWifi() {
  app.refreshing = true
  const started = Date.now()
  try {
    await api.refreshWifi()
    // Networks missing from this reading are out of range now.
    if (app.progress.wifi?.finished && !app.progress.wifi.error) {
      for (const [id, d] of Object.entries(app.devices)) if (d.source === 'wifi' && d.lastSeen < started) delete app.devices[id]
    }
  } catch {
    app.refreshing = false
  }
}

export function toggleKnown(id: string) {
  app.known = app.known.includes(id) ? app.known.filter((k) => k !== id) : [...app.known, id]
  save('airsafe.known', app.known)
}

export function toggleCheck(id: string) {
  app.checks[id] = !app.checks[id]
  save('airsafe.checklist', app.checks)
}

export function saveReportOptions() {
  save('airsafe.report', app.report)
}

export async function exportReport(kind: 'html' | 'json') {
  const input: ReportInput = {
    ctx: app.ctx,
    devices: Object.values(app.devices).map((d) => ({ ...d, verdict: verdictOf(d) })),
    scanned: app.phase === 'done',
    elapsedMs: app.elapsedMs,
    cancelled: app.cancelled,
    checks: CHECKLIST.map((c) => ({ id: c.id, done: !!app.checks[c.id] })),
    includeKnown: app.report.known,
    maskMac: app.report.mask,
  }
  const content = kind === 'html' ? buildHtml(input) : buildJson(input)
  try {
    const path = await api.saveReport(fileName(kind), content)
    toast(t('toast.saved'), path)
  } catch {
    toast(t('toast.error'))
  }
}
