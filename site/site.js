'use strict';
const $ = (q, from = document) => from.querySelector(q), $$ = (q, from = document) => [...from.querySelectorAll(q)];
const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;

// ---- Water ---------------------------------------------------------------------------------
// Rings on the pond. Nothing is drawn, and no timer runs, unless a ring is moving on screen.
const water = (() => {
  const canvas = $('#water'), none = { ring() {}, stir() {}, frames: () => 0 };
  if (!canvas || calm) return none;
  const c = canvas.getContext('2d'), rings = [];
  let w = 0, h = 0, seen = true, going = 0, last = 0, next = 0, level = 0, drawn = [];
  const size = () => { const r = canvas.getBoundingClientRect(), k = Math.min(devicePixelRatio, 1.5); [w, h] = [r.width, r.height]; canvas.width = w * k; canvas.height = h * k; c.setTransform(k, 0, 0, k, 0, 0); };
  const draw = now => {
    going = 0;
    if (!seen || document.hidden) return;
    if (now - last > 30) {
      last = now;
      if (level && now > next) { next = now + 300 + Math.random() * 420; ring(w * (.2 + Math.random() * .6), h * (.12 + Math.random() * .5), .4 + Math.random() * .7); }
      c.clearRect(0, 0, w, h);
      for (let i = rings.length; i--;) {
        const o = rings[i], t = (now - o.at) / o.life;
        if (t >= 1) { rings.splice(i, 1); continue; }
        for (const [lag, soft] of [[0, 1], [.16, .5]]) {
          const u = t - lag; if (u <= 0) continue;
          const r = o.size * (1 - (1 - u) ** 2.2), a = (1 - u) ** 1.7 * .4 * soft * o.power;
          c.lineWidth = 2.4 * (1 - u) + .5;
          c.strokeStyle = `rgba(236,255,205,${a})`; c.beginPath(); c.arc(o.x, o.y, r, 0, 7); c.stroke();
          c.strokeStyle = `rgba(9,52,24,${a * .5})`; c.beginPath(); c.arc(o.x + 1.5, o.y + 2.5, r, 0, 7); c.stroke();
        }
      }
      drawn.push(now); if (drawn.length > 90) drawn = drawn.slice(-60);
    }
    if (rings.length || level) going = requestAnimationFrame(draw);
  };
  const wake = () => { if (!going) going = requestAnimationFrame(draw); };
  const ring = (x, y, power = 1) => { if (rings.length < 16) rings.push({ x, y, power, at: performance.now(), life: 2300 + power * 700, size: 60 + power * 130 }); wake(); };
  new ResizeObserver(size).observe(canvas); size();
  new IntersectionObserver(([e]) => { seen = e.isIntersecting; if (seen) wake(); }).observe(canvas);
  document.addEventListener('visibilitychange', wake);
  let mx = 0, my = 0;
  $('.hero').addEventListener('pointermove', e => {
    if (e.pointerType === 'touch' || e.target.closest('#demo')) return;
    if (Math.hypot(e.clientX - mx, e.clientY - my) < 90) return;
    [mx, my] = [e.clientX, e.clientY]; const r = canvas.getBoundingClientRect(); ring(mx - r.left, my - r.top, .34);
  }, { passive: true });
  return {
    ring,
    at(el, power) { const r = canvas.getBoundingClientRect(), b = el.getBoundingClientRect(); ring(b.left + b.width / 2 - r.left, b.top + b.height / 2 - r.top, power); },
    stir(n) { level = n; if (n) wake(); },
    frames: () => { const now = performance.now(); return Math.round(drawn.filter(t => now - t < 2000).length / 2); },
  };
})();

// ---- What this page cost, in its own footer ----
addEventListener('load', () => setTimeout(() => {
  const files = [performance.getEntriesByType('navigation')[0], ...performance.getEntriesByType('resource')].filter(Boolean), away = files.filter(f => new URL(f.name).origin !== location.origin).length;
  const kb = Math.round(files.reduce((n, f) => n + (f.encodedBodySize || 0), 0) / 1024), el = $('#self');
  if (el && kb) el.textContent = `This page took ${files.length} files and ${kb} KB, ${away ? `${away} from other sites` : 'nothing from other sites'}, and ${document.cookie ? 'uses' : 'no'} cookies.`;
}, 600));

