// scene-mcp viewer — minimal three.js GLB viewer.
// Sources: file picker / drag-drop, the sample fixture, or the local
// scene-api server. Click a mesh to see its node name and extras
// (scene_id, part) from the glTF metadata.

import * as THREE from "three";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";

const VERSION = "0.10-photo-mgmt"; // bump when main.js changes so stale tabs are obvious

// Log levels: error < warn < info < debug < trace, mirroring RUST_LOG.
// Select with ?log=debug (per load) or localStorage.viewer_log (sticky);
// default "info". ?log=off disables.
const LEVELS = { off: -1, error: 0, warn: 1, info: 2, debug: 3, trace: 4 };
const logLevel = (() => {
  const fromUrl = new URLSearchParams(location.search).get("log");
  const name = (fromUrl || localStorage.getItem("viewer_log") || "info").toLowerCase();
  return name in LEVELS ? LEVELS[name] : LEVELS.info;
})();
// Remote log relay: entries that pass the local filter are batched and
// POSTed to scene-api (/api/log) every 500ms. scene-mcp polls them, so
// the agent can read the viewer's console through the get_viewer_logs
// MCP tool. Failures are silent (console.debug only — never re-enter
// log() to avoid a feedback loop).
const apiBase = () =>
  document.getElementById("api-url").value.trim().replace(/\/+$/, "");
// Everything talks to scene-api: the API-base field if set, else the
// origin this page was served from (scene-api serves the viewer itself,
// so blank means "this server").
const baseUrl = () => apiBase() || location.origin;
const logQueue = [];
let logTimer = null;
function log(level, msg, ...rest) {
  const lvl = LEVELS[level] ?? LEVELS.info;
  if (lvl > logLevel) return;
  const line = `[viewer ${level}] ${msg}`;
  (lvl <= LEVELS.warn ? console.warn : lvl === LEVELS.info ? console.info : console.debug)(line, ...rest);
  logQueue.push({
    ts_ms: Date.now(),
    level,
    message: [msg, ...rest.map((r) => String(r))].join(" "),
  });
  if (!logTimer) logTimer = setTimeout(flushLogs, 500);
}
function flushLogs() {
  logTimer = null;
  if (!logQueue.length) return;
  const batch = logQueue.splice(0);
  fetch(`${baseUrl()}/api/log`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ entries: batch }),
  }).catch((e) => console.debug(`[viewer] log relay failed: ${e.message}`));
}
// --- reference photos -----------------------------------------------------
// "📷 Picture" uploads an image to scene-api (/api/photos); the agent can
// view it via the get_viewer_photo MCP tool. "Pictures" toggles a popup
// listing the uploaded photos.
const picsPopup = document.getElementById("pics");
const picsList = document.getElementById("pics-list");

const photosUrl = (path) => `${baseUrl()}${path}`;

function refreshPhotoBadge() {
  fetch(photosUrl("/api/photos"))
    .then((r) => r.json())
    .then((j) => {
      const n = j.photos.length;
      document.getElementById("btn-pics").textContent =
        n ? `Pictures (${n})` : "Pictures";
    })
    .catch(() => {});
}

document.getElementById("photo").addEventListener("change", (e) => {
  const files = [...e.target.files];
  e.target.value = "";
  uploadPhotos(files);
});

function toast(msg, ms = 2600) {
  const el = document.getElementById("toast");
  el.textContent = msg;
  el.classList.add("show");
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => el.classList.remove("show"), ms);
}

// Upload images one by one (sequential, so failures are per-file and the
// popup refreshes once at the end). Skips non-images silently.
async function uploadPhotos(files) {
  const imgs = files.filter((f) => f.type.startsWith("image/"));
  if (!imgs.length) return;
  let ok = 0;
  for (const file of imgs) {
    try {
      const dataUrl = await new Promise((res, rej) => {
        const fr = new FileReader();
        fr.onload = () => res(fr.result);
        fr.onerror = () => rej(fr.error);
        fr.readAsDataURL(file);
      });
      const r = await fetch(photosUrl("/api/photos"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name: file.name, data_url: dataUrl }),
      });
      if (!r.ok) throw new Error(`${r.status} ${(await r.text()).slice(0, 120)}`);
      log("info", `photo uploaded: ${file.name} (${Math.round(file.size / 1024)} KB)`);
      ok++;
    } catch (err) {
      log("error", `photo upload failed (${file.name}): ${err.message}`);
    }
  }
  log("info", `photos: ${ok}/${imgs.length} uploaded`);
  toast(`${ok} photo${ok === 1 ? "" : "s"} uploaded`);
  refreshPhotoBadge();
  if (picsPopup.style.display === "block") showPics();
}

// drag-drop: .glb loads the model, images upload as reference photos
// clipboard paste of screenshots/photos
addEventListener("paste", (e) => {
  const files = [...(e.clipboardData?.files || [])].filter((f) =>
    f.type.startsWith("image/"));
  if (files.length) uploadPhotos(files);
});

