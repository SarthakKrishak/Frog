// Updates a throwaway installed Frog from a server on this computer: the toast, a damaged
// download, unsent typing, and the restart with the same tabs.
// Usage: node tools/e2e-update.mjs [path to frog.exe]
// FROG_SHOTS=FOLDER keeps a picture of each toast, FROG_LOOK=light or dark says how they look.
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { check, equal, evaluate, exe, finish, folder, remove, sleep, until } from './harness.mjs';

if (!readFileSync(exe).includes('FROG_UPDATE_FROM')) { console.log(`${exe} has no updater in it. Build first.`); process.exit(1); }

const shots = process.env.FROG_SHOTS, look = process.env.FROG_LOOK ?? 'auto';
const photo = name => { if (shots) drive(`shot ${shots}/toast-${name}-${look}.png`); };
const root = folder(), dir = folder(), cdp = 9465;
const hash = data => createHash('sha256').update(data).digest('hex');
// The "new version" is this build with a few bytes added at the end, which Windows ignores.
const current = readFileSync(exe), newer = Buffer.concat([current, Buffer.from('a newer frog')]);
let sha = hash(current), asked = 0;
const server = createServer((req, res) => {
  if (req.url === '/latest/download/update.json') { asked++; return res.end(JSON.stringify({ version: '9.9.9', title: 'A test of hopping', size: newer.length, sha256: sha })); }
  if (req.url === '/download/v9.9.9/FrogSetup.exe') {
    if (!shots) return res.end(newer);
    // Slow enough to be photographed on the way.
    res.setHeader('content-length', newer.length);
    res.write(newer.subarray(0, newer.length * .6 | 0));
    return setTimeout(() => res.end(newer.subarray(newer.length * .6 | 0)), 3000);
  }
  res.setHeader('content-type', 'text/html');
  res.end(`<title>${req.url.slice(1)}</title><textarea id="t"></textarea>`);
});
await new Promise(r => server.listen(0, '127.0.0.1', r));
const { port } = server.address(), at = p => `http://site.example:${port}/${p}`;

const env = { ...process.env, FROG_SETUP_ROOT: root, FROG_UPDATE_FROM: `http://127.0.0.1:${port}`, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${cdp} --host-resolver-rules="MAP *.example 127.0.0.1"` };
const installed = join(root, 'Programs/Frog/frog.exe');
const ask = (path, js) => evaluate(cdp, path, js);
const running = () => {
  const list = execFileSync('powershell', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process -Filter "Name='frog.exe' or Name='frog.old.exe'" | Where-Object { $_.CommandLine -like '*${dir.split(/[\\/]/).pop()}*' } | ForEach-Object { $_.ProcessId }`], { encoding: 'utf8' });
  return list.split(/\s+/).filter(Boolean).map(Number);
};
let pid;
const drive = (...steps) => spawnSync('powershell', ['-NoProfile', '-File', join(import.meta.dirname, 'drive.ps1'), '-ProcessId', pid, ...steps], { encoding: 'utf8' }).stdout;
const toast = () => drive('list').match(/FrogToast '(.*)' -?\d/)?.[1] ?? '';
// The first button, wherever this display's scaling puts it.
const pressFirst = () => { const [, w, h] = drive('list').match(/FrogToast .* (\d+)x(\d+)/), k = w / 372; drive(`t:click ${Math.round(90 * k)} ${Math.round(h - 32 * k)}`); };
const says = (text, ms = 20000) => { let seen; return until(text, async () => (seen = toast()).includes(text), ms).catch(e => { throw new Error(`${e.message}, but it says: ${seen}`); }); };

const tab = url => ({ url, title: '', profile: 'Default', used: Math.floor(Date.now() / 1000) });
writeFileSync(join(dir, 'session.json'), JSON.stringify({ windows: [{ active: 1, profile: 'Default', groups: [], tabs: [tab(at('one')), tab(at('two')), tab('frog://settings')] }] }));
// Reopening tabs is off, and still an update must bring them back. The older version makes this start look like a first one after an update.
writeFileSync(join(dir, 'settings.json'), JSON.stringify({ welcomed: true, restore: true, version: '0.0.1', appearance: look }));

try {
  await check('installs a copy to update', () => {
    equal(spawnSync(exe, ['--install', '--quiet'], { env, timeout: 30000 }).status, 0);
    equal(hash(readFileSync(installed)), hash(current));
    pid = spawn(installed, [`--profile-dir=${dir}`], { env, stdio: 'ignore' }).pid;
  });
  await check('says when it has been updated', async () => { await says("You're on Frog", 9000); photo('fresh'); });
  await check('finds a newer version by itself and offers it', () => says('Frog 9.9.9 is here. A test of hopping', 30000));
  await check('refuses a damaged download', async () => {
    photo('offer');
    pressFirst();
    if (shots) { await says('Getting Frog'); await sleep(700); photo('getting'); }
    await says('damaged');
    photo('failed');
    equal(hash(readFileSync(installed)), hash(current));
    equal(existsSync(join(dir, 'update')), false);
  });
  await check('asks before losing something typed', async () => {
    sha = hash(newer);
    await ask('/two', 't.value = "half a letter"');
    // The information is fetched again, as the first one was wrong.
    const before = asked;
    const k = await ask('/two', 'devicePixelRatio');
    drive(`click ${Math.round(80 * k)} ${Math.round(133 * k)}`);
    await until('settings', async () => (await ask('frog://settings', '!!last').catch(() => false)) === true, 15000);
    await ask('frog://settings', "send('check-update')");
    await until('asked again', async () => asked > before);
    await sleep(500);
    await ask('frog://settings', "send('update')");
    await says('Restarting now would lose something you typed', 30000);
    if (shots) await ask('frog://settings', "[...document.querySelectorAll('h2, h3')].find(h => h.textContent.includes('Updates')).scrollIntoView()");
    photo('ready');
    equal(hash(readFileSync(installed)), hash(newer));
    equal(running().includes(pid), true);
  });
  await check('restarts as the new version with the same tabs', async () => {
    const before = pid;
    await ask('/two', 't.value = ""');
    await ask('frog://settings', "send('set', { key: 'restore', value: false })");
    await sleep(300);
    await ask('frog://settings', "send('update')").catch(() => {});
    await until('the new one', async () => { const p = running(); return p.length === 1 && p[0] !== before && (pid = p[0]); }, 30000);
    await until('tabs', async () => (await ask('frog://settings', 'document.readyState').catch(() => '')) === 'complete', 20000);
    const tabs = JSON.parse(readFileSync(join(dir, 'session.json'), 'utf8')).windows[0].tabs.map(t => t.url.replace(/\/$/, ''));
    equal(JSON.stringify(tabs), JSON.stringify([at('one'), at('two'), 'frog://settings']));
    await until('old copy gone', async () => !existsSync(join(root, 'Programs/Frog/frog.old.exe')));
  });
} finally {
  for (const p of running()) try { process.kill(p); } catch {}
  server.close();
  try { execFileSync('reg', ['delete', 'HKCU\\Software\\FrogSetupTest', '/f'], { stdio: 'pipe' }); } catch {}
}
await sleep(1500);
await remove(root);
await remove(dir);
finish();
