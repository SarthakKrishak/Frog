// Renders the pond in tools/pond.html through Microsoft Edge: into site/img for the website, and
// into assets for Frog's new tab page (pond.jpg) and its installer (setup.jpg).
// Usage: node tools/pond.mjs
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const edge = join(process.env['ProgramFiles(x86)'], 'Microsoft/Edge/Application/msedge.exe'), sleep = ms => new Promise(r => setTimeout(r, ms));
let port = 9610;
for (const scene of ['hero', 'calm', 'tall', 'setup']) {
  const dir = mkdtempSync(join(tmpdir(), 'frog-pond-')), page = pathToFileURL(resolve(import.meta.dirname, 'pond.html')) + '?scene=' + scene;
  const child = spawn(edge, ['--headless=new', `--user-data-dir=${dir}`, '--no-first-run', '--ignore-gpu-blocklist', `--remote-debugging-port=${++port}`, page], { stdio: 'ignore' });
  try {
    let tab;
    for (let i = 0; i < 50 && !tab; i++) { await sleep(200); tab = (await fetch(`http://127.0.0.1:${port}/json`).then(r => r.json()).catch(() => [])).find(t => t.type === 'page'); }
    const ws = new WebSocket(tab.webSocketDebuggerUrl), waiting = new Map();
    await new Promise(r => { ws.onopen = r; });
    ws.onmessage = m => { const d = JSON.parse(m.data); waiting.get(d.id)?.(d.result.result?.value); };
    const js = expression => new Promise(r => { waiting.set(waiting.size + 1, r); ws.send(JSON.stringify({ id: waiting.size, method: 'Runtime.evaluate', params: { expression, returnByValue: true } })); });
    for (let i = 0; i < 200 && await js('document.title') !== 'done'; i++) await sleep(200);
    // Windows can't always read WebP, so the browser has JPEGs.
    const jpeg = async (w, h, name) => {
      const url = await js(`(() => { const s = document.createElement('canvas'); s.width = ${w}; s.height = ${h}; const x = s.getContext('2d'); x.imageSmoothingQuality = 'high'; x.drawImage(c, 0, 0, ${w}, ${h}); return s.toDataURL('image/jpeg', .84); })()`);
      writeFileSync(resolve(import.meta.dirname, '../assets', name), Buffer.from(url.split(',')[1], 'base64'));
    };
    if (scene === 'hero') await jpeg(1920, 1200, 'pond.jpg');
    if (scene === 'setup') { await jpeg(935, 1180, 'setup.jpg'); continue; }
    const data = Buffer.from((await js("c.toDataURL('image/webp', .8)")).split(',')[1], 'base64');
    writeFileSync(resolve(import.meta.dirname, `../site/img/pond-${scene}.webp`), data);
    console.log(`pond-${scene}.webp, ${Math.round(data.length / 1024)} KB`);
  } finally { child.kill(); await sleep(400); rmSync(dir, { recursive: true, force: true, maxRetries: 8, retryDelay: 300 }); }
}
process.exit();
