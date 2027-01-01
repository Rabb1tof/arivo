import { percentage } from './format.js';
import { phrase, displayFields, setText, joinText, MessageError, errorText } from './language.js';
import {
  $,
  html,
  paint,
  field,
  form,
  toggle,
  select,
  button,
  primary,
  card,
  dialog,
  close,
  on,
  onChange,
  onForm,
  confirmAction,
  toast,
  empty,
  stamp,
  facts,
} from './components.js';
import { panel, state, call, refresh } from './client.js';
import { nodeName } from './targets.js';
import { memberWorkflow, canRule, availableSignal, workflowWrite } from './workflow-access.js';

const signals = [
  ['service', phrase('trigger.stopped')],
  ['disk', phrase('trigger.disk')],
  ['updates', phrase('trigger.updates')],
];
const actions = {
  notify: phrase('trigger.notify'),
  restart: phrase('trigger.restart'),
  cleanup: phrase('trigger.cleanup'),
};
const statuses = {
  failed: phrase('state.failed'),
  unknown: phrase('jobs.review'),
  test: phrase('trigger.test'),
  done: phrase('inbox.done'),
  pending: phrase('inbox.awaiting'),
  running: phrase('inbox.running'),
  rejected: phrase('inbox.rejected'),
  limited: phrase('trigger.limited'),
  revoked: phrase('trigger.rights'),
  expired: phrase('trigger.withdrawn'),
};
const contexts = new WeakMap();
const host = () => nodeName(state.nodes.find((n) => n.id === state.node));
const source = () => contexts.get($('#trigger-rules'));
const find = (id) => source().items.find((item) => item.id === id);
const ref = (r) => ({ id: r.id, node: r.node, generation: r.generation });

function viewed(row) {
  const item = displayFields(row, 'description', 'reason');
  return { ...item, last: displayFields(item.last, 'message', 'reason') };
}
export function rulesView(raw) {
  const items = raw.map(viewed);
  const available = signals.filter(([id]) => availableSignal(id));
  const canCreate = available.some(([signal]) => canRule('save', { signal, action: 'notify' }));
  return card(
    memberWorkflow() ? phrase('trigger.mine') : phrase('trigger.host', { server: host() }),
    html`<div id="trigger-rules" class="col">
      ${
        items.length
          ? items.map(
              (r) =>
                html`<button
                  type="button"
                  class="component-entry workflow-rule"
                  data-action="trigger-detail"
                  data-id="${r.id}"
                >
                  <span class="break"><b>${r.name}</b><small>${r.description}</small></span>
                  <span class="break"
                    >${r.paused ? phrase('docker.paused') : r.last?.status ? statuses[r.last.status] : phrase('audit.enabled')}
                    <small>${r.reason}</small>
                  </span>
                </button>`,
            )
          : empty(
              !canRule('list')
                ? phrase('trigger.denied')
                : memberWorkflow()
                  ? phrase('trigger.no_rules')
                  : phrase('trigger.empty'),
            )
      }
      ${available.length ? html`<small>${phrase('trigger.frequency')}</small>` : html`<small>${phrase('trigger.read_only')}</small>`}
    </div>`,
    available.length
      ? button(
          'trigger-new',
          canCreate ? phrase('trigger.create') : phrase('trigger.check_condition'),
          {
            symbol: canCreate ? 'plus' : 'monitor',
          },
        )
      : '',
  );
}
export function attachRules(items) {
  const root = $('#trigger-rules');
  if (root) contexts.set(root, { node: state.node, items: items.map(viewed) });
}

