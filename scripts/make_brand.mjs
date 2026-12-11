// Generates the AirSafe logo and renders the README banners.
//
// Run: npm run brand
// Writes src/assets/logo.svg (used by the app and `npx tauri icon src/assets/logo.svg`) and docs/logo-engraved.svg
// (the hatched version shown on the banner), then renders
// docs/banner.html to docs/banner-dark.png and docs/banner-light.png at 2x through the DevTools protocol of
// a headless Chrome or Edge (set CHROME to its path if it is not found). Needs Node 22 or later.
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const docs = join(root, 'docs')

// The logo, in the Sentry inks: an encre shield with an inner vélin outline, a radar and a sanguine centre. Points were measured on the original
// 1223 x 1286 artwork and made symmetric about x = 605 (left half listed, right half mirrored).
const INK = '#211354', PAPER = '#f1ece4', ORANGE = '#e0654e', HATCH = '#4a2c8f'
const AXIS = 605, CX = 605, CY = 586
const TOP = [[605, 97], [578, 120], [552.5, 140], [524.5, 160], [491.5, 180], [455, 200], [413.5, 220], [364.5, 240], [302, 260], [235, 279]]
const SIDE = [[235, 279], [226.5, 320], [220, 360], [215.5, 400], [212, 440], [210.5, 480], [210, 520], [212.5, 560], [216, 600],
  [222.5, 640], [232.5, 680], [244.5, 720], [260.5, 760], [280.5, 800], [305, 840], [335, 880], [369, 920], [408.5, 960],
  [455.5, 1000], [510.5, 1040], [577.5, 1080], [605, 1092]]
const BAND_TOP = [[605, 182], [560, 212.5], [500, 247], [450, 270.5], [400, 289], [300, 320], [284, 325]]
const BAND_SIDE = [[284, 325], [277.5, 360], [271.75, 400], [268.75, 440], [267.5, 480], [267.5, 520], [269.75, 560], [274.25, 600],
  [281.5, 640], [291.75, 680], [306.75, 720], [326.25, 760], [351, 800], [381.5, 840], [418.5, 880], [462, 920], [513, 960],
  [573.75, 1000], [605, 1017]]
const RING = 260, INNER = 167, SWEEP = -38 // degrees, 0 = east, negative = up

const n = (v) => +v.toFixed(1)
const pt = ([x, y]) => `${n(x)} ${n(y)}`
const mirror = (pts) => pts.map(([x, y]) => [2 * AXIS - x, y]).reverse()
const polar = (deg, r) => [CX + r * Math.cos((deg * Math.PI) / 180), CY + r * Math.sin((deg * Math.PI) / 180)]

// Catmull-Rom spline through the points, as cubic Bezier commands (the first point is the current point).
function spline(pts) {
  let d = ''
  for (let i = 0; i < pts.length - 1; i++) {
    const [p1, p2] = [pts[i], pts[i + 1]]
    const p0 = i > 0 ? pts[i - 1] : [2 * p1[0] - p2[0], 2 * p1[1] - p2[1]]
    const p3 = i + 2 < pts.length ? pts[i + 2] : [2 * p2[0] - p1[0], 2 * p2[1] - p1[1]]
    const c1 = [p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6]
    const c2 = [p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6]
    d += `C${pt(c1)} ${pt(c2)} ${pt(p2)}`
  }
  return d
}
const outline = (top, side) => `M${pt(top[0])}${spline(top)}${spline(side)}${spline(mirror(side))}${spline(mirror(top))}Z`

