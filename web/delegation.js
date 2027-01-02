import {
  clientButton,
  showClientSecret,
  expireApproval,
  watchClientIssue,
} from './client-access.js';
import { updateDestination, reviewContext, placementHead, legacySshLine } from './legacy.js';
import {
  phrase,
  Phrase,
  setLabel,
  eventCaption,
  displayFields,
  MessageError,
  errorText,
  setText,
  joinText,
  separateText,
} from './language.js';
import { listText, percentage, dateTime } from './format.js';
import { reviewText } from './launch-text.js';
import { instanceState } from './instance-state.js';
import { shortReference as abbreviate, reference } from './components.js';
import { profileButton } from './ssh-identity.js';
import { configureAlerts, watchSummary } from './ssh-alerts.js';
import { projectJournal } from './logs.js';
import { operationCaption } from './operation-center.js';
import { reviewDependencyBranch } from './dependency-branch.js';
import { detailChart, draw } from './charts.js';
import {
  $,
  html,
  paint,
  select,
  field,
  form,
  toggle,
  card,
  dialog,
  close,
  on,
  onChange,
  onForm,
  button,
  primary,
  icon,
  iconButton,
  stamp,
  shownStamp,
  facts,
  confirmAction,
  toast,
  empty,
  bytes,
} from './components.js';
import { state, panel, call, mutate, refresh, go, clearSession, signedIn } from './client.js';
import { stopMessage } from './infrastructure.js';
import { nodeName } from './targets.js';
import { confirmation, writeWarning } from './packages.js';

import {
  roles,
  zones,
  rights,
  modes,
  title,
  effective,
  groupRows,
  reviewTeam,
  checkAccess,
} from './team.js';
import { allowed, assignments, matches, logAllowed } from './member-access.js';
import { workflowAreas } from './workflow-access.js';
export const isRestricted = () => !!state.member && state.access?.role !== 'owner';
export const roleLabel = () =>
  state.access?.groups?.length && state.access.role !== 'groups'
    ? phrase('account.personal_groups')
    : roles[state.access?.role] || roles.owner;

export function teamEntry() {
  if (!state.accessVersion || isRestricted()) return '';
  return card(
    phrase('delegation.team'),
    html`<div class="col">
      <small>${phrase('delegation.team_hint')}</small>
      <div class="actions">
        ${button('members', phrase('delegation.members'), { symbol: 'people' })}${!state.member ? button('manage-api', phrase('navigation.keys'), { symbol: 'lock' }) : ''}
      </div>
    </div>`,
  );
}

export function automationEntry() {
  if (!state.accessVersion || state.member) return '';
  return html`<div class="card pad spread wrap">
    <div>
      <h2>${phrase('delegation.api')}</h2>
      <small>${phrase('delegation.clients')}</small>
    </div>
    ${button('manage-api', phrase('delegation.setup'), { symbol: 'lock' })}
  </div>`;
}

const contexts = new WeakMap();
const context = () => contexts.get($('#delegation'));
// A later login can have the same account name and server. Invalidate
// pending grants synchronously with the session, before any status fetch.
let grantSession = 0;
window.addEventListener('session-ended', () => grantSession++);
function grantWindow(source) {
  const session = grantSession,
    owner = state.owner,
    member = state.member;
  return () =>
    signedIn() &&
    grantSession === session &&
    owner === state.owner &&
    member === state.member &&
    source?.isConnected &&
    !!source.closest('#modal[open]');
}
// Keep the displayed header and the copyable example identical.
const exampleHeader = 'Authorization: Bearer <API_KEY>';
const labelFor = (row) =>
  row.role
    ? row.pending
      ? phrase(
          row.invite_until > Date.now() / 1000 ? 'delegation.waiting' : 'delegation.needs_code',
          { role: roles[row.role] || row.role },
        )
      : roles[row.role] || row.role
    : row.expired
      ? phrase('inbox.expired')
      : row.expires
        ? phrase('jail.until', { time: stamp(row.expires) })
        : phrase('ssh_key.forever');

async function directory(type) {
  const api = type === 'api-keys';
  const session = grantSession,
    identity = state.owner,
    current = state.node;
  const [result, definitions] = await Promise.all([
    panel(type, { action: 'list' }),
    api ? null : panel('operations'),
  ]);
  if (!signedIn() || session !== grantSession || state.owner !== identity || current !== state.node)
    return;
  const list = api ? result.keys : result.members;
  const groups = result.groups || [];
  const rows = list.map(
    (row, i) =>
      html`<article class="grant-row">
        <div class="spread wrap">
          <b class="break">${row.name}</b><small>${labelFor(row)}</small>
        </div>
        <small class="break"
          >${row.role === 'owner' ? phrase('delegation.owner') : listText(row.policy.targets.map((t) => separateText([title(t.node), t.project, t.instance].filter(Boolean), ' / ')))}</small
        >
        ${api ? html`<small>${row.diagnostic ? joinText(phrase('delegation.diagnostic'), ' · ') : ''}${phrase('audit.version')} ${row.version} · ${separateText(row.policy.zones.map((z) => zones[z] || z))}</small>` : effective(row, groups)}
        ${
          state.member === row.id || (!api && state.member && row.role === 'owner')
            ? ''
            : html`<div class="actions">
                ${button('grant-edit', phrase('action.edit'), { id: i })}
                ${api ? button('grant-rotate', phrase('delegation.rotate'), { id: i }) : row.pending ? button('grant-rotate', row.invite_until ? phrase('delegation.new_code') : phrase('delegation.code'), { id: i }) : ''}
                ${button('grant-revoke', api ? phrase('clients.revoke') : phrase('team.delete_member'), { id: i, kind: 'danger' })}
              </div>`
        }
      </article>`,
  );
  dialog(
    api ? phrase('delegation.api') : phrase('delegation.members'),
    html`<div id="delegation" class="col">
      ${
        api
          ? html` <div class="grant-row">
              <b>${phrase('delegation.connect')}</b>
              <small>${phrase('delegation.mcp')}</small>
              <code class="break">${location.origin}/api/v1/mcp</code>
              <details>
                <summary>${phrase('delegation.direct')}</summary>
                <p>${phrase('delegation.header')} <code>${exampleHeader}</code></p>
                <code class="break">GET /api/v1/openapi.json</code><br />
                <code class="break">GET /api/v1/control/capabilities</code>
                <p>${phrase('delegation.request_id', { field: 'request_id' })}</p>
              </details>
            </div>`
          : html`<div class="grant-row">
              <b>${result.owner}</b><small>${phrase('delegation.protected')}</small>
            </div>`
      }
      <div class="actions">
        ${api && result.diagnostic_available ? button('grant-diagnostic', phrase('delegation.diagnostic'), { symbol: 'monitor' }) : ''}
        ${primary('grant-new', api ? phrase('delegation.add') : phrase('delegation.invite'), 'plus')}
        ${api ? '' : button('grant-draft', phrase('delegation.draft'))}
        ${api ? '' : button('group-add', phrase('linux.add_group'), { symbol: 'plus' })}
      </div>
      ${
        api
          ? rows.length
            ? rows
            : html`<small>${phrase('clients.no_keys')}</small>`
          : html`<div class="team-directory">
              <section class="col">
                <h3>${phrase('delegation.members_count', { count: rows.length })}</h3>
                ${rows.length ? rows : html`<small>${phrase('delegation.how_to_invite')}</small>`}
              </section>
              <section class="col">${groupRows(groups, list)}</section>
            </div>`
      }
    </div>`,
  );
  contexts.set($('#delegation'), {
    list,
    groups,
    type,
    api,
    ops: (definitions || result).operations,
    components: (definitions || result).components || [],
    defaultExpires: result.default_expires || Math.floor(Date.now() / 1000) + 90 * 86400,
    unlimitedWrites: result.unlimited_writes === true,
  });
}
on('members', () => directory('team'));
on('manage-api', () => directory('api-keys'));
const choices = (key, items, selected) =>
  html`<div class="grant-choices">
    ${items.map(
      ([id, label]) =>
        html`<label>
          <input
            type="checkbox"
            name="${key}"
            value="${id}"
            ${selected.includes(id) ? 'checked' : ''}
          /><span class="break">${label}</span>
        </label>`,
    )}
  </div>`;

const operationTitle = (row) => operationCaption(row) || row.title;

