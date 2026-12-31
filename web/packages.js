import {
  phrase,
  setText,
  joinText,
  separateText,
  MessageError,
  errorText,
  displayFields,
} from './language.js';
import { compareLabels, searchKey, number, listText } from './format.js';
import {
  $,
  html,
  paint,
  stamp,
  form,
  button,
  on,
  onForm,
  onChange,
  field,
  select,
  card,
  facts,
  dialog,
  close,
  bytes,
  toggle,
  primary,
  toast,
  empty,
  confirmAction,
} from './components.js';
import {
  state,
  call,
  mutate,
  requestId,
  go,
  refresh,
  backgroundRefresh,
  signedIn,
} from './client.js';

import { accessNode, accessIssue, accessNote, accessHelp } from './server-access.js';

const active = new Map();
const failures = new Map();
const reboots = new Map();
let session = 0;
export function writeWarning(result, message = '') {
  const warnings = [
    message,
    result?.audit_failed === true ? phrase('packages.audit_failed') : '',
    result?.status_failed === true ? phrase('packages.status_failed') : '',
  ].filter(Boolean);
  return warnings.length ? separateText(warnings, ' ') : '';
}
const stageNames = {
  'package-refresh': phrase('packages.refreshing'),
  'package-upgrade': phrase('packages.upgrading'),
  'package-configure': phrase('packages.configuring'),
  'package-install': phrase('packages.installing'),
  'package-reload': phrase('packages.reloading'),
};
function waiting(action) {
  return html`<div role="status" class="row os-busy">
    <i class="task-ring" aria-hidden="true"></i
    ><b>${stageNames[action] || phrase('packages.checking')}</b>
  </div>`;
}
function outcome(data) {
  const r = failures.get(state.node) || displayFields(data.activity, 'message');
  if (r?.state === 'failed' || r?.state === 'unknown')
    return html`<p class="os-result warn" role="alert">
      ${r.state === 'failed' ? phrase('packages.failed') : phrase('clean.unconfirmed')} ·
      ${r.message}${r.finished ? joinText(' · ', stamp(r.finished)) : ''}
    </p>`;
  if (needsRepair(data)) return '';
  if (data.indexed === false)
    return html`<p class="os-result warn" role="alert">${phrase('packages.not_indexed')}</p>`;
  if (r?.state === 'done' && r.action === 'package-refresh')
    return html`<p class="os-result" role="status">
      <b>${phrase('packages.refreshed')}</b> · ${stamp(r.finished)} ·
      ${data.updates.length ? phrase('packages.count', { count: data.updates.length }) : phrase('packages.none')}${phrase('packages.no_install')}
    </p>`;
  if (r?.state === 'unchanged')
    return html`<p class="os-result" role="status">
      ${phrase('packages.already', { time: stamp(r.finished) })}
    </p>`;
  if (r?.state === 'done')
    return html`<p class="os-result" role="status">
      ${r.action === 'package-configure' ? phrase('packages.configured') : phrase('packages.installed')}
      · ${number(r.count, 0)} · ${stamp(r.finished)}
    </p>`;
  return '';
}
function pendingView(action, local) {
  let interval;
  return {
    view: card(
      phrase('packages.system', { server: target() }),
      html`<div class="col">
        ${waiting(action)}
        <small>${phrase('packages.leave')}</small>
        <div>${button('go', phrase('inbox.updates'), { id: 'updates' })}</div>
      </div>`,
    ),
    mount() {
      if (!local) interval = setTimeout(backgroundRefresh, 3500);
    },
    dispose() {
      clearTimeout(interval);
    },
  };
}
function inPackages(node) {
  return (
    node === state.node &&
    ((state.route === 'updates' && state.id === 'system') ||
      (state.route === 'components' && state.id === 'install'))
  );
}
const refused = (error) => error.apiError && !error.unknownOutcome && error.status < 500;
const awaitingOwner = phrase('disk.requested');

// Owner actions, inline installers, decisions and inbox rows share the
// executor's confirmation contract. Reboot identity is checked before use.
export function confirmation(action, result) {
  const key = confirmationKey(action, result);
  return key ? phrase(key) : '';
}

function confirmationKey(action, result) {
  if (!result || typeof result !== 'object' || result.error) return '';
  if (action === 'server-reboot')
    return result.state === 'pending' ? 'packages.reboot_pending' : '';
  if ('state' in result && result.state !== 'done') return '';
  if (action === 'package-cancel') return result.cancelled === true ? 'packages.cancelled' : '';
  if (action === 'package-refresh')
    return Number.isSafeInteger(result.refreshed) && result.refreshed > 0
      ? 'packages.refresh_done'
      : '';
  if (!['package-install', 'package-upgrade', 'package-configure'].includes(action)) return '';
  const flags = ['scheduled', 'applied', 'unchanged'];
  if (
    flags.some((key) => key in result && typeof result[key] !== 'boolean') ||
    flags.filter((key) => result[key] === true).length !== 1
  )
    return '';
  if (result.scheduled) return action === 'package-upgrade' ? 'packages.scheduled' : '';
  if (action === 'package-configure') return 'packages.dpkg_ok';
  return result.unchanged ? 'packages.unchanged' : 'packages.verified';
}

