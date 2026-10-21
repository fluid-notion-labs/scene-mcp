import { chromium } from 'playwright';
const browser = await chromium.launch({ executablePath: '/usr/bin/chromium-browser',
  args: ['--no-sandbox', '--disable-gpu', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
await page.goto('http://127.0.0.1:8818/viewer2/');
await page.evaluate(() => {
  localStorage.setItem('viewer2.settings', JSON.stringify({
    lastModel: { url: '/work/395b-south-st/395b-south-st-meshy-dec.glb', label: '395b' }
  }));
});
await page.reload();
await page.waitForTimeout(9000);
console.log('loaded, viewer:', await page.evaluate(() => typeof window.__viewer));
await page.evaluate(() => {
  const { camera, controls } = window.__viewer;
  camera.position.set(8, 8, 0);
  controls.target.set(-1, -1, -14);
  controls.update();
});
await page.waitForTimeout(1500);
await page.screenshot({ path: 'tmp/recipe-sheds-site.png', timeout: 60000 });
console.log('shot 1 done');
await page.evaluate(() => {
  const { camera, controls } = window.__viewer;
  camera.position.set(2, 2, -8);
  controls.target.set(-2, -0.5, -14);
  controls.update();
});
await page.waitForTimeout(1500);
await page.screenshot({ path: 'tmp/recipe-sheds-close.png', timeout: 60000 });
console.log('shot 2 done');
await browser.close();
