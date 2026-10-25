<script>
  // User-guided image georeferencing (docs.overlay-user-guided). Port of
  // the standalone /tools/georef page into a viewer2 modal: paste Google
  // Maps screenshots, click anchor points, paste their coordinates, solve
  // scale/bounds, and hand the JSON to the agent — or drape the image
  // over the terrain directly as a preview.
  import { onMount } from 'svelte';

  let { open = true, onDrape, onClose } = $props();

  let images = $state([]); // {name, url, w, h, anchors: [{x,y,lat,lon}]}
  let current = $state(-1);
  let pending = $state(null); // {x, y, idx} awaiting coordinates
  let coordInput = $state('');
  let parseInfo = $state(null); // {text, ok}
  let stageEl = $state(null);
  let stageInner = $state(null);
  let viewScale = $state(1);

  const byId = (id) => document.getElementById(id); // ids are unique; modal is exclusive

  function fitScale(w, h) {
    const stage = stageEl;
    if (!stage) return 1;
    return Math.min(1, (stage.clientWidth - 40) / w, (stage.clientHeight - 40) / h);
  }

  function imgEl() {
    return stageInner?.querySelector('img');
  }

  function setZoom(s, cx, cy) {
    if (current < 0) return;
    const im = images[current];
    const img = imgEl();
    if (!img) return;
    const old = viewScale;
    viewScale = Math.min(8, Math.max(0.05, s));
    img.style.width = im.w * viewScale + 'px';
    for (const d of stageInner.querySelectorAll('.pin')) {
      const i = +d.dataset.idx;
      d.style.left = im.anchors[i].x * viewScale + 'px';
      d.style.top = im.anchors[i].y * viewScale + 'px';
    }
    if (cx != null) {
      stageEl.scrollLeft += (viewScale - old) * cx;
      stageEl.scrollTop += (viewScale - old) * cy;
    }
  }

  function onStageClick(e) {
    if (current < 0) return;
    const img = imgEl();
    if (!img) return;
    const r = img.getBoundingClientRect();
    const x = Math.round((e.clientX - r.left) / viewScale);
    const y = Math.round((e.clientY - r.top) / viewScale);
    if (x < 0 || y < 0 || x >= images[current].w || y >= images[current].h) return;
    pending = { x, y, idx: images[current].anchors.length };
    images[current].anchors.push({ x, y, lat: null, lon: null });
    coordInput = '';
    setTimeout(() => byId('coordInput')?.focus(), 0);
  }

  function addImage(name, url) {
    const im = new Image();
    im.onload = () => {
      images = [...images, { name, url, w: im.naturalWidth, h: im.naturalHeight, anchors: [] }];
      current = images.length - 1;
      viewScale = fitScale(im.naturalWidth, im.naturalHeight);
      maybeCopyAnchors();
    };
    im.src = url;
  }

  function loadImagePath() {
    const p = byId('pathInput')?.value.trim();
    if (!p) return;
    const path = /^https?:/.test(p) || p.startsWith('/') ? p : '/' + p;
    addImage(path.split('/').pop(), path);
  }

  function onPaste(e) {
    if (!open) return;
    for (const item of e.clipboardData.items) {
      if (item.type.startsWith('image/')) {
        const r = new FileReader();
        r.onload = () => addImage('pasted ' + new Date().toTimeString().slice(0, 5), r.result);
        r.readAsDataURL(item.getAsFile());
        return;
      }
      if (item.type === 'text/plain') {
        const t = e.clipboardData.getData('text').trim();
        if (/^https?:\/\/\S+\.(png|jpe?g|webp|gif)$/i.test(t)) {
          addImage(t.split('/').pop(), t);
          return;
        }
      }
    }
  }

  function onDrop(e) {
    e.preventDefault();
    const f = e.dataTransfer.files[0];
    if (f && f.type.startsWith('image/')) {
      const r = new FileReader();
      r.onload = () => addImage(f.name, r.result);
      r.readAsDataURL(f);
    }
  }

  function parseCoords(text) {
    const m = text.match(/([-+]?\d+(?:\.\d+)?)\s*°?\s*([NS])?[,\s]+([-+]?\d+(?:\.\d+)?)\s*°?\s*([EW])?/i);
    if (!m) return null;
    let a = parseFloat(m[1]), b = parseFloat(m[3]);
    const s1 = (m[2] || '').toUpperCase(), s2 = (m[4] || '').toUpperCase();
    if (s1 === 'S') a = -Math.abs(a);
    if (s1 === 'N') a = Math.abs(a);
    if (s2 === 'W') b = -Math.abs(b);
    if (s2 === 'E') b = Math.abs(b);
    let lat, lon;
    if (s1 && s2) { lat = a; lon = b; }
    else if (Math.abs(a) > 90 && Math.abs(b) <= 90) { lon = a; lat = b; }
    else if (b > 90 || (b > 0 && a < 0)) { lat = a; lon = b; }
    else if (a < 0 && b > 0) { lat = a; lon = b; }
    else if (a > 0 && b < 0) { lon = a; lat = b; }
    else { lat = a; lon = b; }
    if (Math.abs(lat) > 90 || Math.abs(lon) > 180) return null;
    return { lat, lon };
  }

  function applyCoords() {
    if (!pending || current < 0) return;
    const c = parseCoords(coordInput);
    if (!c) {
      parseInfo = { text: 'could not parse coordinates', ok: false };
      return;
    }
    const a = images[current].anchors[pending.idx];
    images[current].anchors = images[current].anchors.map((x, i) =>
      i === pending.idx ? { ...x, lat: c.lat, lon: c.lon } : x
    );
    parseInfo = { text: `parsed: lat ${c.lat}, lon ${c.lon}`, ok: true };
    pending = null;
    coordInput = '';
  }

  function removeAnchor(i) {
    images[current].anchors = images[current].anchors.filter((_, j) => j !== i);
    pending = null;
  }

  function clearAnchors() {
    if (current >= 0) {
      images[current].anchors = [];
      pending = null;
    }
  }

  function removeImage(i) {
    images = images.filter((_, j) => j !== i);
    if (current >= images.length) current = images.length - 1;
    pending = null;
  }

  let copyFromLabel = $state(null);
  function maybeCopyAnchors() {
    const n = images.length;
    copyFromLabel =
      n >= 2 &&
      images[n - 1].w === images[n - 2].w &&
      images[n - 1].h === images[n - 2].h &&
      images[n - 2].anchors.some((a) => a.lat != null)
        ? `copy anchors from ${images[n - 2].name}`
        : null;
  }
  function copyAnchors() {
    const n = images.length;
    images[n - 1].anchors = images[n - 2].anchors.map((a) => ({ ...a }));
  }

  function solved(im) {
    const pts = im.anchors.filter((a) => a.lat != null);
    if (pts.length < 2) return null;
    const coslat = Math.cos((Math.PI / 2) * (pts.reduce((s, a) => s + a.lat, 0) / pts.length) / 90);
    const MPD_LAT = 110574, MPD_LON = 111320 * coslat;
    const n = pts.length;
    const sx = pts.reduce((s, a) => s + a.x, 0), sy = pts.reduce((s, a) => s + a.y, 0);
    const slon = pts.reduce((s, a) => s + a.lon, 0), slat = pts.reduce((s, a) => s + a.lat, 0);
    const sxx = pts.reduce((s, a) => s + a.x * a.x, 0), syy = pts.reduce((s, a) => s + a.y * a.y, 0);
    const sxlon = pts.reduce((s, a) => s + a.x * a.lon, 0), sylat = pts.reduce((s, a) => s + a.y * a.lat, 0);
    const d1 = n * sxx - sx * sx, d2 = n * syy - sy * sy;
    if (d1 === 0 || d2 === 0) return null;
    const a1 = (n * sxlon - sx * slon) / d1, b1 = (slon - a1 * sx) / n;
    const a2 = (n * sylat - sy * slat) / d2, b2 = (slat - a2 * sy) / n;
    const latOf = (y) => a2 * y + b2, lonOf = (x) => a1 * x + b1;
    // Scale magnitudes: east-right images have a1>0 (lon grows with x);
    // downward y means a2<0 (lat shrinks with y). Positive = not flipped.
    // (The standalone reference used -a1, which flags every correctly
    // oriented image as flipped.)
    const mPerPxX = a1 * MPD_LON, mPerPxY = -a2 * MPD_LAT;
    const bounds = { west: lonOf(0), east: lonOf(im.w), south: latOf(im.h), north: latOf(0) };
    let maxRes = 0;
    for (const p of pts) {
      const res = Math.hypot((lonOf(p.x) - p.lon) * MPD_LON, (latOf(p.y) - p.lat) * MPD_LAT);
      maxRes = Math.max(maxRes, res);
    }
    return { a1, b1, a2, b2, mPerPxX, mPerPxY, bounds, maxRes, n };
  }

  function resultJson(im, s) {
    return {
      image: im.name, size: [im.w, im.h],
      m_per_px: { x: +s.mPerPxX.toFixed(5), y: +s.mPerPxY.toFixed(5) },
      bounds: {
        west: +s.bounds.west.toFixed(7), east: +s.bounds.east.toFixed(7),
        south: +s.bounds.south.toFixed(7), north: +s.bounds.north.toFixed(7),
      },
      anchors: im.anchors.map((a) => ({ x: a.x, y: a.y, lat: a.lat, lon: a.lon })),
    };
  }

  let copied = $state(false);
  function copyJson() {
    const im = images[current];
    const s = solved(im);
    if (!s) return;
    navigator.clipboard.writeText(JSON.stringify(resultJson(im, s)));
    copied = true;
    setTimeout(() => (copied = false), 2000);
  }

  function drape() {
    const im = images[current];
    const s = solved(im);
    if (!s) return;
    onDrape?.({ imageDataUrl: im.url, w: im.w, h: im.h, result: resultJson(im, s) });
  }

  function onKeydown(e) {
    if (!open) return;
    if (e.key === 'Escape') {
      if (pending) { // cancel pending anchor first
        if (current >= 0) images[current].anchors = images[current].anchors.filter((_, i) => i !== pending.idx);
        pending = null;
      } else {
        onClose?.();
      }
    }
  }

  onMount(() => {
    byId('coordInput')?.focus();
  });
