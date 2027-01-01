import { phrase, MessageError, errorText, setText, joinText } from './language.js';
import { listText, number } from './format.js';
import {
  $,
  html,
  on,
  onChange,
  onForm,
  field,
  select,
  toggle,
  form,
  button,
  primary,
  dialog,
  close,
  card,
  confirmAction,
  toast,
  empty,
  stamp,
  bytes,
  facts,
} from './components.js';
import { state, call, mutate, go, refresh, signedIn, backgroundRefresh } from './client.js';
import { confirmedMutation, review, writeWarning } from './packages.js';
import { nodeName } from './targets.js';
import { allowed } from './member-access.js';
import { accessIssue, accessNote, accessHelp } from './server-access.js';

const label = { local: phrase('backup.local'), s3: 'S3', sftp: phrase('backup.sftp') };
const copyDate = (time) => (time ? stamp(time) : phrase('trigger.not_yet'));
const name = (id) => id.replace(':', ' / ');
const order = (a, b) => b.created - a.created;
const supported = (info) => info.backup_protocol === 2 && info.data_verification === true;
const partialIndex = (info) => info.partial_index || info.unreadable_snapshot;
const upgrade = phrase('backup.upgrade');
const trimWarning = phrase('backup.trim_warning');
const needsReview = (copy) => !!(copy?.uncertain || copy?.indexPending);
const indexWarning = (snapshot) => phrase('backup.recorded', { snapshot });

// Keep a confirmed copy independent of the dialog, but never start a second
// action under a different server selection or a new login in the same tab.
const copies = new Map();
const copyKey = (node, id) => node + '/' + id;
globalThis.addEventListener?.('session-ended', () => copies.clear());
globalThis.addEventListener?.('server-changing', () => {
  for (const copy of copies.values()) copy.switched = true;
});

function updateCopy(copy, message, busy = false) {
  if (copies.get(copy.key) !== copy) return;
  copy.busy = busy;
  copy.message = message;
  if (!message) copies.delete(copy.key);
  if (state.node !== copy.node || !signedIn()) return;
  const notice = $('#backup-progress');
  if (notice?.dataset.id === copy.id && notice.dataset.node === copy.node) {
    notice.hidden = !message;
    setText(notice, message);
    notice.classList.toggle('gold', !busy);
    for (const action of document.querySelectorAll(
      '#view [data-action=backup-start], #view [data-action=backup-restore]',
    ))
      action.disabled = busy || (!!message && needsReview(copy));
  }
}

const unknownOutcome = (error) => error.unknownOutcome || !error.apiError || error.status >= 500;

function notifyCopy(copy, message) {
  if (copy.node !== state.node || !signedIn()) return;
  if (state.route === 'backups' && $('#backup-progress')?.dataset.id === copy.id)
    backgroundRefresh();
  if (!copy.switched && !$('#modal').open) toast(joinText(name(copy.id), ' · ', message));
}

function reviewUnknown(origin, copy) {
  dialog(
    origin.title(phrase('backup.review')),
    html`<p class="break"><b>${name(copy.id)}</b></p>
      <p class="gold break" role="status">${copy.message}</p>
      ${button('backup-finish', phrase('template_plan.list'), { id: copy.id, kind: 'primary' })}`,
  );
  $('#modal [data-action=backup-finish]').focus();
}

function unconfirmed(origin, form, copy) {
  copy.uncertain = true;
  const warning = joinText(
    copy.indexPending ? joinText(indexWarning(copy.snapshot), ' ') : '',
    copy.snapshot ? phrase('backup.verification_unknown') : phrase('backup.creation_unknown'),
  );
  updateCopy(copy, warning);
  if (origin.current(form) && $('#modal').open) reviewUnknown(origin, copy);
  else notifyCopy(copy, warning);
}

// Keep the node and the actual source view, even when the opening button
// lives inside a template dialog which the backup form will replace.
const origins = new WeakMap();
function originOf(action) {
  const { node, owner, member, route, id } = state;
  const hash = location.hash;
  const view = $('#view').firstElementChild;
  const modal = $('#modal');
  const previous = modal.open ? modal.firstElementChild : null;
  const label = nodeName(state.nodes.find((entry) => entry.id === node) || { id: node });
  const current = (el) =>
    signedIn() &&
    view?.isConnected &&
    !view.closest('[inert]') &&
    el?.isConnected &&
    state.owner === owner &&
    state.member === member &&
    state.node === node &&
    state.route === route &&
    state.id === id &&
    location.hash === hash;
  return {
    node,
    current,
    title: (text) =>
      html`<span class="break" data-backup-title
        >${text} · ${label === node ? node : joinText(label, ' (', node, ')')}</span
      >`,
    ready: () => current(action) && (modal.open ? previous === modal.firstElementChild : !previous),
  };
}
function openBackup(origin, title, content) {
  dialog(origin.title(title), content);
  origins.set($('#modal [data-form]'), origin);
}
function submitted(form) {
  const origin = origins.get(form);
  if (!origin?.current(form) || !$('#modal').open) {
    if (form.isConnected) close();
    throw new MessageError(phrase('backup.moved'));
  }
  return origin;
}

