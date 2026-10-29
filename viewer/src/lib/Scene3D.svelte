<script>
  import * as THREE from 'three';
  import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
  import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
  import { app, setModelLoading, setModelError, fetchTree, setModelRoot, getModelRoot, selectObject, clearSelection, modelEff, apiUrl, fetchBoundaries, addBoundary, updateBoundary, toggleSegment, fetchEnvelope, saveEnvelope, annotationPrefix, ANNOTATION_GROUPS } from './store.svelte.js';
  import { TransformModal, transformOf, isTypingTarget, lastMouse } from './transformModal.js';

  let hud = $state(null); // modal status line (null = hidden)
  let hudTimer = null;
  function showHud(text, transient = false) {
    hud = text;
    if (hudTimer) clearTimeout(hudTimer);
    if (transient) hudTimer = setTimeout(() => (hud = null), 4000);
  }

  const apiBase = typeof location !== 'undefined' ? `${location.origin}` : '';

  let canvas;
  let sceneApi = $state(null);

  $effect(() => {
    const renderer = new THREE.WebGLRenderer({ canvas, antialias: true });
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    renderer.setSize(canvas.clientWidth, canvas.clientHeight);
    renderer.outputColorSpace = THREE.SRGBColorSpace;
    renderer.shadowMap.enabled = true;

    const scene = new THREE.Scene();
    scene.background = new THREE.Color(0x1a1d21);

    const camera = new THREE.PerspectiveCamera(
      50,
      canvas.clientWidth / canvas.clientHeight,
      0.01,
      200
    );

    const controls = new OrbitControls(camera, canvas);
    controls.dampingFactor = 0.08;
    controls.enableDamping = true;
    // Keep a margin from the poles: drag-orbit near straight-down/up
    // whips the azimuth around (the "gimbal lock type thing").
    controls.minPolarAngle = 0.05;
    controls.maxPolarAngle = Math.PI - 0.05;

    // Camera pose persistence: last orbit position/target survives page
    // reloads. Saved on every interaction end, restored at startup.
    const CAMERA_KEY = 'viewer.camera';
    function saveCameraPose() {
      try {
        localStorage.setItem(
          CAMERA_KEY,
          JSON.stringify({
            p: camera.position.toArray(),
            t: controls.target.toArray()
          })
        );
        return (
          camera.position.toArray().join() + '|' + controls.target.toArray().join()
        );
      } catch {
        return null;
      }
    }
    function restoreCameraPose() {
      try {
        const raw = localStorage.getItem(CAMERA_KEY);
        if (!raw) return false;
        const { p, t } = JSON.parse(raw);
        if (!Array.isArray(p) || !Array.isArray(t) || p.length !== 3 || t.length !== 3) return false;
        camera.position.fromArray(p);
        controls.target.fromArray(t);
        const d = camera.position.distanceTo(controls.target);
        camera.near = Math.max(d / 1000, 0.01);
        camera.far = Math.max(d * 20, 500);
        camera.updateProjectionMatrix();
        controls.update();
        return true;
      } catch {
        return false;
      }
    }
    let restoredPose = restoreCameraPose();
    let userMoved = false;
    let lastLoadedUrl = null;
    let lastSavedPose = null;
    controls.addEventListener('start', () => {
      userMoved = true;
    });
    controls.addEventListener('end', () => {
      lastSavedPose = saveCameraPose();
    });
    // Damping keeps drifting after 'end' — also capture the settled pose:
    // save on page leave and ~1 Hz from the render loop when it changed.
    window.addEventListener('beforeunload', saveCameraPose);

    // Defaults are hard-coded here; the settings effect synchronises later.
    const ambient = new THREE.AmbientLight(0xffffff, 0.6);
    scene.add(ambient);

    const dir = new THREE.DirectionalLight(0xffffff, 1.6);
    dir.position.set(5, 8, 5);
    dir.castShadow = true;
    scene.add(dir);

    const grid = new THREE.GridHelper(20, 20, 0x444a52, 0x2c3138);
    scene.add(grid);

    // Orientation gizmo: XYZ tripod + north arrow, drawn in a corner
    // viewport each frame, synced to the main camera's orientation.
    // World convention (right-handed Y-up): north = +Z, west = +X (east = −X).
    const gizmoScene = new THREE.Scene();
    const axesHelper = new THREE.AxesHelper(1.2);
    gizmoScene.add(axesHelper);
    function makeLabel(text, color) {
      const c = document.createElement('canvas');
      c.width = c.height = 64;
      const ctx = c.getContext('2d');
      ctx.font = 'bold 44px sans-serif';
      ctx.fillStyle = color;
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(text, 32, 34);
      const spr = new THREE.Sprite(
        new THREE.SpriteMaterial({ map: new THREE.CanvasTexture(c), depthTest: false })
      );
      spr.scale.setScalar(0.55);
      return spr;
    }
    function axisLabel(text, color, x, y, z) {
      const l = makeLabel(text, color);
      l.position.set(x, y, z);
      return l;
    }
    const axisLabels = [
      axisLabel('X', '#ff5a5a', 1.5, 0, 0),
      axisLabel('Y', '#46d17a', 0, 1.5, 0),
      axisLabel('Z', '#4d8dff', 0, 0, 1.5),
    ];
    gizmoScene.add(...axisLabels);
    // North arrow: cone pointing +Z, offset slightly so it reads beside the Z axis.
    const northGroup = new THREE.Group();
    const northCone = new THREE.Mesh(
      new THREE.ConeGeometry(0.12, 0.35, 12),
      new THREE.MeshBasicMaterial({ color: 0xffd94f })
    );
    northCone.geometry.rotateX(Math.PI / 2); // +Y (cone default) -> +Z
    northCone.position.set(0.32, 0, 0.95);
    const northLabel = makeLabel('N', '#ffd94f');
    northLabel.position.set(0.32, 0, 1.5);
    northGroup.add(northCone, northLabel);
    gizmoScene.add(northGroup);
    const gizmoCam = new THREE.OrthographicCamera(-1.8, 1.8, 1.8, -1.8, 0.1, 10);
    const gizmo = { scene: gizmoScene, cam: gizmoCam };

    let model = null;
    let boxHelper = null;
    let featureOverlays = [];
    let disposed = false;

    const ROLE_COLORS = {
      fix: 0xff5a5a,
      attach: 0x4d8dff,
      bear: 0xb06cff,
      support: 0x46d17a,
      seal: 0x35d6e0,
      align: 0xffd94f,
      service: 0x9aa3ad,
    };

    function addFeatureOverlays() {
      model.updateMatrixWorld(true);
      let count = 0;
      model.traverse((obj) => {
        if (!obj.isMesh) return;
        const features = obj.userData?.part?.features;
        if (!Array.isArray(features) || !features.length) return;
        const group = new THREE.Group();
        group.userData.featureOverlay = true;
        for (const f of features) {
          const n = new THREE.Vector3(...f.normal).normalize();
          let u = new THREE.Vector3(...(f.u || [1, 0, 0])).normalize();
          if (u.clone().cross(n).lengthSq() < 1e-8) {
            u.set(1, 0, 0).projectOnPlane(n).normalize();
          }
          u = u.clone().sub(n.clone().multiplyScalar(u.dot(n))).normalize();
          const v = n.clone().cross(u);
          const [w, h] = f.size || [0.1, 0.1];
          const color = ROLE_COLORS[f.role] ?? 0xcccccc;
          const plane = new THREE.Mesh(
            new THREE.PlaneGeometry(w, h),
            new THREE.MeshBasicMaterial({
              color,
              transparent: true,
              opacity: 0.28,
              side: THREE.DoubleSide,
              depthWrite: false,
            })
          );
          plane.renderOrder = 9;
          const edges = new THREE.LineSegments(
            new THREE.EdgesGeometry(plane.geometry),
            new THREE.LineBasicMaterial({ color, transparent: true, opacity: 0.9 })
          );
          plane.add(edges);
          plane.applyMatrix4(
            new THREE.Matrix4().makeBasis(u, v, n).setPosition(new THREE.Vector3(...f.origin))
          );
          group.add(plane);
          count++;
        }
        group.visible = app.settings.showFeatures;
        obj.add(group);
        featureOverlays.push(group);
      });
      return count;
    }

    function disposeFeatureOverlays() {
      for (const g of featureOverlays) {
        g.parent?.remove(g);
        g.traverse((o) => {
          if (o.geometry) o.geometry.dispose();
          if (o.material && o.material.dispose) o.material.dispose();
        });
      }
      featureOverlays = [];
    }

    function applyFeatureVisibility(show) {
      for (const g of featureOverlays) g.visible = show;
    }

    const loader = new GLTFLoader();
    const ray = new THREE.Raycaster();
    const pointer = new THREE.Vector2();

    // --- modal transform editing (P/R/S, see transformModal.js) ----------
    const modal = new TransformModal({
      camera,
      canvas,
      onStatus: (text) => (text ? showHud(text) : (hud = null)),
      onCommit: (node) => commitTransform(node),
    });

    function writableModel() {
      return app.model.url.startsWith('/work/') || app.model.url.startsWith('/fixtures/');
    }

    function modalTarget() {
      if (!app.selection) return null;
      const node = findByUuid(app.selection.uuid);
      if (!node || node.userData.scene_id === undefined) return null;
      return node;
    }

    async function commitTransform(node) {
      controls.enabled = true;
      const body = {
        url: app.model.url,
        scene_id: node.userData.scene_id,
        transform: transformOf(node),
      };
      try {
        const res = await fetch(apiUrl('/transform'), {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(body),
        });
        if (!res.ok) {
          const j = await res.json().catch(() => ({}));
          throw new Error(j.error || `HTTP ${res.status}`);
        }
        // SSE 'changed' reloads the model; selection is restored by scene_id.
      } catch (err) {
        showHud(`write failed: ${err.message}`, true);
      }
    }

    function startModal(mode) {
      if (modal.active) return;
      const node = modalTarget();
      if (!node) {
        showHud(app.selection ? 'selected node has no scene_id — not editable' : 'nothing selected', true);
        return;
      }
      if (!writableModel()) {
        showHud('read-only model (only /work/ and /fixtures/ files are editable)', true);
        return;
      }
      controls.enabled = false;
      modal.start(node, mode);
    }

    function onKeyDown(e) {
      if (e.ctrlKey || e.metaKey || e.altKey || isTypingTarget(e)) return;
      const k = e.key.toLowerCase();
      if (drawing) {
        if (k === 'escape') cancelDraw();
        else if (k === 'enter') closeDraft();
        e.preventDefault();
        return;
      }
      if (envelopeSelecting) {
        if (k === 'escape') {
          setEnvelopeSelect(false);
          showHud('envelope select cancelled', true);
        }
        e.preventDefault();
        return;
      }
      if (modal.active) {
        if (k === 'x' || k === 'y' || k === 'z') modal.setAxis(k);
        else if (k === 'enter' || k === ' ') modal.confirm();
        else if (k === 'escape') {
          modal.cancel();
          controls.enabled = true;
        }
        e.preventDefault();
      } else if (k === 'g' || k === 'p' || k === 'r' || k === 's') {
        startModal(k);
      }
    }

    // --- block boundaries (property/lot lines over the terrain) ----------
    // Segments render with vertex colors: unselected grey, selected
    // highlighted (yellow) — the selection feeds fence extrusion (#61).
    const boundaryGroup = new THREE.Group();
    boundaryGroup.name = 'boundaryGroup';
    scene.add(boundaryGroup);
    const BOUNDARY_COLOR = 0xff8a3d;
    const SEGMENT_IDLE = new THREE.Color(0x9aa3ad);
    const SEGMENT_SELECTED = new THREE.Color(0xffd94f);
    const BOUNDARY_LIFT = 0.08; // metres above the sampled terrain surface
    // depthTest off: boundary lines are overlay markup — always visible above
    // the landscape, not occluded by terrain rising between camera and line
    const boundaryLineMat = new THREE.LineBasicMaterial({ vertexColors: true, depthTest: false });
    const boundaryMarkerMat = new THREE.MeshBasicMaterial({ color: BOUNDARY_COLOR, depthTest: false });
    const boundaryCloseMat = new THREE.MeshBasicMaterial({ color: 0xffd94f, depthTest: false });
    const boundRay = new THREE.Raycaster();
    let terrainMesh = null; // landscape mesh, for ground raycasts (boundaries
    // must hug the terrain, not roofs of structures built over them)
    let terrainHeightFn = null; // fast heightfield lookup, built from the terrain grid
    let boundaryObjs = new Map(); // id -> { pts: Vector3[], segs: [Vector3[]], line }
    let boundaryPts = []; // [{ id, index, pos }] flattened for screen-space picking
    let drawing = false;
    let draftPts = [];
    let draftLine = null;
    let draftFirstMarker = null;
    let dragPoint = null; // { id, index } while dragging an existing corner
    let dragMoved = false;

    function findTerrainMesh() {
      terrainMesh = null;
      terrainHeightFn = null;
      if (!model) return;
      model.traverse((o) => {
        if (terrainMesh || !o.isMesh) return;
        const pid = o.userData?.part?.part_id;
        if (pid && pid.startsWith('terrain')) terrainMesh = o;
      });
      buildTerrainHeightfield();
    }

    /** Build a fast heightfield lookup from the terrain mesh. Terrain is a
     * regular XZ grid, so instead of raycasting 131k triangles per sample we
     * extract the world-space heights once and bilinearly interpolate. Falls
     * back to raycasts in terrainYAt when the mesh isn't an axis-aligned grid
     * (rotated terrain, irregular meshes). */
    function buildTerrainHeightfield() {
      terrainHeightFn = null;
      if (!terrainMesh?.geometry?.attributes?.position) return;
      const pos = terrainMesh.geometry.attributes.position;
      if (pos.count < 4 || pos.count > 500000) return;
      terrainMesh.updateMatrixWorld(true);
      const v = new THREE.Vector3();
      const xs = new Set();
      const zs = new Set();
      const pts = new Float32Array(pos.count * 3);
      for (let i = 0; i < pos.count; i++) {
        v.fromBufferAttribute(pos, i).applyMatrix4(terrainMesh.matrixWorld);
        pts[i * 3] = v.x;
        pts[i * 3 + 1] = v.y;
        pts[i * 3 + 2] = v.z;
        xs.add(v.x);
        zs.add(v.z);
      }
      const ux = [...xs].sort((a, b) => a - b);
      const uz = [...zs].sort((a, b) => a - b);
      const nx = ux.length;
      const nz = uz.length;
      if (nx * nz !== pos.count) return; // not a full grid → raycast fallback
      const h = new Float32Array(nx * nz);
      const idxOf = (arr, val) => {
        let lo = 0;
        let hi = arr.length - 1;
        while (lo <= hi) {
          const mid = (lo + hi) >> 1;
          if (arr[mid] < val) lo = mid + 1;
          else hi = mid - 1;
        }
        return Math.min(lo, arr.length - 1);
      };
      for (let i = 0; i < pos.count; i++) {
        h[idxOf(uz, pts[i * 3 + 2]) * nx + idxOf(ux, pts[i * 3])] = pts[i * 3 + 1];
      }
      terrainHeightFn = (x, z) => {
        if (x < ux[0] || x > ux[nx - 1] || z < uz[0] || z > uz[nz - 1]) return null;
        const ix = idxOf(ux, x);
        const iz = idxOf(uz, z);
        const x0 = ux[Math.max(0, ix - 1)];
        const x1 = ux[ix];
        const z0 = uz[Math.max(0, iz - 1)];
        const z1 = uz[iz];
        const tx = x1 > x0 ? (x - x0) / (x1 - x0) : 0;
        const tz = z1 > z0 ? (z - z0) / (z1 - z0) : 0;
        const i00 = Math.max(0, iz - 1) * nx + Math.max(0, ix - 1);
        const i10 = Math.max(0, iz - 1) * nx + ix;
        const i01 = iz * nx + Math.max(0, ix - 1);
        const i11 = iz * nx + ix;
        return (
          h[i00] * (1 - tx) * (1 - tz) +
          h[i10] * tx * (1 - tz) +
          h[i01] * (1 - tx) * tz +
          h[i11] * tx * tz
        );
      };
    }

    function terrainYAt(x, z) {
      if (terrainHeightFn) {
        const y = terrainHeightFn(x, z);
        if (y !== null) return y;
      }
      const target = terrainMesh || model;
      if (!target) return 0;
      boundRay.ray.origin.set(x, 500, z);
      boundRay.ray.direction.set(0, -1, 0);
      let hit = boundRay.intersectObject(target, true)[0];
      if (!hit) {
        boundRay.ray.origin.set(x, -500, z);
        boundRay.ray.direction.set(0, 1, 0);
        hit = boundRay.intersectObject(target, true)[0];
      }
      return hit ? hit.point.y : 0;
    }

    function disposeBoundaryGroup() {
      for (const o of [...boundaryGroup.children]) {
        boundaryGroup.remove(o);
        if (o.geometry) o.geometry.dispose();
        if (
          o.material &&
          o.material !== boundaryLineMat &&
          o.material !== boundaryMarkerMat &&
          o.material !== boundaryCloseMat
        ) {
          if (o.material.map) o.material.map.dispose();
          o.material.dispose();
        }
      }
      boundaryObjs = new Map();
      boundaryPts = [];
    }

    function boundaryLabelSprite(text) {
      const pad = 10;
      let c = document.createElement('canvas');
      let ctx = c.getContext('2d');
      ctx.font = '600 26px system-ui, sans-serif';
      c.width = Math.ceil(ctx.measureText(text).width) + pad * 2;
      c.height = 40;
      ctx = c.getContext('2d');
      ctx.font = '600 26px system-ui, sans-serif';
      ctx.fillStyle = 'rgba(20,23,27,0.88)';
      ctx.fillRect(0, 0, c.width, 40);
      ctx.fillStyle = '#ffb37d';
      ctx.textBaseline = 'middle';
      ctx.fillText(text, pad, 21);
      const spr = new THREE.Sprite(
        new THREE.SpriteMaterial({ map: new THREE.CanvasTexture(c), depthTest: false })
      );
      spr.scale.set(c.width / 50, 0.8, 1);
      return spr;
    }

    /** Segment list of a boundary: closed polygon wraps, open polyline doesn't. */
    function segmentsOf(pointsCount) {
      return pointsCount >= 3 ? pointsCount : pointsCount - 1;
    }

    /** Rebuild one boundary's line geometry from its pts + selection state.
     * Each segment is subdivided and re-sampled against the terrain, so the
     * line hugs the ground between corners — a straight chord between two
     * distant corners dips under terrain bumps and gets occluded. */
    function updateLineGeometry(entry, id) {
      const positions = [];
      const colors = [];
      const selected = app.segmentSelection[id] || [];
      const nseg = segmentsOf(entry.pts.length);
      for (let s = 0; s < nseg; s++) {
        const a = entry.pts[s];
        const b = entry.pts[(s + 1) % entry.pts.length];
        const c = selected.includes(s) ? SEGMENT_SELECTED : SEGMENT_IDLE;
        const nsub = Math.min(64, Math.max(1, Math.ceil(a.distanceTo(b))));
        let prev = a;
        for (let i = 1; i <= nsub; i++) {
          const p =
            i === nsub
              ? b
              : new THREE.Vector3().lerpVectors(a, b, i / nsub);
          if (i !== nsub) p.y = terrainYAt(p.x, p.z) + BOUNDARY_LIFT;
          positions.push(prev.x, prev.y, prev.z, p.x, p.y, p.z);
          colors.push(c.r, c.g, c.b, c.r, c.g, c.b);
          prev = p;
        }
      }
      entry.line.geometry.dispose();
      const geom = new THREE.BufferGeometry();
      geom.setAttribute('position', new THREE.Float32BufferAttribute(positions, 3));
      geom.setAttribute('color', new THREE.Float32BufferAttribute(colors, 3));
      entry.line.geometry = geom;
    }

    function renderBoundaries() {
      disposeBoundaryGroup();
      if (!model || !app.settings.showBoundaries) return;
      model.updateMatrixWorld(true);
      for (const b of app.boundaries) {
        if (b.points.length < 2) continue;
        const pts = b.points.map(([x, z]) => new THREE.Vector3(x, terrainYAt(x, z) + BOUNDARY_LIFT, z));
        const line = new THREE.LineSegments(new THREE.BufferGeometry(), boundaryLineMat);
        line.renderOrder = 8;
        boundaryGroup.add(line);
        const entry = { pts, segs: [], line };
        updateLineGeometry(entry, b.id);
        boundaryObjs.set(b.id, entry);
        pts.forEach((pos, index) => boundaryPts.push({ id: b.id, index, pos }));
        if (b.label && app.settings.showBoundaryLabels !== false) {
          const cx = pts.reduce((s, p) => s + p.x, 0) / pts.length;
          const cz = pts.reduce((s, p) => s + p.z, 0) / pts.length;
          const spr = boundaryLabelSprite(b.label);
          spr.position.set(cx, terrainYAt(cx, cz) + 0.9, cz);
          spr.renderOrder = 10;
          boundaryGroup.add(spr);
        }
      }
    }

    function clearDraftObjects() {
      if (draftLine) {
        boundaryGroup.remove(draftLine);
        draftLine.geometry.dispose();
        draftLine = null;
      }
      if (draftFirstMarker) {
        boundaryGroup.remove(draftFirstMarker);
        draftFirstMarker.geometry.dispose();
        draftFirstMarker = null;
      }
    }

    function refreshDraft() {
      clearDraftObjects();
      if (!draftPts.length) return;
      const geom = new THREE.BufferGeometry().setFromPoints(draftPts);
      draftLine = new THREE.Line(geom, boundaryLineMat);
      draftLine.renderOrder = 9;
      boundaryGroup.add(draftLine);
      const marker = new THREE.Mesh(
        new THREE.SphereGeometry(0.18, 12, 8),
        draftPts.length >= 3 ? boundaryCloseMat : boundaryMarkerMat
      );
      marker.position.copy(draftPts[0]);
      marker.renderOrder = 9;
      draftFirstMarker = marker;
      boundaryGroup.add(marker);
    }

    function setBoundaryDrawing(on) {
      if (drawing === on) return;
      drawing = on;
      if (on) {
        draftPts = [];
        showHud('boundary draw: click terrain to add corners · click first point / Enter to close · Esc cancels');
      } else {
        clearDraftObjects();
        draftPts = [];
        hud = null;
      }
    }

    function closeDraft() {
      if (draftPts.length < 3) {
        showHud('need at least 3 corners to close a boundary', true);
        return;
      }
      const points = draftPts.map((p) => [p.x, p.z]);
      draftPts = [];
      clearDraftObjects();
      setBoundaryDrawing(false);
      addBoundary(null, points).then(() => showHud('boundary saved', true));
    }

    function cancelDraw() {
      setBoundaryDrawing(false);
      showHud('boundary draw cancelled', true);
    }

    function addDraftPoint(p) {
      const closeDist = Math.max(0.4, camera.position.distanceTo(p) * 0.02);
      if (draftPts.length >= 3 && p.distanceTo(draftPts[0]) < closeDist) {
        closeDraft();
        return;
      }
      draftPts.push(new THREE.Vector3(p.x, terrainYAt(p.x, p.z) + BOUNDARY_LIFT, p.z));
      refreshDraft();
    }

    // --- build envelope (voxel-region selection) --------------------------
    // Two clicks define the region: first corner, then the opposite
    // corner. The preview draws the voxel grid at the chosen edge so the
    // selection reads at voxel resolution; the server snaps min floor /
    // max ceil, so the preview matches what gets stored. Height comes
    // from the panel setting (the box spans y 0..height).
    const envelopeGroup = new THREE.Group();
    envelopeGroup.name = 'envelopeGroup';
    scene.add(envelopeGroup);

    // --- scan/annotation overlay ---------------------------------------
    // Each group (a pass of the current scan, or a loaded past scan)
    // renders as one InstancedMesh of translucent boxes with per-instance
    // colors. Annotations are in raw model coordinates, same space the
    // GLB loads in, and picking ignores this group entirely.
    const scansGroup = new THREE.Group();
    scansGroup.name = 'scansGroup';
    scene.add(scansGroup);

    // --- georeferenced image overlay (draped quad) ------------------------
    // docs.overlay-user-guided: a solved georef image (Google Maps
    // screenshot) draped over the terrain as a textured quad. Corners come
    // from the georef bounds converted to world coords by the caller
    // (terrain origin lat/lon → metres, +x = west, +z = north). The quad
    // is subdivided and each vertex is dropped onto the terrain surface
    // so the image hugs hills. Newest overlay replaces the previous.
    const geoOverlayGroup = new THREE.Group();
    geoOverlayGroup.name = 'geoOverlayGroup';
    scene.add(geoOverlayGroup);

    function addGeoOverlay(overlay) {
      // Remove previous overlay.
      for (const o of [...geoOverlayGroup.children]) {
        geoOverlayGroup.remove(o);
        o.geometry?.dispose();
        if (o.material?.map) o.material.map.dispose();
        o.material?.dispose();
      }
      const { corners, imageDataUrl } = overlay; // corners: 4 [x,y,z], order NW,NE,SE,SW
      const tex = new THREE.TextureLoader().load(imageDataUrl);
      tex.colorSpace = THREE.SRGBColorSpace;
      // Plane spanning the bounds, subdivided so it follows the terrain.
      const xs = corners.map((c) => c[0]);
      const zs = corners.map((c) => c[2]);
      const x0 = Math.min(...xs), x1 = Math.max(...xs);
      const z0 = Math.min(...zs), z1 = Math.max(...zs);
      const w = x1 - x0, h = z1 - z0;
      if (w <= 0 || h <= 0) return;
      const seg = Math.min(48, Math.max(8, Math.round(Math.max(w, h) / 4)));
      const geo = new THREE.PlaneGeometry(w, h, seg, seg);
      geo.rotateX(-Math.PI / 2); // lie flat in XZ, +y up
      // Terrain axes are +x = west, +z = north; plane local axes before
      // rotation were +x right / +y up (image top). After rotateX(-π/2)
      // local +y points to -z and local +x stays +x, so flip both UV axes:
      // image top → +z (north), image left → +x (west).
      const uv = geo.attributes.uv;
      for (let i = 0; i < uv.count; i++) uv.setXY(i, 1 - uv.getX(i), 1 - uv.getY(i));
      uv.needsUpdate = true;
      const pos = geo.attributes.position;
      for (let i = 0; i < pos.count; i++) {
        const x = pos.getX(i) + (x0 + x1) / 2;
        const z = pos.getZ(i) + (z0 + z1) / 2;
        pos.setY(i, terrainYAt(x, z) + 0.25);
      }
      pos.needsUpdate = true;
      geo.computeVertexNormals();
      const mat = new THREE.MeshBasicMaterial({
        map: tex,
        transparent: true,
        opacity: 0.92,
        depthWrite: false,
      });
      const mesh = new THREE.Mesh(geo, mat);
      mesh.name = 'georef overlay';
      mesh.renderOrder = 1;
      mesh.position.set((x0 + x1) / 2, 0, (z0 + z1) / 2);
      geoOverlayGroup.add(mesh);
    }

    function clearGeoOverlay() {
      for (const o of [...geoOverlayGroup.children]) {
        geoOverlayGroup.remove(o);
        o.geometry?.dispose();
        if (o.material?.map) o.material.map.dispose();
        o.material?.dispose();
      }
    }

    function renderScans(groups) {
      for (const o of [...scansGroup.children]) {
        scansGroup.remove(o);
        o.geometry?.dispose();
        o.material?.dispose();
        o.dispose?.();
      }
      for (const g of groups) {
        if (!g.annotations?.length) continue;
        const geo = new THREE.BoxGeometry(1, 1, 1);
        const mat = new THREE.MeshBasicMaterial({
          transparent: true,
          opacity: 0.45,
          depthWrite: false,
        });
        const mesh = new THREE.InstancedMesh(geo, mat, g.annotations.length);
        mesh.name = g.label || g.key;
        const m = new THREE.Matrix4();
        const col = new THREE.Color();
        g.annotations.forEach((a, i) => {
          const [cx, cy, cz] = a.center;
          const [sx, sy, sz] = a.size;
          m.makeScale(Math.max(sx, 0.002), Math.max(sy, 0.002), Math.max(sz, 0.002));
          m.setPosition(cx, cy, cz);
          mesh.setMatrixAt(i, m);
          mesh.setColorAt(i, col.set(a.color || '#ffd94f'));
        });
        mesh.instanceMatrix.needsUpdate = true;
        if (mesh.instanceColor) mesh.instanceColor.needsUpdate = true;
        mesh.visible = g.visible !== false;
        mesh.renderOrder = 2;
        scansGroup.add(mesh);
      }
    }
    const ENV_COLOR = 0x35d0ff;
    let envelopeSelecting = false;
    let envDraft = null; // first clicked corner (terrain-space Vector3)
    let envPreview = null; // THREE.Group: box wireframe + top grid

    function setEnvelopeSelect(on) {
      if (envelopeSelecting === on) return;
      envelopeSelecting = on;
      if (on) {
        envDraft = null;
        showHud('envelope select: click two opposite corners · Esc cancels');
      } else {
        clearEnvPreview();
        envDraft = null;
        hud = null;
      }
    }

    function clearEnvPreview() {
      if (!envPreview) return;
      envelopeGroup.remove(envPreview);
      envPreview.traverse((o) => o.geometry?.dispose());
      envPreview = null;
    }

    // Server-side snap rule (min floors, max ceils) mirrored for preview.
    function envSnapped(p1, p2, v) {
      const fl = (x) => Math.floor(x / v) * v;
      const ce = (x) => Math.ceil(x / v) * v;
      return {
        min: [fl(Math.min(p1.x, p2.x)), 0, fl(Math.min(p1.z, p2.z))],
        max: [ce(Math.max(p1.x, p2.x)), 0, ce(Math.max(p1.z, p2.z))],
      };
    }

    /** Box wireframe (y 0..height) + voxel-pitch grid on the top face. */
    function drawEnvBox(min, max, voxel, height, color, opacity) {
      const g = new THREE.Group();
      const mat = new THREE.LineBasicMaterial({
        color,
        transparent: true,
        opacity,
        depthTest: false,
      });
      const [x0, , z0] = min;
      const [x1, , z1] = max;
      const y0 = 0.02;
      const y1 = Math.max(height, y0 + voxel);
      // Box edges (12 lines).
      const corners = [
        [x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1],
        [x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1],
      ].map((a) => new THREE.Vector3(...a));
      const edges = [
        [0, 1], [1, 2], [2, 3], [3, 0],
        [4, 5], [5, 6], [6, 7], [7, 4],
        [0, 4], [1, 5], [2, 6], [3, 7],
      ];
      const pts = [];
      for (const [a, b] of edges) pts.push(corners[a], corners[b]);
      // Top-face grid at voxel pitch (the "voxels view" affordance).
      for (let x = x0; x <= x1 + 1e-6; x += voxel) {
        pts.push(new THREE.Vector3(x, y1, z0), new THREE.Vector3(x, y1, z1));
      }
      for (let z = z0; z <= z1 + 1e-6; z += voxel) {
        pts.push(new THREE.Vector3(x0, y1, z), new THREE.Vector3(x1, y1, z));
      }
      const geom = new THREE.BufferGeometry().setFromPoints(pts);
      const lines = new THREE.LineSegments(geom, mat);
      lines.renderOrder = 9;
      g.add(lines);
      return g;
    }

    function refreshEnvPreview(cursor) {
      const v = app.settings.envelopeVoxel;
      const h = app.settings.envelopeHeight;
      clearEnvPreview();
      const base = envDraft ?? cursor;
      if (!base) return;
      const { min, max } = envSnapped(base, cursor ?? base, v);
      envPreview = drawEnvBox(min, max, v, h, ENV_COLOR, 0.9);
      envelopeGroup.add(envPreview);
    }

    function envClick(p) {
      const v = app.settings.envelopeVoxel;
      if (!envDraft) {
        envDraft = new THREE.Vector3(p.x, terrainYAt(p.x, p.z), p.z);
        refreshEnvPreview(envDraft);
        showHud('envelope select: click the opposite corner');
        return;
      }
      const { min, max } = envSnapped(envDraft, p, v);
      const height = app.settings.envelopeHeight;
      envDraft = null;
      setEnvelopeSelect(false);
      saveEnvelope({ voxel: v, min, max: [max[0], height, max[2]] })
        .then(() => showHud(`envelope saved (${(max[0] - min[0]).toFixed(1)}×${(max[2] - min[2]).toFixed(1)}×${height.toFixed(1)} m)`, true))
        .catch((err) => showHud(`envelope save failed: ${err.message}`, true));
    }

    /** Ghost box for the saved envelope (from the project recipe). */
    function renderEnvelope() {
      for (const o of [...envelopeGroup.children]) {
        envelopeGroup.remove(o);
        o.traverse((c) => c.geometry?.dispose());
      }
      envPreview = null;
      const env = app.envelope;
      if (!env) return;
      const height = Math.max(env.max[1], env.min[1] + env.voxel);
      const ghost = drawEnvBox(env.min, env.max, env.voxel, height, ENV_COLOR, 0.45);
      envelopeGroup.add(ghost);
    }

    function nearestBoundaryPoint(clientX, clientY, maxPx, maxT) {
      const rect = canvas.getBoundingClientRect();
      pointer.x = ((clientX - rect.left) / rect.width) * 2 - 1;
      pointer.y = -((clientY - rect.top) / rect.height) * 2 + 1;
      ray.setFromCamera(pointer, camera);
      const rayO = ray.ray.origin;
      const rayD = ray.ray.direction;
      let best = null;
      let bestD = maxPx;
      for (const bp of boundaryPts) {
        const v = bp.pos.clone().project(camera);
        if (v.z > 1) continue; // behind camera
        const sx = rect.left + ((v.x + 1) / 2) * rect.width;
        const sy = rect.top + ((1 - v.y) / 2) * rect.height;
        const d = Math.hypot(sx - clientX, sy - clientY);
        if (d >= bestD) continue;
        // Ray parameter at the corner; reject corners behind the clicked
        // object along the ray.
        const t = bp.pos.clone().sub(rayO).dot(rayD);
        if (maxT !== undefined && t > maxT + 0.5) continue;
        bestD = d;
        best = bp;
      }
      return best;
    }

    function moveBoundaryPoint(id, index, v) {
      const entry = boundaryObjs.get(id);
      if (!entry) return;
      entry.pts[index].copy(v);
      updateLineGeometry(entry, id);
    }

    /** Nearest boundary segment to a screen point, for click selection.
     * maxT: ray distance of the first mesh hit — segments behind it are
     * ignored, so elevated objects win over ground lines that merely
     * project near them. */
    function nearestSegment(clientX, clientY, maxPx, maxT) {
      const rect = canvas.getBoundingClientRect();
      pointer.x = ((clientX - rect.left) / rect.width) * 2 - 1;
      pointer.y = -((clientY - rect.top) / rect.height) * 2 + 1;
      ray.setFromCamera(pointer, camera);
      const rayO = ray.ray.origin;
      const rayD = ray.ray.direction;
      let best = null;
      let bestD = maxPx;
      for (const [id, entry] of boundaryObjs) {
        const nseg = segmentsOf(entry.pts.length);
        for (let s = 0; s < nseg; s++) {
          const A = entry.pts[s];
          const B = entry.pts[(s + 1) % entry.pts.length];
          const a = A.clone().project(camera);
          const b = B.clone().project(camera);
          if (a.z > 1 && b.z > 1) continue;
          const ax = rect.left + ((a.x + 1) / 2) * rect.width;
          const ay = rect.top + ((1 - a.y) / 2) * rect.height;
          const bx = rect.left + ((b.x + 1) / 2) * rect.width;
          const by = rect.top + ((1 - b.y) / 2) * rect.height;
          // point-to-segment distance in screen space
          const vx = bx - ax, vy = by - ay;
          const len2 = vx * vx + vy * vy;
          let t = len2 > 1e-9 ? ((clientX - ax) * vx + (clientY - ay) * vy) / len2 : 0;
          t = Math.max(0, Math.min(1, t));
          const d = Math.hypot(clientX - (ax + t * vx), clientY - (ay + t * vy));
          if (d >= bestD) continue;
          // Ray parameter at closest approach to the segment; reject
          // segments behind the clicked object along the ray.
          const AB = B.clone().sub(A);
          const w0 = rayO.clone().sub(A);
          const ab = AB.dot(AB), rb = rayD.dot(AB);
          const rd = rayD.dot(w0), ae = AB.dot(w0);
          const denom = ab - rb * rb;
          let tRay = denom > 1e-9 ? (rb * ae - rd * ab) / denom : rd;
          if (maxT !== undefined && tRay > maxT + 0.5) continue;
          bestD = d;
          best = { id, index: s };
        }
      }
      return best;
    }

    function finishDrag() {
      if (!dragPoint) return;
      if (dragMoved) {
        const entry = boundaryObjs.get(dragPoint.id);
        if (entry) {
          updateBoundary(dragPoint.id, {
            points: entry.pts.map((p) => [p.x, p.z]),
          }).then(() => showHud('boundary updated', true));
        }
      }
      dragPoint = null;
      dragMoved = false;
      controls.enabled = true;
    }

    function frameCamera() {
      const box = new THREE.Box3();
      if (model) box.expandByObject(model, true);
      const center = new THREE.Vector3();
      const size = new THREE.Vector3();
      if (box.isEmpty()) {
        center.set(0, 0, 0);
        size.set(2, 2, 2);
      } else {
        box.getCenter(center);
        box.getSize(size);
      }
      targetGoal = null; // manual framing wins over any pending glide
      const radius = Math.max(size.x, size.y, size.z) * 0.6;
      const distance = Math.max(radius / Math.tan((camera.fov * Math.PI) / 360), 1.5) * 1.4;
      camera.position.set(
        center.x + distance * 0.7,
        center.y + distance * 0.5,
        center.z + distance * 0.7
      );
      // Clip planes must scale with the model: a 200 m landscape needs a
      // far plane well beyond 200 (the old hard-coded 200 clipped it away).
      camera.near = Math.max(distance / 1000, 0.01);
      camera.far = Math.max(distance * 20, 500);
      camera.updateProjectionMatrix();
      controls.target.copy(center);
      controls.update();
    }

    function clearModel() {
      disposeFeatureOverlays();
      if (model) {
        scene.remove(model);
        model.traverse((o) => {
          if (o.geometry) o.geometry.dispose();
          if (o.material && Array.isArray(o.material)) {
            o.material.forEach((m) => m.dispose());
          } else if (o.material && o.material.dispose) {
            o.material.dispose();
          }
        });
        model = null;
        setModelRoot(null);
      }
    }

    function clearSelectionBox() {
      if (boxHelper) {
        scene.remove(boxHelper);
        boxHelper = null;
      }
    }

    function load(src) {
      clearModel();
      clearSelectionBox();
      clearSelection();
      setModelLoading(true);
      setModelError(null);
      controls.enabled = false;
      loader.load(
        src,
        (gltf) => {
          if (disposed) return;
          model = gltf.scene;
          scene.add(model);
          setModelRoot(model);
          findTerrainMesh();
          addFeatureOverlays();
          setModelLoading(false);
          controls.enabled = true;
          // While the user hasn't touched the camera, keep applying the
          // saved pose (startup fires several loads: sample, last model,
          // SSE). No pose saved (or the user already interacted): re-frame
          // only when the model actually changes — same-URL SSE reloads
          // keep the camera where it is.
          const havePose = !userMoved && restoreCameraPose();
          if (!havePose && src !== lastLoadedUrl) {
            frameCamera();
          }
          lastLoadedUrl = src;
          fetchTree();
          fetchBoundaries();
          fetchEnvelope();
          // Re-resolve the selection by scene_id — uuids change on reload
          // (transform edits rewrite the file and SSE reloads it).
          const wantedId = app.selection?.sceneId;
          if (wantedId !== undefined && wantedId !== null) {
            let found = null;
            model.traverse((o) => {
              if (!found && o.userData?.scene_id === wantedId) found = o;
            });
            if (found) selectObject(found);
          }
        },
        undefined,
        (err) => {
          if (disposed) return;
          console.error('GLB load failed', err);
          setModelError(err instanceof Error ? err.message : String(err));
          setModelLoading(false);
          controls.enabled = true;
        }
      );
    }

    async function recordPick(hit) {
      const p = hit.point;
      // Face normal is in local space; transformDirection maps it to world
      // space (rotation only, normalization included).
      const n = hit.face
        ? hit.face.normal.clone().transformDirection(hit.object.matrixWorld)
        : new THREE.Vector3(0, 1, 0);
      let nodeName = hit.object.name;
      if (!nodeName && hit.object.parent) nodeName = hit.object.parent.name;
      try {
        await fetch(`${location.origin}/api/picks`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            url: app.model.url,
            point: [p.x, p.y, p.z],
            normal: [n.x, n.y, n.z],
            node: nodeName || null,
            origin: 'viewer',
          }),
        });
        showHud(
          `pick: (${p.x.toFixed(2)}, ${p.y.toFixed(2)}, ${p.z.toFixed(2)}) n=(${n.x.toFixed(2)}, ${n.y.toFixed(2)}, ${n.z.toFixed(2)})`,
          true
        );
      } catch (err) {
        console.error('pick relay failed', err);
      }
    }

    function findByUuid(uuid) {
      if (!model) return null;
      let found = null;
      model.traverse((o) => {
        if (o.uuid === uuid) found = o;
      });
      return found;
    }

    function updateSelection(sel) {
      clearSelectionBox();
      if (!sel) {
        targetGoal = null;
        return;
      }
      const node = findByUuid(sel.uuid);
      if (!node) return;
      boxHelper = new THREE.BoxHelper(node, 0xffd94f);
      scene.add(boxHelper);
      // Click-to-select = orbit around object: pivot glides to the
      // selection's world centre (camera stays put — you keep your
      // viewpoint, the orbit just starts circling what you clicked).
      const box = new THREE.Box3().setFromObject(node);
      if (!box.isEmpty()) targetGoal = box.getCenter(new THREE.Vector3());
    }

    // Orbit-around-object: when a selection is made, the orbit pivot
    // (controls.target) glides to the selection's centre over a few
    // frames (lerped in the raf loop), then cleared. With no selection
    // the pivot stays wherever it was, so panning keeps working.
    let targetGoal = null;

    let pointerDown = null;
    function onPointerDown(e) {
      if (modal.active) {
        if (e.button === 0) modal.confirm();
        else if (e.button === 2) modal.cancel();
        controls.enabled = true;
        return; // never fall through to select-drag tracking
      }
      if (e.button !== 0) return;
      // Grab an existing boundary corner near the cursor for dragging
      // (screen-space hit test, so the grab works without huge markers).
      // Only when the corner is at/in front of the first mesh hit along
      // the ray — a corner projecting near a farther object must not
      // steal the click.
      let hitT;
      if (model) {
        const r = canvas.getBoundingClientRect();
        pointer.x = ((e.clientX - r.left) / r.width) * 2 - 1;
        pointer.y = -((e.clientY - r.top) / r.height) * 2 + 1;
        ray.setFromCamera(pointer, camera);
        const h = ray.intersectObjects([model], true)[0];
        hitT = h ? h.distance : undefined;
      }
      const bp = drawing ? null : nearestBoundaryPoint(e.clientX, e.clientY, 12, hitT);
      if (bp) {
        dragPoint = { id: bp.id, index: bp.index };
        dragMoved = false;
        controls.enabled = false; // suppress orbit while dragging the point
        pointerDown = null;
        return;
      }
      pointerDown = { x: e.clientX, y: e.clientY };
    }
    function onPointerUp(e) {
      if (dragPoint) {
        finishDrag();
        return;
      }
      if (!pointerDown || !model) return;
      const dx = e.clientX - pointerDown.x;
      const dy = e.clientY - pointerDown.y;
      pointerDown = null;
      if (Math.hypot(dx, dy) > 4) return; // drag, not click

      const rect = canvas.getBoundingClientRect();
      pointer.x = ((e.clientX - rect.left) / rect.width) * 2 - 1;
      pointer.y = -((e.clientY - rect.top) / rect.height) * 2 + 1;
      ray.setFromCamera(pointer, camera);
      const hit = ray.intersectObjects([model], true)[0];
      if (drawing) {
        const tHit = terrainMesh ? ray.intersectObject(terrainMesh, true)[0] : null;
        if (tHit) addDraftPoint(tHit.point);
        else if (hit) addDraftPoint(hit.point);
        return;
      }
      if (envelopeSelecting) {
        const tHit = terrainMesh ? ray.intersectObject(terrainMesh, true)[0] : null;
        const p = tHit ? tHit.point : hit?.point;
        if (p) envClick(p);
        return;
      }
      // Pick relay: Shift+click sends the hit point + world face normal to
      // scene-api (/api/picks) for the agent — triangle-accurate picking,
      // consumed by the guided segmentation flow via scene-mcp get_picks.
      // After the drawing/envelope modes so it never hijacks their clicks.
      if (hit && e.shiftKey) {
        recordPick(hit);
        return;
      }
      // Segment selection (for fence excision): a click near a boundary
      // segment toggles it instead of selecting objects — but only when
      // the segment sits at/in front of the mesh hit along the ray, so
      // elevated objects projecting over a ground line stay clickable.
      const seg = nearestSegment(e.clientX, e.clientY, 14, hit ? hit.distance : undefined);
      if (seg) {
        toggleSegment(seg.id, seg.index);
        return;
      }
      if (!hit) {
        clearSelection();
        return;
      }
      selectObject(hit.object);
    }
    function onPointerMove(e) {
      lastMouse.x = e.clientX;
      lastMouse.y = e.clientY;
      if (dragPoint) {
        dragMoved = true;
        const rect = canvas.getBoundingClientRect();
        pointer.x = ((e.clientX - rect.left) / rect.width) * 2 - 1;
        pointer.y = -((e.clientY - rect.top) / rect.height) * 2 + 1;
        ray.setFromCamera(pointer, camera);
        const hit = terrainMesh
          ? ray.intersectObject(terrainMesh, true)[0]
          : ray.intersectObjects([model], true)[0];
        if (hit) moveBoundaryPoint(dragPoint.id, dragPoint.index, hit.point);
        return;
      }
      if (envelopeSelecting && envDraft) {
        const rect = canvas.getBoundingClientRect();
        pointer.x = ((e.clientX - rect.left) / rect.width) * 2 - 1;
        pointer.y = -((e.clientY - rect.top) / rect.height) * 2 + 1;
        ray.setFromCamera(pointer, camera);
        const hit = terrainMesh ? ray.intersectObject(terrainMesh, true)[0] : null;
        if (hit) refreshEnvPreview(hit.point);
        return;
      }
      if (modal.active) modal.preview();
    }
    function onContextMenu(e) {
      if (modal.active) e.preventDefault();
    }
    canvas.addEventListener('pointerdown', onPointerDown);
    canvas.addEventListener('pointerup', onPointerUp);
    canvas.addEventListener('pointermove', onPointerMove);
    canvas.addEventListener('contextmenu', onContextMenu);
    window.addEventListener('keydown', onKeyDown);

    function resize() {
      const w = canvas.clientWidth;
      const h = canvas.clientHeight;
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
      renderer.setSize(w, h);
    }
    window.addEventListener('resize', resize);

    let rafCount = 0;
    let raf = requestAnimationFrame(function loop() {
      raf = requestAnimationFrame(loop);
      if (targetGoal) {
        controls.target.lerp(targetGoal, 0.12);
        if (controls.target.distanceTo(targetGoal) < 0.01) targetGoal = null;
      }
      controls.update();
      if (++rafCount % 60 === 0) {
        const key =
          camera.position.toArray().join() + '|' + controls.target.toArray().join();
        if (key !== lastSavedPose) lastSavedPose = saveCameraPose();
      }
      if (boxHelper) boxHelper.update();
      renderer.render(scene, camera);

      // Corner gizmo: same orientation as the main camera's view of the
      // target, drawn into a small scissored viewport.
      const wantAxes = app.settings.axesWidget;
      const wantNorth = app.settings.northWidget;
      if (wantAxes || wantNorth) {
        const size = 96;
        const vx = canvas.clientWidth - size - 8;
        const vy = 8;
        renderer.setScissorTest(true);
        renderer.setViewport(vx, vy, size, size);
        renderer.setScissor(vx, vy, size, size);
        const v = camera.position.clone().sub(controls.target).normalize();
        gizmoCam.position.copy(v.multiplyScalar(2.6));
        gizmoCam.up.copy(camera.up);
        gizmoCam.lookAt(0, 0, 0);
        axesHelper.visible = wantAxes;
        for (const l of axisLabels) l.visible = wantAxes;
        northGroup.visible = wantNorth;
        const prevAutoClear = renderer.autoClear;
        renderer.autoClear = false;
        renderer.clearDepth(); // scissor-limited
        renderer.render(gizmoScene, gizmoCam);
        renderer.autoClear = prevAutoClear;
        renderer.setScissorTest(false);
        renderer.setViewport(0, 0, canvas.clientWidth, canvas.clientHeight);
      }
    });

    sceneApi = { load, ambient, dir, grid, updateSelection, applyFeatureVisibility, gizmo, modal, startModal, setBoundaryDrawing, renderBoundaries, setEnvelopeSelect, renderEnvelope, renderScans, addGeoOverlay, clearGeoOverlay };
    // Debug/automation handle: lets tests and the console drive the camera.
    window.__THREE = THREE; // test hook
    window.__viewer = { camera, controls, scene, modal, ground: terrainYAt, renderBoundaries, addGeoOverlay, clearGeoOverlay }; // automation handle

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      window.removeEventListener('resize', resize);
      window.removeEventListener('keydown', onKeyDown);
      canvas.removeEventListener('pointerdown', onPointerDown);
      canvas.removeEventListener('pointerup', onPointerUp);
      canvas.removeEventListener('pointermove', onPointerMove);
      canvas.removeEventListener('contextmenu', onContextMenu);
      clearSelectionBox();
      clearModel();
      renderer.dispose();
      controls.dispose();
      sceneApi = null;
    };
  });

  $effect(() => {
    if (!sceneApi) return;
    const fullUrl = app.model.url.startsWith('http')
      ? app.model.url
      : `${apiBase}${app.model.url}`;
    // This dependency also re-runs when app.model.rev increments (SSE changed).
    sceneApi.load(fullUrl);
  });

  $effect(() => {
    if (!sceneApi) return;
    sceneApi.ambient.intensity = app.settings.ambient;
    sceneApi.dir.visible = app.settings.directional;
    sceneApi.dir.intensity = app.settings.directional ? 1.6 : 0;
    sceneApi.grid.visible = app.settings.grid;
    sceneApi.applyFeatureVisibility(app.settings.showFeatures);
  });

  $effect(() => {
    if (!sceneApi) return;
    sceneApi.updateSelection(app.selection);
  });

  // Block boundaries: draw-mode switch, and re-render whenever the
  // boundary list, visibility toggle or the model changes (points are
  // re-projected onto the terrain surface after every load).
  $effect(() => {
    if (!sceneApi) return;
    sceneApi.setBoundaryDrawing(app.boundaryDrawing);
  });

  // Envelope: select-mode switch and ghost-box re-render whenever the
  // saved envelope changes (fetch on load, save on selection).
  $effect(() => {
    if (!sceneApi) return;
    sceneApi.setEnvelopeSelect(app.envelopeSelect);
  });
  $effect(() => {
    if (!sceneApi) return;
    app.envelope;
    app.model.rev;
    sceneApi.renderEnvelope();
  });
  $effect(() => {
    if (!sceneApi) return;
    app.boundaries;
    app.settings.showBoundaries;
    app.settings.showBoundaryLabels;
    app.model.rev;
    app.segmentSelection;
    sceneApi.renderBoundaries();
  });

  // Scan/annotation overlay: live annotations (grouped per pass by id
  // prefix) plus loaded past scans, each independently visible/hidden.
  $effect(() => {
    if (!sceneApi) return;
    app.annotations;
    app.scanGroups;
    app.liveGroupsHidden;
    const groups = [];
    const byPrefix = new Map();
    for (const a of app.annotations) {
      const p = annotationPrefix(a.id);
      if (p === 'other') continue;
      if (!byPrefix.has(p)) byPrefix.set(p, []);
      byPrefix.get(p).push(a);
    }
    for (const [p, list] of byPrefix) {
      groups.push({
        key: `live:${p}`,
        label: `${ANNOTATION_GROUPS[p] || p} (${list.length})`,
        visible: !app.liveGroupsHidden[p],
        annotations: list,
      });
    }
    for (const g of app.scanGroups) groups.push(g);
    sceneApi.renderScans(groups);
  });

  // Two-sided rendering: re-applies when the toggle changes or a new model
  // loads (fresh materials default to FrontSide).
  $effect(() => {
    const on = app.settings.doubleSided;
    app.model.rev; // dependency: re-run after model load
    const root = getModelRoot();
    if (!root) return;
    root.traverse((o) => {
      const mats = o.material ? (Array.isArray(o.material) ? o.material : [o.material]) : [];
      for (const m of mats) m.side = on ? THREE.DoubleSide : THREE.FrontSide;
    });
  });

  // Apply entity visibility to the loaded model — the ONE place this
  // happens. Reads modelRoot so it re-runs when a model finishes loading
  // (a fresh root is created visible; this re-applies its stored state,
  // so a hidden model cannot resurrect after a slow download).
  $effect(() => {
    const root = getModelRoot();
    const url = app.model.url;
    const entities = app.entities;
    const solo = app.soloKey;
    if (!root) return;
    const eff = modelEff(url);
    root.visible = eff === null ? true : eff !== 'off';
  });
</script>

<canvas bind:this={canvas}></canvas>

{#if hud}
  <div class="hud">{hud}</div>
{/if}

<style>
  .hud {
    position: absolute;
    left: 50%;
    bottom: 14px;
    transform: translateX(-50%);
    background: rgba(20, 23, 27, 0.92);
    color: #ffd94f;
    font: 13px/1.4 ui-monospace, monospace;
    padding: 6px 12px;
    border: 1px solid #3a4048;
    border-radius: 6px;
    pointer-events: none;
    white-space: nowrap;
    z-index: 5;
  }
  canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
</style>
