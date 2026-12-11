<script lang="ts">
  import Icon from '../lib/Icon.svelte'
  import Bars from './Bars.svelte'
  import Pill from './Pill.svelte'
  import { describe, icon, security, sortDevices, title } from '../lib/display'
  import { clock, t, type Key } from '../lib/i18n'
  import { app, openLocationSettings, readContext, refreshWifi, verdictOf } from '../lib/state.svelte'

  const all = $derived(sortDevices(Object.values(app.devices).filter((d) => d.source === 'wifi'), verdictOf))
  const state = $derived(app.ctx?.wifi ?? 'ready')
  const withSec = $derived(all.some((d) => d.security))

  async function retry() {
    await readContext()
    if (app.ctx?.wifi === 'ready') refreshWifi()
  }
  async function settings() {
    await openLocationSettings()
    if (app.ctx?.wifi === 'ready') refreshWifi()
  }
</script>

<main class="page">
  <section class="col">
    <div class="head">
      <div class="ttl">
        <h1>{t('nav.wifi')}</h1>
        {#if all.length}
          <p class="sub">{t('wifi.count', { n: all.length })}{#if app.wifiAt}, {t('wifi.at', { t: clock(app.wifiAt) })}{/if}</p>
        {/if}
      </div>
      <button class="btn" disabled={state !== 'ready' || app.refreshing || app.phase === 'scanning'} onclick={refreshWifi}>
        <Icon name="refresh" size={14} spin={app.refreshing} />{t('wifi.refresh')}
      </button>
    </div>
    <p class="muted intro">{t('wifi.intro')}</p>

    {#if state !== 'ready'}
      <div class="notice" role="status">
        <span class="ni"><Icon name="info" /></span>
        <p class="grow">{t(`wifi.${state}` as Key)}</p>
        <div class="acts">
          {#if state === 'location-denied'}
            <button class="btn warn" onclick={settings}>{t('act.openSettings')}<Icon name="external" size={13} /></button>
          {/if}
          <button class="btn quiet" onclick={retry}>{t('act.retry')}</button>
        </div>
      </div>
    {/if}

    <div class="list" class:live={app.phase === 'scanning' || app.refreshing} role="table" aria-label={t('nav.wifi')}>
      <div class="row th" class:sec={withSec} role="row">
        <span></span><span role="columnheader">{t('col.network')}</span><span role="columnheader" class="ap">{t('col.ap')}</span><span role="columnheader">{t('col.signal')}</span>
        {#if withSec}<span role="columnheader">{t('col.security')}</span>{/if}<span role="columnheader">{t('col.verdict')}</span>
      </div>
      {#each all as d (d.id)}
        {@const v = verdictOf(d)}
        <div class="row" class:sec={withSec} class:tint={v === 'suspect'} role="row">
          <span class="c-{v} ico"><Icon name={icon(d)} size={18} /></span>
          <div class="min" role="cell"><span class="t1" class:hidden={!d.name && !d.label}>{title(d)}</span><span class="t2">{describe(d)}</span></div>
          <span class="mono val ap" role="cell">{d.mac ?? ''}</span>
          <span class="sig" role="cell"><Bars rssi={d.rssi} tone={v} /><span class="mono tab val">{d.rssi ?? ''}</span></span>
          {#if withSec}<span class="txt" role="cell">{security(d.security)}</span>{/if}
          <span role="cell"><Pill {d} /></span>
        </div>
      {:else}
        <div class="empty">{t('wifi.empty')}</div>
      {/each}
    </div>
    <p class="faint foot">{t('wifi.foot')}</p>
  </section>
</main>

<style>
  .grow { flex: 1 1 240px; min-width: 0; }
  .intro { max-width: 720px; font-size: 13px; line-height: 1.5; }
  .foot { max-width: 720px; font-size: 12px; line-height: 1.5; }
  /* warning box: square, hairline in the to-check ink */
  .notice { display: flex; flex-wrap: wrap; align-items: center; gap: 10px 12px; padding: 10px 10px 10px 14px; border: 1px solid var(--chk-border); background: var(--warn-card); }
  .notice p { font-size: 12.5px; color: var(--text); }
  .ni { display: grid; color: var(--chk); }
  .acts { display: flex; gap: 8px; }
  .btn.warn { border-color: var(--chk-border); color: var(--chk); }
  .row { grid-template-columns: 22px minmax(0, 1fr) 140px 84px 112px; }
  .row.sec { grid-template-columns: 22px minmax(0, 1fr) 140px 84px 72px 112px; }
  .tint { background: var(--sus-tint); }
  .ico { display: grid; }
  .min { min-width: 0; }
  .hidden { color: var(--text2); font-weight: 400; }
  .val { font-size: 11px; color: var(--text2); }
  .sig { display: flex; align-items: center; gap: 8px; }
  .txt { font-size: 12px; color: var(--text2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  @media (max-width: 860px) {
    .row, .row.sec { grid-template-columns: 22px minmax(0, 1fr) 84px 112px; }
    .ap, .txt, .th.sec span:nth-child(5) { display: none; }
  }
</style>
