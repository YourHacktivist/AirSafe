<script lang="ts">
  import { CHECKLIST } from '../lib/checklist'
  import { t, type Key } from '../lib/i18n'
  import { app, exportReport, saveReportOptions, toggleCheck } from '../lib/state.svelte'

  const done = $derived(CHECKLIST.filter((c) => app.checks[c.id]).length)
  const tests = CHECKLIST.filter((c) => c.group === 'tests')
  const groups: [Key, typeof CHECKLIST][] = [
    ['ck.g1', CHECKLIST.filter((c) => c.group === 'g1')],
    ['ck.g2', CHECKLIST.filter((c) => c.group === 'g2')],
  ]
</script>

<main class="page">
  <section class="col ck">
    <div class="head">
      <div class="ttl"><h1>{t('ck.title')}</h1></div>
      <div class="prog">
        <span class="mono tab count">{done} / {CHECKLIST.length}</span>
        <div class="track" role="progressbar" aria-label={t('ck.title')} aria-valuemin={0} aria-valuemax={CHECKLIST.length} aria-valuenow={done}>
          <div style:width="{(done / CHECKLIST.length) * 100}%"></div>
        </div>
      </div>
    </div>
    <div class="tests">
      {#each tests as c (c.id)}
        <label class="test" class:done={app.checks[c.id]}>
          <span class="tt"><input type="checkbox" checked={!!app.checks[c.id]} onchange={() => toggleCheck(c.id)} aria-label="{t(c.key)}, {t('ck.done')}" /><span>{t(c.key)}</span></span>
          {#if c.text}<span class="tx">{t(c.text)}</span>{/if}
        </label>
      {/each}
    </div>
    <div class="list">
      {#each groups as [g, items] (g)}
        <div class="cap gh">{t(g)}</div>
        {#each items as c (c.id)}
          <label class="row item"><input type="checkbox" checked={!!app.checks[c.id]} onchange={() => toggleCheck(c.id)} /><span>{t(c.key)}</span></label>
        {/each}
      {/each}
    </div>
  </section>

  <aside class="aside rep" aria-label={t('rep.title')}>
    <div class="grp">
      <h2>{t('rep.title')}</h2>
      <p class="muted">{t('rep.text')}</p>
      {#if app.phase !== 'done'}<p class="faint">{t('rep.noScan')}</p>{/if}
    </div>
    <div class="opts">
      <label><input type="checkbox" bind:checked={() => app.report.known, (v) => ((app.report.known = v), saveReportOptions())} />{t('rep.known')}</label>
      <label><input type="checkbox" bind:checked={() => app.report.mask, (v) => ((app.report.mask = v), saveReportOptions())} />{t('rep.mask')}</label>
    </div>
    <div class="two">
      <button class="btn primary" onclick={() => exportReport('html')}>{t('rep.html')}</button>
      <button class="btn" onclick={() => exportReport('json')}>{t('rep.json')}</button>
    </div>
    <div class="grp found">
      <h2>{t('found.title')}</h2>
      <ol class="muted">
        <li>{t('found.1')}</li>
        <li>{t('found.2')}</li>
        <li>{t('found.3')}</li>
      </ol>
    </div>
  </aside>
</main>

<style>
  /* The column is a size container so the test cells can stack when it narrows. */
  .ck { container-type: inline-size; }
  .prog { flex: 0 1 220px; min-width: 140px; display: flex; align-items: center; gap: 10px; padding-bottom: 4px; }
  .prog .track { flex: 1; }
  .count { font-size: 12px; color: var(--text2); white-space: nowrap; }

  /* the two tests: ruled cells */
  .tests { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); border-top: 1px solid var(--border-strong); border-bottom: 1px solid var(--line); }
  .test { padding: 12px 14px 14px 10px; display: flex; flex-direction: column; gap: 6px; cursor: pointer; transition: background-color 150ms var(--ease); }
  .test + .test { border-left: 1px solid var(--line); }
  .test:hover { background: var(--hover); }
  .tt { display: flex; align-items: center; gap: 12px; font-size: 13.5px; font-weight: 600; }
  .tx { padding-left: 26px; font-size: 12.5px; line-height: 1.5; color: var(--text2); }
  .test.done .tt { color: var(--text3); }
  @container (max-width: 480px) {
    .tests { grid-template-columns: minmax(0, 1fr); }
    .test + .test { border-left: 0; border-top: 1px solid var(--line); }
  }

  /* places to inspect: rows with a square checkbox */
  .gh { padding: 14px 10px 6px; border-bottom: 1px solid var(--row-line); }
  .item { min-height: 40px; grid-template-columns: 14px minmax(0, 1fr); cursor: pointer; }
  .item:hover { background: var(--hover); }
  .item:has(input:checked) { color: var(--text3); }

  /* report panel */
  .rep { gap: 16px; }
  .grp { display: flex; flex-direction: column; gap: 8px; }
  .grp p, ol { font-size: 12.5px; line-height: 1.5; }
  .opts { display: flex; flex-direction: column; gap: 9px; }
  .opts label { display: flex; align-items: center; gap: 10px; cursor: pointer; font-size: 13px; }
  .two { display: flex; gap: 8px; }
  .two .primary { flex: 1 1 auto; min-width: 0; }
  .found { padding-top: 16px; border-top: 1px solid var(--line); }
  ol { padding-left: 18px; display: flex; flex-direction: column; gap: 7px; }
  ol li::marker { color: var(--text3); }
</style>
