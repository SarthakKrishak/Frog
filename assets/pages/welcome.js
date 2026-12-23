'use strict';
const steps = [...document.querySelectorAll('[data-step]')];
const show = n => steps.forEach((s, i) => { s.hidden = i !== n; });
// How far along each step is.
steps.forEach((s, n) => s.append(make('div', { className: 'dots', ariaHidden: 'true' }, ...steps.map((_, i) => make('i', { className: i === n ? 'on' : '' })))));
for (const b of document.querySelectorAll('[data-next]')) b.onclick = () => { const n = steps.indexOf(b.closest('[data-step]')) + 1; show(n); steps[n].querySelector('button')?.focus(); };
on.state = state => {
  const { settings: s, themes } = state;
  fillControls(s);
  document.querySelector('.themes').replaceChildren(...swatches(themes, s.profiles[0].theme, theme => send('set', { key: 'profiles', value: s.profiles.map((p, i) => i ? p : { ...p, theme }) })));
  $('side').ariaPressed = String(!s.tabs_on_top);
  $('top').ariaPressed = String(s.tabs_on_top);
  $('imports').replaceChildren(...importButtons(state));
  $('import-note').textContent = state.import_note || (state.imports.length ? '' : 'No other browser found on this PC.');
};
$('side').onclick = () => send('set', { key: 'tabs_on_top', value: false });
$('top').onclick = () => send('set', { key: 'tabs_on_top', value: true });
$('done').onclick = () => send('welcomed');
