import {
  displayFields,
  separateText,
  phrase,
  setText,
  joinText,
  MessageError,
  errorText,
} from './language.js';
import { searchKey } from './format.js';
import {
  $,
  html,
  paint,
  field,
  dialog,
  form,
  button,
  primary,
  stamp,
  toast,
  empty,
  facts,
  on,
  onForm,
} from './components.js';
import { state, call, mutate, requestId, panel, signedIn } from './client.js';
import { instanceState } from './instance-state.js';
import { nodeName } from './targets.js';

const providers = { outline: 'Outline', headscale: 'Headscale' };
const labels = {
  'issue-key': phrase('clients.issue'),
  'revoke-key': phrase('clients.revoke'),
  'add-user': phrase('clients.create'),
  invite: phrase('clients.invite'),
  'expire-invite': phrase('clients.expire'),
  disconnect: phrase('clients.disconnect'),
};
const operation = (action) =>
  ['invite', 'issue-key'].includes(action)
    ? 'client-issue'
    : action === 'add-user'
      ? 'client-user'
      : 'client-revoke';
const states = {
  active: phrase('clients.active'),
  used: phrase('clients.used'),
  expired: phrase('inbox.expired'),
  online: phrase('state.online'),
  offline: phrase('clients.offline'),
};
const contexts = new WeakMap();
const restricted = () => state.member && state.access?.role !== 'owner';
const server = (node) => nodeName(state.nodes.find((n) => n.id === node) || { id: node });
const key = ({ provider, id }) => provider + '|' + id;
const identity = (ctx) =>
  html`<div class="client-identity">
    <b>${providers[ctx.provider]} · ${ctx.id}</b
    ><small>${server(ctx.node)}${ctx.endpoint ? ' · ' + ctx.endpoint : ''}</small>
  </div>`;
const present = (ctx, anchor) =>
  anchor?.isConnected &&
  anchor.closest('dialog[open]') &&
  state.node === ctx.node &&
  state.owner === ctx.owner &&
  state.member === ctx.member;
const back = (ctx) => button('client-open', phrase('clients.back'), { id: key(ctx) });

function permitted(ctx, name) {
  if (!restricted()) return true;
  const [project, instance] = ctx.id.split(':');
  const grants = [state.access?.policy, ...(state.access?.groups || []).map((g) => g.policy)];
  return grants.some((p) => {
    if (
      !p ||
      !p.targets.some(
        (t) =>
          t.node === ctx.node &&
          (!t.project || (t.project === project && (!t.instance || t.instance === instance))),
      )
    )
      return false;
    if (p.templates?.length && !p.templates.includes(ctx.provider)) return false;
    const mode = (op) => {
      const action = 'node.' + op;
      if (!p.operations.includes(action)) return 'deny';
      const rules = p.rules.filter((rule) => rule.operation === action && rule.node === ctx.node);
      const rule =
        rules.find((rule) => rule.resource === ctx.id) || rules.find((rule) => !rule.resource);
      return rule?.mode || (['client-list', 'client-plan'].includes(op) ? 'allow' : p.mode);
    };
    return (
      mode('client-list') === 'allow' &&
      (name === 'client-list' || (mode('client-plan') === 'allow' && mode(name) !== 'deny'))
    );
  });
}

export function supportsClients(node = state.nodes.find((n) => n.id === state.node)) {
  return !!node?.local || (node?.control !== false && !/^0\.(?:\d|1[0-6])\./.test(node?.version));
}

