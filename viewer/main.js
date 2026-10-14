// scene-mcp viewer — minimal three.js GLB viewer.
// Sources: file picker / drag-drop, the sample fixture, or the local
// scene-api server. Click a mesh to see its node name and extras
// (scene_id, part) from the glTF metadata.

import * as THREE from "three";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";

const VERSION = "0.13-features"; // bump when main.js changes so stale tabs are obvious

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
// Everything talks to scene-api: the origin this page was served from
// (scene-api serves the viewer itself).
const baseUrl = () => location.origin;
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
// --- reference photos & videos -------------------------------------------
// The SFM button uploads images (/api/photos) and videos (/api/videos);
// both listings live in the Overview pane as accordions. The agent reads
// photos via the get_viewer_photo MCP tool.
const picsList = document.getElementById("pics-list");

const photosUrl = (path) => `${baseUrl()}${path}`;

function refreshPhotoBadge() {
  fetch(photosUrl("/api/photos"))
    .then((r) => r.json())
    .then((j) => {
      const n = j.photos.length;
      const el = document.getElementById("photos-count");
      if (el) el.textContent = n ? `(${n})` : "";
      const body = document.getElementById("acc-photos-body");
      if (body && body.style.display === "block") showPics();
    })
    .catch(() => {});
}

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
  refreshPhotoCams();
  showPics();
}

// --- reference videos ------------------------------------------------------
// Videos upload to scene-api (/api/videos, raw bytes, filename as ?name=);
// the Videos accordion in the Overview pane lists them with inline
// playback; the SfM pipeline (#22–#24) consumes them.
const vidsList = document.getElementById("vids-list");

const videosUrl = (path) => `${baseUrl()}${path}`;

function refreshVideoBadge() {
  fetch(videosUrl("/api/videos"))
    .then((r) => r.json())
    .then((j) => {
      const n = j.videos.length;
      const el = document.getElementById("videos-count");
      if (el) el.textContent = n ? `(${n})` : "";
      const body = document.getElementById("acc-videos-body");
      if (body && body.style.display === "block") showVids();
    })
    .catch(() => {});
}

// Upload videos one by one (sequential, so failures are per-file).
// Body is the raw file; the filename goes in the ?name= query because
// browsers send generic octet-stream for many containers.
async function uploadVideos(files) {
  const vids = files.filter(
    (f) => f.type.startsWith("video/") || /\.(mp4|mov|webm|mkv|avi|m4v)$/i.test(f.name));
  if (!vids.length) return;
  let ok = 0;
  for (const file of vids) {
    try {
      const r = await fetch(
        videosUrl(`/api/videos?name=${encodeURIComponent(file.name)}`),
        { method: "POST", body: file });
      if (!r.ok) throw new Error(`${r.status} ${(await r.text()).slice(0, 120)}`);
      log("info", `video uploaded: ${file.name} (${Math.round(file.size / 1024)} KB)`);
      ok++;
    } catch (err) {
      log("error", `video upload failed (${file.name}): ${err.message}`);
    }
  }
  log("info", `videos: ${ok}/${vids.length} uploaded`);
  toast(`${ok} video${ok === 1 ? "" : "s"} uploaded`);
  refreshVideoBadge();
  showVids();
}

async function showVids() {
  vidsList.className = "empty";
  vidsList.textContent = "loading…";
  try {
    const j = await (await fetch(videosUrl("/api/videos"))).json();
    if (!j.videos.length) {
      vidsList.textContent = "no videos uploaded yet";
      return;
    }
    vidsList.className = "";
    vidsList.innerHTML = "";
    for (const v of j.videos) {
      const div = document.createElement("div");
      div.className = "photo";
      const vid = document.createElement("video");
      vid.src = videosUrl(`/api/videos/${v.id}`);
      vid.controls = true;
      vid.preload = "metadata";
      vid.title = v.name;
      const del = document.createElement("button");
      del.className = "del";
      del.textContent = "✕";
      del.title = `Delete ${v.name}`;
      del.onclick = async () => {
        try {
          const r = await fetch(videosUrl(`/api/videos/${v.id}`), { method: "DELETE" });
          if (!r.ok) throw new Error(`${r.status}`);
          log("info", `video deleted: #${v.id} ${v.name}`);
          toast("video deleted");
          refreshVideoBadge();
          showVids();
        } catch (err) {
          log("error", `video delete failed: ${err.message}`);
        }
      };
      const cap = document.createElement("div");
      cap.className = "pname";
      const meta = v.meta
        ? ` — ${v.meta.width}×${v.meta.height}, ${v.meta.duration_s.toFixed(1)}s` +
          (v.meta.nb_frames ? `, ${v.meta.nb_frames} frames` : "")
        : "";
      cap.textContent = `#${v.id} ${v.name} (${Math.round(v.bytes / 1024)} KB)${meta}`;
      div.append(del, vid, cap);
      vidsList.append(div);
    }
  } catch (e) {
    vidsList.textContent = `failed to load: ${e.message}`;
  }
}

document.getElementById("btn-clear-vids").onclick = async () => {
  try {
    await fetch(videosUrl("/api/videos"), { method: "DELETE" });
    log("info", "cleared all videos");
    toast("videos cleared");
    refreshVideoBadge();
    showVids();
  } catch (err) {
    log("error", `clear videos failed: ${err.message}`);
  }
};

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
          refreshPhotoCams();
          showPics();
        } catch (err) {
          log("error", `photo delete failed: ${err.message}`);
        }
      };
      const cap = document.createElement("div");
      cap.className = "pname";
      cap.innerHTML = `#${p.id} ${p.name} (${Math.round(p.bytes / 1024)} KB)` +
        (p.camera ? ` <span class="cam">📐 camera set</span>` : "");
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
    refreshPhotoCams();
    showPics();
  } catch (err) {
    log("error", `clear photos failed: ${err.message}`);
  }
};

// SFM upload: one file input for photos and videos, routed by type.
document.getElementById("sfm").addEventListener("change", (e) => {
  const files = [...e.target.files];
  e.target.value = "";
  uploadPhotos(files);
  uploadVideos(files);
});

// Camera capture: opens the device camera (rear on mobile) and uploads
// the taken photo straight into the reference photos.
document.getElementById("camera").addEventListener("change", (e) => {
  const files = [...e.target.files].filter((f) => f.type.startsWith("image/"));
  e.target.value = "";
  if (files.length) uploadPhotos(files);
});

log("info", `viewer ${VERSION} started (log level ${logLevel})`);

const statusEl = document.getElementById("status");
const infoEl = document.getElementById("info");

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

// --- overview panel (☰) --------------------------------------------------
// Ambient-light intensity + directional-light toggle, persisted in
// localStorage. The ambient light exists so dim scenes stay readable.
const ambient = new THREE.AmbientLight(0xffffff, parseFloat(localStorage.getItem("viewer_ambient") ?? "0.6"));
scene.add(ambient);
dir.visible = localStorage.getItem("viewer_directional") !== "0";

const overviewEl = document.getElementById("overview");
const ambientSlider = document.getElementById("set-ambient");
const ambientVal = document.getElementById("set-ambient-val");
const dirToggle = document.getElementById("set-directional");

ambientSlider.value = ambient.intensity;
ambientVal.textContent = ambient.intensity.toFixed(2);
ambientSlider.oninput = () => {
  ambient.intensity = parseFloat(ambientSlider.value);
  ambientVal.textContent = ambient.intensity.toFixed(2);
  localStorage.setItem("viewer_ambient", String(ambient.intensity));
};
dirToggle.checked = dir.visible;
dirToggle.onchange = () => {
  dir.visible = dirToggle.checked;
  localStorage.setItem("viewer_directional", dir.visible ? "1" : "0");
};

const setOverview = (open) => {
  overviewEl.style.display = open ? "block" : "none";
  localStorage.setItem("viewer_overview_open", open ? "1" : "0");
};
document.getElementById("btn-overview").onclick = () =>
  setOverview(overviewEl.style.display !== "block");
// open by default (first visit); remember explicit close/open afterwards
overviewEl.style.display = localStorage.getItem("viewer_overview_open") !== "0" ? "block" : "none";

