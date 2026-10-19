import { mount } from 'svelte'
import App from './App.svelte'
import { installLogRelay } from './lib/logrelay.js'

// Console + window errors relay to scene-api /api/log so the agent can
// read viewer2's logs via get_viewer_logs.
installLogRelay()

const app = mount(App, {
  target: document.getElementById('app'),
})

export default app