// A lost one-time response must not be retried. Store only the node and
// instance needing reconciliation, scoped to this signed-in browser tab.
const pendingDeliveries = new Map();
const reviewKey = 'arivo-client-review';
const reviewId = (node, id) => JSON.stringify([node, id]);
const lostHint = phrase('clients.lost');
function rememberDeliveries() {
  try {
    if (pendingDeliveries.size)
      sessionStorage.setItem(reviewKey, JSON.stringify([...pendingDeliveries.keys()]));
    else sessionStorage.removeItem(reviewKey);
  } catch {
    /* In-memory warnings still work. */
  }
}
if (signedIn()) {
  try {
    const list = JSON.parse(sessionStorage.getItem(reviewKey) || '[]');
    if (Array.isArray(list))
      for (const id of list.slice(-64))
        if (typeof id === 'string' && id.length <= 300)
          pendingDeliveries.set(id, { waiting: false });
  } catch {
    /* Ignore incomplete browser state. */
  }
}
globalThis.addEventListener?.('session-ended', () => {
  pendingDeliveries.clear();
  rememberDeliveries();
});

export function watchClientIssue(node, id, anchor) {
  const key = reviewId(node, id);
  if (pendingDeliveries.has(key)) throw new MessageError(lostHint);
  const marker = { waiting: true };
  pendingDeliveries.set(key, marker);
  rememberDeliveries();
  const original = state.node;
  const dialog = $('#modal');
  const status = document.createElement('p');
  status.setAttribute('role', 'status');
  status.className = 'warn';
  setText(status, phrase('clients.sending'));
  anchor.closest('form,.col').prepend(status);
  const warn = () => {
    if (pendingDeliveries.get(key) === marker && signedIn())
      toast(joinText(server(node), ' · ', id, '. ', lostHint));
  };
  dialog.addEventListener('close', warn, { once: true });
  return (issued) => {
    dialog.removeEventListener('close', warn);
    if (pendingDeliveries.get(key) !== marker || !signedIn()) return false;
    marker.waiting = false;
    const visible = anchor.isConnected && dialog.open && state.node === original;
    if (
      visible &&
      issued?.id === id &&
      issued.credential &&
      Object.hasOwn(providers, issued.provider)
    ) {
      pendingDeliveries.delete(key);
      rememberDeliveries();
      return true;
    }
    if (!visible) warn();
    return false;
  };
}

function localBlock(node) {
  if (node?.online === false) return phrase('clients.no_agent');
  if (node?.control === false) return phrase('clients.observer');
  const features = node?.snapshot?.privileges?.enabled;
  if (node?.clients_enabled === false || (Array.isArray(features) && !features.includes('clients')))
    return restricted()
      ? phrase('clients.blocked')
      : phrase('clients.enable', { command: 'sudo arivo settings --enable clients' });
  return '';
}

export async function refreshClientNode(project, signal) {
  if (!Object.hasOwn(providers, project.template) || restricted()) return;
  const node = state.node;
  const list = await panel('nodes', {}, signal).catch(() => null);
  if (signal.aborted || node !== state.node || !Array.isArray(list)) return;
  const next = list.find((n) => n.id === node);
  const target = state.nodes.find((n) => n.id === node);
  if (target) Object.assign(target, next || { online: false });
}

