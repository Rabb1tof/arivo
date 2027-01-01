import { phrase, eventCaption, MessageError, errorText, joinText, setText } from './language.js';
import { listText, number } from './format.js';
// The destination selection is local to this form. It must not move the
// sidebar's active server or expose stored environment values to the browser.
import {
  $,
  html,
  help,
  paint,
  pendingContent,
  form,
  on,
  onForm,
  button,
  icon,
  heading,
  card,
  facts,
  dialog,
  close,
  confirmAction,
  toast,
  empty,
  stamp,
} from './components.js';
import { state, panel, call, go, refresh, requestId } from './client.js';
import { nodeName, unavailable } from './targets.js';
import { instanceState } from './instance-state.js';
import { observePlacement } from './deployments.js';
import { bindingLabel } from './container-ports.js';
import { imagePins } from './template-images.js';
import { withData, migrationForm, migrationResult, rememberConfiguration } from './migration.js';

const label = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const block = (n) =>
  unavailable(n) || (!n.local && /^0\.[01]\./.test(n.version) ? phrase('placement.upgrade') : '');
const multiple = (nodes) =>
  html`<div class="placement-list">
    ${nodes.map(
      (n) =>
        html`<label class="placement-option">
          <input type="checkbox" name="additional" value="${n.id}" ${block(n) ? 'disabled' : ''} />
          <span class="grow break">${nodeName(n)}</span>
          <small>${block(n) || n.snapshot?.host?.os || phrase('state.online')}</small>
        </label>`,
    )}
  </div>`;
export function destinations(nodes, current) {
  if (nodes.length < 2) return '';
  return html`<div class="col placement-choice">
    <label class="field"
      >${phrase('placement.target')}
      <select
        name="destination"
        aria-label="${phrase('placement.target')}"
        data-change="destination"
      >
        ${unavailable(nodes.find((n) => n.id === current)) ? html`<option value="" selected disabled>${phrase('placement.choose')}</option>` : ''}
        ${nodes.map((n) => html`<option value="${n.id}" ${!unavailable(n) && current === n.id ? 'selected' : ''} ${unavailable(n) ? 'disabled' : ''}>${nodeName(n)}${unavailable(n) ? joinText(' · ', unavailable(n)) : ''}</option>`)}
      </select>
    </label>
    <details class="also-deploy">
      <summary>
        <span>${phrase('placement.add')}</span>
        ${help(phrase('placement.group_hint'), phrase('placement.group'))}
      </summary>
      ${multiple(nodes)}
    </details>
  </div>`;
}
export function selected(f) {
  const primary = f.elements.destination?.value ?? state.node;
  if (!primary) throw new MessageError(phrase('placement.select'));
  const values = [primary, ...new FormData(f).getAll('additional')];
  if (values.length > 16) throw new MessageError(phrase('placement.too_many'));
  return values;
}
export function syncDestinations(f) {
  if (!f.elements.destination) return;
  const main = f.elements.destination.value;
  f.targetNode = main;
  const selection = f.querySelector('.also-deploy');
  for (const input of selection.querySelectorAll('input')) {
    const same = input.value === main;
    input.closest('label').hidden = same;
    if (same) input.checked = false;
  }
  const count = selection.querySelectorAll(':checked').length;
  setText(
    selection.querySelector('summary span'),
    count ? phrase('placement.additional', { count }) : phrase('placement.add'),
  );
}

