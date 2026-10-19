// End-to-end test: modal transform editing in viewer2.
// Loads /work/transform-test.glb, selects the house by clicking it,
// runs a modal R (rotate, Y-constrained) drag, confirms, and checks
// that scene-api wrote the file back to disk.
import { chromium } from 'playwright';
import { execSync } from 'node:child_process';

const BASE = 'http://127.0.0.1:8789';
const FILE = '/mnt/data/projects/explorations/nursery/scene-mcp/work/transform-test.glb';

const mtime = () => execSync(`stat -c %Y ${FILE}`).toString().trim();
const before = mtime();

const browser = await chromium.launch({
  executablePath: '/usr/bin/chromium-browser',
  args: ['--no-sandbox', '--disable-gpu', '--enable-unsafe-swiftshader'],
});
const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
const errors = [];
page.on('pageerror', (e) => errors.push('pageerror: ' + e.message));
page.on('console', (m) => { if (m.type() === 'error') errors.push('console: ' + m.text()); });

await page.goto(BASE + '/viewer2/');
await page.waitForFunction(() =>
  document.querySelector('aside.panel')?.textContent.includes('Projects'));

// load the test model via the Projects list (model rows are divs)
await page.evaluate(() => {
  const row = [...document.querySelectorAll('.row.p-model')]
    .find((r) => r.textContent.includes('transform-test'));
  if (row) row.click();
});
// wait until transform-test.glb is actually loaded: a Group containing
// the house/landscape nodes must appear in the scene
await page.waitForFunction(
  () => {
    const v = window.__viewer;
    if (!v) return false;
    let ok = false;
    v.scene.traverse((o) => {
      if (o.name === 'landscape' || o.name === 'house') ok = true;
    });
    return ok;
  },
  null,
  { timeout: 20000 }
);
await page.waitForTimeout(1500);

// select the house: click the canvas near the centre (camera frames the model)
const canvas = page.locator('canvas');
const box = await canvas.boundingBox();
await page.mouse.click(box.x + box.width / 2 + 20, box.y + box.height / 2 + 10);
await page.waitForTimeout(400);

const sel = await page.evaluate(() => {
  const hudVisible = !!document.querySelector('.hud');
  return { hudVisible };
});
const selection = await page.evaluate(() => {
  // peek at selection through the info card, if any
  return document.querySelector('.viewport')?.textContent.slice(0, 0) ?? '';
});
console.log('after click: hud=' + sel.hudVisible);

// start modal rotate, constrain to Y, drag
await page.keyboard.press('r');
await page.waitForTimeout(200);
const hud1 = await page.evaluate(() => document.querySelector('.hud')?.textContent ?? null);
console.log('hud after R: ' + hud1);

await page.keyboard.press('y');
await page.waitForTimeout(200);
const hud2 = await page.evaluate(() => document.querySelector('.hud')?.textContent ?? null);
console.log('hud after Y: ' + hud2);

// drag left across the node centre => positive rotation around +Y (screen)
await page.mouse.move(box.x + box.width / 2 + 40, box.y + box.height / 2);
for (let i = 0; i < 12; i++) {
  await page.mouse.move(box.x + box.width / 2 + 40 - i * 6, box.y + box.height / 2 - i * 4);
  await page.waitForTimeout(30);
}
await page.waitForTimeout(200);
const hud3 = await page.evaluate(() => document.querySelector('.hud')?.textContent ?? null);
console.log('hud during drag: ' + hud3);

await page.mouse.down();
await page.mouse.up();
await page.waitForTimeout(300);
const hud4 = await page.evaluate(() => document.querySelector('.hud')?.textContent ?? null);
console.log('hud after confirm: ' + hud4);
const modalState = await page.evaluate(() => ({ active: window.__viewer?.modal?.active }));
console.log('modal active after confirm: ' + JSON.stringify(modalState));
// wait for POST round-trip + SSE reload
await page.waitForTimeout(5000);

const after = mtime();
console.log('file mtime changed: ' + (before !== after ? 'YES' : 'no'));
console.log('errors: ' + (errors.length ? JSON.stringify(errors) : 'none'));

// rotation persisted? parse the GLB json chunk for the house node
const glb = (await import('node:fs/promises')).readFile(FILE);
const buf = await glb;
const jsonLen = buf.readUInt32LE(12);
const json = JSON.parse(buf.slice(20, 20 + jsonLen).toString());
const houseNode = json.nodes.find((n) => n.name === 'house');
console.log('house rotation in file: ' + JSON.stringify(houseNode?.rotation));

await page.screenshot({ path: '../tmp/viewer2-screenshots/modal-rotate-result.png' });

// cleanup: reset the landscape rotation so the test is idempotent
await fetch('http://127.0.0.1:8789/api/transform', {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({ url: '/work/transform-test.glb', scene_id: 2,
    transform: { translation: [0, 0, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] } })
});
await browser.close();
