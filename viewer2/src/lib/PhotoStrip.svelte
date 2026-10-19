<script>
  // Photos accordion body: thumbnails of the reference photos stored in
  // scene-api (POST /api/photos by this viewer or any client), with delete.
  // The agent reads the same photos via get_viewer_photo.
  import { app, deletePhoto } from './store.svelte.js';

  async function remove(id) {
    try {
      await deletePhoto(id);
    } catch (err) {
      console.error(`photo delete failed: ${err.message}`);
    }
  }

  function size(bytes) {
    return bytes >= 1024 * 1024 ? `${(bytes / 1048576).toFixed(1)} MB` : `${Math.ceil(bytes / 1024)} KB`;
  }
</script>

{#if app.photos.length === 0}
  <p class="muted">no photos yet — 📷 capture or upload from any client</p>
{:else}
  <div class="strip">
    {#each app.photos as photo (photo.id)}
      <figure>
        <img src={`/api/photos/${photo.id}`} alt={photo.name} loading="lazy" />
        <figcaption>
          <span class="name" title={photo.name}>{photo.name}</span>
          <span class="meta">{size(photo.bytes)}</span>
          <button class="del" onclick={() => remove(photo.id)} title="delete">✕</button>
        </figcaption>
      </figure>
    {/each}
  </div>
{/if}

<style>
  .strip {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(96px, 1fr));
    gap: 6px;
  }
  figure {
    margin: 0;
    position: relative;
  }
  img {
    width: 100%;
    aspect-ratio: 4 / 3;
    object-fit: cover;
    border-radius: 3px;
    border: 1px solid #333;
    background: #111;
    display: block;
  }
  figcaption {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 10px;
    color: #888;
    margin-top: 2px;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    color: #555;
  }
  .del {
    margin-left: auto;
    padding: 0 4px;
    font-size: 10px;
    background: transparent;
    border: none;
    color: #844;
    cursor: pointer;
  }
  .del:hover {
    color: #ff8888;
  }
</style>
