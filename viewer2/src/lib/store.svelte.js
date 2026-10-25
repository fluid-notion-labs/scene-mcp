export function persisted(key, initial) {
  let stored = initial;
  try {
    const raw = localStorage.getItem(key);
    if (raw) stored = { ...initial, ...JSON.parse(raw) };
  } catch {
    // ignore corrupt storage
  }
  const state = $state(stored);

  $effect.root(() => {
    $effect(() => {
      localStorage.setItem(key, JSON.stringify(state));
    });
    return () => {};
  });

  return state;
}

export const baseUrl = () => {
  const loc = typeof location !== 'undefined' ? location : null;
  return loc ? `${loc.origin}` : '';
};

export const apiUrl = (path) => {
  const p = path.startsWith('/') ? path : `/${path}`;
  return `${baseUrl()}/api${p}`;
};

// Raw reference to the currently loaded three.js scene root. Not proxied.
let modelRoot = $state.raw(null);

export function getModelRoot() {
  return modelRoot;
}

export function setModelRoot(root) {
  modelRoot = root;
  app.hidden = {}; // new model: fresh visibility state
}

function initApp() {
  const app = $state({
    connection: 'idle', // 'connecting' | 'open' | 'error' | 'closed'
    lastEvent: null,
    model: {
      url: '/fixtures/sample.glb',
      rev: 0,
      loading: false,
      error: null,
    },
    tree: null,
    photos: [], // GET /api/photos metadata: {id, name, mime, bytes, ts_ms, camera}
    entities: null, // /api/entities tree: project → model → scan
    soloKey: null, // "show only this" entity key (transient)
    selection: null,
    hidden: {}, // { uuid: true } nodes hidden from the scene via the tree panel (transient)
    annotations: [], // live overlay boxes from /api/annotations (last scan's result + seeds)
    scanStatus: null, // GET /api/scan: {running, mode, progress, voxels?, fit}
    scanHistory: [], // GET /api/scans metas: {id, ts_ms, mode, path, footprint, report}
    scanGroups: [], // loaded past-scan overlays: {key, label, visible, annotations}
    liveGroupsHidden: {}, // {prefix: true} hides one live annotation group (vox/fit/sheet/...)
    settings: persisted('viewer2.settings', {
      ambient: 0.6,
      directional: true,
      overviewOpen: true,
      showFeatures: true,
      grid: true, // ground grid helper
      axesWidget: true, // corner XYZ tripod
      northWidget: true, // corner north arrow
      doubleSided: false, // render model materials two-sided
      showBoundaries: true, // block/lot boundary lines over the terrain
      showBoundaryLabels: true, // boundary name sprites
      lastModel: null, // { url, label }
      envelopeVoxel: 0.1, // voxel edge for envelope selection (m; 0.1 | 0.15)
      envelopeHeight: 3.0, // envelope top height (m) for two-click selection
    }),
    boundaries: [], // [{id, label, points:[[x,z],...]}] for the loaded model
    boundaryDrawing: false, // click-terrain draw mode
    segmentSelection: {}, // { boundaryId: [segmentIndex,...] } transient
    envelope: null, // current build envelope {voxel, min:[3], max:[3]} from the project recipe
    envelopeSelect: false, // two-click voxel-region selection mode
  });
  return app;
}

export const app = initApp();

export function loadModelUrl(url) {
  app.model.url = url;
  app.model.rev += 1;
  app.model.error = null;
  app.settings.lastModel = { url, label: url.split('/').pop() };
}

export function reloadModel() {
  app.model.rev += 1;
  app.model.error = null;
}

export function setModelLoading(loading) {
  app.model.loading = loading;
}

export function setModelError(error) {
  app.model.error = error;
  app.model.loading = false;
}

export async function fetchTree() {
  try {
    const res = await fetch(apiUrl('/tree'));
    if (!res.ok) throw new Error(`tree ${res.status}`);
    app.tree = await res.json();
  } catch (err) {
    console.error('fetchTree failed', err);
    app.tree = null;
  }
}

export function clearSelection() {
  app.selection = null;
}

// --- block boundaries -------------------------------------------------------
// Property/lot lines drawn over the terrain, persisted in the project
// GLB's scene extras via /api/boundaries. Points are [x, z]; the y is
// re-resolved from the terrain surface at render time.

/** Project-relative path of the current model url (strips origin). */
export function modelPath() {
  const url = app.model.url;
  return url.startsWith('http') ? url.slice(new URL(url).origin.length) : url;
}