function setup(info) {
  if (!info.executor)
    return card(phrase('access.executor'), html`<p>${phrase('backup.executor')}</p>`);
  if (!supported(info) && info.installed)
    return card(
      phrase('team.storage'),
      html`<p class="break">${info.settings?.location || phrase('backup.agent')}</p>`,
    );
  if (!info.installed)
    return card(
      phrase('backup.install'),
      html`<div class="col">
        <p>${phrase('backup.install_help')}</p>
        <div class="actions">
          ${
            accessIssue('packages')
              ? html`<small>${phrase('backup.terminal')}</small
                  >${accessNote(accessIssue('packages'))}`
              : primary('backup-install', phrase('backup.install_restic'), 'plus')
          }
          ${button('backup-rescan', phrase('ssh_key.again'), { symbol: 'rotate' })}
        </div>
      </div>`,
    );
  if (!info.settings)
    return card(
      phrase('backup.choose'),
      html`<div class="col">
        <p>${phrase('backup.choose_help')}</p>
        <div>${primary('backup-setup', phrase('backup.connect'), 'disk')}</div>
      </div>`,
    );
  const s = info.settings;
  return card(
    label[s.kind],
    html`<div class="col">
      <span class="break">${s.location}</span>
      <small>${phrase('backup.cap', { count: s.keep })}</small>
      ${modern(info) ? html`<small>${phrase('backup.retention')}</small>` : ''}
      <div class="actions">
        ${button('backup-read', phrase('services.reload'), { symbol: 'rotate' })}
        ${button('backup-setup', phrase('ssh_key.configure'), { symbol: 'settings' })}
      </div>
    </div>`,
  );
}

function trialCards(info, readOnly) {
  if (!info.trials?.length) return '';
  return card(
    phrase('backup.trials'),
    html`<div class="col">
      ${info.trials.map(
        (t) =>
          html`<div class="spread wrap">
            <div class="col">
              <b>${name(t.id)} · ${stamp(t.created)}</b><code class="break">${t.key}</code>
              <small
                >${
                  t.cleanup_pending ? phrase('backup.cleanup_pending') : phrase('backup.trial_help')
                }</small
              >
            </div>
            ${readOnly ? '' : button('backup-discard', t.cleanup_pending ? phrase('backup.retry_cleanup') : phrase('backup.discard'), { id: t.key, kind: 'danger' })}
          </div>`,
      )}
    </div>`,
  );
}

const pageSize = 6;
const restricted = () => !!state.member && state.access?.role !== 'owner';
const modern = (info) => Array.isArray(info.instances) && !info.incomplete;

async function backupIndex(node, requested, offset, signal) {
  const request = requested ? { id: requested, offset, limit: pageSize } : { limit: pageSize };
  const info = await call('backup-status', request, signal, node);
  if (!Array.isArray(info.instances)) return info;
  let previous = 0;
  let next = info.next_instances_offset;
  while (next != null) {
    if (!Number.isSafeInteger(next) || next <= previous || next > 100000)
      throw new MessageError(phrase('backup.changed'));
    const page = await call(
      'backup-status',
      { ...request, instances_offset: next, limit: 1 },
      signal,
      node,
    );
    info.instances.push(...page.instances);
    previous = next;
    next = page.next_instances_offset;
  }
  return info;
}

