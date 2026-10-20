import { chromium } from 'playwright';
const API = 'http://127.0.0.1:8789';
const browser = await chromium.launch({ executablePath: '/usr/bin/chromium-browser', args: ['--no-sandbox','--disable-gpu','--enable-unsafe-swiftshader'] });
const page = await browser.newPage();
page.on('pageerror', e => console.log('PAGEERROR:', e.message));
await page.goto(API + '/viewer2/');
await page.waitForFunction(() => window.__viewer?.camera);
await page.waitForTimeout(2500);

// navigate to the test file
await page.locator('input[type="text"]').first().fill('/work/transform-test.glb');
await page.locator('input[type="text"]').first().dispatchEvent('change');
await page.waitForTimeout(4500);

// seed: exactly one test boundary
const seed = [{ id: 'lot-1', label: 'Front lot', points: [[-8,-6],[8,-6],[8,6],[-8,6]] }];
await fetch(API + '/api/boundaries?url=/work/transform-test.glb', { method: 'PUT',
  headers: {'Content-Type':'application/json'}, body: JSON.stringify({ boundaries: seed }) });
await page.waitForTimeout(4000); // SSE reload + refetch

// top-down camera so world->screen mapping is simple and all clicks land on canvas
await page.evaluate(() => {
  const v = window.__viewer;
  v.camera.position.set(0, 70, 0.01);
  v.controls.target.set(0, 0, 0);
  v.controls.update();
});
await page.waitForTimeout(300);

const screenOf = (x, z) => page.evaluate(([x, z]) => {
  const p = new (window.__THREE.Vector3)(x, 0, z).project(window.__viewer.camera);
  const c = document.querySelector('canvas').getBoundingClientRect();
  return { x: c.left + ((p.x + 1) / 2) * c.width, y: c.top + ((1 - p.y) / 2) * c.height,
           inCanvas: true };
}, [x, z]);
const count = () => page.evaluate(() => {
  let lines = 0, segs = 0, sprites = 0;
  window.__viewer.scene.traverse(o => {
    if (o.type === 'LineSegments') segs++;
    else if (o.type === 'Line') lines++;
    else if (o.type === 'Sprite') sprites++;
  });
  return { lines, segs, sprites };
});
console.log('rendered after load:', JSON.stringify(await count())); // expect 1 loop + 1 sprite

// visibility toggle via the panel checkbox
const showBox = page.locator('label.row:has-text("show") input').first();
await showBox.uncheck(); await page.waitForTimeout(300);
console.log('after hide:', JSON.stringify(await count()));
await showBox.check(); await page.waitForTimeout(300);
console.log('after re-show:', JSON.stringify(await count()));

// draw a triangle-ish boundary
await page.getByRole('button', { name: /draw boundary/ }).click();
await page.waitForTimeout(300);
for (const [x, z] of [[-14, -10], [14, -10], [0, 12]]) {
  const s = await screenOf(x, z);
  const cb = await page.locator('canvas').boundingBox();
  const inside = s.x >= cb.x && s.x <= cb.x + cb.width && s.y >= cb.y && s.y <= cb.y + cb.height;
  console.log(`click (${x},${z}) -> screen(${s.x.toFixed(0)},${s.y.toFixed(0)}) inside=${inside}`);
  await page.mouse.click(s.x, s.y);
  await page.waitForTimeout(200);
}
await page.keyboard.press('Enter');
await page.waitForTimeout(1800); // PUT + SSE reload
const api1 = await (await fetch(API + '/api/boundaries?url=/work/transform-test.glb')).json();
const drawn = api1.boundaries.find(b => b.id !== 'lot-1');
console.log('boundaries now:', api1.boundaries.length, 'drawn points:', JSON.stringify(drawn?.points?.map(p => p.map(n => +n.toFixed(1)))));

// drag-edit: move one corner of lot-1 (top-down camera: screen y ~ -z)
const dragFrom = await screenOf(8, 6);
const to = await screenOf(14, 12);
await page.mouse.move(dragFrom.x, dragFrom.y);
await page.mouse.down();
await page.mouse.move(to.x, to.y, { steps: 5 });
await page.mouse.up();
await page.waitForTimeout(1800);
const api2 = await (await fetch(API + '/api/boundaries?url=/work/transform-test.glb')).json();
const lot1 = api2.boundaries.find(b => b.id === 'lot-1');
console.log('lot-1 after drag:', JSON.stringify(lot1.points.map(p => p.map(n => +n.toFixed(1)))));
console.log(lot1.points.some(p => Math.abs(p[0] - 14) < 0.6 && Math.abs(p[1] - 12) < 0.6) ? 'DRAG EDIT: OK' : 'DRAG EDIT: FAILED');

// cleanup
await fetch(API + '/api/boundaries?url=/work/transform-test.glb', { method: 'PUT',
  headers: {'Content-Type':'application/json'}, body: JSON.stringify({ boundaries: seed }) });
await browser.close();
