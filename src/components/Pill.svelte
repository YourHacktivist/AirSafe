<script lang="ts">
  import Icon from '../lib/Icon.svelte'
  import type { UiDevice } from '../lib/display'
  import { t, type Key } from '../lib/i18n'
  import { verdictOf } from '../lib/state.svelte'

  let { d }: { d: UiDevice } = $props()
  const v = $derived(verdictOf(d))
</script>

{#if d.pending}
  <span class="pending"><Icon name="arc" size={13} spin />{t('scan.pending')}</span>
{:else}
  <span class="pill {v}">{d.thisDevice ? t('v.this') : d.source === 'wifi' && d.connected ? t('v.connected') : t(`v.${v}` as Key)}</span>
{/if}

<style>
  /* Verdict tag: a hairline box in the text colour, no fill. */
  .pill { justify-self: start; padding: 3px 6px; border: 1px solid currentColor; border-radius: 0; background: transparent; color: var(--text3); font: 400 10px/1.4 var(--mono); letter-spacing: 0.08em; text-transform: uppercase; white-space: nowrap; }
  .suspect { color: var(--sus-text); }
  .check { color: var(--chk); }
  .pending { font: 400 12.5px/1.4 var(--font); color: var(--text3); display: inline-flex; align-items: center; gap: 7px; white-space: nowrap; }
</style>
