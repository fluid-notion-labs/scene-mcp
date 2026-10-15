<script>
  import Scene3D from './lib/Scene3D.svelte';

  let url = $state('/fixtures/sample.glb');
  let loading = $state(false);
</script>

<main>
  <header>
    <strong>viewer2</strong>
    <label>
      URL
      <input type="text" bind:value={url} onkeydown={(e) => e.key === 'Enter' && (url = url)} />
    </label>
    <button onclick={() => (url = '/fixtures/sample.glb')}>sample</button>
    <button onclick={() => (url = '/api/scene.glb')}>live</button>
  </header>
  <div class="viewport">
    {#key url}
      <Scene3D {url} />
    {/key}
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
    width: 100vw;
    height: 100vh;
  }
  header {
    display: flex;
    gap: 12px;
    align-items: center;
    padding: 8px 12px;
    background: #1f2328;
    border-bottom: 1px solid #333;
  }
  label {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 1;
  }
  input {
    flex: 1;
    min-width: 120px;
    padding: 4px 8px;
    background: #111;
    border: 1px solid #444;
    color: inherit;
  }
  button {
    cursor: pointer;
    padding: 4px 10px;
    background: #2a3a4a;
    border: 1px solid #4a6a8a;
    color: #e0f0ff;
    border-radius: 4px;
  }
  .viewport {
    position: relative;
    overflow: hidden;
  }
</style>
