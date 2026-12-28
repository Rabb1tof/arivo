import {
  $,
  html,
  help,
  paint,
  heading,
  button,
  iconButton,
  icon,
  badge,
  status,
  field,
  select,
  toggle,
  form,
  tabs,
  on,
  onForm,
  onChange,
  dialog,
  close,
  confirmAction,
  toast,
  empty,
  bytes,
  number,
  stamp,
  card,
  segmented,
} from './components.js';
import { state, call, mutate, go, refresh, backgroundRefresh, stream } from './client.js';
import { stopMessage } from './infrastructure.js';
import { eventList } from './audit.js';
import { inspectUnit, unitPanel, startup } from './units.js';
import { rangePicker, detailChart, draw, addPoint, series } from './charts.js';

import { serviceLink } from './publication.js';
import { logStorage } from './logs.js';
import { controlButtons, unknownService } from './versions.js';
import { submitTask } from './deployments.js';
import { removeButton } from './instance-removal.js';

function serviceStatus(s) {
  if (unknownService(s)) return html`<small class="warn">Нет данных</small>`;
  return status(
    s.running,
    s.kind === 'systemd' && s.state === 'exited' ? 'Выполнена' : 'Работает',
    s.state === 'failed' ? 'Ошибка' : 'Остановлен',
  );
}

async function openManaged(s, signal) {
  if (!s.managed_by || !s.running) return '';
  const p = (await call('projects', {}, signal)).find((p) => p.id === s.managed_by);
  const targets = p?.runtime.targets || [];
  const primary = p?.runtime.primary || (targets.length === 1 ? targets[0] : null);
  return primary === s.id ? serviceLink(p) : '';
}

let inventory,
  filter = 'all',
  query = '',
  sort,
  currentMetric = 'cpu';
const metrics = [
  ['cpu', 'CPU'],
  ['ram', 'Память'],
  ['rd', 'Чтение'],
  ['wr', 'Запись'],
];
const found = (id) => inventory.items.find((s) => s.id === id);
const isObserver = () => state.nodes.find((node) => node.id === state.node)?.control === false;
const settingsButton = (s, label) => {
  if (s.managed_by)
    return button('project', 'Открыть инстанс', { id: s.managed_by, symbol: 'projects' });
  if (isObserver()) return html`<small>Только наблюдение</small>`;
  return button('service-config', label, { id: s.id, symbol: 'settings' });
};
const fmtCpu = (v) => (v == null ? '—' : number(v, 2) + '%');
const fmtRate = (v) => (v == null ? '—' : bytes(v) + '/с');
function serviceLabel(svc) {
  if (!svc.managed_by) return svc.name;
  const prefix = svc.stack && svc.stack + '-';
  return prefix && svc.name.startsWith(prefix)
    ? svc.managed_by + ' · ' + svc.name.slice(prefix.length)
    : svc.managed_by;
}
const rowButton = (svc) =>
  html`<button class="row svcName" data-action="service-view" data-id="${svc.id}">
    ${badge(svc.kind === 'docker' ? 'layers' : 'terminal', svc.kind === 'docker' ? 'blue' : 'violet')}
    <span class="grow"
      ><b class="break">${serviceLabel(svc)}</b
      ><small class="trunc"
        >${svc.kind === 'systemd' && filter === 'systemd' && svc.autostart ? startup(svc) : svc.managed_by ? svc.name : svc.stack || svc.description || svc.kind}</small
      ></span
    >
  </button>`;
