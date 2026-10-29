<script>
  import { onMount } from 'svelte';
  import Scene3D from './lib/Scene3D.svelte';
  import SceneTree from './lib/SceneTree.svelte';
  import InfoCard from './lib/InfoCard.svelte';
  import EntityTree from './lib/EntityTree.svelte';
  import PhotoStrip from './lib/PhotoStrip.svelte';
  import GeorefModal from './lib/GeorefModal.svelte';
  import { app, loadModelUrl, reloadModel, connectEvents, fetchEntities, fetchPhotos, uploadPhoto, fileToDataUrl, updateBoundary, deleteBoundary, totalSelectedSegments, selectAllSegments, clearSegmentSelection, extrudeFence, envelopeSupported, saveEnvelope, modelPath, fetchAnnotations, fetchScanStatus, fetchScanHistory, startScan, stopScan, deleteScan, showScan, removeScanGroup, toggleScanGroup, toggleLiveGroup, ANNOTATION_GROUPS } from './lib/store.svelte.js';

  // --- scans -------------------------------------------------------------
  // Run one of the server's scan modes against a model file; results
  // arrive as annotations (SSE 'annotations' bump) and in the history.
  let scanPath = $state('');
  let scanNodes = $state('');
  let scanMode = $state('voxels');
  let scanVoxel = $state(0.5);
  let scanAnimate = $state(false);
  let scanTargetStep = $state(0.09);
  let scanRoofH = $state(3.0);
  let scanMinLen = $state(1.0);
  let scanBusy = $state(false);
  let scanError = $state(null);
  let statusTimer = null;

  /** Prefill from the loaded model: /work/x/y.glb -> work/x/y.glb. */
  function prefillScanPath() {
    const p = modelPath();
    return p.startsWith('/') ? p.slice(1) : p;
  }

  async function onRunScan() {
    if (scanBusy) return;
    scanBusy = true;
    scanError = null;
    try {
      const body = { path: scanPath || prefillScanPath(), mode: scanMode };
      const nodes = scanNodes.split(',').map((s) => s.trim()).filter(Boolean);
      if (nodes.length) body.nodes = nodes;
      if (scanMode === 'voxels') {
        body.voxel = scanVoxel;
        body.animate = scanAnimate;
      } else if (scanMode === 'layout') {
        body.roof_h = scanRoofH;
        body.min_len = scanMinLen;
      } else if (scanMode === 'fit' || scanMode === 'sheets') {
        body.target_step = scanTargetStep;
      }
      await startScan(body);
      pollScanStatus();
    } catch (err) {
      scanError = err.message;
    } finally {
      scanBusy = false;
    }
  }

  async function onStopScan() {
    await stopScan();
    pollScanStatus();
  }

  /** Poll 1s while a scan runs; refresh history + annotations on finish. */
  function pollScanStatus() {
    fetchScanStatus();
    if (statusTimer) return;
    statusTimer = setInterval(() => {
      fetchScanStatus();
      if (app.scanStatus?.running) fetchAnnotations(); // animate reveal
      if (!app.scanStatus?.running) {
        clearInterval(statusTimer);
        statusTimer = null;
        fetchAnnotations();
        fetchScanHistory();
      }
    }, 1000);
  }

  /** Grouped live annotation counts for the panel rows. */
  function liveAnnotationGroups() {
    const counts = new Map();
    for (const a of app.annotations) {
      const m = /^(vox|fit|sheet|wall|open|plane|hit|seed|gw|gr|gx)-/.exec(a.id || '');
      if (!m) continue;
      counts.set(m[1], (counts.get(m[1]) || 0) + 1);
    }
    return [...counts.entries()].map(([prefix, count]) => ({ prefix, count }));
  }

  // Envelope (voxel-region selection). The selection POSTs to the project
  // recipe; the server snaps it to the voxel grid and re-renders.
  let envelopeBusy = $state(false);
  let envelopeError = $state(null);
  function toggleEnvelopeSelect() {
    envelopeError = null;
    if (app.envelopeSelect) {
      app.envelopeSelect = false;
      return;
    }
    app.boundaryDrawing = false; // one draw mode at a time
    app.envelopeSelect = true;
  }
  async function onClearEnvelope() {
    if (envelopeBusy) return;
    envelopeBusy = true;
    envelopeError = null;
    try {
      await saveEnvelope(null);
    } catch (err) {
      envelopeError = err.message;
    } finally {
      envelopeBusy = false;
    }
  }

  // Fence extrusion of selected boundary segments (#61). The profile is a
  // rectangle from height × thickness; /api/fence accepts any closed polygon.
  let fenceHeight = $state(1.2);
  let fenceThickness = $state(0.05);
  let fenceBusy = $state(false);
  let fenceError = $state(null);
  async function onExtrudeFence() {
    if (fenceBusy) return;
    fenceBusy = true;
    fenceError = null;
    const t = fenceThickness / 2;
    const profile = [[-t, 0], [t, 0], [t, fenceHeight], [-t, fenceHeight]];
    try {
      for (const [id, segs] of Object.entries(app.segmentSelection)) {
        if (segs.length) await extrudeFence(id, segs, profile);
      }
      clearSegmentSelection();
    } catch (err) {
      fenceError = err.message;
    } finally {
      fenceBusy = false;
    }
  }

  // --- georef (user-guided image georeferencing, docs.overlay-user-guided)
  // Paste Google Maps screenshots in the modal, click anchors, paste
  // coordinates; solved JSON goes back to the agent for compositing. The
  // drape preview maps the solved bounds onto the terrain: needs the
  // terrain origin lat/lon (the point the terrain was fetched around).
  let georefOpen = $state(false);
  let geoOrigin = $state(''); // "lat, lon" of the terrain patch origin
  let geoMsg = $state(null);
  function onDrape(ov) {
    const m = geoOrigin.match(/(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)/);
    if (!m) {
      geoMsg = { text: 'set the terrain origin lat, lon first', ok: false };
      return;
    }
    const latO = +m[1], lonO = +m[2];
    const MPD_LAT = 110574;
    const MPD_LON = 111320 * Math.cos((latO * Math.PI) / 180);
    const b = ov.result.bounds;
    // Terrain axes: +x = west, +z = north.
    const xOf = (lon) => (lonO - lon) * MPD_LON;
    const zOf = (lat) => (lat - latO) * MPD_LAT;
    const corners = [
      [xOf(b.west), 0, zOf(b.north)],
      [xOf(b.east), 0, zOf(b.north)],
      [xOf(b.east), 0, zOf(b.south)],
      [xOf(b.west), 0, zOf(b.south)],
    ];
    window.__viewer?.addGeoOverlay({ corners, imageDataUrl: ov.imageDataUrl });
    georefOpen = false;
    geoMsg = {
      text: `overlay draped (${ov.w}×${ov.h}px, ${(b.east - b.west).toFixed(5)}° wide) — check alignment; "clear overlay" removes it`,
      ok: true,
    };
  }
  function onClearOverlay() {
    window.__viewer?.clearGeoOverlay();
    geoMsg = { text: 'overlay removed', ok: true };
  }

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
        const name = 'viewer-' + (file.name || `photo-${Date.now()}.jpg`);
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
    fetchAnnotations();
    fetchScanStatus();
    fetchScanHistory();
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
    <strong>viewer</strong>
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
      <summary>Boundaries ({app.boundaries.length})</summary>
      <div class="section">
        <label class="row">
          <input type="checkbox" bind:checked={app.settings.showBoundaries} />
          show
        </label>
        <label class="row">
          <input type="checkbox" bind:checked={app.settings.showBoundaryLabels} />
          labels
        </label>
        <button
          class="toggle"
          class:on={app.boundaryDrawing}
          onclick={() => {
            app.envelopeSelect = false; // one draw mode at a time
            app.boundaryDrawing = !app.boundaryDrawing;
          }}
        >
          ✏️ draw boundary
        </button>
        {#each app.boundaries as b (b.id)}
          <div class="bnd">
            <span class="bnd-label">{b.label || 'boundary'}</span>
            <button
              class="mini"
              title="select all segments"
              onclick={() => selectAllSegments(b.id, b.points.length >= 3 ? b.points.length : b.points.length - 1)}
            >◇</button>
            <button
              class="mini"
              title="rename"
              onclick={() => {
                const name = prompt('boundary name', b.label || '');
                if (name !== null) updateBoundary(b.id, { label: name || null });
              }}>✎</button>
            <button class="mini" title="delete" onclick={() => deleteBoundary(b.id)}>✕</button>
            {#if (app.segmentSelection[b.id]?.length) ?? 0}
              <span class="sel-count">{app.segmentSelection[b.id].length}/{b.points.length >= 3 ? b.points.length : b.points.length - 1}</span>
            {/if}
          </div>
        {/each}
        {#if app.boundaryDrawing}
          <p class="muted">drawing: click terrain to drop corners · Enter closes · Esc cancels</p>
        {:else}
          <p class="muted">click a segment to select (yellow) · click again to deselect</p>
        {/if}
        <div class="fence-row">
          <label>H <input type="number" min="0.1" max="10" step="0.1" bind:value={fenceHeight} /></label>
          <label>T <input type="number" min="0.01" max="1" step="0.01" bind:value={fenceThickness} /></label>
        </div>
        <button
          class="toggle"
          class:on={totalSelectedSegments() > 0}
          disabled={fenceBusy || totalSelectedSegments() === 0}
          onclick={onExtrudeFence}
        >
          ⬆ extrude fence ({totalSelectedSegments()})
        </button>
        {#if fenceBusy}
          <p class="muted">extruding…</p>
        {:else if fenceError}
          <p class="error">{fenceError}</p>
        {/if}
        {#if totalSelectedSegments() > 0}
          <button class="mini" onclick={clearSegmentSelection}>clear selection</button>
        {/if}
      </div>
    </details>

    <details open>
      <summary>Envelope</summary>
      <div class="section">
        {#if !envelopeSupported()}
          <p class="muted">open a /work/ project recipe to set an envelope</p>
        {:else}
          <label class="row">
            voxel
            <select bind:value={app.settings.envelopeVoxel}>
              <option value={0.1}>100 mm</option>
              <option value={0.15}>150 mm</option>
            </select>
          </label>
          <label class="row">H <input type="number" min="0.5" max="20" step="0.5" bind:value={app.settings.envelopeHeight} /></label>
          <button class="toggle" class:on={app.envelopeSelect} disabled={envelopeBusy} onclick={toggleEnvelopeSelect}>
            ▦ select envelope
          </button>
          {#if app.envelopeSelect}
            <p class="muted">click two opposite corners · Esc cancels</p>
          {/if}
          {#if app.envelope}
            <p class="muted">
              {(app.envelope.max[0] - app.envelope.min[0]).toFixed(2)} × {(app.envelope.max[2] - app.envelope.min[2]).toFixed(2)} × {(app.envelope.max[1] - app.envelope.min[1]).toFixed(2)} m
              @ {Math.round(app.envelope.voxel * 1000)} mm
            </p>
            <button class="mini" disabled={envelopeBusy} onclick={onClearEnvelope}>clear envelope</button>
          {/if}
          {#if envelopeError}
            <p class="error">{envelopeError}</p>
          {/if}
        {/if}
      </div>
    </details>

    <details open>
      <summary>Scans</summary>
      <div class="section">
        <label class="row">
          model
          <input type="text" bind:value={scanPath} placeholder={prefillScanPath()} />
        </label>
        <label class="row">
          nodes
          <input type="text" bind:value={scanNodes} placeholder="blank = whole model, e.g. house" />
        </label>
        <label class="row">
          mode
          <select bind:value={scanMode}>
            <option value="voxels">voxels</option>
            <option value="walls">walls</option>
            <option value="fit">fit</option>
            <option value="sheets">sheets</option>
            <option value="layout">layout</option>
          </select>
        </label>
        {#if scanMode === 'voxels'}
          <label class="row">voxel m <input type="number" min="0.05" max="2" step="0.05" bind:value={scanVoxel} /></label>
          <label class="row">
            <input type="checkbox" bind:checked={scanAnimate} />
            animate reveal
          </label>
        {:else if scanMode === 'layout'}
          <label class="row">roof h m <input type="number" min="1" max="12" step="0.5" bind:value={scanRoofH} /></label>
          <label class="row">min wall m <input type="number" min="0.1" max="10" step="0.1" bind:value={scanMinLen} /></label>
        {:else if scanMode === 'fit' || scanMode === 'sheets'}
          <label class="row">target step m <input type="number" min="0.05" max="0.3" step="0.01" bind:value={scanTargetStep} /></label>
        {/if}
        <p class="muted">
          {#if scanMode === 'voxels'}
            independent · fills the voxel cache layout reuses
          {:else if scanMode === 'walls'}
            independent
          {:else if scanMode === 'fit'}
            independent · stores the wall-grid fit that sheets uses
          {:else if scanMode === 'sheets'}
            depends on fit — {app.scanStatus?.fit ? '✓ fit stored' : 'no fit stored: auto-fits first'}
          {:else if scanMode === 'layout'}
            depends on voxels — {app.scanStatus?.voxels ? `✓ cache ${app.scanStatus.voxels.dims.join('×')} @ ${app.scanStatus.voxels.voxel}m` : 'no cache: rescans voxels first'} (reuses cache only when voxel + footprint match)
          {/if}
        </p>
        <div class="fence-row">
          <button class="toggle" disabled={scanBusy || app.scanStatus?.running} onclick={onRunScan}>▶ run scan</button>
          <button class="toggle" disabled={!app.scanStatus?.running} onclick={onStopScan}>■ stop</button>
        </div>
        {#if app.scanStatus?.running}
          <p class="muted">{app.scanStatus.mode}: {app.scanStatus.progress}</p>
        {:else if app.scanStatus?.progress}
          <p class="muted">{app.scanStatus.progress}</p>
        {/if}
        {#if scanError}
          <p class="error">{scanError}</p>
        {/if}

        {#if liveAnnotationGroups().length}
          <p class="muted">current result:</p>
          {#each liveAnnotationGroups() as g (g.prefix)}
            <div class="scan-row">
              <span class="scan-label">{ANNOTATION_GROUPS[g.prefix] || g.prefix} ({g.count})</span>
              <button class="mini eye-btn" class:off={app.liveGroupsHidden[g.prefix]}
                onclick={() => toggleLiveGroup(g.prefix)}
                title={app.liveGroupsHidden[g.prefix] ? 'show' : 'hide'}>👁</button>
            </div>
          {/each}
        {/if}

        {#if app.scanGroups.length}
          <p class="muted">loaded past scans:</p>
          {#each app.scanGroups as g (g.key)}
            <div class="scan-row">
              <span class="scan-label" class:dimmed={!g.visible}>{g.label} ({g.annotations.length})</span>
              <button class="mini eye-btn" class:off={!g.visible}
                onclick={() => toggleScanGroup(g.key)}
                title={g.visible ? 'hide' : 'show'}>👁</button>
              <button class="mini" onclick={() => removeScanGroup(g.key)} title="remove from view">✕</button>
            </div>
          {/each}
        {/if}

        {#if app.scanHistory.length}
          <p class="muted">history:</p>
          {#each app.scanHistory.slice(-8).reverse() as h (h.id)}
            <div class="scan-row">
              <span class="scan-label">#{h.id} {h.mode}{h.footprint ? ' ' + h.footprint : ''}</span>
              <button class="mini" onclick={() => showScan(h.id)} title="show in 3D">show</button>
              <button class="mini" onclick={() => deleteScan(h.id)} title="delete">✕</button>
            </div>
          {/each}
        {/if}
      </div>
    </details>

    <details open>
      <summary>Georef</summary>
      <div class="section">
        <button class="toggle" onclick={() => (georefOpen = true)}>🗺 georeference an image</button>
        <p class="muted">paste Google Maps screenshots, click anchors, paste coordinates → solved JSON for the agent; or drape it over the terrain directly.</p>
        <label class="row">
          terrain origin
          <input type="text" bind:value={geoOrigin} placeholder="lat, lon (ask the agent)" />
        </label>
        <div class="fence-row">
          <button class="mini" onclick={onClearOverlay} title="remove the draped overlay">clear overlay</button>
        </div>
        {#if geoMsg}
          <p class="muted" class:error={!geoMsg.ok}>{geoMsg.text}</p>
        {/if}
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
    <!-- kept mounted so pasted images and anchors survive open/close -->
    <GeorefModal open={georefOpen} onDrape={onDrape} onClose={() => (georefOpen = false)} />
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
  .sel-count {
    font-size: 10px;
    color: #ffd94f;
    font-family: ui-monospace, monospace;
  }
  .fence-row {
    display: flex;
    gap: 8px;
  }
  .fence-row input {
    width: 60px;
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
  .scan-row {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 2px 0;
  }
  .scan-label {
    flex: 1;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .scan-label.dimmed {
    opacity: 0.4;
  }
  .eye-btn {
    font-size: 11px;
  }
  .eye-btn.off {
    opacity: 0.3;
    filter: grayscale(1);
  }
</style>
