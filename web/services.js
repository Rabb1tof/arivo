import {
  setText,
  eventCaption,
  phrase,
  joinText,
  setLabel,
  errorText,
  MessageError,
} from './language.js';
import { percentage, searchKey, listText, number } from './format.js';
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
import { allowed, assignments, matches, logAllowed } from './member-access.js';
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
import { eventList, eventTerms } from './audit.js';
import { inspectUnit, unitPanel, startup } from './units.js';
import { rangePicker, detailChart, draw, addPoint, series } from './charts.js';

import { serviceLink } from './publication.js';
import { logStorage, openServiceLogs, composeScope } from './logs.js';
import { controlButtons, unknownService } from './versions.js';
import { submitTask, serviceRequest } from './deployments.js';
import { removeButton } from './instance-removal.js';

function serviceStatus(s) {
  if (s.kind === 'docker') {
    const { label, health, attention } = dockerState(s);
    return html`<small class="break ${attention ? 'warn' : ''}"
      >${joinText(label, health ? joinText(' · ', health) : '', s.stale ? joinText(' · ', phrase('services.stale')) : '')}</small
    >`;
  }
  if (unknownService(s)) return html`<small class="warn">${phrase('state.no_data')}</small>`;
  return status(
    s.running,
    s.kind === 'systemd' && s.state === 'exited'
      ? phrase('services.completed')
      : phrase('status.running'),
    s.state === 'failed' ? phrase('state.failed') : phrase('status.stopped'),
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
  ['ram', phrase('services.memory')],
  ['rd', phrase('chart.read')],
  ['wr', phrase('chart.write')],
];
const found = (id) => inventory?.items.find((s) => s.id === id);
const restricted = () => state.member && state.access?.role !== 'owner';
const can = (op, id = '') => !restricted() || allowed('node.' + op, id, true);
const server = () => state.nodes.find((node) => node.id === state.node);
const inventoryBusy = () => (inventory?.busy ? inventoryWarning() : '');
// The inventory reads this executor now. Keep the node's local limits and
// observation mode even if the older fleet snapshot lacked a broker.
const serviceNode = () => {
  const node = server();
  if (
    !node ||
    !inventory ||
    inventory.busy ||
    inventory.unreachable ||
    inventory.control === undefined ||
    inventory.control === node.broker
  )
    return node;
  return { ...node, broker: inventory.control };
};
const serviceIssue = () =>
  accessIssue('services', {
    node: serviceNode(),
    unavailable: inventory?.unreachable,
    busy: inventoryBusy(),
  });
const isObserver = () => !!serviceIssue();
const logIssue = (s, mode = 'stream') =>
  accessIssue(s.managed_by ? 'app-logs' : 'logs', {
    node: serviceNode(),
    control: false,
    denied: !logAllowed(mode, s.managed_by, s.id),
    unavailable: inventory.unreachable,
    busy: inventoryBusy(),
    missing: !inventory.control ? phrase('services.executor_help') : '',
  });
const canViewLogs = (s) => !logIssue(s);
function monitorIssue(s) {
  return accessIssue('monitoring', {
    node: serviceNode(),
    denied: restricted(),
    unavailable: inventory.unreachable,
    busy: inventoryBusy() || (s.stale ? phrase('services.refresh_monitor') : ''),
  });
}
function journalAction(s, label, compact = false) {
  const issue = logIssue(s);
  const control = button(compact ? 'row-logs' : 'show-logs', label, {
    id: s.id,
    title: compact ? phrase('services.logs_for', { service: s.name }) : label,
    symbol: compact ? '' : 'list',
    disabled: !!issue,
  });
  if (!issue) return control;
  if (compact)
    return html`<span class="row g6"
      >${control}${accessHelp(issue, phrase('services.logs_for', { service: s.name }))}</span
    >`;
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
    empty(phrase('services.denied'), button('retry', phrase('services.recheck'))),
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
    ${ports.length ? html`<small class="break">${portText(matched || ports[0])}${ports.length > 1 ? joinText(' · ', phrase('services.more_ports', { count: ports.length - 1 })) : ''}</small>` : ''}`;
}
function inventoryWarning() {
  return eventCaption({ presentation: inventory.warning_presentation }) || inventory.warning;
}
function inventoryNote(source) {
  if (inventory.unreachable) return phrase('services.disconnected');
  if (inventory.busy) return inventoryWarning();
  if (!source) return inventoryWarning() || phrase('services.no_stamp');
  if (!source.available) return phrase('services.docker_unavailable');
  if (!source.complete) return phrase('services.partial');
  return filter === 'docker' ? '' : inventoryWarning();
}
function updateNote() {
  const source = inventory.sources?.[filter === 'systemd' ? 'systemd' : 'docker'];
  const prefix = filter === 'systemd' ? 'systemd' : 'Docker';
  const stampText = source?.at
    ? joinText(' · ', phrase('services.checked', { source: prefix, time: stamp(source.at) }))
    : '';
  setText($('#inventory-time'), joinText(currentServer(), stampText));
  const warning = $('#inventory-warning');
  const label =
    filter === 'systemd' && !inventory.unreachable ? inventoryWarning() : inventoryNote(source);
  setText(warning, label || '');
  warning.hidden = !label;
}
function noRows() {
  const docker = inventory.sources?.docker;
  if (inventory.unreachable || (filter === 'docker' && docker?.available === false))
    return phrase('services.refresh_needed');
  if (docker?.complete === false && filter !== 'systemd') return phrase('services.none_here');
  return filter === 'docker' && !query && docker?.complete
    ? standalone
      ? phrase('services.no_single')
      : phrase('services.no_containers')
    : phrase('services.no_match');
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
  if (s.stale) return html`<small>${phrase('services.paused')}</small>`;
  if (!canManage(s)) return '';
  if (s.manage && !can('service-control', s.id))
    return controlButtons({ ...s, manage: false, restart: true });
  return controlButtons(s, canInstall(s), !restricted());
}
const settingsButton = (s, mode) => {
  if (s.managed_by)
    return restricted() || s.stale
      ? ''
      : button('project', phrase('docker.open_instance'), { id: s.managed_by, symbol: 'projects' });
  const denied = monitorIssue(s);
  if (denied) return accessNote(denied);
  return button(
    'service-config',
    mode === 'enable'
      ? phrase('services.monitor_on')
      : isObserver()
        ? phrase('services.monitor_settings')
        : mode === 'service'
          ? phrase('services.settings')
          : phrase('navigation.settings'),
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
        ${s.monitor ? html`<button type="button" class="good" aria-label="${phrase('services.recorded')}" data-help="${phrase('services.recorded')}">${icon('monitor', 16)}</button>` : ''}${s.kind === 'docker' ? journalAction(s, phrase('navigation.logs'), true) : serviceStatus(s)}
        ${iconButton('service-menu', phrase('services.actions', { service: serviceLabel(s) }), 'more', s.id, 'ghost')}
      </div>
    </article>`;
  $('.svcTitle').hidden = groupMode();
  paint(
    '#service-list',
    !data.length
      ? empty(noRows())
      : groupMode()
        ? groupedList(
            inventory,
            data,
            renderRow,
            expanded,
            query.trim(),
            (s) => !logIssue(s, inventory.log_history ? 'history' : 'stream'),
          )
        : html`${data.map(renderRow)}`,
  );
  setText($('#service-count'), number(data.length, 0));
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
    const direction = !active
      ? ''
      : sort.ascending
        ? phrase('services.ascending')
        : phrase('services.descending');
    const next = !active
      ? phrase('services.highest')
      : sort.ascending
        ? phrase('services.reset_sort')
        : phrase('services.lowest');
    setLabel(control, 'title', next);
    setLabel(
      control,
      'aria-label',
      joinText(label, '. ', direction ? joinText(direction, '. ') : '', next),
    );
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
        toast(errorText(e));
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
    phrase('navigation.services'),
    [
      ['all', phrase('inbox.all')],
      ['systemd', phrase('services.units')],
      ['docker', phrase('services.containers')],
      ['selected', phrase('overview.monitor')],
      ['running', phrase('services.active')],
      ['components', phrase('release.components')],
    ],
    filter,
    'service-filter',
  );
  const view = html`<div class="section-links">${controls}</div>
    <section>
      ${heading(html`${phrase('services.all')} <small id="service-count"></small>`, iconButton('sync-services', phrase('services.reload'), 'rotate'), phrase('services.sort_help'))}
      <div class="spread wrap mb">
        <input
          type="search"
          class="search"
          aria-label="${phrase('services.search')}"
          placeholder="${phrase('services.query')}"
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
        ${inventoryWarning()}
      </div>
      <div class="card svcTable" id="service-rows">
        <div class="svcRow svcTitle" role="group" aria-label="${phrase('services.sorting')}">
          <span>${phrase('services.service')}</span>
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
      phrase('services.grouping'),
      'docker-mode',
      [
        ['flat', phrase('services.flat')],
        ['groups', phrase('services.grouped')],
        ['standalone', phrase('services.single')],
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
    throw new MessageError(phrase('services.first_refresh'));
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
  if (!service?.name) throw new MessageError(phrase('services.changed'));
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
    throw new MessageError(phrase('services.wrong_server'));
  if (s.kind !== 'docker') {
    if (unknownService(found(s.id)) || found(s.id).running !== s.running)
      throw new MessageError(phrase('services.changed_state'));
    return;
  }
  const fresh = await call('services', { refresh: true }, undefined, node);
  if (node !== state.node || !button?.isConnected || !button.closest('dialog[open]'))
    throw new MessageError(phrase('services.confirmation_closed'));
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
    throw new MessageError(phrase('services.invalidated'));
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
      ${button('service-view', s.kind === 'systemd' && state.accessVersion >= 6 ? phrase('services.state_and_metrics') : phrase('navigation.metrics'), { id, symbol: 'monitor' })}
      ${journalAction(s, phrase('services.all_logs'))} ${canViewLogs(s) ? logStorage([s.id]) : ''}
      ${state.accessVersion >= 5 ? button('event-target', phrase('overview.events'), { id, symbol: 'events' }) : ''}
      ${state.serverTools ? button('map-service', phrase('services.relations'), { id, symbol: 'projects' }) : ''}
      ${!logIssue(s, 'export') ? button('download-source', phrase('services.download'), { id, symbol: 'download', disabled: !inventory.control }) : ''}
      ${settingsButton(s, 'service')}
      ${s.managed_by && !restricted() && !s.stale ? removeButton(s.managed_by, { service: true }) : ''}
      ${controls(s)}
      ${s.kind === 'docker' && !dockerState(s).action && !s.manage && !s.restart ? button('recheck-service', phrase('services.refresh'), { id, symbol: 'rotate' }) : ''}
    </div>`,
  );
});
on('service-config', (id, b) => {
  const s = selectedService(id, b);
  if (!s || s.managed_by) throw new MessageError(phrase('services.unavailable'));
  const denied = monitorIssue(s);
  if (denied) throw new MessageError(explanation(denied));
  const management = serviceIssue();
  const supported =
    !management &&
    inventory.control &&
    (s.kind !== 'docker' || (inventory.docker_guard && dockerState(s).verified));
  dialog(
    phrase(management ? 'services.monitor_for' : 'services.configure', { service: s.name }),
    form(
      'configure-service',
      html`
        <small class="break">${currentServer()} · ${s.kind}</small>
        ${toggle('monitor', phrase('services.record'), s.monitor)}
        <small>${phrase('services.recording_effect')}</small>
        ${
          s.manageable === false
            ? html`<small>${phrase('services.protected')}</small>`
            : management
              ? accessNote(management, { open: true, refresh: false })
              : supported
                ? html`${select('access', phrase('services.access'), Object.entries(modeLabels), accessMode(s), 'service-mode')}
                    <small>${phrase('services.access_help')}</small>
                    <div data-impact class="col" role="status"></div>`
                : html`<small>${phrase('services.history_only')}</small>`
        }
      `,
      phrase('action.save'),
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
  paint(target, html`<small>${phrase('services.loading_routes')}</small>`);
  const triggers = await panel('trigger-list', { node }).catch(() => null);
  if (!f.isConnected || ctx.revision !== check || node !== state.node) return;
  const rules = triggers?.items
    ?.filter((t) => t.rule?.service === s.id && t.rule.action === 'restart')
    .map((t) => t.name);
  paint(
    target,
    html`<small class="warn break"
      >${phrase('services.revoke', { routes: s.docker?.domains?.length ? listText(s.docker.domains) : phrase('services.no_routes'), rules: rules ? (rules.length ? listText(rules) : phrase('services.no_rules')) : phrase('services.no_list') })}</small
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
    throw new MessageError(phrase('services.no_status'));
  if (b.closest('dialog') && !b.closest('dialog[open]')) return;
  if (b.closest('dialog[open]')) close();
  toast(phrase('services.reselect'));
  refresh();
});
on('service-power', async (id, b) => {
  const s = selectedService(id, b);
  if (unknownService(s)) throw new MessageError(phrase('services.refresh_before'));
  const action = s.running ? 'stop' : 'start';
  const label = s.running ? phrase('action.stop') : phrase('action.start');
  const node = state.node;
  const message = s.running
    ? await stopMessage(phrase('services.stop_effect'), 'service', id, b)
    : phrase('services.start_effect');
  if (!b.isConnected || node !== state.node) return;
  confirmAction(
    phrase(s.running ? 'services.stop' : 'services.start', { service: s.name }),
    message,
    label,
    async () => {
      if (node !== state.node) throw new MessageError(phrase('services.wrong_server'));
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
    throw new MessageError(phrase('services.changed_target'));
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
  if (unknownService(service)) throw new MessageError(phrase('services.refresh_restart'));
  confirmAction(
    phrase('services.restart', { service: service.name }),
    phrase('services.restart_effect'),
    phrase('action.restart'),
    async () => {
      if (node !== state.node) throw new MessageError(phrase('services.wrong_server'));
      await revalidate(service, node, $('#modal [data-action=confirm]'));
      close();
      if (service.manage && can('service-control', service.id)) {
        const result = await submitTask(
          'service-control',
          { id, action: 'restart', ...identity(service) },
          { id, method: service.kind },
          node,
        );
        if (!result) return;
      } else {
        const result = await serviceRequest('service-restart', { id, ...identity(service) }, node);
        if (!result) return;
        if (node === state.node && ['services', 'workload'].includes(state.route))
          backgroundRefresh();
      }
      if (node !== state.node) return;
      toast(phrase('services.restarted'));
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
  if (
    route === 'logs' &&
    inventory.log_history &&
    s.stack &&
    s.docker?.engine &&
    logAllowed('history', s.managed_by, s.id)
  ) {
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
  if (elapsed > 604800) toast(phrase('services.event_outside'));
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
    phrase('common.container'),
    html`<div class="col">
      ${serviceStatus(s)}
      ${accessBlock(s, inventory, serviceIssue(), (op) => can(op, s.id), canInstall(s))}
      ${completionBlock(s, canViewLogs(s), can('timeline'))}
      ${facts([
        [phrase('common.server'), currentServer()],
        [phrase('services.image'), s.description],
        [phrase('navigation.project'), s.managed_by || s.stack || '—'],
        ['ID', info.id || phrase('services.missing_id')],
        [phrase('services.started'), at(info.started)],
        [phrase('navigation.ports'), portLinks(s, !restricted() && can('ports'))],
        ...(info.routes?.length
          ? [
              [
                phrase('services.proxy_routes'),
                info.routes.map((r) => html`<div>${r.protocol} · ${r.host} → ${r.port}</div>`),
              ],
            ]
          : info.domains?.length
            ? [[phrase('navigation.domains'), listText(info.domains)]]
            : []),
        ...(info.checked ? [[phrase('services.health'), at(info.checked)]] : []),
        ...(inventory.sources?.docker?.at
          ? [[phrase('fleet.docker_list'), stamp(inventory.sources.docker.at)]]
          : []),
      ])}
      ${checks?.map((c) => html`<div class="break ${['warning', 'down'].includes(c.state) ? 'warn' : ''}">${phrase('services.probe', { host: c.site.host })} · ${probeStatus(c)} ${c.last?.status ? 'HTTP ' + c.last.status : ''} ${c.last?.at ? stamp(c.last.at) : ''}</div>`)}
      ${checks === null ? html`<small>${phrase('services.no_probes')}</small>` : ''}
      ${info.driver === 'none' ? html`<small>${phrase('services.driver_none')}</small>` : ''}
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
  const backButton = button('services-back', phrase('services.list'), { symbol: 'services' });
  if (inventory.busy) {
    return {
      view: html`${backButton}${empty(inventoryWarning(), button('retry', phrase('action.refresh'), { symbol: 'rotate' }))}`,
    };
  }
  if (!svc || (id.startsWith('docker:') && tab && svc.docker?.id !== tab)) {
    return {
      view: html`${backButton}${empty(svc ? phrase('services.replaced') : phrase('services.missing'))}
      ${svc ? button('current-service', phrase('services.open_current'), { id }) : ''}`,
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
        ${backButton}${open}
        ${journalAction(svc, docker ? phrase('navigation.logs') : phrase('services.all_logs'))}
        ${button('retry', phrase('action.refresh'), { symbol: 'rotate' })}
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
    ${can('timeline') && state.accessVersion >= 5 ? button('event-target', phrase('overview.events'), { id, symbol: 'events' }) : ''}
    ${
      points
        ? html`<section class="card pad">
            ${heading(series[currentMetric][0], rangePicker())}
            ${segmented(
              phrase('services.metric'),
              'service-metric',
              ['cpu', 'ram', 'rd', 'wr'].map((k) => [k, series[k][0]]),
              currentMetric,
            )}
            <div id="service-chart">${detailChart(currentMetric, points)}</div>
          </section>`
        : svc.monitor
          ? html`<small>${phrase('services.history_missing')}</small>`
          : ''
    }
    ${!svc.monitor ? html`<div class="spread wrap mt"><small>${phrase('services.history_off')}</small>${!svc.managed_by && !monitorIssue(svc) ? settingsButton(svc, 'enable') : ''}</div>` : ''}`;
  let disconnected = false;
  return {
    view,
    accessLost: clearDeniedInventory,
    mount() {
      if (points) draw($('#service-chart svg'), points, currentMetric);
    },
    disconnected() {
      disconnected = true;
      paint('#service-management', html`<small>${phrase('services.stale_card')}</small>`);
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
  // An expired or mistyped notification must not display another server's log.
  const sshLink = location.hash.startsWith('#security/');
  if (sshLink && (state.id !== state.node || location.hash !== '#security/' + state.node))
    return { view: empty(phrase('ssh_ports.wrong_target')) };
  const [{ items, sources, ssh_unavailable }, info] = await Promise.all([
    call('security', {}, signal),
    call('security-summary', {}, signal).catch(() => null),
  ]);
  let visibleRows;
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
        (!q ||
          searchKey(
            [
              eventTerms(v),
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
          ).includes(q))
      );
    });
    if (!sources && kind === 'ssh' && !list.length) {
      visibleRows = undefined;
      $('#security-list').replaceChildren();
      return;
    }
    if (visibleRows?.length === list.length && list.every((row, i) => row === visibleRows[i]))
      return;
    visibleRows = list;
    paint('#security-list', list.length ? eventList(list) : empty(phrase('services.no_events')));
  }
  return {
    view: html`${heading(phrase('navigation.activity'), iconButton('retry', phrase('action.refresh'), 'rotate'), phrase('services.event_help'))}
      ${info ? html`<small>${phrase('services.logins', { accepted: info.accepted, denied: info.denied })}</small>` : ''}
      ${!sources ? html`<div class="offline" role="status">${phrase(ssh_unavailable ? 'services.ssh_journal_incomplete' : 'services.no_journal')}</div>` : ''}
      <section class="card pad col">
        <div class="grid2">
          <select aria-label="${phrase('traffic.source')}" id="source-select">
            <option value="">${phrase('services.all_sources')}</option>
            <option value="security">${phrase('services.panel_login')}</option>
            <option value="action">${phrase('services.panel_actions')}</option>
            <option value="ssh">SSH</option>
            <option value="firewall">${phrase('services.firewall')}</option>
          </select>
          <input
            type="search"
            id="event-query"
            aria-label="${phrase('services.search_ip')}"
            placeholder="${phrase('services.event_query')}"
          />
        </div>
        <div id="security-list"></div>
      </section>`,
    mount() {
      if (sshLink) $('#source-select').value = 'ssh';
      filterEvents();
      $('#source-select').onchange = filterEvents;
      const input = $('#event-query');
      input.oninput = filterEvents;
      window.addEventListener(
        'language-changed',
        () => {
          if (input.isConnected && input.value) filterEvents();
        },
        { signal },
      );
    },
  };
}
