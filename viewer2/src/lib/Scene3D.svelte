<script>
  import * as THREE from 'three';
  import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
  import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
  import { app, setModelLoading, setModelError, fetchTree, setModelRoot, selectObject, clearSelection } from './store.svelte.js';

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

    // Defaults are hard-coded here; the settings effect synchronises later.
    const ambient = new THREE.AmbientLight(0xffffff, 0.6);
    scene.add(ambient);

    const dir = new THREE.DirectionalLight(0xffffff, 1.6);
    dir.position.set(5, 8, 5);
    dir.castShadow = true;
    scene.add(dir);

    const grid = new THREE.GridHelper(20, 20, 0x444a52, 0x2c3138);
    scene.add(grid);

    let model = null;
    let boxHelper = null;
    let disposed = false;

    const loader = new GLTFLoader();
    const ray = new THREE.Raycaster();
    const pointer = new THREE.Vector2();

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
      const radius = Math.max(size.x, size.y, size.z) * 0.6;
      const distance = Math.max(radius / Math.tan((camera.fov * Math.PI) / 360), 1.5) * 1.4;
      camera.position.set(
        center.x + distance * 0.7,
        center.y + distance * 0.5,
        center.z + distance * 0.7
      );
      controls.target.copy(center);
      controls.update();
    }

    function clearModel() {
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
          setModelLoading(false);
          controls.enabled = true;
          frameCamera();
          fetchTree();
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
      if (!sel) return;
      const node = findByUuid(sel.uuid);
      if (!node) return;
      boxHelper = new THREE.BoxHelper(node, 0xffd94f);
      scene.add(boxHelper);
    }

    let pointerDown = null;
    function onPointerDown(e) {
      if (e.button !== 0) return;
      pointerDown = { x: e.clientX, y: e.clientY };
    }
    function onPointerUp(e) {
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
      if (!hit) {
        clearSelection();
        return;
      }
      selectObject(hit.object);
    }
    canvas.addEventListener('pointerdown', onPointerDown);
    canvas.addEventListener('pointerup', onPointerUp);

    function resize() {
      const w = canvas.clientWidth;
      const h = canvas.clientHeight;
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
      renderer.setSize(w, h);
    }
    window.addEventListener('resize', resize);

    let raf = requestAnimationFrame(function loop() {
      raf = requestAnimationFrame(loop);
      controls.update();
      if (boxHelper) boxHelper.update();
      renderer.render(scene, camera);
    });

    sceneApi = { load, ambient, dir, updateSelection };

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      window.removeEventListener('resize', resize);
      canvas.removeEventListener('pointerdown', onPointerDown);
      canvas.removeEventListener('pointerup', onPointerUp);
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
  });

  $effect(() => {
    if (!sceneApi) return;
    sceneApi.updateSelection(app.selection);
  });
</script>

<canvas bind:this={canvas}></canvas>

<style>
  canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
</style>
