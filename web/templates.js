import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  button,
  on,
  onForm,
  form,
  dialog,
  close,
  stamp,
  facts,
  onChange,
  icon,
  empty,
  help,
  toast,
} from './components.js';
import { call, mutate, state, go, refresh } from './client.js';
import { serverProxy } from './proxy.js';
import { accessIssue, accessNote } from './server-access.js';
import { templateIcons } from './template-icons.js';
import { dnsForm } from './network-templates.js';
import { supportsClients } from './client-access.js';
import { savedTemplates } from './personal.js';
import { containerPorts, readPorts } from './container-ports.js';

const symbols = {
  '3x-ui': 'settings',
  amneziawg: 'security',
  headscale: 'net',
  'adguard-home': 'security',
  outline: 'outline',
  gost: 'net',
  'open-webui': 'cpu',
  filebrowser: 'disk',
  'it-tools': 'integrations',
  plainstats: 'monitor',
};
function mark(t) {
  const path = Object.hasOwn(templateIcons, t.id) && templateIcons[t.id];
  return html`<span class="recipe-mark" data-app="${t.id}" aria-hidden="true"
    >${
      path
        ? html`<svg width="26" height="26" viewBox="0 0 24 24" fill="currentColor">
            <path d="${path}" />
          </svg>`
        : icon(symbols[t.id] || 'projects', 24)
    }</span
  >`;
}
const ram = (t) => (t.memory >= 1024 ? t.memory / 1024 + ' ГиБ' : t.memory + ' МиБ');
function reasons(t, snapshot, direct) {
  const host = snapshot?.host;
  const list = [];
  if (t.amd64 && /arm|aarch/i.test(host?.arch || '')) list.push('Только AMD64');
  if (t.domain && direct) list.push('Включите Caddy или Traefik в «Сеть → Прокси»');
  if (host?.total && host.total < t.memory * 1024 ** 2) list.push('Мало ОЗУ');
  if (host?.cores && host.cores < t.cpu) list.push('Мало ядер');
  if (snapshot?.free != null && snapshot.free < t.disk * 1024 ** 3) list.push('Мало места');
  return list;
}
function requirements(t) {
  return html`<small class="recipe-spec"
    >${t.cpu} vCPU · ${ram(t)} ОЗУ · ${t.disk} ГиБ диск</small
  >`;
}
const detail = (t) =>
  [
    t.amd64 ? 'AMD64' : 'AMD64 / ARM64',
    ...(t.domain ? ['HTTPS'] : []),
    ...(t.id === 'adguard-home' ? ['TCP и UDP 53'] : []),
    ...new Set(t.ports.map((p) => p.protocol.toUpperCase())),
    ...(['wg-easy', 'amneziawg'].includes(t.id) ? ['NET_ADMIN'] : []),
  ].join(' · ');
const aliases = { telemt: 'тг телеграм tg mtproto', amneziawg: 'амнезия', outline: 'аутлайн' };
const description = (t) =>
  t.id === 'outline' && supportsClients()
    ? 'Сервер Shadowsocks для клиентов Outline. Ключи можно выдавать и отзывать в Arivo.'
    : t.about;