export async function confirmedMutation(node, action, request) {
  const id = requestId();
  const invalid = new MessageError(phrase('packages.unknown'));
  let reply;
  try {
    reply = await mutate(action, request, node, { requestId: id });
  } catch (error) {
    if (refused(error)) throw error;
    throw invalid;
  }
  if (!reply || typeof reply !== 'object' || reply.error) throw invalid;
  const delegated = 'operation_id' in reply;
  if (delegated) {
    if (reply.operation_id !== id || reply.operation !== 'node.' + action || reply.node !== node)
      throw invalid;
    if (reply.state === 'pending') return null;
    if (reply.state !== 'done') throw invalid;
  }
  const result = delegated ? reply.result : reply;
  if (!confirmationKey(action, result)) throw invalid;
  if (action === 'server-reboot') {
    // The delegate's receipt omits the private boot identifier. A direct
    // acknowledgement must always confirm the reviewed boot.
    if (!request.boot || ((!delegated || 'boot' in result) && result.boot !== request.boot))
      throw invalid;
  }
  return result;
}

async function runPackage(node, action, request) {
  if (active.has(node)) throw new MessageError(phrase('packages.busy'));
  failures.delete(node);
  const operation = { action };
  active.set(node, operation);
  close();
  if (inPackages(node)) refresh();
  try {
    const result = await confirmedMutation(node, action, request);
    if (active.get(node) !== operation) return null;
    if (!result) {
      if (node === state.node) toast(awaitingOwner);
      return null;
    }
    if (action === 'package-refresh' && node === state.node)
      toast(
        joinText(
          phrase('packages.refresh_done'),
          ' ',
          writeWarning(result) || phrase('packages.checking_offers'),
        ),
      );
    return result;
  } catch (error) {
    if (active.get(node) !== operation) return null;
    const failed = refused(error);
    const message = failed ? errorText(error) : phrase('packages.verify_before');
    if (signedIn()) failures.set(node, { state: failed ? 'failed' : 'unknown', message });
    if (!inPackages(node)) toast(message);
    return null;
  } finally {
    if (active.get(node) === operation) {
      active.delete(node);
      if (inPackages(node)) backgroundRefresh();
    }
  }
}
window.addEventListener('session-ended', () => {
  session++;
  active.clear();
  failures.clear();
  reboots.clear();
});
import { nodeName } from './targets.js';

const labels = {
  restic: phrase('packages.app_backups'),
  'docker.io': phrase('packages.docker'),
  'docker-ce': 'Docker Engine',
  'docker-compose-plugin': 'Docker Compose',
  'docker-compose-v2': 'Docker Compose',
  'docker-buildx-plugin': phrase('packages.builds'),
  'docker-buildx': phrase('packages.builds'),
  'docker-compose': 'Docker Compose',
  'openssh-client': phrase('packages.openssh'),
  'openssh-clients': phrase('packages.openssh'),
  smartmontools: phrase('packages.smart'),
  fail2ban: phrase('packages.fail2ban'),
  'libpam-google-authenticator': phrase('packages.otp'),
  python3: phrase('packages.python'),
  'python3-venv': phrase('packages.venv'),
  'python3-pip': phrase('packages.pip'),
  nodejs: phrase('packages.node'),
  npm: phrase('packages.npm'),
  'dotnet-sdk-8.0': phrase('packages.net8'),
  'dotnet-sdk-10.0': phrase('packages.net10'),
  podman: phrase('packages.podman'),
  git: phrase('packages.git'),
  rsync: phrase('packages.rsync'),
  curl: phrase('packages.curl'),
  jq: phrase('packages.jq'),
  nginx: phrase('packages.nginx'),
  htop: phrase('packages.monitor'),
  ncdu: phrase('packages.space'),
  tmux: phrase('packages.terminal'),
  unzip: phrase('packages.zip'),
  tree: phrase('packages.tree'),
  logrotate: phrase('packages.logrotate'),
  sqlite: phrase('packages.sqlite'),
  sqlite3: phrase('packages.sqlite'),
  lsof: phrase('packages.files'),
  nano: phrase('packages.editor'),
  'ca-certificates': phrase('packages.certificates'),
};
const plans = new WeakMap();
const owner = () => !state.member || state.access?.role === 'owner';
export const needsRepair = (data) =>
  !!(data.repair_needed || data.recovery?.count || data.recovery?.blocked?.length);
const packageState = {
  installed: phrase('release.installed'),
  configure: phrase('packages.configuration'),
  triggers: phrase('packages.processing'),
  unchanged: phrase('packages.not_updated'),
  broken: phrase('packages.manual'),
};

