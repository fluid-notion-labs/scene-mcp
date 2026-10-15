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
    selection: null,
    settings: persisted('viewer2.settings', {
      ambient: 0.6,
      directional: true,
      overviewOpen: true,
    }),
  });
  return app;
}

export const app = initApp();

export function loadModelUrl(url) {
  app.model.url = url;
  app.model.rev += 1;
  app.model.error = null;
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

export function connectEvents() {
  if (typeof EventSource === 'undefined') return () => {};

  const url = apiUrl('/events');
  let es = new EventSource(url);
  app.connection = 'connecting';

  function onOpen() {
    app.connection = 'open';
  }

  function onMessage(ev) {
    app.lastEvent = { type: ev.event || 'message', data: ev.data, ts: Date.now() };
    if (ev.lastEventId) {
      // EventSource may include lastEventId; not used currently.
    }
    if (ev.type === 'changed') {
      if (app.model.url === '/api/scene.glb') {
        reloadModel();
      }
    }
  }

  function onError() {
    app.connection = 'error';
  }

  // Some runtimes only fire `onopen`/`onerror` properties; use both.
  es.onopen = onOpen;
  es.onerror = onError;

  es.addEventListener('changed', onMessage);
  es.addEventListener('photos', onMessage);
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
