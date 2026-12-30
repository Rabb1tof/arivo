import { setText, phrase } from './language.js';
import { percentage, searchKey } from './format.js';
import { isLoginEntry } from './legacy.js';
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
  stamp,
  card,
  segmented,
  facts,
} from './components.js';
import { state, call, mutate, go, refresh, backgroundRefresh, panel } from './client.js';
import {
  dockerState,
  composeGroups,
  accessMode,
  identity,
  portText,
  portMatches,
  serviceMatches,
  mergeInventory,
} from './docker-state.js';
import { composeLinks, composeEntry, startLink } from './compose-link.js';
import { allowed, assignments, matches } from './member-access.js';
import {
  groupedList,
  completionBlock,
  portLinks,
  storageBlock,
  accessBlock,
  modeLabels,
} from './docker-details.js';
import { nodeName } from './targets.js';
import { explanation } from './access-rules.js';
import { accessHelp, accessNote, accessIssue, resolvePermissions } from './server-access.js';
import { probeStatus } from './availability.js';
import { stopMessage } from './infrastructure.js';
import { eventList } from './audit.js';
import { inspectUnit, unitPanel, startup } from './units.js';
import { rangePicker, detailChart, draw, addPoint, series } from './charts.js';

import { serviceLink } from './publication.js';
import { logStorage, canExport, openServiceLogs, composeScope } from './logs.js';
import { controlButtons, unknownService } from './versions.js';
import { submitTask } from './deployments.js';
import { removeButton } from './instance-removal.js';

function serviceStatus(s) {
  if (s.kind === 'docker') {
    const { label, health, attention } = dockerState(s);
    return html`<small class="break ${attention ? 'warn' : ''}"
      >${[label, health, s.stale ? 'требуется сверка' : ''].filter(Boolean).join(' · ')}</small
    >`;
  }
  if (unknownService(s)) return html`<small class="warn">Нет данных</small>`;
  return status(
    s.running,
    s.kind === 'systemd' && s.state === 'exited' ? 'Выполнена' : 'Работает',
    s.state === 'failed' ? 'Ошибка' : 'Остановлен',
  );
}

