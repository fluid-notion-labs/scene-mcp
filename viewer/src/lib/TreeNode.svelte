<script>
  import { app, clearSelection, selectObject } from './store.svelte.js';
  import TreeNode from './TreeNode.svelte';

  const { node, depth } = $props();

  let expanded = $state(depth < 1);
  const hasKids = $derived(node.children && node.children.length > 0);
  const label = $derived(node.userData?.part?.label);
  const isHidden = $derived(!!app.hidden[node.uuid]);

  function toggle(e) {
    e.stopPropagation();
    expanded = !expanded;
  }

  // Hide/show this node in the 3D scene. node.visible is the three.js
  // source of truth (subtree hides with the parent); app.hidden mirrors it
  // so the eye state renders reactively.
  function toggleVisible(e) {
    e.stopPropagation();
    const hidden = !isHidden;
    app.hidden[node.uuid] = hidden;
    node.visible = !hidden;
  }

  function click() {
    if (app.selection?.uuid === node.uuid) {
      clearSelection();
    } else {
      selectObject(node);
    }
  }
</script>

<button type="button" class="row" class:selected={app.selection?.uuid === node.uuid}
  class:hidden={isHidden}
  style="padding-left: {depth * 14}px" onclick={click} aria-label={node.name || 'node'}>
  <span class="caret" role="button" tabindex="0" onclick={toggle} aria-label="toggle">
    {hasKids ? (expanded ? '▾' : '▸') : ''}
  </span>
  <span class="name">
    {node.name || '(unnamed)'}{label ? ' — ' + label : ''}
  </span>
  <span class="kind">
    {node.isMesh ? (node.userData?.part ? 'part' : 'mesh') : hasKids ? 'group' : ''}
  </span>
  <span class="eye" role="button" tabindex="0" class:off={isHidden}
    onclick={toggleVisible} aria-label={isHidden ? 'show' : 'hide'} title={isHidden ? 'show in scene' : 'hide from scene'}>
    👁
  </span>
</button>

{#if expanded && hasKids}
  <div class="children">
    {#each node.children as child}
      <TreeNode node={child} depth={depth + 1} />
    {/each}
  </div>
{/if}

<style>
  .row {
    display: flex;
    align-items: center;
    gap: 4px;
    width: 100%;
    padding: 2px 6px 2px 0;
    cursor: pointer;
    user-select: none;
    border-radius: 4px;
    white-space: nowrap;
    background: transparent;
    border: none;
    color: inherit;
    font: inherit;
    text-align: left;
  }
  .row:hover {
    background: #273038;
  }
  .row.selected {
    background: #3a4a5a;
  }
  .row.hidden .name {
    opacity: 0.4;
    text-decoration: line-through;
  }
  .eye {
    flex-shrink: 0;
    font-size: 11px;
    opacity: 0.45;
    cursor: pointer;
    padding: 0 2px;
  }
  .eye:hover {
    opacity: 1;
  }
  .eye.off {
    opacity: 0.2;
    filter: grayscale(1);
  }
  .caret {
    display: inline-block;
    width: 14px;
    text-align: center;
    color: #888;
  }
  .name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .kind {
    font-size: 10px;
    color: #777;
    text-transform: uppercase;
    padding: 1px 4px;
    background: #222;
    border-radius: 3px;
    flex-shrink: 0;
  }
  .children {
    padding-left: 0;
  }
</style>
