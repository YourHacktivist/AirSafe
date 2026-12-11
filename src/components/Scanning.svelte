<script lang="ts">
  import Icon from '../lib/Icon.svelte'
  import Pill from './Pill.svelte'
  import { address, describe, icon, sortDevices, title } from '../lib/display'
  import { t, tx, type Key } from '../lib/i18n'
  import { app, stopScan, verdictOf } from '../lib/state.svelte'
  import type { Lane } from '../lib/types'

  let now = $state(Date.now())
  $effect(() => {
    const id = setInterval(() => (now = Date.now()), 500)
    return () => clearInterval(id)
  })

  const elapsed = $derived(Math.max(0, Math.floor((now - app.startedAt) / 1000)))
  const clock = $derived(`${String(Math.floor(elapsed / 60)).padStart(2, '0')}:${String(elapsed % 60).padStart(2, '0')}`)
  const list = $derived(sortDevices(Object.values(app.devices), verdictOf))
  const count = (l: Lane) => list.filter((d) => d.source === l).length

  const LANES: [Lane, Key, Key][] = [
    ['lan', 'nav.lan', 'scan.lanFound'],
    ['ble', 'nav.ble', 'scan.bleNear'],
    ['wifi', 'nav.wifi', 'scan.wifiSeen'],
  ]

  /** Prefix of the i18n keys that explain each lane's error codes. */
  const ERR: Record<Lane, string> = { lan: 'neterr', ble: 'ble', wifi: 'wifi' }

  function lane(l: Lane, countKey: Key) {
    const p = app.progress[l]
    const sub = t(countKey, { n: count(l) })
    if (!app.lanes[l]) return { state: 'skip', right: t('scan.skipped'), pct: 0, sub: '' }
    if (!p) return { state: 'wait', right: t('scan.waiting'), pct: 0, sub: '' }
    if (p.error) {
      const auth = p.error === 'location-denied' || p.error === 'denied'
      const right = t(auth ? 'st.auth' : p.error === 'off' ? 'st.off' : 'scan.stopped')
      return { state: 'error', right, pct: 100, sub: t(`${ERR[l]}.${p.error}` as Key) }
    }
    if (p.finished) return { state: 'done', right: t('scan.done'), pct: 100, sub }
    const pct = p.total ? (p.done / p.total) * 100 : 0
    return { state: 'run', right: `${p.done} / ${p.total}${l === 'ble' ? ' s' : ''}`, pct, sub: tx(p.label) || sub }
  }
</script>

<main class="page">
  <div class="col scan">
    <div class="head">
      <div class="ttl">
        <h1>{t('scan.title')}</h1>
        <p class="sub mono tab clock" role="timer">{clock}</p>
      </div>
      <button class="btn" onclick={stopScan}><Icon name="stop" size={12} />{t('scan.stop')}</button>
    </div>

    <div class="lanes">
      {#each LANES as [l, name, countKey] (l)}
        {@const s = lane(l, countKey)}
        <div class="lane {s.state}">
          <div class="lt"><span class="ln">{t(name)}</span><span class="r" class:mono={s.state === 'run'}>{s.right}</span></div>
          <div class="track" role="progressbar" aria-label={t(name)} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(s.pct)}><div style:width="{s.pct}%"></div></div>
          <div class="ls">{s.sub}</div>
        </div>
      {/each}
    </div>

    <div class="list live" role="table" aria-label={t('list.label')}>
      <div class="row th" role="row">
        <span></span><span role="columnheader">{t('col.device')}</span><span role="columnheader">{t('col.address')}</span><span role="columnheader">{t('col.source')}</span><span role="columnheader">{t('col.verdict')}</span>
      </div>
      {#each list as d (d.id)}
        {@const v = verdictOf(d)}
        <div class="row" class:tint={v === 'suspect' && !d.pending} role="row">
          <span class={d.pending ? 'c-unknown' : `c-${v}`}><Icon name={icon(d)} size={18} /></span>
          <div class="min" role="cell"><span class="t1">{title(d)}</span><span class="t2">{describe(d)}</span></div>
          <span class="mono addr" role="cell">{address(d)}</span>
          <span class="src" role="cell">{t(`src.${d.source}` as Key)}</span>
          <span role="cell"><Pill {d} /></span>
        </div>
      {:else}
        <div class="empty">{t('scan.empty')}</div>
      {/each}
    </div>
  </div>
</main>

<style>
  .head .clock { font-size: 12px; }
  /* one ruled column per lane */
  .lanes { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); border-top: 1px solid var(--border-strong); border-bottom: 1px solid var(--line); }
  .lane { display: flex; flex-direction: column; gap: 8px; min-width: 0; padding: 12px 16px 12px; transition: opacity 400ms var(--ease); }
  .lane:first-child { padding-left: 0; }
  .lane + .lane { border-left: 1px solid var(--line); }
  .lane.wait, .lane.skip { opacity: 0.45; }
  .lane.done { opacity: 0.8; }
  .lt { display: flex; justify-content: space-between; align-items: baseline; gap: 8px; }
  .ln { font-size: 13.5px; font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .r { font-size: 12px; color: var(--text3); white-space: nowrap; }
  .r.mono { font-size: 11px; color: var(--text2); font-variant-numeric: tabular-nums; }
  .done .r { color: var(--text2); }
  .error .r { color: var(--chk); }
  .error .track > div { background: var(--chk-mark); }
  .ls { font-size: 12px; color: var(--text3); min-height: 18px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row { grid-template-columns: 28px minmax(0, 1fr) 150px 92px 112px; }
  .row > span:first-child { display: grid; }
  .tint { background: var(--sus-tint); }
  .min { min-width: 0; }
  .addr { font-size: 11.5px; color: var(--text2); }
  .src { font-size: 12.5px; color: var(--text2); }
  @media (max-width: 860px) {
    .lanes { grid-template-columns: 1fr; }
    .lane { padding-left: 0; padding-right: 0; }
    .lane + .lane { border-left: 0; border-top: 1px solid var(--line); }
    .row { grid-template-columns: 28px minmax(0, 1fr) 112px; }
    .addr, .src, .th span:nth-child(3), .th span:nth-child(4) { display: none; }
  }
</style>