export async function templates(signal) {
  if (state.id === 'mine') return savedTemplates(signal);
  const [all, gateway, status] = await Promise.all([
    call('templates', {}, signal),
    serverProxy(signal),
    state.accessVersion >= 3 ? call('catalog-status', {}, signal).catch(() => null) : null,
  ]);
  const snapshot = state.nodes.find((n) => n.id === state.node)?.snapshot || state.snapshot;
  const direct = gateway?.engine === 'none' && gateway.managed !== false;
  const categories = [...new Set(all.map((t) => t.category))];
  const search = new Map(
    all.map((t) => [
      t.id,
      [
        t.name,
        t.id,
        description(t),
        t.category,
        detail(t),
        aliases[t.id],
        t.category === 'VPN и прокси' ? 'впн' : '',
      ]
        .join(' ')
        .toLowerCase(),
    ]),
  );
  return {
    view: html`<div class="col" id="recipe-catalog">
      <div class="recipe-tools">
        ${field('query', 'Поиск по каталогу', '', { type: 'search', placeholder: 'Название или задача', maxLength: 100 })}
        ${select('category', 'Категория', [['', 'Все категории'], ...categories.map((c) => [c, c])], '')}
        <div class="row">
          ${toggle('fits', 'Подходит серверу', false)}
          ${help('Сравниваем рекомендуемые ресурсы с числом ядер, общей ОЗУ и свободным местом сервера. Учитываем архитектуру и режим прокси. Занятость портов проверим перед запуском.', 'Как подбираются приложения')}
        </div>
      </div>
      <div class="spread wrap">
        <span role="status" id="recipe-count"></span>
        <div class="actions">
          ${status ? button('catalog-show', status.available ? 'Доступен новый каталог' : 'Статус каталога', { symbol: 'list' }) : ''}
          ${state.accessVersion >= 6 ? button('personal-templates', 'Мои', { symbol: 'projects', title: 'Мои шаблоны' }) : ''}
          ${button('go', 'Свой проект', { id: 'deploy', symbol: 'plus' })}
        </div>
      </div>
      ${accessNote(accessIssue('app-deploy'))}
      <div class="recipe-grid"></div>
    </div>`,
    mount() {
      const root = $('#recipe-catalog');
      function draw() {
        const terms = root.querySelector('[name=query]').value.trim().toLowerCase().split(/\s+/);
        const category = root.querySelector('[name=category]').value;
        const fits = root.querySelector('[name=fits]').checked;
        const rows = all.filter(
          (t) =>
            (!category || category === t.category) &&
            terms.every((term) => search.get(t.id).includes(term)) &&
            (!fits || !reasons(t, snapshot, direct).length),
        );
        $('#recipe-count').textContent = 'Приложения · ' + rows.length + ' из ' + all.length;
        paint(
          root.querySelector('.recipe-grid'),
          rows.length
            ? html`${rows.map((t) => {
                const warnings = reasons(t, snapshot, direct);
                return html`<button
                  type="button"
                  class="recipe-card"
                  data-action="pick-template"
                  data-id="${t.id}"
                >
                  <span class="row"
                    >${mark(t)}<span class="recipe-title"
                      ><b>${t.name}</b><small>${t.version}</small></span
                    ></span
                  >
                  <span class="recipe-copy">${description(t)}</span>
                  ${requirements(t)}
                  <small>${detail(t)}</small>
                  ${warnings.length ? html`<small class="warn">${warnings.join(' · ')}</small>` : ''}
                </button>`;
              })}`
            : empty('Совпадений нет. Измените поиск или категорию.'),
        );
      }
      root.addEventListener('input', draw);
      draw();
    },
  };
}
on('pick-template', (id) => go('deploy', id));

