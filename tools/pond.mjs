// Renders the website's pond, tools/pond.html, into site/img through Microsoft Edge.
// Usage: node tools/pond.mjs
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const edge = join(process.env['ProgramFiles(x86)'], 'Microsoft/Edge/Application/msedge.exe'), sleep = ms => new Promise(r => setTimeout(r, ms));
let port = 9610;
for (const scene of ['hero', 'calm', 'tall']) {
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
    const data = Buffer.from((await js("c.toDataURL('image/webp', .8)")).split(',')[1], 'base64');
    writeFileSync(resolve(import.meta.dirname, `../site/img/pond-${scene}.webp`), data);
    console.log(`pond-${scene}.webp, ${Math.round(data.length / 1024)} KB`);
  } finally { child.kill(); await sleep(400); rmSync(dir, { recursive: true, force: true, maxRetries: 8, retryDelay: 300 }); }
}
process.exit();
