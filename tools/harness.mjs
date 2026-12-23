// Shared by the end-to-end suites: launching Frog and driving its pages over DevTools.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

export const exe = resolve(process.argv[2] ?? join(import.meta.dirname, '../target/fast/frog.exe'));
export const sleep = ms => new Promise(r => setTimeout(r, ms));
export const folder = () => mkdtempSync(join(tmpdir(), 'frog-e2e-'));
export async function until(what, f, ms = 15000) {
  const end = Date.now() + ms;
  let last = '';
  for (;;) {
    const v = await f().catch(e => { last = ` (${e.message})`; });
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out: ${what}${last}`);
    await sleep(100);
  }
}
// The engine takes a moment to let go of its files after Frog is killed.
export const remove = dir => until('profile removed', async () => { rmSync(dir, { recursive: true, force: true }); return true; }, 15000)
  .catch(() => console.log(`left behind: ${dir}`));

export const start = (dir, port, args = [], env = {}) => {
  const app = spawn(exe, [`--profile-dir=${dir}`, ...args], {
  stdio: ['ignore', 'ignore', 'pipe'],
  // Not localhost: EasyList turns element hiding off there.
  env: { ...process.env, ...env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --host-resolver-rules="MAP *.example 127.0.0.1"` },
});
  let said = '';
  app.stderr.on('data', d => { said = (said + d).slice(-2000); });
  // One that was killed by a test has a signal instead of a code.
  app.on('exit', code => { if (code) console.log(`      Frog ended with ${code}: ${said}`); else if (code === 0) console.log('      (Frog closed)'); });
  return app;
};
export const targets = async port => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter(t => t.type === 'page');
export async function evaluate(port, path, expression) {
  const t = (await targets(port)).find(t => t.url.includes(path));
  if (!t) return undefined;
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  try {
    // A page that never answers must fail a check by name, not hang the suite.
    const quiet = new Promise((_, no) => setTimeout(no, 5000, new Error(`no answer from ${t.url}`)).unref());
    await Promise.race([new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; }), quiet]);
    const ask = expression => {
      const reply = Promise.race([new Promise(r => { ws.onmessage = m => r(JSON.parse(m.data)); }), quiet]);
      ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, awaitPromise: true, returnByValue: true } }));
      return reply;
    };
    // A tab lists its new address while the blank page before it is still there. That page
    // reports itself complete, and a reply sent while it is being replaced is lost.
    if (!(await ask('location.href')).result?.result?.value?.includes(path)) return undefined;
    const { result, error } = await ask(expression);
    const wrong = error?.message ?? result.exceptionDetails?.exception?.description;
    if (wrong) throw new Error(`${t.url}: ${wrong.split('\n')[0]}`);
    return result.result.value;
  } finally { ws.close(); }
}

let failed = 0;
export async function check(name, f) {
  const t = Date.now();
  try { await f(); console.log(`ok    ${name} (${Date.now() - t}ms)`); }
  catch (e) { failed++; console.log(`FAIL  ${name}: ${e.message}`); }
}
export const equal = (got, want) => { if (got !== want) throw new Error(`got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`); };
export function finish() {
  console.log(failed ? `${failed} failed` : 'all passed');
  process.exit(failed ? 1 : 0);
}
