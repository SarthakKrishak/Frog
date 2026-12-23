'use strict';
// A working model of Frog for the homepage. Its pages and figures are made up; what the
// buttons do is what they do in the browser.
(() => {
  const root = $('#demo');
  if (!root) return;

  const G = {
    side: 'M3 4h14v12H3zM8 4v12', back: 'M12 4 6 10l6 6', fwd: 'm8 4 6 6-6 6', turn: 'M16 10a6 6 0 1 1-2-4.5M14.5 2.5v3.4H11', shield: 'M10 2.5 16 5v5c0 3.8-2.6 6.400-6 7.500C6.600 16.400 4 13.800 4 10V5z', split: 'M3.500 4h5.500v12H3.500zM11 4h5.500v12H11z', use: 'M4.500 3h11A1.500 1.500 0 0 1 17 4.500v11a1.500 1.500 0 0 1-1.500 1.500h-11A1.500 1.500 0 0 1 3 15.500v-11A1.500 1.500 0 0 1 4.500 3zM5.500 10.500h2l1.400-3.500 2.200 6 1.300-2.500h2.100', plus: 'M10 4v12M4 10h12', sound: 'M3.500 8v4H6l4 3V5L6 8zM13 7.500a4 4 0 0 1 0 5', find: 'M9 3.500a5.500 5.500 0 1 0 0 11 5.500 5.500 0 0 0 0-11zM13 13l4 4', down: 'm6 8 4 4 4-4', moon: 'M15.500 12A6.500 6.500 0 0 1 8 4.500a6.500 6.500 0 1 0 7.500 7.500z', gear: 'M10 7a3 3 0 1 0 0 6 3 3 0 0 0 0-6M10 2.500v2M10 15.500v2M2.500 10h2M15.500 10h2M4.700 4.700l1.400 1.400M13.900 13.900l1.400 1.400M15.300 4.700l-1.400 1.400M6.100 13.900l-1.400 1.400', screen: 'M3 4.500h14v9H3zM8 17h4' };
  const g = name => `<svg class="g" viewBox="0 0 20 20" aria-hidden="true"><path d="${G[name]}"/></svg>`;
  const art = (a, b, c) => `<svg class="art" viewBox="0 0 800 300" preserveAspectRatio="xMidYMid slice" aria-hidden="true"><rect width="800" height="300" fill="${a}"/><circle cx="600" cy="84" r="42" fill="#fff8dc" opacity=".9"/><path d="M0 190 130 100 230 160 360 60 520 180 640 110 800 200V300H0Z" fill="${c}" opacity=".55"/><path d="M0 220 170 150 330 210 500 140 680 210 800 175V300H0Z" fill="${c}" opacity=".88"/><path fill="${b}" d="M0 238h800v62H0z"/></svg>`;
  const MAP = '<svg class="map" viewBox="0 0 900 640" preserveAspectRatio="xMidYMid slice" role="img" aria-label="A map of a pond"><rect width="900" height="640" fill="#dfeccb"/><g fill="none" stroke="#c9dcae" stroke-width="2"><path d="M-20 90C150 20 320 130 490 60s290 0 430 60M-20 560c190-60 360 60 520 0s300-10 420 30"/></g><path d="M130 250c30-90 180-110 290-60s210-40 280 60-30 200-150 220-140-40-250 0-210-110-170-220Z" fill="#8fc9d6"/><path d="M170 268c30-70 150-86 245-44s190-30 235 44-20 150-105 168-140-42-235-6-170-72-140-162Z" fill="#7dbccb"/><path d="M40 660C90 530 40 440 80 310S200 90 380 96s300-50 370 50-10 290 30 520" stroke="#fff" stroke-width="6" stroke-dasharray="2 13" stroke-linecap="round" fill="none"/><g fill="#5a9d4a"><circle cx="70" cy="180" r="28"/><circle cx="108" cy="156" r="20"/><circle cx="790" cy="470" r="32"/><circle cx="440" cy="560" r="28"/></g><g fill="#c8553d"><circle cx="270" cy="250" r="9"/><circle cx="390" cy="350" r="9"/><circle cx="560" cy="290" r="9"/></g><g font-size="17" font-weight="600" fill="#1d3a2a"><text x="287" y="256">North reeds</text><text x="407" y="356">Tree frogs, 14</text><text x="577" y="296">Boathouse</text></g></svg>';
  const PAGES = {
    field: off => `${art('#f3cb92', '#8cc6c0', '#2d6a5a')}<main>${off ? '<div class="junk">SHOCKING WADERS! 70% OFF</div>' : ''}<h4>Dawn at the reed beds</h4><p class="by">Field Notes, 6 minute read</p><p>The chorus starts before the light does. By four in the morning the pond is loud enough to be heard from the road, and every call belongs to a tree frog no longer than a thumb.</p>${off ? '<div class="junk two">Spin the wheel, win a boat</div>' : ''}<p>Follow one voice along the bank and it falls silent. Wait a minute, very still, and it begins again a little to the left.</p><p>What draws them is depth. A shallow edge warms early, and warm water means the eggs laid in April are swimming by the middle of May.</p></main>`,
    trip: () => `${art('#a9cff0', '#6fa9c9', '#3c5f86')}<main><h4>Three days by the lakes</h4><ul class="rows"><li><b>Friday</b>Late train, then supper at the boathouse.</li><li><b>Saturday</b>The long loop, 14 km, back before the rain.</li><li><b>Sunday</b>Reed beds at dawn. Train home at 16:20.</li></ul></main>`,
    shop: () => '<main><h4>Walking boots, compared</h4><table><tr><th>Boot</th><th>Weight</th><th class="opt">Dry after</th><th>Price</th></tr><tr><td>Heron Mid</td><td>980 g</td><td class="opt">5 h</td><td>£140</td></tr><tr><td>Marsh Lite</td><td>760 g</td><td class="opt">3 h</td><td>£115</td></tr><tr><td>Bogtrotter</td><td>1,240 g</td><td class="opt">9 h</td><td>£170</td></tr></table></main>',
    board: () => '<main class="board"><div><h5>Next</h5><p>Pricing page copy</p><p>Email to early readers</p></div><div><h5>Now</h5><p>Record the walkthrough</p><p>Fix the sign-up form</p></div><div><h5>Done</h5><p>Logo</p><p>Photos from the lakes</p></div></main>',
    plan: () => '<main><h4>Launch plan</h4><p>Tell the early readers first. They found the typos last time.</p><p>Then the walkthrough, then everyone else. Nothing goes out on a Friday.</p></main>',
    mail: () => '<main><h4>Inbox</h4><ul class="rows"><li><b>Rowan</b>Boots and train times</li><li><b>Field Notes</b>This week at the pond</li><li><b>Launch</b>Two cards moved</li></ul></main>',
    music: () => '<main><h4>Rain on leaves</h4><p class="by">Playing, 41 minutes left</p><p>This tab is making sound, so Frog leaves it awake wherever you go.</p></main>',
    maps: () => MAP,
  };
  const T = (id, title, color, icon, more = {}) => ({ id, title, host: `${id}.example`, color, icon, cpu: .1, mem: 120, asleep: false, ...more });
  const tabs = [
    T('mail', 'Inbox', '#d2495f', 'M3 4h10v8H3z', { pin: 1, mem: 164, cpu: .3 }), T('music', 'Rain on leaves', '#1f8f98', 'M6 3h7v3H8v6a2 2 0 1 1-2-2z', { pin: 1, mem: 142, cpu: .8, sound: 1 }), T('board', 'Launch board', '#8a5bd6', 'M3 3h3v10H3zM7 3h3v6H7zM11 3h3v8h-3z', { pin: 1, mem: 188, cpu: .2 }),
    T('trip', 'Three days by the lakes', '#d9803a', 'm2 13 4-7 3 4 2-2 3 5z', { group: 'Lake weekend', mem: 131 }), T('shop', 'Walking boots, compared', '#4a6fd0', 'M4 3h4v5l5 2v3H4z', { group: 'Lake weekend', asleep: true, mem: 212 }),
    T('field', 'Dawn at the reed beds', '#2f8f5b', 'M3 12C3 6 6 3 13 3c0 6-3 9-10 9z', { mem: 118, cpu: .2 }), T('plan', 'Launch plan', '#3d7fce', 'M4 2h6l3 3v9H4z', { group: 'Launch', asleep: true, mem: 96 }),
    T('maps', 'Pond map, live', '#c8553d', 'M8 1a5 5 0 0 0-5 5c0 4 5 9 5 9s5-5 5-9a5 5 0 0 0-5-5z', { mem: 486, cpu: 23, heavy: 1 }),
  ];
  const GROUPS = { 'Lake weekend': '#d9503c', Launch: '#2f7fd6' };
  const COLOURS = [['Lily', '#d5e8a9', '#f1f0d6', '#2b7a3a'], ['Pond', '#c6d8cd', '#eee8c6', '#0e7f54'], ['Dawn', '#f5ddb0', '#fbebd3', '#a4650b'], ['Coral', '#f7cdbb', '#fbe8dc', '#b2452a'], ['Rose', '#f3cbda', '#f9e5e3', '#b3306a'], ['Sky', '#c9ddf2', '#e8ebf7', '#2463cc'], ['Lilac', '#dacfee', '#f3e0e8', '#7445c4'], ['Graphite', '#d9dad8', '#ecece9', '#3d4340']];
  const s = { panes: ['field'], active: 'field', before: 'trip', open: null, colour: 0, off: new Set(), typed: '', row: 0, wide: 50 };
  const tab = id => tabs.find(t => t.id === id), hot = t => t.heavy && !t.asleep, awake = () => tabs.filter(t => !t.asleep);
  const fav = t => `<span class="fav" style="background:${t.color}"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="${t.icon}"/></svg></span>`;

  root.innerHTML = '<div class="app" role="group" aria-label="A working model of Frog"><div class="side"></div><div class="card"><div class="tools"></div><div class="stage"></div></div><div class="over"></div></div>';
  const app = $('.app', root), side = $('.side', app), tools = $('.tools', app), stage = $('.stage', app), over = $('.over', app);

  // ---- Drawing ----
  // Redrawing replaces the buttons; whoever is on one with the keyboard stays on it.
  const redraw = (el, html) => {
    const on = el.contains(document.activeElement) ? document.activeElement.dataset : null; el.innerHTML = html;
    if (on?.do) $(`[data-do="${on.do}"]`, el)?.focus({ preventScroll: true }); else if (on?.tab) $(`[data-tab="${on.tab}"]`, el)?.focus({ preventScroll: true });
  };
  const drawSide = () => {
    const one = t => `<button type="button" class="tab ${s.panes.includes(t.id) ? 'on' : ''} ${t.asleep ? 'asleep' : ''} ${hot(t) ? 'hot' : ''}" data-tab="${t.id}" title="${t.title}${t.asleep ? ', asleep' : ''}">${fav(t)}<b>${t.title}</b></button>`;
    let html = `<button type="button" class="who" data-do="colour" aria-label="Profile: Personal"><img src="img/logo.svg" alt=""><span>Personal</span>${g('down')}</button><div class="pins">${tabs.filter(t => t.pin).map(t => `<button type="button" class="${s.panes.includes(t.id) ? 'on' : ''} ${t.asleep ? 'asleep' : ''}" data-tab="${t.id}" title="${t.title}" aria-label="${t.title}">${fav(t)}${t.sound && !t.asleep ? `<span class="snd">${g('sound')}</span>` : ''}</button>`).join('')}</div>`;
    let group;
    for (const t of tabs.filter(t => !t.pin)) {
      if (t.group !== group) { if (group) html += '</div>'; if (t.group) html += `<div class="grp" style="background:color-mix(in srgb, ${GROUPS[t.group]} 21%, #0000)"><span><i style="background:${GROUPS[t.group]}"></i>${t.group}</span>`; group = t.group; }
      html += one(t);
    }
    redraw(side, html + (group ? '</div>' : '') + `<button type="button" class="tab" data-do="find" title="New tab" style="opacity:.62">${g('plus')}<b>New Tab</b></button>`);
  };
  const drawTools = () => {
    const t = tab(s.active), blocked = t.id === 'field' && !s.off.has(t.host) ? 4 : 0, warn = tabs.some(hot);
    redraw(tools, `<span class="tool dim">${g('back')}</span><span class="tool dim">${g('fwd')}</span><span class="tool dim">${g('turn')}</span><button type="button" class="addr" data-do="find" aria-label="Search or enter an address"><b>${t.host}</b><span> / ${t.title}</span></button>
      <button type="button" class="tool" data-do="shield" aria-label="Shield, ${blocked} blocked">${g('shield')}${blocked || ''}</button><button type="button" class="tool" data-do="split" aria-label="${s.panes.length > 1 ? 'Close the split' : 'Split the view'}">${g('split')}</button><button type="button" class="tool use ${warn ? 'hot' : ''}" data-do="usage" aria-expanded="${s.open === 'usage'}">${g('use')}Usage</button><span class="ctl" aria-hidden="true"><svg viewBox="0 0 10 10"><path d="M0 5h10"/></svg><svg viewBox="0 0 10 10"><path d="M.5.5h9v9h-9z"/></svg><svg viewBox="0 0 10 10"><path d="m0 0 10 10M10 0 0 10"/></svg></span>`);
  };
  const drawStage = () => {
    stage.innerHTML = s.panes.map((id, i) => `${i ? '<div class="edge" role="separator" aria-label="Drag to resize"></div>' : ''}<div class="pane" style="${s.panes.length > 1 ? `flex-basis:${i ? 100 - s.wide : s.wide}%` : ''}"><div class="p ${id === 'maps' ? 'full' : ''}">${PAGES[id](s.off.has(tab(id).host))}</div></div>`).join('') + '<div class="drop">Let go to see both</div>';
  };
  const near = n => Math.max(0, n * (.9 + Math.random() * .2)), pct = n => n < .05 ? '0%' : `${n < 10 ? n.toFixed(1) : Math.round(n)}%`;
  const found = () => {
    const q = s.typed.trim().toLowerCase(), hit = tabs.filter(t => !q || (t.title + t.host).toLowerCase().includes(q)).slice(0, 5).map(t => ({ t, label: t.title, note: t.asleep ? 'Wake this tab' : 'Switch to tab', run: () => { show(t.id); done('find'); } }));
    const cmds = [['Show Usage', 'use', () => act('usage')], ['Split the view', 'split', () => act('split')], ['Change the colour', 'gear', () => act('colour')]].filter(c => q && c[0].toLowerCase().includes(q)).map(([label, icon, run]) => ({ icon, label, note: 'Command', run }));
    const web = q ? [{ icon: 'find', label: s.typed.trim(), note: 'Search the web', run: () => { s.stop = true; drawOver(); } }] : [];
    return [...hit, ...cmds, ...web];
  };
  const drawOver = () => {
    const t = tab(s.active);
    if (s.open === 'usage') {
      const own = [['gear', 'Engine', 'Starts and looks after every other part', .2, 88], ['screen', 'Graphics and video', 'Draws every page and decodes video', .4, 142], ['use', "Frog's window", 'Tabs, toolbar and the ad shield', .1, 24]].map(([i, a, b, c, m]) => [i, a, b, near(c), m]);
      const live = awake().map(t => ({ t, cpu: near(t.cpu) })).sort((a, b) => b.cpu - a.cpu), cpu = live.reduce((n, x) => n + x.cpu, 0) + own.reduce((n, x) => n + x[3], 0), mem = live.reduce((n, x) => n + x.t.mem, 0) + own.reduce((n, x) => n + x[4], 0), bad = tabs.find(hot), n = tabs.length - live.length, focus = document.activeElement?.dataset?.key, top = $('.usage', over)?.scrollTop;
      over.innerHTML = `<div class="float-menu usage" role="dialog" aria-label="Usage" style="${over.firstChild ? 'animation:none' : ''}"><div class="sums"><div>CPU<b>${pct(cpu)}</b><i style="--a:${cpu}%;--b:${cpu + 7}%"></i>${Math.round(cpu + 7)}% in use on this PC</div><div>Memory<b>${mem.toLocaleString('en')} MB</b><i style="--a:${mem / 160}%;--b:${mem / 160 + 32}%"></i>${(mem / 1024 + 5.1).toFixed(1)} of 16 GB in use on this PC</div></div>
        <p class="verdict ${bad ? 'hot' : ''}">${bad ? `${bad.title} is using too much CPU` : 'Nothing is using too much'}</p><h3>Pages</h3>
        ${live.map(({ t, cpu }) => `<div class="row ${hot(t) ? 'hot' : ''}">${fav(t)}<span>${t.title}<small>${hot(t) ? 'Using a lot of CPU' : t.sound ? 'Playing sound' : s.panes.includes(t.id) ? 'On screen' : 'In the background'}</small></span><span class="do">${hot(t) ? `<button type="button" data-key="sleep" data-sleep="${t.id}">Sleep</button>` : ''}</span><em>${pct(cpu)}</em><em>${t.mem} MB</em></div>`).join('')}
        <h3>Frog itself</h3>${own.map(([i, a, b, c, m]) => `<div class="row">${g(i)}<span>${a}<small>${b}</small></span><span></span><em>${pct(c)}</em><em>${m} MB</em></div>`).join('')}${n ? `<div class="row">${g('moon')}<span style="grid-column:2/-1;color:#1b211e99">${n} more ${n > 1 ? 'tabs are' : 'tab is'} asleep, using no CPU</span></div>` : ''}</div>`;
      if (top) $('.usage', over).scrollTop = top; if (focus) $(`[data-key="${focus}"]`, over)?.focus();
    } else if (s.open === 'shield') {
      const on = !s.off.has(t.host);
      over.innerHTML = `<div class="float-menu shieldp" role="dialog" aria-label="Shield"><b>${t.host}</b><p>${!on ? 'The shield is off for this site' : t.id === 'field' ? '4 ads and trackers blocked on this page' : 'Nothing to block on this page'}</p><button type="button" class="sw" role="switch" aria-checked="${on}" data-do="flip">Shield for this site<i></i></button></div>`;
    } else if (s.open === 'colour') {
      over.innerHTML = `<div class="float-menu menu" role="dialog" aria-label="Profile colour"><strong>Personal</strong><div class="dots">${COLOURS.map(([name, a, b, c], i) => `<button type="button" class="${i === s.colour ? 'on' : ''}" style="background:linear-gradient(${a}, ${b});--d:${c}" data-colour="${i}" aria-label="${name}" title="${name}"></button>`).join('')}</div></div>`;
    } else if (s.open === 'find') {
      const list = found(); s.row = Math.min(s.row, list.length - 1);
      if (!$('.palette', over)) { over.innerHTML = '<div class="float-menu palette" role="dialog" aria-label="Search"><input type="text" placeholder="Search Google or enter an address" aria-label="Search open tabs, commands and the web" autocomplete="off" spellcheck="false"><div></div></div>'; $('input', over).focus({ preventScroll: true }); }
      $('.palette div', over).innerHTML = s.stop ? '<p>This model stops here. The real Frog goes on to the web.</p>' : `<ul>${list.map((x, i) => `<li class="${i === s.row ? 'on' : ''}" data-row="${i}">${x.t ? fav(x.t) : g(x.icon)}<span></span><small>${x.note}</small></li>`).join('')}</ul>`;
      if (!s.stop) $$('li span:not(.fav)', over).forEach((el, i) => { el.textContent = list[i].label; });
    } else over.innerHTML = '';
  };
  const draw = () => { drawSide(); drawTools(); drawStage(); drawOver(); water.stir(tabs.some(hot) ? 1 : 0); };

  // ---- Doing ----
  // A figure that changes under a pressed mouse button would swallow the click.
  let timer, held = false;
  over.addEventListener('pointerdown', () => { held = true; });
  for (const e of ['pointerup', 'pointercancel']) addEventListener(e, () => setTimeout(() => { held = false; }, 0));
  const open = what => { s.open = what; s.typed = ''; s.row = 0; s.stop = false; clearInterval(timer); if (what === 'usage') timer = setInterval(() => { if (!held) drawOver(); }, 1000); drawTools(); drawOver(); };
  const show = id => { const t = tab(id); t.asleep = false; if (!s.panes.includes(id)) { s.before = s.active; s.panes = [id]; } s.active = id; open(null); draw(); };
  const split = id => { const other = id ?? (s.before !== s.active ? s.before : 'trip'); if (other === s.active || s.panes.length > 1 && !id) { s.panes = [s.active]; } else { tab(other).asleep = false; s.panes = [s.active, other]; s.wide = 50; done('split'); } open(null); draw(); };
  const act = what => {
    if (what === 'split') return split();
    if (what === 'flip') { const h = tab(s.active).host; s.off.has(h) ? s.off.delete(h) : s.off.add(h); done('shield'); draw(); return $('.sw', over)?.focus(); }
    const now = s.open === what ? null : what; open(now);
    if (now === 'usage') done('usage');
  };
  app.addEventListener('click', e => {
    const el = e.target.closest('[data-tab],[data-do],[data-sleep],[data-colour],[data-row]');
    if (!el) { if (s.open && !e.target.closest('.float-menu')) open(null); return; }
    const d = el.dataset;
    if (d.tab) { if (!dragged) show(d.tab); }
    else if (d.sleep) { const t = tab(d.sleep); t.asleep = true; if (s.panes.includes(t.id)) { s.panes = ['field']; s.active = 'field'; } done('sleep'); draw(); $('[data-do=usage]', tools).focus({ preventScroll: true }); }
    else if (d.colour) { s.colour = +d.colour; const [, a, b, c] = COLOURS[s.colour]; app.style.setProperty('--top', a); app.style.setProperty('--bottom', b); app.style.setProperty('--accent', c); done('colour'); drawOver(); $(`[data-colour="${d.colour}"]`, over).focus(); }
    else if (d.row) found()[+d.row].run();
    else act(d.do);
  });
  app.addEventListener('input', e => { if (e.target.matches('.palette input')) { s.typed = e.target.value; s.row = 0; s.stop = false; drawOver(); } });
  app.addEventListener('keydown', e => {
    if (e.key === 'Escape' && s.open) { const was = s.open; open(null); $(`[data-do="${was}"]`, app)?.focus(); return e.stopPropagation(); }
    if (s.open !== 'find' || !e.target.matches('input')) return;
    const n = found().length;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); s.row = (s.row + (e.key === 'ArrowDown' ? 1 : n - 1)) % n; drawOver(); }
    if (e.key === 'Enter') { e.preventDefault(); found()[s.row]?.run(); }
  });
  addEventListener('pointerdown', e => { if (s.open && !e.target.closest('#demo')) open(null); });

  // Dragging a tab onto the page puts both side by side; dragging the edge between them resizes.
  let dragged = false;
  app.addEventListener('pointerdown', e => {
    dragged = false;
    const el = e.target.closest('.tab[data-tab], .pins [data-tab]'), edge = e.target.closest('.edge');
    if (edge) {
      edge.setPointerCapture(e.pointerId);
      edge.onpointermove = m => { const r = stage.getBoundingClientRect(); s.wide = Math.max(25, Math.min(75, (m.clientX - r.left) / r.width * 100)); const [a, b] = $$('.pane', stage); a.style.flexBasis = `${s.wide}%`; b.style.flexBasis = `${100 - s.wide}%`; };
      edge.onpointerup = () => { edge.onpointermove = null; };
      return;
    }
    if (!el || e.button) return;
    const from = [e.clientX, e.clientY], id = el.dataset.tab; let ghost, on = false;
    const move = m => {
      if (!ghost) { if (Math.hypot(m.clientX - from[0], m.clientY - from[1]) < 7) return; dragged = true; ghost = document.createElement('div'); ghost.className = 'ghost'; ghost.innerHTML = fav(tab(id)); ghost.append(tab(id).title); document.body.append(ghost); }
      ghost.style.translate = `${m.clientX + 10}px ${m.clientY + 8}px`;
      const r = stage.getBoundingClientRect(); on = id !== s.active && m.clientX > r.left && m.clientX < r.right && m.clientY > r.top && m.clientY < r.bottom; stage.classList.toggle('over', on);
    };
    const end = () => { removeEventListener('pointermove', move); removeEventListener('pointerup', end); removeEventListener('pointercancel', end); ghost?.remove(); stage.classList.remove('over'); if (on) split(id); setTimeout(() => { dragged = false; }, 0); };
    addEventListener('pointermove', move); addEventListener('pointerup', end); addEventListener('pointercancel', end);
  });

  // ---- A tour in six hops ----
  const TASKS = [
    ['usage', 'Find the heavy tab', 'One of these tabs is using a quarter of the CPU. Open Usage to see which.', 'There it is: the map.', '[data-do=usage]'],
    ['sleep', 'Put it to sleep', 'Press Sleep beside the map, and watch the pond.', 'Feel that? The water settled as the tab stopped.', '[data-sleep]'],
    ['split', 'Split the view', 'Press the split button, or drag a tab onto the page.', 'Two pages, one tab.', '[data-do=split]'],
    ['shield', 'Flip the shield', 'Turn it off for this site to see what it was holding back.', 'Those are the ads. Turn it on and they never load.', '[data-do=flip]'],
    ['find', 'Jump to a tab', 'Click the address and type the start of any tab\'s name.', 'Two letters are usually enough.', '.palette input'],
    ['colour', 'Change its colour', 'Click Personal and pick one. Each profile has its own.', 'Now you\'ll always know which is which.', '.dots button:nth-child(6)'],
  ];
  const PAD = '<svg viewBox="0 0 48 20" aria-hidden="true"><path class="leaf" d="M25 9 46 6C42 2.500 34 .5 24 .5 11 .5.5 4.500.5 10S11 19.500 24 19.500 47.500 15.500 47.500 10.500Z"/><g class="bloom"><path fill="#f7b8cf" d="M18 7c-1-4 1-6 3-7 2 2 3 4 2 7ZM30 7c1-4-1-6-3-7-2 2-3 4-2 7Z"/><path fill="#f3a3c0" d="M15 8c-3-2-4-4-3-6 3 0 6 3 6 6ZM33 8c3-2 4-4 3-6-3 0-6 3-6 6Z"/><path fill="#ffdbe7" d="M24 8c-4-2-4-6 0-9 4 3 4 7 0 9Z"/></g></svg>';
  const coach = document.createElement('aside'); coach.className = 'coach'; coach.setAttribute('aria-label', 'A short tour of Frog');
  coach.innerHTML = `<div class="pool"><div class="hop" aria-hidden="true"></div>${TASKS.map(([, label], i) => `<button type="button" data-pad="${i}" aria-label="${label}" title="${label}">${PAD}</button>`).join('')}</div><div class="tell"><div aria-live="polite"><p class="won"></p><b></b><p class="how"></p></div><div class="tb"><button type="button" class="btn tiny show">Show me</button><button type="button" class="btn tiny plainly next">Skip</button><small></small></div></div>`;
  root.append(coach);
  const pads = $$('[data-pad]', coach), hop = $('.hop', coach), finished = new Set(); let on = 0, x0 = 0, won = '';
  const place = jump => {
    const pad = pads[on], x = pad.offsetLeft + pad.offsetWidth / 2 - hop.offsetWidth / 2, over = finished.size === TASKS.length;
    hop.classList.toggle('back', x < x0 - 4); hop.style.translate = `${x}px 0`; x0 = x;
    if (jump && !calm) { hop.classList.remove('go'); hop.offsetWidth; hop.classList.add('go'); }
    pads.forEach((p, i) => { p.classList.toggle('done', finished.has(TASKS[i][0])); p.toggleAttribute('aria-current', i === on); });
    $('.won', coach).innerHTML = won ? '<svg width="14" height="14" aria-hidden="true"><use href="#i-check"/></svg>' : ''; $('.won', coach).append(won);
    $('b', coach).textContent = over ? 'All six in flower' : TASKS[on][1]; $('.how', coach).textContent = over ? 'The real Frog does all of this, and it\'s free.' : TASKS[on][2];
    $('.show', coach).textContent = over ? 'Download Frog' : 'Show me'; $('.next', coach).textContent = over ? 'Start again' : 'Skip'; $('.tb small', coach).textContent = over ? '' : `${on + 1} of ${TASKS.length}`;
  };
  hop.addEventListener('animationend', () => hop.classList.remove('go'));
  const move = i => { const was = on; on = i; place(was !== i); };
  const after = i => { for (let n = 1; n <= TASKS.length; n++) { const k = (i + n) % TASKS.length; if (!finished.has(TASKS[k][0])) return k; } return i; };
  function done(id) {
    if (finished.has(id)) return;
    finished.add(id);
    const i = TASKS.findIndex(t => t[0] === id); won = TASKS[i][3]; move(after(i));
    if (id === 'sleep') water.at(app, .9);
  }
  // Shows where to click, opening what's in the way.
  const point = i => {
    const [id, , , , where] = TASKS[i];
    if (id === 'sleep') { if (!tabs.some(hot)) { tab('maps').asleep = false; draw(); } open('usage'); } else if (id === 'shield') { if (s.active !== 'field') show('field'); open('shield'); } else if (id === 'find') open('find'); else if (id === 'colour') open('colour'); else open(null);
    const el = $(where, app), r = app.getBoundingClientRect();
    if (r.top > innerHeight * .4 || r.top < 0) scrollBy({ top: r.top - 92, behavior: calm ? 'auto' : 'smooth' });
    if (el) { el.classList.remove('hint'); el.offsetWidth; el.classList.add('hint'); }
  };
  coach.addEventListener('click', e => {
    const pad = e.target.closest('[data-pad]'), over = finished.size === TASKS.length;
    if (pad) { if (!over) { won = ''; move(+pad.dataset.pad); point(on); } }
    else if (e.target.closest('.show')) over ? $('[data-get]').click() : point(on);
    else if (e.target.closest('.next')) { won = ''; if (over) { finished.clear(); tab('maps').asleep = false; draw(); move(0); } else move(after(on)); }
  });
  new ResizeObserver(() => { hop.style.transition = 'none'; place(false); hop.offsetWidth; hop.style.transition = ''; }).observe(coach);

  draw(); place(false);
})();
