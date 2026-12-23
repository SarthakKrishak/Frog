// How Frog reads and works a page for the assistant, for voice and for what it was taught.
// Runs in a world of its own: it sees the page's elements, but the page can't see or change it.
globalThis.frogAgent ??= (() => {
  const refs = new Map(), numbers = new WeakMap();
  let next = 1;
  const clean = s => (s ?? '').replace(/\s+/g, ' ').trim();
  const cut = (s, n) => s.length > n ? s.slice(0, n - 1) + '…' : s;
  const role = e => e.getAttribute('role') ?? '';
  const editable = e => e.isContentEditable && !e.parentElement?.isContentEditable;
  const ACTS = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[contenteditable=""],[contenteditable=true],[contenteditable=plaintext-only],[role=button],[role=link],[role=menuitem],[role=menuitemradio],[role=menuitemcheckbox],[role=tab],[role=option],[role=checkbox],[role=radio],[role=switch],[role=combobox],[role=textbox],[role=searchbox],[onclick]';
  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'SVG', 'svg', 'CANVAS', 'IFRAME', 'OBJECT', 'HEAD', 'LINK', 'META']);
  const BLOCK = /^(block|flex|grid|table|table-row|list-item|flow-root)$/;

  const seen = e => {
    if (!e.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    const r = e.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const secret = e => e.tagName === 'INPUT' && (e.type === 'password' || /password|cc-|one-time-code/.test(e.autocomplete) || /card.?(number|no)|cardnum|cvv|cvc|security.?code|\bssn\b|\biban\b|\botp\b/i.test(`${e.name} ${e.id} ${e.placeholder} ${e.getAttribute('aria-label') ?? ''}`));
  const label = e => {
    const by = (e.getAttribute('aria-labelledby') ?? '').split(/\s+/).map(id => id && e.getRootNode().getElementById?.(id)?.textContent).filter(Boolean).join(' ');
    const own = e.matches('input,select,textarea') ? (e.type === 'submit' || e.type === 'button' || e.type === 'reset' ? e.value || e.type : [...e.labels ?? []].map(l => l.innerText).join(' ')) : editable(e) ? '' : e.innerText;
    return cut(clean(e.getAttribute('aria-label') || by || own || e.placeholder || e.title || e.querySelector?.('img[alt]')?.alt || e.name || ''), 140);
  };
  const kind = e => {
    const r = role(e), t = e.tagName;
    if (t === 'SELECT') return 'choice';
    if (t === 'TEXTAREA' || editable(e) || r === 'textbox' || r === 'searchbox') return 'field';
    if (t === 'INPUT') return /^(checkbox|radio)$/.test(e.type) ? e.type : /^(submit|button|reset|image|file|color|range)$/.test(e.type) ? 'button' : 'field';
    if (r === 'checkbox' || r === 'radio' || r === 'switch') return 'checkbox';
    return t === 'A' || r === 'link' ? 'link' : 'button';
  };
  const ref = e => {
    let n = numbers.get(e);
    if (!n) { n = next++; numbers.set(e, n); refs.set(n, new WeakRef(e)); }
    return n;
  };
  const find = n => { const e = refs.get(Number(n))?.deref(); return e?.isConnected ? e : null; };

  /** The page as text, with a number on everything that can be used. */
  function read(from = 0, limit = 9000) {
    const lines = [];
    let line = '';
    const flush = () => { const s = line.replace(/\s+/g, ' ').trim(); if (s) lines.push(s); line = ''; };
    const walk = e => {
      if (SKIP.has(e.tagName) || e.getAttribute('aria-hidden') === 'true') return;
      const s = getComputedStyle(e);
      if (s.display === 'none' || s.visibility === 'hidden' && !e.children.length) return;
      const block = BLOCK.test(s.display);
      if (block) flush();
      if (e.matches(ACTS)) {
        if (seen(e)) {
          const k = kind(e), n = ref(e), name = label(e);
          let extra = '';
          if (k === 'field') extra = secret(e) ? ' (private: only the user may fill this in)' : ` value="${cut(clean(e.value ?? e.innerText), 80)}"`;
          else if (k === 'choice') extra = ` chosen="${clean(e.selectedOptions[0]?.text)}" options: ${cut([...e.options].map(o => clean(o.text)).join(' | '), 300)}`;
          else if (k === 'checkbox' || k === 'radio') extra = e.checked ?? e.getAttribute('aria-checked') === 'true' ? ' (on)' : ' (off)';
          if (e.disabled || e.getAttribute('aria-disabled') === 'true') extra += ' (disabled)';
          line += ` [${n}] ${k} "${name}"${extra} `;
        }
        if (block) flush();
        return;
      }
      if (/^H[1-6]$/.test(e.tagName)) { flush(); line = '#'.repeat(e.tagName[1]) + ' '; }
      if (e.tagName === 'IMG' && e.alt && seen(e)) line += ` (image: ${cut(clean(e.alt), 80)}) `;
      for (const c of (e.shadowRoot ?? e).childNodes) {
        if (c.nodeType === 3) line += c.data; else if (c.nodeType === 1) walk(c);
      }
      if (e.tagName === 'SLOT') for (const c of e.assignedNodes()) { if (c.nodeType === 3) line += c.data; else if (c.nodeType === 1) walk(c); }
      if (e.tagName === 'TD' || e.tagName === 'TH') line += ' | ';
      if (block || e.tagName === 'BR') flush();
    };
    // What a dialog says comes first, since it covers the rest.
    const dialogs = [...document.querySelectorAll('dialog[open],[role=dialog],[role=alertdialog],[aria-modal=true]')].filter(seen).slice(0, 2);
    for (const d of dialogs) { lines.push('(dialog on top of the page)'); walk(d); flush(); lines.push('(end of dialog)'); }
    if (document.body) walk(document.body);
    flush();
    const text = lines.join('\n'), end = Math.min(text.length, from + limit);
    const at = Math.round(100 * scrollY / Math.max(1, document.documentElement.scrollHeight - innerHeight));
    return { url: location.href, title: document.title, text: text.slice(from, end), from, length: text.length, scrolled: Math.min(100, at) };
  }

  /** What an element is, so Frog can tell whether to ask before using it. */
  function look(e) {
    if (!e) return null;
    const form = e.form ?? e.closest('form');
    const fields = form ? [...form.elements] : [];
    const submits = !!form && (e.type === 'submit' || e.type === 'image' || e.tagName === 'BUTTON' && e.type === 'submit');
    const search = /search|query|^q$/i.test(`${role(e)} ${e.type} ${e.name} ${e.id} ${form?.getAttribute('role')} ${form?.action}`) || !!e.closest('[role=search],search') || fields.some(f => f.type === 'search' || f.name === 'q');
    return { kind: kind(e), label: label(e), submits, search, secret: secret(e), upload: e.type === 'file', post: form?.method === 'post', private: fields.some(secret), href: e.href?.startsWith?.('http') ? e.href : '', download: e.hasAttribute('download') };
  }

  const event = (e, C, type, more = {}) => e.dispatchEvent(new C(type, { bubbles: true, cancelable: true, composed: true, view: window, ...more }));
  function click(e) {
    e.scrollIntoView({ block: 'center', behavior: 'instant' });
    const r = e.getBoundingClientRect(), at = { clientX: r.x + r.width / 2, clientY: r.y + r.height / 2, button: 0 };
    // The thing under the pointer gets the press, as with a real mouse.
    const top = document.elementFromPoint(at.clientX, at.clientY), on = top && e.contains(top) ? top : e;
    event(on, PointerEvent, 'pointerover', at); event(on, MouseEvent, 'mouseover', at);
    event(on, PointerEvent, 'pointerdown', { ...at, buttons: 1, isPrimary: true, pointerType: 'mouse' }); event(on, MouseEvent, 'mousedown', { ...at, buttons: 1, detail: 1 });
    e.focus?.({ preventScroll: true });
    event(on, PointerEvent, 'pointerup', { ...at, isPrimary: true, pointerType: 'mouse' }); event(on, MouseEvent, 'mouseup', { ...at, detail: 1 });
    if (on.click) on.click(); else event(on, MouseEvent, 'click', { ...at, detail: 1 });
  }
  function type(e, text, enter) {
    e.scrollIntoView({ block: 'center', behavior: 'instant' });
    e.focus({ preventScroll: true });
    if (e.tagName === 'SELECT') {
      const want = clean(text).toLowerCase(), all = [...e.options];
      const o = all.find(o => clean(o.text).toLowerCase() === want) ?? all.find(o => clean(o.text).toLowerCase().includes(want)) ?? all.find(o => o.value === text);
      if (!o) return 'There is no such option.';
      e.value = o.value;
    } else if ('value' in e) {
      // Through the prototype, or frameworks that keep their own copy don't notice.
      Object.getOwnPropertyDescriptor(e.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype, 'value').set.call(e, text);
    } else {
      getSelection().selectAllChildren(e);
      document.execCommand('insertText', false, text);
    }
    if ('value' in e) { event(e, InputEvent, 'input', { inputType: 'insertText', data: text }); event(e, Event, 'change'); }
    if (enter) {
      const k = { key: 'Enter', code: 'Enter', keyCode: 13, which: 13 };
      const go = event(e, KeyboardEvent, 'keydown', k);
      event(e, KeyboardEvent, 'keyup', k);
      if (go && e.form && e.tagName === 'INPUT') e.form.requestSubmit(e.form.querySelector('[type=submit]:not([disabled]),button:not([type]):not([disabled])') ?? undefined);
    }
    return '';
  }
  function scroll(to) {
    // The page itself, or the biggest thing in it that scrolls.
    let e = document.scrollingElement;
    if (!e || e.scrollHeight <= innerHeight + 4) {
      e = [...document.querySelectorAll('main,div,section,ul')].filter(x => x.scrollHeight > x.clientHeight + 40 && x.clientHeight > innerHeight / 3 && /auto|scroll/.test(getComputedStyle(x).overflowY)).sort((a, b) => b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight)[0] ?? e;
    }
    if (!e) return;
    e.scrollTo({ top: { down: e.scrollTop + innerHeight * .85, up: e.scrollTop - innerHeight * .85, top: 0, bottom: e.scrollHeight }[to], behavior: 'instant' });
  }

  // ---- Teaching: how to find an element again another day ----------------------------------

  const path = e => {
    const out = [];
    for (; e && e !== document.documentElement && out.length < 7; e = e.parentElement) {
      if (e.id && !/\d{3,}|^:|[:.]/.test(e.id)) { out.unshift(`#${CSS.escape(e.id)}`); break; }
      const same = [...e.parentElement?.children ?? []].filter(c => c.tagName === e.tagName);
      out.unshift(e.tagName.toLowerCase() + (same.length > 1 ? `:nth-of-type(${same.indexOf(e) + 1})` : ''));
    }
    return out.join('>');
  };
  const describe = e => ({ kind: kind(e), tag: e.tagName, label: label(e), name: e.getAttribute('name') ?? '', path: path(e) });
  function locate(d) {
    const all = [...document.querySelectorAll(ACTS)].filter(seen).filter(e => kind(e) === d.kind);
    const at = (() => { try { return document.querySelector(d.path); } catch { return null; } })();
    const same = all.filter(e => d.label && label(e) === d.label);
    if (same.length) return same.includes(at) ? at : same[0];
    const named = d.name && all.filter(e => e.getAttribute('name') === d.name);
    if (named?.length) return named.includes(at) ? at : named[0];
    // Counts in labels change, as in "Inbox (3)".
    const words = s => s.toLowerCase().replace(/[\d\W_]+/g, ' ').trim();
    return all.find(e => words(d.label) && words(label(e)) === words(d.label)) ?? (at && kind(at) === d.kind && !d.label ? at : null);
  }
  /** Reports what the user does, one step at a time, never what goes into private fields. */
  function watch(tell) {
    if (globalThis.frogWatching) return;
    globalThis.frogWatching = true;
    let entered = null, enteredAt = -1e4;
    const text = e => { const k = kind(e); return k === 'field' || k === 'choice'; };
    const report = (e, enter) => {
      if (secret(e)) return tell({ do: 'private', on: describe(e) });
      tell({ do: 'type', on: describe(e), text: e.tagName === 'SELECT' ? clean(e.selectedOptions[0]?.text) : (e.value ?? e.innerText).slice(0, 2000), enter });
    };
    addEventListener('click', v => {
      if (!v.isTrusted) return;
      // Enter in a form also presses its button, which was reported already.
      if (v.detail === 0 && performance.now() - enteredAt < 400) return;
      const e = v.composedPath()[0]?.closest?.(ACTS);
      if (e && !text(e)) tell({ do: 'click', on: describe(e) });
    }, true);
    addEventListener('change', v => { if (v.isTrusted && text(v.target) && v.target !== entered) report(v.target, false); }, true);
    addEventListener('focusout', v => { if (editable(v.target) && v.target !== entered && clean(v.target.innerText)) report(v.target, false); }, true);
    addEventListener('keydown', v => {
      entered = null;
      if (v.isTrusted && v.key === 'Enter' && !v.shiftKey && !v.isComposing && text(v.target) && v.target.tagName !== 'SELECT') { report(v.target, true); entered = v.target; enteredAt = performance.now(); }
    }, true);
  }

  const act = (e, what, value, enter) => {
    if (!e) return 'That is not on the page any more. Read the page again.';
    if (e.disabled || e.getAttribute('aria-disabled') === 'true') return 'It is disabled.';
    if (what === 'click') { click(e); return ''; }
    if (kind(e) !== 'field' && kind(e) !== 'choice') return 'Text can only go into a field or a choice.';
    return type(e, value, enter);
  };
  return { read, find, look, act, scroll, locate, watch };
})();