// Photos/Videos accordion sections inside the overview
function bindAccordion(headerId, bodyId, caretId, key, defaultOpen) {
  const body = document.getElementById(bodyId);
  const caret = document.getElementById(caretId);
  const set = (open) => {
    body.style.display = open ? "block" : "none";
    caret.textContent = open ? "▾" : "▸";
    localStorage.setItem(key, open ? "1" : "0");
  };
  document.getElementById(headerId).onclick = (e) => {
    if (e.target.tagName === "BUTTON") return;
    set(body.style.display !== "block");
  };
  const stored = localStorage.getItem(key);
  set(stored === null ? defaultOpen : stored === "1");
  return () => body.style.display === "block";
}
bindAccordion("acc-projects-header", "acc-projects-body", "acc-projects-caret", "viewer_projects_open", true);
bindAccordion("acc-settings-header", "acc-settings-body", "acc-settings-caret", "viewer_settings_open", false);
bindAccordion("acc-scan-header", "acc-scan-body", "acc-scan-caret", "viewer_scan_open", false);

// --- scan panel (user-initiated scans via scene-api /api/scan) -------------
const scanMode = document.getElementById("scan-mode");
const scanStatus = document.getElementById("scan-status");
let scanPoll = null;

scanMode.onchange = () => {
  document.getElementById("scan-voxel-params").style.display =
    scanMode.value === "voxels" ? "block" : "none";
  document.getElementById("scan-walls-params").style.display =
    scanMode.value === "walls" ? "block" : "none";
  document.getElementById("scan-layout-params").style.display =
    scanMode.value === "layout" ? "block" : "none";
  updateRoofPlane();
};

// --- roof height plane (layout mode) ---------------------------------------
// A translucent horizontal plane at the roof height over the loaded
// model, so the user can see (and tune) where walls end.
let roofPlane = null;

function updateRoofPlane() {
  if (roofPlane) {
    scene.remove(roofPlane);
    roofPlane.geometry.dispose();
    roofPlane.material.dispose();
    roofPlane = null;
  }
  if (scanMode.value !== "layout" || !root) return;
  const box = new THREE.Box3().setFromObject(root);
  const size = box.getSize(new THREE.Vector3());
  // Raw-to-real height scale, same formula as scene-core's
  // suggested_scale: sy = sqrt(sx * sz) from the footprint inputs.
  let sy = 1;
  const fp = document.getElementById("scan-footprint").value.trim();
  const m = fp.match(/([\d.]+)\s*x\s*([\d.]+)/i);
  if (m && size.x > 1e-6 && size.z > 1e-6) {
    sy = Math.sqrt((parseFloat(m[1]) / size.x) * (parseFloat(m[2]) / size.z));
  }
  const roofH = parseFloat(document.getElementById("scan-roof").value) || 3;
  const geo = new THREE.PlaneGeometry(size.x * 1.05, size.z * 1.05);
  roofPlane = new THREE.Mesh(geo, new THREE.MeshBasicMaterial({
    color: 0xff8c42, transparent: true, opacity: 0.22,
    side: THREE.DoubleSide, depthWrite: false,
  }));
  roofPlane.rotation.x = -Math.PI / 2;
  roofPlane.position.set(
    (box.min.x + box.max.x) / 2,
    box.min.y + roofH / sy,
    (box.min.z + box.max.z) / 2
  );
  scene.add(roofPlane);
}

document.getElementById("scan-roof").addEventListener("input", updateRoofPlane);
document.getElementById("scan-footprint").addEventListener("input", () => {
  if (scanMode.value === "layout") updateRoofPlane();
});

// Voxels cache hint for layout mode.
function updateVoxelsNote(s) {
  const note = document.getElementById("scan-voxels-note");
  if (!note) return;
  if (s && s.voxels) {
    note.textContent = `cached voxels: ${s.voxels.voxel} m grid, ${s.voxels.solid} solid — Run reuses them`;
  } else {
    note.textContent = "no cached voxels yet — Run scans them first";
  }
}
function refreshVoxelsNote() {
  fetch(`${baseUrl()}/api/scan`).then(r => r.json()).then(updateVoxelsNote).catch(() => {});
}
refreshVoxelsNote();

