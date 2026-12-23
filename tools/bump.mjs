// Starts a new version: sets the number and adds an entry to the changelog for you to fill in.
// Usage: node tools/bump.mjs 0.2.0
import { readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..'), next = process.argv[2] ?? '';
const read = f => readFileSync(join(root, f), 'utf8'), cargo = read('Cargo.toml'), lock = read('Cargo.lock'), log = read('site/changelog.html');
const now = cargo.match(/^version = "(.+)"/m)[1], parts = v => v.split('.').map(Number);
const order = (a, b) => { const [x, y] = [parts(a), parts(b)]; for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] - y[i]; return 0; };
if (!/^\d+\.\d+\.\d+$/.test(next)) { console.error(`Frog is ${now}. Say which version is next, like: node tools/bump.mjs 0.2.0`); process.exit(1); }
if (order(next, now) < 0) { console.error(`${next} is older than ${now}. Installed copies only move forward.`); process.exit(1); }

writeFileSync(join(root, 'Cargo.toml'), cargo.replace(/^version = ".+"/m, `version = "${next}"`));
writeFileSync(join(root, 'Cargo.lock'), lock.replace(/(name = "frog"\r?\nversion = ").+?"/, `$1${next}"`));
if (!log.includes(`id="v${next}"`)) {
  const day = new Date(), iso = `${day.getFullYear()}-${String(day.getMonth() + 1).padStart(2, '0')}-${String(day.getDate()).padStart(2, '0')}`;
  const entry = `<article id="v${next}">\n<time datetime="${iso}"><b>Version ${next}</b>${day.toLocaleDateString('en-US', { dateStyle: 'long' })}</time>\n<h2>TODO: a short title, shown in the update note</h2>\n<p class="intro">TODO: one sentence.</p>\n<ul class="news">\n<li><b>TODO</b><p>TODO</p></li>\n</ul>\n</article>\n`;
  writeFileSync(join(root, 'site/changelog.html'), log.replace('<article ', () => `${entry}<article `));
}
console.log(`Frog is now ${next}. Fill in its entry in site/changelog.html, then commit and push: that releases it.`);
