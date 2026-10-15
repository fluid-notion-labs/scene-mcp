<script>
  import * as THREE from 'three';
  import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
  import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
  import { app, setModelLoading, setModelError, fetchTree } from './store.svelte.js';

  const apiBase = typeof location !== 'undefined' ? `${location.origin}` : '';

  let canvas;
  let sceneApi = $state(null);

  // Create the three.js scene once.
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
    controls.mouseButtons = {
      LEFT: null,
      MIDDLE: THREE.MOUSE.DOLLY,
      RIGHT: THREE.MOUSE.ROTATE,
    };

    // Defaults are intentionally hard-coded here; the reactive settings
    // effect below will synchronise with app.settings on mount and changes.
    const ambient = new THREE.AmbientLight(0xffffff, 0.6);
    scene.add(ambient);

    const dir = new THREE.DirectionalLight(0xffffff, 1.6);
    dir.position.set(5, 8, 5);
    dir.castShadow = true;
    scene.add(dir);

    const grid = new THREE.GridHelper(20, 20, 0x444a52, 0x2c3138);
    scene.add(grid);

    const loader = new GLTFLoader();
    let model = null;
    let disposed = false;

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
      }
    }

    function load(src) {
      clearModel();
      setModelLoading(true);
      setModelError(null);
      controls.enabled = false;
      loader.load(
        src,
        (gltf) => {
          if (disposed) return;
          model = gltf.scene;
          scene.add(model);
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
      renderer.render(scene, camera);
    });

    sceneApi = { load, ambient, dir, renderer, controls };

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      window.removeEventListener('resize', resize);
      clearModel();
      renderer.dispose();
      controls.dispose();
      sceneApi = null;
    };
  });

  // Reactively load the model whenever the URL or forced revision changes.
  $effect(() => {
    if (!sceneApi) return;
    const fullUrl = app.model.url.startsWith('http')
      ? app.model.url
      : `${apiBase}${app.model.url}`;
    sceneApi.load(fullUrl);
  });

  // Apply settings without reloading the model.
  $effect(() => {
    if (!sceneApi) return;
    sceneApi.ambient.intensity = app.settings.ambient;
    sceneApi.dir.visible = app.settings.directional;
    sceneApi.dir.intensity = app.settings.directional ? 1.6 : 0;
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
