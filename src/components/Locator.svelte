<script lang="ts">
  import { untrack } from 'svelte'
  import Icon from '../lib/Icon.svelte'
  import { api } from '../lib/api'
  import { kindLabel, title } from '../lib/display'
  import { clock, t } from '../lib/i18n'
  import { app, verdictOf } from '../lib/state.svelte'

  let { id, onclose }: { id: string; onclose: () => void } = $props()

  const WINDOW = 30_000
  const d = $derived(app.devices[id])
  const tone = $derived(d ? verdictOf(d) : 'unknown')

  let ema = $state<number | null>(null)
  let hist = $state<{ t: number; v: number }[]>([])
  let now = $state(Date.now())

  // Continuous listening for this device while the locator is open.
  $effect(() => {
    const target = id
    app.locating = target
    api.locate(target).catch(() => {})
    const tick = setInterval(() => (now = Date.now()), 1000)
    return () => {
      clearInterval(tick)
      app.locating = null
      api.locate(null).catch(() => {})
    }
  })

  // Exponential moving average of the RSSI, one sample per advertisement.
  $effect(() => {
    const r = d?.rssi
    void d?.lastSeen
    if (r == null) return
    untrack(() => {
      ema = ema == null ? r : ema + 0.3 * (r - ema)
      const ts = Date.now()
      hist = [...hist.filter((p) => ts - p.t <= WINDOW), { t: ts, v: ema }]
    })
  })

  const clamp = (x: number) => Math.min(1, Math.max(0, x))
  const level = $derived(ema == null ? null : ema >= -55 ? 'loc.close' : ema >= -70 ? 'loc.near' : 'loc.far')
  const pct = $derived(ema == null ? 0 : clamp((ema + 85) / 45) * 100)
  const pts = $derived(
    hist
      .filter((p) => now - p.t <= WINDOW)
      .map((p) => `${(300 - ((now - p.t) / WINDOW) * 300).toFixed(1)},${(63 - clamp((p.v + 100) / 70) * 62).toFixed(1)}`)
      .join(' '),
  )
  const trend = $derived.by(() => {
    if (hist.length < 2) return 'loc.flat'
    const diff = hist[hist.length - 1].v - hist[0].v
    return diff > 3 ? 'loc.up' : diff < -3 ? 'loc.down' : 'loc.flat'
  })
  const silent = $derived(d ? Math.floor((now - d.lastSeen) / 1000) : 0)
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

{#if d}
  <aside class="aside loc {tone}" aria-label={t('loc.label')}>
    <div class="top">
      <span class="tc"><Icon name="locate" /></span>
      <h2>{t('loc.label')}</h2>
      <button class="x" aria-label={t('loc.closeBtn')} onclick={onclose}><Icon name="close" size={14} /></button>
    </div>
    <div class="big" aria-live="polite">
      <span class="reading">{ema == null ? '--' : Math.round(ema)}</span><span class="mono faint unit">dBm</span>
      <span class="lvl tc">{level ? t(level) : t('loc.wait')}</span>
    </div>
    <div class="scale">
      <div class="track meter"><div style:width="{pct}%"></div><i style="left: 33%"></i><i style="left: 66%"></i></div>
      <div class="marks"><span>{t('loc.far')}</span><span>{t('loc.near')}</span><span>{t('loc.close')}</span></div>
    </div>
    <svg viewBox="0 0 300 64" role="img" aria-label={t('loc.chart', { trend: t(trend) })} preserveAspectRatio="none">
      <path d="M0 63.5H300M0 32H300" stroke="var(--line)" stroke-width="1" vector-effect="non-scaling-stroke" />
      {#if pts}<polyline points={pts} fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" stroke-linecap="round" vector-effect="non-scaling-stroke" />{/if}
    </svg>
    <p class="muted">{t(d.kind === 'tracker' ? 'loc.howTracker' : 'loc.how')}</p>
    {#if silent >= 10}<p class="tc">{t('loc.lost', { n: silent })}</p>{/if}
    <dl class="kv">
      <dt>{t('loc.device')}</dt><dd>{title(d)}</dd>
      <dt>{t('loc.signature')}</dt><dd>{d.vendor || kindLabel(d.kind)}</dd>
      <dt>{t('loc.first')}</dt><dd class="mono">{clock(d.firstSeen)}</dd>
    </dl>
    {#if d.kind === 'tracker'}<p class="faint">{t('loc.tip')}</p>{/if}
  </aside>
{/if}

<style>
  /* --tone colours text, --mark colours the meter and the chart line. */
  .loc { --tone: var(--text); --mark: var(--text2); }
  .loc.suspect { --tone: var(--sus-text); --mark: var(--sus); }
  .loc.check { --tone: var(--chk); --mark: var(--chk-mark); }
  .tc { color: var(--tone); display: inline-flex; }
  .top { display: flex; align-items: center; gap: 8px; }
  h2 { flex: 1; min-width: 0; }
  .x { width: 26px; height: 26px; margin-right: -6px; padding: 0; border: 0; border-radius: 0; background: transparent; color: var(--text3); display: grid; place-items: center; }
  .x:hover { color: var(--text); background: var(--hover); }
  .big { display: flex; align-items: baseline; gap: 8px; padding-top: 14px; border-top: 1px solid var(--border-strong); }
  .reading { font: 500 44px/1 var(--font); font-variant-numeric: tabular-nums; letter-spacing: -0.01em; }
  .unit { font-size: 11px; }
  .lvl { margin-left: auto; font-size: 13px; font-weight: 500; }
  .scale { display: flex; flex-direction: column; gap: 6px; }
  .meter { position: relative; }
  .meter > div { background: var(--mark); }
  .meter i { position: absolute; top: 0; width: 1px; height: 3px; background: var(--panel); }
  .marks { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); font-size: 11.5px; color: var(--text3); }
  .marks span:nth-child(2) { text-align: center; }
  .marks span:last-child { text-align: right; }
  svg { width: 100%; height: 64px; color: var(--mark); overflow: visible; }
  p { font-size: 12.5px; line-height: 1.5; }
</style>
