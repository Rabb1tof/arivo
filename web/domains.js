import { searchKey } from './format.js';
import { translated } from './language.js';
import {
  $,
  html,
  help,
  paint,
  form,
  field,
  toggle,
  select,
  on,
  onForm,
  onChange,
  button,
  iconButton,
  primary,
  heading,
  card,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  icon,
  tabs,
} from './components.js';
import { state, call, mutate, refresh, panel, go } from './client.js';
import { openDns } from './dns-check.js';
import { panelDomains, stagePanel, probePanel, failedCheck } from './panel-domains.js';
import {
  changeCatalog,
  confirmDetach,
  readCatalog,
  parseNames,
  inventory,
  chooseZone,
  chooseName,
  nameLimit,
} from './catalog.js';
import { domainValues, domainEditor } from './domain-fields.js';
import { deploying, submitTask } from './deployments.js';
import { unlinkButton, editRevision, expectedBinding } from './publication.js';
import { domainPolicy, checkDomains, fixedPrimary } from './domain-policy.js';
import { unavailable } from './targets.js';
import { accessIssue, accessNote } from './server-access.js';
import { routeCards, serverProxy, disabledProxy } from './proxy.js';

let items = [],
  routes = [];
function proxyExamples(r) {
  const routes = Object.entries(r.paths || {}).sort(([a], [b]) => b.length - a.length);
  const caddy = [r.host + ' {', '  route {'];
  const nginx = [];
  const target = (path, address) => {
    nginx.push(
      'location ' + path + ' {',
      '  proxy_http_version 1.1;',
      '  proxy_set_header Host $host;',
      '  proxy_set_header X-Forwarded-Proto $scheme;',
      '  proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;',
      '  proxy_set_header Upgrade $http_upgrade;',
      '  proxy_set_header Connection "upgrade";',
      '  proxy_pass http://' + address + ';',
      '}',
    );
  };
  for (const [index, [prefix, address]] of routes.entries()) {
    caddy.push(
      '    @path' + index + ' path ' + prefix + ' ' + prefix + '/*',
      '    reverse_proxy @path' + index + ' ' + address,
    );
    target('= ' + prefix, address);
    target('^~ ' + prefix + '/', address);
  }
  caddy.push('    reverse_proxy ' + r.target, '  }', '}');
  target('/', r.target);
  return { caddy: caddy.join('\n'), nginx: nginx.join('\n') };
}
const manual = (r) => {
  const config = proxyExamples(r);
  return html`<details>
    <summary class="tipSummary">Внешний прокси · конфигурация</summary>
    <div class="col">
      <h3>Caddy</h3>
      <pre>${config.caddy}</pre>
      <h3>Nginx · внутри существующего server</h3>
      <pre>${config.nginx}</pre>
    </div>
  </details>`;
};
const pageSize = 25;
let book,
  gateway,
  access,
  rows = [],
  filter = 'all',
  page = 0,
  query = '';
const picked = new Set();
const categories = [
  ['all', 'Все'],
  ['panel', 'Панель'],
  ['app', 'Приложения'],
  ['routes', 'Маршруты'],
  ['free', 'Свободные'],
  ['zones', 'Зоны'],
];
const local = () => state.node === 'local';
const count = (type) =>
  type === 'routes'
    ? gateway?.routes.length || 0
    : type === 'zones'
      ? book.zones.length
      : type === 'panel'
        ? (access.domains?.length || 0) + Number(!!access.pending)
        : rows.filter((r) => type === 'all' || r.kind === type).length;
const canPublish = () =>
  local() &&
  !accessIssue('network') &&
  access.managed &&
  access.local_port &&
  !access.pending &&
  gateway?.engine !== 'none';
const destinationAllowed = (p) =>
  p.port && domainPolicy(p).bindable && !p.runtime.publication_pending && !deploying(p.id);
const publicationIssue = () => accessIssue('network') || accessIssue('app-deploy');
const apps = () =>
  publicationIssue() || gateway?.engine === 'none' ? [] : items.filter(destinationAllowed);