async function catalogStatus(node, result) {
  const info = await call('catalog-status', {}, undefined, node);
  if (state.node !== node || !$('#recipe-catalog')) return;
  const next = info.available;
  dialog(
    'Каталог шаблонов',
    html`<div class="col">
      ${facts([
        ['Используется', info.active.label],
        ['Последняя проверка', info.checked ? stamp(info.checked) : 'Ещё не запускалась'],
        ...(info.previous ? [['Предыдущий', info.previous.label]] : []),
      ])}
      ${info.warning ? html`<p class="warn">${info.warning}</p>` : ''}
      ${
        next
          ? html`<div class="col">
              <b>Доступен каталог ${next.label}</b>
              <span
                >${info.changes?.length ? 'Новые и изменённые шаблоны · ' + info.changes.join(', ') : 'Для этого сервера изменений в шаблонах нет.'}</span
              >
              <p>
                Новые установки получат эту редакцию. Уже работающие приложения останутся на своих
                версиях. Их можно обновить отдельно в карточке инстанса.
              </p>
              <div class="actions">
                ${button('catalog-use', 'Принять каталог', { kind: 'primary', id: next.hash })}
              </div>
            </div>`
          : result
            ? html`<p role="status">Новых редакций нет.</p>`
            : ''
      }
      <div class="actions">
        ${button('catalog-check', 'Проверить сейчас', { symbol: 'rotate' })}
        ${button('job-open', 'По расписанию', { id: 'catalog' })}
      </div>
      <details>
        <summary>Загрузить без доступа к GitHub</summary>
        <p>
          Скачайте arivo-catalog-network.json из выпуска Arivo. Для прошлых выпусков подойдёт
          arivo-catalog.json. Перед применением проверим подпись и совместимость.
        </p>
        <label class="col"
          >Подписанный каталог<input
            type="file"
            accept=".json,application/json"
            data-change="catalog-import"
        /></label>
      </details>
    </div>`,
  );
}
on('catalog-show', () => catalogStatus(state.node));
async function checkCatalog(data = {}) {
  const node = state.node;
  const result = await mutate('catalog-check', data, node);
  if (node !== state.node || !$('#modal').open || !$('#modal [data-action="catalog-check"]'))
    return;
  await catalogStatus(node, result);
}
on('catalog-check', () => checkCatalog());
onChange('catalog-import', async (_, input) => {
  const file = input.files[0];
  if (!file) return;
  input.value = '';
  if (file.size > 608 * 1024)
    throw Error('Файл больше 608 КиБ. Выберите подписанный каталог из выпуска Arivo.');
  let bundle;
  try {
    bundle = JSON.parse(await file.text());
  } catch {
    throw Error('Выберите подписанный файл arivo-catalog-network.json или arivo-catalog.json.');
  }
  if (!input.isConnected) return;
  await checkCatalog({ package: bundle });
});
on('catalog-use', async (hash) => {
  const result = await mutate('catalog-apply', { hash });
  close();
  toast('Каталог ' + result.version + ' принят. Установленные приложения не менялись.');
  refresh();
});

export async function templateById(id, signal, instance = '') {
  if (instance) return call('installed-recipe', { id: instance }, signal);
  const entry = (await call('templates', {}, signal)).find((t) => t.id === id);
  if (!entry) throw Error('Шаблон не найден на выбранном сервере.');
  return entry;
}
export function templateDraft(t, items) {
  const name = t.id === '3x-ui' ? 'x-ui' : t.id;
  let project = name;
  for (let n = 2; items.some((p) => p.project === project); n++) project = name + '-' + n;
  const bind = t.port && !t.domain ? (t.port < 1024 ? 18000 + t.port : t.port) : 0;
  const used = new Set(
    items.flatMap((p) => [
      p.bind,
      p.publish,
      p.local_port,
      ...(p.ports || []).filter((r) => r.protocol === 'tcp').map((r) => r.host),
    ]),
  );
  let local = bind;
  while (local && used.has(local) && local < 65535) local++;
  return {
    project,
    instance: 'prod',
    method: 'compose',
    service: 'app',
    source: 'templates/' + t.id + '/compose.yaml',
    port: t.port,
    ports: t.ports,
    bind: local,
    version: t.version,
    restart: '',
    variables: [],
    domains: [],
    health: t.id === 'headscale' ? '/health' : '',
  };
}
const keyLabels = {
  PUBLIC_HOST: 'Адрес сервера для клиентов',
  TZ: 'Часовой пояс',
  ADMIN_PASSWORD: 'Пароль администратора',
  INIT_PASSWORD: 'Пароль администратора',
  NEXTCLOUD_ADMIN_PASSWORD: 'Пароль администратора',
  SB_API_PREFIX: 'Секрет Outline Manager',
  PROXY_PASSWORD: 'Пароль прокси',
  TG_SECRET: 'Секрет Telegram',
  DB_PASSWORD: 'Пароль базы данных',
  POSTGRES_PASSWORD: 'Пароль базы данных',
  DB_ROOT_PASSWORD: 'Пароль root базы данных',
  PLAINSTATS_PASSWORD: 'Пароль администратора',
  WEBUI_SECRET_KEY: 'Секрет приложения',
  APP_SECRET: 'Секрет приложения',
  TWO_FACTOR_ENCRYPTION_KEY: 'Ключ шифрования 2FA',
  N8N_ENCRYPTION_KEY: 'Ключ шифрования n8n',
  N8N_RUNNERS_AUTH_TOKEN: 'Токен исполнителя n8n',
  REDIS_PASSWORD: 'Пароль Redis',
};
function randomSecret(key) {
  const bytes = crypto.getRandomValues(new Uint8Array(key === 'TG_SECRET' ? 16 : 32));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}