function renderList() {
  const active = document.activeElement;
  const selected = active.closest('[data-service]')?.dataset.service;
  const data = inventory.items.filter(
    (s) =>
      (s.state !== 'not-loaded' ||
        s.manage ||
        s.monitor ||
        filter === 'systemd' ||
        query.length > 0) &&
      (filter === 'all' ||
        filter === s.kind ||
        (filter === 'selected' && s.monitor) ||
        (filter === 'running' && s.running)) &&
      [s.managed_by, s.name, s.description, s.stack]
        .join(' ')
        .toLowerCase()
        .includes(query.toLowerCase()),
  );
  paint(
    '#service-list',
    data.length
      ? html`${data.map(
          (s) =>
            html`<article class="svcRow" data-service="${s.id}">
              ${rowButton(s)}
              ${metrics.map(
                ([key, text]) =>
                  html`<div><small>${text}</small><span data-value="${key}">—</span></div>`,
              )}
              <div class="svcActions">
                ${s.monitor ? html`<button type="button" class="good" aria-label="Запись истории включена" data-help="Запись истории включена">${icon('monitor', 16)}</button>` : ''}${serviceStatus(s)}
                ${iconButton('service-menu', 'Действия · ' + serviceLabel(s), 'more', s.id, 'ghost')}
              </div>
            </article>`,
        )}`
      : empty('Подходящих служб не найдено.'),
  );
  $('#service-count').textContent = String(data.length);
  updateRows(state.snapshot);
  if (selected) {
    const row = $(`[data-service="${CSS.escape(selected)}"]`);
    const action = active.dataset.action;
    row
      ?.querySelector(action ? `[data-action="${action}"]` : 'button[data-help]')
      ?.focus({ preventScroll: true });
  }
}
function sortControls() {
  for (const [key, label] of metrics) {
    const control = $(`.svcTitle [data-id="${key}"]`);
    const active = sort?.key === key;
    const direction = !active ? '' : sort.ascending ? 'по возрастанию' : 'по убыванию';
    const next = !active
      ? 'Сначала большие значения'
      : sort.ascending
        ? 'Вернуть исходный порядок'
        : 'Сначала малые значения';
    control.title = next;
    control.setAttribute('aria-label', [label, direction, next].filter(Boolean).join('. '));
    control.setAttribute('aria-pressed', String(active));
    control.querySelector('span').textContent = !active ? '↕' : sort.ascending ? '↑' : '↓';
  }
}
on('service-sort', (key) => {
  sort =
    sort?.key !== key
      ? { key, ascending: false }
      : sort.ascending
        ? null
        : { key, ascending: true };
  sortControls();
  updateRows(state.snapshot);
});
const reading = (values, key) => (Number.isFinite(values?.[key]) ? values[key] : null);
function updateRows(s) {
  const list = $('#service-list');
  const visible = new Map(
    Array.from(list.querySelectorAll('[data-service]'), (row) => [row.dataset.service, row]),
  );
  const rows = [];
  // Start from the server order on every sample so ties and reset stay deterministic.
  for (const item of inventory.items) {
    const row = visible.get(item.id);
    if (!row) continue;
    const values = item.running ? s?.services?.[item.id] : null;
    rows.push({ row, value: reading(values, sort?.key) });
    for (const entry of row.querySelectorAll('[data-value]')) {
      const k = entry.dataset.value,
        v = reading(values, k);
      const text = k === 'cpu' ? fmtCpu(v) : k === 'ram' ? bytes(v) : fmtRate(v);
      if (entry.textContent !== text) entry.textContent = text;
    }
  }
  if (sort) {
    rows.sort(({ value: a }, { value: b }) => {
      if (a == null || b == null) return Number(a == null) - Number(b == null);
      return sort.ascending ? a - b : b - a;
    });
  }
  const active = document.activeElement;
  let next = list.firstElementChild;
  for (const { row } of rows) {
    if (row === next) next = next.nextElementSibling;
    else if (list.moveBefore) list.moveBefore(row, next);
    else list.insertBefore(row, next);
  }
  if (document.activeElement !== active) active.focus({ preventScroll: true });
}
const inventoryRefresh = new WeakMap();
export async function services(signal) {
  const node = state.node;
  const initial = await call('services', {}, signal, node);
  if (signal.aborted || node !== state.node) return;
  inventory = initial;
  let refreshing = false;
  let generation = 0;
  async function syncInventory(version, manual = false) {
    if (!manual && (refreshing || version == null || version === inventory.version)) return;
    const run = ++generation;
    refreshing = true;
    try {
      const current = await call('services', manual ? { refresh: true } : {}, signal, node);
      if (
        signal.aborted ||
        run !== generation ||
        node !== state.node ||
        (!manual && current.version === inventory.version)
      )
        return;
      inventory = current;
      const warning = $('#inventory-warning');
      warning.textContent = current.warning;
      warning.hidden = !current.warning;
      renderList();
    } catch (e) {
      if (!signal.aborted && run === generation && node === state.node) toast(e.message);
    } finally {
      if (run === generation) refreshing = false;
    }
  }
  filter = ['selected', 'running', 'systemd', 'docker'].includes(state.id) ? state.id : 'all';
  const controls = tabs(
    'Сервисы',
    [
      ['all', 'Все'],
      ['systemd', 'Службы'],
      ['docker', 'Контейнеры'],
      ['selected', 'Мониторинг'],
      ['running', 'Активные'],
      ['components', 'Компоненты'],
    ],
    filter,
    'service-filter',
  );
  const view = html`<div class="section-links">${controls}</div>
    <section>
      ${heading(html`Службы и контейнеры <small id="service-count"></small>`, iconButton('sync-services', 'Обновить список', 'rotate'), 'Нажмите на название показателя, чтобы вывести большие значения первыми. Второе нажатие покажет малые значения первыми, третье вернёт исходный порядок. При сортировке остановленные сервисы и строки без данных остаются внизу. Нагрузка запущенных служб обновляется автоматически. Значок монитора отмечает запись истории для выбранных служб и проектов Arivo.')}
      <div class="spread wrap mb">
        <input
          type="search"
          class="search"
          aria-label="Поиск сервиса"
          placeholder="Поиск сервиса"
          id="service-query"
          value="${query}"
        />
      </div>
      <div id="inventory-warning" class="offline mb" ${inventory.warning ? '' : 'hidden'}>
        ${inventory.warning}
      </div>
      <div class="card svcTable" id="service-rows">
        <div class="svcRow svcTitle" role="group" aria-label="Сортировка сервисов">
          <span>Сервис</span>
          ${metrics.map(([key, text]) => html`<button type="button" data-action="service-sort" data-id="${key}">${text}<span aria-hidden="true"></span></button>`)}
        </div>
        <div id="service-list"></div>
      </div>
    </section>`;
  return {
    view,
    mount() {
      inventoryRefresh.set($('#view [data-action=sync-services]'), () => syncInventory(null, true));
      sortControls();
      renderList();
      $('#service-query').oninput = (e) => {
        query = e.target.value;
        renderList();
      };
    },
    update(s) {
      state.snapshot = s;
      updateRows(s);
      void syncInventory(s.inventory_version);
    },
  };
}
on('sync-services', (_, button) => inventoryRefresh.get(button)?.());
on('service-filter', (id) =>
  id === 'components' ? go('components') : go('services', id === 'all' ? '' : id),
);
on('service-menu', async (id, el) => {
  const s = found(id);
  const open = await openManaged(s);
  if (!el.isConnected) return;
  dialog(
    serviceLabel(s),
    html`<div class="col">
      <div class="spread wrap">
        <small class="break">${s.managed_by ? s.name : s.kind + ' · ' + s.state}</small
        >${serviceStatus(s)}
      </div>
      ${open}
      ${button('service-view', s.kind === 'systemd' && state.accessVersion >= 6 ? 'Состояние, автозапуск и метрики' : 'Метрики', { id, symbol: 'monitor' })}
      ${button('show-logs', 'Все логи', { id, symbol: 'list', disabled: !inventory.control })}
      ${inventory.control ? logStorage([s.id]) : ''}
      ${state.accessVersion >= 5 ? button('event-target', 'События', { id, symbol: 'events' }) : ''}
      ${state.serverTools ? button('map-service', 'Связи', { id, symbol: 'projects' }) : ''}
      ${button('download-source', 'Скачать логи', { id, symbol: 'download', disabled: !inventory.control })}
      ${settingsButton(s, 'Настройки сервиса')}
      ${s.managed_by ? removeButton(s.managed_by, { service: true }) : ''}
      ${inventory.control && !isObserver() ? controlButtons(s) : ''}
      ${s.restart && !s.manage && !unknownService(s) && !isObserver() ? button('restart-service', 'Перезапустить', { id, symbol: 'rotate' }) : ''}
    </div>`,
  );
});
on('service-config', (id) => {
  const s = found(id);
  dialog(
    'Настройки · ' + s.name,
    form(
      'configure-service',
      html`
        ${toggle('monitor', 'Собирать историю нагрузки', s.monitor)}
        ${
          s.manageable === false
            ? html`<small>Управление этой системной службой защищено.</small>`
            : html`
                <div class="row">
                  ${toggle('manage', 'Управлять из Arivo', s.manage, 'manage-service', '', !inventory.control)}
                  ${help(s.kind === 'docker' ? 'Запуск, остановка, перезапуск и обновление образа. Остальные контейнеры останутся под наблюдением.' : 'Запуск, остановка и перезапуск выбранной службы. С версии 0.10 также доступны автозапуск и изменение поддерживаемых лимитов.', 'Возможности управления')}
                </div>
                <div id="restart-only" ${s.manage ? 'hidden' : ''}>
                  ${toggle('restart', 'Разрешить только перезапуск', s.restart, '', '', !inventory.control)}
                </div>
              `
        }
        ${!inventory.control ? html`<small>Для управления и чтения журналов нужен локальный исполнитель.</small>` : ''}
      `,
      'Сохранить',
      id,
    ),
  );
});
onChange('manage-service', (_, el) => {
  $('#restart-only').hidden = el.checked;
});
on('recheck-service', async (id, b) => {
  const node = state.node;
  const latest = await call('services', { refresh: true }, undefined, node);
  if (!b.isConnected || node !== state.node) return;
  if (unknownService(latest.items?.find((row) => row.id === id)))
    throw Error('Нет свежих данных о службе. Проверьте связь с исполнителем и повторите позже.');
  if (b.closest('dialog') && !b.closest('dialog[open]')) return;
  if (b.closest('dialog[open]')) close();
  toast('Состояние получено. Заново выберите действие.');
  refresh();
});
on('service-power', async (id, b) => {
  const s = found(id);
  if (unknownService(s)) throw Error('Обновите состояние службы перед действием.');
  const action = s.running ? 'stop' : 'start';
  const label = s.running ? 'Остановить' : 'Запустить';
  const node = state.node;
  const message = s.running
    ? await stopMessage('Доступ к сервису прервётся до следующего запуска.', 'service', id, b)
    : 'Сервис запустится с текущей конфигурацией.';
  if (!b.isConnected || node !== state.node) return;
  confirmAction(
    label + ' ' + s.name + '?',
    message,
    label,
    async () => {
      if (node !== state.node) throw Error('Сервер изменился. Выберите сервис снова.');
      if (unknownService(found(id)) || found(id).running !== s.running)
        throw Error('Состояние службы изменилось. Откройте её заново.');
      close();
      await submitTask('service-control', { id, action }, { id, method: s.kind }, node);
    },
    s.running ? 'danger' : 'primary',
  );
});
onForm('configure-service', async (data, f, id) => {
  await mutate('service-config', {
    id,
    monitor: !!data.monitor,
    ...(inventory.control && found(id).manageable !== false
      ? { manage: !!data.manage, restart: !data.manage && !!data.restart }
      : {}),
  });
  close();
  refresh();
});
on('restart-service', (id) => {
  const node = state.node;
  const service = found(id);
  if (unknownService(service)) throw Error('Обновите состояние службы перед перезапуском.');
  confirmAction(
    'Перезапустить ' + service.name + '?',
    'Активные подключения могут прерваться.',
    'Перезапустить',
    async () => {
      if (node !== state.node) throw Error('Сервер изменился. Выберите сервис снова.');
      if (unknownService(found(id)) || found(id).running !== service.running)
        throw Error('Состояние службы изменилось. Откройте её заново.');
      close();
      if (service.manage)
        await submitTask(
          'service-control',
          { id, action: 'restart' },
          { id, method: service.kind },
          node,
        );
      else {
        await mutate('service-restart', { id }, node);
        if (node === state.node && ['services', 'workload'].includes(state.route))
          backgroundRefresh();
      }
      if (node !== state.node) return;
      toast('Сервис перезапущен');
    },
  );
});
on('service-view', (id) => go('workload', id));
on('show-logs', (id) => go('logs', id));
on('service-metric', (id) => {
  currentMetric = id;
  refresh();
});
export async function workload(signal) {
  inventory = await call('services', {}, signal);
  const svc = found(state.id);
  if (!svc) throw Error('Источник больше недоступен');
  const [points, open, unit] = await Promise.all([
    call('history', { series: svc.id, range: state.range }, signal),
    openManaged(svc, signal),
    inspectUnit(svc, signal),
  ]);
  const isLive = svc.running;
  const view = html`${heading(serviceLabel(svc), html`<div class="actions">${open}${inventory.control && !isObserver() ? controlButtons(svc) : ''}${button('show-logs', 'Все логи', { id: svc.id, symbol: 'list', disabled: !inventory.control })}${inventory.control ? logStorage([svc.id]) : ''}${settingsButton(svc, 'Настройки')}${svc.managed_by ? removeButton(svc.managed_by, { service: true }) : ''}</div>`)}
    ${svc.managed_by ? html`<small class="break">${svc.name}</small>` : ''}
    ${unitPanel(svc, unit, inventory.control && !isObserver())}
    <section class="card pad">
      ${heading(series[currentMetric][0], rangePicker())}
      ${segmented(
        'Метрика сервиса',
        'service-metric',
        ['cpu', 'ram', 'rd', 'wr'].map((k) => [k, series[k][0]]),
        currentMetric,
      )}
      <div id="service-chart">${detailChart(currentMetric, points)}</div>
      ${!svc.monitor ? html`<div class="spread wrap mt"><small>Запись истории этой службы отключена.</small>${settingsButton(svc, 'Включить мониторинг')}</div>` : ''}
    </section>
    ${button('go', 'Все сервисы', { id: 'services' })}`;
  return {
    view,
    mount() {
      draw($('#service-chart svg'), points, currentMetric);
    },
    update: isLive
      ? (s) => {
          if (!s.services[svc.id]) return;
          addPoint(
            points,
            { ts: s.ts, ...s.services[svc.id] },
            svc.monitor ? signal : undefined,
            svc.id,
          );
          if ($('#service-chart .samplePlot:hover, #service-chart .samplePlot:focus')) return;
          paint('#service-chart', detailChart(currentMetric, points));
          draw($('#service-chart svg'), points, currentMetric);
        }
      : undefined,
  };
}
export async function security(signal) {
  const [{ items, sources }, info] = await Promise.all([
    call('security', {}, signal),
    call('security-summary', {}, signal).catch(() => null),
  ]);
  function filterEvents() {
    const kind = $('#source-select').value,
      q = $('#event-query').value.toLowerCase();
    const list = items.filter((v) => {
      const login =
        v.kind === 'security' &&
        (v.target === 'login' ||
          (!v.target && /^(Вход владельца|Неудачная попытка)/.test(v.message)));
      return (
        (!kind ||
          (kind === 'security' && login) ||
          (['ssh', 'firewall'].includes(kind) && v.kind === kind) ||
          (kind === 'action' && !login && !['ssh', 'firewall'].includes(v.kind))) &&
        [v.message, v.ip, v.method, v.reason, v.login, v.port, v.client, v.target, v.outcome]
          .join(' ')
          .toLowerCase()
          .includes(q)
      );
    });
    paint(
      '#security-list',
      list.length ? eventList(list) : empty('Нет событий для заданного фильтра.'),
    );
  }
  return {
    view: html`${heading('Входы и действия', iconButton('retry', 'Обновить', 'rotate'), 'Указан адрес подключения к панели. Через туннель или прокси он может быть локальным. Записи SSH и межсетевого экрана поступают из системного журнала за последние сутки.')}
      ${info ? html`<small>За 24 ч в панели · успешных входов ${info.accepted} · отклонено ${info.denied}</small>` : ''}
      ${!sources ? html`<div class="offline">Системный журнал недоступен. Показаны события панели.</div>` : ''}
      <section class="card pad col">
        <div class="grid2">
          <select aria-label="Источник" id="source-select">
            <option value="">Все источники</option>
            <option value="security">Входы в Arivo</option>
            <option value="action">Действия в панели</option>
            <option value="ssh">SSH</option>
            <option value="firewall">Межсетевой экран</option>
          </select>
          <input
            type="search"
            id="event-query"
            aria-label="Поиск по IP, логину и причине"
            placeholder="IP, логин, причина или текст"
          />
        </div>
        <div id="security-list"></div>
      </section>`,
    mount() {
      filterEvents();
      $('#source-select').onchange = filterEvents;
      $('#event-query').oninput = filterEvents;
    },
  };
}