function packageWarning(plan, original, index) {
  const label = plan.blocked_labels?.[index];
  return typeof label?.key === 'string' &&
    (label.key.startsWith('server.package.') || label.key === 'server.detail.original')
    ? phrase(label.key, label.args)
    : original;
}

function packageStatus(data) {
  if (!owner() || (!data.package_states?.length && !needsRepair(data))) return '';
  const pending = needsRepair(data);
  const blocked = data.recovery?.blocked || [];
  const states = data.package_states || [];
  const permissions = state.nodes.find((node) => node.id === state.node)?.snapshot?.privileges;
  const missing =
    permissions?.schema && Array.isArray(permissions.enabled)
      ? ['packages', 'dpkg-recovery'].filter((key) => !permissions.enabled.includes(key))
      : [];
  return card(
    phrase('packages.dpkg'),
    html`<div class="col">
      ${pending ? html`<p role="alert" class="warn">${phrase('packages.incomplete')}</p>` : ''}
      ${blocked.map((issue, index) => html`<p class="warn">${packageWarning(data.recovery, issue, index)}</p>`)}
      ${
        pending && !blocked.length
          ? data.pending
            ? html`<p>${phrase('packages.cancel_first')}</p>`
            : missing.length
              ? permissions.schema < 4
                ? html`<p>${phrase('packages.need_update')}</p>`
                : html`<p>
                    ${phrase('packages.require_dpkg')}
                    <code class="break">sudo arivo settings --enable ${missing.join(',')}</code>.
                  </p>`
              : button('configure-preview', phrase('packages.finish'), { kind: 'primary' })
          : ''
      }
      <details ${states.length <= 6 || pending ? 'open' : ''}>
        <summary>${phrase('packages.checked_count', { count: states.length })}</summary>
        ${states.map(
          (p) =>
            html`<div class="spread wrap grant-row">
              <span class="break"
                >${p.id} ·
                ${p.current || phrase('packages.not_installed')}${p.version && p.version !== p.current ? joinText(' · ', phrase('packages.planned_version', { version: p.version })) : ''}</span
              >
              <b class="${p.state === 'installed' ? 'good' : 'warn'}"
                >${packageState[p.state] || phrase('link.verify_state')}</b
              >
            </div>`,
        )}
      </details>
    </div>`,
  );
}

on('configure-preview', () => review('configure', {}));
const target = () => nodeName(state.nodes.find((n) => n.id === state.node) || { id: state.node });
const kind = (p) => {
  const parts = [
    p.security ? phrase('navigation.security') : '',
    p.kernel ? phrase('audit.kernel') : '',
    p.held ? phrase('packages.held') : '',
    !p.trusted ? phrase('packages.unverified') : '',
  ].filter(Boolean);
  return parts.length ? separateText(parts) : '';
};
const versions = (p) =>
  separateText([p.current || phrase('care.installation'), p.version].filter(Boolean), ' → ');
const name = (p) =>
  html`<div class="col">
    <b class="break">${p.name} · ${p.arch}</b>
    <small class="break">${versions(p)}</small>
    <small class="break">${p.source}</small>
    ${kind(p) ? html`<small class="${p.security || !p.trusted ? 'warn' : ''}">${kind(p)}</small>` : ''}
  </div>`;
function systemCard(system, pending, windowResult, refreshed) {
  const last = system.last;
  const reboot = system.restart;
  const notice = reboots.get(state.node);
  const sameBoot = notice && (!system.boot || system.boot === notice.boot);
  const denied = accessIssue('reboot', {
    busy: pending
      ? phrase('packages.busy_help')
      : reboot?.state === 'pending' || sameBoot
        ? phrase('packages.wait_boot')
        : '',
  });
  const bootState = {
    pending: phrase('packages.waiting'),
    returned: phrase('packages.returned'),
    unconfirmed: phrase('packages.not_confirmed'),
  };
  return card(
    phrase('packages.server'),
    html`<div class="col">
      ${facts([
        [phrase('packages.kernel'), system.kernel],
        [phrase('packages.checked'), stamp(system.checked)],
        [phrase('packages.metadata'), refreshed ? stamp(refreshed) : phrase('packages.never')],
        [
          phrase('grant.reboot'),
          system.reboot_required
            ? phrase('packages.required')
            : last?.possible_reboot
              ? phrase('packages.verify_log')
              : phrase('packages.no_request'),
        ],
      ])}
      ${
        last?.packages?.length
          ? html`<details>
              <summary>
                ${phrase('packages.checked_count', { count: last.packages.length })} ·
                ${stamp(last.at)}
              </summary>
              <div class="col">
                ${last.packages.map((r) => html`<small class="break">${r.id} · ${r.version}</small>`)}
              </div>
              ${last.services?.length ? html`<p class="break">${phrase('packages.check_services', { services: listText(last.services) })}</p>` : ''}
            </details>`
          : ''
      }
      ${reboot ? html`<p role="status">${bootState[reboot.state]} · ${stamp(reboot.at)} · ${phrase('packages.old_kernel', { kernel: reboot.kernel })}</p>` : ''}
      ${sameBoot && notice.message ? html`<p role="alert" class="warn">${notice.message}</p>` : ''}
      ${
        pending
          ? html`<p>
                ${phrase('packages.pending', { count: pending.packages.length, from: stamp(pending.start), to: stamp(pending.end) })}
              </p>
              <span class="row g6"
                >${button('package-cancel', phrase('packages.cancel_window'), { id: pending.id, disabled: !!accessIssue('packages') })}${accessHelp(accessIssue('packages'), phrase('packages.cancel_window'))}</span
              >`
          : ''
      }
      ${windowResult ? html`<small class="break">${phrase('packages.last_window', { time: stamp(windowResult.start) })} · ${displayFields(windowResult, 'message').message || phrase('packages.registered')}</small>` : ''}
      <div class="actions">
        ${button('package-reload', phrase('link.inspect_state'), { symbol: 'rotate' })}
        ${button('reboot-review', phrase('packages.reboot'), { disabled: !!denied })}
      </div>
      ${accessNote(denied)}
    </div>`,
  );
}

