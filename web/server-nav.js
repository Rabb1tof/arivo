import { $, html, icon, button, on } from './components.js';
import { state, go } from './client.js';
import { nodeName } from './targets.js';

const label = (n) => (nodeName(n) === 'local' ? 'Локальный сервер' : nodeName(n));
const connection = (node) =>
  !node?.online
    ? 'Нет связи'
    : node.control === false && !node.local
      ? 'В сети · наблюдение'
      : 'В сети';

export function serverSelector() {
  const active = state.nodes.find((n) => n.id === state.node);
  if (!active) return '';
  const status = connection(active);
  return html`<div
    class="server-switch"
    data-rail="${label(active)} · ${status}"
    data-online="${String(!!active.online)}"
  >
    <span class="server-switch-icon" aria-hidden="true">${icon('switchServer', 20)}</span>
    <div class="server-switch-status" id="active-server-status" aria-live="polite">
      <i aria-hidden="true"></i><span>${status}</span>
    </div>
    <select
      class="nodeSelect"
      aria-label="Активный сервер"
      aria-describedby="active-server-status"
      data-change="node"
    >
      ${state.nodes.map((n) => html`<option value="${n.id}" data-connection="${connection(n)}" ${n.id === state.node ? 'selected' : ''}>${label(n)}</option>`)}
    </select>
  </div>`;
}

// A slow metrics stream is not evidence that the agent disconnected.
// Only panel/nodes reports whether the server accepts control requests.
export function updateConnection(fresh) {
  const box = $('#side .server-switch');
  const current = state.nodes.find((n) => n.id === state.node);
  if (!box || !current) return;
  const stale = current.online && !fresh;
  const text = stale ? 'Нет свежих метрик' : connection(current);
  if (box.querySelector('.server-switch-status span').textContent === text) return;
  box.dataset.online = String(!!current.online);
  box.toggleAttribute('data-stale', stale);
  box.dataset.rail = label(current) + ' · ' + text;
  box.querySelector('.server-switch-status span').textContent = text;
  box.querySelector('option:checked').dataset.connection = text;
}

// Carry section names only. IDs, actions and drafts are scoped to one node.
const portable = new Set([
  'overview',
  'nodes',
  'projects',
  'services',
  'components',
  'monitor',
  'availability',
  'traffic',
  'domains',
  'ports',
  'proxy',
  'events',
  'security',
  'journal',
  'requests',
  'deliveries',
  'cleanup',
  'backups',
  'jobs',
  'updates',
  'integrations',
  'alerts',
  'settings',
  'addresses',
  'appearance',
  'metric-settings',
  'usage',
  'infrastructure',
  'templates',
  'linux-users',
  'ssh-users',
  'workflows',
]);
export function nextSection(node, restricted) {
  if (!node?.online) return restricted ? '#overview' : '#nodes';
  const { route, id, tab } = state;
  if (!portable.has(route) || tab) return '#overview';
  if (restricted && !['overview', 'settings'].includes(route)) return '#overview';
  if (
    !node.control &&
    ['linux-users', 'ssh-users', 'components', 'templates', 'proxy', 'ports'].includes(route)
  )
    return '#overview';
  if (!id) return '#' + route;
  if (route === 'linux-users' && id === 'groups') return '#linux-users/groups';
  if (route === 'updates' && ['system', 'apps', 'security', 'panel'].includes(id))
    return '#updates/' + id;
  if (route === 'services' && ['selected', 'running', 'systemd', 'docker'].includes(id))
    return '#services/' + id;
  return '#overview';
}

export function serverActions(node, overview = false) {
  if (!node) return '';
  const control = node.control !== false;
  const open = (action, label, symbol) =>
    button(action, label, {
      id: node.id,
      symbol,
      title: label + ' · ' + nodeName(node),
      disabled: !node.online,
    });
  return html`<div
    class="${overview ? 'overview-actions' : 'server-actions'}"
    role="group"
    aria-label="Управление · ${nodeName(node)}"
  >
    ${overview ? button('go', 'Серверы', { id: 'nodes', symbol: 'server' }) : ''}
    ${control && state.serverTools ? open('linux-open', 'Пользователи Linux', 'users') : ''}
    ${control && state.serverTools ? open('linux-groups', 'Группы Linux', 'people') : ''}
    ${control && state.serverTools ? open('ssh-open', 'Доступ SSH', 'terminal') : ''}
    ${control && !overview ? open('node-components', 'Компоненты', 'projects') : ''}
    ${!overview ? open('node-services', 'Сервисы', 'services') : ''}
    ${control && !overview ? open('node-disks', 'Диски и очистка', 'disk') : ''}
    ${control && !overview && state.accessVersion >= 3 ? open('node-backups', 'Резервные копии', 'database') : ''}
    ${control ? open('node-updates', 'Обновления', 'rotate') : ''}
    ${overview && state.serverTools ? button('go', 'Карта', { id: 'infrastructure', symbol: 'projects' }) : ''}
  </div>`;
}

export function openSection(node, route, id = '') {
  if (!node || node === state.node) return go(route, id);
  window.dispatchEvent(new CustomEvent('task-open', { detail: { node, route, id } }));
}
on('node-services', (node) => openSection(node, 'services'));
on('node-disks', (node) => openSection(node, 'cleanup'));
on('node-backups', (node) => openSection(node, 'backups'));
on('node-updates', (node) => openSection(node, 'updates'));
