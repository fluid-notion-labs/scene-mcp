<script>
  import * as THREE from 'three';
  import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
  import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';

  const { url } = $props();

  let canvas;
  let root;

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

    const ambient = new THREE.AmbientLight(0xffffff, 0.6);
    scene.add(ambient);

    const dir = new THREE.DirectionalLight(0xffffff, 1.6);
    dir.position.set(5, 8, 5);
    dir.castShadow = true;
    scene.add(dir);

    const grid = new THREE.GridHelper(20, 20, 0x444a52, 0x2c3138);
    scene.add(grid);

    let model = null;
    let raf = null;

    const loader = new GLTFLoader();
    const apiBase = location.pathname.startsWith('/viewer2/')
      ? `${location.origin}`
      : '';

    function frameCamera() {
      const box = new THREE.Box3();
      if (model) box.expandByObject(model, true);
      let center = new THREE.Vector3();
      let size = new THREE.Vector3();
      if (box.isEmpty()) {
        center.set(0, 0, 0);
        size.set(2, 2, 2);
      } else {
        box.getCenter(center);
        box.getSize(size);
      }
      const radius = Math.max(size.x, size.y, size.z) * 0.6;
      const distance = Math.max(radius / Math.tan((camera.fov * Math.PI) / 360), 1.5) * 1.4;
      camera.position.set(center.x + distance * 0.7, center.y + distance * 0.5, center.z + distance * 0.7);
      controls.target.copy(center);
      controls.update();
    }

    function load(src) {
      controls.enabled = false;
      loader.load(
        src.startsWith('http') ? src : `${apiBase}${src.startsWith('/') ? '' : '/'}${src}`,
        (gltf) => {
          if (model) {
            scene.remove(model);
            model.traverse((o) => {
              if (o.geometry) o.geometry.dispose();
              if (o.material && o.material.dispose) o.material.dispose();
            });
          }
          model = gltf.scene;
          scene.add(model);
          controls.enabled = true;
          frameCamera();
        },
        undefined,
        (err) => {
          console.error('GLB load failed', err);
          controls.enabled = true;
        }
      );
    }

    if (url) load(url);

    function resize() {
      const w = canvas.clientWidth;
      const h = canvas.clientHeight;
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
      renderer.setSize(w, h);
    }
    window.addEventListener('resize', resize);

    function loop() {
      raf = requestAnimationFrame(loop);
      controls.update();
      renderer.render(scene, camera);
    }
    loop();

    return () => {
      cancelAnimationFrame(raf);
      window.removeEventListener('resize', resize);
      renderer.dispose();
      controls.dispose();
    };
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