export function clientButton(p, label = phrase('clients.title')) {
  const ctx = { id: p.id, provider: p.template, node: state.node };
  const node = state.nodes.find((n) => n.id === state.node);
  if (!Object.hasOwn(providers, p.template)) {
    if (!restricted() && ['wg-easy', 'amneziawg', '3x-ui'].includes(p.template))
      return html`<small>${phrase('clients.provider_panel')}</small>`;
    return '';
  }
  if (!permitted(ctx, 'client-list')) return '';
  const provider = providers[p.template];
  const status = instanceState(p);
  const reason =
    localBlock(node) ||
    (!supportsClients(node)
      ? phrase('clients.upgrade')
      : status === 'stopped'
        ? phrase('clients.start', { provider })
        : status === 'recovery'
          ? phrase('clients.recover')
          : status === 'unknown'
            ? phrase('clients.running_unknown')
            : '');
  if (reason)
    return html`<div class="col" data-client-block>
      <b>${phrase('clients.title')} · ${provider}</b>
      <small class="break">${reason}</small>
      <div class="actions">
        ${!restricted() && !supportsClients(node) && !localBlock(node) ? button('arivo-versions', phrase('inbox.panel')) : ''}
        ${button('retry', phrase('services.refresh'), { symbol: 'rotate' })}
      </div>
    </div>`;
  return html`<div class="client-entry">
    ${button('client-open', joinText(label, ' · ', provider), { id: key(ctx), symbol: 'security', title: joinText(label, ' · ', provider, ' · ', p.id) })}
    <small
      >${provider === 'Outline' ? phrase('clients.outline') : phrase('clients.headscale')}</small
    >
  </div>`;
}
function actionButton(ctx, action, entry) {
  const op = operation(action);
  if (
    !permitted(ctx, op) ||
    (op === 'client-issue' &&
      (ctx.issueBlocked || pendingDeliveries.has(reviewId(ctx.node, ctx.id)))) ||
    (op === 'client-user' && ctx.full)
  )
    return '';
  const title = labels[action];
  return button('client-command', title, {
    id: entry?.target || action,
    kind: op === 'client-revoke' ? 'danger' : entry ? '' : 'primary',
    title: entry ? joinText(title, ' · ', entry.title) : title,
  });
}
function section(ctx, kind, label, hint, query) {
  const all = ctx.entries.filter((v) => v.kind === kind);
  const selected = all.filter((v) =>
    searchKey([v.title, v.subject, v.reference].join(' ')).includes(query),
  );
  if (query && !selected.length) return '';
  return html`<section class="client-group">
    <div class="spread wrap">
      <h3>${label} · ${selected.length}</h3>
      ${kind === 'key' ? actionButton(ctx, 'issue-key') : kind === 'user' ? actionButton(ctx, 'add-user') : ''}
    </div>
    ${
      selected.length
        ? selected.map(
            (v) =>
              html`<article class="client-row">
                <div>
                  <b>${v.title}</b
                  ><small
                    >${separateText([v.subject, v.reference === v.title ? '' : v.reference].filter(Boolean))}</small
                  >
                  ${kind === 'user' ? '' : html`<small>${states[v.state] || phrase('clients.unknown')}${v.expires ? joinText(' · ', stamp(v.expires)) : ''}</small>`}
                </div>
                ${Object.hasOwn(labels, v.action) ? actionButton(ctx, v.action, v) : ''}
              </article>`,
          )
        : html`<small>${hint}</small>`
    }
  </section>`;
}

function contents(ctx, query) {
  const sections = (
    ctx.provider === 'outline'
      ? [section(ctx, 'key', phrase('clients.keys'), phrase('clients.no_keys'), query)]
      : [
          section(ctx, 'user', phrase('clients.users'), phrase('clients.no_users'), query),
          section(ctx, 'invite', phrase('clients.invites'), phrase('clients.time_limit'), query),
          section(ctx, 'node', phrase('clients.nodes'), phrase('clients.no_devices'), query),
        ]
  ).filter(Boolean);
  return html`${sections.length ? sections : empty(phrase('clients.no_match'))}`;
}

