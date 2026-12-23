// Gathers what a release needs into dist/: FrogSetup.exe, update.json, which installed copies
// of Frog read to find out there's a new version, and notes.md, taken from the changelog.
// Usage: node tools/release.mjs [--exe=FILE] [--check]   (--check only checks the changelog)
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..'), out = join(root, 'dist');
const version = readFileSync(join(root, 'Cargo.toml'), 'utf8').match(/^version = "(.+)"/m)[1];
const article = readFileSync(join(root, 'site/changelog.html'), 'utf8').replace(/\r\n/g, '\n').match(new RegExp(`<article id="v${version.replaceAll('.', '\\.')}">([\\s\\S]*?)</article>`))?.[1];
const stop = why => { console.error(why); process.exit(1); };
if (!article) stop(`site/changelog.html has no entry for ${version}. Run: node tools/bump.mjs ${version}`);
if (article.includes('TODO')) stop(`The changelog entry for ${version} still has a TODO in it.`);

const plain = html => html.replace(/<[^>]+>/g, '').replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&amp;', '&').trim();
const title = plain(article.match(/<h2>([\s\S]*?)<\/h2>/)[1]);
const notes = [...article.matchAll(/<p class="intro">([\s\S]*?)<\/p>|<h3>([\s\S]*?)<\/h3>|<li><b>([\s\S]*?)<\/b><p>([\s\S]*?)<\/p>/g)]
  .map(([, intro, heading, name, text]) => intro ? plain(intro) + '\n' : heading ? `\n### ${plain(heading)}\n` : `- **${plain(name)}.** ${plain(text)}`).join('\n');
if (process.argv.includes('--check')) { console.log(`${version}: ${title}`); process.exit(); }

const exe = readFileSync(resolve(process.argv.find(a => a.startsWith('--exe='))?.slice(6) ?? join(root, 'target/release/frog.exe')));
// An old build under a new number would offer itself as an update for ever.
if (!exe.includes(Buffer.from(version, 'utf16le'))) stop(`That program isn't version ${version}. Build it first: cargo build --release`);
const sha256 = createHash('sha256').update(exe).digest('hex');
mkdirSync(out, { recursive: true });
writeFileSync(join(out, 'FrogSetup.exe'), exe);
writeFileSync(join(out, 'update.json'), JSON.stringify({ version, title, size: exe.length, sha256 }) + '\n');
writeFileSync(join(out, 'title.txt'), `Frog ${version}: ${title}`);
writeFileSync(join(out, 'notes.md'), `${notes}\n\nFrog isn't code-signed yet, so Windows may warn you. Choose **More info**, then **Run anyway**.\n\nSHA-256 of FrogSetup.exe: \`${sha256}\`\n`);
console.log(`dist/ holds Frog ${version}: ${title}, ${exe.length} bytes, ${sha256}`);