// Track the last same-origin model URL so the path field prefills from
// whatever the user is currently looking at.
let lastModelPath = "";
const _fetchGlb = fetchGlb;
fetchGlb = async function (url, label) {
  try {
    const u = new URL(url, location.href);
    if (u.origin === location.origin && /\/api\/scene\.glb$/.test(u.pathname) === false) {
      lastModelPath = decodeURIComponent(u.pathname.replace(/^\//, ""));
      const pathInput = document.getElementById("scan-path");
      if (pathInput && !pathInput.value) pathInput.value = lastModelPath;
    }
  } catch { /* non-URL */ }
  const r = await _fetchGlb(url, label);
  // Persist the last successfully loaded model so a page refresh
  // restores it instead of falling back to the live scene.
  try {
    const u = new URL(url, location.href);
    if (u.origin === location.origin && root) {
      localStorage.setItem("viewer_last_model", JSON.stringify({
        url: u.pathname + u.search,
        label,
      }));
    }
  } catch { /* non-URL */ }
  updateRoofPlane(); // new model → re-place the roof plane
  return r;
};

let scanWasRunning = false;

async function pollScan() {
  try {
    const res = await fetch(`${baseUrl()}/api/scan`);
    const s = await res.json();
    scanStatus.textContent = s.running ? `running: ${s.mode} — ${s.progress}` : (s.progress || "idle");
    scanStatus.style.color = s.running ? "#ffd94f" : "#888";
    updateVoxelsNote(s);
    if (!s.running && scanWasRunning) {
      // A scan just finished (or failed) — refresh the history list
      // and the entity tree so the new scan appears as a node, and
      // mark the completed scan as the overlay's owner so its eye
      // toggle can hide/show the boxes just published.
      refreshScans();
      refreshProjects();
      try {
        const scans = await (await fetch(`${baseUrl()}/api/scans`)).json();
        if (scans.length) currentOverlayScanId = Math.max(...scans.map((x) => x.id));
      } catch { /* overlay ownership stays unknown */ }
    }
    scanWasRunning = s.running;
    if (!s.running && scanPoll) {
      clearInterval(scanPoll);
      scanPoll = null;
    }
  } catch (e) {
    scanStatus.textContent = `status failed: ${e.message}`;
  }
}

// --- scan history (🗂 Scans accordion) --------------------------------------
// Completed scans are kept by scene-api (report + final annotation set);
// "show" swaps the live overlay back to that scan's output.
async function refreshScans() {
  const el = document.getElementById("scans-list");
  if (!el) return;
  try {
    const res = await fetch(`${baseUrl()}/api/scans`);
    if (!res.ok) return;
    const scans = await res.json();
    if (!scans.length) {
      el.textContent = "no scans yet";
      return;
    }
    el.innerHTML = "";
    for (const s of scans.slice().reverse()) {
      const row = document.createElement("div");
      row.style.cssText = "margin-bottom:4px;border-bottom:1px solid #333;padding-bottom:4px";
      const firstLine = (s.report || "").split("\n")[0];
      const when = new Date(s.ts_ms).toLocaleTimeString();
      row.innerHTML =
        `<div style="display:flex;gap:6px;align-items:baseline">` +
        `<span style="color:#bbb">#${s.id}</span>` +
        `<span style="color:#8cf">${s.mode}</span>` +
        (s.footprint ? `<span style="color:#888">${s.footprint}</span>` : "") +
        `<span style="color:#555;font-size:10px">${when}</span>` +
        `<span style="margin-left:auto;display:flex;gap:4px">` +
        `<button class="clear" data-act="show" data-id="${s.id}" title="Show this scan's boxes">show</button>` +
        `<button class="clear" data-act="del" data-id="${s.id}" title="Delete this scan record">✕</button>` +
        `</span></div>` +
        `<div style="color:#777;font-size:11px;word-break:break-word">${firstLine.replace(/</g, "&lt;")}</div>`;
      row.querySelectorAll("button").forEach((b) => {
        b.onclick = async () => {
          const id = b.dataset.id;
          if (b.dataset.act === "show") {
            await fetch(`${baseUrl()}/api/scans/${id}/show`, { method: "POST" });
            currentOverlayScanId = Number(id);
          } else {
            await fetch(`${baseUrl()}/api/scans/${id}`, { method: "DELETE" });
            refreshScans();
          }
        };
      });
      el.appendChild(row);
    }
  } catch (e) {
    log("debug", `scans refresh failed: ${e}`);
  }
}
bindAccordion("acc-scans-header", "acc-scans-body", "acc-scans-caret", "viewer_scans_open", false);
document.getElementById("acc-scans-header").addEventListener("click", () => setTimeout(refreshScans, 0));

// --- wall seeds (click a wall → known-good plane point) ---------------------
// The next wall scan snaps its plane for that side to the seed.
let lastHit = null; // { point: [x,y,z], normal: [x,y,z] } from the latest click

async function refreshSeedCount() {
  try {
    const seeds = await (await fetch(`${baseUrl()}/api/seeds`)).json();
    document.getElementById("seed-count").textContent = String(seeds.length);
  } catch { /* server may be down */ }
}

document.getElementById("btn-seed-clear").onclick = async () => {
  await fetch(`${baseUrl()}/api/seeds`, { method: "DELETE" });
  refreshSeedCount();
};

function addSeedButton() {
  if (!lastHit) return;
  const btn = document.createElement("button");
  btn.className = "clear";
  btn.textContent = "🧩 Wall seed";
  btn.title = "Treat this clicked point as a known-good wall plane for the next wall scan";
  btn.onclick = async () => {
    await fetch(`${baseUrl()}/api/seeds`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(lastHit),
    });
    refreshSeedCount();
  };
  infoEl.appendChild(document.createElement("br"));
  infoEl.appendChild(btn);
}



async function startScan(body) {
  try {
    const res = await fetch(`${baseUrl()}/api/scan`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    if (!res.ok) {
      scanStatus.textContent = `start failed: ${res.status} ${await res.text()}`;
      return false;
    }
    scanStatus.textContent = "starting…";
    if (!scanPoll) scanPoll = setInterval(pollScan, 1000);
    pollScan();
    return true;
  } catch (e) {
    scanStatus.textContent = `start failed: ${e.message}`;
    return false;
  }
}

document.getElementById("btn-scan-run").onclick = async () => {
  const body = {
    path: document.getElementById("scan-path").value.trim(),
    mode: scanMode.value,
    footprint: document.getElementById("scan-footprint").value.trim() || null,
  };
  if (!body.path) {
    scanStatus.textContent = "no model path";
    return;
  }
  if (scanMode.value === "voxels") {
    body.voxel = parseFloat(document.getElementById("scan-voxel").value) || 0.5;
    if (document.getElementById("scan-animate").checked) body.animate = true;
  } else if (scanMode.value === "layout") {
    body.algo = document.getElementById("scan-algo").value;
    body.roof_h = parseFloat(document.getElementById("scan-roof").value) || 3;
    body.min_len = parseFloat(document.getElementById("scan-minlen").value) || 1;
  } else if (scanMode.value === "fit" || scanMode.value === "sheets") {
    // fit/sheets take just path + footprint (target_step stays default).
  } else {
    body.pause_ms = parseInt(document.getElementById("scan-pause").value, 10);
    if (scanMode.value === "walls" && document.getElementById("scan-debug").checked) {
      body.debug = true;
    }
  }
  await startScan(body);
};

// Wait (polling /api/scan) until no scan is running; resolves with the
// final status so callers can check mode/progress.
async function waitScanDone() {
  for (;;) {
    await new Promise(r => setTimeout(r, 500));
    try {
      const s = await (await fetch(`${baseUrl()}/api/scan`)).json();
      scanStatus.textContent = s.running ? `running: ${s.mode} — ${s.progress}` : (s.progress || "idle");
      scanStatus.style.color = s.running ? "#ffd94f" : "#888";
      if (!s.running) return s;
    } catch { /* keep waiting through transient fetch errors */ }
  }
}

// 🧱 Wallgrid: one-click pipeline — fit the wall grid, then label sheets.
document.getElementById("btn-scan-wallgrid").onclick = async () => {
  const path = document.getElementById("scan-path").value.trim();
  const footprint = document.getElementById("scan-footprint").value.trim() || null;
  if (!path) {
    scanStatus.textContent = "no model path";
    return;
  }
  scanMode.value = "fit";
  if (!await startScan({ path, footprint, mode: "fit" })) return;
  const fit = await waitScanDone();
  if (fit.mode !== "fit" || !fit.progress.startsWith("done")) {
    scanStatus.textContent = `wallgrid: fit did not complete (${fit.progress || "?"})`;
    return;
  }
  scanMode.value = "sheets";
  await startScan({ path, footprint, mode: "sheets" });
};

document.getElementById("btn-scan-stop").onclick = async () => {
  await fetch(`${baseUrl()}/api/scan`, { method: "DELETE" });
  scanStatus.textContent = "stop requested…";
};

document.getElementById("btn-scan-clear").onclick = async () => {
  await fetch(`${baseUrl()}/api/annotations`, { method: "DELETE" });
  currentOverlayScanId = null;
};

setInterval(() => { if (scanPoll) pollScan(); }, 5000); // safety net
pollScan(); // initial status
refreshSeedCount();
refreshScans();
const photosOpen = bindAccordion("acc-photos-header", "acc-photos-body", "acc-photos-caret", "viewer_photos_open", true);
bindAccordion("acc-videos-header", "acc-videos-body", "acc-videos-caret", "viewer_videos_open", false);
bindAccordion("acc-debug-header", "acc-debug-body", "acc-debug-caret", "viewer_debug_open", false);
if (photosOpen()) showPics();
showDebug();

// --- debug images -----------------------------------------------------------
// Detection results uploaded as "debug-*" photos: the original with bounding
// boxes and target labels drawn on. Listed at the bottom of the Overview.
function showDebug() {
  const list = document.getElementById("debug-list");
  const count = document.getElementById("debug-count");
  if (!list) return;
  fetch(photosUrl("/api/photos"))
    .then((r) => r.json())
    .then((j) => {
      const debugs = j.photos.filter((p) => p.name.startsWith("debug"));
      if (count) count.textContent = debugs.length ? `(${debugs.length})` : "";
      if (!debugs.length) {
        list.className = "empty";
        list.textContent = "no debug images";
        return;
      }
      list.className = "";
      list.innerHTML = "";
      for (const p of debugs) {
        const div = document.createElement("div");
        div.className = "photo";
        const img = document.createElement("img");
        img.src = photosUrl(`/api/photos/${p.id}`);
        img.alt = p.name;
        img.title = `${p.name} — click to open full size`;
        img.onclick = () => window.open(img.src, "_blank");
        const name = document.createElement("div");
        name.className = "pname";
        name.textContent = p.name;
        div.appendChild(img);
        div.appendChild(name);
        list.appendChild(div);
      }
    })
    .catch(() => {});
}

// --- projects (inside the overview panel) --------------------------------
// Saved scenes listed by scene-api (/api/projects) as a hierarchical tree,
// rendered into the Projects accordion; click a scene to view it.
const projectsList = document.getElementById("projects-list");

// Edit mode: tombstone projects from the picker. Restoring a
// tombstoned project is done by the agent (POST /api/projects/tombstone
// with disabled:false).
let editMode = localStorage.getItem("viewer_edit_mode") === "1";
const btnEdit = document.getElementById("btn-edit");

function setEditMode(on) {
  editMode = on;
  localStorage.setItem("viewer_edit_mode", on ? "1" : "0");
  btnEdit.classList.toggle("active", on);
  btnEdit.textContent = on ? "✓ Done" : "✎ Edit";
  refreshProjects(); // re-render with/without tombstones
}
btnEdit.onclick = () => setEditMode(!editMode);
btnEdit.classList.toggle("active", editMode);
if (editMode) btnEdit.textContent = "✓ Done";

// --- entity tree / visibility --------------------------------------------
// The tree comes from /api/entities: projects -> models -> scans, each
// node carrying two visibility channels ("self" / "sub", three-state
// inherit|on|off, server-computed effective values in eff / sub_eff).
// Toggle = sparse POST /api/visibility; solo is client-side only.
let visTree = null; // last fetched entity tree
let soloKey = null; // "show only this" entity (transient)
let soloAllowed = new Set(); // keys on the solo node's ancestor path
let currentOverlayScanId = null; // scan whose boxes are the live overlay
const hiddenScanIds = new Set(); // scans whose display eff is off
const SCAN_GLYPH = { voxels: "▦", walls: "≡", fit: "⊞", sheets: "▤", layout: "⌗" };

function nodeKey(n) {
  if (n.kind === "scan") return "scan:" + n.scan_id;
  return n.url || null;
}

// Display-effective visibility, including the client-side solo overlay:
// when soloKey is set everything off the solo path reads as "off".
function effDisplay(n) {
  if (soloKey) {
    const key = nodeKey(n);
    if (key && !soloAllowed.has(key)) return "off";
  }
  return n.eff || "on";
}

// Collect the key path from root to the solo node (those stay visible).
function computeSoloAllowed() {
  soloAllowed = new Set();
  if (!soloKey || !visTree) { soloKey = null; return; }
  const path = [];
  let found = false;
  (function walk(n) {
    path.push(nodeKey(n));
    if (nodeKey(n) === soloKey) {
      for (const k of path) if (k) soloAllowed.add(k);
      found = true;
    }
    for (const c of n.children || []) if (!found) walk(c);
    if (!found) path.pop();
  })(visTree);
  if (!found) soloKey = null;
}

// Apply effective visibility to the live scene: hide/show the loaded
// model group and the scan overlay.
function applyVisibility() {
  if (!visTree) return;
  hiddenScanIds.clear();
  // A scan's overlay must also disappear when its MODEL is hidden —
  // the boxes belong to the model, so hiding the model hides them.
  const scanModelEff = new Map(); // scan id -> parent model's eff
  (function walk(n, parentModelEff) {
    const eff = effDisplay(n);
    const isModel = n.kind === "model";
    const modelEff = isModel ? eff : parentModelEff;
    if (n.kind === "scan") {
      const id = n.scan_id;
      scanModelEff.set(id, modelEff);
      if (eff === "off" || modelEff === "off") {
        hiddenScanIds.add(id);
      } else if (currentOverlayScanId === id && (!annotationGroup || !annotationGroup.visible)) {
        // Re-show: its boxes become the live overlay again.
        fetch(new URL(`/api/scans/${id}/show`, baseUrl()).href, { method: "POST" });
      }
    }
    if (isModel && root && lastModelPath) {
      if (n.url === "/" + lastModelPath) root.visible = eff !== "off";
    }
    for (const c of n.children || []) walk(c, modelEff);
  })(visTree, "on");
  // Manage overlay visibility in BOTH directions: a previously hidden
  // overlay must come back when its scan is shown again (otherwise a
  // hide→show cycle leaves it invisible forever).
  if (annotationGroup) {
    const suppressed =
      currentOverlayScanId &&
      (hiddenScanIds.has(currentOverlayScanId) || scanModelEff.get(currentOverlayScanId) === "off");
    annotationGroup.visible = !suppressed;
  }
}

function renderProjectTree(node, container, depth) {
  for (const child of node.children || []) {
    const kind = child.kind || (child.url ? "model" : "dir");
    const isModel = kind === "model";
    const isScan = kind === "scan";
    const disabled = !!child.disabled;
    if (disabled && !editMode) {
      renderProjectTree(child, container, depth);
      continue;
    }
    const key = nodeKey(child);
    const eff = effDisplay(child);
    const row = document.createElement("div");
    row.className = "p-node " + (isScan ? "p-scan" : isModel ? "p-scene" : "p-dir") + (disabled ? " tombstoned" : "");
    row.style.paddingLeft = 8 + depth * 14 + "px";
    if (eff === "off") row.style.opacity = ".35";
    const label = document.createElement("span");
    label.className = "p-label";
    let prefix = "";
    if (isScan) prefix = (SCAN_GLYPH[child.mode] || "◇") + " ";
    else if (kind === "dir") prefix = "▸ ";
    else if (disabled) prefix = "† ";
    label.textContent = prefix + (isScan ? child.name : prettyModelName(child.name));
    row.appendChild(label);
    if (isModel && !disabled) {
      row.onclick = () => {
        fetchGlb(new URL(child.url, baseUrl()).href, child.name);
      };
    } else if (isScan) {
      row.title = (child.report || "").split("\n")[0];
      row.onclick = async () => {
        log("info", `show scan #${child.scan_id} (${child.name})`);
        // Clicking a scan is an explicit "show me this": if its
        // visibility eye is off, flip it on first so the overlay is
        // not instantly re-hidden by applyVisibility.
        if (child.eff === "off") {
          log("info", `scan #${child.scan_id} visibility was off — turning on`);
          await fetch(new URL("/api/visibility", baseUrl()).href, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ key, channel: "self", vis: "on" }),
          });
        }
        await fetch(new URL(`/api/scans/${child.scan_id}/show`, baseUrl()).href, { method: "POST" });
        currentOverlayScanId = child.scan_id;
        setStatus(`overlay: ${child.name}`);
      };
    } else if (disabled) {
      row.title = "tombstoned — ask the agent to re-enable";
    }
    // Visibility eye (hidden in edit mode). Click toggles on/off,
    // shift-click resets to inherit, alt-click solos this entity.
    // One eye per element, self channel only — the cascade (sub)
    // channel stays available server-side but is not exposed in the
    // UI until its merge behaviour has been properly tested.
    if (!editMode && key && (isModel || isScan)) {
      const mkEye = (channel, text, title) => {
        const b = document.createElement("span");
        b.className = "vis-eye";
        const effHere = channel === "sub" ? (child.sub_eff || "on") : (child.eff || "on");
        b.textContent = text;
        b.style.cssText = `cursor:pointer;margin-left:6px;opacity:${effHere === "off" ? 0.3 : 0.95};font-size:11px`;
        b.title = title;
        b.onclick = async (e) => {
          e.stopPropagation();
          if (e.altKey) {
            log("info", `solo: ${key}`);
            soloKey = key;
            computeSoloAllowed();
            applyVisibility();
            refreshProjects();
            return;
          }
          const next = e.shiftKey ? "inherit" : effHere === "off" ? "on" : "off";
          log("info", `visibility: ${key} ${channel} ${effHere} -> ${next}${e.shiftKey ? " (reset)" : ""}`);
          try {
            await fetch(new URL("/api/visibility", baseUrl()).href, {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ key, channel, vis: next }),
            });
            refreshProjects();
          } catch (err) {
            setStatus(`visibility failed: ${err.message}`, true);
          }
        };
        return b;
      };
      row.appendChild(mkEye("self", "👁", "visibility (shift-click reset, alt-click solo)"));
    }
    // Delete a scan run (e.g. buggy results). Also clears the live
    // overlay if it was showing this scan.
    if (isScan) {
      const del = document.createElement("span");
      del.className = "scan-del";
      del.textContent = "✕";
      del.title = "delete this scan run";
      del.style.cssText = "cursor:pointer;margin-left:6px;opacity:.45;font-size:11px";
      del.onclick = async (e) => {
        e.stopPropagation();
        log("info", `delete scan #${child.scan_id} (${child.name})`);
        try {
          await fetch(new URL(`/api/scans/${child.scan_id}`, baseUrl()).href, { method: "DELETE" });
          if (currentOverlayScanId === child.scan_id) {
            currentOverlayScanId = null;
            await fetch(new URL("/api/annotations", baseUrl()).href, { method: "DELETE" });
          }
          refreshProjects();
          refreshScans();
        } catch (err) {
          setStatus(`delete failed: ${err.message}`, true);
        }
      };
      row.appendChild(del);
    }
    if (isModel && editMode) {
      const x = document.createElement("span");
      x.className = "tomb-x";
      x.textContent = "✕";
      x.title = disabled ? "tombstoned" : "tombstone this project";
      if (!disabled) {
        x.onclick = async (e) => {
          e.stopPropagation();
          try {
            await fetch(new URL("/api/projects/tombstone", baseUrl()).href, {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ url: child.url, disabled: true }),
            });
            row.classList.add("tombstoned");
            label.textContent = "† " + prettyModelName(child.name);
            x.title = "tombstoned";
            x.onclick = null;
            x.style.opacity = ".35";
            x.style.cursor = "default";
          } catch (err) {
            setStatus(`tombstone failed: ${err.message}`, true);
          }
        };
      }
      row.appendChild(x);
    }
    container.appendChild(row);
    renderProjectTree(child, container, depth + 1);
  }
}