function showRule(r) {
  const last = r.last;
  dialog(
    r.name,
    html`<div class="col">
      <strong class="break">${host()}</strong>
      <p>${r.description}</p>
      ${facts([
        [phrase('trigger.author'), r.author],
        [phrase('audit.state'), r.paused ? phrase('docker.paused') : phrase('audit.enabled')],
        [
          phrase('trigger.checked'),
          r.last_sample ? stamp(r.last_sample) : phrase('trigger.not_yet'),
        ],
        [phrase('audit.observation'), r.reason],
        ...(r.since ? [[phrase('trigger.since'), stamp(r.since)]] : []),
        ...(last
          ? [
              [phrase('trigger.last'), stamp(last.at)],
              [phrase('common.reason'), last.reason || r.reason],
              [
                phrase('audit.result'),
                joinText(statuses[last.status] || last.status, ' · ', last.message),
              ],
            ]
          : []),
      ])}
      ${r.pending ? html`<small>${phrase('trigger.approval')}</small>` : ''}
      <div class="actions">
        ${canRule('check', r.rule) ? button('trigger-check', phrase('trigger.check_now'), { id: r.id, disabled: r.paused || !!r.pending, kind: 'primary' }) : ''}
        ${canRule('pause', r.rule) ? button('trigger-pause', r.paused ? phrase('action.resume') : phrase('action.pause'), { id: r.id }) : ''}
        ${canRule('save', r.rule) ? button('trigger-edit', phrase('action.edit'), { id: r.id, disabled: !!r.pending }) : ''}
        ${canRule('delete', r.rule) ? button('trigger-delete', phrase('action.remove'), { id: r.id, kind: 'danger' }) : ''}
      </div>
    </div>`,
  );
}
on('trigger-detail', (id) => showRule(find(id)));
on('trigger-delete', (id) => {
  const r = find(id);
  confirmAction(
    phrase('trigger.delete'),
    phrase('trigger.delete_effect', { rule: r.name }),
    phrase('action.remove'),
    async () => {
      if (!(await workflowWrite('trigger-delete', { ...ref(r), confirm: true }))) return;
      refresh();
    },
  );
});
on('trigger-pause', async (id, b) => {
  const r = find(id);
  if (!(await workflowWrite('trigger-pause', { ...ref(r), paused: !r.paused }))) return;
  if (b.isConnected) {
    close();
    refresh();
  }
});
on('trigger-check', async (id) => {
  const r = find(id);
  const check = async () => {
    const next = await workflowWrite('trigger-check', ref(r));
    if (!next || state.node !== r.node || !['jobs', 'workflows'].includes(state.route)) return;
    close();
    const result = viewed(next);
    toast(result.last?.message || result.reason);
    refresh();
  };
  if (!r.rule.dry_run && r.rule.action !== 'notify')
    return confirmAction(
      phrase('trigger.run_check'),
      phrase('trigger.fire', { description: r.description }),
      phrase('action.check'),
      check,
      'primary',
    );
  await check();
});

const operations = (signal) =>
  ['notify', ...(signal === 'service' ? ['restart'] : signal === 'disk' ? ['cleanup'] : [])]
    .filter((action) => action === 'notify' || canRule('save', { signal, action, dry_run: false }))
    .map((k) => [k, actions[k]]);
