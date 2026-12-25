import {
  $,
  html,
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
import { state, call, mutate, go, refresh, stream } from './client.js';
import { eventList } from './audit.js';
import { rangePicker, detailChart, draw, addPoint, series } from './charts.js';

import { serviceLink } from './publication.js';
import { controlButtons } from './versions.js';
import { submitTask } from './deployments.js';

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
  currentMetric = 'cpu';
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
const rowButton = (svc) =>
  html`<button class="row svcName" data-action="service-view" data-id="${svc.id}">
    ${badge(svc.kind === 'docker' ? 'layers' : 'terminal', svc.kind === 'docker' ? 'blue' : 'violet')}
    <span class="grow"
      ><b class="break">${svc.name}</b
      ><small class="trunc">${svc.stack || svc.description || svc.kind}</small></span
    >
  </button>`;
function renderList() {
  const data = inventory.items.filter(
    (s) =>
      (filter === 'all' ||
        filter === s.kind ||
        (filter === 'selected' && s.monitor) ||
        (filter === 'running' && s.running)) &&
      [s.name, s.description, s.stack].join(' ').toLowerCase().includes(query.toLowerCase()),
  );
  const title = html`<div class="svcRow svcTitle">
    <span>Сервис</span><span>CPU</span><span>Память</span><span>Чтение</span><span>Запись</span
    ><span></span>
  </div>`;
  paint(
    '#service-rows',
    data.length
      ? html`${title}${data.map(
          (s) =>
            html`<article class="svcRow" data-service="${s.id}">
              ${rowButton(s)}
              ${[
                ['cpu', 'CPU'],
                ['ram', 'Память'],
                ['rd', 'Чтение'],
                ['wr', 'Запись'],
              ].map(
                ([key, text]) =>
                  html`<div><small>${text}</small><span data-value="${key}">—</span></div>`,
              )}
              <div class="svcActions">
                ${s.monitor ? html`<span class="good" title="Запись истории включена">${icon('monitor', 16)}</span>` : ''}${status(s.running, 'Работает', s.state === 'failed' ? 'Ошибка' : 'Остановлен')}
                ${iconButton('service-menu', 'Действия · ' + s.name, 'more', s.id, 'ghost')}
              </div>
            </article>`,
        )}`
      : empty('Подходящих служб не найдено.'),
  );
  $('#service-count').textContent = String(data.length);
  updateRows(state.snapshot);
}
function updateRows(s) {
  if (!s) return;
  for (const row of document.querySelectorAll('[data-service]')) {
    const u = s.services[row.dataset.service];
    for (const entry of row.querySelectorAll('[data-value]')) {
      const k = entry.dataset.value,
        v = u?.[k];
      entry.textContent = k === 'cpu' ? fmtCpu(v) : k === 'ram' ? bytes(v) : fmtRate(v);
    }
  }
}
export async function services(signal) {
  inventory = await call('services', {}, signal);
  let refreshing = false;
  async function syncInventory(version) {
    if (refreshing || version == null || version === inventory.version) return;
    refreshing = true;
    try {
      const current = await call('services', {}, signal);
      if (signal.aborted || current.version === inventory.version) return;
      inventory = current;
      const warning = $('#inventory-warning');
      warning.textContent = current.warning;
      warning.hidden = !current.warning;
      renderList();
    } catch (e) {
      if (!signal.aborted) toast(e.message);
    } finally {
      refreshing = false;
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
    ],
    filter,
    'service-filter',
  );
  const view = html`<div class="section-links">${controls}</div>
    <section>
      ${heading(html`Службы и контейнеры <small id="service-count"></small>`, iconButton('sync-services', 'Обновить список', 'rotate'), 'Пока вы смотрите список, панель показывает доступные счётчики всех запущенных служб. История сохраняется только для выбранных служб и проектов Arivo.')}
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
      <small class="service-info"
        >Текущая нагрузка отображается автоматически. Значок ${icon('monitor', 15)} отмечает службы
        с записью истории.</small
      >
      <div class="card svcTable" id="service-rows"></div>
    </section>`;
  return {
    view,
    mount() {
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
on('sync-services', async () => {
  await call('services', { refresh: true });
  refresh();
});
on('service-filter', (id) => go('services', id === 'all' ? '' : id));
on('service-menu', async (id, el) => {
  const s = found(id);
  const open = await openManaged(s);
  if (!el.isConnected) return;
  dialog(
    s.name,
    html`<div class="col">
      <div class="spread"><small>${s.kind} · ${s.state}</small>${status(s.running)}</div>
      ${open} ${button('service-view', 'Метрики', { id, symbol: 'monitor' })}
      ${button('show-logs', 'Все логи', { id, symbol: 'list', disabled: !inventory.control })}
      ${button('download-source', 'Скачать логи', { id, symbol: 'download', disabled: !inventory.control })}
      ${settingsButton(s, 'Настройки сервиса')}
      ${inventory.control && !isObserver() ? controlButtons(s) : ''}
      ${s.restart && !s.manage && !isObserver() ? button('restart-service', 'Перезапустить', { id, symbol: 'rotate' }) : ''}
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
                ${toggle('manage', 'Управлять из Arivo', s.manage, 'manage-service', '', !inventory.control)}
                <small
                  >${s.kind === 'docker' ? 'Запуск, остановка, перезапуск и обновление образа. Остальные контейнеры останутся под наблюдением.' : 'Запуск, остановка и перезапуск выбранной службы.'}</small
                >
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
on('service-power', (id) => {
  const s = found(id);
  const action = s.running ? 'stop' : 'start';
  const label = s.running ? 'Остановить' : 'Запустить';
  const node = state.node;
  confirmAction(
    label + ' ' + s.name + '?',
    s.running
      ? 'Доступ к сервису прервётся до следующего запуска.'
      : 'Сервис запустится с текущей конфигурацией.',
    label,
    async () => {
      if (node !== state.node) throw Error('Сервер изменился. Выберите сервис снова.');
      close();
      await submitTask('service-control', { id, action }, { id, method: s.kind });
      if (node === state.node) refresh();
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
on('restart-service', (id) =>
  confirmAction(
    'Перезапустить ' + found(id).name + '?',
    'Активные подключения могут прерваться.',
    'Перезапустить',
    async () => {
      if (found(id).manage)
        await submitTask(
          'service-control',
          { id, action: 'restart' },
          { id, method: found(id).kind },
        );
      else await mutate('service-restart', { id });
      toast('Сервис перезапущен');
      refresh();
    },
  ),
);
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
  const [points, open] = await Promise.all([
    call('history', { series: svc.id, range: state.range }, signal),
    openManaged(svc, signal),
  ]);
  const isLive = svc.running;
  const view = html`${heading(svc.name, html`<div class="actions">${open}${inventory.control && !isObserver() ? controlButtons(svc) : ''}${button('show-logs', 'Все логи', { id: svc.id, symbol: 'list', disabled: !inventory.control })}${settingsButton(svc, 'Настройки')}</div>`)}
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
