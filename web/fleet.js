import { phrase, setText, joinText, MessageError } from './language.js';
import { percentage } from './format.js';
import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  on,
  onForm,
  onChange,
  button,
  icon,
  iconButton,
  primary,
  heading,
  card,
  badge,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  bytes,
  number,
  stamp,
  status,
  facts,
  help,
} from './components.js';
import { state, panel, call, refresh, go, rememberNode } from './client.js';
import { serverActions } from './server-nav.js';
import {
  connectionInfo,
  connectionsView,
  observeConnection,
  loadConnection,
} from './agent-connection.js';

import { totals, nodeName } from './targets.js';
import { profiles, hasWorkflows } from './profiles.js';
import { serverAccess } from './server-access.js';

function infrastructure(list) {
  if (list.length === 1) return html`<div class="server-grid single">${nodeCard(list[0])}</div>`;
  const t = totals(list);
  const rate = (n) => (n == null ? '—' : joinText(number(n / 125000, 2), ' ', phrase('unit.mbps')));
  const stat = (label, symbol, value, note) =>
    html`<div class="fleet-value">
      <span>${icon(symbol, 17)}${label}</span><b>${value}</b><small>${note}</small>
    </div>`;
  return html`<div class="card pad col fleet-summary">
      <div class="spread wrap">
        <h2>${phrase('fleet.entire')}</h2>
        <small
          >${phrase('fleet.fresh', { online: t.online, total: list.length })}
          ${help(phrase('fleet.aggregation'))}
        </small>
      </div>
      <div class="fleet-values">
        ${stat(phrase('chart.cpu'), 'cpu', percentage(t.cpu), t.cores ? t.cores + ' vCPU' : phrase('state.no_data'))}
        ${stat(phrase('common.ram'), 'ram', bytes(t.ram), t.total ? phrase('fleet.of_total', { total: bytes(t.total) }) : phrase('state.no_data'))}
        ${stat(phrase('chart.disk'), 'disk', bytes(t.disk), t.capacity ? phrase('fleet.of_total', { total: bytes(t.capacity) }) : phrase('state.no_data'))}
        ${stat(phrase('chart.net'), 'net', joinText('↓ ', rate(t.rx)), joinText('↑ ', rate(t.tx)))}
      </div>
    </div>
    <div class="server-grid">${list.map(nodeCard)}</div>`;
}

