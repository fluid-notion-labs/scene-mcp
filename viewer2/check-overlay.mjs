import { chromium } from 'playwright';
const browser = await chromium.launch({ executablePath: '/usr/bin/chromium-browser',
  args: ['--no-sandbox', '--disable-gpu', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
page.on('pageerror', e => console.log('[pageerror]', e.message));
await page.goto('http://127.0.0.1:8789/viewer2/');
await page.evaluate(() => {
  localStorage.setItem('viewer2.settings', JSON.stringify({
    lastModel: { url: '/work/395b-south-st/395b-south-st-meshy-dec.glb', label: '395b' }
  }));
});
await page.reload();
await page.waitForTimeout(9000);
// angled ground-level-ish view from the southeast
await page.evaluate(() => {
  const { camera, controls } = window.__viewer;
  camera.position.set(25, 22, -30);
  controls.target.set(-2, 0, 0);
  controls.update();
});
await page.waitForTimeout(1500);
await page.screenshot({ path: '/tmp/drape-check.png' });
await browser.close();
console.log('done');