const drafts = new WeakMap();
export async function reviewPlacement(input, f) {
  if (
    input.config?.image_tag &&
    input.targets.some((id) => !state.nodes.find((n) => n.id === id)?.template_image_tags)
  )
    throw new MessageError(phrase('template_tag.legacy'));
  const before = JSON.stringify([...new FormData(f)]);
  const submit = f.querySelector('button[type=submit]');
  const disabled = submit.disabled;
  const restore = pendingContent(submit, phrase('placement.checking'));
  submit.disabled = true;
  let result;
  try {
    result = await panel('placement-review', input);
  } finally {
    restore();
    submit.disabled = disabled;
  }
  if (!f.isConnected) return;
  if (before !== JSON.stringify([...new FormData(f)]))
    throw new MessageError(phrase('placement.changed'));
  const old = input.source;
  const targets = result.targets;
  const data = html`<div class="col">
    <div>
      <div class="row">
        <h3 class="break">${result.instance}</h3>
        ${help(old ? phrase('placement.keep_source') : phrase('placement.independent'), phrase('placement.order'))}
      </div>
      <small
        >${old ? phrase('placement.from', { server: label(old) }) : phrase('placement.new')} ·
        ${result.method}</small
      >
    </div>
    <div class="placement-list">
      ${targets.map(
        (t) =>
          html`<div class="placement-option">
              ${icon('check', 16)}<span class="grow break">${t.name}</span>
              <small
                >${t.changes ? phrase('placement.changes', { count: t.changes }) : phrase('trigger.checked')}</small
              >
            </div>
            ${imagePins(t.template_pins, input.config?.image_tag)}`,
      )}
    </div>
    ${facts([
      [phrase('placement.servers'), number(targets.length, 0)],
      ...(old && input.mode === 'copy'
        ? [[phrase('placement.original'), phrase('placement.copy_only')]]
        : []),
      ...(result.revision ? [[phrase('deploy.commit'), result.revision.slice(0, 12)]] : []),
      [phrase('delegation.variables'), number(result.variables, 0)],
      [phrase('placement.http'), result.publish || phrase('placement.closed')],
      ...(result.ports || []).map((p) => [phrase('project.port'), bindingLabel(p)]),
      [phrase('navigation.domains'), result.domains.length ? listText(result.domains) : '—'],
      [phrase('inbox.check_event'), result.health || phrase('placement.processes')],
    ])}
  </div>`;
  const consent = result.parallel_required
    ? html`<label class="migration-consent"
        ><input type="checkbox" name="confirm_parallel" required /><span
          >${phrase('placement.parallel')}</span
        ></label
      >`
    : '';
  dialog(
    phrase('placement.confirm'),
    form(
      'start-placement',
      html`${data}${consent}`,
      phrase('placement.start', { count: targets.length }),
      result.id,
    ),
  );
  if (input.config)
    drafts.set($('#modal [data-form=start-placement]'), { config: input.config, sourceForm: f });
}
onForm('start-placement', async (values, f, id) => {
  const submit = f.querySelector('button[type=submit]');
  const restore = pendingContent(submit, phrase('placement.sending'));
  submit.disabled = true;
  const draft = drafts.get(f);
  // The selected executors now own the one-time grants. Navigating away from
  // the editor must not invalidate an operation still waiting on another node.
  if (draft) draft.sourceForm.submittedAccess = true;
  let plan;
  try {
    plan = await panel('placement-start', {
      id,
      config: draft?.config,
      ...(values.confirm_parallel ? { confirm_parallel: true } : {}),
    });
  } finally {
    submit.disabled = false;
    restore();
  }
  if (!f.isConnected) return;
  close();
  observePlacement(plan);
  go('placement', plan.id);
});

