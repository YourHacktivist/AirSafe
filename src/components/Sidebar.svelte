<script lang="ts">
  import Icon from '../lib/Icon.svelte'
  import { CHECKLIST } from '../lib/checklist'
  import { t, type Key } from '../lib/i18n'
  import { app, verdictOf, type Page } from '../lib/state.svelte'

  // Page ids double as icon names (see lib/icons.ts).
  const items: [Exclude<Page, 'checklist' | 'about'>, Key][] = [
    ['overview', 'nav.overview'],
    ['lan', 'nav.lan'],
    ['ble', 'nav.ble'],
    ['wifi', 'nav.wifi'],
  ]

  const list = $derived(Object.values(app.devices))
  const counts = $derived({
    lan: list.filter((d) => d.source === 'lan').length,
    ble: list.filter((d) => d.source === 'ble').length,
    wifi: list.filter((d) => d.source === 'wifi').length,
  } as Record<string, number>)
  const suspects = $derived(list.some((d) => verdictOf(d) === 'suspect'))
  const checked = $derived(CHECKLIST.filter((c) => app.checks[c.id]).length)
  const net = $derived(app.ctx?.net)
  const gw = $derived.by(() => {
    const g = net?.gateway
    if (!g || !net) return ''
    const a = g.split('.')
    return a.slice(0, 3).join('.') === net.ip.split('.').slice(0, 3).join('.') ? `.${a[3]}` : g
  })
</script>

<nav aria-label={t('nav.label')}>
  <div class="cap head">{t('nav.analysis')}</div>
  {#each items as [page, key] (page)}
    <button class="nav" aria-current={app.page === page ? 'page' : undefined} onclick={() => (app.page = page)}>
      <Icon name={page} />
      <span class="grow lbl">{t(key)}</span>
      {#if page === 'overview'}
        {#if suspects}<span class="dot" role="img" aria-label={t('nav.suspects')}></span>{/if}
      {:else if counts[page]}
        <span class="mono tab n">{counts[page]}</span>
      {/if}
    </button>
  {/each}
  <div class="cap head tools">{t('nav.tools')}</div>
  <button class="nav" aria-current={app.page === 'checklist' ? 'page' : undefined} onclick={() => (app.page = 'checklist')}>
    <Icon name="checklist" />
    <span class="grow lbl">{t('nav.check')}</span>
    <svg class="ring" class:full={checked === CHECKLIST.length} viewBox="0 0 14 14" role="img" aria-label="{checked}/{CHECKLIST.length}">
      <title>{checked}/{CHECKLIST.length}</title>
      <circle cx="7" cy="7" r="5.5" />
      {#if checked}<circle cx="7" cy="7" r="5.5" class="arc" stroke-dasharray="{(checked / CHECKLIST.length) * 34.56} 34.56" />{/if}
    </svg>
  </button>
  <div class="fill"></div>
  <div class="card">
    {#if !app.ctx}
      <div class="cap state"><span class="led off"></span>{t('net.loading')}</div>
    {:else if net}
      <div class="cap state"><span class="led"></span>{t(net.kind === 'wifi' ? 'net.wifi' : net.kind === 'ethernet' ? 'net.ethernet' : 'net.other')}</div>
      <div class="ssid">{net.ssid ?? net.name}</div>
      <div class="mono sm muted">{net.ip}/{net.prefix}</div>
      {#if gw}<div class="mono sm faint">{t('net.gateway', { g: gw })}</div>{/if}
    {:else}
      <div class="cap state"><span class="led warn"></span>{t('net.none')}</div>
      <div class="ssid none">{t('net.noneText')}</div>
    {/if}
  </div>
</nav>

<style>
  nav { flex: 0 0 224px; width: 224px; min-height: 0; padding: 12px; border-right: 1px solid var(--line); background: var(--nav); display: flex; flex-direction: column; gap: 2px; overflow: auto; }
  nav > * { flex-shrink: 0; }
  .head { padding: 4px 10px 6px; }
  .tools { margin-top: 14px; }
  .nav { display: flex; align-items: center; gap: 10px; width: 100%; height: 34px; padding: 0 10px; border: 0; border-radius: 0; background: transparent; color: var(--text2); font-size: 13px; text-align: left; transition: background-color 150ms var(--ease), color 150ms var(--ease); }
  .nav :global(.ic) { color: var(--text3); transition: color 150ms var(--ease); }
  .nav:hover { background: var(--nav-hover); color: var(--text); }
  .nav[aria-current='page'] { background: var(--nav-active); color: var(--text); font-weight: 500; }
  .nav[aria-current='page'] :global(.ic) { color: var(--accent); }
  .nav:focus-visible { outline-offset: -2px; }
  .grow { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .n { font-size: 11px; font-weight: 400; color: var(--text3); }
  .ring { width: 14px; height: 14px; flex: none; fill: none; stroke: var(--border-strong); stroke-width: 1.5; transform: rotate(-90deg); }
  .ring .arc { stroke: var(--text2); }
  .ring.full .arc { stroke: var(--ok); }
  .dot { width: 6px; height: 6px; flex: none; background: var(--sus); }
  .fill { flex: 1 1 auto; min-height: 12px; }
  .card { border-top: 1px solid var(--line); padding: 12px 10px 4px; display: flex; flex-direction: column; gap: 3px; }
  .state { display: flex; align-items: center; gap: 8px; }
  .led { width: 6px; height: 6px; flex: none; background: var(--ok); }
  .led.warn { background: var(--chk-mark); }
  .led.off { background: var(--border-strong); }
  .ssid { margin-top: 2px; font: 500 13px/1.4 var(--font); color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ssid.none { font-weight: 400; color: var(--text2); white-space: normal; }
  .sm { font-size: 11px; }
</style>