export async function backups(signal) {
  const node = state.node;
  const limited = restricted();
  const blocked = accessIssue('app-backups', { denied: limited });
  const extended = accessIssue('backups', { denied: limited });
  const readOnly = !!blocked;
  const requested = state.id;
  const page = Number(state.tab);
  const start = Number.isSafeInteger(page) && page > 0 ? page : 0;
  const listProjects = !limited || allowed('node.projects');
  const [info, apps] = await Promise.all([
    backupIndex(node, requested, start, signal),
    listProjects ? call('projects', {}, signal, node) : [],
  ]);
  const compose = apps.filter(
    (p) => p.method === 'compose' && (!limited || allowed('node.backup-status', p.id)),
  );
  const ids = [
    ...new Set([...compose.map((p) => p.id), ...(info.instances || info.items).map((r) => r.id)]),
  ];
  const id = ids.includes(requested) ? requested : ids[0];
  const current = compose.find((p) => p.id === id);
  const summary = info.instances?.find((r) => r.id === id);
  const configured = !!info.settings || info.configured;
  const offset = id === requested ? start : 0;
  // The initial page without an id is node-wide. Fetch the selected
  // instance explicitly, even when its newest copy is much older.
  const selected =
    id && requested !== id && summary?.count
      ? await call('backup-status', { id, offset, limit: pageSize }, signal, node)
      : info;
  const paged = Array.isArray(selected.instances);
  const all = selected.items.filter((r) => r.id === id).sort(order);
  const rows = paged ? all : all.slice(offset, offset + pageSize);
  const total = paged ? (requested === id || selected !== info ? selected.total : 0) : all.length;
  const next = paged
    ? selected.next_offset
    : offset + rows.length < total
      ? offset + rows.length
      : null;
  const checked = supported(info)
    ? summary?.checked || Math.max(0, ...all.map((r) => r.checked))
    : 0;
  const ready = supported(info) && info.installed && !info.archive_unavailable && !info.index_error;
  const history = current && total && current.runtime?.lineage !== summary?.lineage;
  const copy = copies.get(copyKey(node, id));
  const confirmed =
    copy?.snapshot &&
    !copy.busy &&
    !needsReview(copy) &&
    rows.some((r) => r.snapshot === copy.snapshot && r.checked);
  const sameDestination = copy?.destination === info.destination;
  const message = sameDestination
    ? (!confirmed && copy?.message) || ''
    : copy?.indexPending
      ? phrase('backup.previous', { snapshot: copy.snapshot })
      : copy?.uncertain
        ? phrase('backup.old_unknown')
        : copy?.busy
          ? phrase('backup.old_wait')
          : '';
  const notice =
    id && !readOnly
      ? html`<small
          id="backup-progress"
          role="status"
          class="break ${copy?.busy ? '' : 'gold'}"
          data-id="${id}"
          data-node="${node}"
          ${message ? '' : 'hidden'}
          >${message || ''}</small
        >`
      : '';
  const controls =
    current && !readOnly && info.settings && info.installed && ready
      ? html`<div class="actions">
          ${button('backup-start', phrase('project.backup'), { kind: 'primary', symbol: 'plus', id, disabled: !!copy?.busy || needsReview(copy) })}<span
            class="row g6"
            >${button('backup-schedule', phrase('software.schedule'), { id, disabled: !!extended })}${accessHelp(extended, phrase('backup.scheduled'))}</span
          >
        </div>`
      : '';
  const row = (r) =>
    html`<div
      class="spread wrap"
      data-backup-row
      data-destination="${selected.destination || ''}"
      data-instance="${id}"
      data-offset="${offset}"
    >
      <div class="col">
        <b>${stamp(r.created)} · ${bytes(r.bytes)}</b>
        <code class="break" title="${r.snapshot}">${r.snapshot.slice(0, 12)}</code>
        ${message && sameDestination && !copy.busy && copy.snapshot === r.snapshot ? html`<small class="gold">${copy.uncertain ? phrase('backup.verify_result') : phrase('backup.pending')}</small>` : ''}
        <small
          >${phrase('backup.counts', { volumes: r.volumes.length, dumps: r.exports.length })} ·
          ${info.index_error ? phrase('backup.last_record', { time: copyDate(r.checked) }) : !supported(info) || r.recheck ? phrase('backup.recheck') : r.checked ? phrase('backup.data_checked', { time: stamp(r.checked) }) : r.verification?.services ? phrase('backup.services') : r.verification?.archive ? phrase('backup.archive') : phrase('backup.untested')}</small
        >
        ${!r.lineage ? html`<small>${phrase('backup.legacy')}</small>` : current && r.lineage !== current.runtime?.lineage ? html`<small>${phrase('backup.another')}</small>` : ''}
        ${r.protected ? html`<small>${phrase('backup.protected')}</small>` : ''}
        ${r.retention_pending && !partialIndex(info) && current && r.lineage === current.runtime?.lineage ? html`<small class="gold" role="status">${trimWarning}</small>${!readOnly && !extended && ready ? button('backup-trim', phrase('backup.trim_retry'), { id: r.snapshot }) : ''}` : ''}
      </div>
      ${readOnly || !ready ? '' : button('backup-restore', phrase('backup.restore'), { id: r.snapshot, disabled: !!copy?.busy || needsReview(copy), title: phrase('backup.restore_from', { time: stamp(r.created) }) })}
    </div>`;
  const older = next != null && next > offset && next < total;
  const navigation =
    offset || older
      ? html`<div class="actions" data-backup-id="${id}">
          ${offset ? button('backup-page', phrase('backup.newer'), { id: String(Math.max(0, offset - pageSize)) }) : ''}
          ${older ? button('backup-page', phrase('backup.older'), { id: String(next) }) : ''}
        </div>`
      : '';
  return {
    view: html`<div class="col backup-page">
      ${limited ? html`<small>${phrase('backup.readonly')}</small>` : ''}
      ${accessNote(blocked, { open: true })}
      ${!readOnly && extended && (info.trials?.length || rows.some((r) => r.retention_pending)) ? accessNote(extended) : ''}
      ${info.installed && !modern(info) ? html`<p class="gold">${phrase('backup.old_agent')}</p>` : ''}
      ${info.installed && !supported(info) ? html`<p class="gold">${upgrade}</p>` : ''}
      ${info.archive_unavailable ? html`<p class="gold">${phrase('backup.offline')}</p>` : ''}
      ${info.index_error ? html`<p class="gold">${phrase('backup.index')} ${readOnly ? phrase('backup.ask') : phrase('backup.reconcile')}</p>` : ''}
      ${!readOnly && info.partial_index ? html`<p class="gold">${phrase('backup.single')}</p>` : ''}
      ${!readOnly && info.unreadable_snapshot ? html`<p class="gold break" role="status">${phrase('backup.unreadable', { snapshot: info.unreadable_snapshot })}</p>` : ''}
      <div class="${readOnly ? 'col' : 'split setup'}">
        ${!info.settings && !readOnly ? setup(info) : ''}
        ${card(
          phrase('requests.app'),
          !ids.length
            ? empty(readOnly ? phrase('backup.empty') : phrase('backup.eligible'))
            : html`<div class="col">
                ${select(
                  'instance',
                  phrase('backup.instance'),
                  ids.map((k) => [k, name(k)]),
                  id,
                  'backup-select',
                )}
                ${facts([
                  [
                    history ? phrase('backup.latest_name') : phrase('backup.latest'),
                    copyDate(summary?.latest || all[0]?.created),
                  ],
                  [
                    history ? phrase('backup.history') : phrase('backup.success'),
                    copyDate(checked),
                  ],
                ])}
                ${summary?.history_uncertain ? html`<small class="gold">${phrase('backup.partial')}</small>` : summary?.protected ? html`<small>${phrase('backup.retained')}</small>` : ''}
                ${notice}${controls}
                ${!current && !readOnly ? html`<small>${phrase('backup.archived')}</small>` : ''}
              </div>`,
        )}
        ${info.settings && !readOnly ? setup(info) : ''}
      </div>
      ${trialCards(info, readOnly || !!extended)}
      ${
        configured && id && (!info.index_error || rows.length)
          ? card(
              phrase('backup.list_for', { instance: name(id) }),
              rows.length
                ? html`<div class="col">
                    <small role="status" id="backup-page" tabindex="-1"
                      >${rows.length === 1 ? phrase('backup.one_page', { first: offset + 1, total }) : phrase('backup.page', { first: offset + 1, last: offset + rows.length, total })}</small
                    >
                    ${rows.map(row)} ${navigation}
                  </div>`
                : offset
                  ? html`<div class="col">
                      ${phrase('backup.changed_list')}
                      ${button('backup-select-page', phrase('backup.recent'), { id })}
                    </div>`
                  : empty(
                      !modern(info)
                        ? phrase('backup.old_empty')
                        : readOnly
                          ? phrase('backup.none')
                          : extended
                            ? phrase('backup.manual')
                            : phrase('backup.schedule'),
                    ),
            )
          : ''
      }
      <details>
        <summary>${phrase('backup.included')}</summary>
        <p>${phrase('backup.contents')}</p>
        <p>${phrase('backup.excluded')}</p>
        <p>${phrase('backup.panel')}</p>
      </details>
    </div>`,
    mount() {
      if (!state.tab || id !== requested) return;
      const current = $('#backup-page');
      current?.focus({ preventScroll: true });
      current?.scrollIntoView({ block: 'center' });
    },
  };
}
on('backup-select-page', (id) => go('backups', id));
on('backup-page', (offset, action) => {
  const id = action.closest('[data-backup-id]').dataset.backupId;
  go('backups', id, offset);
});
onChange('backup-select', (id) => go('backups', id));
on('backup-rescan', refresh);
export function installRestic(node, valid, back) {
  const server = nodeName(state.nodes.find((n) => n.id === node) || { id: node });
  return review(
    'install',
    { component: 'restic' },
    {
      node,
      valid,
      back,
      async apply(operation, payload, current) {
        dialog(
          phrase('backup.installing'),
          html`<div role="status" id="restic-progress">
            ${phrase('backup.installing_on', { server })}
          </div>`,
        );
        const progress = $('#restic-progress');
        let note, answer;
        try {
          answer = await confirmedMutation(node, operation, payload);
          if (!answer) note = phrase('backup.approval');
          else {
            if (!current()) return;
            const result = await call('backup-status', {}, undefined, node);
            note = result.installed ? phrase('backup.installed') : phrase('backup.missing');
          }
        } catch (e) {
          note = answer ? joinText(phrase('disk.retry_failed'), ' ', errorText(e)) : errorText(e);
        }
        if (!current()) return;
        const message = joinText(server, ' · ', writeWarning(answer, note));
        if (progress.closest('#modal[open]')) back(message);
        else toast(message);
      },
    },
  );
}
on('backup-install', (_, b) => {
  const origin = originOf(b);
  return installRestic(
    origin.node,
    () => origin.current(b),
    (message) => {
      close();
      refresh();
      if (message) toast(message);
    },
  );
});
on('backup-read', async (_, action) => {
  const origin = originOf(action);
  const key = copyKey(origin.node, $('#backup-progress')?.dataset.id);
  const pending = copies.get(key);
  if (pending?.busy) return toast(pending.message);
  const review = needsReview(pending);
  let latest = await mutate('backup-refresh', {}, origin.node);
  if (!origin.ready() || copies.get(key) !== pending) return;
  if (latest?.index_error) throw new MessageError(phrase('backup.index_failed'));
  if (pending?.indexPending && !pending.busy) {
    // Refresh returns the first page for the whole server. A successful
    // read of other snapshots says nothing about this particular receipt.
    const found = (reply) =>
      reply?.destination === pending.destination &&
      !reply.index_error &&
      reply.items?.some((row) => row.id === pending.id && row.snapshot === pending.snapshot);
    if (!found(latest) && latest?.destination === pending.destination) {
      latest = await call(
        'backup-status',
        { id: pending.id, snapshot: pending.snapshot, limit: 1 },
        undefined,
        origin.node,
      );
      if (!origin.ready() || copies.get(key) !== pending) return;
    }
    if (!found(latest)) {
      const reason =
        latest?.destination === pending.destination
          ? phrase('backup.not_indexed')
          : phrase('backup.moved_storage');
      let confirmation;
      confirmAction(
        origin.title(phrase('backup.saved_snapshot')),
        html`<span class="break">${name(pending.id)} · ${pending.snapshot}</span> <br />${reason}
          ${phrase('backup.repeat_effect')}`,
        phrase('backup.allow_new'),
        () => {
          if (!origin.current(confirmation) || !$('#modal').open || copies.get(key) !== pending)
            return;
          updateCopy(pending, '');
          refresh();
        },
      );
      confirmation = $('#modal [data-action=confirm]');
      return;
    }
  }
  if (review && !pending.busy) copies.delete(key);
  toast(review ? phrase('backup.reconcile_done') : phrase('packages.refreshed'));
  refresh();
});

