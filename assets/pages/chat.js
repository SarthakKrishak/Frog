'use strict';
let state = null, choosing = '', live = null, queued = false, drafted = 0;
const log = $('log');

// ---- Markdown, built as elements so nothing in an answer can turn into code ----------------------

function inline(text) {
  const out = [];
  const re = /`([^`]+)`|\*\*(.+?)\*\*|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)|(https?:\/\/[^\s<>)\]]+[^\s<>)\].,;:!?])/g;
  let at = 0;
  for (const m of text.matchAll(re)) {
    out.push(text.slice(at, m.index));
    if (m[1]) out.push(make('code', { textContent: m[1] }));
    else if (m[2]) out.push(make('strong', {}, ...inline(m[2])));
    else {
      const url = m[4] ?? m[5], a = make('a', { href: url, title: url, textContent: m[3] ?? site(url) });
      a.onclick = e => { e.preventDefault(); send('open', { url }); };
      out.push(a);
    }
    at = m.index + m[0].length;
  }
  out.push(text.slice(at));
  return out;
}

function markdown(text) {
  const out = [];
  const lines = text.split('\n');
  const list = (tag, li) => { if (out.at(-1)?.tagName !== tag.toUpperCase()) out.push(make(tag)); out.at(-1).append(li); };
  let p = null;
  for (let i = 0; i < lines.length; i++) {
    const l = lines[i];
    let m;
    if (l.trimStart().startsWith('```')) {
      const code = [];
      while (++i < lines.length && !lines[i].trimStart().startsWith('```')) code.push(lines[i]);
      out.push(make('pre', {}, make('code', { textContent: code.join('\n') })));
    } else if (!l.trim()) { p = null; continue; }
    else if (m = l.match(/^#{1,6}\s+(.*)/)) out.push(make('h3', {}, ...inline(m[1])));
    else if (m = l.match(/^\s*[-*•]\s+(.*)/)) list('ul', make('li', {}, ...inline(m[1])));
    else if (m = l.match(/^\s*(\d+)[.)]\s+(.*)/)) list('ol', make('li', { value: +m[1] }, ...inline(m[2])));
    else if (/^\s*\|.*\|\s*$/.test(l)) {
      const cells = l.trim().slice(1, -1).split('|').map(c => c.trim());
      if (cells.every(c => /^:?-+:?$/.test(c))) continue;
      const first = out.at(-1)?.tagName !== 'TABLE';
      if (first) out.push(make('table'));
      out.at(-1).append(make('tr', {}, ...cells.map(c => make(first ? 'th' : 'td', {}, ...inline(c)))));
    } else {
      if (p) p.append(make('br'), ...inline(l)); else out.push(p = make('p', {}, ...inline(l)));
      continue;
    }
    p = null;
  }
  return out;
}

// ---- The conversation --------------------------------------------------------------------------------

function entry(e, i) {
  if (e.who === 'frog') { const d = make('div', { className: 'frog' }, ...markdown(e.text)); d.dataset.text = e.text; return d; }
  if (e.who === 'ask') {
    const open = !('answer' in e);
    const d = make('div', { className: `question${open ? '' : ' over'}` }, make('p', { textContent: open ? e.text : `${e.text} ${e.answer ? 'You said yes.' : 'You said no.'}` }));
    if (open) {
      const say = (label, yes) => { const b = make('button', { textContent: label, className: yes ? 'main' : '' }); b.onclick = () => send('chat-answer', { yes }); return b; };
      d.append(make('div', { className: 'buttons' }, say('Yes', true), say('No', false)));
    }
    return d;
  }
  return make('div', { className: e.who, textContent: e.text });
}

function start() {
  const d = make('div', { className: 'start' }, make('img', { src: 'logo.svg', alt: '' }), make('h2', { textContent: 'What shall we do?' }),
    make('p', { textContent: 'Frog can read your pages and work them for you. It asks before it buys, sends or deletes.' }));
  for (const [label, tabs] of [['Sum up this page', false], ['Compare what I have open', true], ['Find the cheapest one in my tabs', true]]) {
    const b = make('button', { textContent: label });
    b.onclick = () => ask(label, tabs);
    d.append(b);
  }
  if (state.taught.length) {
    d.append(make('div', { className: 'lessons' }, make('strong', { textContent: 'What you taught Frog' }), ...state.taught.map(t => {
      const play = make('button', { textContent: t.name, title: t.steps.join('\n') });
      play.onclick = () => send('teach-play', { name: t.name });
      const forget = make('button', { className: 'quiet icon', textContent: '\uE74D', title: 'Forget this', ariaLabel: `Forget ${t.name}` });
      forget.onclick = () => {
        // A second press, so one slip doesn't lose it.
        if (forget.dataset.sure) return send('teach-forget', { name: t.name });
        forget.dataset.sure = 1; forget.className = 'danger'; forget.textContent = 'Forget?';
      };
      return make('div', {}, play, forget);
    })));
  }
  return d;
}

const atEnd = () => log.scrollHeight - log.scrollTop - log.clientHeight < 60;