async function refreshProjects() {
  projectsList.textContent = "loading…";
  try {
    const tree = await (await fetch(new URL("/api/entities", baseUrl()).href)).json();
    visTree = tree;
    computeSoloAllowed();
    projectsList.textContent = "";
    renderProjectTree(tree, projectsList, 0);
    if (!projectsList.children.length) projectsList.textContent = "no saved scenes found";
    applyVisibility();
  } catch (e) {
    projectsList.textContent = `failed: ${e.message}`;
  }
}
refreshProjects();

// --- scene tree ------------------------------------------------------------
// Hierarchical outliner built from the loaded GLB; lives inside the
// Overview pane as an accordion, open by default.
// Clicking a row selects the node in 3D (box highlight + info panel).
bindAccordion("acc-tree-header", "acc-tree-body", "acc-tree-caret", "viewer_tree_open", true);

let selectedNode = null;
let selHelper = null;

function selectNode(obj) {
  if (selHelper) { scene.remove(selHelper); selHelper = null; }
  document.querySelectorAll("#tree .tree-row.selected").forEach((el) => el.classList.remove("selected"));
  selectedNode = obj || null;
  if (!obj) return;
  selHelper = new THREE.BoxHelper(obj, 0xffd94f);
  scene.add(selHelper);
  const row = document.getElementById("tree-row-" + obj.uuid);
  if (row) {
    row.classList.add("selected");
    row.scrollIntoView({ block: "nearest" });
  }
}

