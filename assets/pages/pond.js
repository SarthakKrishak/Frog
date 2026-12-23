'use strict';
// Bookmarks as a pond: folders are lily pads. Leaves are dragged onto a pad to move them.
const EVERYTHING = '\u0000all', LOOSE = '';
let all = [], open = EVERYTHING, extra = [], perch = null;
const icons = new Map();

const hue = text => { let h = 7; for (const c of text) h = (h * 31 + c.codePointAt(0)) % 360; return h; };
const plural = n => `${n} ${n === 1 ? 'page' : 'pages'}`;
const title = folder => folder === EVERYTHING ? 'Everything' : folder === LOOSE ? 'Loose leaves' : folder.split(' / ').pop();
const folders = () => [...new Set([...all.map(b => b.folder), ...extra])].filter(f => f !== LOOSE).sort((a, b) => a.localeCompare(b));

function pad(folder, count) {
  const e = make('button', { className: 'pad', title: folder === EVERYTHING ? '' : folder }, make('i'), make('span', {}, title(folder), make('small', { textContent: count })));
  e.dataset.folder = folder;
  e.setAttribute('role', 'tab');
  e.ariaSelected = String(folder === open);
  // Fuller pads are bigger, up to a point.
  e.style.setProperty('--size', `${Math.round(92 + Math.min(52, Math.sqrt(count) * 9))}px`);
  e.style.setProperty('--leaf', `hsl(${folder === EVERYTHING ? 84 : 92 + hue(folder) % 62} ${folder === EVERYTHING ? 66 : 46}% ${folder === EVERYTHING ? 60 : 54}%)`);
  e.style.setProperty('--slit', `${(hue(folder) * 7) % 360}deg`);
  e.onclick = () => { open = folder; draw(); };
  if (folder !== EVERYTHING) landing(e, folder);
  return e;
}

/** Lets a leaf be dropped on `e`. */
function landing(e, folder) {
  e.ondragover = v => { v.preventDefault(); e.classList.add('over'); };
  e.ondragleave = () => e.classList.remove('over');
  e.ondrop = v => { v.preventDefault(); e.classList.remove('over'); move(v.dataTransfer.getData('text/x-frog'), folder); };
}

function move(url, folder) {
  const b = all.find(b => b.url === url);
  if (!b || b.folder === folder) return;
  b.folder = folder;
  send('move-bookmark', { url, folder });
  draw();
}

function newPad() {
  const e = make('button', { className: 'pad new' }, make('i', { textContent: '+' }), make('span', { textContent: 'New pad' }));
  e.style.setProperty('--size', '92px');
  e.onclick = () => ask(e, '', name => { if (!folders().includes(name)) extra.push(name); open = name; });
  return e;
}

/** Turns a pad's name into a field, and hands over what's typed. */
function ask(padded, value, done) {
  const field = make('input', { value, ariaLabel: 'Name of the pad', maxLength: 60 });
  let over = false;
  const end = keep => {
    if (over) return;
    over = true;
    const name = field.value.trim();
    if (keep && name && name !== value) done(name);
    draw();
  };
  field.onclick = e => e.stopPropagation();
  field.onkeydown = e => { e.stopPropagation(); if (e.key === 'Enter') { e.preventDefault(); end(true); } else if (e.key === 'Escape') end(false); };
  field.onkeyup = e => { if (e.key === ' ') e.preventDefault(); };
  field.onblur = () => end(true);
  padded.querySelector('span, input').replaceWith(field);
  field.select();
  field.focus();
}

