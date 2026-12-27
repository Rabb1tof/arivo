import { $, html, paint, field, select, button, on } from './components.js';
import { state } from './client.js';

// Keep credentials in the current form. Discard values when its source changes.
const profiles = new WeakMap();
export const serviceInput = (value = '') =>
  field('service', 'Основной сервис Compose', value, { placeholder: 'Определить по файлу' });

export function composeEnv(f, variables) {
  const values = new Map(Object.entries(variables));
  for (const input of f.querySelectorAll('#compose-vars input')) {
    const key = input.name.slice('compose.'.length);
    if (!input.value) continue;
    if (values.has(key) && values.get(key) !== input.value)
      throw Error('Для ' + key + ' заданы разные значения. Оставьте одно.');
    values.set(key, input.value);
  }
  return Object.fromEntries(values);
}
export function readPaths(raw) {
  return raw
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => {
      const m = /^(\/[^\s]+)\s+([A-Za-z0-9._-]+):(\d{1,5})$/.exec(line);
      if (!m || Number(m[3]) < 1 || Number(m[3]) > 65535)
        throw Error('Укажите по одному пути на строку, например /api api:5000');
      return { prefix: m[1], service: m[2], port: Number(m[3]) };
    });
}
export const writePaths = (paths = []) =>
  paths.map((p) => p.prefix + ' ' + p.service + ':' + p.port).join('\n');
export function syncPublicUrl(f) {
  const input = f.elements.namedItem('compose.PUBLIC_URL');
  if (!input || input.dataset.manual || f.savedVars?.includes('PUBLIC_URL')) return;
  const host = f.direct ? '' : f.elements.domains.value.split(',')[0].trim().toLowerCase();
  const server = f.serverIp || ((f.targetNode ?? state.node) === 'local' ? location.hostname : '');
  input.value = host
    ? 'https://' + host
    : f.elements.expose.checked && f.elements.publish.value && server
      ? 'http://' + server + ':' + f.elements.publish.value
      : '';
}
export function chooseService(f) {
  const port = f.elements.port;
  if (port.dataset.suggested) {
    port.value = '';
    delete port.dataset.suggested;
  }
  const info = profiles.get(f);
  const service = f.elements.service.value;
  const ports = info?.services?.[service] || [];
  if (ports.length === 1 && !port.value && !port.dataset.manual) {
    port.value = ports[0];
    port.dataset.suggested = 'true';
  }
  const paths = f.elements.paths;
  if (!paths.dataset.manual && f.dataset.mode && !f.existing) {
    paths.value = !f.direct && service === info?.primary ? writePaths(info?.paths) : '';
  }
  const note = $('#compose-port');
  note.hidden = !ports.length;
  note.textContent =
    ports.length > 1
      ? 'Порты контейнера · ' + ports.join(', ') + '. Выберите нужный порт.'
      : ports.length
        ? 'Порт контейнера · ' + ports[0]
        : '';
  syncPublicUrl(f);
}
export function setProfile(f, info, keep = false) {
  if (!keep) {
    delete f.elements.paths.dataset.manual;
    f.elements.paths.value = '';
    $('#compose-paths').open = false;
  }
  const names = Object.keys(info?.services || {});
  const previous = keep ? f.elements.service.value : '';
  const selected = names.includes(previous)
    ? previous
    : info?.primary || (names.length === 1 ? names[0] : '');
  const values = new Map();
  if (keep)
    for (const input of f.querySelectorAll('#compose-vars input'))
      values.set(input.name, [input.value, input.dataset.manual]);
  profiles.set(f, info);
  paint(
    '#compose-target',
    names.length
      ? select(
          'service',
          'Основной сервис Compose',
          [
            ...(names.length > 1 ? [['', 'Выберите сервис']] : []),
            ...names.map((name) => [name, name]),
          ],
          selected,
        )
      : serviceInput(previous),
  );
  const required = Object.keys(info?.required || {});
  const inputs = info?.inputs || [];
  const common = inputs.filter((k) =>
    /^(?:POSTGRES_(?:DB|USER|PASSWORD)|MYSQL_(?:DATABASE|USER|PASSWORD|ROOT_PASSWORD)|JWT_(?:SECRET|ISSUER|AUDIENCE)|PUBLIC_URL|DB_PASSWORD|DATABASE_URL)$/.test(
      k,
    ),
  );
  const unsaved = (key) => !f.savedVars.includes(key) && !f.personalKeys?.has(key);
  const keys = [...new Set([...required, ...common])].filter(unsaved);
  const rest = inputs.filter((k) => unsaved(k) && !keys.includes(k));
  const fields = $('#compose-vars');
  const automatic = keys.filter(
    (key) => !required.includes(key) && (key === 'PUBLIC_URL' || info?.defaults?.[key]),
  );
  const important = keys.filter((key) => !automatic.includes(key));
  const row = (key) => {
    const secret =
      /PASSWORD|SECRET|TOKEN|DATABASE_URL|KEY|CREDENTIAL/.test(key) ||
      (required.includes(key) && !common.includes(key));
    return html`<div class="compose-var">
      ${field('compose.' + key, key, info.defaults?.[key] || '', {
        type: secret ? 'password' : 'text',
        maxLength: 4096,
        autocomplete: secret ? 'new-password' : 'off',
        placeholder:
          key === 'PUBLIC_URL'
            ? 'https://example.org'
            : required.includes(key)
              ? 'Обязательное значение'
              : 'Укажите значение',
      })}${/PASSWORD|SECRET/.test(key) ? button('compose-generate', 'Создать', { id: key, title: 'Создать случайное значение ' + key }) : ''}
      ${secret ? button('compose-show', 'Показать', { id: key, title: 'Показать или скрыть ' + key }) : ''}
    </div>`;
  };
  paint(
    fields,
    html`
      ${important.length ? html`<strong>Переменные Compose</strong>` : ''} ${important.map(row)}
      ${
        automatic.length
          ? html`<details class="compose-auto">
              <summary>Подставленные значения · ${automatic.length}</summary>
              <div class="grid2">${automatic.map(row)}</div>
            </details>`
          : ''
      }
      ${
        rest.length
          ? html`<details>
              <summary>Другие переменные · ${rest.length}</summary>
              <small class="break">Можно задать в «Профи» · ${rest.join(', ')}</small>
            </details>`
          : ''
      }
    `,
  );
  for (const input of fields.querySelectorAll('input')) {
    const prior = values.get(input.name);
    if (prior) {
      input.value = prior[0];
      if (prior[1]) input.dataset.manual = 'true';
    }
  }
  fields.hidden = !keys.length && !rest.length;
  $('#compose-error').textContent = info?.issue || '';
  $('#compose-error').hidden = !info?.issue;
  chooseService(f);
}
on('compose-generate', (id, b) => {
  const input = b.form.elements.namedItem('compose.' + id);
  if (input.value) throw Error('Чтобы создать новое значение, сначала очистите поле.');
  input.value = Array.from(crypto.getRandomValues(new Uint8Array(32)), (v) =>
    v.toString(16).padStart(2, '0'),
  ).join('');
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
});
on('compose-show', (id, b) => {
  const input = b.form.elements.namedItem('compose.' + id);
  input.type = input.type === 'password' ? 'text' : 'password';
  b.textContent = input.type === 'password' ? 'Показать' : 'Скрыть';
});