// ---- Download: what an unsigned file runs into, before it does ------------------------------
{
  // Pages made before the newest release still offer the one they knew, with its own checksum.
  let asked;
  const latest = () => asked ??= fetch('/api/release').then(r => r.ok ? r.json() : null).then(now => {
    if (!now) return;
    const is = { version: now.version, size: `${(now.size / 1e6).toFixed(1)} MB`, sha: now.sha256 };
    $$('[data-of]').forEach(el => { el.textContent = is[el.dataset.of]; });
    $$('a[href^="https:"][href$="/FrogSetup.exe"]').forEach(a => { a.href = a.href.replace(/\/v[^/]+(?=\/FrogSetup\.exe$)/, `/v${now.version}`); });
  }).catch(() => {});
  if ($('.facts')) latest();
  const box = $('#get');
  if (box?.showModal) {
    const title = $('#get-title'), text = $('#get-text'), go = $('#get-go');
    // Someone reading on a phone or a Mac can't install it there.
    const was = /Windows/.test(navigator.userAgent) ? [title.textContent, text.textContent] : ['Frog runs on Windows PCs', 'Open this page on a PC with Windows 10 or 11 to install it. Frog isn\'t code-signed yet, so Windows may warn you or hold it back there. You can go ahead as shown here. Signing is coming soon.'];
    $$('[data-get]').forEach(a => a.addEventListener('click', e => {
      if (e.ctrlKey || e.shiftKey || e.metaKey) return;
      e.preventDefault(); latest(); [title.textContent, text.textContent] = was; $('span', go).textContent = 'Download anyway'; box.showModal();
    }));
    go.addEventListener('click', () => { title.textContent = 'Frog is on its way'; text.textContent = 'Open FrogSetup.exe from your Downloads folder. If you\'re warned or blocked, this is what to choose.'; $('span', go).textContent = 'Download again'; });
    box.addEventListener('click', e => { if (e.target === box) box.close(); });
  }
}

// The bar is clear over the pond and turns to paper once you scroll.
const paper = () => document.body.classList.toggle('past', scrollY > 24);
addEventListener('scroll', paper, { passive: true }); paper();
$$('#menu a').forEach(a => a.addEventListener('click', () => $('#menu').hidePopover?.()));
$$('.exts .switch').forEach(b => b.addEventListener('click', () => b.setAttribute('aria-checked', b.getAttribute('aria-checked') !== 'true')));
const press = (all, one) => all.forEach(b => b.setAttribute('aria-pressed', b === one));

