<script lang="ts">
  import Icon from '../lib/Icon.svelte'
  import { api } from '../lib/api'
  import { t } from '../lib/i18n'
  import { app } from '../lib/state.svelte'
</script>

<div class="zone" role="status" aria-live="polite">
  {#if app.toast}
    {#key app.toast.id}
      <div class="toast">
        <span class="grow">{app.toast.text}</span>
        {#if app.toast.path}
          {@const path = app.toast.path}
          <button class="btn quiet sm" onclick={() => api.reveal(path)}>{t('toast.show')}</button>
        {/if}
        <button class="x" aria-label={t('toast.close')} onclick={() => (app.toast = null)}><Icon name="close" size={14} /></button>
      </div>
    {/key}
  {/if}
</div>

<style>
  .zone { position: fixed; right: 20px; bottom: 20px; z-index: 10; }
  /* The only shadowed element of the app: it floats over the content. */
  .toast { display: flex; align-items: center; gap: 10px; min-width: 260px; max-width: 440px; padding: 8px 8px 8px 14px; border: 1px solid var(--border); border-radius: 0; background: var(--panel); box-shadow: 0 14px 36px -18px rgba(0, 0, 0, 0.4); animation: rise 300ms var(--ease); }
  .grow { flex: 1; min-width: 0; font-size: 13px; }
  .sm { height: 28px; padding: 0 10px; }
  .x { width: 28px; height: 28px; flex: none; border: 0; border-radius: 0; background: transparent; color: var(--text3); display: grid; place-items: center; }
  .x:hover { color: var(--text); background: var(--hover); }
  @keyframes rise { from { opacity: 0; transform: translateY(8px); } }
</style>
