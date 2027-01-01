import { phrase, eventCaption, MessageError, setText, joinText } from './language.js';
import { listText, number } from './format.js';
// Migration drafts contain only identifiers. The source executor re-reads
// the approved configuration, and encrypted data never enters the browser.
import {
  $,
  html,
  pendingContent,
  paint,
  form,
  field,
  dialog,
  close,
  on,
  onForm,
  button,
  facts,
  bytes,
  stamp,
  card,
} from './components.js';
import { panel, state, go, call, signedIn } from './client.js';
import { nodeName, unavailable } from './targets.js';
import { installRestic } from './backups.js';

const forms = new WeakMap();
const label = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
export const withData = (app) => app.method === 'compose' && state.accessVersion >= 6;

function resetDialog() {
  const modal = $('#modal');
  modal.scrollTop = 0;
  modal.querySelector('[data-action=close]')?.focus({ preventScroll: true });
}
function contextOf(el) {
  const current = forms.get(el.closest('form'));
  if (!current || current.source !== state.node) throw new MessageError(phrase('migration.moved'));
  return current;
}
function checkbox(name, label) {
  return html`<label class="migration-consent"
    ><input type="checkbox" name="${name}" required /><span>${label}</span></label
  >`;
}
function transferIssue(n) {
  const block = unavailable(n);
  if (block || n.local) return block;
  const version = /^(\d+)\.(\d+)\.(\d+)(?:[-+].+)?$/.exec(n.version || '');
  return version && (+version[1] > 0 || +version[2] >= 18) ? '' : phrase('migration.upgrade');
}
function destination({ candidates }, selected) {
  return html`<label class="field"
    >${phrase('migration.target')}
    <select name="node" aria-label="${phrase('migration.target')}" required>
      ${candidates.map((n) => html`<option value="${n.id}" ${n.id === selected ? 'selected' : ''} ${transferIssue(n) ? 'disabled' : ''}>${nodeName(n)}${transferIssue(n) ? joinText(' · ', transferIssue(n)) : ''}</option>`)}
    </select>
  </label>`;
}
export function migrationForm(context, packageMessage = '') {
  const { app, source, candidates } = context;
  const draft = context.draft || {};
  const sourceIssue = transferIssue(state.nodes.find((n) => n.id === source));
  const selected = draft.node || candidates.find((n) => !transferIssue(n))?.id;
  const upgrade = sourceIssue || (!selected && candidates.some((n) => !unavailable(n)));
  const bind = app.port || ['mariadb', 'postgres', 'redis'].includes(app.template);
  dialog(
    phrase('placement.transfers'),
    form(
      'migration-review',
      html`
        <div class="spread wrap">
          <b class="break">${app.id} · ${label(source)}</b>
          ${button('migration-settings', phrase('migration.settings'))}
        </div>
        <p>${phrase('migration.scope')}</p>
        ${destination(context, selected)}
        ${packageMessage ? html`<p class="break" role="status">${packageMessage}</p>` : ''}
        <div data-restic-check role="status" class="col" hidden></div>
        ${
          upgrade
            ? html`<div class="col">
                <small class="gold"
                  >${sourceIssue ? joinText(label(source), ' · ', sourceIssue) : phrase('migration.update')}
                  ${phrase('migration.config_only')}</small
                >
                <div>${button('arivo-versions', phrase('inbox.panel'), { symbol: 'rotate' })}</div>
              </div>`
            : selected
              ? ''
              : html`<small class="gold">${phrase('migration.no_servers')}</small>`
        }
        <fieldset class="migration-mode">
          <legend>${phrase('migration.original')}</legend>
          <div class="placement-list">
            <label class="placement-option">
              <input
                type="radio"
                name="mode"
                value="move"
                ${draft.mode !== 'copy' ? 'checked' : ''}
              />
              <span
                ><b>${phrase('migration.move')}</b
                ><small>${phrase('migration.move_help')}</small></span
              >
            </label>
            <label class="placement-option">
              <input
                type="radio"
                name="mode"
                value="copy"
                ${draft.mode === 'copy' ? 'checked' : ''}
              />
              <span
                ><b>${phrase('migration.copy')}</b
                ><small>${phrase('migration.copy_help')}</small></span
              >
            </label>
          </div>
        </fieldset>
        <details class="also-deploy" ${draft.as_instance || draft.bind ? 'open' : ''}>
          <summary>${phrase(bind ? 'migration.name_port' : 'deploy.instance_name')}</summary>
          ${field('as_instance', phrase('migration.name'), draft.as_instance || '', { placeholder: app.instance, maxLength: 40, pattern: '[a-z][a-z0-9\\-]{0,39}' })}
          ${bind ? field('bind', phrase('migration.localhost'), draft.bind || '', { type: 'number', min: 1024, max: 65535, placeholder: phrase('migration.auto') }) : ''}
          <small>${phrase('migration.defaults')}</small>
        </details>
        <small>${phrase('migration.non_disruptive')}</small>
      `,
      selected && !sourceIssue ? phrase('migration.check') : '',
      app.id,
    ),
  );
  const editor = $('[data-form=migration-review]');
  forms.set(editor, context);
  if (selected && !sourceIssue) {
    editor.elements.node.addEventListener('change', () => checkRestic(editor));
    checkRestic(editor);
  }
  resetDialog();
}

