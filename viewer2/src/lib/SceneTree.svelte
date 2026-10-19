<script>
  import { getModelRoot } from './store.svelte.js';
  import TreeNode from './TreeNode.svelte';

  let root = $state(null);

  $effect(() => {
    root = getModelRoot();
  });
</script>

{#if root}
  <div class="tree">
    {#each root.children as child}
      <TreeNode node={child} depth={0} />
    {/each}
  </div>
{:else}
  <p class="empty">no model loaded</p>
{/if}

<style>
  .tree {
    display: flex;
    flex-direction: column;
    gap: 1px;
    font-size: 12px;
  }
  .empty {
    color: #666;
    font-size: 12px;
    font-style: italic;
  }
</style>
