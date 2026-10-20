import { svelte } from '@sveltejs/vite-plugin-svelte'
import { defineConfig } from 'vite'

// https://vite.dev/config/
export default defineConfig({
  base: './',
  plugins: [svelte()],
  // Dev server with HMR: `npm run dev` (default http://localhost:5173).
  // Proxy /api (incl. SSE /api/events) to the running scene-api so the
  // viewer's same-origin relative fetches work unchanged during dev.
  server: {
    proxy: {
      '/api': {
        target: 'http://localhost:8790',
        changeOrigin: false,
        // don't buffer SSE
        configure: (proxy) => proxy.on('proxyRes', (proxyRes) => {
          if (proxyRes.headers['content-type']?.includes('text/event-stream')) {
            proxyRes.headers['x-accel-buffering'] = 'no';
          }
        }),
      },
    },
  },
})