const checks = new WeakMap();
async function checkRestic(editor) {
  const context = forms.get(editor);
  const target = editor.elements.node.value;
  const slot = editor.querySelector('[data-restic-check]');
  if (!target) {
    slot.hidden = true;
    return;
  }
  const check = { target };
  checks.set(editor, check);
  slot.hidden = false;
  setText(slot, phrase('migration.checking'));
  const results = await Promise.all(
    [context.source, target].map(async (node) => {
      try {
        const status = await call('backup-status', {}, AbortSignal.timeout(12000), node);
        if (status.installed) return '';
        if (status.executor)
          return html`<div class="spread wrap">
            <b class="break">${phrase('migration.missing', { server: label(node) })}</b>
            ${button('migration-restic', phrase('backup.install_restic'), { id: node, title: phrase('migration.install', { server: label(node) }) })}
          </div>`;
      } catch {
        /* The actual migration review will independently probe versions. */
      }
      return html`<small>${phrase('migration.check_error', { server: label(node) })}</small>`;
    }),
  );
  if (!editor.isConnected || checks.get(editor) !== check || editor.elements.node.value !== target)
    return;
  const issues = results.filter(Boolean);
  slot.hidden = !issues.length;
  if (issues.length) paint(slot, html`${issues}`);
}
on('migration-restic', (node, b) => {
  const editor = b.form;
  const ctx = contextOf(editor);
  const draft = Object.fromEntries(new FormData(editor));
  if (![ctx.source, draft.node].includes(node) || checks.get(editor)?.target !== draft.node)
    throw new MessageError(phrase('dependency.select_again'));
  const view = $('#view').firstElementChild;
  const valid = () => signedIn() && state.node === ctx.source && view?.isConnected;
  return installRestic(node, valid, (message) => {
    if (valid()) migrationForm({ ...ctx, draft }, message);
  });
});

on('migration-settings', (_, el) => contextOf(el).configuration());
on('migration-edit', (_, el) => migrationForm(contextOf(el)));
on('migration-data', (_, el) => migrationForm(contextOf(el)));
export function rememberConfiguration(context) {
  forms.set($('[data-form=transfer]'), context);
  resetDialog();
}

function checklist(plan) {
  const m = plan.migration;
  const ports = [
    ...plan.ports.map((p) => p.host + '/' + p.protocol),
    ...(plan.publish ? [plan.publish + '/HTTP'] : []),
  ];
  return html`<div class="col migration-list">
    <h3>${phrase('migration.manual')}</h3>
    <div>
      <b>${phrase('migration.dns')}</b
      ><small class="break"
        >${plan.domains.length ? phrase('migration.assign', { domains: listText(plan.domains) }) : phrase('migration.no_domains')}
        ${ports.length ? phrase('migration.publications', { ports: listText(ports) }) : ''}</small
      >
    </div>
    <div><b>${phrase('migration.tasks')}</b><small>${phrase('migration.tasks_help')}</small></div>
    <div>
      <b>${phrase('migration.keys')}</b>
      <small class="break"
        >${m.variables.length ? phrase('migration.variables', { names: listText(m.variables) }) : phrase('migration.verify_keys')}
        ${m.git ? phrase('migration.git') : ''}
        ${m.registries ? phrase('migration.registry') : ''}</small
      >
    </div>
  </div>`;
}