const freeNames = () => rows.filter((r) => r.kind === 'free').map((r) => r.host);
function rowView(r) {
  const panelRow = r.kind === 'panel';
  const free = r.kind === 'free';
  const project =
    r.kind === 'app' && items.find((p) => p.id === r.instance && p.domains.includes(r.host));
  const editable =
    project &&
    !publicationIssue() &&
    !deploying(project.id) &&
    !unavailable(state.nodes.find((s) => s.id === state.node));
  const info = r.pending
    ? 'Ждёт подтверждения'
    : r.redirect_to
      ? 'Переход → ' + r.redirect_to
      : free
        ? 'Свободен'
        : r.primary
          ? 'Основной домен'
          : 'Дополнительный домен';
  const destination = panelRow ? 'Панель Arivo' : free ? 'Назначение не выбрано' : r.instance;
  return html`<article class="domain-entry list-row" data-host="${r.host}">
    <div class="domain-identity">
      ${free ? html`<input type="checkbox" class="domain-check" data-change="select-domain" data-id="${r.host}" aria-label="Выбрать ${r.host}" ${picked.has(r.host) ? 'checked' : ''} />` : html`<span class="domain-kind">${icon(panelRow ? 'settings' : 'layers', 17)}</span>`}
      <div class="grow">
        <b class="break"
          >${r.enabled ? html`<a href="https://${r.host}${panelRow ? '/#domains/panel' : ''}" target="_blank" rel="noopener noreferrer">${r.host}${icon('external', 14)}</a>` : r.host}</b
        >
        <small class="break">${info}</small>
        ${r.external ? manual(r) : ''}
        <small class="check-result" role="status"></small>
      </div>
    </div>
    <div class="domain-destination">
      <span class="break">${destination}</span>
      ${free ? '' : html`<small class="${r.pending ? '' : r.enabled ? 'good' : 'muted'}">${r.pending ? 'Войдите на новом адресе' : r.external ? 'Внешний прокси' : r.enabled ? 'Маршрут включён' : 'Инстанс остановлен'}</small>`}
      ${r.kind === 'app' && !r.redirect_to ? Object.keys(r.paths || {}).map((prefix) => html`<small class="route-chip">${prefix}</small>`) : ''}
    </div>
    <div class="actions">
      ${
        free
          ? html`${button('assign-name', 'Назначить', { id: r.host })}
            ${book.zones.includes(r.host) ? button('new-subdomain', 'Поддомен', { id: r.host, symbol: 'plus' }) : iconButton('use-zone', 'Использовать как зону', 'domains', r.host)}
            ${!book.zones.includes(r.host) ? iconButton('forget-name', 'Убрать из списка', 'close', r.host) : ''}`
          : html`${project && state.accessVersion >= 7 ? button('verify-dns', 'Проверить DNS', { id: r.host, symbol: 'domains' }) : ''}
            ${button('verify-domain', 'Проверить HTTPS', { id: r.host, symbol: 'lock', disabled: !r.enabled && !r.pending })}
            ${r.enabled ? iconButton('incoming-domain', 'Обращения к ' + r.host, 'events', r.host) : ''}
            ${
              panelRow
                ? button('domain-tab', 'Настроить', { id: 'panel', symbol: 'settings' })
                : editable
                  ? html`${fixedPrimary(project, r.host) ? '' : iconButton('edit-domain', 'Изменить домен', 'settings', r.host)}
                    ${unlinkButton(project, r.host)}`
                  : ''
            }`
      }
    </div>
  </article>`;
}
function matching() {
  return rows.filter(
    (r) =>
      (filter === 'all' || filter === r.kind) &&
      (!query ||
        searchKey(
          r.host +
            ' ' +
            (r.instance || '') +
            (r.kind === 'panel' ? ' panel arivo ' + translated('domains.panel_terms') : ''),
        ).includes(query)),
  );
}
function list() {
  const found = matching(),
    start = page * pageSize;
  const n = found.filter((r) => r.kind === 'free').length;
  return html`<section class="card pad address-list">
    <div class="spread wrap address-select">
      <small
        >${found.length ? 'Показано ' + (start + 1) + '–' + Math.min(start + pageSize, found.length) + ' из ' + found.length : 'Адресов нет'}</small
      >
      <div class="actions">
        ${n ? button('select-free', n > nameLimit ? 'Выбрать первые ' + nameLimit : 'Выбрать свободные · ' + n, { kind: 'small' }) : ''}
        ${
          picked.size
            ? html`${button('clear-names', 'Сбросить', { kind: 'small' })}
              ${button('assign-picked', 'Назначить · ' + picked.size, { kind: 'primary' })}`
            : ''
        }
      </div>
    </div>
    ${found.length ? found.slice(start, start + pageSize).map(rowView) : empty(query ? 'Совпадений нет.' : 'Здесь пока нет доменов. Добавьте адреса заранее или подключите уже работающий сайт.')}
    ${
      found.length > pageSize
        ? html`<div class="actions end mt">
            ${button('domain-page', 'Назад', { id: 'prev', disabled: page === 0 })}
            <small>${page + 1} / ${Math.ceil(found.length / pageSize)}</small>
            ${button('domain-page', 'Далее', { id: 'next', disabled: start + pageSize >= found.length })}
          </div>`
        : ''
    }
  </section>`;
}
function zoneView() {
  return html`<div class="domain-panel-layout">
    ${card(
      'Зоны поддоменов',
      html`<p>
          Выберите зону при создании поддомена или развёртывании. Первая зона используется по
          умолчанию.
        </p>
        <div>
          ${
            book.zones.length
              ? book.zones.map(
                  (zone, i) =>
                    html`<div class="list-row zone-entry">
                      <div class="grow">
                        <b class="break">${zone}</b
                        >${!i ? html`<small class="good">По умолчанию</small>` : ''}
                      </div>
                      <div class="actions">
                        ${button('new-subdomain', 'Поддомен', { id: zone, symbol: 'plus' })}
                        ${i ? button('default-zone', 'По умолчанию', { id: zone }) : ''}
                        ${iconButton('remove-zone', 'Убрать зону ' + zone, 'close', zone)}
                      </div>
                    </div>`,
                )
              : empty('Сохранённых зон пока нет.')
          }
        </div>`,
    )}
    ${card(
      'Добавить зоны',
      form(
        'zone',
        html`${nameBox('zone', 'Базовые домены', 'example.org\nmy-site.test')}`,
        'Добавить зоны',
      ),
      '',
      'Каждая зона также появится в списке доменов. Настройте DNS у провайдера.',
    )}
  </div>`;
}
export async function domains(signal) {
  const node = state.node;
  const panelPage = state.id === 'panel';
  const [projects, active, catalog, addr, proxy] = await Promise.all([
    panelPage && !local() ? [] : call('projects', {}, signal),
    panelPage && !local() ? [] : call('domains', {}, signal),
    readCatalog(signal, panelPage ? 'local' : node),
    panel('access', {}, signal),
    serverProxy(signal, panelPage ? 'local' : node),
  ]);
  if (signal.aborted) return;
  items = projects;
  routes = active;
  book = catalog;
  access = addr;
  gateway = proxy;
  rows = inventory(book, items, routes, local() || panelPage ? access : null);
  const occupied = new Set(gateway?.routes.filter((r) => r.enabled).map((r) => r.host));
  rows = rows.filter((r) => r.kind !== 'free' || !occupied.has(r.host));
  picked.clear();
  page = 0;
  query = '';
  filter = categories.some(([k]) => k === state.id) ? state.id : 'all';
  const controls = html`<div class="actions">
    ${book.zones.length ? button('new-subdomain', 'Поддомен', { symbol: 'plus' }) : ''}
    ${apps().length ? button('bind', 'Привязать к приложению', { symbol: 'domains' }) : ''}
    ${primary('add-domains', 'Добавить домены', 'plus')}
  </div>`;
  return {
    view: html`${filter === 'routes' || filter === 'zones' ? '' : accessNote(panelPage ? accessIssue('network') : publicationIssue())}
      <div class="domain-tabs">
        ${tabs(
          'Домены',
          categories.map(([id, label]) => [id, label + ' · ' + count(id)]),
          filter,
          'domain-tab',
        )}
      </div>
      ${
        filter === 'routes'
          ? routeCards(gateway, items, freeNames(), signal)
          : panelPage && gateway?.managed !== false && gateway?.engine === 'none'
            ? disabledProxy()
            : panelPage
              ? panelDomains(addr, local() ? freeNames() : [])
              : filter === 'zones'
                ? zoneView()
                : html` ${gateway?.managed !== false && gateway?.engine === 'none' ? disabledProxy() : ''}
                    <div class="spread wrap domain-tools">
                      <input
                        type="search"
                        id="domain-query"
                        placeholder="Найти домен или инстанс"
                        aria-label="Найти домен или инстанс"
                      />
                      ${controls}
                    </div>
                    ${access.pending && local() ? html`<div class="card pad spread wrap"><span>Панель · ${access.pending} ждёт подтверждения</span>${button('domain-tab', 'Проверить адрес', { id: 'panel' })}</div>` : ''}
                    <div id="address-rows">${list()}</div>`
      }`,
    mount() {
      const search = $('#domain-query');
      if (search)
        search.oninput = () => {
          query = searchKey(search.value.trim());
          page = 0;
          picked.clear();
          redraw();
        };
    },
  };
}
function redraw() {
  paint('#address-rows', list());
}
on('domain-tab', (id) => go('domains', id === 'all' ? '' : id));
on('domain-page', (direction) => {
  page += direction === 'next' ? 1 : -1;
  redraw();
  $('#domain-query').scrollIntoView({ block: 'nearest' });
});
onChange('select-domain', (_, input, name) => {
  if (input.checked && picked.size >= nameLimit) {
    input.checked = false;
    throw Error('Выберите до 128 адресов.');
  }
  if (input.checked) picked.add(name);
  else picked.delete(name);
  redraw();
});
on('select-free', () => {
  picked.clear();
  for (const r of matching()) if (r.kind === 'free' && picked.size < nameLimit) picked.add(r.host);
  redraw();
});
on('clear-names', () => {
  picked.clear();
  redraw();
});
function nameBox(name, label, placeholder, initial = '') {
  return html`<div class="field-help">
    <label class="field"
      ><span>${label}</span>
      <textarea
        name="${name}"
        maxlength="32768"
        required
        spellcheck="false"
        rows="5"
        placeholder="${placeholder}"
      >
${initial}</textarea></label
    >${help('Добавьте до 128 имён за раз. Разделяйте их переносом строки, пробелом или запятой.', 'Формат списка доменов')}
  </div>`;
}
async function verifyAssignment(project, domains, node) {
  if (node !== state.node) throw Error('Сервер изменился. Откройте настройки заново.');
  checkDomains(project, domains);
  const latest = (await call('projects', {}, undefined, node)).find((p) => p.id === project.id);
  if (
    state.node !== node ||
    !latest ||
    !destinationAllowed(latest) ||
    latest.template !== project.template ||
    editRevision(latest) !== editRevision(project)
  )
    throw Error('Настройки инстанса изменились. Обновите список перед сохранением.');
  checkDomains(latest, domains);
}
const drafts = new WeakMap();
function remember(f, projects) {
  drafts.set(f, { node: state.node, projects });
}
function draft(f) {
  const saved = drafts.get(f);
  if (!saved || saved.node !== state.node || !f.isConnected || !f.closest('dialog[open]'))
    throw Error('Сервер изменился. Откройте настройки заново.');
  return saved;
}
function destination(selectTarget = false) {
  return select(
    'target',
    'Назначение',
    [
      selectTarget ? ['-', 'Выберите назначение'] : ['', 'Оставить свободными'],
      ...(canPublish() ? [['@panel', 'Панель Arivo']] : []),
      ...apps().map((p) => [p.id, p.project + ' · ' + p.instance]),
    ],
    selectTarget ? '-' : '',
  );
}
function addNames(names) {
  dialog(
    names.length ? 'Назначить домены' : 'Добавить домены',
    form(
      'save-domains',
      html`
        ${nameBox('names', 'Доменные имена', 'example.org\nwww.example.org', names.join('\n'))}
        ${destination(names.length > 0)}
        ${toggle('asZones', 'Использовать также как зоны поддоменов', false)}
      `,
      names.length ? 'Назначить' : 'Добавить',
    ),
    'Свободные имена сохраняются без публикации. Для панели подтверждайте адреса по одному. Настройте DNS отдельно.',
  );
  remember($('[data-form=save-domains]'), apps());
}
on('add-domains', () => addNames([]));
on('assign-name', (host) => addNames([host]));
on('assign-picked', () => addNames([...picked]));
on('new-subdomain', (base) => {
  dialog(
    'Создать поддомен',
    form(
      'subdomain',
      html`
        <div class="domain-pair">
          ${field('prefix', 'Поддомен', '', { placeholder: 'app', required: true, maxLength: 190 })}${chooseZone(book.zones, base)}
        </div>
        <div class="hostname-preview break" role="status"></div>
        ${destination()}
      `,
      'Создать',
    ),
    'Нужна запись DNS для поддомена или подходящая запись со звёздочкой.',
  );
  const f = $('[data-form=subdomain]');
  remember(f, apps());
  f.oninput = () => {
    f.querySelector('.hostname-preview').textContent =
      (f.elements.prefix.value.trim().toLowerCase() || 'app') + '.' + f.elements.zone.value;
  };
  f.oninput();
});
async function assign(names, target, asZones, f) {
  const { node, projects } = draft(f);
  if (target === '-') throw Error('Выберите панель или инстанс.');
  const app = projects.find((p) => p.id === target);
  const occupied = rows.find(
    (r) => r.kind !== 'free' && names.includes(r.host) && r.instance !== target,
  );
  if (target && occupied)
    throw Error(occupied.host + ' уже используется. Сначала освободите адрес.');
  if (target === '@panel' && names.length !== 1)
    throw Error('Для панели выберите один домен и подтвердите вход на нём.');
  const next = app ? [...new Set([...app.domains, ...names])] : [];
  if (next.length > nameLimit) throw Error('У инстанса будет больше 128 доменов.');
  if (target && target !== '@panel' && !app) throw Error('Инстанс недоступен.');
  const submit = f.querySelector('[type=submit]');
  const text = submit.textContent;
  submit.disabled = true;
  submit.textContent = 'Сохраняем…';
  try {
    if (app) await verifyAssignment(app, next, node);
    if (!f.isConnected || state.node !== node) return;
    await changeCatalog('add', names, asZones, node);
    if (!f.isConnected || state.node !== node) return;
    if (target === '@panel') return await stagePanel(names[0]);
    if (app && next.length !== app.domains.length) {
      if (!app.config_version) await verifyAssignment(app, next, node);
      if (!f.isConnected || state.node !== node || !f.closest('dialog[open]')) return;
      await submitTask(
        'bind-domains',
        { id: app.id, domains: next, previous_domains: app.domains, ...expectedBinding(app) },
        app,
        node,
      );
    }
    if (!f.isConnected || node !== state.node) return;
    close();
    toast((app ? 'Адреса ' + app.id : 'Сохранено в списке') + ' · ' + names.length);
    go('domains', app ? 'app' : asZones ? 'zones' : '');
  } finally {
    submit.disabled = false;
    submit.textContent = text;
  }
}
onForm('save-domains', (data, f) => assign(parseNames(data.names), data.target, !!data.asZones, f));
onForm('subdomain', (data, f) => {
  const names = parseNames(data.prefix.trim() + '.' + data.zone);
  if (names.length !== 1 || !names[0].endsWith('.' + data.zone))
    throw Error('Укажите один поддомен.');
  return assign(names, data.target, false, f);
});
onForm('zone', async (data) => {
  await changeCatalog('add', parseNames(data.zone), true);
  toast('Зоны сохранены');
  refresh();
});
on('use-zone', async (name) => {
  await changeCatalog('add', [name], true);
  toast('Зона добавлена');
  go('domains', 'zones');
});
on('default-zone', async (name) => {
  await changeCatalog('default', [name]);
  toast('Зона по умолчанию изменена');
  refresh();
});
on('remove-zone', (name) =>
  confirmAction(
    'Убрать зону ' + name + '?',
    'Имена и настроенные маршруты сохранятся.',
    'Убрать',
    async () => {
      await changeCatalog('unzone', [name]);
      refresh();
    },
  ),
);
on('forget-name', (name) =>
  confirmAction(
    'Убрать ' + name + ' из списка?',
    'Будет удалено только сохранённое имя в Arivo. Записи DNS сохранятся.',
    'Убрать',
    async () => {
      await changeCatalog('forget', [name]);
      refresh();
    },
  ),
);
function routeFields(id, add, projects = items) {
  const p = projects.find((item) => item.id === id);
  const names = p.domains.length ? [...p.domains] : [''];
  if (add && p.domains.length && names.length < nameLimit) names.push('');
  return domainEditor(
    'host',
    names,
    p.redirect_aliases,
    routes.some((r) => r.instance === id && r.external),
    domainPolicy(p),
  );
}