function buildTreePanel(model) {
  const content = document.getElementById("tree-content");
  selectNode(null);
  content.innerHTML = "";
  content.classList.remove("empty");
  const makeRow = (obj, depth, container) => {
    const hasKids = obj.children && obj.children.length > 0;
    const row = document.createElement("div");
    row.className = "tree-row";
    row.id = "tree-row-" + obj.uuid;
    row.style.paddingLeft = 6 + depth * 14 + "px";
    const caret = document.createElement("span");
    caret.className = "t-caret";
    caret.textContent = hasKids ? "▸" : "";
    row.appendChild(caret);
    const name = document.createElement("span");
    const label = obj.userData?.part?.label;
    name.textContent = (obj.name || "(unnamed)") + (label ? " — " + label : "");
    row.appendChild(name);
    const kind = document.createElement("span");
    kind.className = "t-kind";
    kind.textContent = obj.isMesh ? (obj.userData?.part ? "part" : "mesh") : (hasKids ? "group" : "");
    row.appendChild(kind);
    const kids = document.createElement("div");
    kids.style.display = "none";
    if (hasKids) {
      caret.onclick = (e) => {
        e.stopPropagation();
        const open = kids.style.display !== "none";
        kids.style.display = open ? "none" : "block";
        caret.textContent = open ? "▸" : "▾";
      };
      obj.children.forEach((c) => makeRow(c, depth + 1, kids));
    }
    row.onclick = () => {
      const already = selectedNode === obj;
      selectNode(already ? null : obj);
      if (!already) showNodeInfo(obj);
    };
    // expand the first level by default
    if (depth === 0 && hasKids) { kids.style.display = "block"; caret.textContent = "▾"; }
    (container || content).appendChild(row);
    if (hasKids) (container || content).appendChild(kids);
  };
  // virtual root: list the model's top-level nodes
  (model.children || []).forEach((c) => makeRow(c, 0));
  if (!content.children.length) {
    content.classList.add("empty");
    content.textContent = "empty scene";
  }
}

const grid = new THREE.GridHelper(20, 20, 0x444a52, 0x2c3138);
scene.add(grid);

// --- photo camera poses ---------------------------------------------------
// The agent guesses each reference photo's camera pose (set_photo_camera
// MCP tool) and the viewer renders it as a camera frustum with the photo
// itself attached at the frustum end — so you can see where each picture
// was taken from and what it covers. Toggle: 📐 Cameras button.
const photoCamRoot = new THREE.Group();
scene.add(photoCamRoot);
const photoCamObjects = new Map(); // photo id -> { cam, sig }
let showPhotoCams = localStorage.getItem("viewer_photo_cams") !== "0";
photoCamRoot.visible = showPhotoCams;

// --- spatial feature overlays (extras.part.features) ----------------------
// Semantic plane regions on parts (feature #21): a rectangle in the node's
// local space with a role — fix/attach/bear/support/seal/align/service.
// Rendered as translucent role-coloured planes with edge outlines, never as
// solid geometry. Toggle: 📋 Features button.
const ROLE_COLORS = {
  fix: 0xff5a5a,       // fasteners — red
  attach: 0x4d8dff,    // another part bonds here — blue
  bear: 0xb06cff,      // load transfer — purple
  support: 0x46d17a,   // edges need backing — green
  seal: 0x35d6e0,      // sealed/taped junctions — cyan
  align: 0xffd94f,     // setting-out — yellow
  service: 0x9aa3ad,   // keep-clear — gray
};
const featureOverlays = []; // per-mesh overlay groups from the last load
let showFeatures = localStorage.getItem("viewer_features") !== "0";

function applyFeatureVisibility() {
  for (const g of featureOverlays) g.visible = showFeatures;
}

function addFeatureOverlays(model) {
  model.updateMatrixWorld(true);
  let count = 0;
  model.traverse((obj) => {
    if (!obj.isMesh) return;
    const features = obj.userData?.part?.features;
    if (!Array.isArray(features) || !features.length) return;
    const group = new THREE.Group();
    group.userData.featureOverlay = true;
    for (const f of features) {
      // PlaneGeometry(w,h) spans local X (width) and Y (height), facing +Z.
      // Map X->u, Y->v (= normal x u), Z->normal, place at origin — all in
      // the mesh's local space, so the overlay moves with the part.
      const n = new THREE.Vector3(...f.normal).normalize();
      let u = new THREE.Vector3(...(f.u || [1, 0, 0])).normalize();
      // cross() mutates its receiver — clone, or u is destroyed and every
      // plane's width axis silently becomes u×n.
      if (u.clone().cross(n).lengthSq() < 1e-8) u.set(1, 0, 0).projectOnPlane(n).normalize();
      u = u.clone().sub(n.clone().multiplyScalar(u.dot(n))).normalize();
      const v = n.clone().cross(u);
      const [w, h] = f.size || [0.1, 0.1];
      const color = ROLE_COLORS[f.role] ?? 0xcccccc;
      const plane = new THREE.Mesh(
        new THREE.PlaneGeometry(w, h),
        new THREE.MeshBasicMaterial({
          color, transparent: true, opacity: 0.28,
          side: THREE.DoubleSide, depthWrite: false,
        })
      );
      plane.renderOrder = 9;
      const edges = new THREE.LineSegments(
        new THREE.EdgesGeometry(plane.geometry),
        new THREE.LineBasicMaterial({ color, transparent: true, opacity: 0.9 })
      );
      plane.add(edges);
      plane.applyMatrix4(new THREE.Matrix4().makeBasis(u, v, n)
        .setPosition(new THREE.Vector3(...f.origin)));
      group.add(plane);
      count++;
    }
    group.visible = showFeatures;
    obj.add(group);
    featureOverlays.push(group);
  });
  return count;
}

async function refreshPhotoCams() {
  let j;
  try {
    j = await (await fetch(photosUrl("/api/photos"))).json();
  } catch (e) {
    log("debug", `photo cams refresh failed: ${e.message}`);
    return;
  }
  for (const p of j.photos) {
    if (p.camera) buildPhotoCam(p);
  }
  // drop gizmos for photos that were deleted or lost their pose
  for (const [id, entry] of [...photoCamObjects]) {
    const p = j.photos.find((q) => q.id === id);
    if (!p || !p.camera) {
      photoCamRoot.remove(entry.cam);
      photoCamObjects.delete(id);
      log("debug", `photo cam #${id} removed`);
    }
  }
}

function buildPhotoCam(p) {
  const sig = JSON.stringify(p.camera);
  const existing = photoCamObjects.get(p.id);
  if (existing && existing.sig === sig) return;
  if (existing) photoCamRoot.remove(existing.cam);
  const { position, target, fov } = p.camera;
  // A real PerspectiveCamera as container: lookAt orients -Z at the
  // target, so the frustum lines and image plane just live in its space.
  const cam = new THREE.PerspectiveCamera(fov, 4 / 3, 0.05, 1.0);
  cam.position.set(...position);
  cam.lookAt(...target);
  cam.updateMatrixWorld(true);
  photoCamObjects.set(p.id, { cam, sig });
  photoCamRoot.add(cam);
  // aspect from the actual image; geometry is built once it loads
  const url = photosUrl(`/api/photos/${p.id}`);
  new THREE.TextureLoader().load(url, (tex) => {
    tex.colorSpace = THREE.SRGBColorSpace;
    const img = tex.image;
    addFrustumGeometry(cam, img.width / img.height, tex, p.id);
    log("debug", `photo cam #${p.id} rendered (aspect ${(img.width / img.height).toFixed(2)})`);
  }, undefined, () => log("warn", `photo cam #${p.id}: image failed to load`));
}

function addFrustumGeometry(cam, aspect, tex, id) {
  const d = 0.9; // frustum depth and image plane distance
  const h = 2 * d * Math.tan((cam.fov * Math.PI) / 360);
  const w = h * aspect;
  // rays to the frame corners + frame edges, in camera space (-Z forward)
  const corners = [[-w / 2, -h / 2], [-w / 2, h / 2], [w / 2, h / 2], [w / 2, -h / 2]];
  const pts = [];
  for (const [x, y] of corners) pts.push(0, 0, 0, x, y, -d);
  for (let i = 0; i < 4; i++) {
    const [x1, y1] = corners[i];
    const [x2, y2] = corners[(i + 1) % 4];
    pts.push(x1, y1, -d, x2, y2, -d);
  }
  const geo = new THREE.BufferGeometry();
  geo.setAttribute("position", new THREE.Float32BufferAttribute(pts, 3));
  cam.add(new THREE.LineSegments(geo, new THREE.LineBasicMaterial({
    color: 0x4da6ff, transparent: true, opacity: 0.9,
  })));
  // the photo itself at the frame; default plane normal +Z faces back
  // toward the camera origin, so the image reads correctly from behind
  // the camera; DoubleSide keeps it visible from the scene side too
  const plane = new THREE.Mesh(
    new THREE.PlaneGeometry(w, h),
    new THREE.MeshBasicMaterial({ map: tex, side: THREE.DoubleSide, transparent: true, opacity: 0.95 })
  );
  plane.position.set(0, 0, -d);
  plane.userData.photoId = id;
  cam.add(plane);
}

