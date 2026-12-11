<script lang="ts">
  import Pill from './Pill.svelte'
  import Detail from './Detail.svelte'
  import { address, describe, kindLabel, shortVendor, sortDevices, subnet, title, type UiDevice } from '../lib/display'
  import { arrowNav } from '../lib/listnav'
  import { t, type Key } from '../lib/i18n'
  import { app, exportReport, startScan, verdictOf } from '../lib/state.svelte'
  import type { Verdict } from '../lib/types'

  let { mode }: { mode: 'results' | 'lan' } = $props()

  type Filter = 'all' | 'suspect' | 'check' | 'known'
  const FILTERS: [Filter, Key][] = [['all', 'f.all'], ['suspect', 'f.suspect'], ['check', 'f.check'], ['known', 'f.known']]
  let filter = $state<Filter>('all')
  let q = $state('')
  let sel = $state<string | null | undefined>(undefined)

  const all = $derived(sortDevices(Object.values(app.devices).filter((d) => mode === 'results' || d.source === 'lan'), verdictOf))
  const count = (v: Verdict) => all.filter((d) => !d.pending && verdictOf(d) === v).length
  const query = $derived(q.trim().toLowerCase())
  const matches = (d: UiDevice) => !query || [title(d), d.vendor, d.name, d.ip, d.mac].some((x) => x?.toLowerCase().includes(query))
  const shown = $derived(all.filter((d) => (filter === 'all' || (!d.pending && verdictOf(d) === filter)) && matches(d)))
  const current = $derived(sel ? app.devices[sel] : undefined)

  $effect(() => {
    if (sel === undefined && all.length) sel = (all.find((d) => verdictOf(d) === 'suspect') ?? all[0]).id
  })

  const net = $derived(app.ctx?.net)
  // Results summary: the scanned network, then the stop notice when the scan was cancelled.
  const summary = $derived(
    [net ? `${net.ssid ?? net.name}, ${subnet(net.ip, net.prefix)}` : '', app.cancelled ? t('res.stopped') : ''].filter(Boolean).join(' · '),
  )

  /** Secondary line of a row: vendor for the LAN, source and vendor or kind otherwise. */
  function second(d: UiDevice): string {
    if (d.source === 'lan') return d.thisDevice || d.gateway ? describe(d) : shortVendor(d.vendor) || describe(d)
    return [t(d.source === 'ble' ? 'src.ble' : 'src.wifi'), d.source === 'wifi' ? t('d.apShort') : shortVendor(d.vendor) || kindLabel(d.kind)].join(' · ')
  }

  // Escape clears the search without closing the detail panel.
  function searchKey(e: KeyboardEvent) {
    if (e.key === 'Escape' && q) {
      q = ''
      e.stopPropagation()
    }
  }
</script>

