// Mirror of src-tauri/src/model.rs (what the backend sends) and of the IPC contract in lib.rs.

export type Lang = 'fr' | 'en'
export interface Txt { fr: string; en: string }

export type Source = 'lan' | 'ble' | 'wifi'
export type Kind =
  | 'camera' | 'tracker' | 'router' | 'phone' | 'computer' | 'tv' | 'speaker' | 'printer'
  | 'iot' | 'audio' | 'wearable' | 'nas' | 'console' | 'this-device' | 'unknown'
/** Ordered from least to most worrying. */
export type Verdict = 'unknown' | 'known' | 'check' | 'suspect'
export type Level = 'strong' | 'medium' | 'weak' | 'reassuring'

export interface Evidence { level: Level; text: Txt; detail: string | null }

export interface Device {
  /** `lan:192.168.1.37`, `ble:AA:BB:..`, `wifi:AA:BB:..` */
  id: string
  source: Source
  kind: Kind
  verdict: Verdict
  score: number
  /** What the device probably is ("Caméra IP probable"). */
  label: Txt | null
  /** Name published by the device itself (host name, BLE name, SSID). */
  name: string | null
  vendor: string | null
  ip: string | null
  mac: string | null
  macRandom: boolean
  rssi: number | null
  ports: number[]
  evidence: Evidence[]
  /** Web interface the user can open. */
  web: string | null
  gateway: boolean
  thisDevice: boolean
  connected: boolean
  /** Wi-Fi security of an access point ("WPA2", "Open"). Absent for other sources. */
  security?: string
  /** Still being examined. */
  pending: boolean
  firstSeen: number
  lastSeen: number
}

export interface NetIface {
  name: string
  index: number
  kind: 'wifi' | 'ethernet' | 'other'
  ip: string
  prefix: number
  gateway: string | null
  ssid: string | null
}

export type BleState = 'ready' | 'off' | 'no-adapter' | 'denied' | 'unsupported'
export type WifiState = 'ready' | 'location-denied' | 'no-adapter' | 'off' | 'unsupported'
export type NetError = 'disconnected' | 'link-local' | 'virtual-only' | 'not-private'

/** Result of the `context` command. */
export interface Context {
  version: string
  os: 'windows' | 'macos' | 'linux' | string
  portable: boolean
  net: NetIface | null
  netError: NetError | null
  /** Number of addresses the LAN sweep will cover. */
  hosts: number
  /** True when the subnet is larger than what AirSafe scans (/22 cap). */
  truncated: boolean
  ble: BleState
  bleAdapter: string | null
  wifi: WifiState
}

export interface ScanOptions {
  lan: boolean
  ble: boolean
  wifi: boolean
  /** Extended port list. */
  deep: boolean
  /** Bluetooth listening time in seconds. */
  bleSeconds: number
}

export type Lane = 'lan' | 'ble' | 'wifi'

/** Payload of the `scan:progress` event. */
export interface Progress {
  lane: Lane
  done: number
  total: number
  /** Short status line ("Examen des ports de 192.168.1.41"). */
  label: Txt | null
  finished: boolean
  /** Set when the lane stopped early (e.g. `location-denied`, `no-adapter`). */
  error: string | null
}

/** Payload of the `scan:done` event. */
export interface ScanDone { elapsedMs: number; cancelled: boolean }

/** Event names. `scan:device` carries a Device (upsert by id). */
export const EV = {
  device: 'scan:device',
  progress: 'scan:progress',
  done: 'scan:done',
} as const