function updateDestination(value) {
  const f = $('[data-form=backup-storage]');
  if (!f) return;
  for (const section of f.querySelectorAll('[data-destination]')) {
    const hidden = section.dataset.destination !== value;
    section.hidden = hidden;
    for (const input of section.querySelectorAll('input')) input.disabled = hidden;
  }
}
on('backup-setup', async (_, action) => {
  const origin = originOf(action);
  const info = await call('backup-status', { limit: 1 }, undefined, origin.node);
  if (!origin.ready()) return;
  const current = info.settings || {};
  const type = current.kind || 'local';
  const required = { required: true };
  const pass = { required: true, type: 'password', maxLength: 256, autocomplete: 'new-password' };
  openBackup(
    origin,
    phrase('backup.storage'),
    form(
      'backup-storage',
      html`
        ${current.kind ? html`<p>${phrase('backup.storage_change')}</p>` : ''}
        ${select('kind', phrase('backup.destination'), Object.entries(label), type, 'backup-destination')}
        <div data-destination="local">
          <small>${phrase('backup.folder', { path: info.local })}</small>
        </div>
        <div data-destination="s3" class="col">
          ${field('s3_endpoint', phrase('backup.endpoint'), type === 's3' ? current.endpoint : '', { ...required, placeholder: 'https://s3.eu-central-1.amazonaws.com', type: 'url' })}
          <div class="grid2">
            ${field('bucket', phrase('backup.bucket'), current.bucket, required)}${field('region', phrase('backup.region'), current.region, { placeholder: 'eu-central-1' })}
          </div>
          ${field('access_key', phrase('backup.key'), '', pass)}
          ${field('secret_key', phrase('backup.secret'), '', pass)}
          <small>${phrase('backup.prefix')}</small>
        </div>
        <div data-destination="sftp" class="col">
          ${field('sftp_host', phrase('backup.host'), type === 'sftp' ? current.endpoint : '', { ...required, placeholder: 'backup.example.org' })}
          ${field('login', phrase('backup.sftp_user'), current.login, required)}
          <small>${phrase('backup.sftp_help')}</small>
        </div>
        <div class="grid2">
          ${field('namespace', phrase('backup.namespace'), current.namespace || 'server-' + crypto.getRandomValues(new Uint16Array(1))[0], { ...required, maxLength: 40, placeholder: 'my-server' })}
          ${field('keep', phrase('backup.keep'), current.keep || 7, { ...required, type: 'number', min: 1, max: 90 })}
        </div>
        <small
          >${phrase('backup.namespace_help')}
          ${modern(info) ? phrase('backup.allow_space') : phrase('backup.legacy_trim')}</small
        >
        ${toggle('initialize', phrase('backup.initialize'), !current.kind)}
        <small>${phrase('backup.reconnect')}</small>
        ${field('password', phrase('backup.password'), '', pass)}
        ${field('repeat', phrase('auth.repeat_password'), '', pass)}
        ${toggle('stored', phrase('backup.stored'), false)}
        <small>${phrase('backup.warning')}</small>
      `,
      phrase('backup.check'),
    ),
  );
  updateDestination(type);
});
onChange('backup-destination', updateDestination);
onForm('backup-storage', async (d, f) => {
  const origin = submitted(f);
  if (d.password.length < 16 || d.password.trim() !== d.password)
    throw new MessageError(phrase('backup.invalid'));
  if (d.password !== d.repeat) throw new MessageError(phrase('ssh_key.different'));
  if (!d.stored) throw new MessageError(phrase('backup.store'));
  const settings = {
    kind: d.kind,
    namespace: d.namespace.trim(),
    keep: Number(d.keep),
    password: d.password,
  };
  if (d.kind === 's3')
    Object.assign(settings, {
      endpoint: d.s3_endpoint.trim(),
      region: d.region.trim(),
      bucket: d.bucket.trim(),
      access_key: d.access_key,
      secret_key: d.secret_key,
    });
  if (d.kind === 'sftp')
    Object.assign(settings, { endpoint: d.sftp_host.trim(), login: d.login.trim() });
  await mutate('backup-save', { settings, stored: true, initialize: !!d.initialize }, origin.node);
  if (!origin.current(f)) return;
  close();
  refresh();
  toast(phrase('backup.connected'));
});

