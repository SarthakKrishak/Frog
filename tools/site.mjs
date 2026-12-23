// Puts together what the website needs besides its hand-written pages: the logo, the hopping
// frog, and the installer with its version, size and checksum on the download page.
// Also fills in what the pages share, from tools/parts.html.
// Usage: node tools/site.mjs [--serve] [--exe=FILE] [--url=ADDRESS]   (build first: cargo build --release)
// --url is where the site will be: pictures shown when someone shares a link need the full address.
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname, join, resolve, sep } from 'node:path';
import { frog } from './hop.mjs';

const option = name => process.argv.find(a => a.startsWith(`--${name}=`))?.slice(name.length + 3);
const root = resolve(import.meta.dirname, '..'), site = join(root, 'site');
const FRAMES = 16;
writeFileSync(join(site, 'img/hop.svg'), `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${FRAMES * 200} 172">${Array.from({ length: FRAMES }, (_, i) => `<svg x="${i * 200}" width="200" height="172" viewBox="0 -32 200 172">${frog(i / FRAMES)}</svg>`).join('')}</svg>`);
copyFileSync(join(root, 'assets/logo.svg'), join(site, 'img/logo.svg'));

const exe = resolve(option('exe') ?? join(root, 'target/release/frog.exe'));
const newest = Math.max(...['src', 'assets/pages'].flatMap(d => readdirSync(join(root, d)).map(f => statSync(join(root, d, f)).mtimeMs)));
if (!option('exe') && existsSync(exe) && statSync(exe).mtimeMs < newest) console.log('The release build is older than the source, so the download is left as it was. Run: cargo build --release');
else if (existsSync(exe)) {
  const data = readFileSync(exe), version = readFileSync(join(root, 'Cargo.toml'), 'utf8').match(/^version = "(.+)"/m)[1];
  // The browser is its own installer; the name is what makes it one.
  writeFileSync(join(site, 'FrogSetup.exe'), data);
  const page = join(site, 'download.html');
  const facts = `<dl><dt>Version</dt><dd>${version}</dd><dt>Size</dt><dd>${(data.length / 1e6).toFixed(1)} MB</dd><dt>SHA-256</dt><dd>${createHash('sha256').update(data).digest('hex')}</dd></dl>`;
  writeFileSync(page, readFileSync(page, 'utf8').replace(/<!--file-->.*?(<!--\/file-->|$)/m, `<!--file-->${facts}<!--/file-->`));
  console.log(`FrogSetup.exe ${version}, ${data.length} bytes`);
} else console.log('No release build yet, so the download is left as it was.');

// The bar, the download notice and the footer, the same on every page.
const parts = Object.fromEntries(readFileSync(join(root, 'tools/parts.html'), 'utf8').split(/<!--== (\w+) ==-->\n/).slice(1).reduce((all, x, i, a) => i % 2 ? all : [...all, [x, a[i + 1].trim()]], []));
const [, version, size, sha] = readFileSync(join(site, 'download.html'), 'utf8').match(/<!--file-->.*?<dd>(.*?)<\/dd>.*?<dd>(.*?)<\/dd>.*?<dd>(.*?)<\/dd>/) ?? [, '', '', ''];
for (const name of readdirSync(site).filter(f => f.endsWith('.html'))) {
  const page = join(site, name), was = readFileSync(page, 'utf8');
  const now = was.replace(/<!--part:(\w+)-->[\s\S]*?<!--\/part-->/g, (_, p) => `<!--part:${p}-->\n${parts[p].replace('{{warnings}}', () => parts.warnings).replaceAll('{{version}}', version).replaceAll('{{size}}', size).replaceAll('{{sha}}', sha)}\n<!--/part-->`);
  const full = option('url') ? now.replace(/(<meta property="og:image" content=")(?:.*\/)?(img\/)/, (_, a, b) => `${a}${option('url').replace(/\/?$/, '/')}${b}`) : now;
  if (full !== was) writeFileSync(page, full);
}

if (process.argv.includes('--serve')) {
  const types = { '.html': 'text/html; charset=utf-8', '.css': 'text/css', '.js': 'text/javascript', '.svg': 'image/svg+xml', '.webp': 'image/webp', '.woff2': 'font/woff2', '.png': 'image/png', '.jpg': 'image/jpeg', '.exe': 'application/octet-stream' };
  createServer((req, res) => {
    const file = resolve(join(site, decodeURIComponent(new URL(req.url, 'http://x').pathname).replace(/\/$/, '/index.html')));
    if (!file.startsWith(site + sep) || !existsSync(file)) { res.writeHead(404, { 'content-type': types['.html'] }); return res.end(readFileSync(join(site, '404.html'))); }
    res.writeHead(200, { 'content-type': types[extname(file)] ?? 'text/plain' });
    res.end(readFileSync(file));
  }).listen(8080, '127.0.0.1', () => console.log('http://127.0.0.1:8080'));
}
