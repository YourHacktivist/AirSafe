<script lang="ts">
  import { onMount } from 'svelte'
  import TitleBar from './components/TitleBar.svelte'
  import Sidebar from './components/Sidebar.svelte'
  import Home from './components/Home.svelte'
  import Scanning from './components/Scanning.svelte'
  import Devices from './components/Devices.svelte'
  import Bluetooth from './components/Bluetooth.svelte'
  import Wifi from './components/Wifi.svelte'
  import Checklist from './components/Checklist.svelte'
  import About from './components/About.svelte'
  import Toast from './components/Toast.svelte'
  import { app, init } from './lib/state.svelte'

  onMount(() => {
    init()
  })
</script>

<div class="shell">
  <TitleBar />
  <div class="body">
    <Sidebar />
    {#key app.page}
      {#if app.page === 'overview'}
        {#if app.phase === 'idle'}
          <Home />
        {:else if app.phase === 'scanning'}
          <Scanning />
        {:else}
          <Devices mode="results" />
        {/if}
      {:else if app.page === 'lan'}
        <Devices mode="lan" />
      {:else if app.page === 'ble'}
        <Bluetooth />
      {:else if app.page === 'wifi'}
        <Wifi />
      {:else if app.page === 'about'}
        <About />
      {:else}
        <Checklist />
      {/if}
    {/key}
  </div>
  <Toast />
</div>

<style>
  .shell { height: 100%; display: flex; flex-direction: column; overflow: hidden; }
  .body { flex: 1; min-height: 0; display: flex; }
</style>
