import { phrase, eventCaption, separateText } from './language.js';
import { listText } from './format.js';
import { $, html, paint, button, icon, on, dialog, stamp, empty } from './components.js';
import { state, call, panel } from './client.js';
import { nodeName } from './targets.js';

const labels = {
  pending: phrase('operation.pending'),
  accepted: phrase('operation.accepted'),
  running: phrase('inbox.running'),
  checking: phrase('operation.checking'),
  done: phrase('inbox.done'),
  failed: phrase('state.failed'),
  unknown: phrase('operation.unknown'),
  partial: phrase('operation.partial'),
  cancelled: phrase('operation.cancelled'),
  expired: phrase('inbox.expired'),
  reverted: phrase('operation.reverted'),
  skipped: phrase('operation.skipped'),
  rejected: phrase('inbox.rejected'),
  waiting: phrase('delivery.waiting'),
  paused: phrase('operation.paused'),
};
const actions = {
  deploy: phrase('inbox.deploy'),
  lifecycle: phrase('operation.lifecycle'),
  'dependency-apply': phrase('operation.dependency_update'),
  'bind-domains': phrase('operation.domains'),
  'remove-instance': phrase('operation.remove'),
  'service-control': phrase('operation.service'),
  'service-restart': phrase('operation.restart'),
  'backup-create': phrase('inbox.backup'),
  'backup-verify': phrase('operation.verify'),
  'template-apply': phrase('operation.template'),
  'cleanup-run': phrase('grant.cleanup'),
  'package-upgrade': phrase('operation.upgrade'),
  'package-install': phrase('operation.install'),
  'server-reboot': phrase('grant.reboot'),
  update: phrase('operation.update'),
};
const serviceActions = new Map([
  ['start', phrase('server.services.start')],
  ['stop', phrase('server.services.stop')],
  ['restart', phrase('server.services.restart')],
  ['check', phrase('server.services.check')],
  ['update', phrase('server.services.image')],
]);

export function operationCaption(row) {
  if (row.operation === 'node.service-control' || row.operation === 'service-control') {
    const action = row.summary?.action;
    if (action === 'update' && row.summary.project === true)
      return phrase('server.services.compose');
    if (serviceActions.has(action)) return serviceActions.get(action);
  }
  return typeof row.title_key === 'string' && row.title_key.startsWith('server.op.')
    ? phrase(row.title_key)
    : null;
}

export function imageUpdateWarning(result) {
  if (!Number.isSafeInteger(result?.updated) || result.updated < 1) return null;
  const kept = Array.isArray(result.retained) ? result.retained.length > 0 : result.backup_retained;
  if (kept === false) return null;
  return phrase(kept === true ? 'version.backup_kept' : 'version.backup_unknown');
}

const uncertain = ['failed', 'unknown', 'partial', 'reverted', 'cancelled', 'skipped', 'paused'];
const serverName = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });

export function operationButton() {
  return html`<button
    class="icon operationButton"
    type="button"
    aria-label="${phrase('operation.title')}"
    title="${phrase('operation.title')}"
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
      ${phrase(steps.some((s) => uncertain.includes(s.state)) ? 'operation.recheck' : 'operation.progress', { count, total: steps.length })}
    </summary>
    ${steps.map((s) => html`<div>${s.name || serverName(s.node || s.id)} · ${labels[s.state] || phrase('operation.unconfirmed')}</div>`)}
  </details>`;
}
function item(row) {
  const key = row.operation_id || row.id;
  const caption = eventCaption(row) || operationCaption(row);
  const title = caption || row.title || actions[row.operation] || phrase('inbox.job');
  const warning =
    (row.operation === 'node.service-control' || row.operation === 'service-control') &&
    row.state === 'done' &&
    (row.summary?.action === undefined || row.summary.action === 'update') &&
    imageUpdateWarning(row.operation === 'service-control' ? row.summary : row.result);
  return html`<article class="card pad col tight" data-operation="${key}">
    <div class="spread wrap">
      <b class="break"
        >${title}${!caption && row.title ? html` <small>${phrase('language.original')}</small>` : ''}</b
      ><span class="${uncertain.includes(row.state) ? 'warn' : ''}"
        >${labels[row.state] || phrase('operation.unconfirmed')}</span
      >
    </div>
    <div class="break">
      ${separateText([row.node && serverName(row.node), row.target === 'server' ? phrase('common.server') : row.target || row.resource].filter(Boolean))}
    </div>
    <small class="break"
      >${row.finished ? phrase('operation.finished', { time: stamp(row.finished) }) : row.started || row.created ? phrase('operation.started', { time: stamp(row.started || row.created) }) : ''}
      ${key ? ' · ' + key : ''}</small
    >
    ${warning ? html`<small class="warn break">${warning}</small>` : ''}
    ${row.state === 'unknown' ? html`<small>${phrase('operation.uncertain')}</small>` : ''}
    ${row.can_decide ? button('inbox', phrase('operation.approvals'), { id: 'pending' }) : ''}
    ${row.node && row.target && row.target !== 'server' ? button('operation-target', phrase('operation.target'), { id: JSON.stringify([row.node, row.target, row.container]) }) : ''}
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

export function showServiceReceipt(reply) {
  dialog(
    phrase('operation.title'),
    html`<div class="col">
      ${item(reply)} ${button('operation-center', phrase('operation.check'), { symbol: 'rotate' })}
    </div>`,
  );
}

async function open() {
  dialog(
    phrase('operation.title'),
    html`<div id="operation-list" class="col" aria-busy="true">
      ${phrase('operation.loading')}
    </div>`,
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
    read(phrase('inbox.title'), panel('inbox')),
    own
      ? read(phrase('operation.jobs'), call('deployment-tasks', { recent: true }, undefined, node))
      : null,
    own ? read(phrase('operation.panel'), panel('release')) : null,
    own ? read(phrase('navigation.placement'), panel('placements')) : null,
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
        <small class="break">${phrase('operation.readonly', { server: serverName(node) })}</small>
        ${button('operation-center', phrase('operation.check'), { symbol: 'rotate' })}
      </div>
      ${unavailable.length ? html`<small class="warn">${phrase('operation.unavailable', { items: listText(unavailable) })}</small>` : ''}
      ${release?.plan?.steps?.length ? html`<div class="card pad col tight"><b>Arivo ${release.plan.version}</b>${progress(release.plan.steps)}${button('go', phrase('operation.updates'), { id: 'updates' })}</div>` : ''}
      ${recent.map((plan) => html`<div class="card pad col tight"><b class="break">${plan.instance}</b>${progress(plan.targets)}${button('placement-detail', phrase('operation.placement'), { id: plan.id })}</div>`)}
      ${entries.length ? entries.map(item) : !recent.length && !release?.plan ? empty(phrase('operation.empty')) : ''}`,
  );
  marker.removeAttribute('aria-busy');
}
on('operation-center', open);
