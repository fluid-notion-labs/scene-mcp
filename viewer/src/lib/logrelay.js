// Remote log relay for the viewer: console output and window errors are
// batched and POSTed to scene-api (/api/log) every 500 ms. scene-mcp
// polls them, so the agent reads the viewer's console through
// get_viewer_logs — same contract as the old web viewer's relay
// ({entries: [{ts_ms, level, message}]}). Failures are silent
// (console.debug only — never re-enter the hooks, that would loop).

const LEVELS = { error: 0, warn: 1, info: 2, debug: 3 };
const queue = [];
let timer = null;

function enqueue(level, message) {
  if (!(level in LEVELS)) level = 'info';
  queue.push({ ts_ms: Date.now(), level, message: String(message) });
  if (!timer) timer = setTimeout(flush, 500);
}

function flush() {
  timer = null;
  if (!queue.length) return;
  const batch = queue.splice(0);
  fetch(`/api/log`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ entries: batch }),
  }).catch((e) => console.debug(`[logrelay] flush failed: ${e?.message ?? e}`));
}

export function installLogRelay() {
  if (typeof window === 'undefined') return;

  const orig = {};
  for (const level of ['log', 'info', 'warn', 'error']) {
    orig[level] = console[level].bind(console);
    console[level] = (...args) => {
      orig[level](...args);
      const mapped = level === 'log' ? 'info' : level;
      enqueue(mapped, args.map((a) => (typeof a === 'string' ? a : JSON.stringify(a) ?? String(a))).join(' '));
    };
  }

  window.addEventListener('error', (ev) => {
    enqueue('error', `window.onerror: ${ev.message} @ ${ev.filename}:${ev.lineno}:${ev.colno}`);
  });
  window.addEventListener('unhandledrejection', (ev) => {
    enqueue('error', `unhandled rejection: ${ev.reason?.message ?? ev.reason}`);
  });
}