function componentAction(data, p) {
  if (needsRepair(data)) return html`<span class="warn">${phrase('packages.verify_dpkg')}</span>`;
  const next = (data.updates || []).find((change) => change.id === p.id);
  if (!p.current)
    return button('install-preview', phrase('action.check'), {
      id: p.name,
      title: phrase('packages.review_install', { name: p.name }),
      disabled: !p.trusted || p.held || !!data.pending,
    });
  if (!next) return html`<span class="good">${phrase('packages.present')}</span>`;
  return button('component-upgrade', phrase('packages.upgrade'), {
    id: next.id,
    title: phrase('packages.review_upgrade', { name: p.name }),
    disabled: !next.trusted || next.held || !!data.pending,
  });
}
on('component-upgrade', (id) => review('upgrade', { packages: [id] }));
function installOptions(data) {
  return card(
    phrase('packages.install_component'),
    html`<div class="col">
      <small>${phrase('packages.from_sources')}</small>
      ${
        data.choices.length
          ? data.choices.map(
              (p) =>
                html`<div class="grant-row">
                  <div class="spread wrap">
                    <b>${labels[p.name] || p.name}</b>
                    ${componentAction(data, p)}
                  </div>
                  <small class="break"
                    >${p.name} ·
                    ${p.current && p.current !== p.version ? versions(p) : p.current || p.version} ·
                    ${p.source}</small
                  >
                  ${p.held ? html`<small class="warn">${phrase('packages.held_here')}</small>` : ''}
                  ${p.trusted || p.current ? '' : html`<span class="warn">${phrase('packages.source_unknown')}</span>`}
                </div>`,
            )
          : empty(phrase('packages.no_candidates'))
      }
    </div>`,
  );
}

function upgradeList(data) {
  const updates = data.updates
    .slice()
    .sort((a, b) => Number(b.security) - Number(a.security) || compareLabels(a.name, b.name));
  if (needsRepair(data))
    return card(
      phrase('packages.remaining'),
      html`<div class="col">
        <small>${phrase('packages.complete_first', { count: updates.length })}</small>
        <div class="os-picks">
          ${updates.map((p) => html`<div class="grant-row">${name(p)}${p.current !== p.version ? html`<b class="warn">${phrase('packages.not_updated')}</b>` : ''}</div>`)}
        </div>
      </div>`,
    );
  return card(
    phrase('packages.installed_updates'),
    updates.length
      ? form(
          'os-preview',
          html`
            <div class="actions">
              ${button('os-select', phrase('packages.security_fixes'), { id: 'security' })}
              ${button('os-select', phrase('packages.all'), { id: 'all' })}
              ${button('os-select', phrase('packages.clear'), { id: 'clear' })}
            </div>
            <p>
              ${phrase('packages.summary', { count: updates.length, security: updates.filter((p) => p.security).length, held: updates.filter((p) => p.held).length })}
            </p>
            ${field('q', phrase('packages.search'), '', { type: 'search', placeholder: phrase('packages.name') })}
            <div class="os-picks">
              ${updates.map(
                (p) =>
                  html`<label class="list-row" data-package-name="${p.name}">
                    <input
                      type="checkbox"
                      name="packages"
                      value="${p.id}"
                      data-important="${p.security ? 'yes' : 'no'}"
                      ${p.held || !p.trusted ? 'disabled' : ''}
                    />
                    ${name(p)}
                  </label>`,
              )}
            </div>
            <span data-count role="status">${phrase('packages.selection', { count: 0 })}</span>
            ${select(
              'when',
              phrase('batch.when'),
              [
                ['now', phrase('batch.now')],
                ['later', phrase('batch.later')],
              ],
              'now',
              'os-window',
            )}
            <div data-window class="grid2" hidden>
              ${field('at', phrase('care.start'), '', { type: 'datetime-local' })}
              ${select(
                'minutes',
                phrase('packages.window_size'),
                [
                  [30, phrase('care.half_hour')],
                  [60, phrase('log.hour')],
                  [120, phrase('care.two_hours')],
                  [240, phrase('care.four_hours')],
                ],
                60,
              )}
            </div>
            <small>${phrase('packages.window_help')}</small>
          `,
          data.pending ? '' : phrase('unit.review'),
        )
      : empty(
          data.indexed === false
            ? phrase('packages.unavailable')
            : data.activity?.state === 'failed' || failures.has(state.node)
              ? phrase('packages.old_index')
              : data.refreshed
                ? phrase('packages.up_to_date')
                : phrase('packages.local_empty'),
        ),
  );
}

