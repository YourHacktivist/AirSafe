<script lang="ts">
  import { bars } from '../lib/display'
  let { rssi, tone = '' }: { rssi: number | null; tone?: string } = $props()
  const n = $derived(bars(rssi))
</script>

<span class="bars {tone}" aria-hidden="true">
  {#each [5, 8, 11, 14] as h, i (h)}<span class:on={i < n} style:height="{h}px"></span>{/each}
</span>

<style>
  .bars { display: flex; align-items: flex-end; gap: 2px; height: 14px; }
  span span { width: 3px; border-radius: 0; background: var(--track); }
  .on { background: var(--text2); }
  .suspect .on { background: var(--sus); }
  .check .on { background: var(--chk-mark); }
</style>
