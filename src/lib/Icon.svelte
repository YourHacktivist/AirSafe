<script lang="ts">
  import { icons, type IconName } from './icons'
  let { name, size = 16, spin = false }: { name: IconName; size?: number; spin?: boolean } = $props()
</script>

<svg class="ic" class:spin viewBox="0 0 24 24" width={size} height={size} style:width="{size}px" style:height="{size}px" aria-hidden="true">{@html icons[name]}</svg>