refreshPhotoCams();
refreshVideoBadge();

let root = null; // current loaded model
let liveEvents = null; // EventSource to scene-api /api/events (null = not live)
setStatus(`viewer ${VERSION} — open a GLB, or press Live to watch the MCP session`);

function setStatus(msg, isError = false) {
  statusEl.textContent = msg;
  statusEl.style.color = isError ? "#ff6b6b" : "#888";
  log(isError ? "error" : "info", msg);
}

function clearModel() {
  selectNode(null);
  if (root) scene.remove(root);
  root = null;
  infoEl.style.display = "none";
  const content = document.getElementById("tree-content");
  if (content) { content.innerHTML = ""; content.classList.add("empty"); content.textContent = "no scene loaded"; }
}

// Meshes stripped by external tools (e.g. manifold weld/decimate drop
// materials) get GLTFLoader's default material — fully metallic, which
// renders black with no environment map. Detect that signature (white,
// metalness 1, roughness 1, no map) and give them a neutral default.
function defaultMissingMaterials(root) {
  let fixed = 0;
  root.traverse((o) => {
    if (!o.isMesh) return;
    const mat = Array.isArray(o.material) ? o.material[0] : o.material;
    if (!mat) return;
    if (mat.isMeshStandardMaterial && !mat.map && mat.metalness === 1 &&
        mat.roughness === 1 && mat.color && mat.color.getHex() === 0xffffff) {
      o.material = new THREE.MeshStandardMaterial({ color: 0xbfb8ae, roughness: 0.9, metalness: 0 });
      fixed++;
    }
  });
  return fixed;
}

// "395b-south-st-dec-90340tri.glb" → "395b-south-st-dec · 90k faces";
// chained saves (…-159698tri-90340tri.glb) strip every -NNNtri segment
// and show the latest count. Names without one pass through unchanged.
function prettyModelName(name) {
  const base = name.replace(/\.glb$/i, "");
  const counts = [...base.matchAll(/-([0-9]+)tri(?=$|-)/g)].map((m) => Number(m[1]));
  if (!counts.length) return base;
  return `${base.replace(/-([0-9]+)tri(?=$|-)/g, "")} · ${fmtFaces(counts[counts.length - 1])} faces`;
}

function loadGlb(buffer, label) {
  lastGlb = { buffer, label };
  updateDownrezTitles();
  log("debug", `${label}: parsing ${buffer.byteLength} bytes`);
  new GLTFLoader().parse(buffer, "", (gltf) => {
    clearModel();
    featureOverlays.length = 0;
    root = gltf.scene;
    const fixed = defaultMissingMaterials(root);
    scene.add(root);
    // Apply entity visibility NOW, not only on tree refreshes: a model
    // finishing its (possibly long) download after the last tree
    // refresh would otherwise ignore its hidden state and always show.
    applyVisibility();
    buildTreePanel(root);
    const n = addLabels(root);
    const nf = addFeatureOverlays(root);
    frame(root);
    setStatus(`${label} — ${gltf.scene.children.length} root node(s)`);
    if (fixed) log("debug", `${label}: default-material ${fixed} mesh(es) with none`);
    if (n) log("debug", `${label}: rendered ${n} part label(s)`);
    if (nf) log("debug", `${label}: rendered ${nf} feature overlay(s)`);
  }, (err) => setStatus(`parse error: ${err}`, true));
}

// --- part labels (extras.part.label) -------------------------------------
// Diagram nodes carry short display text in part info. Rendered as a
// canvas-texture decal on the part's largest face (which for wall-style
// diagrams is the face toward the camera); thin parts (edges/bars) get a
// camera-facing sprite instead, since their largest face is unreadable.
// Text color chosen per entity: contrast against the part's own material
// color (from the GLB PBR material) — dark ink on light panels, bright
// yellow on dark ones.
function textColorFor(mesh) {
  const mat = Array.isArray(mesh.material) ? mesh.material[0] : mesh.material;
  const c = mat && mat.color;
  if (!c) return "#ffd94f";
  const lum = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
  return lum > 0.45 ? "#20242a" : "#ffd94f";
}

function labelTexture(text, aspect, color) {
  const cw = 512;
  const ch = Math.max(64, Math.round(cw / aspect));
  const canvas = document.createElement("canvas");
  canvas.width = cw;
  canvas.height = ch;
  const ctx = canvas.getContext("2d");
  let fs = ch * 0.62;
  ctx.font = `${fs}px system-ui, sans-serif`;
  while (ctx.measureText(text).width > cw * 0.92 && fs > 8) {
    fs -= 2;
    ctx.font = `${fs}px system-ui, sans-serif`;
  }
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.shadowColor = "rgba(0,0,0,0.95)";
  ctx.shadowBlur = 8;
  ctx.fillStyle = color;
  ctx.fillText(text, cw / 2, ch / 2);
  ctx.shadowBlur = 3;
  ctx.fillText(text, cw / 2, ch / 2);
  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  tex.anisotropy = 4;
  return tex;
}

function addLabels(model) {
  model.updateMatrixWorld(true);
  let count = 0;
  model.traverse((obj) => {
    if (!obj.isMesh) return;
    const text = obj.userData?.part?.label;
    if (!text) return;
    const geo = obj.geometry;
    if (!geo.boundingBox) geo.computeBoundingBox();
    const size = geo.boundingBox.getSize(new THREE.Vector3());
    const center = geo.boundingBox.getCenter(new THREE.Vector3());
    const dims = [size.x, size.y, size.z];
    const sorted = [...dims].sort((a, b) => b - a);
    const faceW = sorted[0], faceH = Math.max(sorted[1], 1e-4);
    const minAxis = dims.indexOf(Math.min(...dims));
    const thin = faceW / faceH > 6;
    if (thin) {
      // thin bar (edge/arrow): label plane centered on the bar, oriented
      // WORLD-aligned (facing +Z, up +Y) by cancelling the parent's
      // rotation — no camera-facing billboards. Width capped so a long
      // edge doesn't get a bar-length-sized label.
      const tex = labelTexture(text, 10, textColorFor(obj));
      const w = Math.min(faceW * 0.8, 2.5);
      const h = Math.max(w / 10, 0.12);
      const mat = new THREE.MeshBasicMaterial({ map: tex, transparent: true, depthWrite: false });
      const plane = new THREE.Mesh(new THREE.PlaneGeometry(w, h), mat);
      plane.renderOrder = 10;
      plane.position.copy(center);
      plane.position.z += size.z / 2 + Math.max(w, h) * 0.01;
      plane.quaternion.copy(obj.getWorldQuaternion(new THREE.Quaternion()).invert());
      obj.add(plane);
    } else {
      const tex = labelTexture(text, faceW / faceH, textColorFor(obj));
      // decal on the largest face (smallest-dimension axis, positive side)
      const mat = new THREE.MeshBasicMaterial({ map: tex, transparent: true, depthWrite: false });
      const plane = new THREE.Mesh(new THREE.PlaneGeometry(faceW * 0.94, faceH * 0.94), mat);
      plane.renderOrder = 10;
      const off = dims[minAxis] / 2 + Math.max(faceW, faceH) * 0.004;
      plane.position.copy(center);
      if (minAxis === 0) { plane.rotation.y = Math.PI / 2; plane.position.x += off; }
      else if (minAxis === 1) { plane.rotation.x = -Math.PI / 2; plane.position.y += off; }
      else { plane.position.z += off; }
      obj.add(plane);
    }
    count++;
  });
  return count;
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

// --- downrez: halve the current model's triangles (client-side) -----------
// Uses the official meshoptimizer WASM simplifier (same engine as
// manifold's sv_stage_decimate_meshopt). Only index accessors are
// rewritten — positions, UVs, materials and textures are untouched — so
// the decimated model keeps its texture mapping. View only: the result
// replaces the on-screen model but is not persisted to the server.
let lastGlb = null; // { buffer, label } — set by loadGlb
let lastDown = null; // { buffer, label, tris } — set when downrez succeeds

function parseGlb(buffer) {
  const dv = new DataView(buffer);
  if (dv.getUint32(0, true) !== 0x46546c67) throw new Error("not a GLB");
  const total = dv.getUint32(8, true);
  let off = 12, json = null, bin = new Uint8Array(0);
  while (off < total) {
    const len = dv.getUint32(off, true), type = dv.getUint32(off + 4, true);
    if (type === 0x4e4f534a) json = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, off + 8, len)));
    else if (type === 0x004e4942) bin = new Uint8Array(buffer.slice(off + 8, off + 8 + len));
    off += 8 + len;
  }
  if (!json) throw new Error("GLB without JSON chunk");
  return { json, bin };
}

