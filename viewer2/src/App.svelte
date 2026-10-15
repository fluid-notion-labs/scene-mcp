<script>
  import { onMount } from 'svelte';
  import Scene3D from './lib/Scene3D.svelte';
  import { app, loadModelUrl, reloadModel, connectEvents } from './lib/store.svelte.js';

  onMount(() => connectEvents());
</script>

<main>
  <header>
    <strong>viewer2</strong>
    <label>
      URL
      <input type="text" value={app.model.url} onchange={(e) => loadModelUrl(e.currentTarget.value)} />
    </label>
    <button onclick={() => loadModelUrl('/fixtures/sample.glb')}>sample</button>
    <button onclick={() => loadModelUrl('/api/scene.glb')}>live</button>
    <button onclick={() => reloadModel()}>⟳</button>
    <span class="status" class:open={app.connection === 'open'} class:error={app.connection === 'error'}>
      {app.connection}
    </span>
  </header>
  <aside class="panel">
    <label>
      ambient
      <input type="range" min="0" max="2" step="0.05" bind:value={app.settings.ambient} />
      {app.settings.ambient.toFixed(2)}
    </label>
    <label class="row">
      <input type="checkbox" bind:checked={app.settings.directional} />
      directional
    </label>
    {#if app.model.loading}
      <p>loading…</p>
    {:else if app.model.error}
      <p class="error">{app.model.error}</p>
    {:else if app.tree}
      <p>entities: {app.tree.length} roots</p>
    {/if}
  </aside>
  <div class="viewport">
    <Scene3D />
  </div>
</main>

<style>
  :global(body, html) {
    margin: 0;
    padding: 0;
    width: 100%;
    height: 100%;
    overflow: hidden;
    font-family: system-ui, sans-serif;
    background: #111;
    color: #eee;
  }
  main {
    display: grid;
    grid-template-rows: auto 1fr;
    grid-template-columns: 240px 1fr;
    grid-template-areas:
      "head head"
      "panel view";
    width: 100vw;
    height: 100vh;
  }
  header {
    grid-area: head;
    display: flex;
    gap: 12px;
    align-items: center;
    padding: 8px 12px;
    background: #1f2328;
    border-bottom: 1px solid #333;
  }
  .panel {
    grid-area: panel;
    padding: 12px;
    background: #181b20;
    border-right: 1px solid #333;
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow-y: auto;
  }
  .viewport {
    grid-area: view;
    position: relative;
    overflow: hidden;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    color: #aaa;
  }
  label.row {
    flex-direction: row;
    align-items: center;
  }
  input[type="text"] {
    min-width: 120px;
    padding: 4px 8px;
    background: #111;
    border: 1px solid #444;
    color: inherit;
  }
  input[type="range"] {
    width: 100%;
  }
  button {
    cursor: pointer;
    padding: 4px 10px;
    background: #2a3a4a;
    border: 1px solid #4a6a8a;
    color: #e0f0ff;
    border-radius: 4px;
  }
  .status {
    margin-left: auto;
    font-size: 11px;
    text-transform: uppercase;
    padding: 2px 6px;
    border-radius: 4px;
    background: #333;
  }
  .status.open { background: #264d26; }
  .status.error { background: #662626; }
  .error { color: #ff8888; }
</style>