function ruleRow(ops, rule = {}) {
  return html`<div class="grant-row" data-rule>
    ${select(
      'rule_node',
      phrase('common.server'),
      state.nodes.map((n) => [n.id, nodeName(n)]),
      rule.node || state.node,
    )}
    ${select(
      'rule_operation',
      phrase('common.action'),
      ops.map((o) => [
        o.scope + '.' + o.name,
        joinText(zones[o.zone] || o.zone, ' · ', operationTitle(o)),
      ]),
      rule.operation,
    )}
    ${field('rule_target', phrase('delegation.only'), rule.resource, { placeholder: 'shop:prod' })}
    <div class="spread wrap">
      ${select('rule_mode', phrase('delegation.permission'), Object.entries(modes), rule.mode || 'deny')}
      ${button('drop-rule', phrase('batch.remove'))}
    </div>
    <small data-client-read hidden>${phrase('delegation.old_rule')}</small>
  </div>`;
}

function localExpiry(seconds) {
  const date = new Date(seconds * 1000);
  return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}
function editGrant(ctx, row) {
  const { api, ops, groups, group, draft } = ctx;
  const diagnostic = api && (ctx.diagnostic || row?.diagnostic);
  const p = row?.policy?.targets?.length
    ? row.policy
    : diagnostic
      ? { zones: ['applications', 'servers', 'diagnostics'], rights: ['read'], mode: 'deny' }
      : {};
  const selected = p.targets?.length ? p.targets : [{ node: state.node }];
  const mixed =
    !api &&
    selected.some((t) => t.project !== selected[0].project || t.instance !== selected[0].instance);
  const known = [...new Set(ops.map((o) => o.zone))].map((k) => [k, zones[k] || k]);
  const allNodes = state.nodes.map((n) => [
    n.id,
    !n.control ? phrase('delegation.observer', { server: nodeName(n) }) : nodeName(n),
  ]);

  dialog(
    group
      ? row
        ? phrase('delegation.group')
        : phrase('linux.add_group')
      : row
        ? phrase('delegation.edit')
        : api
          ? phrase('delegation.add_api')
          : draft
            ? phrase('delegation.create_member')
            : phrase('delegation.invite'),
    form(
      'access-policy',
      html`
        ${
          diagnostic
            ? html`<div class="col tight" data-diagnostic>
                <b>${phrase('delegation.read_only')}</b>
                <div class="col tight break" data-diagnostic-scope></div>
                <small>${phrase('delegation.scope')}</small>
              </div>`
            : ''
        }
        ${field('name', api ? phrase('identity.name') : group ? phrase('delegation.group_name') : phrase('auth.login_name'), row?.name, { required: true, maxLength: 64, placeholder: api ? phrase('delegation.helper') : group ? phrase('delegation.development') : 'alex' })}
        ${draft ? html`<small>${phrase('delegation.pending_user')}</small>` : ''}
        ${!api && !group ? html`<small>${phrase('delegation.login')}</small>` : ''}
        ${
          api
            ? ''
            : select(
                'role',
                group ? phrase('team.group_rights') : phrase('delegation.role'),
                Object.entries(roles).filter(([id]) =>
                  id === 'owner'
                    ? !group && !state.member
                    : id !== 'groups' || (!group && (groups.length || row?.role === 'groups')),
                ),
                row?.role || 'viewer',
                'grant-role',
              )
        }
        ${
          !api && !group && groups.length
            ? html`<fieldset data-membership>
                <legend>${phrase('delegation.groups')}</legend>
                ${choices(
                  'groups',
                  groups.map((g) => [g.id, g.name]),
                  row?.groups || [],
                )}
                <small>${phrase('delegation.combined')}</small>
                <div data-inherited aria-live="polite"></div>
              </fieldset>`
            : ''
        }
        ${mixed ? html`<small>${phrase('delegation.mixed')}</small>` : ''}
        <div class="col" data-scoped>
          <fieldset>
            <legend>${phrase('delegation.where')}</legend>
            ${choices(
              'nodes',
              allNodes,
              selected.map((t) => t.node),
            )}
            <small
              >${diagnostic ? phrase('delegation.project') : phrase('delegation.all_servers')}</small
            >
            <div class="grid2">
              ${field('project', phrase('navigation.project'), diagnostic ? [...new Set(selected.map((t) => t.project))].join(', ') : selected[0]?.project, { placeholder: diagnostic ? 'shop' : phrase('audit.all_projects'), required: diagnostic })}
              ${field('instance', phrase('common.instance'), selected[0]?.instance, { placeholder: phrase('delegation.instances') })}
            </div>
          </fieldset>
          ${
            diagnostic
              ? html`<div class="col tight" data-diagnostic>
                  ${toggle('diagnostic_logs', phrase('delegation.logs'), p.operations?.includes('node.service-log-read'))}
                  <small>${phrase('delegation.sensitive')}</small>
                  <div>${button('diagnostic-advanced', phrase('delegation.details'))}</div>
                </div>`
              : ''
          }
          <div class="col" data-advanced ${diagnostic ? 'hidden' : ''}>
            <fieldset>
              <legend>${phrase('delegation.zones')}</legend>
              <div class="actions">
                ${button('grant-zones', phrase('delegation.all'))}${button('grant-none', phrase('delegation.clear'))}
              </div>
              ${choices('zones', known, p.zones || ['applications'])}
            </fieldset>
            ${
              ctx.components.length
                ? html`<fieldset data-package-grant hidden>
                    <legend>${phrase('delegation.packages')}</legend>
                    <small>${phrase('delegation.packages_hint')}</small>
                    <div class="actions">
                      ${button('grant-packages', phrase('delegation.all_packages'))}${button('grant-no-packages', phrase('delegation.clear'))}
                    </div>
                    ${choices(
                      'packages',
                      ctx.components.map((name) => [name, name]),
                      p.packages || [],
                    )}
                  </fieldset>`
                : ''
            }
            <fieldset data-writes>
              <legend>${phrase('delegation.actions')}</legend>
              ${choices('rights', Object.entries(rights), p.rights || ['read'])}
              ${select('mode', phrase('delegation.mode'), Object.entries(modes), p.mode || 'ask')}
              ${button('grant-full', phrase('delegation.full'), { symbol: 'lock' })}
              <small>${phrase('delegation.full_scope')}</small>
            </fieldset>
            <small data-viewer>${phrase('delegation.viewer')}</small>
            <details data-limits ${p.rules?.length || p.templates?.length ? 'open' : ''}>
              <summary>${phrase('delegation.rules')}</summary>
              ${field('template_ids', phrase('delegation.templates'), p.templates?.join(', '), { placeholder: 'uptime-kuma, n8n' })}
              <small>${phrase('delegation.template_limits')}</small>
              <div data-rules>${p.rules?.map((r) => ruleRow(ops, r))}</div>
              ${button('add-rule', phrase('delegation.rule'), { symbol: 'plus' })}
            </details>
          </div>
          ${
            api
              ? html`
                  ${field('expires', phrase('delegation.expires'), row?.expires === 0 ? '' : localExpiry(row?.expires || ctx.defaultExpires), { type: 'datetime-local' })}
                  <small data-expiry></small>
                  ${row ? html`<div data-new-operations hidden></div>` : ''}
                  ${toggle('full_spec', phrase('delegation.schema'), p.full_spec)}
                  <small>${phrase('delegation.schema_limit')}</small>
                `
              : ''
          }
          ${diagnostic ? html`<div data-diagnostic>${button('diagnostic-examples', phrase('delegation.examples'))}</div>` : ''}
          <div class="grant-review" role="status" data-review></div>
        </div>
        ${
          api
            ? ''
            : html`<div data-ownership hidden>
                ${toggle('confirm_owner', phrase('delegation.manage'), false)}
                <small>${phrase('delegation.owner_scope')}</small>
              </div>`
        }
      `,
      row
        ? api
          ? phrase('delegation.save')
          : phrase('unit.review')
        : group
          ? phrase('linux.add_group')
          : draft
            ? phrase('delegation.create_member')
            : api
              ? phrase('delegation.add')
              : phrase('delegation.invitation'),
    ),
  );
  const f = $('[data-form=access-policy]');
  contexts.set(f, { ...ctx, row, mixed, diagnostic, initial: policyFields(f) });
  f.oninput = () => summarize(f);
  summarize(f);
  if (api && row) contexts.get(f).original = new FormData(f);
  f.elements.name.focus();
}
const policyFields = (f) =>
  JSON.stringify([...new FormData(f)].filter(([k]) => !['name', 'groups'].includes(k)));