on.chat = s => {
  const stay = !atEnd() && state?.log.length === s.log.length;
  state = s;
  const p = s.providers.find(p => p.key === (choosing || s.provider)), ready = s.providers.find(p => p.key === s.provider).ready;

  $('spent').textContent = s.spent; $('spent').hidden = !s.costs.length;
  $('cost-list').replaceChildren(...s.costs.map(([m, usd, n]) => make('div', {}, make('span', { textContent: `${m} · ${n} ${n === 1 ? 'task' : 'tasks'}` }), make('strong', { textContent: usd }))));

  if (!ready) $('setup').hidden = false;
  $('providers').replaceChildren(...s.providers.map(x => {
    const b = make('button', { textContent: x.name + (x.ready ? ' ✓' : ''), role: 'radio' });
    b.setAttribute('role', 'radio'); b.setAttribute('aria-checked', String(x.key === p.key));
    b.onclick = () => { choosing = x.ready ? '' : x.key; $('key').value = ''; if (x.ready) send('chat-provider', { provider: x.key }); else on.chat(state); };
    return b;
  }));
  $('key').placeholder = p.ready ? 'Paste a new key to replace yours' : `Paste your ${p.name} key`;
  const link = make('a', { href: p.page, textContent: `Get a key from ${p.name}` });
  link.onclick = e => { e.preventDefault(); send('open', { url: p.page }); };
  const more = [link];
  if (p.ready) { const f = make('a', { href: '#', textContent: 'Forget my key' }); f.onclick = e => { e.preventDefault(); send('chat-key', { provider: p.key, key: '' }); }; more.push(' · ', f); }
  $('key-help').replaceChildren(...more);
  $('model-row').hidden = !p.ready || !!choosing;
  $('model').replaceChildren(...s.models.map(([id, name]) => make('option', { value: id, textContent: name, selected: id === s.model })));

  $('note').textContent = s.listening ? 'Listening…' : s.note; $('note').hidden = !$('note').textContent;
  $('mic').classList.toggle('on', s.listening);
  $('mic').title = `Hold to talk. ${s.voice_keys} works anywhere.`;

  log.replaceChildren(...(s.log.length ? s.log.map(entry) : ready || s.taught.length ? [start()] : []));
  live = s.log.at(-1)?.who === 'frog' ? log.lastElementChild : null;
  const waiting = s.log.some(e => e.who === 'ask' && !('answer' in e));
  if (s.busy && !waiting) log.append(make('div', { className: 'working' }, make('i'), make('span', { textContent: 'Working…' })));
  $('send').textContent = s.busy ? '\uE71A' : '\uE74A';
  $('send').title = $('send').ariaLabel = s.busy ? 'Stop' : 'Send';

  if (s.draft[1] && s.draft[0] !== drafted) {
    drafted = s.draft[0];
    $('text').value = [$('text').value.trim(), s.draft[1]].filter(Boolean).join(' ');
    $('text').focus();
    send('chat-draft');
  }

  $('teaching').hidden = !s.teaching;
  $('teach').hidden = !!s.teaching;
  $('taught-steps').replaceChildren(...(s.teaching ?? []).map(t => make('li', { textContent: t })));
  $('taught-steps').scrollTop = 1e6;
  if (!stay) log.scrollTop = log.scrollHeight;
};

on.say = ({ text }) => {
  if (!live) return;
  live.dataset.text += text;
  // Answers come in many small pieces, drawn once a frame at most.
  if (queued) return;
  queued = true;
  requestAnimationFrame(() => {
    queued = false;
    if (!live) return;
    const end = atEnd();
    live.replaceChildren(...markdown(live.dataset.text));
    if (end) log.scrollTop = log.scrollHeight;
  });
};
on.focus = () => { const e = $('setup').hidden || state?.providers.find(p => p.key === state.provider).ready ? $('text') : $('key'); e.focus(); };

function ask(text, tabs = $('tabs').checked) {
  if (!text.trim() || !state || state.busy) return;
  if (!state.providers.find(p => p.key === state.provider).ready) { $('setup').hidden = false; $('key').focus(); return; }
  send('chat-send', { text, tabs });
  $('text').value = ''; $('tabs').checked = false; $('setup').hidden = $('costs').hidden = true;
}

$('ask').onsubmit = e => { e.preventDefault(); if (state?.busy) send('chat-stop'); else ask($('text').value); };
$('text').onkeydown = e => { if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); ask($('text').value); } };
addEventListener('keydown', e => { if (e.key === 'Escape') send(state?.busy ? 'chat-stop' : 'chat-close'); });
$('new').onclick = () => { send('chat-new'); $('text').focus(); };
$('close').onclick = () => send('chat-close');
$('setup-open').onclick = () => { $('setup').hidden = !$('setup').hidden; $('costs').hidden = true; choosing = ''; };
$('spent').onclick = () => { $('costs').hidden = !$('costs').hidden; $('setup').hidden = true; };
$('key-form').onsubmit = e => {
  e.preventDefault();
  const key = $('key').value;
  if (!key.trim()) return $('key').focus();
  send('chat-key', { provider: choosing || state.provider, key });
  $('key').value = ''; choosing = '';
};
$('model').onchange = () => send('chat-model', { model: $('model').value });
$('teach').onclick = () => send('teach-start');
$('teach-cancel').onclick = () => send('teach-cancel');
$('teach-form').onsubmit = e => { e.preventDefault(); const name = $('teach-name').value.trim(); if (!name) return $('teach-name').focus(); send('teach-save', { name }); $('teach-name').value = ''; };
$('mic').onpointerdown = e => { $('mic').setPointerCapture(e.pointerId); send('voice', { on: true }); };
$('mic').onpointerup = $('mic').onpointercancel = () => send('voice', { on: false });

addEventListener('DOMContentLoaded', () => send('chat'));