function details(plan) {
  const m = plan.migration;
  const s = m.source_profile,
    t = m.target_profile;
  const names = Object.entries(m.volumes);
  const versions = (x) =>
    x.arch + ' · Docker ' + x.docker + ' · Compose ' + x.compose + ' · restic ' + x.restic;
  return html`<details class="also-deploy">
    <summary>${phrase('migration.versions')}</summary>
    ${facts([
      [phrase('traffic.source'), versions(s)],
      [phrase('domain.destination'), versions(t)],
      [phrase('migration.free'), bytes(m.source_free)],
      [phrase('migration.images'), number(t.missing, 0)],
      ...names.map(([name, size]) => [phrase('migration.volume', { name }), bytes(size)]),
    ])}
    <small>${phrase('migration.volumes_help')}</small>
  </details>`;
}
function summary(plan) {
  const m = plan.migration,
    t = m.target_profile;
  const mode = plan.mode === 'copy';
  const secs = m.sample_speed ? Math.ceil(m.volume_bytes / m.sample_speed) : null;
  const eta =
    secs == null
      ? phrase('migration.unknown')
      : secs < 60
        ? phrase('migration.less')
        : phrase('migration.estimate', { minutes: Math.ceil(secs / 60) });
  return html` ${facts([
      [phrase('requests.source'), m.from + ' · ' + m.source_instance],
      [phrase('requests.destination'), plan.targets[0].name + ' · ' + plan.instance],
      [
        phrase('migration.volumes', { count: Object.keys(m.volumes).length }),
        bytes(m.volume_bytes),
      ],
      [
        phrase('migration.available'),
        phrase('migration.space', { free: bytes(t.free), required: bytes(t.required) }),
      ],
      [
        phrase('migration.sample'),
        m.sample_speed
          ? phrase('unit.per_second', { value: bytes(m.sample_speed) })
          : phrase('state.no_data'),
      ],
      [phrase('migration.transfer'), eta],
      [
        phrase('inbox.check_event'),
        plan.health ? 'HTTP ' + plan.health : phrase('migration.state'),
      ],
      [phrase('panel_domain.local'), t.bind ? '127.0.0.1:' + t.bind : phrase('migration.no_ports')],
    ])}
    ${details(plan)}
    <div class="placement-warning">
      ${
        !m.source_running
          ? phrase('migration.stopped')
          : mode
            ? phrase('migration.pause')
            : phrase('migration.downtime')
      }
      ${phrase('migration.routing')}
    </div>
    ${checkbox('confirm_data', phrase('migration.consent', { server: plan.targets[0].name }))}
    ${m.source_running ? checkbox('confirm_pause', mode ? phrase('migration.confirm_pause') : phrase('migration.confirm_move')) : ''}
    ${plan.parallel_required ? checkbox('confirm_parallel', phrase('migration.confirm_parallel')) : ''}
    <div class="actions">${button('migration-edit', phrase('linux.edit'))}</div>`;
}

onForm('migration-review', async (data, f, id) => {
  const context = contextOf(f);
  const request = {
    node: data.node,
    source: context.source,
    instance: id,
    bind: Number(data.bind || 0),
    as_instance: (data.as_instance || '').trim(),
    mode: data.mode,
  };
  if (!request.node || request.source === request.node)
    throw new MessageError(phrase('migration.different'));
  const before = JSON.stringify([...new FormData(f)]);
  const submit = f.querySelector('[type=submit]');
  submit.disabled = true;
  setText(submit, phrase('migration.verify'));
  let review;
  try {
    review = await panel('migration-review', request);
  } finally {
    submit.disabled = false;
    setText(submit, phrase('migration.check'));
  }
  if (!f.isConnected || state.node !== context.source) return;
  if (before !== JSON.stringify([...new FormData(f)]))
    throw new MessageError(phrase('migration.changed'));
  const copy = review.mode === 'copy';
  dialog(
    copy ? phrase('migration.copy_plan') : phrase('migration.move_plan'),
    form(
      'migration-start',
      summary(review),
      copy ? phrase('migration.copy') : phrase('migration.move'),
      review.id,
    ),
  );
  forms.set($('[data-form=migration-start]'), { ...context, draft: data, review });
  resetDialog();
});
onForm('migration-start', async (data, f, id) => {
  const { source, review } = contextOf(f);
  const button = f.querySelector('[type=submit]');
  const restore = pendingContent(button, phrase('migration.starting'));
  button.disabled = true;
  try {
    const plan = await panel('migration-start', {
      id,
      source,
      node: review.targets[0].node,
      confirm_data: !!data.confirm_data,
      confirm_pause: !!data.confirm_pause,
      confirm_stop: review.mode === 'move' && !!data.confirm_pause,
      confirm_parallel: !!data.confirm_parallel,
    });
    if (!f.isConnected || source !== state.node) return;
    close();
    go('placement', plan.id);
  } finally {
    button.disabled = false;
    restore();
  }
});
on('migration-instance', (node, el) => {
  window.dispatchEvent(
    new CustomEvent('task-open', {
      detail: {
        node,
        route: 'project',
        id: el.closest('[data-open-instance]').dataset.openInstance,
      },
    }),
  );
});
function open(node, id, title) {
  return html`<div data-open-instance="${id}">
    ${button('migration-instance', title, { id: node })}
  </div>`;
}