async function openManaged(s, signal) {
  if (!s.managed_by || !s.running || s.stale || restricted()) return '';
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
const found = (id) => inventory?.items.find((s) => s.id === id);
const restricted = () => state.member && state.access?.role !== 'owner';
const can = (op, id = '') => !restricted() || allowed('node.' + op, id, true);
const server = () => state.nodes.find((node) => node.id === state.node);
// The inventory reads this executor now. Keep the node's local limits and
// observation mode even if the older fleet snapshot lacked a broker.
const serviceNode = () => {
  const node = server();
  if (
    !node ||
    !inventory ||
    inventory.unreachable ||
    inventory.control === undefined ||
    inventory.control === node.broker
  )
    return node;
  return { ...node, broker: inventory.control };
};
const serviceIssue = () =>
  accessIssue('services', { node: serviceNode(), unavailable: inventory?.unreachable });
const isObserver = () => !!serviceIssue();
const logIssue = (s) =>
  accessIssue(s.managed_by ? 'app-logs' : 'logs', {
    node: serviceNode(),
    control: false,
    denied:
      !can('service-log-read', s.managed_by || s.id) &&
      !can('service-log-export', s.managed_by || s.id),
    unavailable: inventory.unreachable,
    missing: !inventory.control
      ? 'Проверьте установку локального исполнителя для чтения журналов.'
      : '',
  });
const canViewLogs = (s) => !logIssue(s);
function monitorIssue(s) {
  return accessIssue('monitoring', {
    node: serviceNode(),
    denied: restricted(),
    unavailable: inventory.unreachable,
    busy: s.stale ? 'Обновите список служб перед изменением истории.' : '',
  });
}
function journalAction(s, label, compact = false) {
  const issue = logIssue(s);
  const control = button(compact ? 'row-logs' : 'show-logs', label, {
    id: s.id,
    title: compact ? 'Логи · ' + s.name : label,
    symbol: compact ? '' : 'list',
    disabled: !!issue,
  });
  if (!issue) return control;
  if (compact)
    return html`<span class="row g6">${control}${accessHelp(issue, 'Логи · ' + s.name)}</span>`;
  return html`<div class="col tight">${control}${accessNote(issue)}</div>`;
}
const canManage = (s) =>
  inventory.control &&
  !isObserver() &&
  !s.stale &&
  (s.kind !== 'docker' || inventory.docker_guard) &&
  (can(s.manage ? 'service-control' : 'service-restart', s.id) ||
    (s.manage && can('service-restart', s.id)));
const currentServer = () => nodeName(server() || { id: state.node });
let scope, back, menuSubject;
let grouped = false,
  standalone = false;
const expanded = new Set();
const groupMode = () => filter === 'docker' && grouped;
const positions = new Map();
const configs = new WeakMap();
function clearServices() {
  inventory = scope = back = menuSubject = sort = undefined;
  positions.clear();
  grouped = false;
  standalone = false;
  expanded.clear();
  query = '';
}
function clearDeniedInventory() {
  clearServices();
  if ($('#modal').open) close();
  paint(
    $('#service-rows')?.closest('section') || $('#view'),
    empty('Нет доступа к списку. Проверьте права.', button('retry', 'Проверить доступ')),
  );
}
window.addEventListener('signed-out', clearServices);
window.addEventListener('server-changing', clearServices);
function resetScope() {
  if (
    scope?.node !== state.node ||
    scope?.access !== state.access ||
    scope?.owner !== state.owner
  ) {
    clearServices();
    scope = { node: state.node, access: state.access, owner: state.owner };
  }
}
function rememberRow(s) {
  if (state.route !== 'services') return;
  back = { id: s.id, container: s.docker?.id, filter, top: window.scrollY };
}
function returnToList() {
  go('services', back?.filter && back.filter !== 'all' ? back.filter : '');
}
on('services-back', returnToList);
function restoreRow() {
  if (!back || back.filter !== filter) return;
  const { id, container, top } = back;
  back = undefined;
  const row =
    found(id)?.docker?.id === container && $(`[data-service="${CSS.escape(id)}"] .svcName`);
  (row || $('#service-query')).focus({ preventScroll: true });
  if (row) window.scrollTo(0, top);
}
function detailsLine(s) {
  const q = searchKey(query.trim());
  const ports = s.docker?.ports || [];
  const matched = ports.find((p) => portMatches(p, q) || searchKey(portText(p)).includes(q));
  const tag =
    q && s.docker?.id?.startsWith(q) ? 'ID ' + s.docker.id.slice(0, Math.max(12, q.length)) : '';
  const domain = q && s.docker?.domains?.find((d) => searchKey(d).includes(q));
  return html`${serviceStatus(s)}<small class="break"
      >${[s.managed_by ? s.name : '', s.description, s.stack, tag, domain].filter(Boolean).join(' · ')}</small
    >
    ${ports.length ? html`<small class="break">${portText(matched || ports[0])}${ports.length > 1 ? ' · ещё ' + (ports.length - 1) : ''}</small>` : ''}`;
}
function inventoryNote(source) {
  if (inventory.unreachable)
    return 'Связь с сервером потеряна. Данные устарели, управление приостановлено.';
  if (!source)
    return inventory.warning || 'Время чтения неизвестно. Для полной диагностики обновите агент.';
  if (!source.available) return 'Docker недоступен. Проверьте подключение и обновите список.';
  if (!source.complete) return 'Список Docker неполный. Обновите его перед действием.';
  return filter === 'docker' ? '' : inventory.warning;
}
function updateNote() {
  const source = inventory.sources?.[filter === 'systemd' ? 'systemd' : 'docker'];
  const prefix = filter === 'systemd' ? 'systemd' : 'Docker';
  const stampText = source?.at ? ' · ' + prefix + ' на ' + stamp(source.at) : '';
  $('#inventory-time').textContent = currentServer() + stampText;
  const warning = $('#inventory-warning');
  const label =
    filter === 'systemd' && !inventory.unreachable ? inventory.warning : inventoryNote(source);
  warning.textContent = label || '';
  warning.hidden = !label;
}
function noRows() {
  const docker = inventory.sources?.docker;
  if (inventory.unreachable || (filter === 'docker' && docker?.available === false))
    return 'Нет свежих данных. Обновите список.';
  if (docker?.complete === false && filter !== 'systemd')
    return 'В полученной части списка совпадений нет.';
  return filter === 'docker' && !query && docker?.complete
    ? standalone
      ? 'Отдельных контейнеров нет.'
      : 'Контейнеров нет.'
    : 'Подходящих служб не найдено.';
}
async function loadInventory(signal, manual = false, entering = false) {
  const node = state.node;
  const previous = inventory;
  try {
    if (entering || manual) await resolvePermissions(server(), signal);
    const current = await call('services', manual ? { refresh: true } : {}, signal, node);
    const merged = mergeInventory(current, restricted() ? undefined : previous);
    if (!restricted() && merged.items.some((s) => s.stack && !s.managed_by))
      merged.composeLinks =
        entering || manual || !previous || !previous.composeLinks
          ? await composeLinks(signal, node)
          : previous.composeLinks;
    return merged;
  } catch (e) {
    if (signal.aborted || node !== state.node) throw e;
    if (restricted() || [401, 403, 404].includes(e.status)) throw e;
    return mergeInventory({
      ...previous,
      items: previous?.items || [],
      unreachable: true,
      control: false,
    });
  }
}
function canInstall(s) {
  return (
    !restricted() ||
    assignments().some(
      (p) => p.rights?.includes('install') && matches(p, 'node.service-control', s.id, true),
    )
  );
}
function controls(s) {
  if (s.stale) return html`<small>Требуется свежий список. Управление приостановлено.</small>`;
  if (!canManage(s)) return '';
  if (s.manage && !can('service-control', s.id))
    return controlButtons({ ...s, manage: false, restart: true });
  return controlButtons(s, canInstall(s), !restricted());
}
const settingsButton = (s, mode) => {
  if (s.managed_by)
    return restricted() || s.stale
      ? ''
      : button('project', 'Открыть инстанс', { id: s.managed_by, symbol: 'projects' });
  const denied = monitorIssue(s);
  if (denied) return accessNote(denied);
  return button(
    'service-config',
    mode === 'enable'
      ? 'Включить мониторинг'
      : isObserver()
        ? 'Настроить мониторинг'
        : mode === 'service'
          ? 'Настройки сервиса'
          : 'Настройки',
    { id: s.id, symbol: 'settings' },
  );
};
const fmtCpu = (v) => percentage(v, 2);
const fmtRate = (v) => (v == null ? '—' : phrase('unit.per_second', { value: bytes(v) }));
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
      ><b class="break">${serviceLabel(svc)}</b>${
        svc.kind === 'docker'
          ? detailsLine(svc)
          : html`<small class="trunc"
              >${filter === 'systemd' && svc.autostart ? startup(svc) : svc.managed_by ? svc.name : svc.stack || svc.description || svc.kind}</small
            >`
      }</span
    >
  </button>`;
// The native toggle event is queued. A search or live inventory refresh
// may replace the details element before the event is delivered.
function rememberGroups() {
  const list = $('#service-list');
  if (!list || list.dataset.search === 'yes' || !scope || scope.node !== state.node) return;
  for (const d of list.querySelectorAll('details[data-compose]')) {
    if (d.open) expanded.add(d.dataset.compose);
    else expanded.delete(d.dataset.compose);
  }
}
function renderList() {
  rememberGroups();
  $('#service-list').dataset.search = query.trim() ? 'yes' : 'no';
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
      !(filter === 'docker' && standalone && s.stack) &&
      serviceMatches(s, query),
  );
  const renderRow = (s) =>
    html`<article class="svcRow ${s.kind === 'docker' ? 'dockerRow' : ''}" data-service="${s.id}">
      ${rowButton(s)}
      ${metrics.map(
        ([key, text]) => html`<div><small>${text}</small><span data-value="${key}">—</span></div>`,
      )}
      <div class="svcActions">
        ${s.monitor ? html`<button type="button" class="good" aria-label="Запись истории включена" data-help="Запись истории включена">${icon('monitor', 16)}</button>` : ''}${s.kind === 'docker' ? journalAction(s, 'Логи', true) : serviceStatus(s)}
        ${iconButton('service-menu', 'Действия · ' + serviceLabel(s), 'more', s.id, 'ghost')}
      </div>
    </article>`;
  $('.svcTitle').hidden = groupMode();
  paint(
    '#service-list',
    !data.length
      ? empty(noRows())
      : groupMode()
        ? groupedList(inventory, data, renderRow, expanded, query.trim(), canViewLogs)
        : html`${data.map(renderRow)}`,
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
on('service-sort', (key, control) => {
  control.focus({ preventScroll: true });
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
    const values = item.running && !item.stale ? s?.services?.[item.id] : null;
    rows.push({ row, value: reading(values, sort?.key) });
    for (const entry of row.querySelectorAll('[data-value]')) {
      const k = entry.dataset.value,
        v = reading(values, k);
      const text = k === 'cpu' ? fmtCpu(v) : k === 'ram' ? bytes(v) : fmtRate(v);
      if (entry.textContent !== String(text)) setText(entry, text);
    }
  }
  if (groupMode()) return;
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
  resetScope();
  const initial = await loadInventory(signal, false, true).catch((error) => {
    if (!signal.aborted && node === state.node) clearServices();
    throw error;
  });
  if (signal.aborted || node !== state.node) return;
  inventory = initial;
  let refreshing = false;
  let requested;
  let generation = 0;
  async function syncInventory(version, manual = false) {
    if (!inventory) return;
    if (!manual) {
      if (!inventory.unreachable && (version == null || version === inventory.version)) return;
      if (refreshing && (requested == null || version == null || version <= requested)) return;
    }
    requested = version;
    const run = ++generation;
    refreshing = true;
    try {
      const current = await loadInventory(signal, manual);
      if (
        signal.aborted ||
        run !== generation ||
        node !== state.node ||
        (!manual &&
          !current.unreachable &&
          !inventory.unreachable &&
          current.version === inventory.version)
      )
        return;
      inventory = current;
      updateNote();
      renderList();
    } catch (e) {
      if (!signal.aborted && run === generation && node === state.node) {
        clearDeniedInventory();
        toast(e.message);
      }
    } finally {
      if (run === generation) refreshing = false;
    }
  }
  filter = ['selected', 'running', 'systemd', 'docker'].includes(state.id) ? state.id : 'all';
  if (
    (filter === 'docker' && ['flat', 'groups', 'standalone'].includes(state.tab)) ||
    (filter === 'systemd' && state.tab === 'discovery')
  ) {
    grouped = state.tab === 'groups';
    standalone = state.tab === 'standalone';
    query = '';
    back = undefined;
  } else if (filter === 'docker' && !back) standalone = false;
  if (back?.filter === filter && positions.has(filter)) ({ query, sort } = positions.get(filter));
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
          placeholder="Имя, образ, порт, ID или домен"
          id="service-query"
          value="${query}"
        />
      </div>
      ${filter === 'docker' ? html`<div id="docker-mode" class="mb"></div>` : ''}
      <small id="inventory-time"></small>
      <div
        role="status"
        id="inventory-warning"
        class="offline mb"
        ${inventory.warning ? '' : 'hidden'}
      >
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
      paintMode();

      updateNote();
      renderList();
      restoreRow();
      $('#service-query').oninput = (e) => {
        query = e.target.value;
        renderList();
      };
    },
    accessLost() {
      ++generation;
      clearDeniedInventory();
    },
    dispose() {
      rememberGroups();
      if (scope) positions.set(filter, { query, sort });
    },
    disconnected() {
      if (!inventory) return;
      ++generation;
      refreshing = false;
      inventory = mergeInventory({ ...inventory, control: false, unreachable: true });
      updateNote();
      renderList();
    },
    update: can('overview')
      ? (s) => {
          if (!inventory) return;
          state.snapshot = s;
          updateRows(s);
          void syncInventory(s.inventory_version);
        }
      : undefined,
  };
}
function paintMode() {
  if (!$('#docker-mode')) return;
  paint(
    '#docker-mode',
    segmented(
      'Группировка Docker',
      'docker-mode',
      [
        ['flat', 'Все по отдельности'],
        ['groups', 'По проектам'],
        ['standalone', 'Отдельные'],
      ],
      standalone ? 'standalone' : grouped ? 'groups' : 'flat',
    ),
  );
}
on('docker-mode', (id) => {
  grouped = id === 'groups';
  standalone = id === 'standalone';
  if (state.tab) {
    state.tab = '';
    history.replaceState(history.state, '', '#services/docker');
  }
  paintMode();
  renderList();
});
on('compose-inspect', (id) => {
  if (
    !inventory ||
    inventory.unreachable ||
    inventory.limited ||
    !inventory.sources?.docker?.complete
  )
    throw Error('Сначала обновите список Docker.');
  const selected = found(id);
  const group = composeGroups(state.node, inventory.items).groups.find((g) =>
    g.items.includes(selected),
  );
  if (!selected || !group) return;
  rememberRow(selected);
  return startLink(group);
});
on('group-logs', (id) => {
  const selected = found(id);
  if (!selected) return;
  rememberRow(selected);
  openServiceLogs(selected.stack, [], composeScope(selected, inventory));
});
on('role-logs', (id) => {
  const selected = found(id);
  const group = composeGroups(state.node, inventory.items).groups.find((g) =>
    g.items.includes(selected),
  );
  const service = group && [...group.roles.values()].find((r) => r.items.includes(selected));
  if (!service?.name) throw Error('Состав изменился. Обновите список.');
  rememberRow(service.items.find((s) => serviceMatches(s, query)) || selected);
  openServiceLogs(
    group.name + ' · ' + service.name,
    service.items,
    inventory.log_history ? composeScope(selected, inventory, true) : null,
  );
});
on('sync-services', (_, button) => inventoryRefresh.get(button)?.());
on('service-filter', (id) =>
  id === 'components' ? go('components') : go('services', id === 'all' ? '' : id),
);
function selectedService(id, el) {
  return el?.closest('dialog') && menuSubject?.id === id ? menuSubject : found(id);
}
async function revalidate(s, node, button) {
  if (node !== state.node || !button?.isConnected)
    throw Error('Сервер изменился. Выберите сервис снова.');
  if (s.kind !== 'docker') {
    if (unknownService(found(s.id)) || found(s.id).running !== s.running)
      throw Error('Состояние службы изменилось. Откройте её заново.');
    return;
  }
  const fresh = await call('services', { refresh: true }, undefined, node);
  if (node !== state.node || !button?.isConnected || !button.closest('dialog[open]'))
    throw Error('Подтверждение закрыто.');
  const current = fresh.items.find((row) => row.id === s.id);
  if (
    !current ||
    !fresh.docker_guard ||
    !fresh.control ||
    fresh.sources?.docker?.complete === false ||
    current.docker?.id !== s.docker?.id ||
    current.state !== s.state ||
    unknownService(current) ||
    s.manage !== current.manage ||
    s.restart !== current.restart
  ) {
    close();
    refresh();
    throw Error('Состояние, ID или права изменились. Команда не отправлена. Проверьте карточку.');
  }
}
on('service-menu', async (id, el) => {
  const s = found(id);
  const open = await openManaged(s);
  if (!el.isConnected) return;
  menuSubject = s;
  dialog(
    serviceLabel(s),
    html`<div class="col" data-container="${s.docker?.id || ''}">
      <div class="spread wrap">
        <small class="break">${s.managed_by ? s.name : s.kind + ' · ' + s.state}</small
        >${serviceStatus(s)}
      </div>
      ${open}
      ${button('service-view', s.kind === 'systemd' && state.accessVersion >= 6 ? 'Состояние, автозапуск и метрики' : 'Метрики', { id, symbol: 'monitor' })}
      ${journalAction(s, 'Все логи')} ${canViewLogs(s) ? logStorage([s.id]) : ''}
      ${state.accessVersion >= 5 ? button('event-target', 'События', { id, symbol: 'events' }) : ''}
      ${state.serverTools ? button('map-service', 'Связи', { id, symbol: 'projects' }) : ''}
      ${canExport(s.managed_by || '') && canViewLogs(s) ? button('download-source', 'Скачать логи', { id, symbol: 'download', disabled: !inventory.control }) : ''}
      ${settingsButton(s, 'service')}
      ${s.managed_by && !restricted() && !s.stale ? removeButton(s.managed_by, { service: true }) : ''}
      ${controls(s)}
      ${s.kind === 'docker' && !dockerState(s).action && !s.manage && !s.restart ? button('recheck-service', 'Обновить состояние', { id, symbol: 'rotate' }) : ''}
    </div>`,
  );
});
on('service-config', (id, b) => {
  const s = selectedService(id, b);
  if (!s || s.managed_by) throw Error('Настройки сервиса недоступны.');
  const denied = monitorIssue(s);
  if (denied) throw Error(explanation(denied));
  const management = serviceIssue();
  const supported =
    !management &&
    inventory.control &&
    (s.kind !== 'docker' || (inventory.docker_guard && dockerState(s).verified));
  dialog(
    (management ? 'Мониторинг · ' : 'Настройки · ') + s.name,
    form(
      'configure-service',
      html`
        <small class="break">${currentServer()} · ${s.kind}</small>
        ${toggle('monitor', 'Собирать историю нагрузки', s.monitor)}
        <small>Запись истории не запускает службу и не меняет права управления.</small>
        ${
          s.manageable === false
            ? html`<small
                >Служба защищена. Для изменения её состояния обратитесь к администратору
                сервера.</small
              >`
            : management
              ? accessNote(management, { open: true, refresh: false })
              : supported
                ? html`${select('access', 'Доступ к объекту', Object.entries(modeLabels), accessMode(s), 'service-mode')}
                    <small
                      >Просмотр сохраняет диагностику. Перезапуск не разрешает остановку или смену
                      образа. Управление даёт доступ к запуску, остановке и изменению
                      сервиса.</small
                    >
                    <div data-impact class="col" role="status"></div>`
                : html`<small
                    >Обновите агент и проверьте доступ к локальному исполнителю. Изменить можно
                    только запись истории.</small
                  >`
        }
      `,
      'Сохранить',
      id,
    ),
  );
  configs.set($('#modal [data-form=configure-service]'), {
    s,
    node: state.node,
    revision: 0,
    canChange: supported && s.manageable !== false,
  });
});
onChange('service-mode', async (mode, el) => {
  const f = el.form,
    ctx = configs.get(f);
  const target = f.querySelector('[data-impact]'),
    submit = f.querySelector('[type=submit]');
  const check = ++ctx.revision;
  const { s, node } = ctx;
  if ((!s.manage && !s.restart) || mode === accessMode(s) || mode === 'manage') {
    paint(target, html``);
    submit.disabled = false;
    return;
  }
  submit.disabled = true;
  paint(target, html`<small>Проверяем маршруты и задания…</small>`);
  const triggers = await panel('trigger-list', { node }).catch(() => null);
  if (!f.isConnected || ctx.revision !== check || node !== state.node) return;
  const rules = triggers?.items
    ?.filter((t) => t.rule?.service === s.id && t.rule.action === 'restart')
    .map((t) => t.name);
  paint(
    target,
    html`<small class="warn break"
      >При отзыве управления связанные маршруты будут приостановлены. Маршруты ·
      ${s.docker?.domains?.join(', ') || 'нет подтверждённых'}. Правила перезапуска ·
      ${rules ? rules.join(', ') || 'не найдены' : 'список не получен, проверьте расписание'}. Для
      автоматического запуска контейнера потребуется управление.</small
    >`,
  );
  submit.disabled = false;
});
on('recheck-service', async (id, b) => {
  const node = state.node;
  const latest = await call('services', { refresh: true }, undefined, node);
  if (!b.isConnected || node !== state.node) return;
  if (
    !latest.items?.some((row) => row.id === id) ||
    (!id.startsWith('docker:') && unknownService(latest.items.find((row) => row.id === id)))
  )
    throw Error('Нет свежих данных о службе. Проверьте связь с исполнителем и повторите позже.');
  if (b.closest('dialog') && !b.closest('dialog[open]')) return;
  if (b.closest('dialog[open]')) close();
  toast('Состояние получено. Заново выберите действие.');
  refresh();
});
on('service-power', async (id, b) => {
  const s = selectedService(id, b);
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
      await revalidate(s, node, $('#modal [data-action=confirm]'));
      close();
      await submitTask(
        'service-control',
        { id, action, ...identity(s) },
        { id, method: s.kind },
        node,
      );
    },
    s.running ? 'danger' : 'primary',
  );
});
onForm('configure-service', async (data, f, id) => {
  const { s, node, canChange } = configs.get(f);
  if (
    node !== state.node ||
    !found(id) ||
    s.docker?.id !== found(id)?.docker?.id ||
    found(id)?.stale ||
    monitorIssue(s) ||
    (canChange && serviceIssue())
  )
    throw Error('Изменилась цель. Откройте настройки заново.');
  await mutate('service-config', {
    id,
    ...identity(s),
    monitor: !!data.monitor,
    ...(canChange && data.access && data.access !== accessMode(s)
      ? {
          manage: data.access === 'manage',
          restart: data.access === 'restart',
          expected_access: accessMode(s),
        }
      : {}),
  });
  close();
  refresh();
});
on('restart-service', (id, b) => {
  const node = state.node;
  const service = selectedService(id, b);
  if (unknownService(service)) throw Error('Обновите состояние службы перед перезапуском.');
  confirmAction(
    'Перезапустить ' + service.name + '?',
    'Активные подключения могут прерваться.',
    'Перезапустить',
    async () => {
      if (node !== state.node) throw Error('Сервер изменился. Выберите сервис снова.');
      await revalidate(service, node, $('#modal [data-action=confirm]'));
      close();
      if (service.manage && can('service-control', service.id))
        await submitTask(
          'service-control',
          { id, action: 'restart', ...identity(service) },
          { id, method: service.kind },
          node,
        );
      else {
        await mutate('service-restart', { id, ...identity(service) }, node);
        if (node === state.node && ['services', 'workload'].includes(state.route))
          backgroundRefresh();
      }
      if (node !== state.node) return;
      toast('Сервис перезапущен');
    },
  );
});
function servicePage(route, id, button) {
  const s = selectedService(id, button);
  if (!s) {
    go(route, id);
    return;
  }
  rememberRow(s);
  if (route === 'logs' && inventory.log_history && s.stack && s.docker?.engine) {
    openServiceLogs(s.name, [s], composeScope(s, inventory));
    return;
  }
  go(route, id, s.docker?.id || '');
}
on('service-view', (id, b) => servicePage('workload', id, b));
on('show-logs', (id, b) => servicePage('logs', id, b));
on('row-logs', (id, b) => servicePage('logs', id, b));
on('current-service', (id) => go('workload', id, found(id)?.docker?.id || ''));
on('docker-port', (index) => {
  const s = found(state.id),
    p = s.docker.ports[Number(index)];
  go('ports', s.id, [s.docker.id, p.protocol, p.address, p.host, p.port].join('~'));
});
on('docker-volume', (key) => {
  const s = found(state.id);
  go('cleanup', s.id, s.docker.id + '~' + key);
});
on('docker-return', () => go('workload', state.id, state.tab.split('~')[0]));
on('exit-logs', (at) => go('logs', state.id, found(state.id).docker.id + '~' + at));
on('exit-memory', (at) => {
  currentMetric = 'ram';
  const elapsed = Date.now() / 1000 - Number(at);
  state.range = [3600, 21600, 86400, 604800].find((window) => elapsed + 300 < window) || 604800;
  if (elapsed > 604800) toast('Событие за пределами семидневного графика.');
  refresh();
});
on('service-metric', (id) => {
  currentMetric = id;
  refresh();
});
function dockerSummary(s, checks) {
  const info = s.docker || {};
  const at = (v) =>
    v && !v.startsWith('0001') && Number.isFinite(Date.parse(v))
      ? stamp(Date.parse(v) / 1000)
      : '—';
  return card(
    'Контейнер',
    html`<div class="col">
      ${serviceStatus(s)}
      ${accessBlock(s, inventory, serviceIssue(), (op) => can(op, s.id), canInstall(s))}
      ${completionBlock(s, canViewLogs(s), can('timeline'))}
      ${facts([
        ['Сервер', currentServer()],
        ['Образ', s.description],
        ['Проект', s.managed_by || s.stack || '—'],
        ['ID', info.id || 'Агент не передал ID'],
        ['Начало запуска', at(info.started)],
        ['Порты', portLinks(s, !restricted() && can('ports'))],
        ...(info.routes?.length
          ? [
              [
                'Маршруты прокси',
                info.routes.map((r) => html`<div>${r.protocol} · ${r.host} → ${r.port}</div>`),
              ],
            ]
          : info.domains?.length
            ? [['Домены', info.domains.join(', ')]]
            : []),
        ...(info.checked ? [['Проверка Docker', at(info.checked)]] : []),
        ...(inventory.sources?.docker?.at
          ? [['Список Docker', stamp(inventory.sources.docker.at)]]
          : []),
      ])}
      ${checks?.map((c) => html`<div class="break ${['warning', 'down'].includes(c.state) ? 'warn' : ''}">Внешняя проверка · ${c.site.host} · ${probeStatus(c)} ${c.last?.status ? 'HTTP ' + c.last.status : ''} ${c.last?.at ? stamp(c.last.at) : ''}</div>`)}
      ${checks === null ? html`<small>Нет данных о внешних проверках</small>` : ''}
      ${info.driver === 'none' ? html`<small>Драйвер none не хранит журнал. Проверьте источник логов.</small>` : ''}
    </div>`,
  );
}

export async function workload(signal) {
  resetScope();
  const { node, id, tab } = state;
  const current = await loadInventory(signal, false, true);
  if (signal.aborted || node !== state.node || id !== state.id) return;
  inventory = current;
  const svc = found(id);
  const backButton = button('services-back', 'Все сервисы', { symbol: 'services' });
  if (!svc || (id.startsWith('docker:') && tab && svc.docker?.id !== tab)) {
    return {
      view: html`${backButton}${empty(svc ? 'Контейнер заменён. История и действия прежнего ID не перенесены.' : 'Источник больше недоступен. Обновите список.')}
      ${svc ? button('current-service', 'Открыть актуальный контейнер', { id }) : ''}`,
    };
  }
  const docker = svc.kind === 'docker';
  const displayHistory = (!docker || svc.monitor) && can('history') && !svc.stale;
  const [points, open, unit, checks, disks] = await Promise.all([
    displayHistory
      ? call('history', { series: svc.id, range: state.range }, signal, node).catch(() => null)
      : null,
    openManaged(svc, signal).catch(() => ''),
    can('unit-info') ? inspectUnit(svc, signal) : null,
    docker && svc.managed_by && !restricted() && !svc.stale
      ? panel('probe-list', { node, instance: svc.managed_by }, signal)
          .then((v) => v.items)
          .catch(() => null)
      : [],
    !restricted() && !svc.stale && svc.docker?.mounts?.some((m) => m.key)
      ? call('disk-overview', {}, signal, node).catch(() => null)
      : null,
  ]);
  if (signal.aborted || node !== state.node || id !== state.id) return;
  const view = html`${heading(
      serviceLabel(svc),
      html`<div class="actions">
        ${backButton}${open} ${journalAction(svc, docker ? 'Логи' : 'Все логи')}
        ${button('retry', 'Обновить', { symbol: 'rotate' })}
      </div>`,
    )}
    ${svc.managed_by ? html`<small class="break">${svc.name}</small>` : ''}
    <div id="service-management" class="actions">
      ${controls(svc)}
      ${canViewLogs(svc) ? logStorage([svc.id]) : ''}${settingsButton(svc, 'details')}
      ${svc.managed_by && !restricted() && !svc.stale ? removeButton(svc.managed_by, { service: true }) : ''}
    </div>
    ${
      docker && svc.stack && !svc.managed_by
        ? composeEntry(
            composeGroups(node, inventory.items).groups.find((g) => g.items.includes(svc)),
            inventory,
          )
        : ''
    }
    ${docker ? dockerSummary(svc, checks) : unitPanel(svc, unit, inventory.control && !isObserver() && !restricted() && !svc.stale)}
    ${docker ? storageBlock(svc, inventory, !restricted() && can('disk-overview'), disks) : ''}
    ${can('timeline') && state.accessVersion >= 5 ? button('event-target', 'События', { id, symbol: 'events' }) : ''}
    ${
      points
        ? html`<section class="card pad">
            ${heading(series[currentMetric][0], rangePicker())}
            ${segmented(
              'Метрика сервиса',
              'service-metric',
              ['cpu', 'ram', 'rd', 'wr'].map((k) => [k, series[k][0]]),
              currentMetric,
            )}
            <div id="service-chart">${detailChart(currentMetric, points)}</div>
          </section>`
        : svc.monitor
          ? html`<small>История недоступна.</small>`
          : ''
    }
    ${!svc.monitor ? html`<div class="spread wrap mt"><small>Запись истории этой службы отключена.</small>${!svc.managed_by && !monitorIssue(svc) ? settingsButton(svc, 'enable') : ''}</div>` : ''}`;
  let disconnected = false;
  return {
    view,
    accessLost: clearDeniedInventory,
    mount() {
      if (points) draw($('#service-chart svg'), points, currentMetric);
    },
    disconnected() {
      disconnected = true;
      paint(
        '#service-management',
        html`<small>Связь потеряна. Данные устарели, обновите карточку.</small>`,
      );
    },
    update: can('overview')
      ? (s) => {
          if (
            disconnected ||
            (docker && s.inventory_version != null && s.inventory_version > current.version)
          ) {
            if (!$('#modal').open) backgroundRefresh();
            return;
          }
          if (!points || !svc.running || !s.services?.[svc.id]) return;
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
      q = searchKey($('#event-query').value);
    const list = items.filter((v) => {
      const login = isLoginEntry(v);
      return (
        (!kind ||
          (kind === 'security' && login) ||
          (['ssh', 'firewall'].includes(kind) && v.kind === kind) ||
          (kind === 'action' && !login && !['ssh', 'firewall'].includes(v.kind))) &&
        searchKey(
          [
            v.message,
            v.ip,
            v.method,
            v.reason,
            v.login,
            v.port,
            v.client,
            v.target,
            v.outcome,
          ].join(' '),
        ).includes(q)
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
