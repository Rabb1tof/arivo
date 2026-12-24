import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  area,
  on,
  onChange,
  onForm,
  button,
  icon,
  iconButton,
  primary,
  heading,
  segmented,
  tabs,
  help,
  close,
  dialog,
  empty,
  status,
  badge,
  facts,
  bytes,
  number,
  stamp,
  card,
  confirmAction,
  toast,
} from './components.js';
import { state, call, mutate, go, refresh } from './client.js';
import { methods, header } from './projects.js';
import { submitDeployment } from './deployments.js';

const split = (v) =>
  v
    .split(',')
    .map((d) => d.trim().toLowerCase())
    .filter(Boolean);
const numberField = (fieldName, label, value, min, max, step = 1) =>
  field(fieldName, label, value || '', { type: 'number', min, max, step, placeholder: 'Не задан' });
function parseEnv(value) {
  const entries = [];
  for (const s of value.split('\n')) {
    if (!s.trim()) continue;
    const pos = s.indexOf('=');
    if (pos < 1) throw Error('Укажите переменные в формате KEY=value');
    entries.push([s.slice(0, pos).trim(), s.slice(pos + 1)]);
  }
  return Object.fromEntries(entries);
}
function model(f) {
  const data = Object.fromEntries(new FormData(f));
  const method = f.elements.method.value;
  const repo = (data.repo || '').trim();
  return {
    project: data.project.trim(),
    instance: data.instance.trim(),
    method,
    repo,
    branch: repo ? data.branch.trim() : '',
    directory: repo ? data.directory.trim() : '',
    source: data.source.trim(),
    version: data.version.trim(),
    service: method === 'compose' ? data.service.trim() : '',
    start: method !== 'compose' ? data.start : '',
    build: method === 'systemd' ? data.build : '',
    env: parseEnv(data.env),
    port: Number(data.port),
    bind: method !== 'systemd' ? Number(data.bind) : 0,
    memory: Number(data.memory),
    cpu: Number(data.cpu),
    restart: data.restart,
    domains: split(data.domains),
    health: data.health.trim(),
  };
}
function proposal(f) {
  const prefix = f.elements.project.value.trim(),
    instance = f.elements.instance.value.trim();
  const zone = state.settings.zone || '';
  if (!zone || !prefix) return '';
  return prefix + (instance && instance !== 'prod' ? '-' + instance : '') + '.' + zone;
}
function sync(f) {
  const method = f.elements.method.value;
  const git = f.dataset.source === 'git';
  f.querySelector('[data-repo]').hidden = !git;
  f.elements.repo.disabled = !git;
  f.elements.repo.required = git;
  f.querySelector('[data-git]').hidden = !git || !f.elements.repo.value.trim();
  $('#detect-hint').textContent = 'Ветка ' + (f.elements.branch.value || 'main');
  $('#source-hint').textContent = git
    ? method === 'docker'
      ? 'Если файл называется Dockerfile, поле можно оставить пустым.'
      : method === 'compose'
        ? 'Путь к файлу в репозитории.'
        : 'Путь к исполняемому файлу или задайте команду в «Профи».'
    : method === 'docker'
      ? 'Укажите готовый Docker-образ с тегом.'
      : 'Укажите имя файла из /srv/arivo/sources.';
  const commands = [
    method === 'systemd' ? f.elements.build.value : '',
    method !== 'compose' ? f.elements.start.value : '',
  ].filter(Boolean);
  paint(
    '#command-hint',
    commands.length
      ? html`<small>Команды из «Профи»</small
          >${commands.map((cmd) => html`<code class="break">${cmd}</code>`)}`
      : html``,
  );
  for (const node of f.querySelectorAll('[data-methods]'))
    node.hidden = !node.dataset.methods.split(' ').includes(method);
  const title = f.elements.source.closest('label').querySelector('span');
  title.textContent =
    method === 'docker'
      ? git
        ? 'Путь к Dockerfile'
        : 'Образ с тегом'
      : method === 'compose'
        ? 'Путь к файлу Compose'
        : git
          ? 'Путь к программе после сборки'
          : 'Файл на сервере';
  f.elements.source.placeholder =
    method === 'docker'
      ? git
        ? 'Dockerfile'
        : 'nginx:alpine'
      : method === 'compose'
        ? 'compose.yaml'
        : git
          ? 'target/release/app'
          : 'my-app';
  f.elements.port.closest('label').querySelector('span').textContent =
    method === 'systemd' ? 'Локальный порт' : 'Порт контейнера';
  const host = proposal(f);
  paint(
    '#domain-hint',
    host && f.elements.domains.value !== host
      ? html`<button type="button" class="suggest" data-action="use-host" data-id="${host}">
          ${icon('plus', 15)}${host}
        </button>`
      : html``,
  );
}
on('use-host', (id) => {
  const f = $('#deploy-form');
  f.elements.domains.value = id;
  invalidatePreview(f);
  sync(f);
});
on('detect', async (_, el) => {
  const f = el.form;
  const d = Object.fromEntries(new FormData(f));
  const r = await mutate('detect', {
    repo: d.repo.trim(),
    branch: d.branch.trim(),
    directory: d.directory.trim(),
  });
  const ideas = [];
  for (const path of r.files) {
    if (/^((docker-)?compose\.ya?ml)$/.test(path)) ideas.push(['compose', path]);
    else if (path === 'Dockerfile') ideas.push(['docker', path]);
    else ideas.push(['systemd', path]);
  }
  paint(
    '#detected',
    html`<div class="actions">
      ${ideas.length ? ideas.map(([key, path]) => button('choose-detected', methods[key] + ' · ' + path, { id: key + ':' + path, disabled: f.elements.method.disabled && key !== f.elements.method.value })) : html`<small>Выберите способ и задайте команды вручную.</small>`}
    </div>`,
  );
});
on('choose-detected', (id, b) => {
  const [method, file] = id.split(':'),
    f = b.form;
  if (f.elements.method.disabled && f.elements.method.value !== method) return;
  if (f.elements.method.value !== method) {
    f.elements.method.value = method;
    resetLaunch(f);
  }
  if (method !== 'systemd') f.elements.source.value = file;
  else {
    const options = {
      'package.json': ['npm ci && npm run build --if-present', 'npm start'],
      'Cargo.toml': ['cargo build --release', ''],
      'go.mod': ['go build -o server .', 'exec ./server'],
      'requirements.txt': [
        'python3 -m venv .venv && .venv/bin/pip install -r requirements.txt',
        'exec .venv/bin/python main.py',
      ],
      Makefile: ['make', ''],
    };
    const [build, start] =
      options[file] ||
      (file.endsWith('.csproj') ? ['dotnet publish -c Release -o publish', ''] : ['', '']);
    f.elements.build.value = build;
    f.elements.start.value = start;
    f.elements.source.value = '';
  }
  invalidatePreview(f);
  sync(f);
});
function invalidatePreview(f) {
  $('#map-preview').replaceChildren();
  delete f.dataset.preview;
  delete f.dataset.hash;
}
function resetLaunch(form) {
  const controls = form.elements;
  controls.source.value = '';
  controls.start.value = '';
  controls.build.value = '';
  if (controls.method.value === 'systemd') controls.bind.value = '';
  invalidatePreview(form);
}
export async function editor(signal) {
  const edit = state.route === 'edit-project',
    fork = state.route === 'fork';
  const items = await call('projects', {}, signal);
  let p = items.find((i) => i.id === state.id);
  if ((edit || fork) && !p) throw Error('Базовый инстанс не найден');
  if (fork) p = items.find((v) => v.project === p.project && v.instance === 'prod') || p;
  p = p || {
    method: 'docker',
    instance: 'prod',
    branch: 'main',
    service: 'web',
    restart: 'on-failure',
    variables: [],
    domains: [],
  };
  const source = card(
    edit ? 'Запуск инстанса' : 'Источник и запуск',
    html` <div class="col" id="project-source">
      ${field('project', 'Название проекта', p.project, { required: true, maxLength: 40, readonly: edit || fork, placeholder: 'my-api' })}
      <div ${edit || fork ? '' : 'data-pro'}>
        ${field('instance', 'Имя инстанса', fork ? 'test' : p.instance, { required: true, readonly: edit, maxLength: 40 })}
      </div>
      <div class="col field-source">
        <span class="soft">Источник</span>
        ${segmented(
          'Источник приложения',
          'source-kind',
          [
            ['ready', 'Образ или файл'],
            ['git', 'Из Git'],
          ],
          p.repo ? 'git' : 'ready',
        )}
      </div>
      <div data-repo class="col">
        ${field('repo', 'Git-репозиторий', p.repo, { type: 'url', placeholder: 'https://github.com/team/app.git' })}
        <div class="col" data-git>
          <div class="grid2" data-pro>
            ${field('branch', 'Ветка', p.branch || 'main')}${field('directory', 'Каталог проекта', p.directory, { placeholder: 'Корень репозитория' })}
          </div>
          <div class="actions">
            ${button('detect', 'Определить по файлам', { symbol: 'branch' })}<small
              id="detect-hint"
            ></small>
          </div>
          <div id="detected"></div>
        </div>
      </div>
      ${select('method', 'Способ запуска', Object.entries(methods), p.method, 'launch-method')}
      ${field('source', 'Источник', p.source)}
      <small id="source-hint"></small>
      <div data-methods="compose">
        ${field('service', 'Основной сервис Compose', p.service || 'web')}
      </div>
      <div data-pro class="col">
        <div data-methods="systemd">${field('build', 'Команда сборки', p.build)}</div>
        <div data-methods="systemd docker">
          ${field('start', 'Команда запуска', p.start, { placeholder: 'По умолчанию' })}
        </div>
        ${field('version', 'Версия', fork ? '' : p.version, { placeholder: 'По коммиту или номеру релиза' })}
      </div>
      <div data-simple id="command-hint"></div>
      <div data-methods="compose">
        ${button('preview', 'Проверить изменения портов', { symbol: 'net' })}
      </div>
      <div id="map-preview"></div>
    </div>`,
    segmented(
      'Режим настройки',
      'editor-mode',
      [
        ['simple', 'Простой'],
        ['pro', 'Профи'],
      ],
      edit ? 'pro' : 'simple',
    ),
    'В простом режиме достаточно имени и источника. В режиме «Профи» доступны команды, переменные окружения, лимиты, порты и домены. При переключении заполненные поля сохраняются.',
  );
  const config = card(
    'Ресурсы и запуск',
    html`<div class="grid2">
        ${numberField('cpu', 'CPU, ядер', p.cpu, 0.01, 256, 0.01)}${numberField('memory', 'ОЗУ, МиБ', p.memory, 16, 1048576)}
      </div>
      ${select(
        'restart',
        'Перезапуск',
        [
          ['on-failure', 'При ошибке'],
          ['always', 'Всегда'],
          ['no', 'Вручную'],
        ],
        p.restart,
      )}
      ${field('health', 'Путь проверки HTTP', p.health, { placeholder: '/health' })}
      ${edit && p.variables.length ? html`<small>Заданы переменные: ${p.variables.join(', ')}</small>${toggle('replace_env', 'Заменить переменные', false)}` : ''}
      ${area('env', 'Переменные окружения', '', 'LOG_LEVEL=info')}
      ${fork ? html`<small>Секреты основного инстанса не копируются.</small>` : ''} `,
    '',
    'Пустые лимиты отключают дополнительное ограничение. Для Compose лимит применяется к каждому сервису. Укажите по одной переменной KEY=value на строку.',
  );
  const network = card(
    'Сеть и домен',
    html`${numberField('port', 'Порт', fork && p.method === 'systemd' ? '' : p.port, 1, 65535)}
      <div data-methods="docker compose">
        ${numberField('bind', 'Порт на VPS · только 127.0.0.1', fork ? '' : p.bind, 1024, 65535)}
      </div>
      ${field('domains', 'Домены через запятую', fork ? '' : p.domains.join(', '), { placeholder: 'Без домена' })}
      <div id="domain-hint"></div> `,
    '',
    'Пустой порт на VPS оставляет сервис в сети Docker. Фоновый процесс можно запустить без порта. При запуске через Compose исходный файл остаётся неизменным.',
  );
  return {
    view: html`${edit || fork ? header(p, items, edit ? 'edit-project' : 'fork') : ''}
      <form
        class="editor"
        data-form="deploy"
        id="deploy-form"
        data-mode="${edit ? 'pro' : 'simple'}"
        data-source="${p.repo ? 'git' : 'ready'}"
      >
        <div class="col">${source}</div>
        <div data-pro class="col">${config}${network}</div>
        <div class="col deploy-bottom">
          <small data-simple id="advanced-note"
            >В «Профи» можно указать порт, домен, команды, переменные и лимиты.</small
          >
          <div class="error" role="alert"></div>
          <div class="actions end">
            ${button('go', 'Отмена', { id: 'projects' })}
            <button class="btn primary" type="submit">
              ${icon('cloud')} ${edit ? 'Обновить инстанс' : 'Развернуть'}
            </button>
          </div>
        </div>
      </form>`,
    mount() {
      const f = $('#deploy-form');
      f.elements.method.disabled = edit;
      f.oninput = (e) => {
        if (e.target.closest('[data-pro]')) {
          $('#advanced-note').textContent =
            'Вы задали параметры в «Профи». Они сохранятся при запуске.';
        }
        if (['repo', 'branch', 'directory'].includes(e.target.name))
          $('#detected').replaceChildren();
        sync(f);
        invalidatePreview(f);
      };
      f.addEventListener(
        'invalid',
        (e) => {
          if (e.target.closest('[data-pro]')) setMode(f, 'pro');
        },
        true,
      );
      sync(f);
    },
  };
}
function markSelection(f, action, value) {
  for (const b of f.querySelectorAll('[data-action="' + action + '"]')) {
    b.classList.toggle('on', b.dataset.id === value);
    b.setAttribute('aria-pressed', String(b.dataset.id === value));
  }
}
function setMode(f, value) {
  f.dataset.mode = value;
  markSelection(f, 'editor-mode', value);
  sync(f);
}
on('editor-mode', (id, b) => setMode(b.form, id));
on('source-kind', (id, b) => {
  const f = b.form;
  if (f.dataset.source === id) return;
  f.dataset.source = id;
  markSelection(f, 'source-kind', id);
  resetLaunch(f);
  $('#detected').replaceChildren();
  sync(f);
});
onChange('launch-method', (_, el) => {
  resetLaunch(el.form);
  sync(el.form);
});
async function preview(f) {
  const config = model(f);
  const result = await mutate('preview', { config, edit: state.route === 'edit-project' });
  if (!f.isConnected || JSON.stringify(config) !== JSON.stringify(model(f)))
    throw Error('Настройки изменились. Проверьте порты заново.');
  paint(
    '#map-preview',
    html`<div class="domainExample">
      <b>Изменения при деплое</b>
      ${result.changes.length ? result.changes.map((c) => html`<div><span>${c.service}</span><code>${c.isolated_name ? 'Уникальное имя' : 'Снять публикацию ' + JSON.stringify(c.removed_ports)}</code></div>`) : html`<small>Публикации портов не заданы.</small>`}
      <div>
        <span>${result.service}</span
        ><b>${result.bind ? '127.0.0.1:' + result.bind : 'Внутренняя сеть Docker'}</b>
      </div>
    </div>`,
  );
  f.dataset.preview = 'confirmed';
  f.dataset.hash = result.hash;
}
on('preview', (_, b) => preview(b.form));
onForm('deploy', async (data, f) => {
  const config = model(f);
  if (config.method === 'compose' && f.dataset.preview !== 'confirmed') {
    await preview(f);
    throw Error('Проверьте изменения портов и повторите запуск.');
  }
  const node = state.node;
  const submit = f.querySelector('button[type=submit]');
  const original = submit.textContent;
  f.setAttribute('aria-busy', 'true');
  submit.disabled = true;
  submit.textContent = 'Разворачиваем…';
  try {
    const r = await submitDeployment({
      config,
      edit: state.route === 'edit-project',
      replace_env: !!data.replace_env || !!data.env.trim(),
      preview: f.dataset.hash,
    });
    if (f.isConnected && node === state.node) go('project', r.id);
  } finally {
    if (f.isConnected) {
      submit.disabled = false;
      submit.textContent = original;
      f.removeAttribute('aria-busy');
    }
  }
});
