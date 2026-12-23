'use strict';
const $ = id => document.getElementById(id);
const send = (cmd, more = {}) => chrome.webview.postMessage({ cmd, ...more });
const make = (tag, props = {}, ...children) => {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...children);
  return e;
};
/** Handlers for messages from the browser, by type. Each page adds its own. */
const on = {};
const site = url => { try { return new URL(url).host.replace(/^www\./, ''); } catch { return ''; } };

function applyLook({ dark, ...colours }) {
  const s = document.documentElement.style;
  s.colorScheme = dark ? 'dark' : 'light';
  for (const [k, v] of Object.entries(colours)) s.setProperty(`--${k}`, v);
}
// The last look, so a page doesn't open in the wrong colours while it asks for the current one.
try { applyLook(JSON.parse(localStorage.look)); } catch { /* the first time */ }

const ago = secs => {
  const mins = Math.round((Date.now() / 1000 - secs) / 60);
  const f = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
  if (mins < 1) return 'just now';
  if (mins < 60) return f.format(-mins, 'minute');
  if (mins < 1440) return f.format(-Math.round(mins / 60), 'hour');
  return f.format(-Math.round(mins / 1440), 'day');
};

/** Swatches for a profile's colour. */
const swatches = (themes, current, pick) => themes.map(t => {
  const b = make('button', { title: t.name, ariaLabel: t.name, ariaPressed: String(t.key === current) });
  b.style.background = `radial-gradient(circle at 70% 75%, ${t.accent} 0 22%, transparent 23%), linear-gradient(${t.from}, ${t.to})`;
  b.onclick = () => pick(t.key);
  return b;
});

/** Shows the value of every control that has a setting's name. */
function fillControls(settings) {
  for (const e of document.querySelectorAll('[data-key]')) {
    const v = settings[e.dataset.key];
    if (e.type === 'checkbox') e.checked = v;
    else {
      // Keep a value set by hand in settings.json selectable.
      if (e.tagName === 'SELECT' && ![...e.options].some(o => o.value === String(v))) e.append(make('option', { value: v, textContent: String(v) }));
      e.value = String(v);
    }
  }
}
for (const e of document.querySelectorAll('[data-key]')) {
  // Sliders show what they do while they move.
  e.addEventListener(e.type === 'range' ? 'input' : 'change', () => send('set', { key: e.dataset.key, value: e.type === 'checkbox' ? e.checked : 'number' in e.dataset ? Number(e.value) : e.value }));
}

const importButtons = state => state.imports.map(i => {
  const b = make('button', { textContent: i.name });
  b.onclick = () => send('import', { from: i.key });
  return b;
});

chrome.webview.addEventListener('message', ({ data }) => {
  if (data.type === 'state') {
    applyLook(data.look);
    try { localStorage.look = JSON.stringify(data.look); } catch { /* storage is off */ }
  }
  on[data.type]?.(data);
});
// Once the page's own script has run too, or a quick answer finds no handler.
addEventListener('DOMContentLoaded', () => send('state'));