on('client-open', (value) => openClients(value, 0));
on('client-page', (position) => {
  const ctx = contexts.get($('#client-directory'));
  if (ctx) return openClients(key(ctx), Number(position));
});
on('client-reconciled', async (_, b) => {
  const ctx = contexts.get($('#client-directory'));
  if (!ctx || !present(ctx, b)) return;
  const k = reviewId(ctx.node, ctx.id);
  if (pendingDeliveries.get(k)?.waiting) throw new MessageError(phrase('clients.wait'));
  pendingDeliveries.delete(k);
  rememberDeliveries();
  await openClients(key(ctx), 0);
});
async function openClients(value, offset) {
  const [provider, id] = value.split('|');
  if (!Object.hasOwn(providers, provider) || !id) return;
  const ctx = { id, provider, node: state.node, owner: state.owner, member: state.member };
  const denial = localBlock(state.nodes.find((n) => n.id === ctx.node));
  if (denial || !permitted(ctx, 'client-list'))
    throw new MessageError(denial || phrase('clients.denied'));
  dialog(
    phrase('clients.title'),
    html`<div class="col" id="client-directory">
      ${identity(ctx)}<span role="status">${phrase('clients.loading')}</span>
    </div>`,
  );
  const anchor = $('#client-directory');
  try {
    const data = await call(
      'client-list',
      { id, ...(offset ? { offset } : {}) },
      undefined,
      ctx.node,
    );
    if (!present(ctx, anchor)) return;
    if (data.id !== id || data.provider !== provider || !Array.isArray(data.entries))
      throw new MessageError(phrase('clients.partial'));
    const full = data.capacity_reached === true;
    const issueBlocked = full || data.issue_allowed === false || !!data.issue_blocked;
    Object.assign(ctx, {
      endpoint: data.endpoint,
      local: data.local === true,
      full,
      entries: data.entries.map((row) => displayFields(row, 'subject')),
      issueBlocked,
      blocked: full
        ? phrase('server.client.full')
        : issueBlocked
          ? displayFields(data, 'issue_blocked').issue_blocked || phrase('clients.partial')
          : '',
    });
    contexts.set(anchor, ctx);
    const missed = pendingDeliveries.get(reviewId(ctx.node, id));
    paint(
      anchor,
      html`${identity(ctx)}
        <small
          >${provider === 'outline' ? phrase('clients.key_help') : phrase('clients.invite_help')}</small
        >
        ${data.local ? html`<small class="warn">${phrase('clients.local')}</small>` : ''}
        ${ctx.blocked ? html`<small class="warn">${ctx.blocked}</small>` : ''}
        ${
          missed
            ? html`<div role="alert" data-client-unconfirmed class="client-failure">
                <b>${phrase('clients.review')}</b>
                <p>${lostHint}</p>
                ${missed.waiting ? html`<small>${phrase('clients.pending')}</small>` : button('client-reconciled', phrase('clients.checked'))}
              </div>`
            : ''
        }
        ${ctx.entries.length > 5 ? field('client-filter', offset || data.next_offset != null ? phrase('clients.page') : phrase('clients.search'), '', { type: 'search' }) : ''}
        <div id="client-entries" class="col">${contents(ctx, '')}</div>
        ${
          offset || data.next_offset != null
            ? html`<div class="actions wrap">
                ${offset ? button('client-page', phrase('action.back'), { id: String(Math.max(0, offset - 256)) }) : ''}
                <small
                  >${phrase('clients.range', { first: offset + 1, last: offset + ctx.entries.length, total: data.total })}</small
                >
                ${data.next_offset != null ? button('client-page', phrase('clients.next'), { id: String(data.next_offset) }) : ''}
              </div>`
            : ''
        }
        <div class="actions">
          ${button('client-open', phrase('action.refresh'), { id: value, symbol: 'rotate' })}
        </div> `,
    );
    const filter = anchor.querySelector('[name=client-filter]');
    if (filter)
      filter.oninput = () =>
        paint('#client-entries', contents(ctx, searchKey(filter.value.trim())));
  } catch (error) {
    if (!present(ctx, anchor)) return;
    paint(
      anchor,
      html`${identity(ctx)}
        <div role="alert" class="client-failure">
          <b>${phrase('clients.load_failed')}</b>
          <p>${error.code === 'unknown_operation' ? phrase('clients.update') : errorText(error)}</p>
        </div>
        ${button('client-open', phrase('clients.retry'), { id: value })}`,
    );
  }
}