async function showPics() {
  picsList.className = "empty";
  picsList.textContent = "loading…";
  picsPopup.style.display = "block";
  try {
    const j = await (await fetch(photosUrl("/api/photos"))).json();
    if (!j.photos.length) {
      picsList.textContent = "no photos uploaded yet";
      return;
    }
    picsList.className = "";
    picsList.innerHTML = "";
    for (const p of j.photos) {
      const div = document.createElement("div");
      div.className = "photo";
      const img = document.createElement("img");
      img.src = photosUrl(`/api/photos/${p.id}`);
      img.alt = p.name;
      img.title = `${p.name} — click to open full size`;
      img.onclick = () => window.open(img.src, "_blank");
      const del = document.createElement("button");
      del.className = "del";
      del.textContent = "✕";
      del.title = `Delete ${p.name}`;
      del.onclick = async () => {
        try {
          const r = await fetch(photosUrl(`/api/photos/${p.id}`), { method: "DELETE" });
          if (!r.ok) throw new Error(`${r.status}`);
          log("info", `photo deleted: #${p.id} ${p.name}`);
          toast("photo deleted");
          refreshPhotoBadge();
          showPics();
        } catch (err) {
          log("error", `photo delete failed: ${err.message}`);
        }
      };
      const cap = document.createElement("div");
      cap.className = "pname";
      cap.textContent = `#${p.id} ${p.name} (${Math.round(p.bytes / 1024)} KB)`;
      div.append(del, img, cap);
      picsList.append(div);
    }
  } catch (e) {
    picsList.textContent = `failed to load: ${e.message}`;
  }
}

document.getElementById("btn-clear-pics").onclick = async () => {
  if (!confirm("Delete all reference photos?")) return;
  try {
    const r = await fetch(photosUrl("/api/photos"), { method: "DELETE" });
    if (!r.ok) throw new Error(`${r.status}`);
    log("info", "all photos cleared");
    toast("photos cleared");
    refreshPhotoBadge();
    showPics();
  } catch (err) {
    log("error", `clear photos failed: ${err.message}`);
  }
};

document.getElementById("btn-pics").onclick = () => {
  if (picsPopup.style.display === "block") picsPopup.style.display = "none";
  else showPics();
};

log("info", `viewer ${VERSION} started (log level ${logLevel})`);
refreshPhotoBadge();

const statusEl = document.getElementById("status");
const infoEl = document.getElementById("info");
const apiUrl = document.getElementById("api-url");
const btnRefresh = document.getElementById("btn-refresh");

const renderer = new THREE.WebGLRenderer({ canvas: document.getElementById("c"), antialias: true });
renderer.setSize(innerWidth, innerHeight);
renderer.setPixelRatio(devicePixelRatio);
renderer.shadowMap.enabled = false;

const scene = new THREE.Scene();
scene.background = new THREE.Color(0x1a1d21);

const camera = new THREE.PerspectiveCamera(50, innerWidth / innerHeight, 0.01, 200);
camera.position.set(2.5, 2, 3.5);

const controls = new OrbitControls(camera, renderer.domElement);
controls.enableDamping = true;

scene.add(new THREE.HemisphereLight(0xffffff, 0x404850, 2.0));
const dir = new THREE.DirectionalLight(0xffffff, 1.6);
dir.position.set(4, 8, 5);
scene.add(dir);

const grid = new THREE.GridHelper(20, 20, 0x444a52, 0x2c3138);
scene.add(grid);

let root = null; // current loaded model
let liveEvents = null; // EventSource to scene-api /api/events (null = not live)
setStatus(`viewer ${VERSION} — open a GLB, or press Live to watch the MCP session`);

function setStatus(msg, isError = false) {
  statusEl.textContent = msg;
  statusEl.style.color = isError ? "#ff6b6b" : "#888";
  log(isError ? "error" : "info", msg);
}

function clearModel() {
  if (root) scene.remove(root);
  root = null;
  infoEl.style.display = "none";
}

function loadGlb(buffer, label) {
  log("debug", `${label}: parsing ${buffer.byteLength} bytes`);
  new GLTFLoader().parse(buffer, "", (gltf) => {
    clearModel();
    root = gltf.scene;
    scene.add(root);
    frame(root);
    setStatus(`${label} — ${gltf.scene.children.length} root node(s)`);
  }, (err) => setStatus(`parse error: ${err}`, true));
}

function frame(obj) {
  const box = new THREE.Box3().setFromObject(obj);
  const center = box.getCenter(new THREE.Vector3());
  const size = box.getSize(new THREE.Vector3());
  const radius = Math.max(size.length() / 2, 0.5);
  const dist = radius / Math.sin((camera.fov * Math.PI / 180) / 2);
  camera.near = dist / 100;
  camera.far = dist * 100;
  camera.updateProjectionMatrix();
  controls.target.copy(center);
  camera.position.copy(center).add(new THREE.Vector3(0.6, 0.7, 1.0).normalize().multiplyScalar(dist));
  controls.update();
}

