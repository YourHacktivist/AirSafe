import { t, tx, type Key } from './i18n'
import type { IconName } from './icons'
import type { Device, Kind, Verdict } from './types'

/** Device as the UI handles it. */
export type UiDevice = Device

export const RANK: Record<Verdict, number> = { unknown: 0, known: 1, check: 2, suspect: 3 }

export function kindLabel(k: Kind): string {
  return t(`k.${k}` as Key)
}

export function title(d: Device): string {
  if (d.source === 'wifi' && !d.name && !d.label) return t('d.hidden')
  return tx(d.label) || d.name || d.vendor || kindLabel(d.kind)
}

/** Shortens "Hangzhou Hikvision Digital Technology" to "Hikvision". */
export function shortVendor(v: string | null): string {
  if (!v) return ''
  const s = v
    .replace(/^(Hangzhou|Shenzhen|Guangzhou|Beijing|Shanghai|Zhejiang)\s+/i, '')
    .replace(/[\s,]+(Co\.?|Ltd\.?|Inc\.?|LLC|SAS|S\.A\.?|GmbH|Corp\.?|Corporation|Technology|Technologies|Digital|Electronics|Systems)\b\.?/gi, '')
    .trim()
  return s || v
}

/** Vendor or kind description. */
export function describe(d: Device): string {
  if (d.thisDevice) return t('v.this')
  if (d.source === 'wifi') return d.connected ? t('d.connectedNet') : tx(d.evidence[0]?.text) || d.vendor || t('d.ap')
  if (d.gateway) return t('d.gateway')
  if (d.vendor) return d.vendor
  if (d.macRandom) return t('d.private')
  return kindLabel(d.kind)
}

export function address(d: Device): string {
  if (d.source === 'lan') return d.ip ?? ''
  return d.rssi != null ? `${d.rssi} dBm` : ''
}

/** Mono secondary line of the results list. */
export function subline(d: Device): string {
  if (d.source === 'lan') return [d.ip, d.gateway ? t('d.gw') : shortVendor(d.vendor) || describe(d)].filter(Boolean).join(' · ')
  return [t(d.source === 'ble' ? 'src.ble' : 'src.wifi'), address(d), d.source === 'wifi' ? t('d.apShort') : shortVendor(d.vendor) || kindLabel(d.kind)]
    .filter(Boolean)
    .join(' · ')
}

export function icon(d: Device): IconName {
  if (d.source === 'wifi' && (d.kind === 'camera' || d.kind === 'unknown')) return 'wifi'
  return d.kind
}

export function sortDevices<T extends Device>(list: T[], verdict: (d: T) => Verdict): T[] {
  return list.sort((a, b) => RANK[verdict(b)] - RANK[verdict(a)] || title(a).localeCompare(title(b)))
}

/** Signal bars (1 to 4). */
export function bars(rssi: number | null): number {
  if (rssi == null) return 0
  return rssi >= -45 ? 4 : rssi >= -65 ? 3 : rssi >= -80 ? 2 : 1
}

/** "192.168.1.0/24" from an address and a prefix length. */
export function subnet(ip: string, prefix: number): string {
  const n = ip.split('.').reduce((a, p) => (a << 8) + Number(p), 0) >>> 0
  const mask = prefix ? (~0 << (32 - prefix)) >>> 0 : 0
  const net = (n & mask) >>> 0
  return `${[24, 16, 8, 0].map((s) => (net >>> s) & 255).join('.')}/${prefix}`
}

export function security(s: string | undefined): string {
  if (!s) return ''
  return s === 'Open' ? t('sec.Open') : s
}
