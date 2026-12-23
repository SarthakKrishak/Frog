'use strict';
let last;
const heads = [...document.querySelectorAll('h2')];
$('index').append(...heads.map(h => make('a', { href: '#' + h.id, textContent: h.textContent })));
const mark = () => {
  // At the very bottom the last part counts, however short it is.
  const low = innerHeight + scrollY >= document.documentElement.scrollHeight - 4;
  const at = low ? heads.length - 1 : Math.max(0, heads.findLastIndex(h => h.getBoundingClientRect().top < innerHeight * .3));
  [...$('index').children].forEach((a, i) => a.classList.toggle('here', i === at));
};
addEventListener('scroll', mark, { passive: true });
addEventListener('resize', mark);
mark();
const set = (key, value) => send('set', { key, value });
const typing = box => box.contains(document.activeElement) && document.activeElement.matches('input,textarea');

function showProfiles({ settings: s, themes }) {
  if (typing($('profiles'))) return;
  const save = (id, more) => set('profiles', last.settings.profiles.map(p => p.id === id ? { ...p, ...more } : p));
  $('profiles').replaceChildren(...s.profiles.map((p, i) => {
    const name = make('input', { value: p.name, maxLength: 24, ariaLabel: 'Profile name' });
    name.onchange = () => { const v = name.value; name.blur(); save(p.id, { name: v }); };
    const remove = make('button', { textContent: 'Remove', hidden: i === 0, title: 'Its tabs move to the first profile' });
    remove.onclick = () => set('profiles', last.settings.profiles.filter(q => q.id !== p.id));
    return make('div', { className: 'row' }, name, make('div', { className: 'themes' }, ...swatches(themes, p.theme, theme => save(p.id, { theme }))), remove);
  }));
}
$('add-profile').onclick = () => {
  const { profiles } = last.settings;
  let n = 2;
  while (profiles.some(p => p.id === `p${n}`)) n++;
  set('profiles', [...profiles, { id: `p${n}`, name: `Profile ${n}`, theme: last.themes[(profiles.length * 3) % last.themes.length].key }]);
};


let recording = null;
function showShortcuts({ actions }) {
  if (recording) return;
  const count = {};
  for (const a of actions) if (a.keys) count[a.keys] = (count[a.keys] || 0) + 1;
  $('shortcuts').replaceChildren(...actions.map(a => {
    const b = make('button', { textContent: a.keys || 'None', className: 'keys' });
    b.onclick = () => { recording?.button.replaceChildren(recording.was); recording = { id: a.id, button: b, was: b.textContent }; b.textContent = 'Press keys…'; };
    const clash = a.keys && count[a.keys] > 1;
    const reset = make('button', { textContent: 'Reset', hidden: a.keys === a.standard });
    reset.onclick = () => { const s = { ...last.settings.shortcuts }; delete s[a.id]; set('shortcuts', s); };
    return make('div', { className: 'row slim' }, make('div', {}, a.name, ...(clash ? [make('span', { className: 'clash', textContent: 'Also used elsewhere' })] : [])), make('div', { className: 'buttons' }, reset, b));
  }));
}
const NAMES = { ArrowLeft: 'Left', ArrowRight: 'Right', ArrowUp: 'Up', ArrowDown: 'Down', Space: 'Space', Comma: ',', Period: '.', Slash: '/', Semicolon: ';', Quote: "'", BracketLeft: '[', BracketRight: ']', Backslash: '\\', Backquote: '`' };
addEventListener('keydown', e => {
  if (!recording) return;
  e.preventDefault();
  if (/^(Control|Shift|Alt|Meta)/.test(e.code)) return;
  const { id } = recording;
  const plain = !e.ctrlKey && !e.altKey;
  let keys;
  if (plain && e.code === 'Escape') { recording = null; return showShortcuts(last); }
  if (plain && e.code === 'Backspace') keys = '';
  else {
    const name = NAMES[e.code] || e.code.replace(/^(Key|Digit)/, '');
    if (plain && !/^F\d+$/.test(name)) return;
    keys = `${e.ctrlKey ? 'Ctrl+' : ''}${e.altKey ? 'Alt+' : ''}${e.shiftKey ? 'Shift+' : ''}${name}`;
  }
  recording = null;
  set('shortcuts', { ...last.settings.shortcuts, [id]: keys });
}, true);

on.state = state => {
  last = state;
  const { settings: s } = state;
  $('engine').replaceChildren(...state.engines.map(e => make('option', { value: e.key, textContent: e.name })));
  fillControls(s);
  showProfiles(state);
  showShortcuts(state);
  $('blocked').textContent = `${s.blocked_total.toLocaleString('en')} blocked so far`;
  const l = state.lists;
  $('lists').textContent = l.updating ? 'Updating…' : l.error ? `Update failed: ${l.error}` : l.updated ? `Updated ${ago(l.updated)}` : 'Using the lists that came with Frog';
  $('update').disabled = l.updating;
  $('allowed-row').hidden = !s.unshielded_sites.length;
  $('allowed').replaceChildren(...s.unshielded_sites.map(name => {
    const b = make('button', { textContent: 'Turn on' });
    b.onclick = () => set('unshielded_sites', s.unshielded_sites.filter(x => x !== name));
    return make('li', {}, make('span', { textContent: name }), b);
  }));
  $('sites-note').textContent = s.sites.length ? `Showing ${s.sites.length} sites you chose.` : 'Showing the sites you visit most.';
  $('sites-reset').hidden = !s.sites.length;
  $('imports').replaceChildren(...importButtons(state));
  $('import-note').textContent = state.import_note || (state.imports.length ? 'Passwords stay in your old browser.' : 'No other browser found on this PC.');
  const u = state.update;
  $('version').textContent = `Frog ${state.version}`;
  $('update-note').textContent = !u.able ? "This copy isn't installed, so it doesn't update itself."
    : u.percent != null ? `Getting ${u.found}…`
    : u.ready ? `${u.found} is in place. It starts when you restart Frog.`
    : u.error ? `That didn't work: ${u.error}`
    : u.found ? `${u.found} is ready to download.`
    : u.checked ? `Up to date. Checked ${ago(u.checked)}.` : 'Not checked yet.';
  $('update-frog').textContent = u.ready ? 'Restart now' : u.found ? `Update to ${u.found}` : u.busy ? 'Checking…' : 'Check now';
  $('update-frog').disabled = u.busy;
  $('update-frog').hidden = $('updates-row').hidden = !u.able;
  $('update-frog').onclick = () => send(u.ready || u.found ? 'update' : 'check-update');
  $('about').textContent = `Frog ${state.version}, on Chromium ${state.engine}`;
  mark();
};
on.cleared = () => { $('clear-note').textContent = 'Cleared.'; };

$('update').onclick = () => send('update-lists');
$('usage').onclick = () => send('usage');
$('ask').onclick = () => send('ask');
$('default').onclick = () => send('default-browser');
$('sites-reset').onclick = () => set('sites', []);
// The first click arms the button and the second one clears.
let armed;
$('clear').onclick = ({ target: b }) => {
  clearTimeout(armed);
  if (b.classList.toggle('danger')) {
    b.textContent = 'Click again to clear';
    armed = setTimeout(() => { b.classList.remove('danger'); b.textContent = 'Clear everything…'; }, 4000);
  } else {
    b.textContent = 'Clear everything…';
    send('clear-data');
  }
};