async function fetchGlb(url, label) {
  log("debug", `GET ${url}`);
  setStatus(`loading ${label}…`);
  try {
    const res = await fetch(url);
    if (!res.ok) throw new Error(`${res.status} ${res.statusText}`);
    loadGlb(await res.arrayBuffer(), label);
  } catch (e) {
    setStatus(`${label} failed: ${e.message}`, true);
  }
}

// --- inputs ---------------------------------------------------------------

document.getElementById("file").addEventListener("change", async (e) => {
  const file = e.target.files[0];
  if (!file) return;
  loadGlb(await file.arrayBuffer(), file.name);
});

document.getElementById("btn-sample").onclick = () =>
  fetchGlb(new URL("../fixtures/sample.glb", location).href, "sample");

const liveUrl = () => new URL("/api/scene.glb", baseUrl()).href;

document.getElementById("btn-live").onclick = () => {
  btnRefresh.style.display = "";
  if (liveEvents) liveEvents.close();
  // SSE: scene-api sends a named "changed" event on every scene change;
  // each event re-fetches the GLB. Initial value arrives on subscribe.
  // NOTE: onmessage only fires for *unnamed* events, so we must
  // addEventListener for the named type.
  const sseUrl = new URL("/api/events", baseUrl()).href;
  log("debug", `SSE connect ${sseUrl} (log level: ${logLevel})`);
  liveEvents = new EventSource(sseUrl);
  liveEvents.onopen = () => log("debug", "SSE open");
  liveEvents.addEventListener("changed", (ev) => {
    log("info", `SSE changed (version ${ev.data}) → refetching GLB`);
    fetchGlb(liveUrl(), "live scene");
  });
  liveEvents.onerror = (ev) => {
    // EventSource reconnects by itself; only report if the connection
    // actually closed (readyState CLOSED), not during auto-reconnect.
    if (liveEvents.readyState === EventSource.CLOSED) {
      log("error", "SSE closed — press Live to reconnect");
      setStatus("live connection lost — press Live to reconnect", true);
    } else {
      log("debug", `SSE error (readyState ${liveEvents.readyState}), auto-reconnect pending`);
    }
  };
  fetchGlb(liveUrl(), "live scene");
};

btnRefresh.onclick = () => fetchGlb(liveUrl(), "live scene");

const dropEl = document.getElementById("drop");
addEventListener("dragover", (e) => { e.preventDefault(); dropEl.style.display = "flex"; });
addEventListener("dragleave", (e) => { if (!e.relatedTarget) dropEl.style.display = "none"; });
addEventListener("drop", async (e) => {
  e.preventDefault();
  dropEl.style.display = "none";
  const files = [...e.dataTransfer.files];
  const file = files.find((f) => f.name.endsWith(".glb"));
  if (file) loadGlb(await file.arrayBuffer(), file.name);
  const images = files.filter((f) => f.type.startsWith("image/"));
  if (images.length) uploadPhotos(images);
});

// click → show node name + extras (scene_id, part)
const ray = new THREE.Raycaster();
const pointer = new THREE.Vector2();
renderer.domElement.addEventListener("pointerdown", (e) => {
  pointer.set((e.clientX / innerWidth) * 2 - 1, -(e.clientY / innerHeight) * 2 + 1);
  ray.setFromCamera(pointer, camera);
  const hit = ray.intersectObjects(root ? [root] : [], true)[0];
  if (!hit) { infoEl.style.display = "none"; return; }
  const obj = hit.object;
  // walk up to the first node carrying extras (GLTFLoader puts glTF
  // node extras into userData)
  for (let n = obj; n; n = n.parent) {
    const u = n.userData || {};
    if (u.scene_id !== undefined || u.part) {
      infoEl.innerHTML =
        `<b>${n.name || "(unnamed)"}</b>` +
        (u.scene_id !== undefined ? `<br>scene_id: ${u.scene_id}` : "") +
        (u.part ? `<br>part: ${u.part.part_id}` +
          (u.part.notes ? `<br><span style="color:#999">${u.part.notes}</span>` : "") : "");
      infoEl.style.display = "block";
      return;
    }
  }
  infoEl.innerHTML = `<b>${obj.name || "(unnamed)"}</b><br><span style="color:#999">no extras</span>`;
  infoEl.style.display = "block";
});

addEventListener("resize", () => {
  camera.aspect = innerWidth / innerHeight;
  camera.updateProjectionMatrix();
  renderer.setSize(innerWidth, innerHeight);
});

renderer.setAnimationLoop(() => {
  controls.update();
  renderer.render(scene, camera);
});