function parameters(t) {
  const fields = Object.entries(t.fields).map(([key, value]) => {
    const name = 'recipe.' + key;
    if (key === 'PROXY_TYPE')
      return select(
        name,
        'Вид прокси',
        [
          ['socks5', 'SOCKS5'],
          ['http', 'HTTP'],
        ],
        value,
      );
    if (key === 'SIGNUPS_ALLOWED')
      return select(
        name,
        'Регистрация пользователей',
        [
          ['false', 'Закрыта'],
          ['true', 'Открыта для всех'],
        ],
        value,
      );
    return field(name, keyLabels[key] || key, value, {
      required: true,
      placeholder: 'IP или домен без порта',
      maxLength: 253,
    });
  });
  return html`${fields}
  ${
    t.secrets.length
      ? html`<details class="recipe-secrets" open>
          <summary>Сохраните пароли и ключи · ${t.secrets.length}</summary>
          <small>Значения созданы в этой вкладке. После установки панель их не покажет.</small>
          ${t.secrets.map(
            (key) =>
              html`<div class="compose-var">
                ${field('recipe.' + key, keyLabels[key] || key, randomSecret(key), { type: 'password', required: true, autocomplete: 'new-password', maxLength: 128 })}
                ${button('recipe-show', 'Показать', { id: key, title: 'Показать или скрыть ' + key })}
                ${button('recipe-copy', 'Копировать', { id: key, title: 'Копировать ' + key })}
              </div>`,
          )}
        </details>`
      : ''
  }`;
}
on('recipe-show', (key, b) => {
  const input = b.form.elements.namedItem('recipe.' + key);
  input.type = input.type === 'password' ? 'text' : 'password';
  b.textContent = input.type === 'text' ? 'Скрыть' : 'Показать';
});
on('recipe-copy', async (key, b) => {
  await navigator.clipboard.writeText(b.form.elements.namedItem('recipe.' + key).value);
  toast('Значение скопировано');
});
function bindings(t, ports) {
  if (t.id === '3x-ui') return containerPorts(ports);
  if (!ports.length) return '';
  const db = ['postgres', 'mariadb', 'redis'].includes(t.id);
  const primary = ports[0];
  const options = { type: 'number', min: 1024, max: 65535, required: true };
  return html`<div class="col recipe-bindings">
    ${field('clientPort', db ? 'Локальный порт БД · TCP' : t.id === 'outline' ? 'Порт ключей · TCP и UDP' : 'Порт сервера · ' + primary.protocol.toUpperCase(), primary.host, options)}
    ${t.id === 'outline' ? field('managerPort', 'Локальный порт Outline Manager', ports[2].host, options) : ''}
    ${
      db
        ? ''
        : html`${toggle('publicClient', 'Открыть клиентский порт на всех IPv4', primary.public)}
            <small
              >Без публикации порт доступен только на сервере. Прямой доступ обходит прокси и может
              обходить UFW. Проверьте правила провайдера.</small
            >`
    }
  </div>`;
}