function readAccessor(json, bin, idx) {
  const a = json.accessors[idx];
  if (a.bufferView == null) throw new Error(`accessor ${idx} has no bufferView`);
  const v = json.bufferViews[a.bufferView];
  const ncomp = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 }[a.type];
  const size = { 5126: 4, 5125: 4, 5123: 2, 5122: 2, 5121: 1 }[a.componentType];
  const Ctor = { 5126: Float32Array, 5125: Uint32Array, 5123: Uint16Array, 5122: Int16Array, 5121: Uint8Array }[a.componentType];
  const base = v.byteOffset + (a.byteOffset || 0);
  const bytes = a.count * ncomp * size;
  const stride = v.byteStride || ncomp * size;
  const span = stride === ncomp * size ? bytes : (a.count - 1) * stride + ncomp * size;
  const src = bin.slice(base, base + span);
  if (stride === ncomp * size) return new Ctor(src.buffer, 0, a.count * ncomp);
  // strided accessor: de-interleave
  const out = new Ctor(a.count * ncomp);
  const dv = new DataView(src.buffer);
  for (let i = 0; i < a.count; i++) {
    for (let c = 0; c < ncomp; c++) {
      const o = i * stride + c * size;
      out[i * ncomp + c] =
        a.componentType === 5126 ? dv.getFloat32(o, true) :
        a.componentType === 5125 ? dv.getUint32(o, true) :
        a.componentType === 5123 ? dv.getUint16(o, true) :
        dv.getInt16(o, true);
    }
  }
  return out;
}

function buildGlb(json, bin) {
  json.buffers[0].byteLength = bin.byteLength;
  const enc = new TextEncoder();
  let j = enc.encode(JSON.stringify(json));
  if (j.length % 4) { const p = new Uint8Array(j.length + 4 - (j.length % 4)); p.set(j); p.fill(32, j.length); j = p; }
  let b = bin;
  if (b.length % 4) { const p = new Uint8Array(b.length + 4 - (b.length % 4)); p.set(b); p.fill(0, b.length); b = p; }
  const out = new Uint8Array(12 + 8 + j.length + 8 + b.length);
  const dv = new DataView(out.buffer);
  dv.setUint32(0, 0x46546c67, true);
  dv.setUint32(4, 2, true);
  dv.setUint32(8, out.length, true);
  dv.setUint32(12, j.length, true);
  out.set([0x4a, 0x53, 0x4f, 0x4e], 16); // "JSON"
  out.set(j, 20);
  const bo = 20 + j.length;
  dv.setUint32(bo, b.length, true);
  out.set([0x42, 0x49, 0x4e, 0x00], bo + 4); // "BIN\0"
  out.set(b, bo + 8);
  return out.buffer;
}

// Human-readable face count: 1234567 → "1.2M", 45678 → "46k".
function fmtFaces(n) {
  n = Math.round(n);
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 1e4) return `${Math.round(n / 1e3)}k`;
  return n.toLocaleString();
}

// Triangle count from the GLB JSON chunk only (no bin copy).
function countTris(buffer) {
  try {
    const dv = new DataView(buffer);
    if (dv.getUint32(0, true) !== 0x46546c67) return null;
    const total = dv.getUint32(8, true);
    let off = 12, json = null;
    while (off < total) {
      const len = dv.getUint32(off, true), type = dv.getUint32(off + 4, true);
      if (type === 0x4e4f534a) { json = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, off + 8, len))); break; }
      off += 8 + len;
    }
    if (!json) return null;
    let tris = 0;
    for (const mesh of json.meshes || []) {
      for (const prim of mesh.primitives || []) {
        if (prim.indices != null) tris += Math.floor((json.accessors[prim.indices].count || 0) / 3);
      }
    }
    return tris;
  } catch { return null; }
}

// Tooltips project the target face count for each fraction from the
// currently loaded model. Projection only — open-boundary meshes can
// stop early (the error cap), as on the 100k-tri v3 model.
function updateDownrezTitles() {
  const tris = lastGlb && countTris(lastGlb.buffer);
  for (const btn of document.querySelectorAll("button.downrez")) {
    const frac = Number(btn.dataset.frac);
    btn.title = !tris
      ? `Decimate to 1/${frac} of the current triangles (no model loaded)`
      : `Decimate to 1/${frac}: ≈ ${fmtFaces(tris / frac)} faces (from ${fmtFaces(tris)}). Projection only — may stop early on open meshes.`;
  }
}

const downrezButtons = document.querySelectorAll("button.downrez");
for (const btn of downrezButtons) {
  btn.onclick = async () => {
  if (!lastGlb) { setStatus("downrez: no model loaded", true); return; }
  const frac = Number(btn.dataset.frac);
  for (const b of downrezButtons) b.disabled = true;
  try {
    setStatus("downrez: loading meshopt simplifier…");
    const { MeshoptSimplifier } = await import("./vendor/meshopt_simplifier.module.js");
    await MeshoptSimplifier.ready;
    MeshoptSimplifier.useExperimentalFeatures = true;
    const { json, bin } = parseGlb(lastGlb.buffer);
    const pad = (n) => (4 - (n % 4)) % 4;
    const parts = [];
    let appendLen = bin.length;
    let touched = 0, before = 0, after = 0;
    for (const mesh of json.meshes || []) {
      for (const prim of mesh.primitives) {
        if (prim.indices == null) continue;
        const acc = json.accessors[prim.indices];
        if (acc.count < 600) continue; // already tiny
        const indices = readAccessor(json, bin, prim.indices);
        const idx32 = indices instanceof Uint32Array ? indices : new Uint32Array(indices);
        const pos = readAccessor(json, bin, prim.attributes.POSITION);
        const target = 3 * Math.floor(idx32.length / (2 * frac)); // 1/frac of the triangles
        let out;
        if (prim.attributes.TEXCOORD_0 != null) {
          const uv = readAccessor(json, bin, prim.attributes.TEXCOORD_0);
          [out] = MeshoptSimplifier.simplifyWithAttributes(idx32, pos, 3, uv, 2, [1, 1], null, target, 1.0);
        } else {
          [out] = MeshoptSimplifier.simplify(idx32, pos, 3, target, 1.0);
        }
        before += acc.count;
        after += out.length;
        const off = appendLen;
        const padBytes = pad(appendLen);
        if (padBytes) parts.push(new Uint8Array(padBytes));
        parts.push(new Uint8Array(out.buffer, out.byteOffset, out.byteLength));
        appendLen += padBytes + out.byteLength;
        json.bufferViews.push({ buffer: 0, byteOffset: off, byteLength: out.byteLength });
        json.accessors[prim.indices] = {
          componentType: 5125, count: out.length, type: "SCALAR",
          bufferView: json.bufferViews.length - 1,
        };
        touched++;
      }
    }
    if (!touched) throw new Error("no decimatable primitives");
    const tris = after / 3;
    const newBin = new Uint8Array(appendLen);
    newBin.set(bin, 0);
    let o = bin.length;
    for (const p of parts) { newBin.set(p, o); o += p.length; }
    const outBuf = buildGlb(json, newBin);
    log("info", `downrez: ${before} → ${after} indices across ${touched} primitive(s)`);
    const label = `${lastGlb.label} ⤓${btn.dataset.suffix}`;
    lastDown = { buffer: outBuf, label, tris };
    document.getElementById("btn-save-downrez").style.display = "";
    setStatus(`downrezzed to ${Math.round(tris).toLocaleString()} triangles — use save to keep it`);
    loadGlb(outBuf, label);
  } catch (e) {
    setStatus(`downrez failed: ${e.message}`, true);
  } finally {
    for (const b of downrezButtons) b.disabled = false;
  }
  };
}

