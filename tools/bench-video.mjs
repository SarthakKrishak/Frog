// CPU used with several YouTube tabs open, for Frog and other browsers in turn.
// Every browser gets a fresh profile, the same tabs in the same order and the same autoplay
// setting. The last tab plays; the others are paused first, or keep playing with --all-playing.
// Usage: node tools/bench-video.mjs [--all-playing] [--seconds=25] [--rounds=1] [--quality=hd1080] [frog|frog-plain|chrome|brave|edge]...
// "frog-plain" is Frog with the video saver off.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { cpus, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const flags = process.argv.slice(2).filter(a => a.startsWith('--'));
const names = process.argv.slice(2).filter(a => !a.startsWith('--'));
const option = (name, or) => Number(flags.find(f => f.startsWith(`--${name}=`))?.split('=')[1] ?? or);
const all = flags.includes('--all-playing'), seconds = option('seconds', 25), rounds = option('rounds', 1);
const quality = flags.find(f => f.startsWith('--quality='))?.split('=')[1];
const VIDEOS = ['jNQXAC9IVRw', 'YE7VzlLtp-4', 'eRsGyueVLvQ', 'aqz-KE-bpKQ'].map(id => `https://www.youtube.com/watch?v=${id}`);
const P = [process.env.ProgramFiles, process.env['ProgramFiles(x86)'], process.env.LOCALAPPDATA];
const find = path => P.map(p => join(p, path)).find(existsSync);
const frog = ['release', 'fast'].map(d => resolve(import.meta.dirname, `../target/${d}/frog.exe`)).filter(existsSync).sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0];
const EXE = {
  frog: process.env.FROG ?? frog, 'frog-plain': process.env.FROG ?? frog,
  chrome: find('Google/Chrome/Application/chrome.exe'), brave: find('BraveSoftware/Brave-Browser/Application/brave.exe'), edge: find('Microsoft/Edge/Application/msedge.exe'),
};
const sleep = ms => new Promise(r => setTimeout(r, ms));

/** CPU seconds and private memory of a process and everything it started. */
function usage(pid) {
  const script = `$p=Get-CimInstance Win32_Process; $ids=@(${pid}); do { $n=$ids.Count; $ids=@($p | ? { $ids -contains $_.ParentProcessId -or $ids -contains $_.ProcessId } | % ProcessId) } while ($ids.Count -gt $n);
    $m=$p | ? { $ids -contains $_.ProcessId }; '{0} {1} {2}' -f (($m | % { $_.KernelModeTime + $_.UserModeTime } | measure -Sum).Sum / 1e7), (($m | measure PrivatePageCount -Sum).Sum / 1MB), [DateTime]::UtcNow.Ticks`;
  const [cpu, mb, ticks] = execFileSync('powershell', ['-NoProfile', '-Command', script]).toString().trim().split(' ').map(s => Number(s.replace(',', '.')));
  return { cpu, mb, at: ticks / 1e7 };
}

async function measure(name, port) {
  const dir = mkdtempSync(join(tmpdir(), 'frog-video-')), isFrog = name.startsWith('frog');
  if (isFrog) writeFileSync(join(dir, 'settings.json'), JSON.stringify({ welcomed: true, video_saver: name === 'frog' }));
  const args = ['--autoplay-policy=no-user-gesture-required', `--remote-debugging-port=${port}`];
  const env = { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: args.join(' ') };
  const open = url => spawn(EXE[name], isFrog ? [`--profile-dir=${dir}`, url] : [`--user-data-dir=${dir}`, '--no-first-run', '--no-default-browser-check', '--window-size=1280,840', ...args, url], { env, stdio: 'ignore' });
  const evaluate = async (id, expression) => {
    const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json().catch(() => []);
    const t = pages.find(t => t.type === 'page' && t.url.includes(id));
    if (!t) return;
    const ws = new WebSocket(t.webSocketDebuggerUrl);
    try {
      await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
      const reply = new Promise(r => { ws.onmessage = m => r(JSON.parse(m.data)); });
      ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, returnByValue: true, awaitPromise: true, userGesture: true } }));
      return (await Promise.race([reply, sleep(3000)]))?.result?.result?.value;
    } finally { ws.close(); }
  };
  const app = open(VIDEOS[0]);
  try {
    for (const [i, url] of VIDEOS.entries()) {
      const id = url.split('v=')[1];
      if (i) open(url);
      let playing = false;
      for (let n = 0; n < 60 && !playing; n++) {
        await sleep(500);
        playing = await evaluate(id, `(()=>{const v=document.querySelector('video');if(v&&v.paused)v.play().catch(()=>{});return !!v&&v.currentTime>1.5&&!document.querySelector('.ad-showing')})()`).catch(() => false);
      }
      if (!playing) throw new Error(`video ${i + 1} didn't play`);
      if (!all && i < VIDEOS.length - 1) await evaluate(id, "document.querySelector('video').pause()");
    }
    const last = VIDEOS.at(-1).split('v=')[1];
    if (quality) await evaluate(last, `document.querySelector('#movie_player').setPlaybackQualityRange('${quality}','${quality}')`);
    await sleep(8000);
    const state = `(()=>{const v=document.querySelector('video'),q=v.getVideoPlaybackQuality(),s=document.querySelector('#movie_player').getStatsForNerds?.()||{};return{time:v.currentTime,size:v.videoWidth+'x'+v.videoHeight,frames:q.totalVideoFrames,dropped:q.droppedVideoFrames,codecs:s.codecs}})()`;
    const a = usage(app.pid), sa = await evaluate(last, state);
    await sleep(seconds * 1000);
    const b = usage(app.pid), sb = await evaluate(last, state);
    return { browser: name, 'CPU %': +((b.cpu - a.cpu) / (b.at - a.at) / cpus().length * 100).toFixed(1), 'memory MB': Math.round(b.mb), played: +(sb.time - sa.time).toFixed(1), size: sb.size, fps: Math.round((sb.frames - sa.frames) / (sb.time - sa.time)), dropped: sb.dropped - sa.dropped, codecs: sb.codecs };
  } finally {
    // The process this script started, and its children.
    try { execFileSync('taskkill', ['/pid', String(app.pid), '/t', '/f'], { stdio: 'ignore' }); } catch {}
    for (let n = 0; n < 20; n++) { await sleep(300); try { rmSync(dir, { recursive: true, force: true }); break; } catch {} }
  }
}

const results = [];
for (let r = 0; r < rounds; r++) {
  for (const [i, name] of (names.length ? names : ['frog', 'chrome', 'brave']).entries()) {
    try { results.push(await measure(name, 9600 + r * 10 + i)); } catch (e) { results.push({ browser: name, error: e.message }); }
    console.log(JSON.stringify(results.at(-1)));
    await sleep(1500);
  }
}
console.table(results);
process.exit();