function leaf(b, i) {
  const host = site(b.url), h = hue(host);
  const mark = make('span', { textContent: (host || b.title || '?')[0].toUpperCase() });
  const e = make('article', { className: 'leaf', draggable: true });
  e.style.setProperty('--hue', h);
  e.style.setProperty('--wait', `${Math.min(i, 14) * 18}ms`);
  // The site's icon takes the letter's place if there is one.
  const full = new URL(b.url).host;
  const icon = icons.get(full) ?? make('img', { src: `icon/${full}`, alt: '' });
  icons.set(full, icon);
  const put = () => mark.replaceChildren(icon.cloneNode());
  if (icon.complete && icon.naturalWidth) put(); else icon.addEventListener('load', put, { once: true });

  const a = make('a', { href: b.url, title: b.url, draggable: false }, make('div', { className: 'cover' }, mark), make('div', { className: 'words' }, make('strong', { textContent: b.title || b.url }), make('p', { textContent: `${host} · ${ago(b.added)}` })));
  a.onclick = v => { v.preventDefault(); send('open', { url: b.url }); };
  const to = make('select', { ariaLabel: `Move ${b.title}` }, make('option', { textContent: 'Move to', value: '\u0001' }), ...[LOOSE, ...folders()].filter(f => f !== b.folder).map(f => make('option', { value: f, textContent: title(f) })));
  to.onchange = () => { if (to.value !== '\u0001') move(b.url, to.value); };
  const gone = make('button', { textContent: 'Remove' });
  gone.onclick = () => { all = all.filter(o => o !== b); send('unbookmark', { url: b.url }); draw(); };
  e.append(a, make('div', { className: 'acts' }, to, gone));
  e.ondragstart = v => { v.dataTransfer.setData('text/x-frog', b.url); v.dataTransfer.setData('text/uri-list', b.url); v.dataTransfer.effectAllowed = 'copyMove'; e.classList.add('held'); };
  e.ondragend = () => e.classList.remove('held');
  return e;
}

/** Sits the frog on the open pad, with a hop if it was somewhere else. */
function sit() {
  const on = document.querySelector('.pad[aria-selected=true] i'), frog = $('frog');
  frog.hidden = !on;
  if (!on) return;
  // Where it is on the page.
  let [x, y, e] = [0, 0, on];
  for (; e && e !== $('pond'); e = e.offsetParent) { x += e.offsetLeft; y += e.offsetTop; }
  const moved = perch !== null && perch !== open;
  frog.classList.toggle('still', !moved);
  frog.style.translate = `${Math.round(x + on.offsetWidth / 2 - 46)}px ${Math.round(y + on.offsetHeight * .5 - 66)}px`;
  if (moved) { frog.classList.remove('hop'); void frog.offsetWidth; frog.classList.add('hop'); }
  perch = open;
}

function draw() {
  const query = $('query').value.trim().toLowerCase();
  if (open !== EVERYTHING && open !== LOOSE && !folders().includes(open)) open = EVERYTHING;
  const found = query ? all.filter(b => `${b.url} ${b.title} ${b.folder}`.toLowerCase().includes(query)) : all;
  const count = f => found.filter(b => b.folder === f).length;
  const pads = [[EVERYTHING, found.length], ...(all.some(b => b.folder === LOOSE) && folders().length ? [[LOOSE, count(LOOSE)]] : []), ...folders().map(f => [f, count(f)])];
  $('pads').replaceChildren(...pads.map(([f, n]) => pad(f, n)), newPad());
  const here = open === EVERYTHING ? found : found.filter(b => b.folder === open);
  $('name').textContent = title(open);
  $('count').textContent = query ? `${plural(here.length)} with “${$('query').value.trim()}”` : plural(here.length);
  $('rename').hidden = open === EVERYTHING || open === LOOSE;
  $('surprise').hidden = all.length < 3;
  const why = query ? 'Nothing here matches.' : all.length ? 'Drag a leaf onto this pad to keep it here.' : 'Press Ctrl+Shift+D on a page to keep it here.';
  $('list').replaceChildren(...(here.length ? here.map(leaf) : [make('div', { className: 'empty' }, make('p', { textContent: why }))]));
  sit();
}

$('rename').onclick = () => {
  const from = open;
  ask(document.querySelector('.pad[aria-selected=true]'), title(from), name => {
    const to = [...from.split(' / ').slice(0, -1), name].join(' / ');
    all.forEach(b => { if (b.folder === from) b.folder = to; });
    extra = extra.map(f => f === from ? to : f);
    send('rename-folder', { from, to });
    open = perch = to;
  });
};
$('surprise').onclick = () => {
  // Older ones are more likely to have been forgotten.
  const old = [...all].sort((a, b) => a.added - b.added).slice(0, Math.max(3, Math.ceil(all.length * .7)));
  send('open', { url: old[Math.floor(Math.random() * old.length)].url });
};
// A search looks at every pad.
$('query').oninput = () => { if ($('query').value.trim()) open = EVERYTHING; draw(); };
addEventListener('resize', sit);
on.bookmarks = m => { all = m.all.map(([url, title, folder, added]) => ({ url, title, folder, added })); draw(); };
on.state = () => send('bookmarks');
