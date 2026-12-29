import { html, on, button, field, area, help } from './components.js';

function savedVariable(key, template) {
  return html`<div class="saved-var" data-key="${key}">
    <div class="spread wrap">
      <b class="break">${key}</b>
      <div class="actions">
        ${button('var-edit', 'Изменить', { id: key, title: 'Изменить ' + key })}
        ${template ? '' : button('var-remove', 'Удалить', { id: key, kind: 'danger', title: 'Удалить ' + key })}
        <span hidden
          >${button('var-undo', 'Отменить', { id: key, title: 'Отменить изменение ' + key })}</span
        >
      </div>
    </div>
    <div class="var-input" hidden>
      ${field('variable.' + key, 'Новое значение ' + key, '', { type: 'password', maxLength: 4096, autocomplete: 'new-password' })}
      ${button('var-show', 'Показать', { id: key, title: 'Показать или скрыть новое значение ' + key })}
    </div>
    <small class="bad" hidden>Будет удалена при обновлении</small>
  </div>`;
}

export function variableFields(keys, fork, template = false) {
  return html`<div id="variables" class="col" tabindex="-1">
    ${
      keys.length
        ? html`<div class="row">
              <strong>Сохранённые переменные · ${keys.length}</strong>
              ${help('Сохранённые значения скрыты. Меняйте только нужные переменные. Остальные сохранятся при обновлении.', 'Изменение переменных')}
            </div>
            ${keys.map((key) => savedVariable(key, template))}`
        : ''
    }
    ${
      template
        ? ''
        : area(
            'env',
            keys.length ? 'Добавить переменные' : 'Переменные окружения',
            '',
            'LOG_LEVEL=info',
            3,
            'По одной переменной KEY=value на строку. Изменения применятся при обновлении инстанса.' +
              (fork ? ' Секреты основного инстанса не копируются.' : ''),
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
    row.querySelector('[data-action=var-show]').textContent = 'Показать';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    if (edited) input.focus();
  });
}

on('var-show', (_, b) => {
  const input = b.closest('.saved-var').querySelector('input');
  input.type = input.type === 'password' ? 'text' : 'password';
  b.textContent = input.type === 'password' ? 'Показать' : 'Скрыть';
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
      throw Error('Укажите переменные в формате KEY=value');
    if (values.has(key)) throw Error('Переменная ' + key + ' указана дважды.');
    if (f.savedVars.includes(key))
      throw Error('Для замены ' + key + ' нажмите «Изменить» рядом с её именем.');
    values.set(key, line.slice(pos + 1));
  }
  for (const row of f.querySelectorAll('.saved-var[data-change-type=edit]')) {
    const input = row.querySelector('input');
    if (!input.value)
      throw Error('Введите новое значение ' + row.dataset.key + ' или отмените изменение.');
    values.set(row.dataset.key, input.value);
  }
  return Object.fromEntries(values);
}