// engraved: fine diagonal hatching inside the band, like an intaglio print (banner and large sizes only).
function logo(engraved = false) {
  // Angular fade of the sweep: stacked wedges ending on the sweep line, so the opacity grows linearly with the angle.
  const steps = 26, from = -90, peak = 0.97
  let wedges = '', before = 0
  for (let k = 0; k < steps; k++) {
    const after = (peak * (k + 1)) / steps
    const a = from + (k * (SWEEP - from)) / steps
    wedges += `<path d="M${CX} ${CY}L${pt(polar(a, RING))}A${RING} ${RING} 0 0 1 ${pt(polar(SWEEP, RING))}Z" fill-opacity="${((after - before) / (1 - before)).toFixed(3)}"/>`
    before = after
  }
  const [sx, sy] = polar(SWEEP, RING)
  const r = RING + 7
  let lines = ''
  if (engraved) {
    const dx = Math.cos(-Math.PI / 9), dy = Math.sin(-Math.PI / 9)
    for (let o = -560; o <= 560; o += 13) {
      const [x, y] = [CX - dy * o, CY + dx * o]
      lines += `M${n(x - dx * 700)} ${n(y - dy * 700)}L${n(x + dx * 700)} ${n(y + dy * 700)}`
    }
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="75 64 1060 1060" width="512" height="512">` +
    `<path d="${outline(TOP, SIDE)}" fill="${INK}"/>` +
    (engraved ? `<clipPath id="band"><path d="${outline(BAND_TOP, BAND_SIDE)}"/></clipPath><path clip-path="url(#band)" d="${lines}" stroke="${HATCH}" stroke-width="4.5"/>` : '') +
    `<path d="${outline(BAND_TOP, BAND_SIDE)}" fill="none" stroke="${PAPER}" stroke-width="24"/>` +
    `<g fill="${PAPER}">${wedges}</g>` +
    `<g fill="none" stroke="${PAPER}" stroke-width="14"><circle cx="${CX}" cy="${CY}" r="${RING}"/><circle cx="${CX}" cy="${CY}" r="${INNER}"/>` +
    `<path d="M${CX} ${CY - r}V${CY + r}M${CX - r} ${CY}H${CX + r}M${CX} ${CY}L${n(sx)} ${n(sy)}" stroke-width="13"/></g>` +
    `<circle cx="${CX}" cy="${CY}" r="66" fill="${PAPER}"/><circle cx="${CX}" cy="${CY}" r="52" fill="${ORANGE}"/></svg>\n`
}
mkdirSync(join(root, 'src', 'assets'), { recursive: true })
writeFileSync(join(root, 'src', 'assets', 'logo.svg'), logo())
writeFileSync(join(docs, 'logo-engraved.svg'), logo(true))
if (process.argv.includes('--logo-only')) process.exit(0)

const browser = [
  process.env.CHROME,
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser',
].find((p) => p && existsSync(p))
if (!browser) throw new Error('Chrome or Edge not found: set CHROME to its path')

const profile = mkdtempSync(join(tmpdir(), 'airsafe-brand-'))
const chrome = spawn(browser, ['--headless=new', '--disable-gpu', '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'])
try {
  const port = await new Promise((ok, ko) => {
    let log = ''
    chrome.stderr.on('data', (d) => {
      log += d
      const m = log.match(/DevTools listening on ws:\/\/[^:]+:(\d+)\//)
      if (m) ok(m[1])
    })
    chrome.on('exit', () => ko(new Error(`browser exited: ${log}`)))
  })
  const page = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.type === 'page')
  const ws = new WebSocket(page.webSocketDebuggerUrl)
  await new Promise((ok) => ws.addEventListener('open', ok, { once: true }))
  let id = 0
  const waiting = new Map()
  const events = new Map()
  ws.addEventListener('message', (e) => {
    const msg = JSON.parse(e.data)
    if (msg.id) waiting.get(msg.id)?.(msg)
    else events.get(msg.method)?.()
  })
  const send = (method, params = {}) => new Promise((ok, ko) => {
    waiting.set(++id, (m) => (m.error ? ko(new Error(`${method}: ${m.error.message}`)) : ok(m.result)))
    ws.send(JSON.stringify({ id, method, params }))
  })
  const once = (method) => new Promise((ok) => events.set(method, ok))

  await send('Page.enable')
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 400, deviceScaleFactor: 2, mobile: false })
  await send('Emulation.setDefaultBackgroundColorOverride', { color: { r: 0, g: 0, b: 0, a: 0 } })
  for (const theme of ['dark', 'light']) {
    const url = pathToFileURL(join(docs, 'banner.html')).href + (theme === 'light' ? '?light' : '')
    const loaded = once('Page.loadEventFired')
    const nav = await send('Page.navigate', { url })
    // On failure Chrome shows its own error page and still fires the load event: never capture it.
    if (nav.errorText) throw new Error(`${url}: ${nav.errorText}`)
    await loaded
    const { result } = await send('Runtime.evaluate', {
      expression: 'document.fonts.ready.then(() => [...document.images].every((i) => i.complete && i.naturalWidth > 0))',
      awaitPromise: true,
      returnByValue: true,
    })
    if (result.value !== true) throw new Error(`${url}: an image (the logo) did not load`)
    const shot = await send('Page.captureScreenshot', { format: 'png', clip: { x: 0, y: 0, width: 1280, height: 400, scale: 1 } })
    const file = join(docs, `banner-${theme}.png`)
    writeFileSync(file, Buffer.from(shot.data, 'base64'))
    console.log(`banner-${theme}.png: ${Math.round(shot.data.length * 0.75 / 1024)} KiB`)
  }
  ws.close()
} finally {
  chrome.kill()
  await new Promise((ok) => setTimeout(ok, 300))
  rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 })
}
