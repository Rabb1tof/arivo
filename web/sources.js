import {
  $,
  html,
  paint,
  button,
  on,
  onChange,
  dialog,
  close,
  segmented,
  field,
} from './components.js';
import { state, mutate } from './client.js';
import { nodeName } from './targets.js';

const root = '/srv/arivo/sources/';
const server = (f) => f.elements.destination?.value ?? state.node;
export const serverTitle = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const local = (f) => !f.recipe && f.dataset.source !== 'git';
export const usesYaml = (f) =>
  local(f) && f.elements.method.value === 'compose' && f.dataset.compose === 'inline';
export const keepYaml = (f) => usesYaml(f) && f.savedYaml && !f.elements.yaml.value;

export function sourceSelector(p, edit, fork) {
  const sources = [
    ['docker', 'Docker-образ', 'projects'],
    ['compose', 'Docker Compose', 'layers'],
    ['systemd', 'Программа', 'services'],
    ['git', 'Из Git', 'branch'],
    ...(!edit && !fork ? [['templates', 'Из шаблона', 'overview']] : []),
  ].filter(([id]) => !edit || id === p.method || id === 'git');
  return segmented(
    'Источник приложения',
    'source-kind',
    sources,
    p.repo ? 'git' : p.method,
    'source-list',
  );
}

export function sourceFields(p) {
  return html` <div id="compose-origin" class="col field-source" hidden>
      ${segmented(
        'Где находится Compose',
        'compose-kind',
        [
          ['server', 'На сервере'],
          ['inline', 'Вставить или загрузить YAML'],
        ],
        p.inline_compose ? 'inline' : 'server',
      )}
    </div>
    <div id="server-file" class="col" hidden>
      <div class="spread wrap">
        <small id="source-server"></small>
        ${button('browse-source', 'Выбрать на сервере')}
      </div>
      <code class="break" id="source-path"></code>
    </div>
    <div id="source-input" class="col">
      ${field('source', 'Источник', p.inline_compose ? '' : p.source, { hint: 'Укажите источник для запуска.' })}
      <small id="source-help" class="break"></small>
    </div>
    <div class="col" id="source-yaml" hidden>
      <div class="spread wrap">
        <label for="inline-yaml">Содержимое Compose</label>
        ${button('load-compose', 'Выбрать файл с устройства')}
        <input type="file" accept=".yaml,.yml" data-change="load-compose" hidden />
      </div>
      <textarea
        id="inline-yaml"
        name="yaml"
        rows="8"
        spellcheck="false"
        maxlength="262144"
        placeholder="services:&#10;  web:&#10;    image: nginx:alpine"
      ></textarea>
      <small data-saved-yaml hidden
        >Используется сохранённый файл. Вставьте новый YAML, только если хотите заменить его.</small
      >
      <small
        >Один файл до 256 КиБ с готовыми образами. Загружать его на сервер не нужно. Для сборки из
        папки выберите «На сервере» или Git.</small
      >
      <small>Секреты задайте через переменные. Файл .env с устройства не читается.</small>
    </div>
    <div id="file-guide" hidden>
      <details>
        <summary>Как положить файл на сервер</summary>
        <p>
          Откройте выбранный сервер в SFTP или используйте SCP с правом записи. Создайте папку
          проекта в <code>${root}</code>. Загрузите файлы и разрешите чтение нужной службе.
        </p>
        <p id="file-example"></p>
        <p>Если выбрано несколько серверов, на каждом нужен тот же относительный путь.</p>
      </details>
    </div>`;
}