function summarize(f) {
  const data = new FormData(f);
  const role = data.get('role');
  const viewer = role === 'viewer';
  const ctx = contexts.get(f);
  if (ctx.diagnostic) {
    if (ctx.review === policyFields(f)) return;
    ctx.review = null;
    f.elements.expires.required = true;
    const servers = data.getAll('nodes').map(title);
    const project = String(data.get('project')).trim();
    const instance = String(data.get('instance')).trim();
    const until = f.elements.expires.value;
    paint(
      f.querySelector('[data-diagnostic-scope]'),
      html`
        <span
          >${servers.length ? listText(servers) : phrase('delegation.choose_server')} ·
          ${project || phrase('delegation.choose_project')}${instance ? ' / ' + instance : ''}</span
        >
        <span
          >${until ? phrase('jail.until', { time: dateTime(new Date(until).getTime() / 1000, { dateStyle: 'medium', timeStyle: 'short' }) }) : phrase('delegation.choose_expiry')}
          ·
          ${data.has('diagnostic_logs') ? phrase('delegation.want_logs') : phrase('delegation.no_logs')}</span
        >
        <small>${phrase('delegation.read')}</small>
      `,
    );
    setText(f.querySelector('[data-expiry]'), phrase('delegation.expiration'));
    setText(f.querySelector('[data-review]'), phrase('delegation.check_first'));
    f.querySelector('[type=submit]').disabled = true;
    return;
  }
  f.querySelector('[data-scoped]').hidden = role === 'owner' || role === 'groups' || ctx.mixed;
  const membership = f.querySelector('[data-membership]');
  if (membership) {
    membership.hidden = role === 'owner';
    const ids = data.getAll('groups');
    paint(
      membership.querySelector('[data-inherited]'),
      html`${ids.length ? effective({ groups: ids, role: 'groups' }, ctx.groups, true) : role === 'groups' ? phrase('delegation.empty') : ''}`,
    );
  }
  const ownership = f.querySelector('[data-ownership]');
  if (ownership) ownership.hidden = role !== 'owner';
  f.querySelector('[data-writes]').hidden = viewer;
  f.querySelector('[data-viewer]').hidden = !viewer;
  for (const select of f.querySelectorAll('[name=rule_operation]')) {
    const box = select.closest('[data-rule]');
    const read = ['node.client-list', 'node.client-plan'].includes(select.value);
    const mode = box.querySelector('[name=rule_mode]');
    const approval = mode.querySelector('option[value=ask]');
    if (read && mode.value === 'ask') mode.value = 'deny';
    approval.hidden = approval.disabled = read;
    box.querySelector('[data-client-read]').hidden = !read;
    if (select.dataset.role === role) continue;
    select.dataset.role = role || '';
    for (const [i, option] of Array.from(select.options).entries()) {
      option.hidden = option.disabled = viewer && ctx.ops[i].right !== 'read';
    }
    select.closest('[data-rule]').hidden = !!select.selectedOptions[0]?.disabled;
  }
  const zonesChosen = data.getAll('zones');
  const actions = viewer ? ['read'] : data.getAll('rights');
  if (ctx.api) {
    if (ctx.row) {
      // Old keys keep their issued set. Endpoints added to existing zones
      // require a separate, named opt-in.
      const previous = ctx.row.policy;
      const offered = ctx.ops.filter(
        (op) =>
          previous.zones.includes(op.zone) &&
          previous.rights.includes(op.right) &&
          zonesChosen.includes(op.zone) &&
          actions.includes(op.right) &&
          !previous.operations?.includes(op.scope + '.' + op.name),
      );
      const ids = offered.map((op) => op.scope + '.' + op.name);
      if (JSON.stringify(ctx.additional) !== JSON.stringify(ids)) {
        ctx.additional = ids;
        const box = f.querySelector('[data-new-operations]');
        box.hidden = !ids.length;
        paint(
          box,
          ids.length
            ? html`<div class="grant-review">
                <b>${phrase('delegation.more')}</b>
                <ul>
                  ${offered.map((op) => html`<li class="break">${operationTitle(op)}</li>`)}
                </ul>
                ${toggle('add_operations', phrase('delegation.expand'), false)}
                <small>${phrase('delegation.preserve')}</small>
              </div>`
            : html``,
        );
      }
    }
    const expires = f.elements.expires;
    const required = actions.some((r) => r !== 'read') && !ctx.unlimitedWrites;
    if (required && !expires.required && !expires.value)
      expires.value = localExpiry(ctx.defaultExpires);
    expires.required = required;
    setText(
      f.querySelector('[data-expiry]'),
      required ? phrase('delegation.need_expiry') : phrase('delegation.unlimited'),
    );
  }
  const servers = data.getAll('nodes').map(title);
  const grants = f.querySelector('[data-package-grant]');
  if (grants) grants.hidden = viewer || !zonesChosen.includes('package-install');
  paint(
    f.querySelector('[data-review]'),
    html`<b>${phrase('delegation.summary')}</b>
      <span
        >${servers.length ? listText(servers) : phrase('delegation.no_server')} ·
        ${data.get('project') || phrase('audit.all_projects')} ${data.get('instance')}</span
      >
      <span
        >${phrase('delegation.count', { count: zonesChosen.length, total: f.querySelectorAll('[name=zones]').length })}</span
      >
      <span
        >${actions.length ? listText(actions.map((k) => rights[k] || k)) : phrase('delegation.none')}${actions.some((v) => v !== 'read') ? joinText(' · ', modes[data.get('mode')]) : ''}</span
      > `,
  );
}
on('team-check', (id) => checkAccess(context().list.find((row) => row.id === id)));
on('grant-new', () => editGrant(context()));
on('grant-diagnostic', () => editGrant({ ...context(), diagnostic: true }));
function diagnosticScope(f) {
  const values = new FormData(f);
  const ctx = contexts.get(f);
  const project = String(values.get('project')).trim();
  const instance = String(values.get('instance')).trim();
  const projects = [...new Set(project.split(',').map((p) => p.trim()))];
  const nodes = values.getAll('nodes');
  if (!nodes.length || projects.some((name) => !name))
    throw new MessageError(phrase('delegation.target'));
  const original = ctx.original;
  const unchanged =
    original &&
    ['nodes', 'project', 'instance'].every(
      (k) => JSON.stringify(original.getAll(k)) === JSON.stringify(values.getAll(k)),
    );
  const targets = unchanged
    ? ctx.row.policy.targets
    : nodes.flatMap((node) => projects.map((project) => ({ node, project, instance })));
  return { targets, logs: values.has('diagnostic_logs'), full_spec: values.has('full_spec') };
}
on('diagnostic-advanced', (_, b) => {
  const f = b.form,
    ctx = contexts.get(f);
  for (const zone of f.querySelectorAll('[name=zones]'))
    if (zone.value === 'logs') zone.checked = f.elements.diagnostic_logs.checked;
  ctx.diagnostic = false;
  ctx.advanced = true;
  for (const el of f.querySelectorAll('[data-diagnostic]')) el.hidden = true;
  f.querySelector('[data-advanced]').hidden = false;
  f.querySelector('[type=submit]').disabled = false;
  f.elements.project.required = false;
  summarize(f);
  f.querySelector('[data-review]').insertAdjacentText('beforeend', phrase('delegation.detailed'));
});
on('diagnostic-examples', async (_, b) => {
  const f = b.form,
    ctx = contexts.get(f);
  if (!f.elements.expires.reportValidity()) return;
  const diagnostic = diagnosticScope(f);
  const signature = policyFields(f),
    visible = grantWindow(f);
  const result = await panel('api-keys', {
    action: 'preview-diagnostic',
    diagnostic,
    expires: Math.floor(new Date(f.elements.expires.value).getTime() / 1000),
  });
  if (!visible() || !ctx.diagnostic || signature !== policyFields(f)) return;
  const rows = result.items;
  const ready =
    rows.length === diagnostic.targets.length &&
    rows.every(
      (r) => r.status && r.metrics && r.diagnosis && !r.restart && (!diagnostic.logs || r.logs),
    );
  paint(
    f.querySelector('[data-review]'),
    html` ${rows.map(
        (r) =>
          html`<div class="col tight break">
            <b
              >${separateText([title(r.target.node), r.target.project, r.target.instance].filter(Boolean), ' / ')}</b
            >
            <span
              >${r.status && r.metrics && r.diagnosis ? phrase('delegation.status_ok') : phrase('delegation.no_connection')}</span
            >
            <small
              >${r.logs ? phrase('delegation.service_logs') : diagnostic.logs ? phrase('delegation.logs_denied') : phrase('delegation.logs_off')}</small
            >
          </div>`,
      )}
      <small>${phrase('delegation.limit', { time: stamp(result.expires) })}</small>`,
  );
  ctx.review = ready ? signature : null;
  f.querySelector('[type=submit]').disabled = !ready;
});
on('grant-draft', () => editGrant({ ...context(), draft: true }));
on('group-add', () => editGrant({ ...context(), group: true }));
on('group-change', (id) => editGrant({ ...context(), group: true }, context().groups[id]));
on('group-delete', (id, b) =>
  reviewTeam(context(), { action: 'group-delete', id: context().groups[id].id }, b, directory),
);
on('grant-edit', (id) => editGrant(context(), context().list[id]));
on('grant-zones', (_, b) => {
  for (const el of b.form.querySelectorAll('[name=zones]')) el.checked = true;
  summarize(b.form);
});
on('grant-none', (_, b) => {
  for (const el of b.form.querySelectorAll('[name=zones]')) el.checked = false;
  summarize(b.form);
});
for (const action of ['grant-packages', 'grant-no-packages']) {
  on(action, (_, b) => {
    for (const el of b.form.querySelectorAll('[name=packages]'))
      el.checked = action === 'grant-packages';
    summarize(b.form);
  });
}
on('grant-full', (_, b) => {
  const f = b.form;
  for (const el of f.querySelectorAll('[name=zones],[name=rights],[name=packages]'))
    el.checked = true;
  f.elements.mode.value = 'allow';
  summarize(f);
});
on('add-rule', (_, b) => {
  const { ops } = contexts.get(b.form);
  const form = new FormData(b.form);
  const zones = form.getAll('zones');
  const allowed = form.get('role') === 'viewer' ? ['read'] : form.getAll('rights');
  const op = ops.find((o) => zones.includes(o.zone) && allowed.includes(o.right));
  if (!op) throw new MessageError(phrase('delegation.first'));
  const box = document.createElement('div');
  paint(box, ruleRow(ops, { operation: op.scope + '.' + op.name, node: form.get('nodes') }));
  b.form.querySelector('[data-rules]').append(box.firstElementChild);
  summarize(b.form);
});
on('drop-rule', (_, b) => b.closest('[data-rule]').remove());

