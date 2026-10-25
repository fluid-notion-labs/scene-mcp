<script>
  import { app, fetchEntities, clearSolo } from './store.svelte.js';
  import EntityRow from './EntityRow.svelte';
</script>

{#if app.entities}
  {#each app.entities.children as child}
    <EntityRow node={child} depth={0} />
  {/each}
  {#if app.soloKey}
    <button type="button" class="solo-exit" onclick={clearSolo}>solo: {app.soloKey} — exit</button>
  {/if}
{:else}
  <p class="empty">no saved scenes found</p>
{/if}

<style>
  .empty {
    color: #666;
    font-size: 12px;
    font-style: italic;
  }
  .solo-exit {
    margin-top: 6px;
    align-self: flex-start;
    background: #4a3a10;
    border: 1px solid #8a6a10;
    color: #ffd94f;
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 4px;
    cursor: pointer;
  }
</style>
