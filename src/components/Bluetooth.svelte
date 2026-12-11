<script lang="ts">
  import Icon from '../lib/Icon.svelte'
  import Bars from './Bars.svelte'
  import Pill from './Pill.svelte'
  import Locator from './Locator.svelte'
  import { describe, icon, sortDevices, title } from '../lib/display'
  import { arrowNav } from '../lib/listnav'
  import { t, type Key } from '../lib/i18n'
  import { app, startScan, verdictOf } from '../lib/state.svelte'
  import type { Kind } from '../lib/types'

  type Filter = 'all' | 'trackers' | 'iot' | 'personal'
  const GROUPS: Record<Exclude<Filter, 'all'>, Kind[]> = {
    trackers: ['tracker'],
    iot: ['iot', 'camera', 'speaker', 'tv', 'printer', 'nas', 'router'],
    personal: ['phone', 'audio', 'wearable', 'computer', 'console', 'this-device'],
  }
  const FILTERS: [Filter, Key][] = [['all', 'f.all'], ['trackers', 'f.trackers'], ['iot', 'f.iot'], ['personal', 'f.personal']]

  let filter = $state<Filter>('all')
  let sel = $state<string | null>(app.bleSel)
  app.bleSel = null

  const all = $derived(sortDevices(Object.values(app.devices).filter((d) => d.source === 'ble'), verdictOf))
  const inGroup = (f: Filter, k: Kind) => f === 'all' || GROUPS[f].includes(k)
  const shown = $derived(all.filter((d) => inGroup(filter, d.kind)))
  const scanning = $derived(app.phase === 'scanning' && app.lanes.ble && !app.progress.ble?.finished)
  const listening = $derived(scanning || app.locating != null)
  const bleState = $derived(app.ctx?.ble ?? 'ready')

  function sub(d: (typeof all)[number]) {
    const min = Math.floor((d.lastSeen - d.firstSeen) / 60_000)
    return min >= 1 ? `${describe(d)}, ${t('d.seenFor', { n: min })}` : describe(d)
  }
</script>

<main class="page">
  <section class="col ble">
    <div class="head">
      <div class="ttl">
        <h1>{t('nav.ble')}</h1>
        <p class="sub listen" class:on={listening}><span class="led"></span>{t(listening ? 'bt.listening' : 'bt.idle')}</p>
      </div>
      {#if sel}
        <button class="btn" onclick={() => (sel = null)}>{t('bt.stop')}</button>
      {:else if !scanning && app.phase !== 'scanning'}
        <button class="btn" disabled={bleState !== 'ready'} onclick={() => startScan('ble')}>{t('bt.listen')}</button>
      {/if}
    </div>

    {#if bleState !== 'ready'}
      <p class="notice"><span class="ni"><Icon name="info" /></span><span>{t(`ble.${bleState}` as Key)}</span></p>
    {/if}

    {#if all.length}
      <div class="segs" role="group" aria-label={t('f.label')}>
        {#each FILTERS as [f, key] (f)}
          <button class="seg" aria-pressed={filter === f} onclick={() => (filter = f)}>{t(key)}<span class="n">{all.filter((d) => inGroup(f, d.kind)).length}</span></button>
        {/each}
      </div>
      <div class="list" class:live={app.phase === 'scanning'} role="listbox" tabindex="-1" aria-label={t('list.label')} onkeydown={(e) => arrowNav(e, shown.map((d) => d.id), sel, (id) => (sel = id))}>
        {#each shown as d (d.id)}
          {@const v = verdictOf(d)}
          <button class="row v-{v}" class:on={sel === d.id} data-id={d.id} role="option" aria-selected={sel === d.id} onclick={() => (sel = d.id)}>
            <span class="c-{v} ico"><Icon name={icon(d)} size={18} /></span>
            <span class="min"><span class="t1">{title(d)}</span><span class="t2">{sub(d)}</span></span>
            <span class="sig"><Bars rssi={d.rssi} tone={v} /><span class="mono tab rssi">{d.rssi ?? '--'} dBm</span></span>
            <span class="vd"><Pill {d} /></span>
          </button>
        {:else}
          <div class="empty">{t('list.empty')}</div>
        {/each}
      </div>
    {:else}
      <div class="list empty">{scanning ? t('scan.empty') : t('list.none')}</div>
    {/if}
  </section>

  {#if sel}
    {#key sel}
      <Locator id={sel} onclose={() => (sel = null)} />
    {/key}
  {/if}
</main>

<style>
  /* The column is a size container so rows can drop the verdict when the locator narrows it. */
  .ble { container-type: inline-size; }
  .listen { display: flex; align-items: center; gap: 8px; }
  .listen.on { color: var(--text2); }
  .led { width: 6px; height: 6px; flex: none; background: var(--border-strong); }
  .listen.on .led { background: var(--ok); animation: blink 1.6s ease-in-out infinite; }
  .notice { display: flex; align-items: flex-start; gap: 10px; padding: 10px 14px; border: 1px solid var(--chk-border); background: var(--warn-card); font-size: 12.5px; }
  .ni { display: grid; color: var(--chk); }
  .row { grid-template-columns: 22px minmax(0, 1fr) 92px 112px; }
  .ico { display: grid; }
  .min { min-width: 0; }
  .sig { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .rssi { font-size: 11px; color: var(--text2); white-space: nowrap; }
  .vd { display: flex; min-width: 0; }
  @container (max-width: 460px) {
    .row { grid-template-columns: 22px minmax(0, 1fr) 92px; }
    .vd { display: none; }
  }
  @keyframes blink { 50% { opacity: 0.4; } }
</style>
