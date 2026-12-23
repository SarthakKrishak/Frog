// End-to-end checks of extension updates, against a stand-in for the Web Store on this computer.
import { createServer } from 'node:http';
import { createHash, createSign, generateKeyPairSync } from 'node:crypto';
import { crc32 } from 'node:zlib';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { check, equal, evaluate, finish, folder, remove, start, until } from './harness.mjs';

const PORT = 9351;
const u32 = n => { const b = Buffer.alloc(4); b.writeUInt32LE(n); return b; };
const u16 = n => { const b = Buffer.alloc(2); b.writeUInt16LE(n); return b; };

// ---- Packages, signed the way the store's are ----
function zip(files) {
  const parts = [], list = [];
  let at = 0;
  for (const [name, text] of Object.entries(files)) {
    const data = Buffer.from(text), n = Buffer.from(name);
    const about = Buffer.concat([u16(20), u16(0), u16(0), u32(0), u32(crc32(data)), u32(data.length), u32(data.length), u16(n.length), u16(0)]);
    parts.push(u32(0x04034b50), about, n, data);
    list.push(u32(0x02014b50), u16(20), about, u16(0), u16(0), u16(0), u32(0), u32(at), n);
    at += 4 + about.length + n.length + data.length;
  }
  const dir = Buffer.concat(list), count = Object.keys(files).length;
  return Buffer.concat([...parts, dir, u32(0x06054b50), u16(0), u16(0), u16(count), u16(count), u32(dir.length), u32(at), u16(0)]);
}
const varint = n => { const out = []; for (; n > 127; n >>>= 7) out.push((n & 127) | 128); return Buffer.from([...out, n]); };
const field = (n, data) => Buffer.concat([varint(n * 8 + 2), varint(data.length), data]);
function key() {
  const { publicKey, privateKey } = generateKeyPairSync('rsa', { modulusLength: 2048 });
  const der = publicKey.export({ type: 'spki', format: 'der' }), hash = createHash('sha256').update(der).digest().subarray(0, 16);
  return { der, privateKey, hash, id: [...hash.toString('hex')].map(c => String.fromCharCode(97 + parseInt(c, 16))).join('') };
}
function pack(k, files) {
  const body = zip(files), about = field(1, k.hash);
  const signature = createSign('sha256').update(Buffer.concat([Buffer.from('CRX3 SignedData\0'), u32(about.length), about, body])).sign(k.privateKey);
  const head = Buffer.concat([field(2, Buffer.concat([field(1, k.der), field(2, signature)])), field(10000, about)]);
  return Buffer.concat([Buffer.from('Cr24'), u32(3), u32(head.length), head, body]);
}
const files = (version, more = {}) => ({
  'manifest.json': JSON.stringify({ manifest_version: 3, name: 'Ripple', version, permissions: ['storage', ...(more.permissions ?? [])], content_scripts: [{ matches: ['http://site.example/*'], js: ['c.js'] }] }),
  'c.js': `chrome.storage.local.get('first', ({ first = '${version}' }) => { chrome.storage.local.set({ first }); Object.assign(document.documentElement.dataset, { version: '${version}', first }); });`,
});

// ---- The store, and a page for the extension to run in ----
const mine = key(), other = key();
const server = createServer((q, r) => {
  const url = new URL(q.url, 'http://x');
  if (url.pathname !== '/crx') { r.setHeader('content-type', 'text/html'); return r.end('<title>page</title>'); }
  if (url.searchParams.get('response') === 'updatecheck') {
    asked = url.searchParams.getAll('x');
    return r.end(`<?xml version="1.0"?><gupdate><app appid="${mine.id}" status="ok"><updatecheck status="ok" version="${offer.version}"/></app></gupdate>`);
  }
  r.end(offer.data);
});
let asked, offer;
await new Promise(r => server.listen(0, r));
const site = `http://site.example:${server.address().port}`, dir = folder(), json = f => JSON.parse(readFileSync(join(dir, f), 'utf8'));

const home = join(dir, 'extensions', mine.id);
mkdirSync(home, { recursive: true });
for (const [name, text] of Object.entries(files('1.0'))) writeFileSync(join(home, name), text);
// Frog adds the author's key when it unpacks one: that's what makes it the same extension later.
writeFileSync(join(home, 'manifest.json'), JSON.stringify({ ...JSON.parse(files('1.0')['manifest.json']), key: mine.der.toString('base64') }));
// Saved before there were updates, so without their fields.
writeFileSync(join(dir, 'extensions.json'), JSON.stringify({ list: [{ id: mine.id, name: 'Ripple', version: '1.0', description: '', popup: '', options: '', enabled: true, access: [] }], removed: [] }));
writeFileSync(join(dir, 'settings.json'), JSON.stringify({ welcomed: true, updates: false, sleep_secs: 600 }));
const tab = url => ({ url, title: url, profile: 'Default', used: Math.floor(Date.now() / 1000) });
writeFileSync(join(dir, 'session.json'), JSON.stringify({ windows: [{ active: 0, profile: 'Default', groups: [], tabs: [tab('frog://extensions')] }, { active: 0, profile: 'Default', groups: [], tabs: [tab(`${site}/page`)] }] }));

const frog = start(dir, PORT, [], { FROG_STORE_FROM: `http://127.0.0.1:${server.address().port}/crx` });
const page = js => evaluate(PORT, 'frog://extensions', js), runs = () => evaluate(PORT, '/page', 'JSON.stringify([document.documentElement.dataset.version, document.documentElement.dataset.first])');
const reload = async want => until(`version ${want} runs`, async () => { await evaluate(PORT, '/page', 'location.reload()').catch(() => {}); await new Promise(r => setTimeout(r, 500)); return (await runs())?.startsWith(`["${want}"`); });
const look = async () => { asked = undefined; await page('$("check").click()'); await until('asked', async () => asked); await until('done', () => page('!$("check").disabled')); };
try {
  await until('extensions page', () => page('!!document.querySelector("#list li, #list button")'), 30000);
  await check('the installed version runs', () => reload('1.0'));
  await check('nothing changes while there is no newer version', async () => {
    offer = { version: '1.0', data: pack(mine, files('1.0')) };
    await look();
    equal(json('extensions.json').list[0].version, '1.0');
    equal(asked.length, 1);
  });
  await check('a new version comes by itself, and keeps what the extension saved', async () => {
    offer = { version: '1.1', data: pack(mine, files('1.1')) };
    await look();
    await reload('1.1');
    equal(await runs(), '["1.1","1.0"]');
  });
  await check('a package signed by someone else is refused', async () => {
    offer = { version: '1.2', data: pack(other, files('1.2')) };
    await look();
    equal(json('extensions.json').list[0].version, '1.1');
    equal(JSON.parse(readFileSync(join(home, 'manifest.json'))).version, '1.1');
  });
  await check('one that wants more asks first', async () => {
    offer = { version: '1.3', data: pack(mine, files('1.3', { permissions: ['cookies'] })) };
    await look();
    await until('question', () => page('/1\\.3 wants more: Read and change cookies/.test(document.body.innerText)'));
    equal(JSON.parse(readFileSync(join(home, 'manifest.json'))).version, '1.1');
    await page('[...document.querySelectorAll("button")].find(b => b.textContent === "Update to 1.3").click()');
    await reload('1.3');
    equal(await runs(), '["1.3","1.0"]');
    await until('question gone', () => page('!/wants more/.test(document.body.innerText)'));
  });
} catch (e) {
  await check('run to the end', () => { throw e; });
} finally {
  frog.kill();
  server.close();
  server.closeAllConnections();
  await remove(dir);
}
finish();