export function templateSetup(t, p, edit, direct) {
  const snapshot = state.nodes.find((n) => n.id === state.node)?.snapshot || state.snapshot;
  const warnings = reasons(t, snapshot, direct);
  return html`<div class="col recipe-setup">
    <div class="row wrap">
      ${mark(t)}
      <div class="grow">
        <b>${t.name} · ${t.version}</b>${requirements(t)}<small>${detail(t)}</small>
      </div>
      ${/^https:\/\//.test(t.docs) ? html`<a href="${t.docs}" rel="noreferrer" target="_blank" class="btn">Документация ${icon('external', 15)}</a>` : ''}
    </div>
    ${warnings.length ? html`<small class="warn">${warnings.join(' · ')}</small>` : ''}
    ${t.id === 'outline' && supportsClients() ? html`<small>После запуска откройте «Клиенты» в карточке инстанса. Для выдачи ключей через Arivo устанавливать Outline Manager не нужно.</small>` : ''}
    ${t.notice ? html`<small>${t.notice}</small>` : ''}
    ${t.domain ? html`<small>Требуется основной домен с HTTPS. Он войдёт в настройки приложения.</small>` : ''}
    ${t.id === 'adguard-home' ? dnsForm(t, p) : ''} ${bindings(t, p.ports || [])}
    ${edit ? (t.id === 'adguard-home' ? html`<small>Вход сохранится с существующим томом настроек.</small>` : p.variables.length ? html`<small>Изменить параметры и секреты можно в «Профи».</small>` : '') : parameters(t)}
  </div>`;
}
export function templateEnv(f, values) {
  for (const input of f.querySelectorAll('.recipe-setup [name^="recipe."]')) {
    const key = input.name.slice(7);
    if (Object.hasOwn(values, key)) throw Error('Дважды указана переменная ' + key);
    values[key] = input.value;
  }
  return values;
}
export function templatePorts(f) {
  const t = f.recipe;
  if (t.id === '3x-ui') return readPorts(f);
  return t.ports.map((p, i) => {
    const manager = t.id === 'outline' && i === 2;
    const host = Number(manager ? f.elements.managerPort.value : f.elements.clientPort.value);
    const target = !manager && ['wg-easy', 'amneziawg', 'outline'].includes(t.id) ? host : p.target;
    return {
      protocol: p.protocol,
      host,
      target,
      public: !manager && !!f.elements.publicClient?.checked,
    };
  });
}
export async function telegramSetup(config) {
  if (config.template !== 'telemt' || !config.env.TG_SECRET || !config.env.PUBLIC_HOST) return '';
  const p = config.ports[0];
  if (!p.public) return html`<small>Клиентский порт доступен только на сервере.</small>`;
  const result = await call(
    'template-telegram',
    { host: config.env.PUBLIC_HOST, secret: config.env.TG_SECRET, port: p.host },
    undefined,
    'local',
  );
  if (!result.link.startsWith('tg://proxy?')) throw Error('Не удалось создать ссылку подключения.');
  return html`<details class="tg-access">
    <summary>Ссылка и QR-код Telegram</summary>
    <small
      >Сохраните ссылку сейчас. Подключение заработает после запуска. Ссылка содержит секрет.</small
    >
    <img alt="Подключение в Telegram" src="data:image/svg+xml;base64,${result.qr}" />
    <a class="btn" href="${result.link}">Подключить в Telegram</a>
    ${button('copy-template-access', 'Скопировать ссылку')}
    <code class="break">${result.link}</code>
  </details>`;
}

on('copy-template-access', async (_, b) => {
  await navigator.clipboard.writeText(b.parentElement.querySelector('code').textContent);
  toast('Скопировано');
});
const databaseOptions = {
  postgres: ['postgresql', 'app', 'POSTGRES_PASSWORD'],
  mariadb: ['mysql', 'app', 'DB_PASSWORD'],
  redis: ['redis', 'default', 'REDIS_PASSWORD'],
};
function connection(id, port, pass) {
  const [scheme, user] = databaseOptions[id];
  return (
    scheme +
    '://' +
    user +
    ':' +
    encodeURIComponent(pass) +
    '@127.0.0.1:' +
    port +
    (id === 'redis' ? '/0' : '/app')
  );
}
export function connectionPreview(config) {
  if (!Object.hasOwn(databaseOptions, config.template)) return '';
  const key = databaseOptions[config.template][2];
  if (!config.env[key]) return '';
  return html`<details class="tg-access">
    <summary>Строка подключения к базе</summary>
    <small>Для клиента на этом сервере. Содержит пароль.</small>
    <code class="break">${connection(config.template, config.ports[0].host, config.env[key])}</code>
    ${button('copy-template-access', 'Скопировать строку')}
  </details>`;
}

