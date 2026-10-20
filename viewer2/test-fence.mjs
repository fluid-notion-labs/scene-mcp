import { chromium } from 'playwright';
const API = 'http://127.0.0.1:8789';
const browser = await chromium.launch({ executablePath: '/usr/bin/chromium-browser', args: ['--no-sandbox','--disable-gpu','--enable-unsafe-swiftshader'] });
const page = await browser.newPage();
page.on('pageerror', e => console.log('PAGEERROR:', e.message));
await page.goto(API + '/viewer2/');
await page.waitForFunction(() => window.__viewer?.camera);
await page.waitForTimeout(2500);
await page.locator('input[type="text"]').first().fill('/work/transform-test.glb');
await page.locator('input[type="text"]').first().dispatchEvent('change');
await page.waitForTimeout(4500);

// reset: only lot-1, no fences — rebuild from a clean copy of the file first
const seed = [{ id: 'lot-1', label: 'Front lot', points: [[-8,-6],[8,-6],[8,6],[-8,6]] }];
// top-down camera
await page.evaluate(() => {
  const v = window.__viewer;
  v.camera.position.set(0, 70, 0.01);
  v.controls.target.set(0, 0, 0);
  v.controls.update();
});
await page.waitForTimeout(500);

const segColors = () => page.evaluate(() => {
  const lines = [];
  window.__viewer.scene.traverse(o => { if (o.type === 'LineSegments' && o.geometry?.attributes?.color) lines.push(o); });
  return lines.map(l => {
    const c = l.geometry.attributes.color.array;
    const uniq = new Set();
    for (let i = 0; i < c.length; i += 3) uniq.add([c[i], c[i+1], c[i+2]].map(v => +v.toFixed(2)).join(','));
    return [...uniq];
  });
});
console.log('initial segment colors (per line):', JSON.stringify(await segColors()));

// click the middle of segment 0 (from (-8,-6) to (8,-6)): midpoint (0,-6)
const screenOf = (x, z) => page.evaluate(([x, z]) => {
  const p = new (window.__THREE.Vector3)(x, 0.1, z).project(window.__viewer.camera);
  const c = document.querySelector('canvas').getBoundingClientRect();
  return { x: c.left + ((p.x + 1) / 2) * c.width, y: c.top + ((1 - p.y) / 2) * c.height };
}, [x, z]);
let s = await screenOf(6.5, -6);
await page.mouse.click(s.x, s.y);
await page.waitForTimeout(400);
console.log('after selecting one segment:', JSON.stringify(await segColors()));

// click another segment midpoint (8,0) = segment 1 ((8,-6)->(8,6))
s = await screenOf(8, 0);
await page.mouse.click(s.x, s.y);
await page.waitForTimeout(400);
const colors2 = await segColors();
console.log('after selecting two segments:', JSON.stringify(colors2));

// deselect segment 0 again
s = await screenOf(6.5, -6);
await page.mouse.click(s.x, s.y);
await page.waitForTimeout(400);
console.log('after deselect:', JSON.stringify(await segColors()));

// reselect segment 0 and extrude both via the UI
s = await screenOf(6.5, -6);
await page.mouse.click(s.x, s.y);
await page.waitForTimeout(300);
const btn = page.getByRole('button', { name: /extrude fence \(2\)/ });
await btn.click();
await page.waitForTimeout(4000); // POST + SSE reload
const colors3 = await segColors();
console.log('colors after extrude+reload:', JSON.stringify(colors3));
// selection should be cleared -> all grey
const allGrey = colors3.every(c => c.length === 1);
console.log('selection cleared:', allGrey ? 'YES' : 'NO');

// fences exist in the file
const glb = await page.evaluate(async () => {
  const buf = await (await fetch('/work/transform-test.glb')).arrayBuffer();
  const jl = new DataView(buf, 12, 4).getUint32(0, true);
  const g = JSON.parse(new TextDecoder().decode(new Uint8Array(buf, 20, jl)));
  const fenceGroup = g.nodes.find(n => n.name === 'fence Front lot');
  return { groups: g.nodes.filter(n => n.name?.startsWith('fence')).map(n => n.name),
           sections: fenceGroup?.children?.length };
});
console.log('fence nodes in file:', JSON.stringify(glb));

await browser.close();
