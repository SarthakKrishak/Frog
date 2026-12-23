// End-to-end checks that nothing gets lost: windows, tabs, typing, downloads and profiles.
import { createServer } from 'node:http';
import { spawnSync } from 'node:child_process';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { check, equal, evaluate, exe, finish, folder, remove, sleep, start, targets, until } from './harness.mjs';

const got = [];
const server = createServer((q, r) => {
  got.push(`${q.url} ${q.headers.cookie ?? '-'}`);
  if (q.url === '/big') {
    r.writeHead(200, { 'content-disposition': 'attachment; filename="frog-e2e.bin"', 'content-type': 'application/octet-stream', 'content-length': 5e7 });
    return r.write(Buffer.alloc(9999));
  }
  r.setHeader('content-type', 'text/html');
  if (q.url === '/login') r.setHeader('set-cookie', 'who=frida; Max-Age=99999; Path=/');
  r.end(`<title>${q.url.slice(1)}</title><textarea style="position:fixed;left:0;top:0;width:300px;height:80px"></textarea><button style="position:fixed;left:0;top:100px;width:200px;height:60px">go</button>
    <script>window.born = Math.random(); if (location.pathname === '/pop') { open('/one-pop'); open('/two-pop'); }</script>`);
});
await new Promise(r => server.listen(0, r));
const at = p => `http://site.example:${server.address().port}/${p}`;
const tab = (p, profile = 'Default') => ({ url: p.startsWith('frog') ? p : at(p), title: p, profile, used: Math.floor(Date.now() / 1000) });
const win = (tabs, more = {}) => ({ active: 0, profile: 'Default', groups: [], tabs, ...more });

/// One Frog with its own profile folder, driven by messages rather than the real mouse.
async function frog(port, windows, settings = {}) {
  const dir = folder();
  const f = {
    dir,
    session: w => writeFileSync(join(dir, 'session.json'), JSON.stringify({ windows: w })),
    saved: () => JSON.parse(readFileSync(join(dir, 'session.json'), 'utf8')).windows.map(w => w.tabs.map(t => t.url.split('/').pop()).join(' ')).join(' | '),
    json: name => JSON.parse(readFileSync(join(dir, name), 'utf8')),
    ask: (path, js) => evaluate(port, path, js),
    loaded: path => until(path, () => evaluate(port, path, 'document.readyState === "complete"'), 30000),
    has: async path => (await targets(port)).some(t => t.url.includes(path)),
    again: (...a) => spawnSync(exe, [`--profile-dir=${dir}`, ...a], { timeout: 10000 }),
    drive: (...steps) => spawnSync('powershell', ['-NoProfile', '-File', join(import.meta.dirname, 'drive.ps1'), '-ProcessId', f.app.pid, ...steps], { encoding: 'utf8' }).stdout.trim(),
    async type(path, text) {
      const ws = new WebSocket((await targets(port)).find(t => t.url.includes(path)).webSocketDebuggerUrl);
      await new Promise(r => { ws.onopen = r; });
      const mouse = type => ['Input.dispatchMouseEvent', { type, x: 20, y: 20, button: 'left', clickCount: 1 }];
      for (const [method, params] of [mouse('mousePressed'), mouse('mouseReleased'), ['Input.insertText', { text }]]) { ws.send(JSON.stringify({ id: 1, method, params })); await sleep(80); }
      ws.close();
    },
    // A menu closes when another window comes to the front, such as one of the other Frog here.
    // Then it's opened again, as anyone would. `before` opens it.
    ui(steps, before) {
      let out;
      for (let i = 0; i < 4; i++) {
        before?.();
        out = spawnSync('powershell', ['-NoProfile', '-File', join(import.meta.dirname, 'ui.ps1'), '-ProcessId', f.app.pid, ...steps], { encoding: 'utf8' }).stdout.trim();
        if (!out.includes('nothing called')) break;
      }
      return out;
    },
    // Tabs are 36 apart.
    tabMenu: (i, ...steps) => f.ui(steps, () => f.drive(`rclick 90 ${Math.round((70 + 36 * i) * f.scale)}`, 'wait 200')),
    async asks(what, before) {
      let parts;
      for (let i = 0; i < 4; i++) { before(); parts = f.ui(['list']); if (parts.includes(what)) return; }
      throw new Error(`no question, but: ${parts}`);
    },
    up() { f.app = start(dir, port); },
    async stop() { f.app.kill(); await sleep(1200); },
    async end() { f.app.kill(); await sleep(500); await remove(dir); },
  };
  writeFileSync(join(dir, 'settings.json'), JSON.stringify({ welcomed: true, updates: false, sleep_secs: 600, version: '0.3.0', ...settings }));
  f.session(windows);
  f.up();
  f.scale = +spawnSync('powershell', ['-NoProfile', '-Command', "(Get-ItemProperty 'HKCU:\\Control Panel\\Desktop\\WindowMetrics').AppliedDPI / 96"], { encoding: 'utf8' }).stdout.replace(',', '.') || 1;
  return f;
}
const guarded = async (name, f) => { try { await f(); } catch (e) { await check(`${name}: run to the end`, () => { throw e; }); } };

const windows = () => guarded('windows', async () => {
  const f = await frog(9361, [win([tab('left1'), tab('left2')]), win([tab('right1'), tab('right2')])]);
  try {
    await f.loaded('/right1');
    await sleep(1200);
    await check('tabs of a closed window can be brought back', async () => {
      f.drive('close');
      await until('one window left', async () => !f.saved().includes('|'));
      const gone = f.saved().includes('left') ? 'right' : 'left';
      f.again('frog://history');
      await until('listed', () => f.ask('frog://history', `[1, 2].every(n => document.querySelector("#closed").innerText.includes('${gone}' + n))`));
    });
  } finally { await f.end(); }
});

