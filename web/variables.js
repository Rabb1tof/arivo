import { phrase, MessageError, setText, setLabel, joinText } from './language.js';
import { html, on, button, field, area, help } from './components.js';

function savedVariable(key, template) {
  return html`<div class="saved-var" data-key="${key}">
    <div class="spread wrap">
      <b class="break">${key}</b>
      <div class="actions">
        ${button('var-edit', phrase('action.edit'), { id: key, title: phrase('build.edit_var', { name: key }) })}
        ${template ? '' : button('var-remove', phrase('action.remove'), { id: key, kind: 'danger', title: phrase('build.remove_var', { name: key }) })}
        <span hidden
          >${button('var-undo', phrase('build.undo'), { id: key, title: phrase('build.undo_var', { name: key }) })}</span
        >
      </div>
    </div>
    <div class="var-input" hidden>
      ${field('variable.' + key, phrase('build.new_var', { name: key }), '', { type: 'password', maxLength: 4096, autocomplete: 'new-password' })}
      ${button('var-show', phrase('advisory.show'), { id: key, title: phrase('build.show_new', { name: key }) })}
    </div>
    <small class="bad" hidden>${phrase('build.removing')}</small>
  </div>`;
}

export function variableFields(keys, fork, template = false) {
  return html`<div id="variables" class="col" tabindex="-1">
    ${
      keys.length
        ? html`<div class="row">
              <strong>${phrase('build.saved_vars', { count: keys.length })}</strong>
              ${help(phrase('build.keep_values'), phrase('build.edit_values'))}
            </div>
            ${keys.map((key) => savedVariable(key, template))}`
        : ''
    }
    ${
      template
        ? ''
        : area(
            'env',
            keys.length ? phrase('build.add_values') : phrase('build.env'),
            '',
            'LOG_LEVEL=info',
            3,
            fork
              ? joinText(phrase('build.variable_format'), ' ', phrase('build.fork'))
              : phrase('build.variable_format'),
          )
    }
  </div>`;
}

for (const action of ['edit', 'remove', 'undo']) {
  on('var-' + action, (_, b) => {
    const row = b.closest('.saved-var');
    const input = row.querySelector('input');
    const edited = action === 'edit';
    row.dataset.changeType = action;
    row.querySelector('.var-input').hidden = !edited;
    row.querySelector('small').hidden = action !== 'remove';
    row.querySelector('[data-action=var-edit]').hidden = action !== 'undo';
    const remove = row.querySelector('[data-action=var-remove]');
    if (remove) remove.hidden = action !== 'undo';
    row.querySelector('[data-action=var-undo]').parentElement.hidden = action === 'undo';
    input.value = '';
    input.type = 'password';
    input.required = edited;
    const show = row.querySelector('[data-action=var-show]');
    setText(show, phrase('advisory.show'));
    setLabel(show, 'aria-label', phrase('build.show_new', { name: row.dataset.key }));
    input.dispatchEvent(new Event('input', { bubbles: true }));
    if (edited) input.focus();
  });
}

on('var-show', (name, b) => {
  const input = b.closest('.saved-var').querySelector('input');
  input.type = input.type === 'password' ? 'text' : 'password';
  setText(b, input.type === 'password' ? phrase('advisory.show') : phrase('build.hide'));
  setLabel(
    b,
    'aria-label',
    phrase(input.type === 'password' ? 'build.show_new' : 'build.hide_new', { name }),
  );
});

export function removedKeys(f) {
  return Array.from(
    f.querySelectorAll('.saved-var[data-change-type=remove]'),
    (row) => row.dataset.key,
  );
}

export function readVariables(f, raw) {
  const values = new Map();
  for (const line of (raw || '').split('\n')) {
    if (!line.trim()) continue;
    const pos = line.indexOf('=');
    const key = line.slice(0, pos).trim();
    if (pos < 1 || !/^[a-zA-Z_][a-zA-Z0-9_]*$/.test(key))
      throw new MessageError(phrase('build.env_format'));
    if (values.has(key)) throw new MessageError(phrase('build.duplicate', { name: key }));
    if (f.savedVars.includes(key))
      throw new MessageError(phrase('build.replace', { name: key, action: phrase('action.edit') }));
    values.set(key, line.slice(pos + 1));
  }
  for (const row of f.querySelectorAll('.saved-var[data-change-type=edit]')) {
    const input = row.querySelector('input');
    if (!input.value) throw new MessageError(phrase('build.enter_new', { name: row.dataset.key }));
    values.set(row.dataset.key, input.value);
  }
  return Object.fromEntries(values);
}