export async function fetchBoundaries() {
  const url = modelPath();
  if (!url.startsWith('/work/') && !url.startsWith('/fixtures/')) {
    app.boundaries = [];
    return;
  }
  try {
    const res = await fetch(apiUrl(`/boundaries?url=${encodeURIComponent(url)}`));
    if (!res.ok) throw new Error(`boundaries ${res.status}`);
    const j = await res.json();
    if (url === modelPath()) app.boundaries = j.boundaries ?? [];
  } catch (err) {
    console.error('fetchBoundaries failed', err);
  }
}

export async function saveBoundaries(boundaries) {
  const url = modelPath();
  try {
    const res = await fetch(
      apiUrl(`/boundaries?url=${encodeURIComponent(url)}`),
      {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ boundaries }),
      }
    );
    if (!res.ok) throw new Error(`save boundaries ${res.status}`);
    app.boundaries = boundaries;
  } catch (err) {
    console.error('saveBoundaries failed', err);
    fetchBoundaries(); // resync with what's actually on disk
  }
}

export function addBoundary(label, points) {
  const next = [
    ...app.boundaries,
    { id: `bound-${Date.now()}`, label: label || null, points },
  ];
  return saveBoundaries(next);
}

export function updateBoundary(id, changes) {
  return saveBoundaries(
    app.boundaries.map((b) => (b.id === id ? { ...b, ...changes } : b))
  );
}

export function deleteBoundary(id) {
  return saveBoundaries(app.boundaries.filter((b) => b.id !== id));
}

// --- segment selection & fence extrusion -----------------------------------
// Transient viewer state: which boundary segments are selected for
// extrusion. Keyed by boundary id; survives reloads but not sessions.

export function selectedSegments(id) {
  return app.segmentSelection[id] || [];
}

export function totalSelectedSegments() {
  return Object.values(app.segmentSelection).reduce((s, a) => s + a.length, 0);
}

export function toggleSegment(id, index) {
  const cur = selectedSegments(id);
  const next = cur.includes(index)
    ? cur.filter((i) => i !== index)
    : [...cur, index].sort((a, b) => a - b);
  if (next.length) {
    app.segmentSelection = { ...app.segmentSelection, [id]: next };
  } else {
    const copy = { ...app.segmentSelection };
    delete copy[id];
    app.segmentSelection = copy;
  }
}

export function selectAllSegments(id, count) {
  app.segmentSelection = { ...app.segmentSelection, [id]: [...Array(count).keys()] };
}

export function clearSegmentSelection() {
  app.segmentSelection = {};
}

// --- envelope -----------------------------------------------------------------
// The build envelope lives in the project recipe (task: envelope section).
// Selection: two clicks in the viewport define the region; the server
// snaps it to the voxel grid. Only /work/ recipes support it.

export function envelopeSupported() {
  return modelPath().startsWith('/work/');
}

export async function fetchEnvelope() {
  if (!envelopeSupported()) {
    app.envelope = null;
    return;
  }
  const url = modelPath();
  try {
    const res = await fetch(apiUrl(`/projects/envelope?url=${encodeURIComponent(url)}`));
    if (!res.ok) throw new Error(`envelope ${res.status}`);
    const j = await res.json();
    if (url === modelPath()) app.envelope = j.envelope ?? null;
  } catch (err) {
    console.error('fetchEnvelope failed', err);
  }
}

/** POST {voxel,min,max} (or null to clear) and keep the server's answer. */
export async function saveEnvelope(envelope) {
  const url = modelPath();
  const res = await fetch(apiUrl('/projects/envelope'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ url, envelope }),
  });
  if (!res.ok) throw new Error(`save envelope ${res.status}: ${await res.text()}`);
  const j = await res.json();
  if (url === modelPath()) app.envelope = j.envelope ?? null;
  return j;
}

/** POST the selected segments of one boundary to /api/fence. */
export async function extrudeFence(id, segments, profile, material) {
  const res = await fetch(apiUrl('/fence'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      url: modelPath(),
      boundary_id: id,
      segments,
      profile,
      ...(material ? { material: material.kind, spec: material.spec } : {}),
    }),
  });
  if (!res.ok) {
    const j = await res.json().catch(() => ({}));
    throw new Error(j.error || `HTTP ${res.status}`);
  }
  return res.json();
}

// --- reference photos ------------------------------------------------------
// Uploaded via the 📷 button (phone camera) or any image file. The agent
// reads them back through get_viewer_photo.