on('client-command', async (id, b) => {
  const ctx = contexts.get($('#client-directory'));
  if (!ctx || !present(ctx, b)) return;
  if (['issue-key', 'add-user'].includes(id)) {
    const user = id === 'add-user';
    dialog(
      labels[id],
      form(
        'client-editor',
        html`${identity(ctx)}
          ${field('name', user ? phrase('clients.username') : phrase('clients.recipient'), '', { required: true, autocomplete: 'off', maxLength: 32, placeholder: user ? 'team' : phrase('clients.example') })}
          <small>${user ? phrase('clients.username_help') : phrase('clients.name_help')}</small>
          ${back(ctx)} `,
        phrase('clients.check'),
      ),
    );
    const f = $('[data-form=client-editor]');
    contexts.set(f, { ctx, action: id });
    f.elements.name.focus();
    return;
  }
  const entry = ctx.entries.find((row) => row.target === id);
  if (!entry || !Object.hasOwn(labels, entry.action))
    throw new MessageError(phrase('clients.stale'));
  await review(ctx, { id: ctx.id, action: entry.action, target: id }, b);
});
onForm('client-editor', async (d, f) => {
  const { ctx, action } = contexts.get(f);
  await review(ctx, { id: ctx.id, action, name: d.name.trim() }, f);
});

async function review(ctx, request, anchor) {
  if (!present(ctx, anchor)) throw new MessageError(phrase('clients.moved'));
  const requested = Math.floor(Date.now() / 1000);
  const result = await call('client-plan', request, undefined, ctx.node);
  if (!present(ctx, anchor)) return;
  const op = operation(request.action);
  const deadline =
    result.valid_for == null ? result.prepared + 900 : requested + Math.min(900, result.valid_for);
  if (
    !ctx.endpoint ||
    result.endpoint !== ctx.endpoint ||
    (result.local === true) !== ctx.local ||
    !Number.isSafeInteger(deadline) ||
    deadline * 1000 <= Date.now()
  ) {
    dialog(
      phrase('clients.review_again'),
      html`<div class="col">
        <p role="alert">${phrase('clients.recheck')}</p>
        ${back(ctx)}
      </div>`,
    );
    return;
  }
  if (
    op !== result.operation ||
    result.action !== request.action ||
    result.id !== ctx.id ||
    result.provider !== ctx.provider ||
    !result.plan ||
    !result.prepared
  )
    throw new MessageError(phrase('clients.changed'));
  const revoke = op === 'client-revoke';
  const display = displayFields(result, 'title', 'recipient', 'impact');
  dialog(
    phrase('clients.review_action'),
    form(
      'client-apply',
      html`
        ${identity(ctx)}
        <div class="grant-review">
          <b>${display.title}</b><span>${display.recipient}</span>
          <span>${display.impact}</span>
        </div>
        ${result.local && !revoke ? html`<small class="warn">${phrase('clients.external_blocked')}</small>` : ''}
        ${
          revoke
            ? html`<label class="row"
                ><input type="checkbox" class="switch" name="verified" required />
                <span>${phrase('clients.acknowledge')}</span></label
              >`
            : ''
        }
        ${restricted() ? html`<small>${phrase('clients.owner')}</small>` : ''}
        <small>${phrase('clients.confirm_until', { time: stamp(deadline) })}</small>
        ${back(ctx)}
      `,
      restricted() ? phrase('clients.send') : labels[request.action],
    ),
  );
  const f = $('[data-form=client-apply]');
  contexts.set(f, {
    ctx,
    op,
    request,
    plan: result.plan,
    prepared: result.prepared,
    uuid: requestId(),
    deadline,
  });
  expireApproval(f, deadline);
}
export function expireApproval(container, deadline) {
  const expire = () => {
    if (!container.isConnected) return;
    for (const b of container.querySelectorAll('button[type=submit],[data-action=decide-yes]'))
      b.disabled = true;
    const notice = container.querySelector('[role=alert]') || document.createElement('p');
    notice.setAttribute('role', 'alert');
    setText(notice, phrase('clients.time_out'));
    if (!notice.isConnected) container.append(notice);
  };
  if (deadline * 1000 <= Date.now()) {
    expire();
    return;
  }
  const alarm = setTimeout(expire, deadline * 1000 - Date.now());
  $('#modal')?.addEventListener('close', () => clearTimeout(alarm), { once: true });
}
onForm('client-apply', async (d, f) => {
  const { ctx, op, request, plan, prepared, uuid, deadline } = contexts.get(f);
  if (Date.now() >= deadline * 1000) throw new MessageError(phrase('clients.expired'));
  if (!present(ctx, f) || !permitted(ctx, op)) throw new MessageError(phrase('clients.reopen'));
  if (op === 'client-revoke' && !d.verified)
    throw new MessageError(phrase('clients.check_recipient'));
  const track =
    op === 'client-issue' && !restricted() ? watchClientIssue(ctx.node, ctx.id, f) : null;
  let result;
  try {
    result = await mutate(op, { ...request, plan, prepared, confirm: true }, ctx.node, {
      requestId: uuid,
    });
  } catch (error) {
    track?.(null);
    if (!present(ctx, f)) return;
    dialog(
      phrase('inbox.unknown'),
      html`<div class="col">
        ${identity(ctx)}
        <p role="alert">${error.apiError ? errorText(error) : phrase('clients.uncertain')}</p>
        <p>
          ${phrase('clients.verify')}
          ${op === 'client-issue' ? phrase('clients.lost_key') : phrase('clients.check_state')}
        </p>
        ${back(ctx)}
      </div>`,
    );
    return;
  }
  const reveal = track?.(result.one_time);
  if (!present(ctx, f)) return;
  if (reveal) return showClientSecret(result.one_time, ctx.node);
  const pending = result.state === 'pending';
  const message = pending
    ? phrase('clients.requested')
    : result.repeat || op === 'client-issue'
      ? phrase('clients.unavailable')
      : result.applied
        ? {
            disconnect: phrase('clients.disconnected'),
            'expire-invite': phrase('clients.revoked'),
            'add-user': phrase('clients.created'),
            'revoke-key': phrase('clients.key_revoked'),
          }[request.action]
        : phrase('clients.refresh');
  dialog(
    pending ? phrase('operation.pending') : phrase('audit.result'),
    html`<div class="col">
      ${identity(ctx)}
      <p role="status">${message}</p>
      ${back(ctx)}
    </div>`,
  );
});

