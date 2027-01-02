import {
  $,
  html,
  paint,
  button,
  primary,
  field,
  select,
  toggle,
  form,
  facts,
  dialog,
  on,
  onChange,
  onForm,
  stamp,
  empty,
  status,
} from './components.js';
import {
  state,
  call,
  mutate,
  requestId,
  responseError,
  go,
  refresh,
  receiptScope,
} from './client.js';
import { phrase, MessageError, joinText, errorText, setText, displayFields } from './language.js';
import { nodeName } from './targets.js';
import { searchKey } from './format.js';
import { parseNames } from './catalog.js';
import { accessNode, accessIssue, accessNote } from './server-access.js';

const kinds = {
  http: phrase('node_routes.http'),
  sni: phrase('node_routes.sni'),
  tcp: phrase('node_routes.tcp'),
  udp: phrase('node_routes.udp'),
  reality: phrase('node_routes.reality'),
  dashboard: phrase('node_routes.alias_kind'),
};
const sources = {
  panel: phrase('common.panel'),
  system: phrase('node_routes.source_system'),
  app: phrase('node_routes.source_app'),
  custom: phrase('node_routes.source_custom'),
  legacy: phrase('node_routes.source_legacy'),
};
const encryption = {
  terminate: phrase('node_routes.tls_terminate'),
  passthrough: phrase('node_routes.tls_passthrough'),
  none: phrase('node_routes.tls_none'),
};
const emptyRule = {
  kind: 'http',
  host: '',
  path: '',
  priority: 0,
  strip: false,
  redirect: '',
  target: '',
  port: 0,
  listen: 0,
  landing: '',
  enabled: true,
};
const contexts = new WeakMap();
const restricted = () => !!state.member && state.access?.role !== 'owner';
const validPort = (n) => Number.isInteger(n) && n > 0 && n <= 65535;
const reserved = (n) =>
  (n >= 29000 && n <= 31999) ||
  [22, 2375, 2376, 2379, 2380, 4243, 6443, 8731, 8732, 8733, 10250, 28731, 28732].includes(n);
