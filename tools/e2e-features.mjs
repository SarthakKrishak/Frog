// End-to-end checks of what sits on top of browsing: splits, usage, extensions, notes, import.
// Usage: node tools/e2e-features.mjs [path to frog.exe]
import { spawnSync } from 'node:child_process';
import { createHash, generateKeyPairSync } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { availableParallelism } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { check, equal, evaluate, finish, folder, remove, sleep, start, until } from './harness.mjs';

const dir = folder();
const others = folder();
const cdp = 9455;
const ask = (path, js) => evaluate(cdp, path, js);
const json = file => JSON.parse(readFileSync(join(dir, file), 'utf8'));

// ---- A site ----
const server = createServer((req, res) => {
  res.setHeader('content-type', 'text/html');
  const name = req.url.slice(1);
  // Keeps one processor core busy. In a worker, which isn't slowed down when the window is covered.
  const work = name === 'busy' ? '<script>new Worker(URL.createObjectURL(new Blob(["for(;;);"])))</script>' : '';
  res.end(`<title>${name}</title><main>This is ${name}.</main>${work}`);
});
await new Promise(r => server.listen(0, r));
const { port } = server.address();
const at = path => `http://site.example:${port}/${path}`;

// ---- A small extension, stored the way Frog stores fetched ones ----
const key = generateKeyPairSync('rsa', { modulusLength: 2048 }).publicKey.export({ type: 'spki', format: 'der' });
const id = [...createHash('sha256').update(key).digest('hex').slice(0, 32)].map(c => String.fromCharCode(97 + parseInt(c, 16))).join('');
const ext = join(dir, 'extensions', id);
mkdirSync(ext, { recursive: true });
writeFileSync(join(ext, 'manifest.json'), JSON.stringify({ manifest_version: 3, name: 'Test', version: '1', key: key.toString('base64'), action: { default_popup: 'popup.html' }, content_scripts: [{ matches: ['http://*/*'], js: ['page.js'] }] }));
writeFileSync(join(ext, 'page.js'), 'document.documentElement.dataset.ext = "ran"');
writeFileSync(join(ext, 'popup.html'), '<title>pop</title><body style="width:220px;height:140px">Hello from the extension');
writeFileSync(join(dir, 'extensions.json'), JSON.stringify({ list: [{ id, name: 'Test', version: '1', description: '', popup: 'popup.html', options: '', enabled: true, access: [] }], removed: [] }));

// ---- Another browser to import from ----
const chrome = join(others, 'Google/Chrome/User Data');
mkdirSync(join(chrome, 'Default'), { recursive: true });
writeFileSync(join(chrome, 'Local State'), '{}');
writeFileSync(join(chrome, 'Default/Bookmarks'), JSON.stringify({ roots: { bookmark_bar: { name: 'Bar', children: [{ name: 'Ponds', children: [{ type: 'url', name: 'Pond life', url: 'https://pond.example/' }] }] } } }));
const db = new DatabaseSync(join(chrome, 'Default/History'));
db.exec("CREATE TABLE urls(url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER, hidden INTEGER); INSERT INTO urls VALUES('https://marsh.example/', 'Marsh', 9, 13400000000000000, 0)");
db.close();

const tab = (url, more = {}) => ({ url, title: '', profile: 'Default', used: Math.floor(Date.now() / 1000), ...more });
writeFileSync(join(dir, 'session.json'), JSON.stringify({ windows: [{ active: 2, profile: 'Default', groups: [{ id: 3, name: 'Pond', color: 2, collapsed: false, profile: 'Default' }],
  tabs: [tab(at('grouped'), { group: 3 }), tab('frog://chat'), tab(at('left'), { split: 9 }), tab('frog://settings', { split: 9 }), tab(at('work'), { profile: 'p2' })] }] }));
writeFileSync(join(dir, 'settings.json'), JSON.stringify({ welcomed: true, sleep_secs: 600, chat_sign_in: true, skills: [], assistant: 'frog://chat', profiles: [{ id: 'Default', name: 'Personal', theme: 'lily' }, { id: 'p2', name: 'Work', theme: 'sky' }] }));

