<script>
  import { app, effDisplay, setEntityVisibility, soloEntity, loadModelUrl } from './store.svelte.js';
  import EntityRow from './EntityRow.svelte';

  const { node, depth } = $props();

  const kind = $derived(node.kind || (node.url ? 'model' : 'dir'));
  const isModel = $derived(kind === 'model');
  const isScan = $derived(kind === 'scan');
  const disabled = $derived(!!node.disabled);
  const eff = $derived(effDisplay(node));
  const key = $derived(isScan ? `scan:${node.scan_id}` : node.url || null);
  const SCAN_GLYPH = { voxels: '▦', walls: '≡', fit: '⊞', sheets: '▤', layout: '⌗' };

  function eye(e) {
    // click: toggle; shift-click: reset to inherit; alt-click: solo
    if (e.altKey) {
      soloEntity(key);
      return;
    }
    const vis = e.shiftKey ? 'inherit' : eff === 'off' ? 'on' : 'off';
    setEntityVisibility(key, vis);
  }

  function rowClick() {
    if (isModel && !disabled) loadModelUrl(node.url);
  }
</script>

{#if !disabled}
  <div class="row p-{kind}" class:off={eff === 'off'} style="padding-left: {8 + depth * 14}px" onclick={rowClick}>
    <span class="label">
      {#if isScan}{SCAN_GLYPH[node.mode] || '◇'}{:else if kind === 'dir'}▸{:else if disabled}†{/if}
      {node.name}
    </span>
    {#if (isModel || isScan) && key}
      <button
        type="button"
        class="eye"
        class:off={eff === 'off'}
        title="visibility (shift-click reset, alt-click solo)"
        onclick={eye}
      >👁</button>
    {/if}
  </div>
  {#if node.children?.length}
    {#each node.children as child}
      <EntityRow node={child} depth={depth + 1} />
    {/each}
  {/if}
{/if}

<style>
  .row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 2px 6px;
    cursor: pointer;
    user-select: none;
    border-radius: 4px;
    font-size: 12px;
    white-space: nowrap;
  }
  .row:hover {
    background: #273038;
  }
  .row.off {
    opacity: 0.35;
  }
  .p-model .label {
    color: #9cc4e4;
  }
  .p-scan .label {
    color: #b8a6d9;
  }
  .p-dir .label {
    color: #888;
  }
  .label {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .eye {
    background: transparent;
    border: none;
    color: #aaa;
    cursor: pointer;
    font-size: 11px;
    padding: 0 2px;
  }
  .eye.off {
    opacity: 0.3;
  }
</style>