export function showClientSecret(issued, node) {
  if (restricted() || !issued?.credential || !Object.hasOwn(providers, issued.provider))
    throw new MessageError(phrase('clients.owner_check'));
  const outline = issued.provider === 'outline';
  dialog(
    outline ? phrase('clients.issued') : phrase('clients.ready'),
    html`<div class="col" id="client-delivery">
      ${identity({ ...issued, node })}
      <b class="break">${issued.recipient}</b>
      <small
        >${outline ? phrase('clients.instruction') : phrase('clients.register', { time: stamp(issued.expires) })}</small
      >
      <p>${phrase('clients.copy_now')}</p>
      <label class="field"
        ><span>${outline ? phrase('clients.connection_key') : phrase('fleet.one_time')}</span>
        <textarea
          id="client-secret"
          autocomplete="off"
          spellcheck="false"
          readonly
          rows="4"
        ></textarea>
      </label>
      <small>${phrase('clients.warning')}</small>
      <div class="actions">
        ${button('client-copy', phrase('action.copy'))}${primary('close', phrase('release.done'))}
      </div>
    </div>`,
  );
  const field = $('#client-secret');
  field.value = issued.credential;
  field.select();
}
on('client-copy', async () => {
  const input = $('#client-secret');
  if (!input) return;
  input.select();
  if (!navigator.clipboard) throw new MessageError(phrase('clients.manual_copy'));
  await navigator.clipboard.writeText(input.value);
  toast(phrase('action.copied'));
});