function discovered(n) {
  const summary = n.snapshot?.discovery;
  if (!n.online)
    return html`<small
        >${n.last_seen ? phrase('fleet.last_seen', { time: stamp(n.last_seen) }) : phrase('fleet.unknown_contact')}</small
      >${button('retry', phrase('action.check_connection'), { symbol: 'rotate' })}`;
  if (!summary?.sources) return html`<small>${phrase('fleet.pending_inventory')}</small>`;
  const { docker, systemd } = summary.sources;
  const note = (source) =>
    source?.available
      ? source.complete
        ? ''
        : joinText(' ', phrase('fleet.partial'))
      : source?.at
        ? joinText(' · ', phrase('fleet.as_of', { time: stamp(source.at) }))
        : joinText(' ', phrase('fleet.missing'));
  return html`<div class="col tight server-discovery">
    <b>${phrase('fleet.discovered')}</b>
    ${
      docker?.available
        ? html`<div class="actions">
              ${button('found-all', phrase('fleet.containers', { count: summary.containers }), { id: n.id })}
              ${button('found-compose', joinText('Compose · ', number(summary.groups, 0)), { id: n.id })}
              ${button('found-containers', phrase('fleet.standalone', { count: summary.standalone }), { id: n.id })}
            </div>
            ${note(docker) ? html`<small>${phrase('fleet.docker_list')}${note(docker)}</small>` : ''}
            ${summary.ungrouped ? html`<small>${phrase('fleet.ungrouped', { count: summary.ungrouped })}</small>` : ''}
            ${
              summary.ports?.length
                ? html`<details>
                    <summary>${phrase('fleet.ports')}</summary>
                    ${summary.ports.map((p) => html`<small class="break">${p.host}/${p.protocol} · ${p.name}</small>`)}
                  </details>`
                : ''
            }`
        : html`<small
            >${phrase('fleet.docker_off')}${note(docker)}${phrase('fleet.docker_check')}</small
          >`
    }
    ${systemd?.available ? button('found-units', joinText(phrase('fleet.linux_services', { count: summary.systemd }), note(systemd)), { id: n.id }) : html`<small>${phrase('fleet.linux')}${note(systemd)}${phrase('fleet.check_systemd')}</small>`}
    ${n.control === false ? html`<small>${phrase('fleet.monitor_only')}</small>` : ''}
  </div>`;
}
for (const [action, id, tab] of [
  ['found-all', 'docker', 'flat'],
  ['found-compose', 'docker', 'groups'],
  ['found-containers', 'docker', 'standalone'],
  ['found-units', 'systemd', 'discovery'],
]) {
  on(action, (node) => {
    if (!state.nodes.find((n) => n.id === node)?.online)
      throw new MessageError(phrase('fleet.disconnected'));
    if (state.node === node) go('services', id, tab);
    else
      window.dispatchEvent(
        new CustomEvent('task-open', { detail: { node, route: 'services', id, tab } }),
      );
  });
}
function nodeCard(n) {
  const s = n.snapshot;
  const active = state.node === n.id;
  const observer = !n.control || s?.privileges?.enabled?.length === 0;
  return html`<section
    class="card pad col server-card ${active ? 'is-current' : ''}"
    data-server="${n.id}"
  >
    <div class="spread wrap">
      <div class="row">
        ${badge('server', n.local ? 'green' : 'blue')}
        <div class="grow">
          <h2 class="break">${nodeName(n)}</h2>
          <small
            >${n.local ? joinText(phrase('fleet.panel'), ' ') : ''}${observer ? phrase('state.read_only') : phrase('fleet.managed')}
            ·
            ${n.version || phrase('fleet.unknown')}${active ? joinText(' ', phrase('fleet.selected')) : ''}</small
          >
        </div>
      </div>
      ${status(n.online, phrase('state.online'), phrase('state.offline'))}
    </div>
    <div class="server-content">
      <div class="server-info col">
        ${
          s?.ts
            ? html`<div>
                ${facts([
                  [
                    phrase('chart.cpu'),
                    s.cpu == null ? '—' : joinText(percentage(s.cpu), ' · ', s.host.cores, ' vCPU'),
                  ],
                  [
                    phrase('common.ram'),
                    phrase('overview.of', { current: bytes(s.ram), total: bytes(s.host.total) }),
                  ],
                  [
                    phrase('chart.disk'),
                    s.host?.capacity
                      ? phrase('fleet.free', { size: bytes(s.free) })
                      : phrase('state.no_data'),
                  ],
                  [n.online ? phrase('fleet.refreshed') : phrase('fleet.last'), stamp(s.ts)],
                ])}
              </div>`
            : empty(phrase('fleet.stale'))
        }
        ${discovered(n)} ${serverAccess(n)}
      </div>
      <div class="col">
        ${
          !n.online
            ? html`<small class="warn">${phrase('fleet.wait')}</small>`
            : !n.control
              ? html`<small>${phrase('fleet.control_denied')}</small>`
              : observer
                ? html`<small>${phrase('fleet.rights')}</small>`
                : ''
        }
        ${serverActions(n)}
      </div>
    </div>
    <div class="server-options actions">
      ${button('switch-node', active ? phrase('fleet.overview') : phrase('fleet.select'), { id: n.id, symbol: 'overview', kind: active ? 'primary' : '', disabled: !n.online })}
      ${hasWorkflows() && n.control && n.online ? button('profile-open', phrase('fleet.profile'), { id: n.id }) : ''}
      ${!n.local ? button('revoke', phrase('action.disconnect'), { kind: 'danger', id: n.id }) : ''}
    </div>
  </section>`;
}
function applyList(list) {
  const signature = (rows) =>
    JSON.stringify(rows.map((n) => [n.id, n.name, n.online, n.control, n.snapshot?.host?.name]));
  const changed = signature(list) !== signature(state.nodes);
  state.nodes = list;
  if (!list.some((n) => n.id === state.node)) {
    state.node = list.find((n) => n.local)?.id || list[0]?.id || 'local';
    state.snapshot = list.find((n) => n.id === state.node)?.snapshot;
    rememberNode();
  }
  if (changed) window.dispatchEvent(new Event('server-list-changed'));
}
function onlineCount(nodes) {
  return phrase('fleet.online', {
    online: nodes.filter((n) => n.online).length,
    total: nodes.length,
  });
}
export async function nodes(signal) {
  const list = await panel('nodes', {}, signal);
  if (signal.aborted) return {};
  applyList(list);
  if (hasWorkflows() && state.id === 'profiles') return profiles(list, signal);
  let timer;
  async function poll() {
    if (signal.aborted) return;
    try {
      if (!document.hidden && !$('#modal').open) {
        const next = await panel('nodes', {}, signal);
        // A dialog can open while the request is in flight. Its confirmation
        // belongs to the exact server object selected when the dialog opened.
        if (signal.aborted || document.hidden || $('#modal').open) return;
        applyList(next);
        if (!$('#modal').open) void loadConnection();
        const grid = $('#fleet-content');
        if (
          grid &&
          !grid.contains(document.activeElement) &&
          !grid.querySelector('details[open]')
        ) {
          paint(grid, infrastructure(next));
          setText($('#fleet-count'), onlineCount(next));
        }
      }
    } catch {
      if (!signal.aborted) setText($('#fleet-count'), phrase('fleet.refresh_failed'));
    } finally {
      if (!signal.aborted) timer = setTimeout(poll, 10000);
    }
  }
  return {
    mount() {
      observeConnection(signal);
      timer = setTimeout(poll, 10000);
    },
    dispose() {
      clearTimeout(timer);
    },
    view: html`${heading(html`<span id="fleet-count">${onlineCount(list)}</span>`, html`<div class="actions">${iconButton('retry', phrase('action.refresh'), 'rotate')}${state.serverTools ? button('go', phrase('navigation.map'), { id: 'infrastructure', symbol: 'projects' }) : ''}${hasWorkflows() ? button('profile-open', phrase('navigation.profiles')) : ''}${primary('invite', phrase('fleet.add'), 'plus')}</div>`, phrase('fleet.agents_help'))}
      <div class="col" id="fleet-content">${infrastructure(list)}</div>
      ${connectionsView()}`,
  };
}
on('invite', () => {
  const info = connectionInfo();
  const address = location.hostname + ':' + (info?.listening ? info.port : 8732);
  dialog(
    phrase('fleet.connect'),
    form(
      'invite',
      html`
        ${field('name', phrase('fleet.name'), '', { required: true, placeholder: 'vps-02', maxLength: 70 })}
        ${field('address', phrase('fleet.endpoint'), address, { required: true, placeholder: 'panel.example.org:8732' })}
        ${toggle('local', phrase('fleet.tunnel'), !!info?.local_only)}
        <div class="row">
          ${toggle('control', phrase('fleet.control'), false, 'grant-control')}
          ${help(phrase('fleet.control_help'), phrase('fleet.control_title'))}
        </div>
        <div id="allow-updates" hidden>
          ${toggle('updates', phrase('fleet.allow_updates'), false)}
        </div>
        <p class="gold">${phrase('fleet.separate_port')}</p>
      `,
      phrase('fleet.invite'),
    ),
  );
});
onChange('grant-control', (_, b) => {
  $('#allow-updates').hidden = !b.checked;
});
onForm('invite', async (data, f) => {
  const request = {
    name: data.name,
    address: data.address,
    local: !!data.local,
    control: !!data.control,
    updates: !!(data.updates && data.control),
  };
  const result = await panel('invite', request);
  void loadConnection();
  if (!f.isConnected || !f.closest('dialog[open]')) return;
  showAgentInvitation(result, request);
});
async function checkAgentPort(target, port) {
  const data = await call('ports', { agent_port: port }, AbortSignal.timeout(6000), 'local').catch(
    () => null,
  );
  if (!target.isConnected || !target.closest('dialog[open]')) return;
  const access = data?.port === port ? data.access : null;
  const check = phrase('fleet.check_ip');
  if (access === 'blocked') {
    target.className = 'warn';
    setText(target, joinText(phrase('fleet.blocked'), ' ', check));
  } else if (access === 'conditional') {
    setText(target, joinText(phrase('fleet.restricted'), ' ', check));
  } else if (access === 'allow') {
    setText(target, phrase('fleet.allowed'));
  } else {
    setText(target, joinText(phrase('fleet.ufw_unknown'), ' ', check));
  }
}