<main class="page">
  <section class="col">
    <div class="head">
      {#if mode === 'results'}
        <div class="ttl">
          <h1>{t('res.title')}</h1>
          {#if summary}<p class="sub">{summary}</p>{/if}
        </div>
        <button class="btn" onclick={() => startScan()}>{t('res.rerun')}</button>
        <button class="btn primary" onclick={() => exportReport('html')}>{t('res.export')}</button>
      {:else}
        <div class="ttl">
          <h1>{t('nav.lan')}</h1>
          {#if net && all.length}<p class="sub">{t('lan.sub', { n: all.length, net: subnet(net.ip, net.prefix) })}</p>{/if}
        </div>
      {/if}
    </div>

    {#if mode === 'results'}
      <div class="stats">
        <div class="stat"><b class="c-suspect">{count('suspect')}</b><span>{t('stat.suspect', { n: count('suspect') })}</span></div>
        <div class="stat"><b class="c-check">{count('check')}</b><span>{t('stat.check')}</span></div>
        <div class="stat"><b>{count('known')}</b><span>{t('stat.known', { n: count('known') })}</span></div>
      </div>
    {/if}

    {#if all.length}
      <div class="tools">
        <div class="segs" role="group" aria-label={t('f.label')}>
          {#each FILTERS as [f, key] (f)}
            <button class="seg" aria-pressed={filter === f} onclick={() => (filter = f)}>{t(key)}<span class="n">{f === 'all' ? all.length : count(f)}</span></button>
          {/each}
        </div>
        <label class="search">
          <svg class="ic" viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"><circle cx="10.5" cy="10.5" r="6.5" /><path d="M15.5 15.5l5 5" /></svg>
          <input type="search" bind:value={q} aria-label={t('f.label')} placeholder={t('f.label')} spellcheck="false" autocomplete="off" onkeydown={searchKey} />
        </label>
      </div>
      <div class="list" class:live={app.phase === 'scanning'} role="listbox" tabindex="-1" aria-label={t('list.label')} onkeydown={(e) => arrowNav(e, shown.map((d) => d.id), sel, (id) => (sel = id))}>
        <div class="row th" aria-hidden="true">
          <span>{t('col.device')}</span><span class="ad">{t('col.address')}</span><span class="sc"></span><span>{t('col.verdict')}</span>
        </div>
        {#each shown as d (d.id)}
          {@const v = verdictOf(d)}
          <button class="row v-{v}" class:on={sel === d.id} data-id={d.id} role="option" aria-selected={sel === d.id} onclick={() => (sel = d.id)}>
            <span class="min"><span class="t1">{title(d)}</span><span class="t2">{second(d)}</span></span>
            <span class="ad mono tab">{address(d)}</span>
            <span class="sc">
              {#if !d.pending}
                <span class="track" aria-hidden="true"><span class="m-{v}" style:width="{Math.max(d.score, 2)}%"></span></span>
                <span class="mono tab">{d.score}</span>
              {/if}
            </span>
            <span class="vd"><Pill {d} /></span>
          </button>
        {:else}
          <div class="empty">{t('list.empty')}</div>
        {/each}
      </div>
    {:else}
      <div class="list empty">
        <p>{t('list.none')}</p>
        {#if app.phase === 'idle'}<button class="btn go" onclick={() => (app.page = 'overview')}>{t('list.goHome')}</button>{/if}
      </div>
    {/if}
  </section>

  {#if current}
    <Detail d={current} onclose={() => (sel = null)} />
  {/if}
</main>

<style>
  /* The column is a size container so rows drop columns when the detail panel narrows it. */
  .col { container-type: inline-size; }
  .tools { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .tools .segs { align-self: center; }
  .search { flex: 1 1 180px; min-width: 150px; height: 32px; padding: 0 10px; border: 1px solid var(--border-strong); border-radius: 0; display: flex; align-items: center; gap: 8px; color: var(--text3); transition: border-color 150ms var(--ease); }
  .search:hover { border-color: var(--text3); }
  .search:focus-within { outline: 2px solid var(--amethyste); outline-offset: 2px; }
  .search .ic { width: 14px; height: 14px; }
  .search input { flex: 1; min-width: 0; height: 100%; padding: 0; border: 0; border-radius: 0; outline: 0; background: none; color: var(--text); font: 400 12.5px/1 var(--font); user-select: text; }
  .search input::placeholder { color: var(--text3); opacity: 1; }
  .row { grid-template-columns: minmax(0, 1.7fr) minmax(0, 1fr) 88px 116px; }
  .min { min-width: 0; }
  .ad { min-width: 0; font-size: 12px; color: var(--text2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .th .ad { font: inherit; color: inherit; }
  .sc { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .sc .track { display: block; flex: 1; min-width: 0; }
  .sc .track > span { display: block; height: 3px; background: var(--border-strong); }
  .sc .track > .m-suspect { background: var(--sus); }
  .sc .track > .m-check { background: var(--chk-mark); }
  .sc .mono { width: 22px; flex: none; text-align: right; font-size: 11.5px; color: var(--text2); }
  .vd { display: flex; min-width: 0; }
  .list:focus { outline: none; }
  .go { margin-top: 12px; }
  @container (max-width: 500px) {
    .row { grid-template-columns: minmax(0, 1.7fr) minmax(0, 1fr) 116px; }
    .sc { display: none; }
  }
  @container (max-width: 360px) {
    .row { grid-template-columns: minmax(0, 1fr) 116px; }
    .ad { display: none; }
  }
</style>
