// End-to-end checks against the real app. Launches Frog with a throwaway profile and a local
// test site, and drives pages over the DevTools protocol.
// Usage: node tools/e2e.mjs [path to frog.exe]
import { once } from 'node:events';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { join } from 'node:path';
import * as h from './harness.mjs';
const { check, equal, folder, remove, sleep, until } = h;

const profile = folder();
const cdp = 9444;

// ---- Test site ----
const AD = 'https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js';
const ticks = {};
const site = createServer((req, res) => {
  const url = new URL(req.url, 'http://x');
  if (url.pathname === '/tick') { ticks[url.searchParams.get('t')] = (ticks[url.searchParams.get('t')] ?? 0) + 1; return res.end(); }
  if (url.pathname === '/ok.js') { res.setHeader('content-type', 'text/javascript'); return res.end('window.okLoaded = true'); }
  if (url.pathname === '/never') return; // Leaves the page loading for good.
  res.setHeader('content-type', 'text/html');
  // A strict CSP must not stop element hiding.
  if (url.pathname === '/csp') res.setHeader('content-security-policy', "style-src 'none'");
  const port = site.address().port;
  const probe = `<script>window.ad='pending'</script><script src="${AD}" onload="ad='loaded'" onerror="ad='blocked'"></script>`;
  res.end({
    '/ads': `<title>ads</title><script src="/ok.js"></script>${probe}<div class="ad-slot" id="slot">AD</div><p id="text">content</p>
      <script>addEventListener('message', e => window.frameAd = e.data)</script><iframe src="http://127.0.0.1:${port}/frame"></iframe>`,
    '/frame': `${probe}<script>onload = () => parent.postMessage(ad, '*')</script>`,
    '/csp': `<title>csp</title><div class="ad-slot" id="slot">AD</div>`,
    '/ticker': `<title>ticker</title><script>setInterval(() => fetch('/tick?t=' + location.hash.slice(1)), 100)</script>`,
    '/stuck': `<title>stuck</title><script>setInterval(() => fetch('/tick?t=stuck'), 100)</script><img src="/never">`,
    '/popup': `<title>popup</title><script>window.got = window.open('/other') === null ? 'blocked' : 'opened'</script>`,
    '/escape': `<title>escape</title><script>try { location.href = 'frog://settings' } catch (e) {}</script>`,
  }[url.pathname] ?? `<title>${url.pathname.slice(1)}</title><body style="background: rgb(10, 20, 30)">page</body>`);
});
await new Promise(r => site.listen(0, r));
// Not localhost: EasyList turns element hiding off there.
const at = path => `http://site.example:${site.address().port}${path}`;

// ---- App ----
let app;
const launch = (...args) => h.start(profile, cdp, args);
const targets = () => h.targets(cdp);
const evaluate = (path, js) => h.evaluate(cdp, path, js);
const open = path => launch(at(path)); // A second launch hands its URL to the first.

// Runs in its own instance, alongside the rest.
async function settingsPage() {
  const dir = folder();
  const read = () => JSON.parse(readFileSync(join(dir, 'settings.json'), 'utf8'));
  writeFileSync(join(dir, 'session.json'), JSON.stringify({ windows: [{ active: 0, tabs: [{ url: 'frog://settings', title: 'Settings' }] }] }));
  const app = h.start(dir, cdp + 1);
  const ask = js => h.evaluate(cdp + 1, 'frog://settings', js);
  try {
    await check('settings page is styled and filled in', () => until('settings', () => ask("document.styleSheets[0]?.cssRules.length > 5 && document.querySelector('[data-key=shields]').checked")));
    await check('changing a setting is saved', async () => {
      const box = "document.querySelector('[data-key=shields]')";
      await ask(`${box}.click()`);
      await until('saved', async () => read().shields === false);
    });
  } finally {
    app.kill();
    await remove(dir);
  }
}

const settings = settingsPage().catch(e => check('settings', () => { throw e; }));
try {
  mkdirSync(profile, { recursive: true });
  writeFileSync(join(profile, 'settings.json'), JSON.stringify({ sleep_secs: 5 }));
  const t0 = Date.now();
  app = launch(at('/ads'));
  await check('first page loads', async () => { await until('page', () => evaluate('/ads', 'document.readyState === "complete" && ad !== "pending"')); });
  console.log(`      cold start to loaded page: ${Date.now() - t0}ms`);
  // The very first page on a fresh profile, so this also covers start-up races.
  await Promise.all([
    check('ad script blocked in page', async () => equal(await evaluate('/ads', 'ad'), 'blocked')),
    check('ad script blocked in cross-site iframe', async () => equal(await until('frame', () => evaluate('/ads', 'window.frameAd')), 'blocked')),
    check('ordinary script allowed', async () => equal(await evaluate('/ads', 'window.okLoaded'), true)),
    check('ad slot hidden, content shown', () => until('hidden', () => evaluate('/ads', 'getComputedStyle(slot).display === "none" && getComputedStyle(text).display !== "none"'))),
  ]);

  open('/ticker#a');
  await until('ticker', async () => ticks.a > 3);
  open('/stuck');
  await until('stuck page', async () => ticks.stuck > 3);
  for (const p of ['/csp', '/popup', '/escape']) { open(p); await until(p, () => evaluate(p, 'document.readyState === "complete"')); }
  await Promise.all([
    check('element hiding survives a strict CSP', () => until('hidden', () => evaluate('/csp', 'getComputedStyle(slot).display === "none"'))),
    check('unrequested pop-up blocked', async () => equal(await evaluate('/popup', 'got'), 'blocked')),
    check('web page cannot open frog:// pages', async () => { await sleep(500); equal((await targets()).some(t => t.url.startsWith('frog:')), false); }),
    check('background tab goes to sleep', async () => {
      await until('sleep', async () => { const n = ticks.a; await sleep(700); return ticks.a === n; }, 20000);
    }),
    check('a page that never finishes loading still sleeps', async () => {
      equal(await evaluate('/stuck', 'document.readyState'), 'interactive');
      await until('sleep', async () => { const n = ticks.stuck; await sleep(700); return ticks.stuck === n; }, 20000);
    }),
  ]);

  await check('session is restored without loading old tabs', async () => {
    await until('session saved', async () => existsSync(join(profile, 'session.json')) && readFileSync(join(profile, 'session.json'), 'utf8').includes('/escape'));
    // As after a crash: no goodbye, and an immediate restart.
    app.kill();
    await once(app, 'exit');
    app = launch(at('/again'));
    await until('page', () => evaluate('/again', 'document.readyState === "complete"'));
    await until('only the new tab is live', async () => (await targets()).length === 1);
    await until('all tabs kept', async () => JSON.parse(readFileSync(join(profile, 'session.json'), 'utf8')).windows[0].tabs.length === 7);
  });
} catch (e) {
  await check('run to the end', () => { throw e; });
} finally {
  await settings;
  app?.kill();
  site.close();
  site.closeAllConnections();
  await remove(profile);
}
h.finish();