export function showAgentInvitation(result, request) {
  const port = result.port ?? Number(request.address?.split(':').at(-1));
  const known = Number.isInteger(port) && port >= 1024 && port <= 65535;
  const tunnel = result.local ?? request.local;
  const flags = (request.control ? ' --control' : '') + (request.updates ? ' --updates' : '');
  const info = result.installer || {};
  const version = info.version || state.nodes.find((n) => n.local)?.version || '';
  const published =
    info.published &&
    info.source === 'official' &&
    /^\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?$/.test(version);
  const install = published
    ? 'curl -fsSL https://github.com/Rabb1tof/arivo/releases/download/v' +
      version +
      '/install.sh | sh -s -- agent\n'
    : '';
  dialog(
    phrase('fleet.one_time'),
    html`<div class="col">
      ${
        tunnel
          ? html`<small
              >${known ? phrase('fleet.verify_tunnel', { port: 'TCP ' + port }) : phrase('fleet.verify_tunnel_unknown')}</small
            >`
          : html`<div class="col" role="status">
              <strong
                >${known ? phrase('fleet.agent_inbound', { port: String(port) }) : phrase('fleet.agent_inbound_unknown')}</strong
              >
              <small>${phrase('fleet.local_listener')}</small>
              <small class="gold" id="invite-ufw"
                >${known ? phrase('fleet.checking') : phrase('fleet.verify_port')}</small
              >
            </div>`
      }
      <div class="row">
        <strong>${phrase('fleet.commands')}</strong>
        ${help(phrase('fleet.join_help'), phrase('fleet.join'))}
      </div>
      <strong
        >${info.prerelease || version.includes('-') ? phrase('release.prerelease') : phrase('fleet.agent_version')}
        · ${version || phrase('fleet.same')}</strong
      >
      ${
        published
          ? html`<small>${phrase('fleet.new_server')}</small>`
          : html`<small class="warn"
              >${info.source === 'custom' ? phrase('fleet.custom') : phrase('fleet.unconfirmed')}
              ${version ? phrase('fleet.agent_source', { version }) : phrase('fleet.agent_no_version')}</small
            >`
      }
      <pre class="fr-cmd" id="agent-install-command">${install}sudo arivo join${flags}</pre>
      ${button('copy-agent-command', phrase('fleet.copy_install'))}
      <label class="field"
        >${phrase('common.valid_until', { time: stamp(result.expires) })}<textarea
          id="invitation"
          rows="3"
          readonly
          spellcheck="false"
        >
${result.code}</textarea>
      </label>
      ${button('copy-invite', phrase('fleet.copy_invite'), { symbol: 'list' })}
      <span>${phrase('fleet.fingerprint')}</span><code class="break">${result.fingerprint}</code>
      ${hasWorkflows() && request.control ? html`<small>${phrase('fleet.after_connect')}</small>` : ''}
      <div class="actions end">${primary('retry', phrase('action.check_connection'))}</div>
    </div>`,
  );
  if (!tunnel && known) void checkAgentPort($('#invite-ufw'), port);
}
on('copy-agent-command', async (_, b) => {
  const cmd = $('#agent-install-command');
  if (!navigator.clipboard) throw new MessageError(phrase('fleet.manual_copy'));
  await navigator.clipboard.writeText(cmd.textContent);
  setText(b, phrase('action.copied'));
});
on('copy-invite', async (_, b) => {
  await navigator.clipboard.writeText($('#invitation').value);
  setText(b, phrase('action.copied'));
});
on('revoke', async (id, b) => {
  const selected = state.node;
  const n = state.nodes.find((n) => n.id === id);
  if (!n || n.local) throw new MessageError(phrase('fleet.changed'));
  let warning = '';
  if (hasWorkflows()) {
    try {
      const data = await panel('trigger-list', { node: id });
      if (data.items.length) {
        warning = html`<span class="clean-confirm break"
          >${phrase('fleet.stop_rules', { names: data.items.map((r) => r.name).join(' · ') })}</span
        >`;
      }
    } catch {
      warning = phrase('fleet.rules_unavailable');
    }
  }
  if (!b.isConnected) return;
  if (state.node !== selected) throw new MessageError(phrase('fleet.selection_changed'));
  confirmAction(
    phrase('fleet.disconnect_server', { name: nodeName(n) }),
    html`${phrase('fleet.revoke_impact')} ${warning}`,
    phrase('fleet.revoke'),
    async () => {
      if (state.node !== selected || !state.nodes.some((row) => row.id === id && !row.local))
        throw new MessageError(phrase('fleet.verify_server'));
      await panel('revoke', { id });
      if (state.node === id) {
        state.node = 'local';
        state.snapshot = state.nodes.find((row) => row.local)?.snapshot;
        rememberNode();
      }
      refresh();
    },
  );
});
