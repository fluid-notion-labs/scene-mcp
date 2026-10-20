import { chromium } from 'playwright';
const browser = await chromium.launch({ executablePath: '/usr/bin/chromium-browser',
  args: ['--no-sandbox', '--disable-gpu', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
await page.goto('http://127.0.0.1:8789/viewer2/');
await page.evaluate(() => {
  localStorage.setItem('viewer2.settings', JSON.stringify({
    lastModel: { url: '/work/395b-south-st/395b-south-st-meshy-dec.glb', label: '395b' }
  }));
});
await page.reload();
await page.waitForTimeout(9000);
await page.evaluate(() => {
  const { camera, controls } = window.__viewer;
  camera.position.set(2, 6, -22);
  controls.target.set(-2.1, 0.5, -13.9);
  controls.update();
});
await page.waitForTimeout(1500);
await page.screenshot({ path: '/tmp/shed3-a.png' });
await page.evaluate(() => {
  const { camera, controls } = window.__viewer;
  camera.position.set(-9, 5, -8);
  controls.target.set(-2.1, 0.5, -13.9);
  controls.update();
});
await page.waitForTimeout(1200);
await page.screenshot({ path: '/tmp/shed3-b.png' });
await browser.close();
console.log('done');
