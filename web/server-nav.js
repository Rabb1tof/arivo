import { phrase, joinText, setText, setLabel } from './language.js';
import { $, html, icon, button, on } from './components.js';
import { state, go } from './client.js';
import { nodeName } from './targets.js';
import { accessHelp, accessIssue } from './server-access.js';

const label = (n) =>
  n.id === 'local' && !n.name && !n.snapshot?.host?.name ? phrase('fleet.local') : nodeName(n);
const connectionState = (node, fresh = true) =>
  !node?.online
    ? 'offline'
    : !fresh
      ? 'stale'
      : node.control === false && !node.local
        ? 'observer'
        : 'online';
const connection = (state) =>
  phrase(
    {
      offline: 'state.offline',
      stale: 'fleet.stale_metrics',
      observer: 'fleet.online_read',
      online: 'state.online',
    }[state],
  );

export function serverSelector() {
  const active = state.nodes.find((n) => n.id === state.node);
  if (!active) return '';
  const status = connection(connectionState(active));
  return html`<div
    class="server-switch"
    data-rail="${label(active)} · ${status}"
    data-online="${String(!!active.online)}"
    data-connection-state="${connectionState(active)}"
  >
    <span class="server-switch-icon" aria-hidden="true">${icon('switchServer', 20)}</span>
    <div class="server-switch-status" id="active-server-status" aria-live="polite">
      <i aria-hidden="true"></i><span>${status}</span>
    </div>
    <select
      class="nodeSelect"
      aria-label="${phrase('fleet.active')}"
      aria-describedby="active-server-status"
      data-change="node"
    >
      ${state.nodes.map((n) => html`<option value="${n.id}" data-connection="${connection(connectionState(n))}" ${n.id === state.node ? 'selected' : ''}>${label(n)}</option>`)}
    </select>
  </div>`;
}

// A slow metrics stream is not evidence that the agent disconnected.
// Only panel/nodes reports whether the server accepts control requests.
export function updateConnection(fresh) {
  const box = $('#side .server-switch');
  const current = state.nodes.find((n) => n.id === state.node);
  if (!box || !current) return;
  const health = connectionState(current, fresh);
  if (box.dataset.connectionState === health) return;
  const text = connection(health);
  box.dataset.connectionState = health;
  box.dataset.online = String(!!current.online);
  box.toggleAttribute('data-stale', health === 'stale');
  setLabel(box, 'data-rail', joinText(label(current), ' · ', text));
  setText(box.querySelector('.server-switch-status span'), text);
  const option = box.querySelector('option:checked');
  if (option) setLabel(option, 'data-connection', text);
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

function serverButton(node, action, label, symbol) {
  return button(action, label, {
    id: node.id,
    symbol,
    title: joinText(label, ' · ', nodeName(node)),
    disabled: !node.online,
  });
}
function linuxActions(node) {
  if (!state.serverTools || node.control === false) return '';
  return html`${serverButton(node, 'linux-open', phrase('navigation.linux_users'), 'users')}
  ${serverButton(node, 'linux-groups', phrase('navigation.linux_groups'), 'people')}
  ${serverButton(node, 'ssh-open', phrase('navigation.ssh'), 'terminal')}`;
}
export function serverActions(node) {
  if (!node) return '';
  const control = node.control !== false;
  return html`<div
    class="server-actions"
    role="group"
    aria-label="${phrase('fleet.manage_server', { name: nodeName(node) })}"
  >
    ${linuxActions(node)}
    ${control ? serverButton(node, 'node-components', phrase('release.components'), 'projects') : ''}
    ${serverButton(node, 'node-services', phrase('navigation.services'), 'services')}
    ${control ? serverButton(node, 'node-disks', phrase('navigation.disks'), 'disk') : ''}
    ${control && state.accessVersion >= 3 ? serverButton(node, 'node-backups', phrase('navigation.backups'), 'database') : ''}
    ${control ? serverButton(node, 'node-updates', phrase('inbox.filter_updates'), 'rotate') : ''}
  </div>`;
}

export function quickActions(node) {
  if (!node) return '';
  const permissions = node.snapshot?.privileges?.enabled;
  const ssh = accessIssue(permissions?.includes('ssh') ? 'ssh' : 'ssh-admin');
  const git = accessIssue('connections');
  return html`<details class="quick-actions">
    <summary class="btn">${phrase('navigation.shortcuts')}</summary>
    <div class="shortcut-groups">
      <section>
        <h2>${phrase('common.server')} · ${nodeName(node)}</h2>
        ${button('go', phrase('navigation.servers'), { id: 'nodes', symbol: 'server' })}
        ${state.serverTools ? button('go', phrase('navigation.map'), { id: 'infrastructure', symbol: 'projects' }) : ''}
        ${linuxActions(node)}
      </section>
      <section>
        <h2>${phrase('clients.keys')}</h2>
        ${state.serverTools ? html`<div class="row g6">${button('find-linux-key', phrase('navigation.linux_ssh'), { symbol: 'terminal', disabled: !!ssh })}${accessHelp(ssh, phrase('navigation.linux_key'))}</div>` : html`<small class="break">${phrase('navigation.ssh_update', { host: nodeName(node) })}</small>`}
        <div class="row g6">
          ${button('deploy-key', phrase('navigation.git_key'), { symbol: 'branch', disabled: !!git })}${accessHelp(git, phrase('navigation.git'))}
        </div>
        ${!state.member ? button('manage-api', phrase('navigation.keys'), { symbol: 'lock' }) : ''}
      </section>
      <section>
        <h2>${phrase('navigation.updates')}</h2>
        ${state.serverTools && node.control !== false ? serverButton(node, 'node-updates', phrase('software.updates'), 'rotate') : ''}
        ${button('arivo-versions', phrase('navigation.upgrade'), { symbol: 'layers' })}
      </section>
    </div>
  </details>`;
}

function dismissShortcuts(event) {
  const menu = $('#head .quick-actions[open]');
  if (!menu) return;
  const inside = menu.contains(event.target);
  if (inside && (event.type !== 'click' || !event.target.closest('[data-action]'))) return;
  menu.open = false;
  // Return from a shortcut dialog to its visible trigger.
  if (inside) menu.querySelector('summary').focus({ preventScroll: true });
}
document.addEventListener('click', dismissShortcuts, true);
document.addEventListener('focusin', dismissShortcuts);
document.addEventListener('keydown', (event) => {
  if (event.key !== 'Escape') return;
  const menu = $('#head .quick-actions[open]');
  if (!menu) return;
  menu.open = false;
  menu.querySelector('summary').focus();
});

export function openSection(node, route, id = '') {
  if (!node || node === state.node) return go(route, id);
  window.dispatchEvent(new CustomEvent('task-open', { detail: { node, route, id } }));
}
on('node-services', (node) => openSection(node, 'services'));
on('node-disks', (node) => openSection(node, 'cleanup'));
on('node-backups', (node) => openSection(node, 'backups'));
on('node-updates', (node) => openSection(node, 'updates'));