</script>

<svelte:window onkeydown={onKeydown} onpaste={onPaste} />

<div class="georef-backdrop" style={open ? '' : 'display:none'} onclick={(e) => e.target === e.currentTarget && onClose?.()}>
  <div class="georef">
    <div class="stage" bind:this={stageEl}>
      <div class="zoomCtl">
        <button onclick={() => setZoom(viewScale * 1.4)}>+</button>
        <button onclick={() => setZoom(viewScale / 1.4)}>−</button>
        <button onclick={() => current >= 0 && setZoom(fitScale(images[current].w, images[current].h))}>fit</button>
        <button onclick={() => setZoom(1)}>1:1</button>
        <button class="close" onclick={onClose}>✕ close</button>
      </div>
      <div class="dropHint" style={images.length ? 'display:none' : ''}>
        paste an image (Ctrl+V), drop a file here, or load one by path →
      </div>
      <div class="stageInner" bind:this={stageInner} onclick={onStageClick}>
        {#if current >= 0}
          {@const im = images[current]}
          <img src={im.url} style="width:{im.w * viewScale}px" alt={im.name} draggable="false" />
          {#each im.anchors as a, i}
            <div class="pin" class:pending={pending?.idx === i}
              style="left:{a.x * viewScale}px; top:{a.y * viewScale}px" data-idx={i}>
              <span class="lbl">{a.lat != null ? `${a.lat.toFixed(6)}, ${a.lon.toFixed(6)}` : 'pending'}</span>
            </div>
          {/each}
        {/if}
      </div>
    </div>
    <div class="panel">
      <h1>georef</h1>
      <p class="sub">Click a point on the image, then paste the coordinates Google Maps shows for it
        (right-click the map → copy the pair at the top of the card; for a dropped pin use the pin's dot center).
        Two points fully georeference the image; order (lat,lon vs lon,lat) is auto-detected.</p>

      <div class="section">
        <h2>Images</h2>
        <div class="imgRow">
          <input type="text" id="pathInput" placeholder="/work/screenshot.png (served path or full URL)"
            onkeydown={(e) => e.key === 'Enter' && loadImagePath()} />
          <button onclick={loadImagePath}>load</button>
        </div>
        <div class="imgRow"><input type="file" accept="image/*" style="font-size:11px"
          onchange={(e) => { const f = e.target.files[0]; if (!f) return; const r = new FileReader(); r.onload = () => addImage(f.name, r.result); r.readAsDataURL(f); }} /></div>
        <div id="imgList">
          {#each images as im, i}
            <div class="imgRow">
              <button class:primary={i === current} onclick={() => { current = i; pending = null; viewScale = fitScale(im.w, im.h); }}>
                {i === current ? '▸ ' : ''}{im.name} {im.w}×{im.h} · {im.anchors.filter((a) => a.lat != null).length} pts
              </button>
              <button title="remove image" onclick={() => removeImage(i)}>✕</button>
            </div>
          {/each}
        </div>
      </div>

      <div class="section">
        <h2>Pending point</h2>
        <div class="imgRow">
          <input type="text" id="coordInput" bind:value={coordInput} disabled={!pending}
            placeholder="e.g. -33.866993, 114.978990"
            onkeydown={(e) => e.key === 'Enter' && applyCoords()} />
          <button disabled={!pending} onclick={applyCoords}>apply</button>
        </div>
        {#if parseInfo}<div class="hint" class:ok={parseInfo.ok} class:bad={!parseInfo.ok}>{parseInfo.text}</div>
        {:else}<div class="hint">click the image first, then paste coordinates</div>{/if}
      </div>

      {#if current >= 0}
        <div class="section">
          <h2>Anchors — {images[current].name}</h2>
          <table class="anchors">
            {#each images[current].anchors as a, i}
              <tr>
                <td>{i + 1}</td><td>{a.x},{a.y}</td>
                {#if a.lat != null}<td>{a.lat.toFixed(6)}, {a.lon.toFixed(6)}</td>
                {:else}<td class="hint">awaiting coords</td>{/if}
                <td><button onclick={() => removeAnchor(i)}>✕</button></td>
              </tr>
            {/each}
          </table>
          <div class="imgRow" style="margin-top:8px">
            {#if copyFromLabel}<button onclick={copyAnchors}>{copyFromLabel}</button>{/if}
            <button onclick={clearAnchors}>clear</button>
          </div>
        </div>

        {@const s = solved(images[current])}
        {#if s}
          <div class="section">
            <h2>Result</h2>
            <div id="scaleInfo">
              scale: <b>{s.mPerPxX.toFixed(3)}</b> × <b>{s.mPerPxY.toFixed(3)}</b> m/px
              {#if s.mPerPxX < 0 || s.mPerPxY < 0}<span class="bad">⚠ axis flipped — check anchor order</span>{/if}
              · max residual {s.maxRes.toFixed(1)} m
            </div>
            <div class="result">{JSON.stringify(resultJson(images[current], s), null, 1)}</div>
            <div class="imgRow" style="margin-top:8px">
              <button class="primary" onclick={copyJson}>{copied ? 'copied ✓' : 'copy JSON'}</button>
              <button class="primary" title="show the image draped over the terrain (needs terrain origin lat,lon)" onclick={drape}>drape preview</button>
            </div>
            <p class="hint">Paste the JSON back into the agent chat for compositing, or use drape preview to eyeball the alignment on the terrain.</p>
          </div>
        {/if}
      {/if}
    </div>
  </div>
</div>

<style>
  .georef-backdrop {
    position: fixed; inset: 0; background: rgba(0,0,0,.55); z-index: 40;
    display: flex; align-items: center; justify-content: center;
  }
  .georef {
    width: 92vw; height: 92vh; display: flex; background: #16181d; color: #d6d9e0;
    border: 1px solid #2a2e37; border-radius: 8px; overflow: hidden;
    font: 13px/1.45 system-ui, sans-serif;
  }
  .stage { flex: 1; overflow: auto; position: relative; background: #0d0e12; }
  .stageInner { position: relative; display: inline-block; cursor: crosshair; }
  .stageInner img { display: block; user-select: none; -webkit-user-drag: none; }
  .pin {
    position: absolute; width: 14px; height: 14px; margin: -7px 0 0 -7px;
    border: 2px solid #ff5252; border-radius: 50%; pointer-events: none;
    box-shadow: 0 0 0 1px rgba(0,0,0,.6);
  }
  .pin.pending { border-color: #ffd54f; }
  .pin .lbl {
    position: absolute; left: 16px; top: -4px; white-space: nowrap; font-size: 11px;
    color: #ffd54f; text-shadow: 0 1px 2px #000;
  }
  .panel { width: 340px; flex: none; overflow-y: auto; padding: 14px; background: #1c1f26; border-left: 1px solid #2a2e37; }
  h1 { font-size: 15px; margin: 0 0 4px; }
  .sub { color: #8a90a0; margin: 0 0 12px; font-size: 12px; }
  .zoomCtl { position: sticky; top: 0; float: right; margin: 8px; z-index: 5; display: flex; gap: 4px; }
  .dropHint { color: #4d5361; text-align: center; margin-top: 40vh; font-size: 14px; }
  button {
    background: #2b3040; color: #d6d9e0; border: 1px solid #3a4152;
    border-radius: 6px; padding: 5px 10px; cursor: pointer; font-size: 12px;
  }
  button:hover { background: #353b4e; }
  button.primary { background: #2d5a8f; border-color: #3f6fae; }
  button.close { background: #5a2d2d; border-color: #ae3f3f; }
  button:disabled { opacity: .45; cursor: default; }
  .imgRow { display: flex; align-items: center; gap: 6px; margin-bottom: 6px; }
  .imgRow button { padding: 3px 8px; }
  .imgRow input { flex: 1; min-width: 0; }
  input[type=text] {
    background: #12141a; border: 1px solid #333a4a; color: #d6d9e0;
    border-radius: 5px; padding: 5px 7px; font-size: 12px; width: 100%;
  }
  .section { margin: 14px 0; }
  .section h2 { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: #8a90a0; margin: 0 0 6px; }
  table.anchors { width: 100%; border-collapse: collapse; font-size: 12px; }
  table.anchors td { padding: 3px 4px; border-bottom: 1px solid #262b35; font-family: ui-monospace, monospace; }
  .result { font-family: ui-monospace, monospace; font-size: 11.5px; background: #12141a;
    border: 1px solid #333a4a; border-radius: 6px; padding: 8px; white-space: pre-wrap; word-break: break-all; }
  .hint { color: #8a90a0; font-size: 11.5px; }
  .ok { color: #7bd88f; } .bad { color: #ff8a80; }
</style>