export async function fetchPhotos() {
  try {
    const res = await fetch(apiUrl('/photos'));
    if (!res.ok) throw new Error(`photos ${res.status}`);
    const j = await res.json();
    app.photos = j.photos ?? [];
  } catch (err) {
    console.warn(`fetchPhotos failed: ${err.message}`);
  }
}

export async function uploadPhoto(name, dataUrl) {
  const res = await fetch(apiUrl('/photos'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ name, data_url: dataUrl }),
  });
  if (!res.ok) throw new Error(`photo upload failed: ${res.status}`);
  await fetchPhotos();
}

export async function deletePhoto(id) {
  const res = await fetch(apiUrl(`/photos/${id}`), { method: 'DELETE' });
  if (!res.ok) throw new Error(`photo delete failed: ${res.status}`);
  await fetchPhotos();
}

/** File → data URL for the photo upload path. */
export function fileToDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

// --- entity visibility -----------------------------------------------------
// Visibility state lives server-side (work/.visibility.json); the viewer
// only POSTs changes and re-fetches. Solo is client-side, on top of the
// fetched state.

let soloAllowed = new Set();

function nodeKey(n) {
  if (n.kind === "scan") return "scan:" + n.scan_id;
  return n.url || null;
}

function computeSoloAllowed() {
  soloAllowed = new Set();
  if (!app.soloKey || !app.entities) {
    app.soloKey = null;
    return;
  }
  const path = [];
  let found = false;
  (function walk(n) {
    path.push(nodeKey(n));
    if (nodeKey(n) === app.soloKey) {
      for (const k of path) if (k) soloAllowed.add(k);
      found = true;
    }
    for (const c of n.children || []) if (!found) walk(c);
    if (!found) path.pop();
  })(app.entities);
  if (!found) app.soloKey = null;
}

// Display-effective visibility including the client-side solo overlay:
// when solo is active everything off the solo path reads as "off".
export function effDisplay(n) {
  if (app.soloKey) {
    const key = nodeKey(n);
    if (key && !soloAllowed.has(key)) return "off";
  }
  return n.eff || "on";
}

// Effective visibility for the loaded model url (null = no matching
// entity node → visible, e.g. the live scene).
export function modelEff(url) {
  if (!app.entities || !url) return null;
  let eff = null;
  (function walk(n) {
    if (n.kind === "model" && n.url === url) {
      eff = effDisplay(n);
    }
    for (const c of n.children || []) walk(c);
  })(app.entities);
  return eff;
}

export async function fetchEntities() {
  try {
    const res = await fetch(apiUrl('/entities'));
    if (!res.ok) throw new Error(`entities ${res.status}`);
    app.entities = await res.json();
    computeSoloAllowed();
  } catch (err) {
    console.error('fetchEntities failed', err);
    app.entities = null;
  }
}

export async function setEntityVisibility(key, vis) {
  await fetch(apiUrl('/visibility'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ key, channel: 'self', vis }),
  });
  await fetchEntities();
}

export function soloEntity(key) {
  app.soloKey = key;
  computeSoloAllowed();
}

export function clearSolo() {
  app.soloKey = null;
  soloAllowed = new Set();
}

export function selectObject(obj) {
  let node = obj;
  for (let n = obj; n; n = n.parent) {
    const u = n.userData || {};
    if (u.scene_id !== undefined || u.part) {
      node = n;
      break;
    }
  }
  // Mesh stats for the info card: sum over every mesh under the selected node.
  let verts = null;
  let faces = null;
  if (node.isMesh || node.children?.length) {
    let v = 0;
    let f = 0;
    let any = false;
    node.traverse((o) => {
      const pos = o.isMesh && o.geometry?.attributes?.position;
      if (!pos) return;
      any = true;
      v += pos.count;
      f += o.geometry.index ? o.geometry.index.count / 3 : pos.count / 3;
    });
    if (any) {
      verts = v;
      faces = Math.round(f);
    }
  }
  app.selection = {
    uuid: node.uuid,
    name: node.name || '(unnamed)',
    sceneId: node.userData?.scene_id,
    part: node.userData?.part,
    verts,
    faces,
  };
}

export function selectTreeNode(treeNode) {
  app.selection = {
    uuid: treeNode.uuid,
    name: treeNode.name || '(unnamed)',
    sceneId: treeNode.id,
    part: treeNode.part_id ? { part_id: treeNode.part_id } : null,
  };
}

// --- scans and annotation overlays -----------------------------------------

/** Annotation id prefixes -> display group. The server tags every box id
 * with its source ("vox-i-j-k", "fit-x-", "sheet-..."), so grouping the
 * live list by prefix gives per-pass visibility without server changes. */
