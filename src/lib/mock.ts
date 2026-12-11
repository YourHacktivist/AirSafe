// Simulated backend for running the UI in a plain browser. Loaded lazily by api.ts only outside Tauri.
import type { Context, Device, Evidence, Lane, Level, Progress, ScanOptions, Txt, WifiState } from './types'
import { EV } from './types'

type Dev = Device & { security?: string }
type Cb = (payload: unknown) => void

const subs = new Map<string, Set<Cb>>()
const emit = (ev: string, p: unknown) => subs.get(ev)?.forEach((cb) => cb(structuredClone(p)))

let wifiState: WifiState = 'location-denied'
let timers: number[] = []
let locTimer = 0
let startedAt = 0
const known = new Map<string, Dev>()

const ctx = (): Context => ({
  version: '2.0.0',
  os: 'windows',
  portable: false,
  net: { name: 'Wi-Fi', index: 12, kind: 'wifi', ip: '192.168.1.24', prefix: 24, gateway: '192.168.1.254', ssid: 'Freebox-7A3C2' },
  netError: null,
  hosts: 254,
  truncated: false,
  ble: 'ready',
  bleAdapter: 'Intel Wireless Bluetooth',
  wifi: wifiState,
})

const T = (fr: string, en: string): Txt => ({ fr, en })
const E = (level: Level, fr: string, en: string, detail: string | null = null): Evidence => ({ level, text: T(fr, en), detail })

function dev(p: Partial<Dev> & Pick<Dev, 'id' | 'source' | 'kind' | 'verdict'>): Dev {
  const now = Date.now()
  return {
    score: 0, label: null, name: null, vendor: null, ip: null, mac: null, macRandom: false, rssi: null, ports: [],
    evidence: [], web: null, gateway: false, thisDevice: false, connected: false, pending: false,
    firstSeen: now, lastSeen: now, ...p,
  }
}