export async function inspectBackup(node, id) {
  const [info, apps] = await Promise.all([
    call('backup-status', { id, limit: 1 }, undefined, node),
    call('projects', {}, undefined, node),
  ]);
  if (!info.settings || !info.installed) return null;
  if (!supported(info) || !/^[0-9a-f]{64}$/.test(info.destination || ''))
    throw new MessageError(upgrade);
  if (info.index_error) throw new MessageError(phrase('backup.rebuild'));
  const app = apps.find((p) => p.id === id && p.method === 'compose');
  if (
    !app ||
    app.runtime?.unknown ||
    typeof app.runtime?.running !== 'boolean' ||
    !app.runtime?.release ||
    !/^[0-9a-f]{32}$/.test(app.runtime.lineage || '')
  )
    throw new MessageError(phrase('backup.unknown'));
  const { release, running, lineage } = app.runtime;
  return {
    location: info.settings.location,
    approval: { destination: info.destination, release, running, lineage },
  };
}

export const sameBackupTarget = (reviewed, current) =>
  reviewed &&
  current &&
  reviewed.lineage === current.lineage &&
  reviewed.destination === current.destination &&
  reviewed.running === current.running;

function prepareCopy(origin, id, target, changed = false) {
  if (!target) {
    close();
    go('backups', id);
    toast(phrase('backup.need_storage'));
    return;
  }
  const { approval, location } = target;
  origin.backup = approval;
  openBackup(
    origin,
    phrase('backup.create_for', { instance: name(id) }),
    form(
      'backup-create',
      html` ${changed ? html`<p class="gold" role="status">${phrase('backup.reconfirm')}</p>` : ''}
        <p class="break">${phrase('jobs.storage', { location })}</p>
        <small>${phrase('build.release', { id: approval.release.slice(0, 12) })}</small>
        <p>${approval.running ? phrase('backup.pause') : phrase('backup.stopped')}</p>
        ${toggle('verify', phrase('backup.test'), true)}
        <small>${phrase('backup.test_help')}</small>
        <span role="status" data-progress></span>`,
      changed ? phrase('backup.changed_confirm') : phrase('project.backup'),
      id,
    ),
  );
}
on('backup-start', async (id, action) => {
  const origin = originOf(action);
  const pending = copies.get(copyKey(origin.node, id));
  if (pending?.busy) return toast(pending.message);
  if (needsReview(pending)) return reviewUnknown(origin, pending);
  const target = await inspectBackup(origin.node, id);
  if (origin.ready()) prepareCopy(origin, id, target);
});