export function migrationResult(plan) {
  const m = plan.migration,
    t = m.target_profile;
  const target = plan.targets[0],
    done = plan.state === 'done',
    pending = plan.state === 'running';
  const sent = m.sent || 0,
    total = m.total || 0;
  const source =
    m.source_running == null || (!done && m.source_checked !== true)
      ? phrase('migration.review')
      : m.source_running
        ? phrase('status.running')
        : phrase('migration.retained');
  return card(
    plan.mode === 'copy' ? phrase('migration.copy_data') : phrase('migration.move_data'),
    html`<div class="col">
      <div class="break">
        <b>${m.from} · ${m.source_instance} → ${target.name} · ${plan.instance}</b
        ><small> · ${stamp(plan.created)}</small>
      </div>
      <div role="status" class="break ${done ? 'good' : pending ? '' : 'gold'}">
        ${eventCaption(target) || target.message}
      </div>
      ${
        total
          ? html`<div class="col">
              ${pending && m.phase === 'copy' ? html`<progress class="migration-progress" value="${sent}" max="${total}" aria-label="${phrase('migration.progress')}"></progress>` : ''}
              <small
                >${phrase('migration.sent', { sent: bytes(sent), total: bytes(total) })}${m.speed ? joinText(' · ', phrase('unit.per_second', { value: bytes(m.speed) })) : ''}</small
              >
            </div>`
          : ''
      }
      ${
        pending
          ? html`<small>${phrase('migration.continue')}</small>`
          : html`${facts([
                [phrase('traffic.source'), source],
                [
                  phrase('migration.new'),
                  done
                    ? t.bind
                      ? phrase('migration.loopback', { port: String(t.bind) })
                      : phrase('migration.no_addresses')
                    : phrase('migration.status'),
                ],
                ...(done
                  ? [
                      [phrase('migration.volumes_checked'), number(m.checks?.volumes, 0)],
                      [phrase('migration.databases'), number(m.checks?.databases, 0)],
                      [
                        'HTTP',
                        plan.health
                          ? phrase('migration.checked', { path: plan.health })
                          : phrase('migration.no_check'),
                      ],
                    ]
                  : []),
              ])}
              <div class="actions">
                ${done || plan.state === 'unknown' ? open(target.node, plan.instance, phrase('navigation.new_instance')) : ''}
                ${open(plan.source, m.source_instance, phrase('migration.source'))}
              </div>
              ${
                plan.state === 'unknown'
                  ? html`<div class="col" role="note">
                      <b>${phrase('migration.compare')}</b>
                      <span
                        >${plan.mode === 'copy' ? phrase('migration.handlers') : phrase('migration.keep_stopped')}
                        ${phrase('migration.before_return')}</span
                      >
                      ${
                        /^arivo-[0-9a-f]{16}$/.test(m.target_key)
                          ? html`<small>${phrase('migration.receipt')}</small>
                              <code class="break"
                                >/var/lib/arivo-executor/instances/${m.target_key}/migration-pending.json</code
                              >
                              <small>${phrase('migration.archive')}</small>`
                          : ''
                      }
                    </div>`
                  : ''
              }
              ${done ? checklist(plan) : ''}`
      }
      ${details(plan)}
    </div>`,
  );
}