export const ANNOTATION_GROUPS = {
  vox: 'voxels',
  fit: 'fit planes',
  sheet: 'sheets',
  wall: 'wall segments',
  open: 'openings',
  plane: 'wall planes',
  hit: 'probe hits',
  seed: 'seeds',
  gw: 'guided walls',
  gr: 'guided roofs',
  gx: 'exclusions',
};

export function annotationPrefix(id) {
  const m = /^(vox|fit|sheet|wall|open|plane|hit|seed|gw|gr|gx)-/.exec(id || '');
  return m ? m[1] : 'other';
}

export async function fetchAnnotations() {
  try {
    const res = await fetch(apiUrl('/annotations'));
    if (!res.ok) throw new Error(`annotations ${res.status}`);
    app.annotations = await res.json();
  } catch (err) {
    console.error('fetchAnnotations failed', err);
  }
}

export async function fetchScanStatus() {
  try {
    const res = await fetch(apiUrl('/scan'));
    if (!res.ok) throw new Error(`scan ${res.status}`);
    app.scanStatus = await res.json();
  } catch (err) {
    console.error('fetchScanStatus failed', err);
  }
}

export async function fetchScanHistory() {
  try {
    const res = await fetch(apiUrl('/scans'));
    if (!res.ok) throw new Error(`scans ${res.status}`);
    app.scanHistory = await res.json();
  } catch (err) {
    console.error('fetchScanHistory failed', err);
  }
}

export async function startScan(body) {
  const res = await fetch(apiUrl('/scan'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error((await res.text()) || `scan ${res.status}`);
  fetchScanStatus();
}

export async function stopScan() {
  await fetch(apiUrl('/scan'), { method: 'DELETE' });
}

export async function deleteScan(id) {
  await fetch(apiUrl(`/scans/${id}`), { method: 'DELETE' });
  fetchScanHistory();
}

/** Load a past scan's full record and add its boxes as an overlay group.
 * Multiple past scans can be loaded at once; each is independently
 * toggleable in the Scans panel. */
export async function showScan(id) {
  const res = await fetch(apiUrl(`/scans/${id}`));
  if (!res.ok) throw new Error(`scan ${id}: ${res.status}`);
  const rec = await res.json();
  const key = `scan:${rec.id}`;
  app.scanGroups = [
    ...app.scanGroups.filter((g) => g.key !== key),
    {
      key,
      label: `#${rec.id} ${rec.mode}${rec.footprint ? ' ' + rec.footprint : ''}`,
      visible: true,
      annotations: rec.annotations || [],
    },
  ];
}

export function removeScanGroup(key) {
  app.scanGroups = app.scanGroups.filter((g) => g.key !== key);
}

export function toggleScanGroup(key) {
  app.scanGroups = app.scanGroups.map((g) =>
    g.key === key ? { ...g, visible: !g.visible } : g,
  );
}

export function toggleLiveGroup(prefix) {
  app.liveGroupsHidden = { ...app.liveGroupsHidden, [prefix]: !app.liveGroupsHidden[prefix] };
}

export function connectEvents() {
  if (typeof EventSource === 'undefined') return () => {};

  const url = apiUrl('/events');
  let es = new EventSource(url);
  app.connection = 'connecting';

  function onOpen() {
    app.connection = 'open';
  }

  function onMessage(ev) {
    app.lastEvent = { type: ev.type || 'message', data: ev.data, ts: Date.now() };
    if (ev.type === 'changed') {
      // Live scene plus project files: transform edits rewrite a /work/
      // or /fixtures/ file, so the viewer must reload those too.
      const u = app.model.url;
      if (
        u === '/api/scene.glb' ||
        u.startsWith('/work/') ||
        u.startsWith('/fixtures/')
      ) {
        reloadModel();
      }
    } else if (ev.type === 'photos') {
      fetchPhotos();
    } else if (ev.type === 'annotations') {
      fetchAnnotations();
    }
  }

  function onError() {
    app.connection = 'error';
  }

  es.onopen = onOpen;
  es.onerror = onError;

  es.addEventListener('changed', onMessage);
  es.addEventListener('photos', onMessage);
  fetchPhotos();
  es.addEventListener('videos', onMessage);
  es.addEventListener('annotations', onMessage);

  return () => {
    es.close();
    es.onopen = null;
    es.onerror = null;
    es.removeEventListener('changed', onMessage);
    es.removeEventListener('photos', onMessage);
    es.removeEventListener('videos', onMessage);
    es.removeEventListener('annotations', onMessage);
  };
}