function retryCheck(origin, id, saved, reason) {
  origin.destination = origin.backup.destination;
  openBackup(
    origin,
    phrase('backup.saved'),
    form(
      'backup-recover',
      html`<p class="break">${name(id)} · ${stamp(saved.created)}</p>
        ${saved.index_pending ? html`<p class="gold break">${indexWarning(saved.snapshot)}</p>` : ''}
        ${reason ? html`<p class="gold break">${phrase('backup.unconfirmed')} ${reason}</p>` : ''}
        <small>${phrase('backup.retry_help')}</small>
        ${saved.retention_pending ? html`<small class="gold">${trimWarning}</small>` : ''}
        <input type="hidden" name="instance" value="${id}" />
        <span role="status"></span>
        ${button('backup-finish', phrase('template_plan.list'), { id })}`,
      saved.index_pending ? phrase('backup.reconcile_test') : phrase('clients.retry'),
      saved.snapshot,
    ),
  );
  $('#modal [type=submit]').focus();
}

onForm('backup-create', async (d, f, id) => {
  const origin = submitted(f);
  const { node, backup: expected } = origin;
  const key = copyKey(node, id);
  const visible = () => origin.current(f) && $('#modal').open;
  const progress = f.querySelector('[data-progress]');
  setText(progress, phrase('backup.checking'));
  let current;
  try {
    current = await inspectBackup(node, id);
  } catch (error) {
    if (visible()) throw error;
    return;
  } finally {
    progress.textContent = '';
  }
  if (!visible()) return;
  if (
    !sameBackupTarget(expected, current?.approval) ||
    expected.release !== current.approval.release
  )
    return prepareCopy(origin, id, current, true);
  if (copies.get(key)?.busy) throw new MessageError(phrase('backup.busy'));
  if (needsReview(copies.get(key))) return reviewUnknown(origin, copies.get(key));
  const copy = { node, id, key, destination: expected.destination };
  copies.set(key, copy);
  const active = () => copies.get(key) === copy && signedIn();
  const report = (message) => {
    updateCopy(copy, message, true);
    if (visible()) setText(progress, message);
  };
  const notify = (message) => notifyCopy(copy, message);
  report(phrase('backup.creating'));
  let saved;
  try {
    saved = await mutate('backup-create', { id, ...expected, confirm: true }, node);
    if (!active()) return;
    if (saved?.id !== id || !/^[0-9a-f]{64}$/.test(saved?.snapshot || ''))
      throw new MessageError(phrase('backup.no_id'));
    copy.snapshot = saved.snapshot;
    copy.indexPending = saved.index_pending === true;
    if (copy.indexPending && !d.verify) {
      const warning = indexWarning(saved.snapshot);
      updateCopy(copy, warning);
      if (visible()) retryCheck(origin, id, saved);
      else notify(warning);
      return;
    }
    if (d.verify) {
      if (copy.switched || node !== state.node || restricted()) {
        const warning = joinText(
          copy.indexPending ? joinText(indexWarning(saved.snapshot), ' ') : '',
          phrase('backup.skipped', { time: stamp(saved.created) }),
        );
        updateCopy(copy, warning);
        notify(warning);
        return;
      }
      report(phrase('backup.verifying'));
      if (visible()) {
        const submit = f.querySelector('[type=submit]');
        submit.disabled = true;
        setText(submit, phrase('backup.checking_restore'));
      }
      const verified = await mutate(
        'backup-verify',
        { id, snapshot: saved.snapshot, destination: expected.destination, confirm: true },
        node,
      );
      if (!active()) return;
      if (
        verified.result?.data_verified !== true ||
        verified.item?.id !== id ||
        verified.item.snapshot !== saved.snapshot ||
        !Number.isSafeInteger(verified.item.checked) ||
        verified.item.checked <= 0
      )
        throw new MessageError(phrase('backup.data_unknown'));
      if (verified.item) saved = verified.item;
    }
  } catch (e) {
    if (!active()) return;
    if (unknownOutcome(e)) return unconfirmed(origin, f, copy);
    if (copy.snapshot) {
      const warning = copy.indexPending
        ? indexWarning(saved.snapshot)
        : phrase('backup.retry_from', { time: stamp(saved.created) });
      updateCopy(copy, warning);
      if (visible()) retryCheck(origin, id, saved, errorText(e));
      else notify(warning);
      return;
    }
    updateCopy(copy, '');
    if (!visible()) return notify(phrase('backup.create_error'));
    if (e.code === 'backup_reconfirm') {
      const latest = await inspectBackup(node, id);
      if (visible()) prepareCopy(origin, id, latest, true);
      return;
    }
    throw e;
  } finally {
    progress.textContent = '';
  }
  updateCopy(copy, '');
  const message = joinText(
    d.verify ? phrase('backup.created_verified') : phrase('backup.created'),
    saved.retention_pending ? joinText('. ', trimWarning) : '',
  );
  if (!visible()) return notify(message);
  close();
  go('backups', id);
  toast(message);
});

