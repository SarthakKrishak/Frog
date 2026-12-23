// Checks that the CPU budget holds with pages that never rest.
// Usage: node tools/budget.mjs [path to frog.exe]
import { createServer } from 'node:http';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { check, finish, folder, remove, sleep, start, until, targets } from './harness.mjs';

const page = `<title>Busy</title><h1>Busy</h1><script>for(let i=0;i<2;i++)new Worker(URL.createObjectURL(new Blob(['for(;;);'])));setInterval(()=>{const e=performance.now()+15;while(performance.now()<e);},20)</script>`;
const server = createServer((q, r) => { r.setHeader('content-type', 'text/html'); r.end(page); }).listen(0, '127.0.0.1');
await until('server', async () => server.address());
const at = i => `http://busy${i}.example:${server.address().port}/`;

// Processor time of Frog and everything it started, in seconds.
const time = pid => Number(execFileSync('powershell', ['-NoProfile', '-Command', `$all=Get-CimInstance Win32_Process|Select ProcessId,ParentProcessId,KernelModeTime,UserModeTime;$ids=@(${pid});do{$n=$ids.Count;$ids=@($all|?{$ids -contains $_.ProcessId -or $ids -contains $_.ParentProcessId}|%{$_.ProcessId})}while($ids.Count -ne $n);($all|?{$ids -contains $_.ProcessId}|%{$_.KernelModeTime+$_.UserModeTime}|Measure-Object -Sum).Sum/1e7`], { encoding: 'utf8' }));
const cores = (await import('node:os')).cpus().length;

async function share(limit, port) {
  const dir = folder();
  writeFileSync(join(dir, 'settings.json'), JSON.stringify({ welcomed: true, updates: false, cpu_limit: limit, sleep_secs: 0 }));
  writeFileSync(join(dir, 'session.json'), JSON.stringify({ windows: [{ tabs: [{ url: at(1), title: '' }], active: 0, bounds: null }] }));
  const app = start(dir, port);
  try {
    await until('page', async () => (await targets(port)).some(t => t.title === 'Busy'));
    await sleep(11000);
    const [from, a] = [Date.now(), time(app.pid)];
    await sleep(8000);
    const b = time(app.pid);
    return (b - a) / ((Date.now() - from) / 1000) / cores * 100;
  } finally { app.kill(); await remove(dir); }
}

let free;
await check('without a limit', async () => { free = await share(0, 9471); console.log(`      ${free.toFixed(1)}%`); if (free < 25) throw new Error('the page is not busy enough to tell'); });
await check('held to 20%', async () => { const got = await share(20, 9472); console.log(`      ${got.toFixed(1)}%`); if (got > 22) throw new Error(`${got.toFixed(1)}%`); });
server.close();
finish();