function secretResult(type, result, visible) {
  if (!visible()) return;
  const api = type === 'api-keys';
  dialog(
    api ? phrase('delegation.created') : phrase('delegation.ready'),
    html`<div class="col">
      <p>${api ? phrase('delegation.once') : phrase('delegation.share')}</p>
      ${
        api
          ? html`<small
              >${result.key?.expires ? phrase('identity.valid_until', { time: stamp(result.key.expires) }) : phrase('ssh_key.forever')}</small
            >`
          : facts([
              [phrase('address.panel'), location.origin],
              [phrase('auth.login_name'), result.member.name],
            ])
      }
      <label class="field"
        ><span>${api ? phrase('delegation.key') : phrase('auth.invitation_code')}</span
        ><textarea rows="3" readonly id="new-access" spellcheck="false">
${api ? result.token : result.code}</textarea>
      </label>
      <div class="actions">
        ${button('copy-access', api ? phrase('delegation.copy_key') : phrase('action.copy'))}${api ? button('copy-api-example', phrase('delegation.copy_example')) : ''}${primary('close', phrase('release.done'))}
      </div>
    </div>`,
  );
  $('#new-access').select();
}
on('copy-api-example', async () => {
  if (!navigator.clipboard) throw new MessageError(phrase('delegation.no_clipboard'));
  await navigator.clipboard.writeText(location.origin + '/api/v1/mcp\n' + exampleHeader);
  toast(phrase('delegation.example_copied'));
});
on('copy-access', async () => {
  const text = $('#new-access');
  text.select();
  if (!navigator.clipboard) throw new MessageError(phrase('clients.manual_copy'));
  await navigator.clipboard.writeText(text.value);
  toast(phrase('action.copied'));
});
onForm('access-policy', async (d, f) => {
  const ctx = contexts.get(f);
  const { row, api, type, group, draft } = ctx;
  const values = new FormData(f);
  const project = d.project.trim(),
    instance = d.instance.trim();
  if (instance && !project && d.role !== 'owner')
    throw new MessageError(phrase('delegation.need_project'));
  const policy = {
    targets: values.getAll('nodes').map((node) => ({ node, project, instance })),
    zones: values.getAll('zones'),
    rights: values.getAll('rights'),
    mode: d.mode,
    full_spec: !!d.full_spec,
    ...(state.accessVersion >= 4
      ? {
          packages: values.getAll('zones').includes('package-install')
            ? values.getAll('packages')
            : [],
        }
      : {}),
    templates: (d.template_ids || '')
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean),
    rules: [...f.querySelectorAll('[data-rule]:not([hidden])')].map((box) => {
      const val = (k) => box.querySelector('[name=rule_' + k + ']').value.trim();
      return {
        node: val('node'),
        operation: val('operation'),
        resource: val('target'),
        mode: val('mode'),
      };
    }),
  };
  const body = {
    action: group
      ? row
        ? 'group-edit'
        : 'group-create'
      : row
        ? 'edit'
        : api || draft
          ? 'create'
          : 'invite',
    id: row?.id,
    name: d.name.trim(),
    role: d.role,
    confirm_owner: !!d.confirm_owner,
    policy,
    expires: d.expires ? Math.floor(new Date(d.expires).getTime() / 1000) : 0,
  };
  if (!api && !group) {
    body.groups = d.role === 'owner' ? [] : values.getAll('groups');
    body.group_versions = Object.fromEntries(ctx.groups.map((g) => [g.id, g.version]));
  }
  if (row && api) {
    body.version = row.version;
    const changed = (key) =>
      JSON.stringify(ctx.original.getAll(key)) !== JSON.stringify(values.getAll(key));
    if (!changed('expires')) delete body.expires;
    if (d.add_operations) body.add_operations = ctx.additional;
    // Keep unedited restrictions, including mixed targets which a single
    // project input cannot represent.
    const fields = {
      targets: ['nodes', 'project', 'instance'],
      zones: ['zones'],
      rights: ['rights'],
      mode: ['mode'],
      full_spec: ['full_spec'],
      packages: ['packages'],
      templates: ['template_ids'],
      rules: ['rule_node', 'rule_operation', 'rule_target', 'rule_mode'],
    };
    const edits = Object.entries(fields).filter(([, keys]) => keys.some(changed));
    if (edits.length) {
      body.policy = { ...row.policy };
      delete body.policy.operations;
      for (const [key] of edits) body.policy[key] = policy[key];
    } else delete body.policy;
  }
  if (row && !api) {
    if (ctx.mixed && d.role !== row.role) throw new MessageError(phrase('delegation.different'));
    if (ctx.initial === policyFields(f)) delete body.policy;
    return reviewTeam(ctx, body, f, directory);
  }
  if (ctx.diagnostic) {
    if (ctx.review !== policyFields(f)) throw new MessageError(phrase('delegation.check_again'));
    delete body.policy;
    body.diagnostic = diagnosticScope(f);
    delete body.add_operations;
  } else if (ctx.advanced) {
    if (!body.policy) body.policy = policy;
    if (project.includes(',')) body.policy.targets = diagnosticScope(f).targets;
    body.advanced = true;
  }
  const visible = grantWindow(f);
  if (!visible()) return;
  const result = await panel(type, body);
  if (!visible()) return;
  if (row || group || draft) {
    toast(
      group
        ? phrase('delegation.group_created')
        : draft
          ? phrase('delegation.member_created')
          : phrase('delegation.saved'),
    );
    await directory(type);
  } else secretResult(type, result, visible);
});
on('grant-rotate', (id) => {
  const { type, list, api, unlimitedWrites } = context(),
    row = list[id];
  confirmAction(
    api ? phrase('delegation.rotate_key') : phrase('delegation.issue_new'),
    html`<p>
        ${phrase(api ? 'delegation.key_invalid' : 'delegation.code_invalid', { name: row.name })}
      </p>
      ${api && row.writes && !row.expires && !unlimitedWrites ? html`<p>${phrase('delegation.ninety')}</p>` : ''}`,
    phrase('ssh_key.replace'),
    async () => {
      const visible = grantWindow($('#modal[open] [data-action=confirm]'));
      if (!visible()) return;
      let result;
      try {
        result = await panel(type, {
          id: row.id,
          version: row.version,
          action: api ? 'rotate' : 'reinvite',
        });
      } catch (error) {
        if (!visible()) return;
        if (!api || (error.apiError && !error.unknownOutcome && error.status < 500)) throw error;
        // A lost response must not turn a second click into a fresh rotation.
        const latest = await panel(type, { action: 'list' }).catch(() => null);
        if (!visible()) return;
        const current = latest?.keys?.find((key) => key.id === row.id);
        dialog(
          phrase('delegation.check_key'),
          html`<div class="col" role="alert">
            <p>${phrase('delegation.lost', { name: row.name, version: String(row.version) })}</p>
            <p>
              ${current ? phrase('delegation.current', { version: String(current.version) }) : phrase('delegation.unknown_version')}
              ${phrase('delegation.version_changed')}
            </p>
            ${button('manage-api', phrase('delegation.list'))}
          </div>`,
        );
        return;
      }
      secretResult(type, result, visible);
    },
  );
});
on('grant-revoke', (id, b) => {
  const { type, list, api } = context(),
    row = list[id];
  if (!api) return reviewTeam(context(), { id: row.id, action: 'revoke' }, b, directory);
  confirmAction(
    phrase('delegation.revoke'),
    html`<p class="break">${phrase('delegation.revoke_name', { name: row.name })}</p>`,
    phrase('identity.cancel'),
    async () => {
      await panel(type, { id: row.id, version: row.version, action: 'revoke' });
      await directory(type);
    },
  );
});