const typing = () => guarded('typing', async () => {
  const f = await frog(9362, [win([tab('calm'), tab('letter'), tab('dl')], { active: 1 })]);
  try {
    await f.loaded('/letter');
    f.drive('size 1280 800');
    await f.type('/letter', 'a long letter to a frog');
    const text = 'a long letter to a frog', kept = async () => equal(await f.ask('/letter', 'document.querySelector("textarea").value'), text);
    let born;
    await check('closing a tab with typing in it asks first', async () => {
      born = await f.ask('/letter', 'born');
      await f.asks('What you typed here would be lost', () => f.tabMenu(1, 'press Close', 'wait 400'));
      f.drive('p:key 13', 'wait 300'); // Enter alone keeps it.
      await kept();
    });
    await check('putting it to sleep keeps what was typed', async () => {
      f.ui(['press calm*']);
      await f.loaded('/calm');
      f.tabMenu(1, 'press Put to Sleep*');
      await until('asleep', async () => f.ui(['list']).includes('letter, asleep'));
      f.ui(['press letter*']);
      await sleep(600);
      await kept();
      equal(await f.ask('/letter', 'born'), born);
    });
    await check('moving it to a new window keeps the very same page', async () => {
      f.tabMenu(1, 'press Move to New Window');
      await until('two windows', async () => f.saved().includes('|'));
      await sleep(500);
      equal(f.saved(), 'calm dl | letter');
      equal(await f.ask('/letter', 'born'), born);
      await kept();
    });
    await check('closing its window asks too, and then closes', async () => {
      await f.asks('What you typed here would be lost', () => f.drive('close letter*', 'wait 600'));
      f.ui(['press Close Window'], () => {});
      await until('closed', async () => !(await f.has('/letter')));
    });
    await check('a running download asks first', async () => {
      f.ui(['press dl*']);
      await f.loaded('/dl');
      await f.ask('/dl', 'location.href = "/big", 1');
      await until('started', async () => got.some(g => g.startsWith('/big')));
      await sleep(800);
      await f.asks('A download from here', () => f.drive('close', 'wait 600'));
      f.drive('p:key 27', 'wait 200');
      equal(f.app.exitCode, null);
    });
  } finally { await f.end(); }
});

const profiles = () => guarded('profiles', async () => {
  const three = ['Default', 'p2', 'p3'].map((id, i) => ({ id, name: `N${i}`, theme: 'lily' }));
  const f = await frog(9363, [win([tab('frog://settings')]), win([tab('login', 'p2')], { profile: 'p2' }), win([tab('login', 'p3')], { profile: 'p3' })], { profiles: three });
  const S = js => f.ask('frog://settings', js), ready = () => until('settings', () => S('typeof last !== "undefined" && !!last && !!$("clear").onclick'), 30000);
  const left = () => readdirSync(join(f.dir, 'engine/EBWebView')).filter(n => n.startsWith('WV2Profile_')).join();
  try {
    await ready();
    await until('logins', async () => got.filter(g => g.startsWith('/login')).length > 1);
    await sleep(3000);
    await f.stop();
    f.session([win([tab('frog://settings')])]);
    f.up();
    await ready();
    await check('a removed profile takes its data along, and only its own', async () => {
      const b = '[...document.querySelectorAll("#profiles button")].filter(b => /Remove|Delete/.test(b.textContent)).at(-1)';
      await S(`${b}.click()`);
      equal(await S('last.settings.profiles.length'), 3);
      await S(`${b}.click()`);
      await until('p3 deleted', async () => { equal(left(), 'WV2Profile_p2'); return true; });
    });
    await check('a new profile never gets the name of an old one', async () => {
      await S('$("add-profile").click()');
      equal(await until('added', () => S('last.settings.profiles.length === 3 && /^p[0-9a-f]{8,}$/.test(last.settings.profiles.at(-1).id)')), true);
    });
    await check('clearing everything reaches a profile that is not open', async () => {
      await S('$("clear").click(), $("clear").click()');
      await until('done', () => S('/^Cleared/.test($("clear-note").textContent)'), 30000);
      await f.stop();
      got.length = 0;
      f.session([win([tab('frog://settings')]), win([tab('visit', 'p2')], { profile: 'p2' })]);
      f.up();
      equal(await until('visit', async () => got.find(g => g.startsWith('/visit')), 30000), '/visit -');
    });
  } finally { await f.end(); }
});

const popups = () => guarded('popups', async () => {
  const f = await frog(9364, [win([tab('pop')])]);
  try {
    await f.loaded('/pop');
    f.drive('size 1280 800');
    await check('a blocked pop-up can be seen and opened', async () => {
      equal(await f.has('one-pop'), false);
      f.ui(['press 2 pop-ups blocked', 'press Open *one-pop']);
      await f.loaded('/one-pop');
      equal(await f.has('two-pop'), false);
    });
    await check('and allowed on that site from then on', async () => {
      f.ui(['press pop*', 'press 2 pop-ups blocked', 'toggle Always allow*']);
      await until('saved', async () => f.json('settings.json').popup_sites.length === 1);
      await f.ask('/pop', 'location.reload()').catch(() => {});
      await until('opened by itself', () => f.has('two-pop'));
    });
  } finally { await f.end(); }
});

// Two at a time: more than that and a small PC is measured, not Frog. A name runs only that part.
const all = { windows, popups, typing, profiles }, [, , , only] = process.argv;
if (only) await all[only]();
else await Promise.all([windows().then(popups).then(profiles), typing()]);
server.close();
server.closeAllConnections();
finish();
