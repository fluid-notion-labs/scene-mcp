<script>
  import { onMount } from 'svelte';
  import Scene3D from './lib/Scene3D.svelte';
  import SceneTree from './lib/SceneTree.svelte';
  import InfoCard from './lib/InfoCard.svelte';
  import EntityTree from './lib/EntityTree.svelte';
  import PhotoStrip from './lib/PhotoStrip.svelte';
  import { app, loadModelUrl, reloadModel, connectEvents, fetchEntities, fetchPhotos, uploadPhoto, fileToDataUrl, updateBoundary, deleteBoundary } from './lib/store.svelte.js';

  // 📷 capture: a hidden file input with capture=environment. On Android
  // this opens the camera app directly; it needs no secure context (unlike
  // getUserMedia), so plain http://host:8789 over LAN works. On desktop it
  // is a normal image file chooser.
  let captureInput; // bind:this to the hidden input below

  async function onCapture(e) {
    const files = e.currentTarget.files;
    e.currentTarget.value = ''; // allow re-shooting the same file
    for (const file of files ?? []) {
      try {
        const name = 'viewer2-' + (file.name || `photo-${Date.now()}.jpg`);
        await uploadPhoto(name, await fileToDataUrl(file));
      } catch (err) {
        console.error(`photo upload failed: ${err.message}`);
      }
    }
  }

  /** Depth-first first loadable model in the entity tree. */
  function firstModelUrl(node) {
    if (node.url && node.kind === 'model' && !node.disabled) return node.url;
    for (const child of node.children ?? []) {
      const found = firstModelUrl(child);
      if (found) return found;
    }
    return null;
  }

  onMount(async () => {
    connectEvents();
    fetchPhotos();
    await fetchEntities();
    if (app.settings.lastModel?.url) {
      loadModelUrl(app.settings.lastModel.url);
    } else {
      const url = firstModelUrl(app.entities);
      if (url) loadModelUrl(url);
    }
  });
</script>

<main>
  <header>
    <strong>viewer2</strong>
    <label>
      URL
      <input
        type="text"
        value={app.model.url}
        onchange={(e) => loadModelUrl(e.currentTarget.value)}
      />
    </label>
    <button onclick={() => loadModelUrl('/fixtures/sample.glb')}>sample</button>
    <button onclick={() => loadModelUrl('/api/scene.glb')}>live</button>
    <button onclick={() => reloadModel()}>⟳</button>
    <button class="toggle" class:on={app.settings.showFeatures} onclick={() => (app.settings.showFeatures = !app.settings.showFeatures)}>
      📋 features
    </button>
    <button class="capture" onclick={() => captureInput.click()} title="shoot a photo for the agent">
      📷 capture
    </button>
    <input
      bind:this={captureInput}
      type="file"
      accept="image/*"
      capture="environment"
      multiple
      hidden
      onchange={onCapture}
    />
    <span class="status" class:open={app.connection === 'open'} class:error={app.connection === 'error'}>
      {app.connection}
    </span>
  </header>

  <aside class="panel">
    <details open>
      <summary>Projects</summary>
      <div class="section">
        <EntityTree />
      </div>
    </details>

    <details open>
      <summary>Settings</summary>
      <div class="section">
        <label>
          ambient
          <input type="range" min="0" max="2" step="0.05" bind:value={app.settings.ambient} />
          {app.settings.ambient.toFixed(2)}
        </label>
        <label class="row">
          <input type="checkbox" bind:checked={app.settings.directional} />
          directional
        </label>
        <label class="row">
          <input type="checkbox" bind:checked={app.settings.axesWidget} />
          axes widget
        </label>
        <label class="row">
          <input type="checkbox" bind:checked={app.settings.northWidget} />
          north widget
        </label>
        <label class="row">
          <input type="checkbox" bind:checked={app.settings.grid} />
          grid
        </label>
        <label class="row">
          <input type="checkbox" bind:checked={app.settings.doubleSided} />
          double-sided
        </label>
      </div>
    </details>

    <details open>
      <summary>Boundaries ({app.boundaries.length})</summary>
      <div class="section">
        <label class="row">
          <input type="checkbox" bind:checked={app.settings.showBoundaries} />
          show
        </label>
        <button class="toggle" class:on={app.boundaryDrawing} onclick={() => (app.boundaryDrawing = !app.boundaryDrawing)}>
          ✏️ draw boundary
        </button>
        {#each app.boundaries as b (b.id)}
          <div class="bnd">
            <span class="bnd-label">{b.label || 'boundary'}</span>
            <button
              class="mini"
              title="rename"
              onclick={() => {
                const name = prompt('boundary name', b.label || '');
                if (name !== null) updateBoundary(b.id, { label: name || null });
              }}>✎</button>
            <button class="mini" title="delete" onclick={() => deleteBoundary(b.id)}>✕</button>
          </div>
        {/each}
        {#if app.boundaryDrawing}
          <p class="muted">drawing: click terrain to drop corners · Enter closes · Esc cancels</p>
        {/if}
      </div>
    </details>

    <details open>
      <summary>Scene</summary>
      <div class="section">
        {#if app.model.loading}
          <p class="muted">loading…</p>
        {:else if app.model.error}
          <p class="error">{app.model.error}</p>
        {:else}
          <SceneTree />
        {/if}
      </div>
    </details>

    <details open>
      <summary>Photos ({app.photos.length})</summary>
      <div class="section">
        <PhotoStrip />
      </div>
    </details>

    <details>
      <summary>Events</summary>
      <div class="section">
        {#if app.lastEvent}
          <p class="muted">{app.lastEvent.type}: {app.lastEvent.data}</p>
        {:else}
          <p class="muted">waiting…</p>
        {/if}
      </div>
    </details>
  </aside>

  <div class="viewport">
    <Scene3D />
    <InfoCard />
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
    grid-template-columns: 260px 1fr;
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
    padding: 8px;
    background: #181b20;
    border-right: 1px solid #333;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .panel details {
    background: #1f2328;
    border: 1px solid #333;
    border-radius: 4px;
  }
  .panel summary {
    padding: 6px 10px;
    cursor: pointer;
    font-size: 12px;
    text-transform: uppercase;
    color: #aaa;
    user-select: none;
  }
  .section {
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 10px;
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
  .bnd {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 2px 0;
  }
  .bnd-label {
    flex: 1;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  button.mini {
    padding: 1px 6px;
    font-size: 11px;
    background: #22282e;
    border-color: #3a4048;
    color: #ccc;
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
  .status.open {
    background: #264d26;
  }
  .status.error {
    background: #662626;
  }
  button.toggle {
    background: #222;
    border-color: #444;
    color: #888;
  }
  button.toggle.on {
    background: #2a3a4a;
    border-color: #4a6a8a;
    color: #e0f0ff;
  }
  button.capture {
    background: #2a3a4a;
    border-color: #4a6a8a;
    color: #e0f0ff;
  }
  .error {
    color: #ff8888;
  }
  .muted {
    color: #888;
    font-size: 12px;
    margin: 0;
  }
</style>