function edit(host, instance) {
  const selected = instance || routes.find((r) => r.host === host)?.instance;
  const projects = items.filter((p) => destinationAllowed(p) && (!selected || p.id === selected));
  if (!projects.length) {
    dialog(
      'Привязать домен',
      empty(
        'Выберите приложение с HTTP-портом, которое поддерживает дополнительные домены.',
        button('go', 'К проектам', { id: 'projects' }),
      ),
    );
    return;
  }
  dialog(
    selected ? 'Домены инстанса' : 'Привязать домен',
    form(
      'bind-domain',
      html`
        ${select(
          'id',
          'Инстанс',
          projects.map((p) => [p.id, p.project + ' · ' + p.instance]),
          selected || projects[0].id,
          'host-project',
        )}
        ${chooseName(freeNames())}
        <div class="route-fields">${routeFields(selected || projects[0].id, !selected)}</div>
        <p>Если порты свободны, Arivo настроит выбранный прокси и запустит выдачу сертификата.</p>
      `,
      'Сохранить',
      host,
    ),
  );
  remember($('[data-form=bind-domain]'), projects);
}
on('bind', () => edit(''));
on('edit-domain', (host) => edit(host));
on('instance-domains', async (id, b) => {
  const node = state.node;
  const card = b.closest('[data-binding-version]');
  if (!card || card.dataset.bindingNode !== node) return;
  const [projects, addresses, catalog, addr] = await Promise.all([
    call('projects', {}, undefined, node),
    call('domains', {}, undefined, node),
    readCatalog(undefined, node),
    local() ? panel('access') : null,
  ]);
  if (!b.isConnected || state.node !== node || $('#modal').open) return;
  const app = projects.find((p) => p.id === id);
  if (!app || editRevision(app) !== card.dataset.bindingVersion)
    throw Error('Адреса инстанса изменились. Обновите страницу.');
  items = projects;
  routes = addresses;
  book = catalog;
  rows = inventory(book, items, routes, addr);
  edit('', id);
});
onChange('host-project', (v, b) => {
  paint(b.form.querySelector('.route-fields'), routeFields(v, true, draft(b.form).projects));
});
onForm('bind-domain', async ({ id }, f) => {
  const names = domainValues(f);
  if (!names.domains.length) throw Error('Укажите основной домен.');
  const { node, projects } = draft(f);
  const project = projects.find((item) => item.id === id);
  if (!project) throw Error('Инстанс больше недоступен.');
  const button = f.querySelector('button[type=submit]');
  button.disabled = true;
  button.textContent = 'Сохраняем адреса…';
  try {
    await verifyAssignment(project, names.domains, node);
    if (!f.isConnected || node !== state.node) return;
    const removed = project.domains.filter((d) => !names.domains.includes(d));
    if (removed.length) await changeCatalog('add', removed, false, node);
    if (removed.length && !project.config_version)
      await verifyAssignment(project, names.domains, node);
    if (!f.isConnected || node !== state.node || !f.closest('dialog[open]')) return;
    await submitTask(
      'bind-domains',
      { id, ...names, previous_domains: project.domains, ...expectedBinding(project) },
      project,
      node,
    );
  } finally {
    button.disabled = false;
    button.textContent = 'Сохранить';
  }
  if (!f.isConnected || node !== state.node || !f.closest('dialog[open]')) return;
  toast('Домены сохранены без пересборки');
  close();
  refresh();
});
on('unlink', async (host, source) => {
  const node = state.node;
  const card = source.closest('[data-instance-domains]');
  if (card && card.dataset.bindingNode !== node) return;
  const row = !card && rows.find((r) => r.kind === 'app' && r.host === host);
  const id = card ? state.id : row?.instance;
  const original = items.find((p) => p.id === id);
  const revision = card ? card.dataset.bindingVersion : original && editRevision(original);
  const previous = card
    ? card.dataset.instanceDomains.split(' ')
    : items.find((p) => p.id === id)?.domains;
  if (!previous?.includes(host) || deploying(id)) throw Error('Обновите список доменов.');
  // The instance card has addresses, but only the route table knows whether
  // an administrator configured a separate proxy outside Arivo.
  const external = card
    ? (await call('domains', {}, undefined, node)).some((r) => r.host === host && r.external)
    : row.external;
  if (!source.isConnected || state.node !== node || $('#modal').open) return;
  const remaining = previous.filter((d) => d !== host);
  const primary = previous[0] === host;
  const effect = !remaining.length
    ? 'Это последний домен инстанса. Arivo снимет его привязку.'
    : !primary
      ? 'Основной домен останется прежним · ' + previous[0]
      : remaining.length === 1
        ? 'Основным станет ' + remaining[0]
        : select(
            'next_primary',
            'Новый основной домен',
            remaining.map((d) => [d, d]),
            remaining[0],
          );
  confirmDetach({
    source,
    host,
    target: id,
    detail: html`<span>${effect}</span>
      ${external ? html`<span>Удалите правило во внешнем прокси вручную, иначе сайт может остаться доступным.</span>` : ''}`,
    async check(node) {
      const current = (await call('projects', {}, undefined, node)).find((p) => p.id === id);
      if (
        !current ||
        node !== state.node ||
        editRevision(current) !== revision ||
        !destinationAllowed(current) ||
        fixedPrimary(current, host) ||
        JSON.stringify(current.domains) !== JSON.stringify(previous)
      )
        throw Error('Домены инстанса изменились. Обновите список и проверьте адреса.');
      return current;
    },
    async detach(node, project, next) {
      const domains =
        next && remaining.includes(next)
          ? [next, ...remaining.filter((d) => d !== next)]
          : remaining;
      if (!project.config_version) await verifyAssignment(project, domains, node);
      if (!source.isConnected || node !== state.node || !$('#modal').open) return;
      await submitTask(
        'bind-domains',
        { id, domains, previous_domains: previous, ...expectedBinding(project) },
        project,
        node,
      );
    },
  });
});
on('verify-dns', (host) => {
  const row = rows.find((r) => r.kind === 'app' && r.host === host);
  const app = items.find((p) => p.id === row?.instance && p.domains.includes(host));
  return openDns(app, host, book.zones, !!row?.external);
});
on('verify-domain', async (host, b) => {
  const root = b.closest('.list-row').querySelector('.check-result');
  const current = state.node;
  if (
    !host.endsWith('.test') &&
    rows.some((r) => r.host === host && r.kind === 'panel' && !r.redirect_to)
  )
    return probePanel(host, root);
  root.textContent = 'Проверяем сертификат и ответ сервера…';
  try {
    const r = await mutate('domain-check', { domain: host });
    if (!b.isConnected || state.node !== current) return;
    const status =
      (r.local ? 'Сертификат на сервере действителен' : r.addresses.join(', ')) +
      ' · ' +
      (r.tls ? 'HTTPS · HTTP ' + r.http_status : 'HTTPS ещё недоступен') +
      (r.http_status === 404 ? ' · По пути / нет страницы. Проверьте адрес приложения.' : '');
    paint(
      root,
      html`${status}${r.local ? help('Для открытия ' + host + ' на своём устройстве добавьте имя в hosts или в локальный DNS и проверьте доверие к локальному центру.', 'Как открыть локальный домен') : ''}`,
    );
  } catch (e) {
    failedCheck(
      root,
      host,
      e,
      rows.some((r) => r.host === host && !r.external),
      current,
    );
  }
});