const dedicated = (kind) => kind === 'tcp' || kind === 'udp';
const instance = (value) =>
  typeof value === 'string' &&
  !value.includes('..') &&
  /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}:[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$/.test(value);
const serviceId = (s) =>
  typeof s === 'string' &&
  !s.includes('..') &&
  /^(?:systemd:[a-zA-Z0-9][a-zA-Z0-9_@.:-]{0,196}\.service|docker:[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127})$/.test(
    s,
  );
const nonempty = (s) => typeof s === 'string' && !!s;
const revisionId = (value) => nonempty(value) && /^[a-f0-9]{64}$/.test(value);
const stale = () => new MessageError(phrase('node_routes.changed'));
const current = (ctx) =>
  !!ctx &&
  ctx.root.isConnected &&
  !ctx.signal?.aborted &&
  ctx.node === state.node &&
  ctx.owner === state.owner &&
  ctx.member === state.member &&
  location.hash === ctx.route &&
  !ctx.root.closest('[inert]');
const visible = (el, ctx) => current(ctx) && el.isConnected && !!el.closest('dialog[open]');
const labelNode = (ctx) => nodeName(accessNode(ctx.node));
const header = (ctx, action) => joinText(action, ' · ', labelNode(ctx));

function checkedView(view) {
  if (
    !revisionId(view?.revision) ||
    !['apps', 'grants', 'rules', 'listeners'].every((k) => Array.isArray(view[k])) ||
    view.rules.some(
      (r) =>
        !r ||
        !Object.hasOwn(sources, r.source) ||
        !nonempty(r.id) ||
        (r.source === 'custom' && !Object.hasOwn(kinds, r.rule?.kind)),
    ) ||
    view.apps.some((app) => !instance(app?.id) || !Array.isArray(app.bindings)) ||
    view.grants.some(
      (g) =>
        !nonempty(g?.id) ||
        !serviceId(g.target) ||
        !validPort(g.port) ||
        !['tcp', 'udp'].includes(g.protocol),
    ) ||
    ['apps', 'grants', 'rules'].some(
      (k) => new Set(view[k].map((r) => r.id)).size !== view[k].length,
    )
  )
    throw stale();
  return view;
}
const canChange = (ctx) =>
  ctx.view.network_enabled === true && !ctx.limit && !ctx.pending && !ctx.busy;
const canEdit = (ctx) => canChange(ctx) && ctx.view.can_edit === true;
const canGrant = (ctx) => canChange(ctx) && ctx.view.can_grant === true && !restricted();
const aliasOwner = (ctx) => !restricted() && ctx.view.can_dashboard === true;
const aliasReady = (ctx) =>
  ctx.node === 'local' &&
  aliasOwner(ctx) &&
  ctx.view.dashboard === true &&
  nonempty(ctx.view.panel_domain);

function context(root, node, signal, view) {
  return {
    root,
    node,
    signal,
    view,
    route: location.hash,
    owner: state.owner,
    member: state.member,
    limit: accessIssue('network', { node: accessNode(node) }),
    pending: pendingRequest(node),
  };
}
function active(el) {
  const ctx = contexts.get(el.closest('[data-node-routes]'));
  if (!current(ctx)) throw stale();
  return ctx;
}
function item(ctx, id) {
  const found = ctx.view.rules.find((r) => r.id === id && r.source === 'custom');
  if (!found || (found.rule.kind === 'dashboard' && !aliasOwner(ctx))) throw stale();
  return found;
}

function allowed(ctx, change) {
  if (!current(ctx) || !canChange(ctx)) return false;
  const { op, id, rule } = change;
  if (op === 'grant') return canGrant(ctx) && ctx.view.external_enabled === true;
  if (op === 'revoke') return canGrant(ctx) && ctx.view.grants.some((g) => g.id === id);
  if (id) item(ctx, id);
  if (op === 'delete') return !!id && ctx.view.can_delete === true;
  if (op !== 'save' || !canEdit(ctx)) return false;
  if (rule.kind === 'dashboard')
    return (
      aliasOwner(ctx) &&
      (rule.enabled ? aliasReady(ctx) : !!id && item(ctx, id).rule.kind === 'dashboard')
    );
  return !rule.enabled || !rule.target.startsWith('grant:') || ctx.view.external_enabled === true;
}

const landingApps = (view) =>
  view.apps.filter(
    (app) =>
      app.running &&
      validPort(app.port) &&
      !['3x-ui', 'adminer', 'headscale', 'adguard-home'].includes(app.template),
  );
export function routeTargets(view, kind) {
  if (!Object.hasOwn(kinds, kind) || kind === 'dashboard') return [];
  const protocol = kind === 'udp' ? 'udp' : 'tcp';
  const targets = [];
  for (const app of view.apps) {
    if (
      !app.running ||
      ['adminer', 'adguard-home', 'headscale'].includes(app.template) ||
      (kind === 'reality' && app.template !== '3x-ui')
    )
      continue;
    const ports = new Set();
    if (protocol === 'tcp' && app.template !== '3x-ui' && validPort(app.port)) ports.add(app.port);
    for (const binding of app.bindings) {
      if (
        binding.protocol === protocol &&
        validPort(binding.port) &&
        !(
          app.template === '3x-ui' &&
          (protocol !== 'tcp' || binding.port === 2053 || binding.port === app.port)
        )
      )
        ports.add(binding.port);
    }
    if (ports.size) targets.push({ id: 'app:' + app.id, label: app.id, ports: [...ports] });
  }
  if (view.external_enabled === true)
    for (const grant of view.grants) {
      if (
        grant.reachable !== true ||
        grant.protocol !== protocol ||
        (kind === 'reality' &&
          (grant.xray !== true || !grant.target.startsWith('systemd:') || grant.port === 2053))
      )
        continue;
      targets.push({
        id: 'grant:' + grant.id,
        label: grant.target + ' · ' + grant.port,
        ports: [grant.port],
      });
    }
  return targets;
}

function pathPrefix(value) {
  if (
    typeof value !== 'string' ||
    value.length > 128 ||
    !value.startsWith('/') ||
    (value !== '/' &&
      value
        .slice(1)
        .split('/')
        .some((s) => s === '.' || s === '..' || !/^[a-zA-Z0-9._-]+$/.test(s)))
  )
    throw new MessageError(phrase('node_routes.invalid_path'));
  return value;
}
function busy(view, kind, port, old) {
  if (old?.kind === kind && old.listen === port) return false;
  return port === 443 || view.listeners.some((row) => row.port === port && row.protocol === kind);
}
function suggest(view, kind) {
  for (let port = 8443; port < 65536; port++) if (!busy(view, kind, port)) return port;
  return '';
}

export function routeDraft(view, data, old) {
  const kind = data.kind;
  if (!Object.hasOwn(kinds, kind)) throw stale();
  const rule = { ...emptyRule, kind, enabled: !!data.enabled };
  if (dedicated(kind)) {
    rule.listen = Number(data.listen);
    if (
      !validPort(rule.listen) ||
      rule.listen < 1024 ||
      reserved(rule.listen) ||
      (rule.enabled && busy(view, kind, rule.listen, old))
    )
      throw new MessageError(phrase('node_routes.port_busy'));
  } else {
    const names = parseNames(data.host);
    if (names.length !== 1) throw new MessageError(phrase('gateway.single'));
    rule.host = names[0];
  }
  if (kind === 'dashboard') return rule;
  if (kind === 'http') {
    rule.path = pathPrefix(data.path);
    rule.priority = Number(data.priority || 0);
    if (!Number.isInteger(rule.priority) || rule.priority < 0 || rule.priority > 10000)
      throw stale();
    if (data.effect === 'strip') rule.strip = true;
    if (data.effect === 'redirect') rule.redirect = pathPrefix(data.redirect);
    if (
      (rule.path === '/' && (rule.strip || rule.redirect)) ||
      rule.path === rule.redirect ||
      rule.redirect.startsWith(rule.path + '/')
    )
      throw new MessageError(phrase('node_routes.path_conflict'));
    if (rule.redirect) return rule;
  }
  const target = routeTargets(view, kind).find((t) => t.id === data.target);
  if (!target?.ports.includes(Number(data.port)))
    throw new MessageError(phrase('node_routes.no_target'));
  rule.target = target.id;
  rule.port = Number(data.port);
  if (kind === 'reality') {
    if (!landingApps(view).some((app) => app.id === data.landing))
      throw new MessageError(phrase('node_routes.no_landing'));
    rule.landing = data.landing;
  }
  return rule;
}

export function grantChange(data) {
  const target = data.target?.trim(),
    protocol = data.protocol,
    port = Number(data.port);
  if (
    !serviceId(target) ||
    !validPort(port) ||
    reserved(port) ||
    [1800, 2019, 2053, 2096, 3306, 5432, 6379, 9091, 11211, 27017].includes(port) ||
    !['tcp', 'udp'].includes(protocol) ||
    (port === 9200 && protocol === 'tcp') ||
    (target.startsWith('systemd:') && (protocol !== 'tcp' || port < 1024))
  )
    throw new MessageError(phrase('node_routes.grant_invalid'));
  return { op: 'grant', target, protocol, port };
}
function targetCode(value, rule) {
  if (!value) return '';
  if (rule?.kind !== 'reality' || !nonempty(value)) throw stale();
  const [addr, port, ...other] = value.split(':');
  if (
    (addr === '127.0.0.1') !== rule.target.startsWith('grant:') ||
    other.length ||
    !/^31\d{3}$/.test(port) ||
    !/^(?:127\.0\.0\.1$|10\.|192\.168\.|172\.(?:1[6-9]|2\d|3[01])\.)/.test(addr) ||
    addr.split('.').length !== 4 ||
    addr.split('.').some((p) => !/^(?:0|[1-9]\d{0,2})$/.test(p) || +p > 255)
  )
    throw stale();
  return html`<div class="col tight node-route-origin">
    <b>${phrase('node_routes.target')}</b>
    <code class="break" data-reality-target tabindex="0">${value}</code>
    <small>${phrase('node_routes.target_help')}</small>
  </div>`;
}

// Server replies are rendered as text. Generated entries lead to their
// existing editor, never to a copy of the rule in the custom namespace.
function matchLabel(row) {
  const rule = row.rule;
  if (rule?.host) return rule.host + (rule.path || '');
  return row.address + ':' + row.listen;
}
function editButtons(ctx, row) {
  if (row.source !== 'custom') {
    if (restricted() || row.source === 'system')
      return html`<small>${phrase('node_routes.protected')}</small>`;
    return button('node-route-settings', phrase('node_routes.settings'), { id: row.id });
  }
  const enabled = row.rule.enabled;
  const alias = row.rule.kind === 'dashboard';
  if (alias && !aliasOwner(ctx)) return html`<small>${phrase('node_routes.protected')}</small>`;
  const available = !alias || aliasReady(ctx);
  return html`<div class="actions">
    ${canEdit(ctx) && available ? button('node-route-edit', phrase('action.edit'), { id: row.id }) : ''}
    ${canEdit(ctx) && (enabled || available) ? button('node-route-toggle', phrase(enabled ? 'action.disable' : 'action.enable'), { id: row.id }) : ''}
    ${canChange(ctx) && ctx.view.can_delete ? button('node-route-delete', phrase('action.delete'), { id: row.id, kind: 'danger' }) : ''}
  </div>`;
}
function ruleRow(ctx, row) {
  const rule = row.rule || {};
  return html`<article data-node-rule="${row.id}" class="col tight node-route">
    <div class="spread wrap">
      <strong class="break">${matchLabel(row)}</strong>
      ${status(row.enabled && row.reachable, phrase('unit.enabled'), row.enabled ? phrase('gateway.unreachable') : phrase('state.disabled'))}
    </div>
    <div class="node-route-flow">
      <div>
        <small>${phrase('node_routes.incoming')}</small>
        <code>${String(row.protocol).toUpperCase()} · ${row.address}:${row.listen}</code>
        <small>${encryption[row.tls] || '—'}</small>
      </div>
      <div>
        <small>${phrase('node_routes.match')}</small>${kinds[rule.kind] || matchLabel(row)}
        ${rule.priority ? html`<small>${phrase('node_routes.priority')} · ${rule.priority}</small>` : ''}
        ${rule.strip ? html`<small>${phrase('node_routes.strip')}</small>` : ''}
        ${rule.redirect ? html`<small>${phrase('node_routes.redirect')} → ${rule.redirect}</small>` : ''}
      </div>
      <div>
        <small>${phrase('node_routes.destination')}</small><code>${row.destination || '—'}</code>
        ${rule.landing ? html`<small>${phrase('node_routes.landing')} · ${rule.landing}</small>` : ''}
      </div>
      <div>
        <small>${phrase('node_routes.source')}</small>${sources[row.source]}
        ${row.owner ? html`<small>${row.owner}</small>` : ''}
      </div>
    </div>
    ${rule.kind === 'reality' && row.target_address ? targetCode(row.target_address, rule) : ''}
    ${editButtons(ctx, row)}
  </article>`;
}
function renderList(ctx) {
  if (!current(ctx)) return;
  const q = searchKey(ctx.root.querySelector('[name=query]').value.trim());
  const source = ctx.root.querySelector('[name=source]').value;
  const rows = ctx.view.rules.filter(
    (row) =>
      (!source || source === row.source) &&
      (!q ||
        searchKey(
          [
            matchLabel(row),
            row.owner,
            row.address,
            row.protocol,
            row.listen,
            row.destination,
            row.rule?.landing,
            row.rule?.target,
          ].join(' '),
        ).includes(q)),
  );
  paint(
    ctx.root.querySelector('[data-node-list]'),
    html`${rows.length ? rows.map((row) => ruleRow(ctx, row)) : empty(phrase('node_routes.none'))}`,
  );
}
function editorView(ctx) {
  const view = ctx.view;
  return html`<section class="card pad col node-route-section">
      <div class="spread wrap">
        <h2>${phrase('node_routes.title')}</h2>
        <div class="actions">
          ${button('node-route-refresh', phrase('action.refresh'), { symbol: 'rotate' })}
          ${canEdit(ctx) ? primary('node-route-new', phrase('node_routes.new'), 'plus') : ''}
        </div>
      </div>
      <p>${labelNode(ctx)} · ${phrase('node_routes.intro')}</p>
      ${ctx.limit ? accessNote(ctx.limit, { open: true }) : view.network_enabled !== true ? html`<small class="warn">${phrase('node_routes.network')}</small>` : ''}
      ${!view.can_edit ? html`<small>${phrase('node_routes.read_only')}</small>` : ''}
      ${!view.can_delete && view.can_edit ? html`<small>${phrase('node_routes.delete_denied')}</small>` : ''}
      ${
        view.listeners.length
          ? html`<details class="node-listeners">
              <summary>${phrase('node_routes.listeners')}</summary>
              ${view.listeners.map((l) => html`<div class="spread wrap"><code>${String(l.protocol).toUpperCase()} · ${l.address}:${l.port}</code><small>${l.description}</small></div>`)}
            </details>`
          : ''
      }
      <div class="node-route-filters">
        ${field('query', phrase('node_routes.search'), '', { type: 'search', maxLength: 256 })}
        ${select('source', phrase('node_routes.source'), [['', phrase('inbox.all')], ...Object.entries(sources)], '')}
      </div>
      <div data-node-list class="col"></div>
    </section>
    <section class="card pad col node-route-section">
      <div class="spread wrap">
        <h2>${phrase('node_routes.external')}</h2>
        ${canGrant(ctx) && view.external_enabled ? button('node-route-grant', phrase('node_routes.grant'), { symbol: 'plus' }) : ''}
      </div>
      <p>${phrase('node_routes.grant_help')}</p>
      ${
        !view.can_grant
          ? html`<small>${phrase('node_routes.grants_owner')}</small>`
          : view.external_enabled !== true
            ? html`<small class="warn">${phrase('node_routes.external_disabled')}</small>`
            : ''
      }
      ${view.grants.map(
        (g) =>
          html`<div class="spread wrap node-route" data-node-grant="${g.id}">
            <strong>${g.target} · ${g.protocol.toUpperCase()} ${g.port}</strong>
            ${status(g.reachable, phrase('unit.enabled'), phrase('gateway.unreachable'))}
            ${canGrant(ctx) ? button('node-route-revoke', phrase('node_routes.revoke'), { id: g.id, kind: 'danger' }) : ''}
          </div>`,
      )}
    </section>`;
}
export async function mountNodeRoutes(root, node, signal, info, controls) {
  const ctx = context(root, node, signal, null);
  if (!current(ctx)) return;
  if (info.pending || info.transition?.state === 'running') {
    paint(root, html`<small>${phrase('gateway.wait')}</small>`);
    return;
  }
  if (info.managed === false || info.engine !== 'traefik') {
    paint(root, html`<small>${phrase('node_routes.unavailable')}</small>`);
    return;
  }
  if (info.traefik_routes !== true) {
    paint(root, html`<small>${phrase('node_routes.upgrade')}</small>`);
    return;
  }
  paint(root, html`<p role="status">${phrase('gateway.loading')}</p>`);
  try {
    ctx.view = checkedView(await call('traefik-routes', {}, signal, node));
    if (!current(ctx)) return;
    contexts.set(root, ctx);
    paint(
      root,
      html` <div data-route-pending></div>
        ${editorView(ctx)} ${controls({ ...info, ...ctx.view }, node)}
        ${
          canEdit(ctx) && aliasOwner(ctx)
            ? html`<div class="col tight node-alias">
                ${
                  aliasReady(ctx)
                    ? button('node-route-alias', phrase('node_routes.alias'), { symbol: 'domains' })
                    : html`<small
                        >${phrase(ctx.node === 'local' ? 'node_routes.alias_blocked' : 'node_routes.alias_remote')}</small
                      >`
                }
              </div>`
            : ''
        }`,
    );
    const search = root.querySelector('[name=query]');
    search.addEventListener('input', () => renderList(ctx), { signal });
    root
      .querySelector('[name=source]')
      .addEventListener('change', () => renderList(ctx), { signal });
    renderList(ctx);
    restoreRequest(ctx);
  } catch (error) {
    if (current(ctx))
      paint(
        root,
        html`<section class="card pad col">
          <p class="error" role="alert">${errorText(error)}</p>
          <small>${phrase('node_routes.unavailable')}</small>
          ${button('reload-proxy', phrase('action.refresh'))}
        </section>`,
      );
  }
}
on('node-route-refresh', refresh);
on('node-route-settings', (id, b) => {
  const ctx = active(b);
  const row = ctx.view.rules.find((r) => r.id === id);
  if (!row || restricted()) throw stale();
  if (row.source === 'legacy') go('domains', 'routes');
  else if (row.source === 'panel') go('domains', 'panel');
  else if (row.source === 'app' && instance(row.owner)) go('edit-project', row.owner);
  else if (row.source === 'app') go('domains', 'app');
});

export function projectRouting(app, info) {
  if (app.template !== '3x-ui' || info?.engine !== 'traefik' || info.managed === false) return '';
  if (info.traefik_routes !== true) return html`<small>${phrase('node_routes.upgrade')}</small>`;
  const blocked = accessIssue('network', {
    busy: info.pending || info.transition?.state === 'running' ? phrase('gateway.wait') : '',
  });
  return html`<div
    class="col tight node-route-section"
    data-reality-release="${app.runtime.release}"
  >
    ${blocked ? accessNote(blocked) : button('project-reality', phrase('node_routes.project'), { id: app.id, symbol: 'layers' })}
    <small>${phrase('node_routes.project_hint')}</small>
  </div>`;
}
on('project-reality', async (id, button) => {
  const node = state.node;
  const ctx = context(button, node, undefined, null);
  const release = button.closest('[data-reality-release]')?.dataset.realityRelease;
  if (!current(ctx) || !release || state.id !== id) throw stale();
  if (ctx.pending) return go('proxy');
  const [view, apps] = await Promise.all([
    call('traefik-routes', {}, undefined, node),
    call('projects', {}, undefined, node),
  ]);
  if (!current(ctx) || $('#modal').open) return;
  ctx.view = checkedView(view);
  if (
    !apps.some(
      (app) => app.id === id && app.template === '3x-ui' && app.runtime?.release === release,
    )
  )
    throw stale();
  if (!canEdit(ctx))
    throw new MessageError(
      phrase(view.network_enabled ? 'node_routes.read_only' : 'node_routes.network'),
    );
  const target = 'app:' + id;
  if (!routeTargets(view, 'reality').some((t) => t.id === target))
    throw new MessageError(phrase('node_routes.project_hint'));
  ctx.project = { id, release };
  const matches = view.rules.filter(
    (r) => r.source === 'custom' && r.rule.kind === 'reality' && r.rule.target === target,
  );
  if (matches.length > 1) return go('proxy');
  const match = matches[0];
  edit(ctx, match?.id || '', match?.rule || { ...emptyRule, kind: 'reality', target });
});

const forms = new WeakMap();
function bindForm(name, state) {
  const f = $('#modal [data-form="' + name + '"]');
  forms.set(f, state);
  return f;
}
function formState(f) {
  const entry = forms.get(f);
  if (!entry || !visible(f, entry.ctx)) throw stale();
  return entry;
}
function ports(target, selected) {
  const values = target?.ports || [];
  const value = selected || (values.length === 1 ? values[0] : '');
  return [['', '—'], ...values.map((n) => [n, String(n)])].map(
    ([n, label]) => html`<option value="${n}" ${n === value ? 'selected' : ''}>${label}</option>`,
  );
}
function targetChoices(ctx, kind) {
  const list = routeTargets(ctx.view, kind);
  return ctx.project ? list.filter((t) => t.id === 'app:' + ctx.project.id) : list;
}
function forwarding(ctx, draft) {
  const choices = targetChoices(ctx, draft.kind);
  const target = choices.find((t) => t.id === draft.target);
  const reality = draft.kind === 'reality';
  const landings = reality ? landingApps(ctx.view) : [];
  return html`<div class="node-route-filters">
      ${select('target', phrase('node_routes.destination'), [['', phrase('node_routes.select')], ...choices.map((t) => [t.id, t.label])], target?.id || '', 'node-target')}
      <label class="field"
        ><span>${phrase(reality ? 'node_routes.xray_port' : 'gateway.internal')}</span>
        <select name="port" required>
          ${ports(target, draft.port)}
        </select></label
      >
    </div>
    ${!choices.length ? html`<small class="warn">${phrase('node_routes.no_target')}</small>` : ''}
    ${
      reality
        ? html` ${select('landing', phrase('node_routes.landing'), [['', phrase('node_routes.select')], ...landings.map((a) => [a.id, a.id])], draft.landing)}
            ${!landings.length ? html`<small class="warn">${phrase('node_routes.no_landing')}</small>` : ''}
            <small>${phrase('node_routes.reality_help')}</small>
            <small class="warn">${phrase('node_routes.target_help')}</small>`
        : ''
    }`;
}
function redirectField(draft) {
  return field('redirect', phrase('node_routes.redirect_path'), draft.redirect, {
    required: true,
    maxLength: 128,
  });
}
function details(ctx, draft, id) {
  const kind = draft.kind;
  return html`
    ${
      dedicated(kind)
        ? html` ${field('listen', phrase('node_routes.listen'), draft.listen || suggest(ctx.view, kind), { type: 'number', required: true, min: 1, max: 65535 })}
            <small>${phrase('node_routes.dedicated')}</small>`
        : field('host', phrase('common.domain'), draft.host, {
            required: true,
            maxLength: 253,
          })
    }
    ${
      kind === 'http'
        ? html` <div class="node-route-filters">
              ${field('path', phrase('node_routes.path'), draft.path || '/', { required: true, maxLength: 128 })}
              ${field('priority', phrase('node_routes.priority'), draft.priority, { type: 'number', min: 0, max: 10000 })}
            </div>
            <small>${phrase('node_routes.paths')}</small>
            ${select(
              'effect',
              phrase('node_routes.middleware'),
              [
                ['forward', phrase('node_routes.forward')],
                ['strip', phrase('node_routes.strip')],
                ['redirect', phrase('node_routes.redirect')],
              ],
              draft.redirect ? 'redirect' : draft.strip ? 'strip' : 'forward',
              'node-effect',
            )}`
        : ''
    }
    ${kind === 'sni' ? html`<small>${phrase('node_routes.sni_hint')}</small>` : ''}
    ${
      kind === 'dashboard'
        ? html`<small>${phrase('node_routes.alias_hint')}</small
            ><strong class="break">${ctx.view.panel_domain}</strong>`
        : html`<div class="col" data-node-behavior>
            ${draft.redirect ? redirectField(draft) : forwarding(ctx, draft)}
          </div>`
    }
    ${
      kind === 'dashboard' && !id
        ? html`<input type="hidden" name="enabled" value="on" />`
        : toggle('enabled', phrase('gateway.enable'), draft.enabled)
    }
  `;
}
function edit(ctx, id, draft) {
  if (!canEdit(ctx) || (draft.kind === 'dashboard' && !aliasReady(ctx))) throw stale();
  const locked = !!ctx.project || draft.kind === 'dashboard';
  const choices = Object.entries(kinds).filter(
    ([k]) => k !== 'dashboard' || (!id && aliasReady(ctx)),
  );
  const title =
    draft.kind === 'dashboard' && !id
      ? phrase('node_routes.alias')
      : phrase(id ? 'node_routes.edit' : 'node_routes.new');
  dialog(
    header(ctx, title),
    form(
      'node-route-edit',
      html` ${
          locked
            ? html`<strong>${kinds[draft.kind]}</strong
                ><input type="hidden" name="kind" value="${draft.kind}" />`
            : select('kind', phrase('node_routes.kind'), choices, draft.kind, 'node-kind')
        }
        <div class="col" data-node-fields>${details(ctx, draft, id)}</div>
        ${button('close', phrase('action.cancel'))}
        <small role="status"></small>`,
      phrase('node_routes.review'),
      id,
    ),
  );
  const f = bindForm('node-route-edit', { ctx, id, draft });
  f.querySelector('select[name=kind],input[name=host],input[name=listen]')?.focus();
}
on('node-route-new', (_, b) => edit(active(b), '', emptyRule));
on('node-route-alias', (_, b) => edit(active(b), '', { ...emptyRule, kind: 'dashboard' }));
on('node-route-edit', (id, b) => {
  const ctx = active(b);
  edit(ctx, id, item(ctx, id).rule);
});
onChange('node-kind', (kind, el) => {
  const f = el.form;
  const entry = formState(f);
  const previous = entry.draft;
  const draft = kind === previous.kind ? { ...previous } : { ...emptyRule, kind };
  if (f.elements.enabled.type === 'checkbox') draft.enabled = f.elements.enabled.checked;
  if (f.elements.host) draft.host = f.elements.host.value;
  paint(f.querySelector('[data-node-fields]'), details(entry.ctx, draft, entry.id));
});
onChange('node-effect', (mode, el) => {
  const f = el.form;
  const { ctx, draft } = formState(f);
  const holder = f.querySelector('[data-node-behavior]');
  if (mode === 'redirect') {
    paint(holder, html`${redirectField(draft)}`);
  } else if (!f.elements.namedItem('target')) {
    paint(holder, forwarding(ctx, { ...draft, kind: 'http' }));
  }
});
onChange('node-target', (value, el) => {
  const f = el.form;
  const { ctx } = formState(f);
  const target = targetChoices(ctx, f.elements.kind.value).find((t) => t.id === value);
  paint(f.elements.port, html`${ports(target, 0)}`);
});
onForm('node-route-edit', async (data, f) => {
  const { ctx, id } = formState(f);
  const rule = routeDraft(ctx.view, data, id ? item(ctx, id).rule : null);
  if (ctx.project && (rule.kind !== 'reality' || rule.target !== 'app:' + ctx.project.id))
    throw stale();
  return preview(ctx, { op: 'save', id, rule }, f);
});
on('node-route-toggle', (id, b) => {
  const ctx = active(b);
  const rule = item(ctx, id).rule;
  return preview(ctx, { op: 'save', id, rule: { ...rule, enabled: !rule.enabled } }, b);
});
on('node-route-delete', (id, b) => preview(active(b), { op: 'delete', id }, b));
on('node-route-revoke', (id, b) => preview(active(b), { op: 'revoke', id }, b));

function grantDialog(ctx, services, draft = {}) {
  if (!canGrant(ctx) || !ctx.view.external_enabled) throw stale();
  dialog(
    header(ctx, phrase('node_routes.grant')),
    form(
      'node-route-grant',
      html` <p>${phrase('node_routes.grant_help')}</p>
        ${services.length ? select('service', phrase('services.service'), [['', phrase('node_routes.manual')], ...services.map((id) => [id, id])], draft.target, 'node-service') : ''}
        ${field('target', phrase('node_routes.grant_name'), draft.target || '', { required: true, maxLength: 215 })}
        <small>${phrase('node_routes.grant_format')}</small>
        <div class="node-route-filters">
          ${select(
            'protocol',
            phrase('node_routes.protocol'),
            [
              ['tcp', 'TCP'],
              ['udp', 'UDP'],
            ],
            draft.protocol || 'tcp',
          )}
          ${field('port', phrase('gateway.internal'), draft.port || '', { type: 'number', required: true, min: 1, max: 65535 })}
        </div>
        ${button('close', phrase('action.cancel'))}<small role="status"></small>`,
      phrase('node_routes.review'),
    ),
  );
  const f = bindForm('node-route-grant', { ctx, services });
  f.elements.target.oninput = () => {
    if (f.elements.service) f.elements.service.value = '';
  };
  (f.elements.service || f.elements.target).focus();
}
on('node-route-grant', async (_, b) => {
  const ctx = active(b);
  if (!canGrant(ctx) || !ctx.view.external_enabled) throw stale();
  const reply = await call('services', {}, AbortSignal.timeout(6000), ctx.node).catch(() => null);
  if (!current(ctx) || !b.isConnected || $('#modal').open) return;
  const services = (reply?.items || [])
    .filter((s) => !s.managed_by && s.running)
    .map((s) =>
      s.id?.startsWith('systemd:') && !s.id.endsWith('.service') ? s.id + '.service' : s.id,
    )
    .filter(serviceId);
  grantDialog(ctx, [...new Set(services)]);
});
onChange('node-service', (id, el) => {
  const f = el.form;
  formState(f);
  f.elements.target.value = id;
  if (id.startsWith('systemd:')) f.elements.protocol.value = 'tcp';
  if (!id) f.elements.target.focus();
});
onForm('node-route-grant', (data, f) => preview(formState(f).ctx, grantChange(data), f));

// Receipts are scoped to one signed-in browser tab, actor, node and action.
// Restored data is only for a read via traefik-result. No write handler
// consumes it, and neither credentials nor entire server replies are saved.
const requestPrefix = 'arivo-route-request:';
const sessionPrefix = () =>
  requestPrefix + JSON.stringify([receiptScope(), state.owner, state.member]) + ':';
const checks = new Map();
const keyFor = (ctx, dashboard = false) => sessionPrefix() + JSON.stringify([ctx.node, dashboard]);
const uuid = (id) => nonempty(id) && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(id);
const validPlanToken = (plan) =>
  nonempty(plan) && uuid(plan.slice(0, 36)) && revisionId(plan.slice(36));
function storedChange(change) {
  const { op, id, rule } = change;
  if (op === 'grant') return grantChange(change);
  if (op === 'delete' || op === 'revoke') return uuid(id) ? { op, id } : null;
  if (op !== 'save' || (id !== '' && !uuid(id)) || !Object.hasOwn(kinds, rule.kind)) return null;
  const draft = {};
  for (const [key, base] of Object.entries(emptyRule)) {
    const value = rule[key];
    if (
      typeof value !== typeof base ||
      (typeof base === 'number' && value !== 0 && !validPort(value))
    )
      return null;
    draft[key] = value;
  }
  if (draft.host && parseNames(draft.host)[0] !== draft.host) return null;
  if (draft.path) pathPrefix(draft.path);
  if (draft.redirect) pathPrefix(draft.redirect);
  if (draft.landing && !instance(draft.landing)) return null;
  if (
    draft.target &&
    !(draft.target.startsWith('app:') && instance(draft.target.slice(4))) &&
    !(draft.target.startsWith('grant:') && uuid(draft.target.slice(6)))
  )
    return null;
  return { op, id, rule: draft };
}
function receiptData(data, dashboard) {
  const { request_id, confirm, expected, revision, change, expires, plan } = data.payload;
  if (!uuid(request_id) || confirm !== true) throw stale();
  if (dashboard) {
    if (typeof expected !== 'boolean') throw stale();
    return { payload: { request_id, confirm, expected, enabled: !expected } };
  }
  if (!revisionId(revision) || !Number.isSafeInteger(expires) || !validPlanToken(plan))
    throw stale();
  const safe = storedChange(change);
  if (!safe || !equal(change, safe)) throw stale();
  const { plannedTarget } = data;
  if (plannedTarget !== undefined) targetCode(plannedTarget, safe.rule);
  return { payload: { request_id, confirm, revision, change: safe, expires, plan }, plannedTarget };
}
export function pendingReceipt(node, dashboard = false) {
  const key = keyFor({ node }, dashboard);
  if (checks.has(key)) return checks.get(key);
  if (!receiptScope()) return null;
  try {
    const raw = sessionStorage.getItem(key);
    if (!raw) return null;
    if (raw.length > 4096) throw stale();
    const stored = JSON.parse(raw);
    if (stored.node !== node || stored.dashboard !== dashboard) throw stale();
    const check = { ...receiptData(stored, dashboard), running: true };
    checks.set(key, check);
    return check;
  } catch {
    return null;
  }
}
function pendingRequest(node) {
  return pendingReceipt(node)?.payload.request_id;
}
export function rememberReceipt(ctx, check, dashboard = false) {
  const key = keyFor(ctx, dashboard);
  if (check) checks.set(key, check);
  else checks.delete(key);
  try {
    if (check && receiptScope()) {
      const data = receiptData(check, dashboard);
      sessionStorage.setItem(key, JSON.stringify({ node: ctx.node, dashboard, ...data }));
    } else sessionStorage.removeItem(key);
  } catch {
    /* The current page can still check its in-memory request. */
  }
}
function clearReceipts(keep) {
  const staleKey = (key) => key.startsWith(requestPrefix) && !(keep && key.startsWith(keep));
  for (const key of checks.keys()) if (staleKey(key)) checks.delete(key);
  try {
    for (const key of Object.keys(sessionStorage))
      if (staleKey(key)) sessionStorage.removeItem(key);
  } catch {
    /* blocked storage */
  }
}
globalThis.addEventListener?.('session-ended', () => clearReceipts());
globalThis.addEventListener?.('signed-in', () => clearReceipts(sessionPrefix()));
function restoreRequest(ctx) {
  if (!ctx.pending) return;
  const check = checks.get(keyFor(ctx));
  paint(
    ctx.root.querySelector('[data-route-pending]'),
    html`<section class="proxy-callout">
      <div class="grow break" role="status">
        ${phrase(check?.running ? 'node_routes.remaining' : 'node_routes.uncertain')}<small
          >${phrase('node_routes.request')} · ${ctx.pending}</small
        >
      </div>
      ${check ? button('node-route-status', phrase('node_routes.recheck')) : ''}
      ${check?.running ? '' : button('node-route-ack', phrase('action.close'))}
    </section>`,
  );
}
on('node-route-ack', (_, b) => {
  const ctx = active(b);
  if (checks.get(keyFor(ctx))?.running || ctx.pending !== pendingRequest(ctx.node)) throw stale();
  rememberReceipt(ctx, null);
  refresh();
});

function equal(actual, expected) {
  if (actual === expected) return true;
  return (
    !!actual &&
    !!expected &&
    typeof actual === 'object' &&
    typeof expected === 'object' &&
    Object.keys(actual).length === Object.keys(expected).length &&
    Object.keys(expected).every(
      (key) => Object.hasOwn(actual, key) && equal(actual[key], expected[key]),
    )
  );
}

export function checkedPlan(plan, revision, change) {
  if (
    !revisionId(revision) ||
    plan?.revision !== revision ||
    !validPlanToken(plan.plan) ||
    !Number.isSafeInteger(plan.expires) ||
    plan.expires * 1000 <= Date.now() ||
    !equal(plan.change, change) ||
    !Array.isArray(plan.blocked) ||
    !Array.isArray(plan.affected) ||
    !plan.blocked.every(nonempty) ||
    !plan.affected.every(nonempty) ||
    typeof plan.restart !== 'boolean' ||
    (plan.start !== undefined &&
      (typeof plan.start !== 'boolean' || (plan.start && plan.restart))) ||
    !nonempty(plan.summary)
  )
    throw stale();
  if (
    change.rule?.kind === 'reality' &&
    change.rule.enabled &&
    !plan.blocked.length &&
    !plan.target_address
  )
    throw stale();
  if (plan.target_address) targetCode(plan.target_address, change.rule);
  return plan;
}

function changeTitle(ctx, { op, id, rule }) {
  if (op === 'grant') return phrase('node_routes.grant');
  if (op === 'revoke') return phrase('node_routes.revoke');
  if (op === 'delete') return phrase('node_routes.remove');
  if (!rule.enabled && id) return phrase('node_routes.disable');
  if (id && !item(ctx, id).rule.enabled) return phrase('node_routes.enable');
  return phrase(id ? 'node_routes.edit' : 'node_routes.new');
}
function description(ctx, change) {
  const { op, id } = change;
  const grant =
    op === 'revoke' ? ctx.view.grants.find((g) => g.id === id) : op === 'grant' ? change : null;
  if (grant)
    return facts([
      [phrase('services.service'), grant.target],
      [phrase('gateway.internal'), grant.protocol.toUpperCase() + ' · ' + grant.port],
    ]);
  const rule = op === 'delete' ? item(ctx, id).rule : change.rule;
  const target = rule.target.startsWith('grant:')
    ? ctx.view.grants.find((g) => 'grant:' + g.id === rule.target)?.target
    : rule.target.slice(4);
  return facts([
    [phrase('node_routes.kind'), kinds[rule.kind]],
    [phrase('node_routes.match'), dedicated(rule.kind) ? rule.listen : rule.host + rule.path],
    ...(rule.kind === 'dashboard'
      ? [[phrase('node_routes.destination'), ctx.view.panel_domain]]
      : []),
    ...(rule.target
      ? [[phrase('node_routes.destination'), joinText(target || rule.target, ' · ', rule.port)]]
      : []),
    ...(rule.landing ? [[phrase('node_routes.landing'), rule.landing]] : []),
    ...(rule.kind === 'http'
      ? [
          [phrase('node_routes.priority'), rule.priority],
          [
            phrase('node_routes.middleware'),
            rule.redirect
              ? joinText(phrase('node_routes.redirect'), ' → ', rule.redirect)
              : phrase(rule.strip ? 'node_routes.strip' : 'node_routes.forward'),
          ],
        ]
      : []),
    ...(op === 'save'
      ? [[phrase('audit.state'), phrase(rule.enabled ? 'unit.enabled' : 'state.disabled')]]
      : []),
  ]);
}
async function preview(ctx, change, source) {
  if (!allowed(ctx, change)) throw stale();
  const isForm = source.matches('form');
  const activeSource = () =>
    current(ctx) && source.isConnected && (isForm ? visible(source, ctx) : !$('#modal').open);
  const before = isForm ? JSON.stringify([...new FormData(source)]) : '';
  const revision = ctx.view.revision;
  const status = source.querySelector('[role=status]');
  if (status) setText(status, phrase('gateway.loading'));
  let plan;
  try {
    plan = await call('traefik-plan', { revision, change }, AbortSignal.timeout(60000), ctx.node);
  } catch (error) {
    if (activeSource()) throw error;
    return;
  } finally {
    if (status) status.textContent = '';
  }
  if (!activeSource()) return;
  if (isForm && before !== JSON.stringify([...new FormData(source)])) throw stale();
  checkedPlan(plan, revision, change);
  const previous = change.id && change.rule?.kind === 'reality' && item(ctx, change.id);
  if (
    previous?.target_address &&
    previous.rule.target === change.rule.target &&
    plan.target_address &&
    plan.target_address !== previous.target_address
  )
    throw stale();
  const danger = ['delete', 'revoke'].includes(change.op) || change.rule?.enabled === false;
  const effect =
    change.op === 'grant'
      ? phrase('node_routes.grant_help')
      : change.op === 'revoke'
        ? phrase('node_routes.revoke_help')
        : danger
          ? phrase('node_routes.detach')
          : phrase('node_routes.impact');
  dialog(
    header(ctx, changeTitle(ctx, change)),
    form(
      'node-route-apply',
      html` <strong class="break">${displayFields(plan, 'summary').summary}</strong>
        ${description(ctx, change)} ${targetCode(plan.target_address, change.rule)}
        ${change.rule?.kind === 'dashboard' ? html`<p>${phrase('node_routes.alias_hint')}</p>` : ''}
        ${
          plan.affected.length
            ? html`<div>
                <b>${phrase('node_routes.changes')}</b>
                <ul>
                  ${plan.affected.map((s) => html`<li>${s}</li>`)}
                </ul>
              </div>`
            : ''
        }
        <p class="${danger ? 'warn' : ''}">${effect}</p>
        ${plan.restart ? html`<p class="warn">${phrase('node_routes.restart')}</p>` : ''}
        ${
          plan.start === undefined && ctx.view.running !== true && change.op !== 'grant'
            ? html`<p class="warn">${phrase('node_routes.legacy_start')}</p>`
            : ''
        }
        ${
          plan.blocked.length
            ? html`<div role="status" class="warn">
                ${phrase('node_routes.blocked')} ${plan.blocked.map((s) => html`<p>${s}</p>`)}
              </div>`
            : html`<small>${phrase('template_plan.expiry', { time: stamp(plan.expires) })}</small>`
        }
        <div class="actions">
          ${button('close', phrase('action.cancel'))}
          ${isForm ? button('node-route-back', phrase('action.back')) : ''}
        </div>
        <small role="status"></small>`,
      plan.blocked.length ? '' : danger ? changeTitle(ctx, change) : phrase('node_routes.confirm'),
    ),
  );
  const f = bindForm('node-route-apply', { ctx, plan, services: forms.get(source)?.services });
  if (danger) f.querySelector('[type=submit]')?.classList.replace('primary', 'danger');
}
on('node-route-back', (_, b) => {
  const { ctx, plan, services } = formState(b.form);
  if (ctx.busy) throw stale();
  const change = plan.change;
  if (change.op === 'grant') grantDialog(ctx, services, change);
  else edit(ctx, change.id, change.rule);
});

// Reload once, even when the operator closes a still-running request or
// checks its status repeatedly in the same dialog.
function refreshAfterClose(ctx) {
  $('#modal').addEventListener(
    'close',
    () => {
      if (current(ctx) && !$('#modal').open) refresh();
    },
    { once: true },
  );
}
function finished(ctx, f, check, reply) {
  const { payload, plannedTarget } = check;
  if (
    reply?.applied !== true ||
    reply.request_id !== payload.request_id ||
    !revisionId(reply.revision) ||
    !nonempty(reply.summary) ||
    plannedTarget !== reply.target_address
  )
    throw stale();
  const origin = targetCode(reply.target_address, payload.change.rule);
  if (!visible(f, ctx) || checks.get(keyFor(ctx)) !== check) return;
  rememberReceipt(ctx, null);
  dialog(
    header(ctx, phrase('node_routes.saved')),
    html`<div class="col node-route-section" data-route-complete>
      <p role="status">${displayFields(reply, 'summary').summary}</p>
      ${origin} ${button('close', phrase('node_routes.close'))}
    </div>`,
  );
}
function refused(ctx, f, check, error) {
  if (!visible(f, ctx) || checks.get(keyFor(ctx)) !== check) return;
  rememberReceipt(ctx, null);
  dialog(
    header(ctx, phrase('gateway.refused')),
    html`<p role="alert" class="error">${errorText(error)}</p>
      ${button('close', phrase('node_routes.close'))}`,
  );
}
function uncertain(ctx, check) {
  dialog(
    header(ctx, phrase('gateway.timeout')),
    form(
      'node-route-result',
      html` <p role="status">
          ${phrase(check.running ? 'node_routes.remaining' : 'node_routes.uncertain')}
        </p>
        <small class="break">${phrase('node_routes.request')} · ${check.payload.request_id}</small>
        ${button('close', phrase('node_routes.close'))}`,
      phrase('node_routes.recheck'),
    ),
  );
  return bindForm('node-route-result', { ctx, check });
}
async function reconcile(ctx, f, check) {
  if (checks.get(keyFor(ctx)) !== check || check.reading) throw stale();
  check.reading = true;
  const submit = f.querySelector('[type=submit]');
  submit.disabled = true;
  let response;
  try {
    response = await call(
      'traefik-result',
      { payload: check.payload },
      AbortSignal.timeout(15000),
      ctx.node,
    );
    if (response?.state === 'done') return finished(ctx, f, check, response.result);
  } catch {
    /* No authoritative reply. Do not retry the write. */
  } finally {
    check.reading = false;
    submit.disabled = false;
  }
  if (response?.state === 'failed')
    return refused(ctx, f, check, responseError(response, phrase('gateway.refused')));
  check.running = response?.state === 'running';
  if (visible(f, ctx) && checks.get(keyFor(ctx)) === check) uncertain(ctx, check);
}
on('node-route-status', (_, b) => {
  const ctx = active(b);
  const check = checks.get(keyFor(ctx));
  if (!check || check.payload.request_id !== ctx.pending || check.reading) throw stale();
  const f = uncertain(ctx, check);
  refreshAfterClose(ctx);
  return reconcile(ctx, f, check);
});
onForm('node-route-result', (_, f) => {
  const { ctx, check } = formState(f);
  return reconcile(ctx, f, check);
});
onForm('node-route-apply', async (_, f) => {
  const { ctx, plan } = formState(f);
  const { revision, change, expires } = plan;
  if (
    plan.blocked.length ||
    pendingRequest(ctx.node) ||
    !allowed(ctx, change) ||
    ctx.view.revision !== revision ||
    Date.now() >= expires * 1000
  )
    throw stale();
  const payload = {
    revision,
    change,
    expires,
    plan: plan.plan,
    confirm: true,
    request_id: requestId(),
  };
  ctx.busy = true;
  f.querySelectorAll('button:not([data-action=close])').forEach((el) => (el.disabled = true));
  setText(f.querySelector('[role=status]'), phrase('release.saving'));
  const check = { payload, plannedTarget: plan.target_address, running: true };
  rememberReceipt(ctx, check);
  refreshAfterClose(ctx);
  try {
    const reply = await mutate('traefik-apply', payload, ctx.node, {
      requestId: payload.request_id,
      signal: AbortSignal.timeout(90000),
    });
    finished(ctx, f, check, reply);
  } catch (error) {
    if (
      error.apiError &&
      error.status >= 400 &&
      error.status < 500 &&
      ![408, 429].includes(error.status) &&
      !error.unknownOutcome
    ) {
      refused(ctx, f, check, error);
    } else if (visible(f, ctx)) await reconcile(ctx, f, check);
  }
});