export function memberSettings() {
  return {
    view: html`<div class="settings-single col">
      ${teamEntry()}
      ${card(
        phrase('delegation.my_access'),
        html`<div class="col">
          ${facts([
            [phrase('auth.login_name'), state.owner],
            [phrase('delegation.role_title'), roleLabel()],
          ])}
          ${isRestricted() ? effective({ ...state.access, groups: (state.access.groups || []).map((g) => g.id) }, state.access.groups || [], true) : ''}
          ${profileButton()}
          ${form(
            'change-member-password',
            html` ${field('password', phrase('account.current_password'), '', { type: 'password', required: true, autocomplete: 'current-password' })}
              ${field('new_password', phrase('account.new_password'), '', { type: 'password', placeholder: phrase('delegation.length'), required: true, autocomplete: 'new-password' })}
              <small>${phrase('delegation.again')}</small>`,
            phrase('account.change_password'),
          )}
        </div>`,
      )}
      ${button('sign-out', phrase('account.sign_out'))}
    </div>`,
  };
}
onForm('change-member-password', async (data) => {
  await panel('team', { action: 'password', ...data });
  clearSession();
});

const viewLog = (id) => logAllowed('stream', id);
const can = (name, id = '') =>
  allowed('node.' + name, id, ['overview', 'ssh-users'].includes(name));

export async function memberPage(signal) {
  const node = state.node;
  const apps = can('projects') ? await call('projects', {}, signal) : [];
  const p = apps.find((row) => row.id === state.id);
  if (p && state.route === 'project-logs' && viewLog(p.id))
    return projectJournal(
      p,
      html`<div class="actions">
        ${button('go', phrase('delegation.back'), { id: 'overview' })}<b>${p.id}</b>
      </div>`,
      signal,
    );
  if (p && state.route === 'project-metrics' && can('history', p.id)) {
    const target = p.runtime.targets.includes(state.tab) ? state.tab : p.runtime.targets[0];
    const points = target ? await call('history', { series: target, range: 21600 }, signal) : [];
    return {
      view: html`<div class="col">
        ${button('go', phrase('delegation.back'), { id: 'overview' })}
        ${card(
          p.id,
          html`<div class="col">
            ${select(
              'member-service',
              phrase('services.service'),
              p.runtime.targets.map((s) => [s, s]),
              target,
              'member-target',
            )}
            <small>${phrase('delegation.last_six')}</small>
            <div id="member-cpu">${detailChart('cpu', points)}</div>
            <div id="member-ram">${detailChart('ram', points)}</div>
          </div>`,
        )}
      </div>`,
      mount() {
        draw($('#member-cpu svg'), points, 'cpu');
        draw($('#member-ram svg'), points, 'ram');
      },
    };
  }
  const whole = assignments().some((p) => p.targets.some((t) => t.node === node && !t.project));
  const overview = whole && can('overview') ? await call('overview', {}, signal) : null;
  return {
    view: html`<div class="col">
      <div class="spread wrap">
        <h2>${roleLabel()} · ${state.owner}</h2>
        ${select(
          'member-node',
          phrase('common.server'),
          state.nodes.map((n) => [n.id, nodeName(n)]),
          state.node,
          'node',
        )}
      </div>
      ${allowed('node.services', '', true) ? button('go', phrase('delegation.services'), { id: 'services', symbol: 'services' }) : ''}
      ${allowed('node.proxy', '', true) ? button('go', phrase('navigation.proxy'), { id: 'proxy', symbol: 'layers' }) : ''}
      ${
        overview
          ? card(
              phrase('packages.server'),
              facts([
                ['CPU', percentage(overview.cpu, 0)],
                [phrase('chart.ram'), bytes(overview.ram)],
                [
                  phrase('delegation.free'),
                  overview.host?.capacity ? bytes(overview.free) : phrase('state.no_data'),
                ],
              ]),
            )
          : ''
      }
      ${can('deploy') ? button('member-install', phrase('delegation.deploy'), { kind: 'primary', symbol: 'plus' }) : ''}
      ${can('access-log') ? button('go', phrase('navigation.requests'), { id: 'requests', symbol: 'events' }) : ''}
      ${can('backup-status') ? button('go', phrase('navigation.backups'), { id: 'backups', symbol: 'disk' }) : ''}
      ${state.serverTools && allowed('panel.infrastructure') ? button('go', phrase('navigation.map'), { id: 'infrastructure' }) : ''}
      ${workflowAreas().length ? button('go', phrase('navigation.automation'), { id: 'workflows', symbol: 'list' }) : ''}
      ${state.serverTools && whole && allowed('node.linux-accounts', '', true) ? button('linux-open', phrase('navigation.linux'), { id: node, symbol: 'users' }) : ''}
      ${state.serverTools && can('ssh-users') && whole ? button('ssh-open', phrase('navigation.ssh'), { id: node, symbol: 'terminal' }) : ''}
      ${
        apps.length
          ? apps.map((row) =>
              card(
                row.id,
                html`<div class="col">
                  ${facts([
                    [
                      phrase('audit.state'),
                      {
                        running: phrase('docker.running'),
                        stopped: phrase('status.stopped'),
                        unknown: phrase('state.no_data'),
                        recovery: phrase('probe.verify'),
                      }[instanceState(row)],
                    ],
                    [phrase('audit.version'), reference(row.version) || '—'],
                  ])}
                  <div class="actions">
                    ${clientButton(row)}
                    ${row.runtime.targets.length && can('history', row.id) ? button('member-metrics', phrase('navigation.metrics'), { id: row.id }) : ''}
                    ${row.runtime.targets.length && viewLog(row.id) ? button('member-logs', phrase('navigation.logs'), { id: row.id }) : ''}
                    ${
                      ['unknown', 'recovery'].includes(instanceState(row))
                        ? html`<small>${phrase('delegation.stale')}</small
                            >${button('retry', phrase('link.inspect_state'), { symbol: 'rotate' })}`
                        : can('lifecycle', row.id)
                          ? html` ${button('member-lifecycle', instanceState(row) === 'running' ? phrase('action.restart') : phrase('action.start'), { id: row.id + '|' + (instanceState(row) === 'running' ? 'restart' : 'start') })}
                            ${instanceState(row) === 'running' ? button('member-lifecycle', phrase('action.stop'), { id: row.id + '|stop' }) : ''}`
                          : ''
                    }
                  </div>
                </div>`,
              ),
            )
          : empty(phrase('delegation.empty_projects'))
      }
      <div class="actions">
        ${button('retry', phrase('action.refresh'), { symbol: 'rotate' })}${button('go', phrase('delegation.my_access'), { id: 'settings' })}
      </div>
    </div>`,
  };
}
on('member-logs', (id) => go('project-logs', id));
on('member-metrics', (id) => go('project-metrics', id));
onChange('member-target', (id) => go('project-metrics', state.id, id));
function afterAction(reply) {
  if (reply.state === 'pending') toast(phrase('clients.requested'));
  else if (reply.state === 'unknown') toast(phrase('delegation.uncertain'));
  else if (reply.state === 'running') toast(phrase('delegation.running'));
  else if (reply.state === 'done') toast(phrase('delegation.done'));
  else toast(phrase('delegation.unconfirmed'));
  refreshBell();
  refresh();
}
on('member-lifecycle', async (value, b) => {
  const [id, action] = value.split('|');
  const node = state.node;
  const labels = {
    restart: [phrase('delegation.restart'), phrase('action.restart')],
    stop: [phrase('delegation.stop'), phrase('action.stop')],
    start: [phrase('delegation.start_instance'), phrase('action.start')],
  };
  if (!Object.hasOwn(labels, action)) return;
  const [question, label] = labels[action];
  const warning = joinText(title(node), ' · ', id);
  const message = action === 'stop' ? await stopMessage(warning, 'instance', id, b) : warning;
  if (!b.isConnected || node !== state.node) return;
  confirmAction(question, message, label, async () => {
    if (!b.isConnected || node !== state.node) throw new MessageError(phrase('delegation.changed'));
    afterAction(await mutate('lifecycle', { id, action }, node));
  });
});
on('member-install', () => {
  const t = assignments()
    .find((p) => matches(p, 'node.deploy'))
    ?.targets.find((t) => t.node === state.node);
  dialog(
    phrase('delegation.deploy'),
    form(
      'member-deploy',
      html`<small>${title(state.node)}</small>
        ${field('project', phrase('navigation.project'), t?.project, { required: true })}
        ${field('instance', phrase('common.instance'), t?.instance || 'prod', { required: true })}
        ${field('source', phrase('delegation.image'), '', { required: true, placeholder: 'nginx:alpine' })}
        <small>${phrase('delegation.image_scope')}</small>`,
      phrase('action.deploy'),
    ),
  );
});
onForm('member-deploy', async (data) => {
  const result = await mutate('deploy', { config: { ...data, method: 'docker' } });
  close();
  afterAction(result);
});

