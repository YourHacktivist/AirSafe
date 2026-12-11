// Builds the exported report: a self-contained printable HTML page (no external resource) and a JSON file.
import { CHECKLIST } from './checklist'
import { describe, kindLabel, title } from './display'
import { duration, t, tx, type Key } from './i18n'
import { prefs } from './prefs.svelte'
import type { Context, Device, Level, Verdict } from './types'

export interface ReportInput {
  ctx: Context | null
  /** Devices with the verdict the user sees (marked devices are "known"). */
  devices: Device[]
  scanned: boolean
  elapsedMs: number
  cancelled: boolean
  checks: { id: string; done: boolean }[]
  includeKnown: boolean
  maskMac: boolean
}

const pad = (n: number) => String(n).padStart(2, '0')

export function fileName(ext: 'html' | 'json', d = new Date()): string {
  const word = prefs.lang === 'fr' ? 'rapport' : 'report'
  return `airsafe-${word}-${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}-${pad(d.getHours())}${pad(d.getMinutes())}.${ext}`
}

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`)
const mac = (d: Device, mask: boolean) => (d.mac ? (mask ? t('doc.masked') : d.mac) : '')
const ORDER: Verdict[] = ['suspect', 'check', 'unknown', 'known']
const GROUP: Record<Verdict, Key> = { suspect: 'f.suspect', check: 'f.check', unknown: 'v.unknown', known: 'f.known' }
// Finding marks by level: sanguine, bistre, a faint encre, gravure.
const BAR: Record<Level, string> = { strong: '#e0654e', medium: '#d6a663', weak: 'rgba(33,19,84,.3)', reassuring: '#5c38a3' }

function network(c: Context | null): string {
  if (!c?.net) return t('doc.noNetwork')
  const n = c.net
  return [n.ssid ?? n.name, `${n.ip}/${n.prefix}`, n.gateway ? t('net.gateway', { g: n.gateway }) : ''].filter(Boolean).join(', ')
}

function deviceHtml(d: Device, mask: boolean): string {
  const rows: [Key, string][] = [
    ['det.source', t(d.source === 'lan' ? 'src.lan' : d.source === 'ble' ? 'src.ble' : 'src.wifi')],
    ['det.ip', d.ip ?? ''],
    ['det.mac', mac(d, mask) + (d.mac && d.macRandom && !mask ? ` (${t('det.private')})` : '')],
    ['det.ports', d.ports.join(', ')],
    ['det.signal', d.rssi != null ? `${d.rssi} dBm` : ''],
  ]
  const ev = d.evidence
    .map((e) => `<li style="--m:${BAR[e.level]}">${esc(tx(e.text))}${e.detail ? `<code>${esc(e.detail)}</code>` : ''}</li>`)
    .join('')
  return `<article class="dev v-${d.verdict}">
<h3>${esc(title(d))} <span class="pill">${esc(t(`v.${d.verdict}` as Key))}</span></h3>
<p class="sub">${esc([describe(d), kindLabel(d.kind)].filter((x, i, a) => x && a.indexOf(x) === i).join(', '))}</p>
<dl>${rows.filter((r) => r[1]).map(([k, v]) => `<dt>${esc(t(k))}</dt><dd>${esc(v)}</dd>`).join('')}</dl>
${ev ? `<ul class="ev">${ev}</ul>` : ''}</article>`
}

export function buildHtml(r: ReportInput): string {
  const now = new Date()
  const lang = prefs.lang
  const date = now.toLocaleString(lang === 'fr' ? 'fr-FR' : 'en-GB', { dateStyle: 'long', timeStyle: 'short' })
  const count = (v: Verdict) => r.devices.filter((d) => d.verdict === v).length
  const hidden = r.includeKnown ? 0 : count('known')
  const groups = ORDER.filter((v) => v !== 'known' || r.includeKnown)
    .map((v) => {
      const list = r.devices.filter((d) => d.verdict === v).sort((a, b) => title(a).localeCompare(title(b)))
      if (!list.length) return ''
      return `<h2>${esc(t(GROUP[v]))} (${list.length})</h2>${list.map((d) => deviceHtml(d, r.maskMac)).join('')}`
    })
    .join('')
  const done = r.checks.filter((c) => c.done).length
  const checks = CHECKLIST.map((c) => {
    const ok = r.checks.find((x) => x.id === c.id)?.done
    return `<li class="${ok ? 'ok' : ''}"><span>${ok ? t('doc.yes') : t('doc.no')}</span>${esc(t(c.key))}</li>`
  }).join('')
  const scan = !r.scanned ? t('doc.noScan') : t(r.cancelled ? 'doc.scanStopped' : 'doc.scanDone', { d: duration(r.elapsedMs) })

  return `<!doctype html>