if ($('.hero')) {
  // ---- Tabs over time ----
  const tabs = [['Inbox', '#d2495f', 'M3 4h10v8H3z', .3, 164], ['Rain on leaves', '#1f8f98', 'M6 3h7v3H8v6a2 2 0 1 1-2-2z', .8, 142, 'Playing sound'], ['Launch board', '#8a5bd6', 'M3 3h3v10H3zM7 3h3v6H7zM11 3h3v8h-3z', .5, 188], ['Three days by the lakes', '#d9803a', 'm2 13 4-7 3 4 2-2 3 5z', .2, 131], ['Walking boots', '#4a6fd0', 'M4 3h4v5l5 2v3H4z', .9, 212], ['Dawn at the reed beds', '#2f8f5b', 'M3 12C3 6 6 3 13 3c0 6-3 9-10 9z', .2, 118], ['Letter to Rowan', '#5d6b64', 'm3 13 1-3 7-7 2 2-7 7z', .1, 96, 'Unsent typing'], ['Pond map', '#c8553d', 'M8 1a5 5 0 0 0-5 5c0 4 5 9 5 9s5-5 5-9a5 5 0 0 0-5-5z', 4.6, 386], ['Lake photos', '#c78a12', 'M7 2h2v6h3l-4 4-4-4h3zM3 13h10v1.5H3z', .6, 174, 'Downloading'], ['Train times', '#33539e', 'M4 2h8a1 1 0 0 1 1 1v8H3V3a1 1 0 0 1 1-1zM4 12h2l-1 2H3zM10 12h2l1 2h-2z', .7, 143], ['Recipes', '#b8562b', 'M3 7h10a5 5 0 0 1-10 0zM5 2h1v3H5zM8 2h1v3H8zM11 2h1v3h-1z', 1.1, 236], ['Weather', '#2b83c6', 'M5 13a3 3 0 0 1 0-6 4 4 0 0 1 7.500 1A2.500 2.500 0 0 1 12 13z', .8, 171]];
  const list = $('#tabs'), time = $('#time'), say = $('#time-say'), busy = t => t[5] === 'Playing sound' || t[5] === 'Downloading';
  list.innerHTML = tabs.map(([name, color, icon]) => `<li><i class="fav" style="background:${color}"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="${icon}"/></svg></i><div><b>${name}</b><small></small></div><em></em></li>`).join('');
  // The first two fifths are a minute, the rest runs to 45.
  const seconds = v => v <= 40 ? v / 40 * 60 : 60 + ((v - 40) / 60) ** 1.5 * 2640;
  const late = i => i * 5 % 12, state = (t, i, s) => busy(t) ? 'awake' : s >= 1800 + late(i) * 16 && !t[5] ? 'freed' : s >= 30 + late(i) * 1.1 ? 'frozen' : 'awake';
  const sum = (s, f) => tabs.reduce((n, t, i) => n + f(t, state(t, i, s)), 0), memory = s => sum(s, (t, x) => x === 'freed' ? 0 : t[4]), cpu = s => sum(s, (t, x) => x === 'awake' ? t[3] : 0);
  const most = memory(0), busiest = cpu(0), points = (f, high, size) => Array.from({ length: 401 }, (_, i) => `${i * 2.5} ${(196 - f(seconds(i / 4)) / high * size).toFixed(1)}`);
  // Rounded off a little: a slope reads better than a staircase.
  const soft = f => s => { let n = 0; for (let k = 0; k < 40; k++) n += f(s * (1 - k * .008)); return n / 40; };
  const m = points(soft(memory), most, 118), p = points(soft(cpu), busiest, 60);
  $('#curve').innerHTML = `<defs><linearGradient id="cg" x1="0" y1="0" x2="0" y2="1"><stop stop-color="#a5d95a" stop-opacity=".42"/><stop offset="1" stop-color="#a5d95a" stop-opacity=".04"/></linearGradient></defs><path class="fill" d="M0 196L${m.join('L')}L1000 196Z"/><path class="line" d="M${m.join('L')}"/><path class="line cpu" d="M${p.join('L')}"/><path class="base" d="M0 196H1000"/>`;
  const settle = () => {
    const s = seconds(+time.value); let awake = 0, freed = 0;
    $('.scrub').style.setProperty('--at', `${time.value}%`);
    tabs.forEach((t, i) => {
      const li = list.children[i], x = state(t, i, s); li.dataset.s = x; awake += x === 'awake'; freed += x === 'freed';
      $('small', li).textContent = busy(t) ? t[5] : x === 'freed' ? 'Memory freed' : x === 'frozen' ? (t[5] ? 'Frozen, typing kept' : 'Frozen') : 'Awake';
      $('em', li).textContent = x === 'freed' ? '0 MB' : `${t[4]} MB`;
    });
    const clock = s < 100 ? `${Math.round(s)} seconds` : `${Math.round(s / 60)} minutes`;
    time.setAttribute('aria-valuetext', clock);
    $('#r-cpu').textContent = `${cpu(s).toFixed(1)}%`; $('#r-mem').textContent = `${memory(s).toLocaleString('en')} MB`;
    say.textContent = s < 1 ? 'You\'ve just moved on. All 12 are still awake.' : awake === 12 ? `${clock} on, they're hidden but still awake.` : !freed ? `${clock} on, ${12 - awake} are frozen and use no CPU.` : `${clock} on, ${freed} ${freed > 1 ? 'have given their' : 'has given its'} memory back. They reload when you return.`;
  };
  time.addEventListener('input', settle); settle();

  // ---- The page under the ads ----
  const art = '<svg class="hills" viewBox="0 0 500 128" preserveAspectRatio="xMidYMid slice"><path fill="#bcd9d2" d="M0 0h500v128H0z"/><circle cx="392" cy="34" r="19" fill="#fff6d8"/><path fill="#7fa893" d="M0 70 70 40l70 24 90-40 110 46 70-24 90 30v82H0z"/><path fill="#2f5f4b" d="M0 92c90-26 160-10 230 0s170 12 270-12v48H0z"/><path fill="#8a5a3c" d="M96 50h58v44H96z"/><path fill="#5f3a26" d="m88 52 37-26 37 26z"/><path fill="#f3dfa8" d="M108 62h10v12h-10zM130 62h10v12h-10z"/><path fill="#6fb0b4" d="M0 104h500v24H0z"/><path stroke="#fff" stroke-opacity=".5" stroke-width="1.500" d="M40 112h60M190 118h80M350 110h70"/></svg>';
  const story = '<h3>Otters return to the old mill</h3><p class="by">By the river desk, 4 minute read</p>' + art + '<p>Two were seen at dusk on Tuesday, sliding off the weir as if they had never been away.</p>', rest = '<p>The mill pond was drained in the spring. What came back with the water surprised everyone who had voted against refilling it.</p><p>Volunteers have asked walkers to keep to the east bank until the reeds have grown in.</p>';
  const top = '<div class="top"><b>The Daily Marsh</b><span>Wednesday</span></div>';
  $('#sheet-clear').innerHTML = `<div class="paper">${top}<div class="cols" style="grid-template-columns:1fr">${'<div>' + story + rest + '</div>'}</div></div>`;
  $('#sheet-ads').innerHTML = `<div class="paper"><div class="adv a">MEGA SALE! ENDS TODAY<small>Click before it's gone</small></div>${top}<div class="cols"><div>${story}<div class="adv d">You won't believe these ponds</div>${rest}</div><div><div class="adv b">HOT DEALS NEAR YOU<u>SHOP NOW</u></div><div class="adv c">Play now, it's free*</div></div></div></div><div class="nag">We and our 846 partners value your privacy<b>Options</b><b>Accept all</b></div>`;
  const glass = $('#glass'), all = $('#lens-all'); let at = [72, 45];
  const put = (x, y) => { at = [Math.max(4, Math.min(96, x)), Math.max(6, Math.min(94, y))]; glass.style.setProperty('--x', `${at[0]}%`); glass.style.setProperty('--y', `${at[1]}%`); };
  const follow = e => { const r = glass.getBoundingClientRect(); put((e.clientX - r.left) / r.width * 100, (e.clientY - r.top) / r.height * 100); };
  glass.addEventListener('pointermove', follow); glass.addEventListener('pointerdown', follow);
  glass.addEventListener('keydown', e => { const d = { ArrowLeft: [-5, 0], ArrowRight: [5, 0], ArrowUp: [0, -6], ArrowDown: [0, 6] }[e.key]; if (d) { e.preventDefault(); put(at[0] + d[0], at[1] + d[1]); } });
  all.addEventListener('click', () => all.setAttribute('aria-checked', glass.classList.toggle('all')));

  // ---- Small working pieces ----
  $$('[data-side]').forEach((b, _, both) => b.addEventListener('click', () => { press(both, b); const el = $('#place'); el.classList.toggle('top', b.dataset.side === 'top'); el.replaceChildren(...[...el.children].map(x => x.cloneNode(true))); }));
  $$('#swatches button').forEach((b, _, every) => b.addEventListener('click', () => { press(every, b); const el = $('#who2'); for (const k of ['--a', '--b', '--c']) el.style.setProperty(k, b.style.getPropertyValue(k)); $('p b', el).textContent = b.dataset.name; }));

  // ---- An update, played through ----
  const toast = $('#toast'), said = { offer: ['A new Frog is here', 'Takes a moment. Your tabs come back.', 'Update'], getting: ['Getting the new Frog', 'Downloading, then checking the file…', ''], done: ['You\'re up to date', 'Your tabs are where you left them.', 'Show me again'], later: ['Next time, then', 'It stays in the menu until you want it.', 'Show me again'] };
  const tell = step => { toast.dataset.step = step === 'later' ? 'done' : step; [$('b', toast).textContent, $('p', toast).textContent, $('.yes', toast).textContent] = said[step]; if (step === 'getting') { $('.run i', toast).getBoundingClientRect(); setTimeout(tell, calm ? 900 : 2300, 'done'); } };
  $('.yes', toast).addEventListener('click', () => tell(toast.dataset.step === 'offer' ? 'getting' : 'offer')); $('.no', toast).addEventListener('click', () => tell('later')); tell('offer');
}