let badgeCount = 0,
  decisionCount = 0,
  timer,
  generation = 0;
const messageState = {
  pending: phrase('inbox.awaiting'),
  running: phrase('inbox.running'),
  rejected: phrase('inbox.rejected'),
  done: phrase('inbox.done'),
  failed: phrase('state.failed'),
  unknown: phrase('inbox.unknown'),
  expired: phrase('inbox.expired'),
  cancelled: phrase('inbox.revoked'),
};
export function bell() {
  if (!state.accessVersion) return '';
  return html`<button
    type="button"
    class="icon notice-bell"
    data-action="inbox"
    aria-label="${phrase('inbox.title')}"
  >
    ${icon('alerts', 19)}<span class="notice-number" hidden></span>
  </button>`;
}
function updateBadges() {
  for (const button of document.querySelectorAll('.notice-bell')) {
    const count = button.querySelector('span');
    count.hidden = !badgeCount && !decisionCount;
    count.textContent = badgeCount > 99 ? '99+' : badgeCount || '!';
    setLabel(
      button,
      'aria-label',
      phrase('inbox.counts', { unread: badgeCount, decisions: decisionCount }),
    );
  }
}
function remember(result) {
  badgeCount = result.unread;
  decisionCount = result.decisions;
  updateBadges();
}
const bellInterval = (reply) => (reply?.poll_after_seconds === 5 ? 5000 : 60000);
export async function refreshBell() {
  // The pending list owns its refresh timer. A focus/visibility event
  // must not supersede that request with a count-only response.
  if ($('#modal[open] #inbox[aria-busy=true]')) return;
  clearTimeout(timer);
  const seq = ++generation;
  if (!signedIn() || !state.accessVersion) return;
  let result;
  try {
    if (!document.hidden) {
      result = await panel('inbox', { action: 'list', summary: true });
      if (seq !== generation || !signedIn()) return;
      remember(result);
      const list = $('#notice-list');
      if (
        list &&
        $('#modal').open &&
        result.latest_event &&
        lastInbox?.latest_event !== result.latest_event
      ) {
        if (
          !list.scrollTop &&
          !list.querySelector('details[open]') &&
          !list.contains(document.activeElement) &&
          activeInboxFilter === 'all'
        ) {
          return inbox('all');
        }
        const update = $('#inbox [data-new-notices]');
        if (update) update.hidden = false;
      }
    }
  } catch {
    /* The inbox is also available on demand. */
  }
  if (seq === generation && signedIn()) timer = setTimeout(refreshBell, bellInterval(result));
}
window.addEventListener('workflow-request', refreshBell);
window.addEventListener('signed-out', () => {
  clearTimeout(timer);
  generation++;
  lastInbox = undefined;
  activeInboxFilter = 'all';
  badgeCount = decisionCount = 0;
});
window.addEventListener('visibilitychange', () => {
  if (!document.hidden) refreshBell();
});
const names = {
  project: phrase('navigation.project'),
  instance: phrase('common.instance'),
  method: phrase('delegation.start'),
  service: phrase('services.service'),
  template: phrase('audit.template'),
  port: phrase('channel.port'),
  publish: phrase('audit.publication'),
  domains: phrase('navigation.domains'),
  version: phrase('audit.version'),
  action: phrase('common.action'),
  target: phrase('delegation.target_name'),
  delete_data: phrase('delegation.delete_data'),
  minutes: phrase('delegation.minutes'),
  variables: phrase('delegation.variables'),
  source: phrase('traffic.source'),
  start: phrase('delegation.start'),
  build: phrase('advisory.build'),
  update_id: phrase('common.instance'),
  revision: phrase('audit.commit'),
  channel: phrase('delegation.channel'),
  message_language: phrase('language.message'),
  message_timezone: phrase('channel.zone'),
  enabled: phrase('audit.enabled'),
  branch: phrase('version.branch'),
};
let lastInbox,
  activeInboxFilter = 'all';
const category = {
  update: phrase('inbox.update'),
  security: phrase('inbox.access'),
  error: phrase('state.failed'),
  deploy: phrase('inbox.deploy'),
  backup: phrase('inbox.backup'),
  schedule: phrase('inbox.job'),
  alert: phrase('inbox.alert'),
};
function destination(row) {
  if (row.destination === 'workload' && row.target && row.container)
    return ['workload', row.target, phrase('inbox.container')];
  if (row.destination === 'ssh-users' && !isRestricted() && row.node)
    return ['ssh-users', '', phrase('inbox.ssh')];
  if (row.kind !== 'update' || isRestricted()) return null;
  switch (updateDestination(row)) {
    case 'security':
      return ['updates', 'security', phrase('inbox.check')];
    case 'templates':
      return ['templates', '', phrase('inbox.templates')];
    case 'panel':
      return ['updates', 'panel', phrase('inbox.panel')];
    case 'system':
      return ['updates', 'system', phrase('inbox.packages')];
    default:
      return ['updates', '', phrase('inbox.updates')];
  }
}
// Older notifications included both the node name and a UTC minute
// inside the title. Keep all events but display each in the browser's zone.
function noticeContent(row) {
  const messages = row.title.split('\n').filter(Boolean);
  if (row.presentation || row.destination !== 'ssh-users' || row.kind !== 'security')
    return { messages };
  let happened;
  const lines = messages.map((line, i) => {
    const entry = legacySshLine(line);
    if (!entry) return line;
    if (!i && !entry.expiry) {
      happened = entry.at;
      return entry.text;
    }
    return joinText(entry.text, ' · ', stamp(entry.at));
  });
  return { messages: lines, happened };
}
function placementReview(row) {
  return row.operation === 'panel.placement-start' || row.operation === 'panel.placement-stop'
    ? reviewContext(row)
    : null;
}
const systemRequest = (row) =>
  /^node\.(server-reboot|package-(install|upgrade|refresh|cancel))$/.test(row?.operation);