on('transfer', async (id, el) => {
  const source = state.node;
  const [nodes, items] = await Promise.all([panel('nodes'), call('projects')]);
  if (!el.isConnected || source !== state.node) return;
  const app = items.find((p) => p.id === id);
  if (!app) throw new MessageError(phrase('version.gone'));
  if (['unknown', 'recovery'].includes(instanceState(app)))
    throw new MessageError(phrase('placement.unknown'));
  state.nodes = nodes;
  const from = nodes.find((n) => n.id === source);
  if (block(from)) throw new MessageError(block(from));
  const candidates = nodes.filter((n) => n.id !== source);
  const context = {
    app,
    source,
    candidates,
    configuration: () => {
      dialog(
        phrase('placement.transfers'),
        form(
          'transfer',
          html`
            <div class="spread wrap">
              <h3 class="break">${id} · ${label(source)}</h3>
              ${withData(app) ? button('migration-data', phrase('placement.with_data')) : ''}
            </div>
            <p>${phrase('placement.sharing')}</p>
            ${multiple(candidates)}
            ${
              app.method !== 'systemd'
                ? html`<label class="migration-consent" data-copy-choice hidden>
                    <input type="checkbox" name="copy_only" disabled />
                    <span
                      >${phrase('placement.copy_choice')}
                      <small>${phrase('placement.must_verify')}</small>
                    </span>
                  </label>`
                : ''
            }
            ${!app.repo && app.method !== 'docker' && !app.inline_compose && !app.template ? html`<small class="break">${phrase('placement.file', { path: app.source })}</small>` : ''}
            <div class="placement-warning">
              ${phrase('placement.excluded')}
              ${app.method !== 'compose' ? phrase('placement.volumes') : ''}
            </div>
            <label class="migration-consent"
              ><input type="checkbox" name="data_ready" required />
              <span>${phrase('placement.consent')}</span></label
            >
          `,
          phrase('placement.verify'),
          id,
        ),
      );
      const transfer = $('[data-form=transfer]');
      const choice = transfer.querySelector('[data-copy-choice]');
      if (choice) {
        transfer.addEventListener('change', (event) => {
          if (event.target.name !== 'additional') return;
          const one = transfer.querySelectorAll('[name=additional]:checked').length === 1;
          choice.hidden = !one;
          transfer.elements.copy_only.disabled = !one;
          transfer.elements.copy_only.checked = false;
        });
      }
      rememberConfiguration(context);
    },
  };
  if (withData(app)) migrationForm(context);
  else context.configuration();
});
onForm('transfer', async (data, f, id) => {
  const targets = new FormData(f).getAll('additional');
  if (!targets.length) throw new MessageError(phrase('placement.one'));
  await reviewPlacement(
    {
      source: state.node,
      instance: id,
      mode: targets.length === 1 && !data.copy_only ? 'move' : 'copy',
      targets,
      data_ready: !!data.data_ready,
    },
    f,
  );
});

const phases = {
  review: phrase('panel_domain.waiting'),
  running: phrase('unit.starting'),
  done: phrase('release.done'),
  partial: phrase('placement.partial'),
  failed: phrase('placement.failed'),
  unknown: phrase('placement.both'),
  stopping: phrase('placement.stopping'),
  stopped: phrase('placement.complete'),
};
const active = (plan) => ['running', 'stopping'].includes(plan.state);
const lostStop = (plan) =>
  !plan.migration &&
  plan.mode === 'move' &&
  plan.state === 'unknown' &&
  plan.targets.length === 1 &&
  plan.targets[0].state === 'done';
const uncertain = (plan) => !plan.migration && plan.state === 'unknown' && !lostStop(plan);
const phase = (plan) =>
  lostStop(plan)
    ? phrase('placement.lost_stop')
    : uncertain(plan)
      ? phrase('clients.review')
      : phases[plan.state];
const titles = {
  deploy: phrase('placement.deploy'),
  move: phrase('placement.move'),
  copy: phrase('placement.copy'),
};