// [delay in ms, device]. Some LAN devices first appear as pending, then get their verdict.
function script(): [number, Dev][] {
  const cam = dev({
    id: 'lan:192.168.1.37', source: 'lan', kind: 'camera', verdict: 'suspect', score: 92,
    label: T('Caméra IP probable', 'Probable IP camera'), vendor: 'Hangzhou Hikvision Digital Technology',
    ip: '192.168.1.37', mac: '04:03:12:5A:7F:10', ports: [80, 554, 8000], web: 'http://192.168.1.37',
    evidence: [
      E('strong', 'Le port 554 répond au protocole RTSP utilisé pour les flux vidéo.', 'Port 554 answers the RTSP protocol used for video streams.', 'RTSP/1.0 401 Unauthorized'),
      E('strong', "L'appareil se déclare émetteur vidéo ONVIF.", 'The device announces itself as an ONVIF video transmitter.', 'NetworkVideoTransmitter'),
      E('medium', "La carte réseau provient d'un fabricant de vidéosurveillance.", 'The network card comes from a video surveillance maker.'),
      E('medium', 'Le port 8000 correspond au service propriétaire Hikvision.', 'Port 8000 matches the proprietary Hikvision service.'),
    ],
  })
  const plug = dev({
    id: 'lan:192.168.1.41', source: 'lan', kind: 'iot', verdict: 'known', score: 8,
    label: T('Prise connectée Tuya', 'Tuya smart plug'), vendor: 'Espressif', ip: '192.168.1.41', mac: 'A4:CF:12:9E:30:5B', ports: [6668],
    evidence: [E('reassuring', 'Le port 6668 correspond au protocole local des prises Tuya.', 'Port 6668 matches the local protocol of Tuya plugs.', 'tuya-local 3.3')],
  })
  const tag = dev({
    id: 'ble:7C:4A:91:0E:22:D8', source: 'ble', kind: 'tracker', verdict: 'check', score: 60,
    label: T('AirTag éloigné de son propriétaire', 'AirTag away from its owner'), name: 'AirTag', vendor: 'Apple',
    mac: '7C:4A:91:0E:22:D8', macRandom: true, rssi: -61, firstSeen: Date.now() - 14 * 60_000,
    evidence: [
      E('medium', "Le traceur annonce l'état « éloigné de son propriétaire ».", 'The tracker reports that it is away from its owner.', 'Find My, status 0x10'),
      E('weak', "Le signal reste stable pendant toute la durée de l'écoute.", 'The signal stays steady for the whole listening time.'),
    ],
  })
  const tuya = dev({
    id: 'ble:DC:23:4E:8A:01:7F', source: 'ble', kind: 'iot', verdict: 'check', score: 45,
    label: T("Objet Tuya en attente d'appairage", 'Tuya device waiting to be paired'), vendor: 'Tuya', mac: 'DC:23:4E:8A:01:7F', rssi: -74,
    evidence: [E('medium', 'Peut être une caméra, une prise ou un capteur.', 'Could be a camera, a plug or a sensor.', 'service 0xFD50')],
  })
  return [
    [300, dev({ id: 'lan:192.168.1.254', source: 'lan', kind: 'router', verdict: 'known', name: 'Freebox', vendor: 'Freebox SAS', ip: '192.168.1.254', mac: 'F4:CA:E5:11:7A:3C', ports: [80, 443], web: 'http://192.168.1.254', gateway: true, evidence: [E('reassuring', 'Passerelle du réseau, fournie par le fournisseur d\'accès.', 'Network gateway, supplied by the internet provider.')] })],
    [500, dev({ id: 'lan:192.168.1.24', source: 'lan', kind: 'this-device', verdict: 'known', name: 'DESKTOP-4K7Q2', vendor: 'Intel', ip: '192.168.1.24', mac: '9C:B6:D0:4A:18:E2', thisDevice: true })],
    [800, dev({ id: 'wifi:F4:CA:E5:11:7A:3C', source: 'wifi', kind: 'router', verdict: 'known', name: 'Freebox-7A3C2', vendor: 'Freebox SAS', mac: 'F4:CA:E5:11:7A:3C', rssi: -39, connected: true, security: 'WPA3' })],
    [1000, dev({ id: 'wifi:C8:47:8C:3A:91:0C', source: 'wifi', kind: 'camera', verdict: 'suspect', score: 80, name: 'IPC-8F21A3', mac: 'C8:47:8C:3A:91:0C', rssi: -58, security: 'Open', evidence: [E('strong', "Nom typique d'une caméra en mode point d'accès", 'Name typical of a camera in access point mode', 'IPC-XXXXXX'), E('medium', 'Réseau ouvert, sans mot de passe.', 'Open network, no password.')] })],
    [1200, dev({ id: 'wifi:48:3F:DA:0B:22:71', source: 'wifi', kind: 'camera', verdict: 'check', score: 40, name: 'MV-3B9C20', mac: '48:3F:DA:0B:22:71', rssi: -81, security: 'WPA2', evidence: [E('medium', 'Préfixe utilisé par certaines caméras V380', 'Prefix used by some V380 cameras', 'MV-')] })],
    [1500, dev({ id: 'wifi:DA:12:65:6B:40:8E', source: 'wifi', kind: 'printer', verdict: 'known', name: 'DIRECT-6B-HP OfficeJet 8020', vendor: 'HP', mac: 'DA:12:65:6B:40:8E', rssi: -71, security: 'WPA2', evidence: [E('reassuring', 'Imprimante en Wi-Fi Direct', 'Printer in Wi-Fi Direct mode')] })],
    [1700, dev({ id: 'wifi:3C:58:5D:2E:91:F0', source: 'wifi', kind: 'router', verdict: 'known', name: 'Livebox-91F0', vendor: 'Orange', mac: '3C:58:5D:2E:91:F0', rssi: -84, security: 'WPA2', evidence: [E('reassuring', "Box d'un logement voisin", 'Router of a neighbouring home')] })],
    [1900, dev({ id: 'wifi:0A:1B:6C:44:D2:19', source: 'wifi', kind: 'unknown', verdict: 'unknown', mac: '0A:1B:6C:44:D2:19', macRandom: true, rssi: -86, security: 'WPA2', evidence: [E('weak', 'Nom non diffusé, fabricant inconnu', 'Name not broadcast, unknown maker')] })],
    [2200, dev({ id: 'ble:5E:90:3A:C1:77:04', source: 'ble', kind: 'phone', verdict: 'known', name: 'iPhone', vendor: 'Apple', mac: '5E:90:3A:C1:77:04', macRandom: true, rssi: -41, evidence: [E('reassuring', 'Annonce de proximité Apple', 'Apple proximity advertisement')] })],
    [2600, { ...cam, verdict: 'unknown', pending: true, evidence: [], label: null, ports: [80] }],
    [3100, dev({ id: 'lan:192.168.1.12', source: 'lan', kind: 'phone', verdict: 'known', label: T('Téléphone', 'Phone'), ip: '192.168.1.12', mac: '6E:21:B7:03:9A:44', macRandom: true, evidence: [E('weak', 'Adresse MAC privée, typique des téléphones récents.', 'Private MAC address, typical of recent phones.')] })],
    [3600, tuya],
    [4200, tag],
    [4800, { ...plug, verdict: 'unknown', pending: true, label: T('Module Espressif', 'Espressif module'), evidence: [] }],
    [5300, dev({ id: 'ble:E1:0B:72:5C:9D:33', source: 'ble', kind: 'audio', verdict: 'known', name: 'Galaxy Buds2', vendor: 'Samsung', mac: 'E1:0B:72:5C:9D:33', rssi: -63, evidence: [E('reassuring', 'Écouteurs Samsung', 'Samsung earbuds')] })],
    [6000, { ...cam, pending: true, evidence: cam.evidence.slice(0, 2) }],
    [6600, dev({ id: 'lan:192.168.1.30', source: 'lan', kind: 'tv', verdict: 'known', label: T('Téléviseur Samsung', 'Samsung TV'), vendor: 'Samsung Electronics', ip: '192.168.1.30', mac: '8C:79:F5:2B:60:1D', ports: [7000, 8001, 8008], web: null, evidence: [E('reassuring', 'Diffusion AirPlay et Cast', 'AirPlay and Cast receiver', '_airplay._tcp, _googlecast._tcp')] })],
    [7400, dev({ id: 'ble:42:D7:0F:88:15:6A', source: 'ble', kind: 'unknown', verdict: 'unknown', label: T('Appareil sans nom', 'Unnamed device'), mac: '42:D7:0F:88:15:6A', macRandom: true, rssi: -88, evidence: [E('weak', 'Aucune signature reconnue', 'No known signature')] })],
    [8600, cam],
    [10200, plug],
  ]
}