export function syncSources(f) {
  const method = f.elements.method.value;
  const fromServer = local(f) && method !== 'docker' && !usesYaml(f);
  $('#compose-origin').hidden = !local(f) || method !== 'compose';
  $('#source-yaml').hidden = !usesYaml(f);
  $('#source-input').hidden = usesYaml(f);
  $('#server-file').hidden = $('#file-guide').hidden = !fromServer;
  f.elements.method.closest('label').hidden = local(f) && !f.existing;
  f.elements.yaml.required = usesYaml(f) && !f.savedYaml;
  f.elements.source.required = local(f) && !usesYaml(f);
  $('[data-saved-yaml]').hidden = !keepYaml(f);
  const input = f.elements.source;
  input.setCustomValidity('');
  const hint = $('#source-help');
  hint.hidden = !local(f) || usesYaml(f);
  if (!local(f) || usesYaml(f)) return;
  if (method === 'docker') {
    hint.textContent = 'Укажите образ с тегом, например nginx:alpine. Файлы на сервере не нужны.';
    return;
  }
  const compose = method === 'compose';
  input.placeholder = compose ? 'shop/compose.yaml' : 'bot/bot-linux-amd64';
  if (input.value.startsWith(root)) input.value = input.value.slice(root.length);
  const path = input.value.trim();
  const invalid = path && (path.startsWith('/') || path.split('/').includes('..'));
  if (invalid)
    input.setCustomValidity(
      'Укажите путь внутри ' + root + ' без переходов в родительский каталог.',
    );
  input.closest('label').querySelector('span').textContent = compose
    ? 'Файл Compose в папке ' + root
    : 'Программа в папке ' + root;
  $('#source-server').textContent = 'Сервер · ' + serverTitle(server(f));
  paint('#source-path', html`${root}<wbr />${invalid ? '' : path}`);
  hint.textContent = compose
    ? 'Если в файле есть build, положите рядом папку сборки с Dockerfile.'
    : 'Готовая программа Linux. Arivo скопирует один файл и запустит его как ./app.';
  $('#file-example').textContent = compose
    ? 'Для /srv/arivo/sources/shop/compose.yaml укажите shop/compose.yaml. Папка сборки отсчитывается от файла Compose.'
    : 'Для /srv/arivo/sources/bot/bot-linux-amd64 укажите bot/bot-linux-amd64. Выберите готовый файл под архитектуру сервера.';
}

on('load-compose', (_, b) => b.form.querySelector('[data-change=load-compose]').click());
onChange('load-compose', async (_, input) => {
  const f = input.form;
  const file = input.files[0];
  if (!file) return;
  input.value = '';
  if (!/\.ya?ml$/i.test(file.name) || file.size > 262144)
    throw Error('Выберите один файл .yaml или .yml до 256 КиБ.');
  const before = f.elements.yaml.value;
  let yaml;
  try {
    yaml = new TextDecoder('utf-8', { fatal: true }).decode(await file.arrayBuffer());
  } catch {
    throw Error('Не удалось прочитать файл. Сохраните YAML в кодировке UTF-8.');
  }
  if (!f.isConnected || !usesYaml(f) || f.elements.yaml.value !== before) return;
  if (!yaml.trim()) throw Error('Файл пуст. Выберите файл Compose с разделом services.');
  f.elements.yaml.value = yaml;
  f.elements.yaml.dispatchEvent(new Event('input', { bubbles: true }));
  f.elements.yaml.focus();
});

on('browse-source', async (directory, b) => {
  const f = $('#deploy-form');
  const id = server(f);
  const method = f.elements.method.value;
  const result = await mutate('source-files', { directory, method }, id);
  if (
    !b.isConnected ||
    !f.isConnected ||
    id !== server(f) ||
    method !== f.elements.method.value ||
    !local(f) ||
    usesYaml(f)
  )
    return;
  const parent = directory.split('/').slice(0, -1).join('/');
  dialog(
    'Выбрать файл',
    html`<div class="col">
      <small>${serverTitle(id)}</small><code class="break">${root}${directory}</code>
      ${directory ? button('browse-source', 'На уровень выше', { id: parent }) : ''}
      <div class="col source-files">
        ${result.entries.map(({ file, name }) => button(file ? 'pick-source' : 'browse-source', name + (file ? '' : '/'), { id: directory ? directory + '/' + name : name }))}
        ${result.entries.length ? '' : html`<small>${method === 'compose' ? 'Здесь нет файлов .yaml или .yml.' : 'В папке нет доступных файлов.'} Загрузите файл на этот сервер и откройте папку снова.</small>`}
      </div>
      ${result.truncated ? html`<small>Показана часть папки. Нужный путь можно ввести вручную.</small>` : ''}
    </div>`,
  );
  $('#modal .source-files button')?.focus();
});
on('pick-source', (path) => {
  const input = $('#deploy-form').elements.source;
  close();
  input.value = path;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
});