on('backup-trim', async (snapshot, action) => {
  const origin = originOf(action);
  const { instance, offset, destination } = action.closest('[data-backup-row]').dataset;
  const info = await call(
    'backup-status',
    { id: instance, offset: Number(offset), limit: pageSize },
    undefined,
    origin.node,
  );
  if (!origin.ready()) return;
  const row = info.items.find((r) => r.id === instance && r.snapshot === snapshot);
  if (
    restricted() ||
    !supported(info) ||
    partialIndex(info) ||
    !info.destination ||
    info.destination !== destination ||
    !info.settings ||
    !row?.retention_pending
  )
    throw new MessageError(phrase('backup.list_stale'));
  let confirmation;
  confirmAction(
    origin.title(phrase('backup.trim_confirm')),
    html`<b class="break">${name(instance)} · ${info.settings.location}</b>
      <p>${phrase('backup.trim_effect', { count: info.settings.keep })}</p>`,
    phrase('backup.trim'),
    async () => {
      if (!origin.current(confirmation) || !action.isConnected || !$('#modal').open) return;
      const reply = await mutate(
        'backup-trim',
        { id: instance, snapshot, destination: info.destination, confirm: true },
        origin.node,
      );
      if (!origin.current(confirmation)) return;
      if (!reply.trimmed) throw new MessageError(phrase('backup.trim_failed'));
      toast(phrase('backup.trimmed'));
      refresh();
    },
  );
  confirmation = $('#modal [data-action=confirm]');
});