const verifySystem = {
  label: messageState.unknown,
  text: phrase('decision.verify'),
  warning: true,
};
function systemNotice(row) {
  if (!systemRequest(row)) return null;
  if (row.state === 'unknown') return verifySystem;
  if (row.state !== 'done') return null;
  const action = row.operation.slice(5);
  const message = confirmation(action, row.result);
  if (!message) return verifySystem;
  const reboot = action === 'server-reboot';
  return {
    label: reboot
      ? phrase('decision.accepted')
      : row.result.scheduled
        ? phrase('decision.scheduled')
        : messageState.done,
    text: writeWarning(row.result, message),
    warning: reboot || !!writeWarning(row.result),
  };
}
function notice(row) {
  const { messages, happened } = noticeContent(row);
  const system = systemNotice(row);
  const [main, ...lines] = messages;
  const source = eventCaption(row);
  const brief = (line) => (line instanceof Phrase ? line : abbreviate(line));
  const operation = row.operation_id && row.title_key ? operationTitle(row) : null;
  const titleText = source || operation || brief(main),
    detail = source ? [] : lines.slice(0, 2).map(brief);
  const long =
    !!source ||
    (!operation && titleText !== main) ||
    lines.length > 2 ||
    lines.some((l) => brief(l) !== l) ||
    (!!row.resource && abbreviate(row.resource) !== row.resource);
  const action = destination(row);
  const server = row.node && state.nodes.find((n) => n.id === row.node);
  const missing = action && row.node && !server && action[1] !== 'panel';
  const label = row.can_decide
    ? phrase('inbox.decide')
    : row.destination === 'ssh-users'
      ? 'SSH'
      : system?.label || category[row.kind] || messageState[row.state] || phrase('inbox.operation');
  const meta = [
    displayFields(row, 'actor').actor,
    placementReview(row)?.instance ||
      (missing ? phrase('inbox.missing_node', { node: row.node }) : server && title(row.node)),
    row.resolved_by && phrase('inbox.approver', { user: row.resolved_by }),
  ].filter(Boolean);
  return html`<article class="notice-item ${row.read ? '' : 'unread'}" data-notice="${row.id}">
    <div class="notice-body">
      <div class="notice-meta">
        ${!row.read ? html`<span class="notice-dot" role="img" aria-label="${phrase('inbox.unread')}"></span>` : ''}
        <small
          class="${row.can_decide ? 'gold' : row.kind === 'error' || row.state === 'failed' ? 'bad' : ''}"
          >${label}</small
        >
        <time
          title="${happened ? phrase('inbox.received', { time: shownStamp(row.created) }) : phrase('inbox.local')}"
          >${happened ? shownStamp(happened) : shownStamp(row.created, false)}</time
        >
        ${!source && String(row.id || '').startsWith('event-') ? html`<small>${phrase('language.original')}</small>` : ''}
      </div>
      <b class="break">${titleText}</b>
      ${
        row.times
          ? html`<div class="col tight">
              <b class="${row.resolved ? 'good' : 'warn'}"
                >${phrase('decision.times', { status: row.resolved ? phrase('decision.restored', { time: stamp(row.resolved) }) : phrase('decision.ongoing'), count: row.repeats })}</b
              >
              <small
                >${phrase('decision.started', { time: stamp(row.first), id: row.container.slice(0, 12) })}</small
              >
              <details>
                <summary>${phrase('decision.repeats')}</summary>
                ${row.times.map((t) => html`<div>${stamp(t)}</div>`)}
                ${row.repeats > row.times.length ? html`<small>${phrase('decision.last', { count: row.times.length })}</small>` : ''}
                <small>${phrase('decision.receipt', { user: state.owner })}</small>
                ${!isRestricted() ? button('go', phrase('navigation.delivery_log'), { id: 'deliveries' }) : ''}
              </details>
            </div>`
          : ''
      }
      ${system ? html`<small class="break ${system.warning ? 'warn' : ''}">${system.text}</small>` : ''}
      ${detail.map((line) => html`<span class="notice-line break">${line}</span>`)}
      ${meta.length ? html`<small class="break">${meta.map((item, i) => html`${i ? ' · ' : ''}${item}`)}</small>` : ''}
      ${row.resource ? html`<code class="break">${abbreviate(row.resource)}</code>` : ''}
      ${
        long
          ? html`<details>
              <summary>${source ? phrase('language.original') : phrase('action.details')}</summary>
              <div class="notice-full break" lang="${source ? 'en' : 'und'}" dir="auto">
                <bdi
                  >${row.kind === 'security' && row.destination === 'ssh-users' ? separateText(messages, '\n') : operation || row.title}</bdi
                >${row.resource ? html`<br /><code>${row.resource}</code>` : ''}
              </div>
            </details>`
          : ''
      }
    </div>
    ${
      action || row.can_decide || !row.read
        ? html`<div class="actions notice-tools">
            ${row.can_decide ? button('review-op', phrase('inbox.review'), { id: row.operation_id, kind: 'primary' }) : ''}
            ${missing ? button('go', phrase('inbox.servers'), { id: 'nodes' }) : action ? button('notice-open', action[2], { id: row.id }) : ''}
            ${!row.can_decide && !row.read ? iconButton('read-notice', phrase('inbox.read'), 'check', row.id, 'ghost') : ''}
          </div>`
        : ''
    }
  </article>`;
}
async function inbox(filter = 'all', change = {}, showSsh = false) {
  const seq = ++generation;
  clearTimeout(timer);
  const previous = $('#notice-list');
  const expand = showSsh || !!previous?.querySelector('.ssh-watches[open]');
  const scroll = activeInboxFilter === filter && previous ? previous.scrollTop : 0;
  if (!previous)
    dialog(
      phrase('inbox.title'),
      html`<div id="inbox"><p role="status">${phrase('inbox.loading')}</p></div>`,
    );
  const marker = $('#inbox');
  const alive = () => seq === generation && signedIn() && marker.isConnected && $('#modal').open;
  let r;
  try {
    marker.setAttribute('aria-busy', 'true');
    r = await panel('inbox', change);
  } catch (e) {
    if (alive()) {
      if (previous) throw e;
      paint(
        marker,
        html`<p role="alert">${errorText(e)}</p>
          ${button('inbox', phrase('action.retry'), { id: filter })}`,
      );
    }
    return;
  } finally {
    if (seq === generation) marker.removeAttribute('aria-busy');
    if (seq === generation && signedIn()) timer = setTimeout(refreshBell, bellInterval(r));
  }
  if (!alive()) return;
  remember(r);
  lastInbox = r;
  activeInboxFilter = filter;
  const list = r.items.filter(
    (row) =>
      filter === 'all' ||
      (filter === 'pending'
        ? row.can_decide
        : filter === 'problems'
          ? row.repeats && !row.resolved
          : row.kind === 'update'),
  );
  dialog(
    phrase('inbox.title'),
    html`<div class="col" id="inbox">
      <div class="spread wrap notice-controls">
        <div class="actions" role="group" aria-label="${phrase('inbox.filter')}">
          ${[
            ['all', phrase('inbox.all')],
            ['pending', phrase('inbox.approvals', { count: r.decisions })],
            ['update', phrase('inbox.filter_updates')],
            ...(r.items.some((item) => item.repeats)
              ? [
                  [
                    'problems',
                    phrase('inbox.problems', {
                      count: r.items.filter((item) => item.repeats && !item.resolved).length,
                    }),
                  ],
                ]
              : []),
          ].map(
            ([key, label]) =>
              html`<button
                class="btn ${filter === key ? 'primary' : ''}"
                type="button"
                aria-label="${label}"
                aria-pressed="${String(filter === key)}"
                data-action="inbox"
                data-id="${key}"
              >
                ${key === 'pending' ? html`<span class="notice-label-wide">${label}</span><span class="notice-label-small">${phrase('inbox.decisions', { count: r.decisions })}</span>` : label}
              </button>`,
          )}
        </div>
        ${r.unread ? button('read-all', phrase('inbox.read_all'), { id: filter, kind: 'ghost' }) : ''}
      </div>
      <button type="button" class="btn" data-action="inbox" data-id="all" data-new-notices hidden>
        ${phrase('inbox.show_new')}
      </button>
      <div id="notice-list" role="region" aria-label="${phrase('inbox.list')}" tabindex="0">
        ${watchSummary(r.ssh_watches, expand)}
        ${list.length ? list.map(notice) : empty(filter === 'pending' ? phrase('inbox.no_approvals') : filter === 'update' ? phrase('inbox.no_updates') : phrase('inbox.empty'))}
      </div>
    </div>`,
  );
  const d = $('#modal');
  const anchor = [...document.querySelectorAll('#head .notice-bell')]
    .find((el) => el.getClientRects().length)
    ?.getBoundingClientRect();
  const right =
    anchor && anchor.width ? Math.max(14, Math.min(innerWidth - anchor.right, innerWidth / 5)) : 20;
  d.style.setProperty('--notice-right', right + 'px');
  $('#notice-list').scrollTop = scroll;
  $('#inbox [data-action=inbox][aria-pressed=true]')?.focus({ preventScroll: true });
}
on('inbox', (filter) => inbox(filter || 'all'));
on('ssh-watch-edit', (id, el) => configureAlerts(id, el, () => inbox(activeInboxFilter, {}, true)));
on('read-all', (filter) => inbox(filter, { action: 'read-all' }));
on('read-notice', (id) => inbox(activeInboxFilter, { action: 'read', id }));
on('notice-open', (id, opener) => {
  if (!opener.isConnected || !opener.closest('dialog[open]')) return;
  const row = lastInbox?.items.find((i) => i.id === id);
  const action = row && destination(row);
  if (!action) return;
  const [route, tab] = action;
  const selected = row.node && state.nodes.find((n) => n.id === row.node);
  if (row.node && !selected && tab !== 'panel') {
    close();
    go('nodes');
    return;
  }
  const seq = generation;
  if (!row.read)
    panel('inbox', { action: 'read', id })
      .then((r) => {
        if (signedIn() && seq === generation) remember(r);
      })
      .catch(() => {});
  close();
  if (selected && selected.id !== state.node && tab !== 'panel') {
    window.dispatchEvent(
      new CustomEvent('task-open', {
        detail: { node: selected.id, route, id: tab, tab: row.container },
      }),
    );
  } else go(route, tab, row.container || '');
});
on('review-op', (id) => {
  const row = lastInbox.items.find((r) => r.operation_id === id);
  if (!row?.can_decide) return;
  if (row.operation === 'node.dependency-branch') {
    return reviewDependencyBranch(row, title(row.node), refreshBell);
  }
  const placement = placementReview(row);
  const parallel = placement?.parallel_required === true;
  const summary = { ...row.summary };
  function reviewed(key, raw) {
    const value = reviewText(row.summary_display?.[key], 'name', 'value');
    const lines = value?.lines?.map((presentation) => eventCaption({ presentation }));
    const body =
      lines?.length && lines.every(Boolean) ? separateText(lines, '\n') : (value?.value ?? raw);
    return [value?.name || names[key.replace(/^config\./, '')] || key, body];
  }
  const main = [[phrase('dependency.author'), displayFields(row, 'actor').actor]];
  if (!placement) {
    main.push([phrase('common.server'), title(row.node)]);
    if (row.resource) main.push([phrase('decision.resource'), row.resource]);
  }
  main.push([phrase('decision.until'), stamp(row.expires)]);
  let approve =
    row.operation === 'node.save-cleanup' ? phrase('alerts.save') : phrase('decision.once');
  if (placement) {
    // The hub receives the request. The source and destinations belong to the plan.
    main.push(...placementHead(summary, parallel).map(([field, value]) => reviewed(field, value)));
    approve =
      row.operation === 'panel.placement-stop'
        ? phrase('decision.stop')
        : parallel
          ? phrase('decision.parallel')
          : phrase('decision.launch');
  }
  const values = Object.entries(summary).map(([key, raw]) => {
    const [k, v] = reviewed(key, raw);
    if (placement) return [html`<span class="break">${k}</span>`, v];
    if (row.operation === 'node.access-log-save' && Array.isArray(v)) {
      const list = v.join(', ');
      return [
        k,
        v.length > 4 || list.length > 128
          ? html`<details class="break">
              <summary>${phrase('decision.list', { count: v.length })}</summary>
              ${list}
            </details>`
          : list,
      ];
    }
    if (row.operation === 'node.save-cleanup' && (typeof v === 'string' || v instanceof Phrase)) {
      return [k, html`<span class="clean-review break">${v}</span>`];
    }
    return [k, typeof v === 'string' || v instanceof Phrase ? v : JSON.stringify(v)];
  });
  dialog(
    phrase('inbox.review'),
    html`<div class="col">
      <b>${operationTitle(row)}</b>
      ${parallel ? html`<strong class="warn">${phrase('decision.duplicate')}</strong>` : ''}
      ${facts([...main, ...values])}
      <small>${impact(row)}</small>
      <div class="actions">
        ${button('decide-no', phrase('action.decline'), { id })}${primary('decide-yes', approve, 'check', id)}
      </div>
    </div>`,
  );
  if (row.operation?.startsWith('node.client-'))
    expireApproval($('#modal [data-action=decide-yes]').closest('.col'), row.expires);
});
function impact(row) {
  if (row.operation === 'node.server-reboot') return phrase('decision.reboot');
  if (row.operation === 'panel.invite') return phrase('decision.invite');
  if (row.operation === 'panel.disable-fleet') return phrase('decision.disable');
  if (row.operation === 'node.access-log-save') return phrase('decision.access_log');
  if (row.operation === 'node.access-log-clear') return phrase('decision.clear');
  if (row.operation === 'node.client-issue') return phrase('decision.client');
  if (row.operation === 'node.client-revoke') return phrase('decision.revoke');
  if (row.operation === 'panel.placement-start')
    return placementReview(row)?.parallel_required
      ? phrase('decision.repeated')
      : phrase('decision.placement');
  if (row.operation === 'panel.placement-stop') return phrase('decision.redirect');
  if (row.operation === 'panel.migration-start') return phrase('decision.migrate');
  if (row.operation === 'panel.care-start' || row.operation === 'panel.care-resume')
    return phrase('decision.maintenance');
  if (row.operation === 'panel.profile-apply') return phrase('decision.profile');
  if (row.operation === 'panel.trigger-save') return phrase('decision.trigger');
  if (row.operation === 'node.linux-account-apply' || row.operation === 'node.linux-account-delete')
    return phrase('decision.linux');
  if (row.operation === 'node.ssh-apply') return phrase('decision.ssh');
  if (row.operation === 'panel.infrastructure-link') return phrase('decision.map');
  if (row.operation === 'node.save-cleanup')
    return reviewContext(row)?.automatic
      ? phrase('decision.automatic')
      : phrase('decision.save_cleanup');
  if (row.operation === 'node.cleanup-run') return phrase('decision.cleanup');
  if (row.operation === 'node.disk-mount') return phrase('decision.mount');
  if (row.operation === 'node.unit-apply') return phrase('decision.systemd');
  if (row.operation === 'node.remove-instance')
    return row.summary.delete_data ? phrase('decision.delete') : phrase('decision.keep');
  if (row.operation === 'node.save-storage') return phrase('decision.history');
  if (/proxy|ports|network|access-|route-/.test(row.operation)) return phrase('decision.network');
  if (/deploy|lifecycle|service-|release|system-update|rollback/.test(row.operation))
    return phrase('decision.deploy');
  return phrase('decision.single');
}
async function decide(id, approve) {
  const plan = lastInbox?.items.find((r) => r.operation_id === id);
  const system = approve && systemRequest(plan);
  const session = grantSession;
  const client = plan?.operation?.startsWith('node.client-');
  if (client && approve && Date.now() >= plan.expires * 1000)
    throw new MessageError(phrase('decision.expired'));
  const buttons = $('#modal').querySelectorAll('[data-action^=decide-]');
  const track =
    approve && plan?.operation === 'node.client-issue'
      ? watchClientIssue(plan.node, plan.resource, buttons[0])
      : null;
  buttons.forEach((b) => (b.disabled = true));
  const report = ({ text, warning }) => {
    if (!signedIn() || session !== grantSession) return;
    if (!buttons[0]?.isConnected || !$('#modal').open)
      return toast(joinText(title(plan.node), ' · ', text));
    dialog(
      operationTitle(plan),
      html`<div class="col">
        <b class="break">${title(plan.node)}</b>
        <p role="${warning ? 'alert' : 'status'}">${text}</p>
        ${button('inbox', phrase('decision.notifications'))}
      </div>`,
    );
    refreshBell();
  };
  try {
    const result = await panel('decision', { id, approve });
    if (system) {
      if (
        result?.operation_id !== id ||
        result.node !== plan.node ||
        result.operation !== plan.operation
      )
        return report(verifySystem);
      return report(systemNotice(result) || verifySystem);
    }
    if (result?.state === 'unknown')
      toast(
        result.result_error_key === 'server.receipt.verify'
          ? phrase(result.result_error_key)
          : result.result?.error || phrase('decision.outcome'),
      );
    const reveal = track?.(result?.node === plan?.node ? result.one_time : null);
    if (result?.one_time) {
      if (approve && plan?.operation === 'panel.invite' && result.one_time.kind === 'agent') {
        const { showAgentInvitation } = await import('./fleet.js');
        if (buttons[0]?.isConnected && $('#modal').open && signedIn())
          showAgentInvitation(result.one_time, result.one_time);
        else if (signedIn()) toast(phrase('decision.closed'));
      }
      if (reveal) showClientSecret(result.one_time, result.node);
      refreshBell();
      return;
    }
    if (!buttons[0]?.isConnected || !$('#modal').open) return;
    await inbox('pending');
  } catch (error) {
    track?.(null);
    if (system && (!signedIn() || session !== grantSession)) return;
    if (system && (!error.apiError || error.status >= 500 || error.unknownOutcome))
      return report(verifySystem);
    if (!client || !approve) throw error;
    if (!buttons[0]?.isConnected || !$('#modal').open) return;
    dialog(
      phrase('inbox.unknown'),
      html`<div class="col">
        <p role="alert">${error.apiError ? errorText(error) : phrase('decision.missing')}</p>
        <p>
          ${phrase('decision.check_client', { resource: plan.resource || '—', server: title(plan.node) })}
        </p>
        ${button('inbox', phrase('decision.notifications'))}
      </div>`,
    );
    refreshBell();
  } finally {
    buttons.forEach((b) => (b.disabled = false));
  }
}
on('decide-no', (id) => decide(id, false));
on('decide-yes', (id) => decide(id, true));
export { updateBadges };