const app = start(dir, cdp, [], { FROG_IMPORT_FROM: others });
// The Usage panel puts what it shows in its window's title, for screen readers.
const drive = (...steps) => spawnSync('powershell', ['-NoProfile', '-File', join(import.meta.dirname, 'drive.ps1'), '-ProcessId', app.pid, ...steps], { encoding: 'utf8' }).stdout;
const usage = () => drive('list').match(/FrogPopup '(Frog usage[^']*)'/)?.[1];
// Like any menu it closes when another window comes to the front, which on a PC in use can
// happen at any time, so it's opened again then.
let opened = 0;
const panel = async () => {
  const seen = usage();
  if (!seen) { opened++; await ask('frog://settings', '$("usage").click()'); await sleep(400); }
  return seen;
};
const windowsMemory = () => {
  const list = JSON.parse(spawnSync('powershell', ['-NoProfile', '-Command', 'Get-CimInstance Win32_PerfRawData_PerfProc_Process | Select-Object IDProcess,CreatingProcessID,WorkingSetPrivate | ConvertTo-Json -Compress'], { encoding: 'utf8' }).stdout);
  const mine = new Set([app.pid]);
  for (let n = 0; n !== mine.size;) { n = mine.size; for (const p of list) if (mine.has(p.CreatingProcessID)) mine.add(p.IDProcess); }
  return Math.round(list.filter(p => mine.has(p.IDProcess)).reduce((sum, p) => sum + Number(p.WorkingSetPrivate), 0) / 2 ** 20);
};
try {
  await check('both halves of a split load, without the page Frog no longer has', async () => {
    await until('page', () => ask('/left', 'document.readyState === "complete"'));
    await until('settings', () => ask('frog://settings', '!!last && innerWidth > 200'));
    equal(await ask('/grouped', '1'), undefined);
  });
  await check('extension runs in pages', () => until('content script', () => ask('/left', 'document.documentElement.dataset.ext === "ran" || (location.reload(), false)')));

  await check('usage shows real numbers and flags a page that hogs the processor', async () => {
    await ask('frog://settings', "send('open', { url: " + JSON.stringify(at('busy')) + " })");
    await until('page', () => ask('/busy', 'document.readyState === "complete"'));
    let seen;
    await until('flag', async () => /busy: high CPU use/.test(seen = await panel()), 30000).catch(e => { throw new Error(`${e.message}: ${seen}`); });
    const [, cpu, mb] = seen.match(/usage: ([\d.]+)% of the CPU, ([\d.,]+) MB/).map(x => parseFloat(x.replace(',', '')));
    const core = 100 / availableParallelism();
    if (cpu < core * 0.2 || cpu > 100 || mb < 100 || mb > 3000) throw new Error(`unlikely: ${seen}`);
    // The numbers agree with what Windows says about Frog and the processes under it.
    const own = windowsMemory();
    if (Math.abs(own - mb) > Math.max(60, own * 0.2)) throw new Error(`Windows says ${own} MB: ${seen}`);
  });
  await check('usage stops flagging it once it is gone', async () => {
    await ask('/busy', 'location.href = "/calm"').catch(() => {});
    await until('calm', async () => { const s = await panel(); return s && !s.includes('high'); }, 20000);
    await until('closed', async () => { drive('key 27'); return !usage(); });
    console.log(`      opened the panel ${opened} times`);
  });

  const go = url => ask('frog://settings', `send('open', { url: ${JSON.stringify(url)} })`);
  await check('notes are saved', async () => {
    await go('frog://note/e2e1');
    await until('note', () => ask('frog://note/', 'loaded'));
    await ask('frog://note/', 'box.innerText = "Buy flies\\nand more"; box.oninput(); true');
    await sleep(700);
    await go('frog://notes');
    await until('listed', () => ask('frog://notes', 'document.body.innerText.includes("Buy flies")'));
  });
  await check('import brings bookmarks and history', async () => {
    await until('button', () => ask('frog://settings', '$("imports").querySelector("button")?.textContent === "Google Chrome"'));
    await ask('frog://settings', '$("imports").querySelector("button").click()');
    await until('note', () => ask('frog://settings', '$("import-note").textContent.includes("1 new bookmarks and 1 new")'));
  });
  await check('bookmarks move between lily pads and pads get new names', async () => {
    await go('frog://bookmarks');
    const pads = () => ask('frog://bookmarks', '[...document.querySelectorAll(".pad")].map(p => p.dataset.folder).join()');
    await until('the pad', async () => (await pads()).includes('Ponds'));
    await ask('frog://bookmarks', 'move("https://pond.example/", "Still water")');
    await until('the new pad', async () => (await pads()).includes('Still water'));
    // The page shows a change just before Frog has written it.
    const saved = name => until(name + ' saved', async () => {
      const db = new DatabaseSync(join(dir, 'history.db'), { readOnly: true });
      try { return db.prepare("SELECT folder FROM bookmarks WHERE url = 'https://pond.example/'").get().folder === name; } finally { db.close(); }
    });
    await saved('Still water');
    await ask('frog://bookmarks', 'send("rename-folder", { from: "Still water", to: "Calm water" })');
    await saved('Calm water');
  });
  await check('shortcut clashes are flagged', async () => {
    await ask('frog://settings', "set('shortcuts', { usage: 'Ctrl+T' })");
    await until('flag', () => ask('frog://settings', 'document.querySelectorAll(".clash").length === 2'));
  });
  await check('groups, splits and profiles are saved', async () => {
    let seen;
    await until('saved', async () => {
      const w = json('session.json').windows[0], t = w.tabs;
      seen = JSON.stringify([w.groups, t.map(x => [x.url, x.group, x.split, x.profile])]);
      return w.groups[0].name === 'Pond' && t.filter(x => x.split).length === 2 && t.some(x => x.profile === 'p2') && t.some(x => x.url.startsWith('frog://settings'));
    }).catch(e => { throw new Error(`${e.message}: ${seen}`); });
  });
  await check('removing an extension deletes it', async () => {
    await go('frog://extensions');
    await until('listed', () => ask('frog://extensions', '[...document.querySelectorAll("#list button")].find(b => b.textContent === "Remove")?.click() === undefined && !!document.querySelector("#list .row")'));
    await until('gone', async () => !existsSync(ext) && json('extensions.json').removed.includes(id));
  });
} catch (e) {
  await check('run to the end', () => { throw e; });
} finally {
  app.kill();
  server.close();
  server.closeAllConnections();
  await Promise.all([remove(dir), remove(others)]);
}
finish();