on('backup-restore', async (snapshot, action) => {
  const origin = originOf(action);
  const row = action.closest('[data-backup-row]').dataset;
  const creating = copies.get(copyKey(origin.node, row.instance));
  if (creating?.busy) return toast(creating.message);
  if (needsReview(creating)) return reviewUnknown(origin, creating);
  const info = await call(
    'backup-status',
    { id: row.instance, snapshot, limit: 1 },
    undefined,
    origin.node,
  );
  if (!origin.ready()) return;
  if (
    !supported(info) ||
    info.index_error ||
    !info.destination ||
    info.destination !== row.destination
  )
    throw new MessageError(phrase('backup.refresh'));
  origin.destination = info.destination;
  const r = info.items.find((item) => item.id === row.instance && item.snapshot === snapshot);
  if (
    !r ||
    (row.lineage && row.lineage !== r.lineage) ||
    (row.release && row.release !== r.release)
  )
    throw new MessageError(phrase('backup.stale'));
  const keepDenied = accessIssue('backups');
  openBackup(
    origin,
    phrase('backup.verify'),
    form(
      'backup-recover',
      html` ${facts([
          [phrase('common.instance'), name(r.id)],
          [phrase('backup.snapshot'), r.snapshot],
          [phrase('backup.date'), stamp(r.created)],
          [phrase('backup.size'), bytes(r.bytes)],
          [
            phrase('template_plan.volumes'),
            r.volumes.length ? listText(r.volumes) : phrase('build.none'),
          ],
          [phrase('backup.dumps'), r.exports.length ? listText(r.exports) : phrase('build.none')],
        ])}
        <p>${phrase('backup.recovery_help')}</p>
        ${
          r.keep_allowed === true && !keepDenied
            ? html`${toggle('keep', phrase('backup.keep_trial'), false)}
                <small>${phrase('backup.resources')}</small>`
            : html`<small
                  >${r.keep_allowed === false ? phrase('backup.network') : r.keep_allowed === true ? phrase('backup.temporary_only') : phrase('backup.remove_after')}
                  ${phrase('backup.original')}</small
                >
                ${r.keep_allowed === true ? accessNote(keepDenied, { open: true, refresh: false }) : ''}`
        }
        <input type="hidden" name="instance" value="${r.id}" />
        <span role="status"></span>`,
      phrase('backup.restore'),
      snapshot,
    ),
  );
});
onForm('backup-recover', async (d, f, snapshot) => {
  const origin = submitted(f);
  const key = copyKey(origin.node, d.instance);
  const previous = copies.get(key);
  if (previous?.busy) return toast(previous.message);
  if (
    previous?.uncertain ||
    (previous?.indexPending &&
      (previous.snapshot !== snapshot || previous.destination !== origin.destination))
  )
    return reviewUnknown(origin, previous);
  const copy = {
    key,
    node: origin.node,
    id: d.instance,
    snapshot,
    indexPending: previous?.indexPending && previous.snapshot === snapshot,
    destination: origin.destination,
  };
  copies.set(key, copy);
  const progress = f.querySelector('[role=status]');
  const restoring = phrase('backup.restoring');
  setText(progress, restoring);
  updateCopy(copy, restoring, true);
  let result, item;
  try {
    ({ result, item } = await mutate(
      'backup-verify',
      {
        snapshot,
        id: d.instance,
        destination: origin.destination,
        confirm: true,
        keep: !!d.keep,
      },
      origin.node,
    ));
    if (
      result?.data_verified !== true ||
      item?.id !== d.instance ||
      item.snapshot !== snapshot ||
      !Number.isSafeInteger(item.checked) ||
      item.checked <= 0
    )
      throw new MessageError(phrase('backup.data_unknown'));
  } catch (error) {
    if (copies.get(key) !== copy || !signedIn()) return;
    if (unknownOutcome(error)) return unconfirmed(origin, f, copy);
    updateCopy(copy, copy.indexPending ? indexWarning(snapshot) : '');
    if (origin.current(f) && $('#modal').open) throw error;
    return notifyCopy(copy, phrase('backup.verify_failed'));
  } finally {
    progress.textContent = '';
  }
  if (copies.get(key) !== copy || !signedIn()) return;
  updateCopy(copy, '');
  if (!origin.current(f) || !$('#modal').open) return notifyCopy(copy, phrase('backup.verified'));
  dialog(
    origin.title(phrase('backup.verified')),
    html`<div class="col">
      ${facts([
        [phrase('backup.running'), number(result.services, 0)],
        [phrase('backup.volumes'), number(result.volumes, 0)],
        [phrase('backup.databases'), number(result.databases, 0)],
        [phrase('deploy.port'), result.port || phrase('backup.unnecessary')],
      ])}
      ${item?.retention_pending ? html`<p class="gold" role="status">${trimWarning}</p>` : ''}
      ${
        result.trial
          ? html`<p>${phrase('backup.retained_trial')}</p>
              <code class="break">${result.trial.key}</code>`
          : html`<p>${phrase('backup.removed_trial')}</p>`
      }
      ${button('backup-finish', phrase('template_plan.list'), { id: d.instance, kind: 'primary' })}
    </div>`,
  );
});
on('backup-finish', (id) => {
  close();
  go('backups', id);
});
on('backup-discard', async (key, action) => {
  const origin = originOf(action);
  const info = await call('backup-status', { limit: 1 }, undefined, origin.node);
  if (!origin.ready()) return;
  const t = info.trials.find((v) => v.key === key);
  if (!t) throw new MessageError(phrase('backup.missing_trial'));
  let confirmation;
  confirmAction(
    origin.title(phrase('backup.discard_confirm')),
    phrase('backup.discard_effect', { key }),
    phrase('action.delete'),
    async () => {
      if (!origin.current(confirmation) || !action.isConnected || !$('#modal').open) {
        toast(phrase('backup.discard_changed'));
        return;
      }
      await mutate('backup-discard', { key, id: t.id, confirm: true }, origin.node);
      if (!origin.current(confirmation)) return;
      toast(phrase('backup.discarded'));
      refresh();
    },
  );
  confirmation = $('#modal [data-action=confirm]');
});