document.getElementById("btn-save-downrez").onclick = async () => {
  if (!lastDown) return;
  const btn = document.getElementById("btn-save-downrez");
  btn.disabled = true;
  try {
    const base = lastDown.label.replace(/ ⤓\S*/g, "").replace(/\.glb$/i, "");
    const name = `${base}-${Math.round(lastDown.tris)}tri.glb`;
    const r = await fetch(
      `${baseUrl()}/api/save-glb?name=${encodeURIComponent(name)}&tris=${Math.round(lastDown.tris)}`,
      { method: "POST", body: lastDown.buffer }
    );
    if (!r.ok) throw new Error(`${r.status} ${(await r.text()).slice(0, 120)}`);
    const saved = await r.json();
    log("info", `saved ${saved.path} — ${Math.round(lastDown.tris).toLocaleString()} triangles`);
    setStatus(`saved ${saved.path}`);
    loadGlb(lastDown.buffer, name);
  } catch (e) {
    setStatus(`save failed: ${e.message}`, true);
  } finally {
    btn.disabled = false;
  }
};

// --- inputs ---------------------------------------------------------------

document.getElementById("file").addEventListener("change", async (e) => {
  const file = e.target.files[0];
  if (!file) return;
  loadGlb(await file.arrayBuffer(), file.name);
});

const liveUrl = () => new URL("/api/scene.glb", baseUrl()).href;

// --- annotations (transient overlay boxes from tools) ---------------------
// Tools (e.g. wall-scan visualization) POST box lists to
// /api/annotations; scene-api bumps the annotation_rev and every viewer
// re-fetches and redraws. Rendered as yellow-style wireframe boxes.
let annotationGroup = null;

let annotationsQueued = false;
let annotationsLastRefresh = 0;

async function refreshAnnotations() {
  // Scans can post ~60 updates/s; rebuild at most ~3x/s and coalesce.
  const now = performance.now();
  if (now - annotationsLastRefresh < 300) {
    if (!annotationsQueued) {
      annotationsQueued = true;
      setTimeout(() => { annotationsQueued = false; refreshAnnotations(); }, 300);
    }
    return;
  }
  annotationsLastRefresh = performance.now();
  try {
    const res = await fetch(`${baseUrl()}/api/annotations`);
    if (!res.ok) return;
    const list = await res.json();
    if (annotationGroup) {
      scene.remove(annotationGroup);
      for (const child of annotationGroup.children) {
        child.geometry.dispose();
        child.material.dispose();
      }
      annotationGroup = null;
    }
    if (!list.length) return;
    // Merge boxes into ONE LineSegments per color (a 0.1 m voxel scan
    // produces tens of thousands of boxes; per-box objects would be
    // tens of thousands of draw calls).
    const pattern = new THREE.EdgesGeometry(new THREE.BoxGeometry(1, 1, 1)).attributes.position.array;
    const byColor = new Map();
    for (const a of list) {
      const key = a.color || "#ffd94f";
      if (!byColor.has(key)) byColor.set(key, []);
      byColor.get(key).push(a);
    }
    annotationGroup = new THREE.Group();
    for (const [color, items] of byColor) {
      const positions = new Float32Array(items.length * pattern.length);
      for (let i = 0; i < items.length; i++) {
        const a = items[i];
        const base = i * pattern.length;
        for (let v = 0; v < pattern.length; v += 3) {
          positions[base + v] = pattern[v] * a.size[0] + a.center[0];
          positions[base + v + 1] = pattern[v + 1] * a.size[1] + a.center[1];
          positions[base + v + 2] = pattern[v + 2] * a.size[2] + a.center[2];
        }
      }
      const geo = new THREE.BufferGeometry();
      geo.setAttribute("position", new THREE.BufferAttribute(positions, 3));
      annotationGroup.add(new THREE.LineSegments(
        geo,
        new THREE.LineBasicMaterial({ color, transparent: true, opacity: 0.9 })
      ));
    }
    scene.add(annotationGroup);
    // Respect entity visibility: a hidden scan's overlay stays hidden
    // even after a re-fetch recreates the group.
    const overlaySuppressed = currentOverlayScanId && hiddenScanIds.has(currentOverlayScanId);
    annotationGroup.visible = !overlaySuppressed;
    if (overlaySuppressed) {
      log("info", `overlay suppressed: scan #${currentOverlayScanId} visibility is off (click the scan to show it)`);
    }
    log("debug", `annotations: ${list.length} box(es) in ${byColor.size} batch(es)`);
  } catch (e) {
    log("debug", `annotations refresh failed: ${e}`);
  }
}

function connectLive() {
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
  liveEvents.addEventListener("photos", (ev) => {
    log("info", `SSE photos (rev ${ev.data}) → refreshing photo overlays`);
    refreshPhotoBadge();
    refreshPhotoCams();
    showDebug();
  });
  liveEvents.addEventListener("videos", (ev) => {
    log("info", `SSE videos (rev ${ev.data}) → refreshing video list`);
    refreshVideoBadge();
    showVids();
  });
  liveEvents.addEventListener("annotations", (ev) => {
    refreshAnnotations();
  });
  liveEvents.onerror = (ev) => {
    // EventSource reconnects by itself while readyState is CONNECTING;
    // if it gave up entirely (CLOSED), retry on our own after a pause.
    if (liveEvents.readyState === EventSource.CLOSED) {
      log("error", "SSE closed — reconnecting in 2s");
      setStatus("live connection lost — reconnecting…", true);
      setTimeout(connectLive, 2000);
    } else {
      log("debug", `SSE error (readyState ${liveEvents.readyState}), auto-reconnect pending`);
    }
  };
}

// Live by default: connect on startup (scene-api must be running; the
// auto-reconnect handles it coming up later). Open Model and Projects
// remain available for offline viewing.
connectLive();
refreshPhotoCams();
// Restore the last project/model the user was viewing; fall back to the
// live scene if nothing is stored or it no longer loads.
(function restoreLastModel() {
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem("viewer_last_model") || "null"); } catch { }
  if (saved && saved.url) {
    const target = new URL(saved.url, location.href).href;
    fetch(target, { method: "HEAD" })
      .then((r) => {
        if (r.ok) fetchGlb(target, saved.label || saved.url);
        else fetchGlb(liveUrl(), "live scene");
      })
      .catch(() => fetchGlb(liveUrl(), "live scene"));
  } else {
    fetchGlb(liveUrl(), "live scene");
  }
})();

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
  const videos = files.filter((f) => f.type.startsWith("video/"));
  if (videos.length) uploadVideos(videos);
});

// click → select node in the tree + show node name + extras (scene_id, part)
const ray = new THREE.Raycaster();
const pointer = new THREE.Vector2();
renderer.domElement.addEventListener("pointerdown", (e) => {
  pointer.set((e.clientX / innerWidth) * 2 - 1, -(e.clientY / innerHeight) * 2 + 1);
  ray.setFromCamera(pointer, camera);
  const hit = ray.intersectObjects(root ? [root] : [], true)[0];
  if (!hit) { infoEl.style.display = "none"; selectNode(null); lastHit = null; return; }
  selectNode(hit.object);
  if (hit.point) {
    // World-space point and normal for wall seeding (raw GLB axes: the
    // viewer applies no transform to the model root).
    const nrm = hit.face
      ? hit.face.normal.clone().applyMatrix3(new THREE.Matrix3().getNormalMatrix(hit.object.matrixWorld)).normalize()
      : null;
    lastHit = {
      point: [hit.point.x, hit.point.y, hit.point.z],
      normal: nrm ? [nrm.x, nrm.y, nrm.z] : [0, 0, 0],
    };
  }
  showNodeInfo(hit.object);
});

function showNodeInfo(obj) {
  // walk up to the first node carrying extras (GLTFLoader puts glTF
  // node extras into userData)
  for (let n = obj; n; n = n.parent) {
    const u = n.userData || {};
    if (u.scene_id !== undefined || u.part) {
      infoEl.innerHTML =
        `<b>${n.name || "(unnamed)"}</b>` +
        (u.scene_id !== undefined ? `<br>scene_id: ${u.scene_id}` : "") +
        (u.part ? `<br>part: ${u.part.part_id}` +
          (u.part.label ? `<br>label: ${u.part.label}` : "") +
          (u.part.notes ? `<br><span style="color:#999">${u.part.notes}</span>` : "") +
          (u.part.features?.length
            ? `<br><span style="color:#999">features: ${u.part.features.map((f) => `${f.id} (${f.role})`).join(", ")}</span>`
            : "") : "");
      infoEl.style.display = "block";
      addSeedButton();
      return;
    }
  }
  infoEl.innerHTML = `<b>${obj.name || "(unnamed)"}</b><br><span style="color:#999">no extras</span>`;
  infoEl.style.display = "block";
  addSeedButton();
}

addEventListener("resize", () => {
  camera.aspect = innerWidth / innerHeight;
  camera.updateProjectionMatrix();
  renderer.setSize(innerWidth, innerHeight);
});

renderer.setAnimationLoop(() => {
  controls.update();
  renderer.render(scene, camera);
});