function choices(f, signal, action, selected) {
  const { services, issue } = contexts.get(f);
  const where = f.querySelector('[data-rule-condition]');
  paint(
    where,
    html`
      ${
        signal === 'service'
          ? services.length
            ? select(
                'service',
                phrase('trigger.service'),
                [
                  ['', phrase('trigger.pick_service')],
                  ...services.map((s) => [
                    s.id,
                    joinText(
                      s.name,
                      ' · ',
                      ['unknown', 'not-loaded'].includes(s.state)
                        ? phrase('unit.no_data')
                        : s.running
                          ? phrase('trigger.running')
                          : phrase('trigger.off'),
                    ),
                  ]),
                ],
                selected,
                'trigger-service',
              )
            : html`<small>${issue || phrase('trigger.no_services')}</small>`
          : signal === 'disk'
            ? field('threshold', phrase('trigger.threshold'), selected ?? 90, {
                type: 'number',
                min: 1,
                max: 100,
                required: true,
              })
            : html`<small>${phrase('trigger.recent')}</small>`
      }
      ${select('action', phrase('common.action'), operations(signal), action, 'trigger-action')}
      <div data-rule-help class="col"></div>
    `,
  );
  advice(f);
}
function missingFeatures(f) {
  const enabled = state.nodes.find((n) => n.id === contexts.get(f).node)?.snapshot?.privileges
    ?.enabled;
  const action = f.elements.action.value;
  const required =
    action === 'restart' ? ['services', 'auto-restart'] : action === 'cleanup' ? ['cleanup'] : [];
  return required.filter((key) => Array.isArray(enabled) && !enabled.includes(key));
}
function advice(f) {
  const ctx = contexts.get(f);
  const what = f.elements.action.value;
  const service = ctx.services.find((s) => s.id === f.elements.service?.value);
  const disabled =
    !service ||
    !service.manageable ||
    service.managed_by ||
    (!service.manage && (!service.restart || service.kind === 'docker'));
  paint(
    f.querySelector('[data-rule-help]'),
    what === 'restart'
      ? html`
          ${disabled ? html`<small class="warn">${!service ? phrase('trigger.authorized_service') : service.managed_by ? phrase('trigger.managed') : service.kind === 'docker' ? phrase('trigger.container_control') : phrase('trigger.permit_restart')}</small>` : ''}
          ${toggle('ask', phrase('trigger.ask'), ctx.ask)}
          <small>${phrase('trigger.recheck')}</small>
        `
      : what === 'cleanup'
        ? html`<small>${phrase('trigger.request_help')}</small>`
        : html`<small>${phrase('trigger.delivery')}</small>`,
  );
  const missing = missingFeatures(f);
  if (missing.length)
    paint(
      f.querySelector('[data-rule-permissions]'),
      html`<small class="warn"
        >${phrase('trigger.permission')}
        <code class="break">sudo arivo settings --enable ${missing.join(',')}</code>
        ${phrase('trigger.refresh')}</small
      >`,
    );
  else f.querySelector('[data-rule-permissions]').replaceChildren();
}
async function edit(r, b) {
  const node = state.node;
  const initial = r?.rule || {};
  const offered = signals.filter(([id]) => availableSignal(id));
  if (!offered.length) throw new MessageError(phrase('trigger.need_source'));
  const signal = initial.signal || offered[0][0];
  const canSave = offered.some(([signal]) => canRule('save', { signal, action: 'notify' }));
  let services = [],
    issue = '';
  try {
    if (offered.some(([id]) => id === 'service')) services = (await call('services')).items;
  } catch (e) {
    if (!b.isConnected) return;
    issue = joinText(phrase('trigger.failed_services'), ' ', errorText(e));
  }
  if (!b.isConnected || node !== state.node) return;
  dialog(
    r
      ? phrase('trigger.edit')
      : canSave
        ? phrase('trigger.new')
        : phrase('trigger.check_condition'),
    form(
      'trigger-save',
      html`
        <strong class="break">${host()}</strong>
        ${field('name', phrase('common.name'), initial.name || '', { required: true, maxLength: 80, placeholder: phrase('trigger.example') })}
        ${select('signal', phrase('audit.event'), offered, signal, 'trigger-signal')}
        <div class="col" data-rule-condition></div>
        <div class="grid2">
          ${field('delay', phrase('trigger.delay'), initial.delay ?? 2, { type: 'number', min: 0, max: 1440, required: true, hint: phrase('trigger.delay_help') })}
          ${field('cooldown', phrase('trigger.cooldown'), initial.cooldown ?? 60, { type: 'number', min: 1, max: 10080, required: true, hint: phrase('trigger.cooldown_help') })}
        </div>
        ${toggle('dry_run', phrase('trigger.dry_run'), initial.dry_run ?? true, 'trigger-dry')}
        <small data-rule-mode></small>
        <div data-rule-permissions role="status"></div>
        ${memberWorkflow() ? html`<small data-member-rule></small>` : ''}
        <div class="actions">
          ${button('trigger-test', phrase('trigger.simulate'), { symbol: 'monitor' })}
        </div>
        <div class="grant-review" role="status" data-rule-preview hidden></div>
      `,
      canSave ? (memberWorkflow() ? phrase('clients.send') : phrase('trigger.save')) : '',
      r?.id || '',
    ),
  );
  const f = $('[data-form=trigger-save]');
  contexts.set(f, { r, node, services, issue, ask: initial.ask ?? true, ticket: 0 });
  choices(
    f,
    signal,
    initial.action || 'notify',
    initial.signal === 'disk' ? initial.threshold : initial.service,
  );
  showMode(f);
  f.addEventListener('input', () => {
    const ctx = contexts.get(f);
    ctx.ticket++;
    if (f.elements.ask) ctx.ask = f.elements.ask.checked;
    f.querySelector('[data-rule-preview]').hidden = true;
  });
}
function showMode(f) {
  if (memberWorkflow()) {
    const rule = {
      signal: f.elements.signal.value,
      action: f.elements.action.value,
      dry_run: f.elements.dry_run.checked,
    };
    const save = canRule('save', rule),
      submit = f.querySelector('[type=submit]');
    if (submit) submit.hidden = !save;
    f.querySelector('[data-action=trigger-test]').hidden = !canRule('test', rule);
    setText(
      f.querySelector('[data-member-rule]'),
      save ? phrase('trigger.owner') : phrase('trigger.test_only'),
    );
  }
  const blocked = !f.elements.dry_run.checked && missingFeatures(f).length > 0;
  const submit = f.querySelector('[type=submit]');
  if (submit) submit.disabled = blocked;
  setText(
    f.querySelector('[data-rule-mode]'),
    f.elements.dry_run.checked
      ? phrase('trigger.log_only')
      : blocked
        ? phrase('trigger.choose_notify')
        : phrase('trigger.author_access'),
  );
}
onChange('trigger-dry', (_, el) => showMode(el.form));
onChange('trigger-signal', (value, el) => {
  choices(el.form, value, 'notify');
  showMode(el.form);
});
onChange('trigger-service', (_, el) => advice(el.form));
onChange('trigger-action', (_, el) => {
  advice(el.form);
  showMode(el.form);
});
on('trigger-new', (_, b) => edit(null, b));
on('trigger-edit', (id, b) => edit(find(id), b));
function payload(f) {
  const ctx = contexts.get(f);
  const values = Object.fromEntries(new FormData(f));
  const rule = {
    name: values.name.trim(),
    signal: values.signal,
    action: values.action,
    delay: Number(values.delay),
    cooldown: Number(values.cooldown),
    ask: !!values.ask,
    dry_run: !!values.dry_run,
  };
  if (ctx.node !== state.node) throw new MessageError(phrase('trigger.moved'));
  if (rule.signal === 'service') {
    if (!values.service) throw new MessageError(phrase('trigger.choose_service'));
    rule.service = values.service;
  }
  if (rule.signal === 'disk') rule.threshold = Number(values.threshold);
  return { ...(ctx.r ? ref(ctx.r) : {}), node: ctx.node, rule };
}
on('trigger-test', async (_, b) => {
  const f = b.form;
  if (!f.reportValidity()) return;
  const ctx = contexts.get(f);
  const ticket = ++ctx.ticket;
  const msg = f.querySelector('[data-rule-preview]');
  setText(msg, phrase('trigger.checking'));
  msg.hidden = false;
  const request = payload(f);
  if (!canRule('test', request.rule)) throw new MessageError(phrase('trigger.denied_check'));
  const response = viewed(await panel('trigger-test', request));
  if (!f.isConnected || ctx.ticket !== ticket) return;
  const title =
    response.active == null
      ? phrase('state.no_data')
      : response.active
        ? phrase('trigger.true')
        : phrase('trigger.false');
  paint(
    msg,
    html`<b>${title}</b><span>${response.reason}</span><small>${response.description}</small>
      ${!response.allowed ? html`<small class="warn">${phrase('trigger.review')}</small>` : ''} `,
  );
});
onForm('trigger-save', async (_, f) => {
  const body = payload(f);
  if (!canRule('save', body.rule)) throw new MessageError(phrase('trigger.scope'));
  const save = async () => {
    if (!(await workflowWrite('trigger-save', { ...body, confirm: true }))) return;
    close();
    toast(phrase('trigger.saved'));
    refresh();
  };
  if (!body.rule.dry_run && body.rule.action !== 'notify') {
    const action =
      body.rule.action === 'restart'
        ? body.rule.ask
          ? phrase('trigger.request_restart')
          : phrase('trigger.restart')
        : phrase('trigger.cleanup');
    const what =
      body.rule.service ||
      phrase('trigger.disk_target', { threshold: percentage(body.rule.threshold, 0) });
    confirmAction(
      phrase('trigger.enable'),
      phrase('trigger.effect', {
        server: host(),
        target: what,
        action,
        delay: body.rule.delay,
        cooldown: body.rule.cooldown,
      }),
      phrase('action.save'),
      save,
      'primary',
    );
  } else await save();
});
