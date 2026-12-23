// Renders assets/logo.svg at every icon size and the hopping frog's loader frames in one
// headless Edge launch, then writes assets/logo-256.png, assets/frog.ico and assets/hop.png.
// Usage: node tools/icons.mjs
import { spawn } from 'node:child_process';
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { frog } from './hop.mjs';

const root = resolve(import.meta.dirname, '..');
const edge = process.env.EDGE ?? 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
const svg = readFileSync(join(root, 'assets/logo.svg'), 'utf8');
const sizes = [256, 128, 64, 48, 32, 24, 20, 16];
const FRAMES = 16, FW = 150, FH = 129; // Matches gfx::HOP in the app.
const strip = `<svg xmlns="http://www.w3.org/2000/svg" width="${FRAMES * FW}" height="${FH}">${Array.from({ length: FRAMES }, (_, i) => `<svg x="${i * FW}" width="${FW}" height="${FH}" viewBox="0 -32 200 172">${frog(i / FRAMES)}</svg>`).join('')}</svg>`;
const work = mkdtempSync(join(tmpdir(), 'frog-icons-'));

// Edge can keep running after it has printed the page, so stop it once the output is complete.
function dumpDom(page) {
  return new Promise((done, fail) => {
    const child = spawn(edge, ['--headless=new', '--disable-gpu', '--no-first-run',
      `--user-data-dir=${join(work, 'profile')}`, '--virtual-time-budget=5000', '--dump-dom',
      pathToFileURL(page).href], { stdio: ['ignore', 'pipe', 'ignore'] });
    let out = '';
    const timer = setTimeout(() => { child.kill(); fail(new Error('Edge produced no page within 20s')); }, 20000);
    child.on('error', fail);
    child.stdout.setEncoding('utf8').on('data', chunk => {
      out += chunk;
      if (!out.includes('</html>')) return;
      clearTimeout(timer);
      child.once('exit', () => done(out));
      child.kill();
    });
  });
}

try {
  const page = join(work, 'icons.html');
  writeFileSync(page, `<body><script type="module">
    const img = new Image();
    img.src = 'data:image/svg+xml;base64,${Buffer.from(svg).toString('base64')}';
    await img.decode();
    for (const s of ${JSON.stringify(sizes)}) {
      const c = Object.assign(document.createElement('canvas'), { width: s, height: s });
      const g = c.getContext('2d');
      g.imageSmoothingQuality = 'high';
      g.drawImage(img, 0, 0, s, s);
      document.body.append(Object.assign(document.createElement('i'), { textContent: c.toDataURL('image/png') }));
    }
    const hop = new Image();
    hop.src = 'data:image/svg+xml;base64,${Buffer.from(strip).toString('base64')}';
    await hop.decode();
    const c = Object.assign(document.createElement('canvas'), { width: hop.width, height: hop.height });
    c.getContext('2d').drawImage(hop, 0, 0);
    document.body.append(Object.assign(document.createElement('i'), { textContent: c.toDataURL('image/png') }));
  </script></body>`);
  const dom = await dumpDom(page);
  const images = [...dom.matchAll(/<i>data:image\/png;base64,([^<]+)<\/i>/g)].map(m => Buffer.from(m[1], 'base64'));
  const hop = images.pop();
  if (images.length !== sizes.length) throw new Error(`rendered ${images.length} of ${sizes.length} sizes`);
  images.forEach((d, i) => {
    if (d.readUInt32BE(16) !== sizes[i]) throw new Error(`size mismatch at ${sizes[i]}px`);
  });

  const head = Buffer.alloc(6 + 16 * sizes.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(sizes.length, 4);
  let offset = head.length;
  images.forEach((img, i) => {
    const at = 6 + 16 * i;
    head.writeUInt8(sizes[i] % 256, at);
    head.writeUInt8(sizes[i] % 256, at + 1);
    head.writeUInt16LE(1, at + 4);
    head.writeUInt16LE(32, at + 6);
    head.writeUInt32LE(img.length, at + 8);
    head.writeUInt32LE(offset, at + 12);
    offset += img.length;
  });
  writeFileSync(join(root, 'assets/frog.ico'), Buffer.concat([head, ...images]));
  writeFileSync(join(root, 'assets/logo-256.png'), images[0]);
  writeFileSync(join(root, 'assets/hop.png'), hop);
  console.log(`wrote ${sizes.length} icon sizes`);
} finally {
  rmSync(work, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