function resultCard(plan) {
  if (plan.migration) return migrationResult(plan);
  return card(
    plan.instance,
    html`<div class="col">
      <small>${titles[plan.mode]} · ${stamp(plan.created)} · ${plan.method}</small>
      ${plan.source ? html`<div class="row"><span class="soft">${phrase('placement.source')}</span><strong class="break">${label(plan.source)}</strong></div>` : ''}
      <div class="placement-list">
        ${plan.targets.map(
          (t) =>
            html`<div class="placement-result" data-target="${t.node}" data-state="${t.state}">
              <div class="row">
                ${t.state === 'running' ? html`<i class="task-ring"></i>` : icon(t.state === 'done' ? 'check' : 'alerts', 17)}
                <strong class="break">${t.name}</strong>
              </div>
              <span class="break">${eventCaption(t) || t.message || phases[t.state]}</span>
              ${t.state === 'done' ? button('open-placement', phrase('docker.open_instance'), { id: t.node }) : ''}
            </div>`,
        )}
      </div>
      ${plan.domains.length ? html`<div class="row"><small class="break">DNS · ${listText(plan.domains)}</small>${help(phrase('placement.dns'), phrase('placement.dns_settings'))}</div>` : ''}
      ${
        uncertain(plan)
          ? html`<div class="col" role="status">
              <p>${phrase('placement.lost')}</p>
              ${plan.mode === 'move' ? html`<small>${phrase('placement.only_verified')}</small>` : ''}
              <div>
                ${button('placement-detail', phrase('operation.check'), { id: plan.id, symbol: 'rotate' })}
              </div>
            </div>`
          : ''
      }
      ${
        lostStop(plan)
          ? html`<div class="placement-warning" role="status">
                ${phrase('placement.stop_unconfirmed')}
              </div>
              <div class="actions">
                ${button('open-placement', phrase('placement.check_source'), { id: plan.source })}
              </div>`
          : plan.mode === 'move' && plan.state === 'done'
            ? html`<div class="placement-warning">${phrase('placement.postcheck')}</div>
                <div class="actions">
                  ${button('stop-source', phrase('placement.stop'), { id: plan.id, kind: 'danger' })}
                </div>`
            : ''
      }
      ${plan.mode === 'move' && plan.state === 'stopped' ? html`<p>${phrase('placement.stopped')}</p>` : ''}
    </div>`,
    html`<span class="soft">${phase(plan)}</span>`,
  );
}
on('open-placement', (node, button) => {
  window.dispatchEvent(
    new CustomEvent('task-open', {
      detail: { node, route: 'project', id: button.closest('[data-instance]').dataset.instance },
    }),
  );
});
on('stop-source', async (id, source) => {
  const node = state.node;
  const owner = !state.member || state.access?.role === 'owner';
  const approval = owner ? {} : { request_id: requestId() };
  const current = () =>
    source.isConnected && state.route === 'placement' && state.id === id && state.node === node;
  const plan = await panel('placements', owner ? { id, review_stop: true } : { id });
  if (!current() || $('#modal').open) return;
  if (
    plan.id !== id ||
    plan.state !== 'done' ||
    plan.migration ||
    plan.mode !== 'move' ||
    plan.targets?.length !== 1
  ) {
    refresh();
    return;
  }
  const check = plan.stop_check;
  if (owner && plan.domains.length && !Array.isArray(check?.external))
    throw new MessageError(phrase('placement.publication'));
  const external = check?.external || [];
  if (
    external.length &&
    (!owner ||
      !check.ticket ||
      !Number.isInteger(check.expires) ||
      external.some((name) => !plan.domains.includes(name)))
  )
    throw new MessageError(phrase('placement.addresses'));
  confirmAction(
    phrase('placement.stop_confirm'),
    html`<span class="col break">
      <span
        >${phrase('placement.before_stop', { instance: plan.instance, source: label(plan.source), target: plan.targets[0].name })}</span
      >
      ${
        external.length
          ? html` <span class="warn"
                >${phrase('placement.verify_proxy', { server: plan.targets[0].name })}</span
              >
              ${external.map((name) => html`<code class="break">${name}</code>`)}
              <label class="migration-consent"
                ><input type="checkbox" name="confirm_external" required />
                <span>${phrase('placement.switched')}</span></label
              >
              <small
                >${phrase('placement.expiry', { deadline: stamp(check.expires, true) })}</small
              >`
          : ''
      }
      <span>${phrase('placement.preserved')}</span>
    </span>`,
    owner ? phrase('placement.verify_stop') : phrase('placement.send'),
    async () => {
      if (!current() || !confirm.isConnected || !$('#modal').open) return;
      if (external.length && !$('#modal [name=confirm_external]')?.checked)
        throw new MessageError(phrase('placement.external'));
      let result;
      try {
        result = await panel('placement-stop', {
          id,
          confirm_stop: true,
          ...approval,
          ...(external.length ? { confirm_external: true, external_ticket: check.ticket } : {}),
        });
      } catch (error) {
        if (!error.unknownOutcome && error.apiError && error.status < 500) throw error;
        result = { state: 'unknown' };
      }
      if (result.state === 'unknown' && current()) {
        // Closing the confirmation does not revoke a stop already sent.
        // Leave any newer dialog untouched and switch only the result card.
        paint(source.closest('[data-instance]'), resultCard({ ...plan, state: 'unknown' }));
        return;
      }
      if (!current() || !confirm.isConnected || !$('#modal').open) return;
      if (result.state === 'pending') toast(phrase('placement.requested'));
      else if (result.state === 'stopped') toast(phrase('placement.done'));
      else throw new MessageError(phrase('placement.retry'));
      refresh();
    },
  );
  const confirm = $('#modal [data-action=confirm]');
  if (external.length) {
    const checked = $('#modal [name=confirm_external]');
    confirm.disabled = true;
    checked.addEventListener('change', () => {
      confirm.disabled = !checked.checked;
    });
  }
});
on('placement-detail', (id) => go('placement', id));
export async function placements(signal) {
  const id = state.id;
  const result = await panel('placements', id ? { id } : {}, signal);
  const title = id ? titles[result.mode] : phrase('placement.recent');
  const render = (plan) => html`<div data-instance="${plan.instance}">${resultCard(plan)}</div>`;
  let timer,
    attempts = 0;
  async function poll() {
    if (signal.aborted) return;
    if (document.hidden) {
      timer = setTimeout(poll, 2500);
      return;
    }
    try {
      const plan = await panel('placements', { id }, signal);
      if (signal.aborted) return;
      if (!plan.migration) observePlacement(plan);
      paint('#placement-state', render(plan));
      if (uncertain(plan)) {
        if (++attempts < 12) timer = setTimeout(poll, 5000);
        return;
      }
      if (!active(plan)) return;
    } catch (error) {
      if (signal.aborted) return;
      if (!(error instanceof TypeError)) {
        paint(
          '#placement-state',
          empty(errorText(error), button('go', phrase('placement.projects'), { id: 'projects' })),
        );
        return;
      }
    }
    timer = setTimeout(poll, 2000);
  }
  return {
    view: html`${heading(title, html`<div class="actions">${id ? button('go', phrase('placement.all'), { id: 'placement' }) : ''}${button('go', phrase('navigation.projects'), { id: 'projects' })}</div>`)}
      <div id="placement-state" class="col">
        ${
          id
            ? render(result)
            : result.length
              ? result.map(
                  (plan) =>
                    html`<div class="card pad spread wrap">
                      <div>
                        <b class="break">${plan.instance}</b>
                        <div class="soft">
                          ${plan.migration ? phrase('placement.with', { mode: titles[plan.mode] }) : titles[plan.mode]}
                          · ${stamp(plan.created)} ·
                          ${phrase('placement.targets', { count: plan.targets.length })}
                        </div>
                      </div>
                      <div class="actions">
                        <span>${phase(plan)}</span
                        >${button('placement-detail', phrase('action.details_more'), { id: plan.id })}
                      </div>
                    </div>`,
                )
              : empty(phrase('placement.empty'))
        }
      </div>`,
    mount() {
      if (id && !result.migration) observePlacement(result);
      if (id && (active(result) || uncertain(result))) timer = setTimeout(poll, 1500);
    },
    dispose() {
      clearTimeout(timer);
    },
  };
}