<html lang="${lang}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(t('doc.title'))}</title>
<style>
*{box-sizing:border-box}
body{margin:0;background:#fff;color:#211354;font:14px/1.5 'IBM Plex Sans','Segoe UI',system-ui,sans-serif;-webkit-font-smoothing:antialiased}
main{max-width:820px;margin:0 auto;padding:40px 32px}
h1{font-size:26px;font-weight:600;line-height:1.2;margin:0 0 4px}h2{font-size:16px;font-weight:600;margin:32px 0 10px;padding-bottom:6px;border-bottom:1px solid rgba(33,19,84,.12)}
h3{font-size:14.5px;font-weight:600;margin:0 0 2px}.muted{color:#6e6490;margin:0}.sub{color:#4d4270;margin:0;font-size:13px}
code{display:block;margin-top:2px;font:12px 'IBM Plex Mono',Consolas,monospace;color:#6e6490;overflow-wrap:anywhere}
.sum{display:grid;grid-template-columns:repeat(4,1fr);margin:20px 0;border-top:1px solid rgba(33,19,84,.3);border-bottom:1px solid rgba(33,19,84,.12)}
.sum div{padding:10px 14px;border-left:1px solid rgba(33,19,84,.12);font-size:12.5px;color:#4d4270}.sum div:first-child{padding-left:0;border-left:0}
.sum b{display:block;font-size:22px;font-weight:500;line-height:1.25;color:#211354;font-variant-numeric:tabular-nums}
.meta{display:grid;grid-template-columns:120px 1fr;column-gap:12px;margin:0;font-size:13px}.meta dt,.meta dd{padding:6px 0;border-bottom:1px solid rgba(33,19,84,.12)}
.meta dt,.dev dt{color:#6e6490}.meta dd,.dev dd{margin:0}
.dev{border:1px solid rgba(33,19,84,.12);background:#fff;padding:14px 16px;margin:0 0 10px;break-inside:avoid}
.dev dl{display:grid;grid-template-columns:120px 1fr;gap:2px 12px;margin:10px 0 0;font-size:13px}.dev dd{font-family:'IBM Plex Mono',Consolas,monospace;font-size:12.5px;overflow-wrap:anywhere}
.v-suspect{border-color:rgba(181,65,43,.45)}.v-check{border-color:rgba(135,86,26,.4)}
.pill{display:inline-block;padding:3px 6px;border:1px solid currentColor;color:#6e6490;font:500 10px/1 'IBM Plex Mono',Consolas,monospace;letter-spacing:.08em;text-transform:uppercase;vertical-align:2px}
.v-suspect .pill{color:#b5412b;background:rgba(224,101,78,.08)}.v-check .pill{color:#87561a;background:rgba(214,166,99,.1)}
.ev{list-style:none;margin:10px 0 0;padding:0}.ev li{position:relative;padding:6px 0 6px 16px;border-top:1px solid rgba(33,19,84,.12);font-size:13.5px}
.ev li::before{content:'';position:absolute;left:0;top:13px;border:3px solid var(--m,rgba(33,19,84,.3))}
.ck{list-style:none;padding:0;margin:0;border-top:1px solid rgba(33,19,84,.12)}.ck li{padding:6px 0;border-bottom:1px solid rgba(33,19,84,.12)}
.ck span{display:inline-block;width:70px;color:#87561a;font-size:12px}.ck .ok span{color:#5c38a3}
ol{padding-left:20px;display:grid;gap:6px;color:#4d4270}
@media print{body{background:#fff}main{padding:0}.dev,.sum div{background:#fff}}
</style></head><body><main>
<h1>${esc(t('doc.title'))}</h1>
<p class="muted">${esc(t('doc.generated', { d: date, v: r.ctx?.version ?? '' }))}</p>
<div class="sum">
<div><b style="color:#b5412b">${count('suspect')}</b>${esc(t('stat.suspect', { n: count('suspect') }))}</div>
<div><b style="color:#87561a">${count('check')}</b>${esc(t('stat.check'))}</div>
<div><b>${count('known')}</b>${esc(t('stat.known', { n: count('known') }))}</div>
<div><b>${count('unknown')}</b>${esc(t('v.unknown'))}</div>
</div>
<dl class="meta"><dt>${esc(t('doc.network'))}</dt><dd>${esc(network(r.ctx))}</dd><dt>${esc(t('doc.scan'))}</dt><dd>${esc(scan)}</dd></dl>
${r.devices.length ? `<h2 style="border:0;margin-bottom:0">${esc(t('doc.devices'))}</h2>${groups}` : ''}
${hidden ? `<p class="muted">${esc(t('doc.hiddenKnown', { n: hidden }))}</p>` : ''}
<h2>${esc(t('doc.checklist'))}</h2>
<p class="muted" style="margin-bottom:10px">${esc(t('doc.checked', { n: done, t: r.checks.length }))}</p>
<ul class="ck">${checks}</ul>
<h2>${esc(t('found.title'))}</h2>
<ol><li>${esc(t('found.1'))}</li><li>${esc(t('found.2'))}</li><li>${esc(t('found.3'))}</li></ol>
</main></body></html>`
}

export function buildJson(r: ReportInput): string {
  const devices = r.devices
    .filter((d) => r.includeKnown || d.verdict !== 'known')
    .map((d) => ({
      id: r.maskMac && d.mac ? d.id.replace(d.mac, 'masked') : d.id,
      source: d.source,
      kind: d.kind,
      verdict: d.verdict,
      title: title(d),
      name: d.name,
      vendor: d.vendor,
      ip: d.ip,
      mac: r.maskMac ? null : d.mac,
      macRandom: d.macRandom,
      rssi: d.rssi,
      ports: d.ports,
      evidence: d.evidence.map((e) => ({ level: e.level, text: tx(e.text), detail: e.detail })),
    }))
  return JSON.stringify(
    {
      app: 'AirSafe',
      version: r.ctx?.version ?? null,
      generatedAt: new Date().toISOString(),
      lang: prefs.lang,
      network: r.ctx?.net ? { ssid: r.ctx.net.ssid, ip: r.ctx.net.ip, prefix: r.ctx.net.prefix, gateway: r.ctx.net.gateway } : null,
      scan: r.scanned ? { elapsedMs: r.elapsedMs, cancelled: r.cancelled } : null,
      devices,
      checklist: CHECKLIST.map((c) => ({ id: c.id, label: t(c.key), done: !!r.checks.find((x) => x.id === c.id)?.done })),
    },
    null,
    2,
  )
}
