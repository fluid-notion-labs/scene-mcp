import { chromium } from 'playwright';
const browser = await chromium.launch({ executablePath: '/usr/bin/chromium-browser',
  args: ['--no-sandbox', '--disable-gpu', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
const errors = [];
page.on('pageerror', e => errors.push('pageerror: ' + e.message));
page.on('console', m => { if (m.type() === 'error') errors.push('console: ' + m.text()); });
page.on('requestfailed', r => errors.push('reqfail: ' + r.url() + ' ' + (r.failure()?.errorText || '')));
await page.goto('http://127.0.0.1:8790/viewer2/');
await page.waitForTimeout(8000);
const state = await page.evaluate(() => {
  const s = JSON.parse(localStorage.getItem('viewer2.settings') || '{}');
  const v = window.__viewer;
  return { lastModel: s.lastModel,
    sceneChildren: v?.scene?.children?.length,
    rendererSize: v?.renderer ? [v.renderer.domElement.width, v.renderer.domElement.height] : null,
    camPos: v?.camera ? v.camera.position.toArray() : null };
});
console.log('state:', JSON.stringify(state));
console.log(errors.length ? errors.join('\n') : 'no errors');
await browser.close();