export async function systemPackages(signal, install = false) {
  const node = state.node;
  if (active.has(node)) return pendingView(active.get(node).action, true);
  const back = install ? 'components' : 'updates';
  const limit = accessIssue('packages');
  const actions = html`<div class="actions">
    ${button('go', install ? phrase('packages.components') : phrase('inbox.updates'), { id: back })}
    ${button('package-sync', phrase('packages.sync'), { symbol: 'rotate', disabled: !!limit })}
    ${accessNote(limit)}
  </div>`;
  let data;
  try {
    data = await call('package-list', {}, signal);
  } catch (e) {
    if (signal.aborted) throw e;
    return {
      view: card(
        phrase('packages.system', { server: target() }),
        html`<p role="alert">${errorText(e)}</p>
          ${actions}`,
      ),
    };
  }
  if (data.busy) return pendingView(data.activity?.action, false);
  if (!data.available)
    return {
      view: card(
        phrase('jobs.packages'),
        html`<p>${displayFields(data, 'reason').reason}</p>
          ${button('go', phrase('packages.back'), { id: back })}`,
      ),
    };
  return {
    view: html`<div class="col">
      <div class="spread wrap"><b>${target()} · ${data.manager.toUpperCase()}</b>${actions}</div>
      <div data-package-outcome>${outcome(data)}</div>
      ${packageStatus(data)}
      <div class="split setup">
        ${install ? installOptions(data) : upgradeList(data)}
        <div class="col">
          ${systemCard(data.system, data.pending, data.window_result, data.refreshed)}
          <small>${phrase('packages.sources_help')}</small>
        </div>
      </div>
    </div>`,
    mount() {
      const f = $('[data-form=os-preview]');
      if (f) {
        f.oninput = () => {
          const term = searchKey(f.elements.q.value.trim());
          for (const row of f.querySelectorAll('[data-package-name]'))
            row.hidden = !searchKey(row.dataset.packageName).includes(term);
          setText(
            f.querySelector('[data-count]'),
            phrase('packages.selection', {
              count: f.querySelectorAll('input[name=packages]:checked').length,
            }),
          );
        };
      }
    },
  };
}
on('package-reload', (_, b) => {
  failures.delete(state.node);
  if (!reboots.get(state.node)?.checking) reboots.delete(state.node);
  b.disabled = true;
  const status = $('[data-package-outcome]');
  paint(status, waiting('package-reload'));
  refresh();
});
on('os-updates', () => go('updates', 'system'));
on('os-install', () => go('components', 'install'));
on('package-sync', (_, b) => {
  const node = state.node;
  return confirmAction(
    phrase('packages.sync_title'),
    phrase('packages.refresh_effect', { server: target() }),
    phrase('packages.check_sources'),
    async () => {
      if (!b.isConnected || node !== state.node) throw new MessageError(phrase('packages.changed'));
      await runPackage(node, 'package-refresh', {});
    },
    'primary',
  );
});
on('os-select', (kind, b) => {
  const candidates = b.form.querySelectorAll('[name=packages]:not(:disabled)');
  let count = 0;
  for (const p of candidates) {
    const select = kind === 'all' || (kind === 'security' && p.dataset.important === 'yes');
    if (select) count++;
    p.checked = select && count <= 256;
  }
  b.form.oninput();
  if (count > 256) toast(phrase('packages.first_part'));
});
onChange('os-window', (value, el) => {
  el.form.querySelector('[data-window]').hidden = value === 'now';
});
on('install-preview', (component) => review('install', { component }));
onForm('os-preview', async (d, f) => {
  const packages = new FormData(f).getAll('packages');
  if (!packages.length || packages.length > 256) throw new MessageError(phrase('packages.select'));
  const request = { packages };
  if (d.when === 'later') {
    const start = Math.floor(Date.parse(d.at) / 1000);
    if (
      !Number.isFinite(start) ||
      start < Math.floor(Date.now() / 1000) + 60 ||
      start > Date.now() / 1000 + 7 * 86400
    )
      throw new MessageError(phrase('packages.time'));
    Object.assign(request, { start, end: start + Number(d.minutes) * 60 });
  }
  await review('upgrade', request);
});

