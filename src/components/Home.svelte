<script lang="ts">
  import { SLOGAN } from '../lib/brand'
  import Icon from '../lib/Icon.svelte'
  import type { IconName } from '../lib/icons'
  import { subnet } from '../lib/display'
  import { duration, t, type Key } from '../lib/i18n'
  import { app, BLE_SECONDS, lanesFor, openLocationSettings, readContext, startScan } from '../lib/state.svelte'

  type Tone = 'ok' | 'warn' | 'off'
  interface Card { title: Key; icon: IconName; tone: Tone; status: Key; text: string; mono?: string; action?: 'retry' | 'settings' }

  const ctx = $derived(app.ctx)
  const lanes = $derived(lanesFor(ctx))
  const canRun = $derived(lanes.lan || lanes.ble || lanes.wifi)

  const cards = $derived.by((): Card[] => {
    if (!ctx) return []
    const net = ctx.net
    const lan: Card =
      net && !ctx.netError
        ? {
            title: 'nav.lan', icon: 'lan', tone: 'ok', status: 'st.ready',
            text: t(ctx.truncated ? 'lan.truncated' : net.kind === 'wifi' ? 'lan.ready' : 'lan.readyEth', { n: ctx.hosts }),
            mono: subnet(net.ip, net.prefix),
          }
        : { title: 'nav.lan', icon: 'lan', tone: 'warn', status: 'st.unavailable', text: t(`neterr.${ctx.netError ?? 'disconnected'}` as Key), action: 'retry' }
    const b = ctx.ble
    const ble: Card = {
      title: 'nav.ble',
      icon: 'ble',
      tone: b === 'ready' ? 'ok' : b === 'off' || b === 'denied' ? 'warn' : 'off',
      status: b === 'ready' ? 'st.ready' : b === 'off' ? 'st.off' : b === 'denied' ? 'st.auth' : 'st.unavailable',
      text: t(`ble.${b}` as Key, { n: BLE_SECONDS }),
      mono: b === 'ready' ? (ctx.bleAdapter ?? undefined) : undefined,
      action: b === 'off' || b === 'denied' ? 'retry' : undefined,
    }
    const w = ctx.wifi
    const wifi: Card = {
      title: 'nav.wifi',
      icon: 'wifi',
      tone: w === 'ready' ? 'ok' : w === 'location-denied' || w === 'off' ? 'warn' : 'off',
      status: w === 'ready' ? 'st.ready' : w === 'location-denied' ? 'st.auth' : w === 'off' ? 'st.off' : 'st.unavailable',
      text: t(`wifi.${w}` as Key),
      action: w === 'location-denied' ? 'settings' : w === 'off' ? 'retry' : undefined,
    }
    return [lan, ble, wifi]
  })

  const estimate = $derived.by(() => {
    const f = (ctx?.hosts ?? 254) / 254
    return Math.max(
      lanes.lan ? 30 + 15 * f + (app.deep ? 60 * f : 0) : 0,
      lanes.ble ? BLE_SECONDS : 0,
      lanes.wifi ? 5 : 0,
    ) * 1000
  })

  function onkey(e: KeyboardEvent) {
    const el = e.target as HTMLElement
    if (e.key === 'Enter' && canRun && !el.closest('button, a, input, textarea, select')) startScan()
  }
</script>

<svelte:window onkeydown={onkey} />

<main class="page">
  <div class="col home">
    <div class="head">
      <div class="ttl">
        <p class="slogan" lang="en">{SLOGAN}</p>
        <h1>{t('home.title')}</h1>
        <p class="lead">{t('home.intro')}</p>
      </div>
    </div>

    <div class="methods">
      {#each cards as c (c.title)}
        <div class="method {c.tone}">
          <div class="top">
            <Icon name={c.icon} size={18} />
            <span class="st"><i></i>{t(c.status)}</span>
          </div>
          <div class="name">{t(c.title)}</div>
          <p class="txt">{c.text}</p>
          {#if c.mono}<div class="mono sm faint">{c.mono}</div>{/if}
          {#if c.action === 'settings'}
            <button class="link act" onclick={openLocationSettings}>{t('act.openSettings')}<Icon name="external" size={13} /></button>
          {:else if c.action === 'retry'}
            <button class="link act" onclick={readContext}>{t('act.retry')}</button>
          {/if}
        </div>
      {/each}
    </div>

    <div class="go">
      <button class="btn primary lg" disabled={!canRun} onclick={() => startScan()}>{t('home.start')}</button>
      {#if ctx}
        <span class="est" class:mono={canRun}>{canRun ? t('home.duration', { d: duration(estimate) }) : t('home.none')}</span>
      {/if}
      <label class="deep"><input type="checkbox" bind:checked={app.deep} disabled={!lanes.lan} />{t('home.deep')}</label>
    </div>

    <div class="fill"></div>

    <p class="note">{t('home.note')} <button class="link" onclick={() => (app.page = 'checklist')}>{t('home.noteLink')}</button></p>
  </div>
</main>

<style>
  .home { gap: 18px; }
  .head .ttl { gap: 8px; }
  .slogan { font-size: 12.5px; font-weight: 500; color: var(--accent); }
  .lead { max-width: 620px; font-size: 13.5px; line-height: 1.55; color: var(--text2); }
  /* the three methods: a ruled row of columns */
  .methods { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); border-top: 1px solid var(--border-strong); border-bottom: 1px solid var(--line); }
  .method { padding: 14px 16px 16px; display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .method:first-child { padding-left: 0; }
  .method + .method { border-left: 1px solid var(--line); }
  .top { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 2px; color: var(--text2); }
  .warn .top { color: var(--chk); }
  .off .top { color: var(--text3); }
  .st { display: inline-flex; align-items: center; gap: 6px; padding: 3px 6px; border: 1px solid var(--border); font: 400 10px/1.4 var(--mono); letter-spacing: 0.08em; text-transform: uppercase; color: var(--text2); white-space: nowrap; }
  .st i { width: 5px; height: 5px; flex: none; background: var(--ok); }
  .warn .st { border-color: var(--chk-border); color: var(--chk); }
  .warn .st i { background: var(--chk-mark); }
  .off .st { color: var(--text3); }
  .off .st i { background: var(--border-strong); }
  .name { font: 600 14px/1.3 var(--font); color: var(--text); }
  .txt { font-size: 13px; color: var(--text2); }
  .sm { font-size: 11px; }
  .act { align-self: flex-start; margin-top: 2px; font-size: 12.5px; display: inline-flex; align-items: center; gap: 5px; }
  .go { display: flex; align-items: center; gap: 10px 18px; flex-wrap: wrap; }
  .est { font-size: 12.5px; color: var(--text3); }
  .est.mono { font-size: 11.5px; }
  .deep { display: inline-flex; align-items: center; gap: 8px; color: var(--text2); cursor: pointer; }
  .fill { flex: 1 1 auto; }
  .note { max-width: 680px; font-size: 12.5px; line-height: 1.5; color: var(--text2); }
  .note .link { font-size: inherit; }
  @media (max-width: 900px) {
    .methods { grid-template-columns: 1fr; }
    .method { padding-left: 0; padding-right: 0; }
    .method + .method { border-left: 0; border-top: 1px solid var(--line); }
  }
</style>
