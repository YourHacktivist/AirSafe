<script lang="ts">
  import Icon from '../lib/Icon.svelte'
  import Pill from './Pill.svelte'
  import { api } from '../lib/api'
  import { describe, icon, title, type UiDevice } from '../lib/display'
  import { t, tx, type Key } from '../lib/i18n'
  import { app, isMarked, toast, toggleKnown, verdictOf } from '../lib/state.svelte'
  import { prefs } from '../lib/prefs.svelte'

  let { d, onclose }: { d: UiDevice; onclose: () => void } = $props()
  const v = $derived(verdictOf(d))
  const marked = $derived(isMarked(d))

  function copy() {
    // French puts a non-breaking space before the colon.
    const sep = prefs.lang === 'fr' ? ' : ' : ': '
    const lines = [
      `${title(d)} (${t(`v.${v}` as Key)})`,
      describe(d),
      d.ip && `${t('det.ip')}${sep}${d.ip}`,
      d.mac && `${t('det.mac')}${sep}${d.mac}${d.macRandom ? ` (${t('det.private')})` : ''}`,
      d.ports.length && `${t('det.ports')}${sep}${d.ports.join(', ')}`,
      d.rssi != null && `${t('det.signal')}${sep}${d.rssi} dBm`,
      ...d.evidence.map((e) => `- ${tx(e.text)}${e.detail ? ` [${e.detail}]` : ''}`),
    ].filter(Boolean)
    navigator.clipboard.writeText(lines.join('\n')).then(() => toast(t('toast.copied')), () => {})
  }

  function locate() {
    app.bleSel = d.id
    app.page = 'ble'
  }
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

<aside class="aside" aria-label={t('det.label')}>
  <div class="top">
    <div class="tile"><Icon name={icon(d)} size={20} /></div>
    <div class="min">
      <h2>{title(d)}</h2>
      <p class="vendor">{d.vendor || describe(d)}</p>
    </div>
    <button class="x" aria-label={t('det.close')} onclick={onclose}><Icon name="close" size={14} /></button>
  </div>

  <div class="verdict">
    <div class="vrow">
      <Pill {d} />
      {#if !d.pending}<span class="score"><b>{d.score}</b> / 100</span>{/if}
    </div>
    {#if !d.pending}<div class="track" aria-hidden="true"><div class="m-{v}" style:width="{Math.max(d.score, 2)}%"></div></div>{/if}
  </div>

  <dl class="kv sel">
    {#if d.ip}<dt>{t('det.ip')}</dt><dd class="mono">{d.ip}</dd>{/if}
    {#if d.mac}<dt>{t('det.mac')}</dt><dd><span class="mono nw">{d.mac}</span>{#if d.macRandom}<span class="faint priv">{t('det.private')}</span>{/if}</dd>{/if}
    {#if d.ports.length}<dt>{t('det.ports')}</dt><dd class="mono">{d.ports.join(', ')}</dd>{/if}
    {#if d.source !== 'lan' && d.rssi != null}<dt>{t('det.signal')}</dt><dd class="mono">{d.rssi} dBm</dd>{/if}
  </dl>

  <div class="ev">
    <h3 class="cap">{t('det.evidence')}</h3>
    <ul class="sel">
      {#each d.evidence as e, i (i)}
        <li><span class="mk {e.level}" aria-hidden="true"></span><span class="tx">{tx(e.text)}</span>{#if e.detail}<span class="mono det">{e.detail}</span>{/if}</li>
      {:else}
        <li class="faint">{t('det.noEvidence')}</li>
      {/each}
    </ul>
  </div>

  {#if marked}<p class="note">{t('det.marked')}</p>{/if}

  <div class="acts">
    {#if d.web}
      {@const url = d.web}
      <button class="btn" onclick={() => api.openWeb(url)}>{t('det.web')}<Icon name="external" size={13} /></button>
    {:else if d.source === 'ble' && app.page !== 'ble'}
      <button class="btn" onclick={locate}><Icon name="locate" size={14} />{t('det.locate')}</button>
    {/if}
    <button class="btn" onclick={copy}>{t('det.copy')}</button>
    <button class="btn" onclick={() => toggleKnown(d.id)}>{t(marked ? 'det.unmark' : 'det.mark')}</button>
  </div>

  {#if v === 'suspect' && d.kind === 'camera'}<p class="advice">{t('det.airbnb')}</p>{/if}
</aside>

<style>
  .top { display: flex; gap: 12px; align-items: center; }
  .tile { width: 40px; height: 40px; flex: none; border: 1px solid var(--border-strong); border-radius: 0; color: var(--text); display: grid; place-items: center; }
  .min { min-width: 0; flex: 1; }
  h2 { overflow-wrap: anywhere; }
  .vendor { margin-top: 1px; font-size: 12px; color: var(--text3); overflow-wrap: anywhere; }
  .x { width: 26px; height: 26px; margin: 0 -6px 0 0; padding: 0; border: 0; border-radius: 0; background: transparent; color: var(--text3); display: grid; place-items: center; flex: none; align-self: flex-start; transition: background-color 150ms var(--ease), color 150ms var(--ease); }
  .x:hover { color: var(--text); background: var(--hover); }
  .verdict { display: flex; flex-direction: column; gap: 8px; }
  .vrow { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; }
  .score { font: 400 11.5px/1 var(--mono); color: var(--text3); white-space: nowrap; }
  .score b { font: 500 22px/1 var(--font); font-variant-numeric: tabular-nums; color: var(--text); }
  .track > div { background: var(--border-strong); }
  .track > .m-suspect { background: var(--sus); }
  .track > .m-check { background: var(--chk-mark); }
  .kv dd.mono, .kv .mono { font-size: 12px; }
  .priv { display: block; font-size: 11.5px; }
  /* a MAC address never breaks: the label column wraps instead */
  .nw { white-space: nowrap; }
  .ev { display: flex; flex-direction: column; gap: 6px; }
  ul { margin: 0; padding: 0; list-style: none; }
  /* The technical detail (a banner, a service name) goes on its own line under the text, aligned with it. */
  li { display: flex; flex-wrap: wrap; align-items: flex-start; column-gap: 10px; row-gap: 2px; padding: 7px 0; border-bottom: 1px solid var(--line); font-size: 12.5px; line-height: 1.45; }
  .mk { width: 6px; height: 6px; margin-top: 6px; flex: none; background: var(--border-strong); }
  .mk.strong { background: var(--sus); }
  .mk.medium { background: var(--chk-mark); }
  .mk.reassuring { background: var(--ok); }
  .tx { flex: 1; min-width: 0; }
  .det { flex: 1 0 100%; padding-left: 16px; font-size: 11.5px; color: var(--text3); overflow-wrap: anywhere; }
  .note { font-size: 12.5px; color: var(--text3); }
  .acts { display: flex; flex-wrap: wrap; gap: 8px; }
  .acts .btn { flex: 1 1 auto; min-width: 0; max-width: 100%; height: auto; min-height: 32px; padding-top: 7px; padding-bottom: 7px; white-space: normal; line-height: 1.3; text-align: center; }
  .advice { font-size: 12.5px; line-height: 1.5; color: var(--text2); }
</style>
