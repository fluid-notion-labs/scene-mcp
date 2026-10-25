<script>
  import { app, clearSelection } from './store.svelte.js';

  function featuresText(features) {
    return features.map((f) => `${f.id} (${f.role})`).join(', ');
  }
</script>

{#if app.selection}
  <div class="info-card">
    <button class="close" onclick={clearSelection}>×</button>
    <b>{app.selection.name}</b>
    {#if app.selection.sceneId !== undefined}
      <span class="meta">scene_id: {app.selection.sceneId}</span>
    {/if}
    {#if app.selection.verts !== null}
      <span class="meta"
        >verts: {app.selection.verts.toLocaleString()} · faces:
        {app.selection.faces.toLocaleString()}</span
      >
    {/if}
    {#if app.selection.part}
      <span class="meta">part: {app.selection.part.part_id}</span>
      {#if app.selection.part.label}
        <span class="meta">label: {app.selection.part.label}</span>
      {/if}
      {#if app.selection.part.notes}
        <span class="meta note">{app.selection.part.notes}</span>
      {/if}
      {#if app.selection.part.features?.length}
        <span class="meta note">features: {featuresText(app.selection.part.features)}</span>
      {/if}
    {:else}
      <span class="meta note">no extras</span>
    {/if}
  </div>
{/if}

<style>
  .info-card {
    position: absolute;
    bottom: 16px;
    right: 16px;
    width: 260px;
    padding: 12px;
    background: rgba(20, 23, 26, 0.95);
    border: 1px solid #333;
    border-radius: 6px;
    color: #ccc;
    font-size: 13px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    pointer-events: auto;
  }
  .close {
    position: absolute;
    top: 4px;
    right: 6px;
    background: transparent;
    border: none;
    color: #888;
    font-size: 18px;
    cursor: pointer;
    padding: 0;
    line-height: 1;
  }
  .meta {
    color: #999;
  }
  .note {
    font-style: italic;
    white-space: pre-wrap;
  }
</style>