// Management secrets are never read back. Rebuild the export from the owner's copy.
export function templateAccess(p, canEdit) {
  const id = p.template;
  const db = Object.hasOwn(databaseOptions, id);
  const manager = id === 'outline';
  const telegram = id === 'telemt';
  const local = p.ports[manager ? 2 : 0]?.host;
  const key = manager ? 'SB_API_PREFIX' : telegram ? 'TG_SECRET' : db ? databaseOptions[id][2] : '';
  const label = manager
    ? 'Подключить Outline Manager'
    : telegram
      ? 'Ссылка и QR-код Telegram'
      : 'Строка подключения';
  const tunnel = html`<div class="col">
    <small
      >${manager ? 'Порт управления доступен' : 'База данных доступна'} только на сервере. Для
      удалённого подключения создайте туннель.</small
    >
    <code class="break">ssh -N -L 127.0.0.1:${local}:127.0.0.1:${local} user@server</code>
    ${manager ? html`<small>SHA-256 сертификата Outline Manager</small><code class="break">${p.runtime.outline_fingerprint}</code>` : ''}
  </div>`;
  return html`<div class="col">
    ${db || (manager && !canEdit) ? tunnel : ''}
    ${manager && !p.ports[0]?.public ? html`<small>Порт клиентов доступен только на сервере. Для подключения извне откройте клиентский порт в настройках запуска. Порт управления остаётся локальным.</small>` : ''}
    ${telegram && !p.ports[0].public ? html`<small>Для внешних подключений откройте клиентский порт в настройках запуска.</small>` : ''}
    ${id === 'gost' ? html`<small>Имя пользователя arivo. Для авторизации используйте сохранённый пароль прокси.</small>` : ''}
    ${
      canEdit && key && (!telegram || p.ports[0].public)
        ? html`<details
            data-access="${id}"
            data-port="${local}"
            data-fingerprint="${p.runtime.outline_fingerprint || ''}"
          >
            <summary>${label}</summary>
            ${manager ? tunnel : ''}
            ${form(
              'template-export',
              html` ${telegram ? field('host', 'IP или домен сервера', '', { required: true }) : ''}
              ${field('secret', 'Сохранённое значение ' + key, '', { required: true, type: 'password', autocomplete: 'off', maxLength: 128 })}`,
              'Сформировать',
            )}
          </details>`
        : ''
    }
    ${canEdit ? button('redeploy', 'Настроить порты', { id: p.id, symbol: 'settings' }) : ''}
  </div>`;
}
onForm('template-export', async ({ host, secret }, f) => {
  const { access, port, fingerprint } = f.closest('details').dataset;
  if (access === 'telemt') {
    const result = await telegramSetup({
      template: access,
      env: { PUBLIC_HOST: host, TG_SECRET: secret },
      ports: [{ host: Number(port), public: true }],
    });
    if (!f.isConnected) return;
    f.reset();
    dialog('Подключение в Telegram', result);
    $('#modal .tg-access').open = true;
    return;
  }
  const manager = access === 'outline';
  if (manager && !/^[a-zA-Z0-9_-]{16,128}$/.test(secret))
    throw Error('Проверьте секрет управления.');
  const value = manager
    ? JSON.stringify({
        apiUrl: 'https://127.0.0.1:' + port + '/' + secret,
        certSha256: fingerprint,
      })
    : connection(access, port, secret);
  f.reset();
  dialog(
    manager ? 'Outline Manager' : 'Подключение к базе',
    html`<div class="col">
      <small>Значение содержит секрет. Используйте его при активном SSH-туннеле.</small>
      <code class="break">${value}</code>${button('copy-template-access', 'Копировать')}
    </div>`,
  );
});