const packageActions = new WeakMap();
on('os-back', (_, b) => packageActions.get(b)?.());
on('os-retry-index', (_, b) => packageActions.get(b)?.());
export async function review(mode, request, inline = null, warning = '') {
  const node = inline?.node || state.node;
  const configure = mode === 'configure';
  const permission = () =>
    accessIssue(configure ? 'dpkg-recovery' : 'packages', { node: accessNode(node) });
  const started = session,
    login = state.owner,
    member = state.member;
  const valid = () =>
    signedIn() &&
    session === started &&
    (inline ? inline.valid() : node === state.node) &&
    (!configure || (owner() && !inline && state.owner === login && state.member === member));
  if (!valid()) throw new MessageError(phrase('packages.owner'));
  const status = warning ? html`<p class="warn" role="alert">${warning}</p>` : '';
  dialog(
    phrase('packages.review'),
    html`${status}
      <div id="os-wait" role="status">${phrase('packages.checking_deps')}</div>`,
  );
  const marker = $('#os-wait');
  const footer = (canApply, offerIndex = false) =>
    html`<div class="actions">
      ${inline?.back ? button('os-back', phrase('action.back')) : button('close', canApply ? phrase('action.cancel') : phrase('action.close'))}
      ${offerIndex && inline?.back && mode === 'install' && !permission() ? button('os-retry-index', phrase('packages.sync'), { symbol: 'rotate' }) : ''}
    </div>`;
  function actions(holder) {
    const back = holder.querySelector('[data-action=os-back]');
    const index = holder.querySelector('[data-action=os-retry-index]');
    if (back) packageActions.set(back, () => valid() && inline.back());
    if (index)
      packageActions.set(index, () =>
        confirmAction(
          phrase('packages.sync_title'),
          phrase('packages.retry_effect', {
            server: nodeName(state.nodes.find((n) => n.id === node) || { id: node }),
          }),
          phrase('services.reload'),
          async () => {
            if (!valid()) throw new MessageError(phrase('disk.recheck'));
            dialog(
              phrase('packages.review'),
              html`<div id="os-index-progress">${waiting('package-refresh')}</div>`,
            );
            const progress = $('#os-index-progress');
            try {
              const answer = await confirmedMutation(node, 'package-refresh', {});
              if (!progress.closest('#modal[open]') || !valid()) return;
              if (!answer) {
                setText(progress, awaitingOwner);
                return;
              }
              const notice = writeWarning(answer);
              return review(
                mode,
                request,
                inline,
                notice && joinText(phrase('packages.refresh_done'), ' ', notice),
              );
            } catch (e) {
              if (!progress.closest('#modal[open]') || !valid()) return;
              paint(
                progress,
                html`<p role="alert">${errorText(e)}</p>
                  ${footer(false, refused(e))}`,
              );
              actions(progress);
            }
          },
          'primary',
        ),
      );
  }
  const op = 'package-' + mode;
  let r;
  try {
    r = await call(op + '-plan', request, undefined, node);
  } catch (e) {
    if (marker.closest('#modal[open]') && valid()) {
      dialog(
        phrase('packages.no_plan'),
        html`${status}
          <p role="alert">${errorText(e)}</p>
          ${footer(false, true)}`,
      );
      actions($('#modal'));
    }
    return;
  }
  if (!marker.closest('#modal[open]')) return;
  if (!valid()) {
    setText(marker, phrase('packages.changed_mode'));
    return;
  }
  const later = !!request.start;
  const blockedBy = permission();
  const canApply = !blockedBy && r.changes.length > 0 && r.blocked.length === 0;
  const text = configure
    ? phrase('packages.configure')
    : later
      ? phrase('care.schedule')
      : mode === 'install'
        ? phrase('action.install')
        : phrase('action.update');
  const groups = [
    [configure ? phrase('packages.triggers') : phrase('packages.selected'), false],
    [phrase('navigation.dependencies'), true],
  ];
  dialog(
    phrase('packages.plan', {
      server: nodeName(state.nodes.find((n) => n.id === node) || { id: node }),
    }),
    html`<div class="col os-plan">
      ${status} ${r.changes.length ? accessNote(blockedBy, { open: true, refresh: !inline }) : ''}
      ${r.blocked.map((issue, index) => html`<p class="warn" role="alert">${packageWarning(r, issue, index)}</p>`)}
      ${mode === 'install' && request.component === 'fail2ban' ? html`<p class="gold" role="status">${phrase('packages.ssh_warning')}</p>` : ''}
      ${configure && r.changes.length ? html`<p>${phrase('packages.dpkg_warning')}</p>` : ''}
      ${!r.changes.length && !r.blocked.length ? html`<p>${configure ? phrase('packages.configured_all') : phrase('packages.current')}</p>` : ''}
      ${groups.map(([label, dependency]) => {
        const list = r.changes.filter((c) => Boolean(c.dependency) === dependency);
        return list.length
          ? html`<details ${list.length < 6 ? 'open' : ''}>
              <summary>${label} · ${number(list.length, 0)}</summary>
              ${list.map(
                (p) =>
                  html`<div class="grant-row break">
                    ${
                      configure
                        ? html`<b>${p.id}</b> · ${p.version} · ${packageState[p.state]}
                            <small class="${p.matches_plan ? '' : 'warn'}"
                              >${p.matches_plan === true ? phrase('packages.matches') : p.matches_plan === false ? phrase('packages.outside') : phrase('packages.no_prior')}</small
                            >`
                        : name(p)
                    }
                  </div>`,
              )}
            </details>`
          : '';
      })}
      ${
        r.changes.length
          ? facts([
              [phrase('packages.download'), bytes(r.download)],
              [phrase('packages.additional'), bytes(r.space)],
              [
                phrase('packages.affected'),
                r.services.length ? listText(r.services) : phrase('packages.no_links'),
              ],
              [phrase('jobs.window'), joinText(stamp(r.start), ' — ', stamp(r.end))],
              [phrase('packages.current_kernel'), r.system.kernel],
            ])
          : ''
      }
      ${
        canApply
          ? form(
              'os-approve',
              html` <small>${phrase('packages.restart_warning')}</small>
                ${configure ? toggle('impact', phrase('packages.configure_consent'), false) : r.possible_reboot ? toggle('impact', phrase('packages.reboot_consent'), false) : ''}
                <span role="status"></span>`,
              text,
            )
          : ''
      }
      ${footer(canApply, !!r.blocked.length)}
    </div>`,
  );
  actions($('#modal'));
  if (canApply) plans.set($('[data-form=os-approve]'), { node, r, op, request, inline, valid });
}
onForm('os-approve', async (d, f) => {
  const scope = plans.get(f);
  if (!scope) throw new MessageError(phrase('packages.recalculate'));
  const { node, r, op, request, inline, valid } = scope;
  if (!valid() || !f.isConnected) throw new MessageError(phrase('packages.recheck'));
  if (op === 'package-configure' && !d.impact)
    throw new MessageError(phrase('packages.confirm_review'));
  if (r.possible_reboot && !d.impact) throw new MessageError(phrase('packages.confirm_reboot'));
  const payload = {
    ...request,
    start: r.start,
    end: r.end,
    plan: r.plan,
    transaction: r.transaction,
    confirm: true,
    impact: !!d.impact,
  };
  if (inline) return inline.apply(op, payload, valid);
  const reply = await runPackage(node, op, payload);
  if (!reply || !valid()) return;
  toast(writeWarning(reply, confirmation(op, reply)));
});
on('package-cancel', (id, source) => {
  const node = state.node;
  const started = session;
  const current = () => started === session && signedIn() && source.isConnected && inPackages(node);
  return confirmAction(
    phrase('packages.cancel_title'),
    phrase('packages.cancel_effect', { server: target() }),
    phrase('packages.cancel'),
    async () => {
      if (!current()) throw new MessageError(phrase('packages.recheck_window'));
      try {
        const result = await confirmedMutation(node, 'package-cancel', { id, confirm: true });
        if (!current()) return;
        if (!result) toast(awaitingOwner);
        else if (writeWarning(result))
          toast(writeWarning(result, confirmation('package-cancel', result)));
      } catch (error) {
        if (!current()) return;
        if (refused(error)) throw error;
        toast(phrase('packages.not_cancelled'));
      }
      backgroundRefresh();
    },
  );
});
function startupSummary(report) {
  if (!report?.items?.length || !report.items.some((row) => row.verdict))
    return html`<small class="warn">${phrase('packages.boot_missing')}</small>`;
  const labels = {
    enabled: phrase('packages.boot_on'),
    manual: phrase('packages.boot_unknown'),
    conditional: phrase('packages.boot_failure'),
    activation: phrase('packages.on_demand'),
    unknown: phrase('jobs.review'),
  };
  const states = {
    active: phrase('packages.active'),
    running: phrase('packages.running'),
    exited: phrase('packages.exited'),
    inactive: phrase('packages.stopped'),
    failed: phrase('packages.error'),
    paused: phrase('packages.paused'),
    restarting: phrase('docker.problem_restart'),
  };
  const items = report.items;
  const uncertain = items.filter((s) => s.verdict !== 'enabled');
  const incomplete =
    report.partial || !report.sources?.systemd?.complete || !report.sources?.docker?.complete;
  return html`<details class="boot-plan">
    <summary>
      ${phrase('packages.boot_list')}
      ${uncertain.length ? phrase('packages.uncertain', { count: uncertain.length }) : incomplete ? phrase('packages.partial_data') : phrase('packages.no_exceptions')}
    </summary>
    <div class="col">
      ${incomplete ? html`<small class="warn">${phrase('packages.partial')}</small>` : ''}
      <small>${phrase('packages.startup_scope')}</small>
      ${report.sources?.docker?.at ? html`<small>${phrase('packages.boot_at', { time: stamp(report.sources.docker.at) })}</small>` : ''}
      ${toggle('boot_filter', phrase('packages.uncertain_only'), true, 'boot-filter')}
      <div class="col tight boot-rows">
        ${items.map(
          (s) =>
            html`<div
              class="list-row wrap"
              data-startup="${s.verdict}"
              ${s.verdict === 'enabled' ? 'hidden' : ''}
            >
              <div class="grow break">
                <b>${s.name} · ${labels[s.verdict] || phrase('jobs.review')}</b>
                <small
                  >${phrase('packages.now')}
                  ${states[s.current] || s.current || phrase('unit.no_data')}</small
                ><small>${s.mechanism}</small>
              </div>
              ${button('startup-service', phrase('packages.details'), { id: JSON.stringify([s.id, s.container]) })}
            </div>`,
        )}
      </div>
    </div>
  </details>`;
}
onChange('boot-filter', (_, el) => {
  for (const r of el.form.querySelectorAll('[data-startup]'))
    r.hidden = el.checked && r.dataset.startup === 'enabled';
});
on('startup-service', (raw) => {
  const [id, hash] = JSON.parse(raw);
  close();
  go('workload', id, hash || '');
});
on('reboot-review', async (_, source) => {
  const node = state.node;
  const started = session;
  const current = () => started === session && signedIn() && source.isConnected && inPackages(node);
  let system;
  try {
    system = await call('system-boot');
  } catch (error) {
    if (current() && !$('#modal').open) throw error;
    return;
  }
  if (!current() || $('#modal').open) return;
  if (
    system.pending ||
    system.restart?.state === 'pending' ||
    reboots.get(node)?.boot === system.boot
  ) {
    refresh();
    return toast(phrase('packages.status_first'));
  }
  const visibleNode = state.nodes.find((n) => n.id === node);
  const report =
    visibleNode?.snapshot?.discovery || state.snapshot?.discovery
      ? await call('services', { boot: true }, undefined, node).catch(() => null)
      : null;
  if (!current() || $('#modal').open) return;
  dialog(
    phrase('packages.reboot_title'),
    form(
      'reboot-approve',
      html`
        <p>${phrase('packages.reboot_effect', { server: target() })}</p>
        <p>${phrase('packages.after_boot')}</p>
        ${startupSummary(report)}
        ${field('host', phrase('packages.hostname', { name: system.hostname }), '', { required: true, autocomplete: 'off' })}
        ${toggle('confirm', phrase('packages.accept_downtime'), false)}
      `,
      phrase('packages.reboot_request'),
    ),
  );
  plans.set($('[data-form=reboot-approve]'), { node, system, current });
});
onForm('reboot-approve', async (d, f) => {
  const { node, system, current } = plans.get(f);
  if (!d.confirm || !current() || d.host !== system.hostname)
    throw new MessageError(phrase('packages.check_name'));
  if (reboots.get(node)?.boot === system.boot)
    throw new MessageError(phrase('packages.check_state'));
  const request = { boot: system.boot, checking: true };
  reboots.set(node, request);
  try {
    const reply = await confirmedMutation(node, 'server-reboot', {
      boot: system.boot,
      confirmation: d.host,
      confirm: true,
    });
    if (reboots.get(node) !== request) return;
    if (!reply) {
      reboots.delete(node);
      if (f.isConnected) close();
      if (current()) toast(awaitingOwner);
      return;
    }
    request.message = writeWarning(reply);
    if (current())
      toast(separateText([phrase('packages.requested'), request.message].filter(Boolean), ' '));
  } catch (error) {
    if (reboots.get(node) !== request) return;
    if (refused(error)) {
      reboots.delete(node);
      if (!current()) return;
      throw error;
    }
    // The reply may have been lost after systemd accepted the request.
    // Only read the original node. Never submit another reboot to reconcile.
    if (f.isConnected) close();
    request.message = phrase('packages.reboot_unknown');
    if (current()) toast(request.message);
    const observed = await call('system-boot', {}, undefined, node).catch(() => null);
    if (observed?.boot && observed.boot !== system.boot)
      request.message = phrase('packages.reboot_done');
    else if (observed?.restart?.state === 'pending' && observed.restart.boot === system.boot)
      request.message = phrase('packages.reboot_wait');
  }
  if (reboots.get(node) !== request) return;
  request.checking = false;
  if (f.isConnected) close();
  if (current()) backgroundRefresh();
});