function progress(lane: Lane, done: number, total: number, label: Txt | null, finished = false, error: string | null = null) {
  emit(EV.progress, { lane, done, total, label, finished, error } satisfies Progress)
}

function push(d: Dev) {
  const prev = known.get(d.id)
  const now = Date.now()
  const next = { ...d, firstSeen: prev?.firstSeen ?? d.firstSeen, lastSeen: now }
  known.set(d.id, next)
  emit(EV.device, next)
}

const later = (ms: number, fn: () => void) => timers.push(window.setTimeout(fn, ms))

function startScan(opts: ScanOptions) {
  timers.forEach(clearTimeout)
  timers = []
  known.clear()
  startedAt = Date.now()
  const lanes: Lane[] = (['lan', 'ble', 'wifi'] as Lane[]).filter((l) => opts[l])
  for (const [ms, d] of script()) if (opts[d.source] && (d.source !== 'wifi' || wifiState === 'ready')) later(ms, () => push(d))

  if (opts.lan) {
    for (let i = 0; i <= 22; i++) {
      const done = Math.min(254, Math.round((i / 22) * 254))
      const host = 1 + ((done * 7) % 253)
      later(i * 500, () => progress('lan', done, 254, i < 22 ? T(`Examen des ports de 192.168.1.${host}`, `Checking ports of 192.168.1.${host}`) : null, i === 22))
    }
  }
  if (opts.ble) {
    const total = opts.bleSeconds
    for (let i = 0; i <= 12; i++) later(i * 1000, () => progress('ble', Math.round((i / 12) * total), total, null, i === 12))
  }
  if (opts.wifi) {
    if (wifiState !== 'ready') later(200, () => progress('wifi', 0, 0, null, true, 'location-denied'))
    else for (let i = 0; i <= 4; i++) later(i * 600, () => progress('wifi', i, 4, null, i === 4))
  }
  const end = lanes.length ? 12_200 : 100
  later(end, () => emit(EV.done, { elapsedMs: Date.now() - startedAt, cancelled: false }))
}

function locate(id: string | null) {
  clearInterval(locTimer)
  if (!id) return
  let step = 0
  locTimer = window.setInterval(() => {
    const d = known.get(id)
    if (!d || d.rssi == null) return
    step++
    // Slow approach with noise, as if the user walks towards the device.
    const target = -46 - 4 * Math.sin(step / 9)
    const base = d.rssi + (target - d.rssi) * 0.08
    push({ ...d, rssi: Math.round(base + (Math.random() - 0.5) * 6) })
  }, 700)
}

function refreshWifi() {
  if (wifiState !== 'ready') {
    progress('wifi', 0, 0, null, true, 'location-denied')
    return
  }
  for (let i = 0; i <= 3; i++) {
    later(i * 450, () => {
      if (i === 3) {
        for (const d of known.values()) if (d.source === 'wifi') push({ ...d, rssi: (d.rssi ?? -80) + Math.round((Math.random() - 0.5) * 6) })
        if (![...known.values()].some((d) => d.source === 'wifi')) for (const [, d] of script()) if (d.source === 'wifi') push(d)
      }
      progress('wifi', i, 3, null, i === 3)
    })
  }
}

export const mock = {
  async listen(event: string, cb: Cb) {
    if (!subs.has(event)) subs.set(event, new Set())
    subs.get(event)!.add(cb)
    return () => subs.get(event)?.delete(cb)
  },
  async invoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
    await new Promise((r) => setTimeout(r, 40))
    switch (cmd) {
      case 'context':
        return ctx()
      case 'start_scan':
        return startScan(args.opts as ScanOptions)
      case 'cancel_scan':
        timers.forEach(clearTimeout)
        timers = []
        emit(EV.done, { elapsedMs: Date.now() - startedAt, cancelled: true })
        return
      case 'locate':
        return locate(args.id as string | null)
      case 'refresh_wifi':
        return refreshWifi()
      case 'open_location_settings':
        wifiState = 'ready'
        return true
      case 'open_sentry':
        window.open('https://sentry-agency.com', '_blank', 'noopener')
        return
      case 'open_web':
        window.open(String(args.url), '_blank', 'noopener')
        return
      case 'save_report': {
        const name = String(args.name)
        if (!/^[\x20-\x7e]+\.(html|json)$/.test(name)) throw new Error('invalid name')
        ;(window as unknown as Record<string, unknown>).__airsafeReport = args.content
        return `C:\\Users\\Voyageur\\Documents\\AirSafe\\${name}`
      }
      case 'reveal':
        return
      default:
        throw new Error(`unknown command ${cmd}`)
    }
  },
}
