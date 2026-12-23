'use strict';
// History, bookmarks, notes and extensions: one list each.
const page = document.body.dataset.page;
const empty = text => make('div', { className: 'empty' }, make('img', { src: 'logo.svg', alt: '' }), make('p', { textContent: text }));
const box = rows => make('div', { className: 'box' }, ...rows);
const link = (url, title, detail) => {
  const a = make('a', { href: url, title: url }, title || url, make('span', { textContent: detail }));
  a.onclick = e => { e.preventDefault(); send('open', { url }); };
  return a;
};
const removeButton = (row, act) => {
  const b = make('button', { textContent: 'Remove' });
  b.onclick = () => { act(); row().remove(); };
  return b;
};

on.history = ({ query, visits }) => {
  if (query !== $('query').value.trim()) return;
  const day = t => new Date(t * 1000).toLocaleDateString('en', { weekday: 'long', month: 'long', day: 'numeric' });
  const out = [];
  let current = '', rows = [];
  for (const v of visits) {
    // Search results are ranked, so only the plain list is grouped by day.
    if (!query && day(v.last) !== current) {
      if (rows.length) out.push(box(rows));
      rows = [];
      out.push(make('h2', { textContent: current = day(v.last) }));
    }
    const at = new Date(v.last * 1000);
    const time = make('time', { textContent: query ? at.toLocaleDateString('en', { month: 'short', day: 'numeric' }) : at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) });
    const row = make('div', { className: 'visit' }, time, link(v.url, v.title, site(v.url)));
    row.append(removeButton(() => row, () => send('forget', { url: v.url })));
    rows.push(row);
  }
  if (rows.length) out.push(box(rows));
  $('list').replaceChildren(...(out.length ? out : [empty(query ? 'No pages match.' : 'Pages you visit will show up here.')]));
};
on.closed = ({ tabs }) => {
  $('closed-box').hidden = !tabs.length;
  $('closed').replaceChildren(...tabs.slice(0, 8).map(t => {
    const a = link(t.url, t.title, site(t.url));
    a.onclick = e => { e.preventDefault(); send('reopen', { id: t.id }); };
    return make('div', { className: 'visit' }, a);
  }));
};
on.bookmarks = ({ query, all }) => {
  if (query !== $('query').value.trim()) return;
  const out = [];
  let folder = '', rows = [];
  for (const [url, title, where] of all) {
    if (where !== folder) {
      if (rows.length) out.push(box(rows));
      rows = [];
      out.push(make('h2', { textContent: folder = where }));
    }
    const row = make('div', { className: 'visit' }, link(url, title, site(url)));
    row.append(removeButton(() => row, () => send('unbookmark', { url })));
    rows.push(row);
  }
  if (rows.length) out.push(box(rows));
  $('list').replaceChildren(...(out.length ? out : [empty(query ? 'No bookmarks match.' : 'Press Ctrl+Shift+D on a page to keep it here.')]));
};
on.notes = ({ all }) => {
  $('list').replaceChildren(all.length ? box(all.map(([id, title, at]) => make('div', { className: 'visit' }, link(`frog://note/${id}`, title, ago(at))))) : empty('Nothing written yet.'));
};

if (page === 'history' || page === 'bookmarks') {
  const search = () => send(page, { query: $('query').value.trim() });
  let timer;
  $('query').oninput = () => { clearTimeout(timer); timer = setTimeout(search, 120); };
  search();
  if (page === 'history') send('closed');
  on.state = search;
} else if (page === 'notes') {
  send('notes');
  on.state = () => send('notes');
  $('new').onclick = () => send('new-note');
} else {
  $('store').onclick = () => send('open', { url: 'https://chromewebstore.google.com/category/extensions' });
  on.state = ({ extensions, extension_error }) => {
    $('error').textContent = extension_error;
    const rows = extensions.map(e => {
      const act = what => send('extension', { id: e.id, do: what });
      const toggle = make('input', { type: 'checkbox', className: 'switch', checked: e.enabled, ariaLabel: `${e.name} on` });
      toggle.onchange = () => act(toggle.checked ? 'on' : 'off');
      const options = make('button', { textContent: 'Options', hidden: !e.options || !e.enabled });
      options.onclick = () => act('options');
      const remove = make('button', { textContent: 'Remove' });
      remove.onclick = () => act('remove');
      return make('div', { className: 'row' }, make('div', {}, make('strong', { textContent: `${e.name} ${e.version}` }), make('p', { textContent: e.description }), make('p', { textContent: e.access.join(' · ') })),
        make('div', { className: 'buttons' }, options, remove, toggle));
    });
    $('list').replaceChildren(rows.length ? box(rows) : empty('No extensions yet.'));
  };
}
