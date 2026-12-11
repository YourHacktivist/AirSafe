<script lang="ts">
  import Icon from '../lib/Icon.svelte'
  import Logo from './Logo.svelte'
  import { win } from '../lib/api'
  import { t } from '../lib/i18n'
  import { prefs, toggleLang, toggleTheme } from '../lib/prefs.svelte'
  import { app } from '../lib/state.svelte'

  // macOS keeps its own window buttons (traffic lights) on the left.
  const mac = /Macintosh|Mac OS X/.test(navigator.userAgent)
</script>

<header data-tauri-drag-region class:mac>
  <Logo size={18} />
  <span class="name" data-tauri-drag-region>AirSafe</span>
  <span class="cap" data-tauri-drag-region>{t('tb.by')}</span>
  <div class="grow" data-tauri-drag-region></div>
  <button class="wc" class:on={app.page === 'about'} aria-label={t('tb.about')} aria-pressed={app.page === 'about'} onclick={() => (app.page = 'about')}><Icon name="info" /></button>
  <button class="wc lang" aria-label={t('tb.lang')} onclick={toggleLang}>{prefs.lang.toUpperCase()}</button>
  <button class="wc" aria-label={t('tb.theme')} onclick={toggleTheme}><Icon name={prefs.theme === 'dark' ? 'moon' : 'sun'} /></button>
  {#if !mac}
    <div class="sep"></div>
    <button class="wc" aria-label={t('tb.min')} onclick={win.minimize}><Icon name="min" /></button>
    <button class="wc" aria-label={t('tb.max')} onclick={win.toggleMaximize}><Icon name="max" /></button>
    <button class="wc" aria-label={t('tb.close')} onclick={win.close}><Icon name="close" /></button>
  {/if}
</header>

<style>
  header { height: 36px; flex: none; display: flex; align-items: center; gap: 9px; padding-left: 14px; background: var(--tb); color: var(--text); border-bottom: 1px solid var(--line); }
  header.mac { padding-left: 80px; padding-right: 6px; }
  .name { font: 600 13px/1 var(--font); }
  .grow { flex: 1; align-self: stretch; }
  .wc { width: 44px; height: 36px; border: 0; border-radius: 0; background: transparent; color: var(--text2); display: grid; place-items: center; transition: background-color 150ms var(--ease), color 150ms var(--ease); }
  .wc:hover { background: var(--nav-hover); color: var(--text); }
  .wc:focus-visible { outline-offset: -2px; }
  .wc.on { background: var(--nav-active); color: var(--accent); }
  .lang { width: auto; padding: 0 12px; font: 500 11px/1 var(--font); letter-spacing: 0.06em; }
  .sep { width: 1px; height: 16px; background: var(--line); margin: 0 4px; }
</style>
