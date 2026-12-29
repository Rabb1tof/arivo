import { $, html, paint, button, icon, on, dialog, stamp, empty } from './components.js';
import { state, call, panel } from './client.js';
import { nodeName } from './targets.js';

const labels = {
  pending: 'Ожидает подтверждения',
  accepted: 'Принято',
  running: 'Выполняется',
  checking: 'Проверяем результат',
  done: 'Выполнено',
  failed: 'Ошибка',
  unknown: 'Нужна сверка',
  partial: 'Выполнено частично',
  cancelled: 'Отозвано',
  expired: 'Срок истёк',
  reverted: 'Возвращена предыдущая версия',
  skipped: 'Пропущено',
  rejected: 'Отклонено',
  waiting: 'В очереди',
  paused: 'Приостановлено',
};
const actions = {
  deploy: 'Развёртывание',
  lifecycle: 'Изменение состояния',
  'dependency-apply': 'Обновление зависимостей',
  'bind-domains': 'Настройка адресов',
  'remove-instance': 'Удаление инстанса',
  'service-control': 'Управление сервисом',
  'service-restart': 'Перезапуск сервиса',
  'backup-create': 'Резервная копия',
  'backup-verify': 'Проверка восстановления',
  'template-apply': 'Обновление шаблона',
  'cleanup-run': 'Очистка',
  'package-upgrade': 'Обновление пакетов',
  'package-install': 'Установка пакетов',
  'server-reboot': 'Перезагрузка',
  update: 'Обновление Arivo',
};
const uncertain = ['failed', 'unknown', 'partial', 'reverted', 'cancelled', 'skipped', 'paused'];
const serverName = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });

export function operationButton() {
  return html`<button
    class="icon operationButton"
    type="button"
    aria-label="Операции"
    title="Операции"
    data-action="operation-center"
  >
    ${icon('events', 18)}<span class="notice-number" data-operation-count hidden></span>
  </button>`;
}

function progress(steps) {
  if (!steps?.length) return '';
  const count = steps.filter((s) => s.state === 'done').length;
  return html`<details class="break">
    <summary class="${count === steps.length ? 'good' : 'warn'}">
      Готовы · ${count} из
      ${steps.length}${steps.some((s) => uncertain.includes(s.state)) ? ' · нужна сверка' : ''}
    </summary>
    ${steps.map((s) => html`<div>${s.name || serverName(s.node || s.id)} · ${labels[s.state] || 'Нет подтверждения'}</div>`)}
  </details>`;
}
function item(row) {
  const key = row.operation_id || row.id;
  const title = row.title || actions[row.operation] || 'Задание';
  return html`<article class="card pad col tight" data-operation="${key}">
    <div class="spread wrap">
      <b class="break">${title}</b
      ><span class="${uncertain.includes(row.state) ? 'warn' : ''}"
        >${labels[row.state] || 'Нет подтверждения'}</span
      >
    </div>
    <div class="break">
      ${[row.node && serverName(row.node), row.target === 'server' ? 'Сервер' : row.target || row.resource].filter(Boolean).join(' · ')}
    </div>
    <small class="break"
      >${row.finished ? 'Результат · ' + stamp(row.finished) : row.started || row.created ? 'Начало · ' + stamp(row.started || row.created) : ''}
      ${key ? ' · ' + key : ''}</small
    >
    ${row.state === 'unknown' ? html`<small>Команда могла выполниться. Сверьте квитанцию и состояние объекта до новой операции.</small>` : ''}
    ${row.can_decide ? button('inbox', 'К подтверждениям', { id: 'pending' }) : ''}
    ${row.node && row.target && row.target !== 'server' ? button('operation-target', 'Открыть объект', { id: JSON.stringify([row.node, row.target, row.container]) }) : ''}
  </article>`;
}
on('operation-target', (id) => {
  const [node, target, tab] = JSON.parse(id);
  window.dispatchEvent(
    new CustomEvent('task-open', {
      detail: {
        node,
        route: /^(docker|systemd):/.test(target) ? 'workload' : 'project',
        id: target,
        tab,
      },
    }),
  );
});
async function open() {
  dialog(
    'Операции',
    html`<div id="operation-list" class="col" aria-busy="true">Сверяем квитанции…</div>`,
  );
  const marker = $('#operation-list'),
    node = state.node;
  const own = !state.member || state.access?.role === 'owner';
  const unavailable = [];
  const read = (name, request) =>
    request.catch(() => {
      unavailable.push(name);
      return null;
    });
  const [receipts, local, release, plans] = await Promise.all([
    read('Уведомления', panel('inbox')),
    own
      ? read('Задания сервера', call('deployment-tasks', { recent: true }, undefined, node))
      : null,
    own ? read('Обновление панели', panel('release')) : null,
    own ? read('Размещения', panel('placements')) : null,
  ]);
  if (!marker.isConnected || !marker.closest('dialog[open]') || node !== state.node) return;
  const list = new Map();
  for (const entry of receipts?.items || [])
    if (entry.operation_id) list.set(entry.operation_id, entry);
  for (const entry of local || []) if (!list.has(entry.id)) list.set(entry.id, { ...entry, node });
  const entries = [...list.values()].sort(
    (a, b) => (b.created || b.started) - (a.created || a.started),
  );
  const recent = Array.isArray(plans) ? plans.slice(0, 8) : [];
  paint(
    marker,
    html`<div class="spread wrap">
        <small class="break">${serverName(node)} · повторное чтение не запускает команды</small>
        ${button('operation-center', 'Сверить результат', { symbol: 'rotate' })}
      </div>
      ${unavailable.length ? html`<small class="warn">Не получено · ${unavailable.join(', ')}</small>` : ''}
      ${release?.plan?.steps?.length ? html`<div class="card pad col tight"><b>Arivo ${release.plan.version}</b>${progress(release.plan.steps)}${button('go', 'Открыть обновления', { id: 'updates' })}</div>` : ''}
      ${recent.map((plan) => html`<div class="card pad col tight"><b class="break">${plan.instance}</b>${progress(plan.targets)}${button('placement-detail', 'Открыть размещение', { id: plan.id })}</div>`)}
      ${entries.length ? entries.map(item) : !recent.length && !release?.plan ? empty('Нет доступных квитанций.') : ''}`,
  );
  marker.removeAttribute('aria-busy');
}
on('operation-center', open);
