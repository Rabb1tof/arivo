import { number, listText } from './format.js';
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
  heading,
  on,
  onChange,
  onForm,
  confirmAction,
  toast,
  empty,
  stamp,
  bytes,
} from './components.js';
import { panel, state, go, refresh, backgroundRefresh } from './client.js';
import { nodeName, unavailable } from './targets.js';
import { memberWorkflow, canCare, workflowWrite } from './workflow-access.js';
import {
  phrase,
  setText,
  joinText,
  separateText,
  MessageError,
  displayFields,
  eventCaption,
} from './language.js';

const names = {
  telegram: 'Telegram',
  discord: 'Discord',
  mail: phrase('channel.mail'),
  webhook: phrase('care.webhook'),
};
const states = {
  done: phrase('release.done'),
  running: phrase('inbox.running'),
  failed: phrase('care.stopped'),
  waiting: phrase('delivery.waiting'),
  paused: phrase('action.pause'),
  stopping: phrase('care.stopping'),
  cancelled: phrase('clean.cancelled'),
};
const contexts = new WeakMap();
const title = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const block = () => $('#care-flow');
const ctx = () => contexts.get(block());

export const planButton = () => button('care-open', phrase('care.once'), { symbol: 'list' });
on('care-open', () => go(memberWorkflow() ? 'workflows' : 'jobs', 'care'));

function stage(row) {
  const step = displayFields(row, 'label', 'impact', 'message');
  const p = step.planned;
  return html`<div class="grant-row">
    <div class="spread wrap">
      <b>${step.label}</b>
      <span class="${step.state === 'failed' ? 'warn' : step.state === 'done' ? 'good' : 'soft'}"
        >${states[step.state]}</span
      >
    </div>
    ${p?.update ? html`<div>${p.from || phrase('care.current')} → ${p.to || phrase('care.verified')}</div>` : ''}
    ${
      p?.packages?.length
        ? html`<details class="workflow-details">
            <summary>${phrase('care.packages', { count: p.packages.length })}</summary>
            <div class="col">
              ${p.packages.map((pkg) => html`<div class="break">${pkg.id} · ${pkg.current || phrase('care.installation')} → ${pkg.version}</div>`)}
              <small
                >${phrase('care.download', { download: bytes(p.download), space: bytes(p.space) })}</small
              >
              <small
                >${phrase('care.affected', { services: p.services?.length ? listText(p.services) : phrase('care.no_services') })}</small
              >
            </div>
          </details>`
        : ''
    }
    ${step.impact ? html`<small class="gold">${step.impact}</small>` : ''}
    ${step.message ? html`<div>${step.message}</div>` : ''}
    ${step.at ? html`<small>${stamp(step.at)}</small>` : ''}
  </div>`;
}
function planView(plan, review = false) {
  const p = displayFields(plan, 'message');
  return html`<div class="col">
    <div class="spread wrap">
      <b>${review ? phrase('care.review') : states[p.state]}</b
      ><span>${stamp(p.start)} — ${stamp(p.end)}</span>
    </div>
    <small>${phrase('care.root', { size: p.spec.min_free_mib })}</small>
    ${p.message ? html`<p role="status" class="break ${p.state === 'paused' ? 'warn' : ''}">${p.message}</p>` : ''}
    ${p.blocked.map((s, i) => html`<p class="warn break" role="alert">${eventCaption({ presentation: p.blocked_labels?.[i] }) || s}</p>`)}
    ${p.servers.map(
      (host, i) =>
        html`<section class="workflow-host">
          <h3 class="break">${number(i + 1, 0)}. ${host.name || title(host.node)}</h3>
          <small
            >${phrase('care.report', { size: bytes(host.free), channels: host.channels.length ? listText(host.channels.map((k) => names[k])) : phrase('care.panel_only') })}</small
          >
          ${host.services.length ? html`<small class="break">${phrase('care.verify_services', { services: listText(host.services) })}</small>` : ''}
          ${p.steps.filter((v) => v.index === i).map(stage)}
          ${!review && p.steps.some((v) => v.index === i && v.reboot) ? (memberWorkflow() ? html`<small>${phrase('care.reboot_help')}</small>` : button('care-os', phrase('care.os'), { id: host.node })) : ''}
        </section>`,
    )}
    ${p.risk ? html`<p>${phrase('care.downtime')}</p>` : html`<small>${phrase('care.no_downtime')}</small>`}
  </div>`;
}
function recoveryHint(p) {
  const recovery = p.steps[p.next]?.recovery;
  if (recovery === 'unknown') return phrase('care.uncertain');
  if (recovery === 'not_started') return phrase('care.not_sent');
  if (recovery === 'applied') return phrase('care.verification_only');
  return phrase('care.continue_help');
}
function summary(p) {
  const paused = p.state === 'paused';
  const expired = p.end <= Date.now() / 1000;
  const uncertain = p.steps[p.next]?.recovery === 'unknown';
  return card(
    phrase('care.author', { author: p.author }),
    html`<div class="col" data-current-plan>
      ${planView(p)} ${paused ? html`<small data-care-recovery>${recoveryHint(p)}</small>` : ''}
      ${paused && expired ? html`<small>${phrase('care.window_closed')}</small>` : ''}
      <div class="actions">
        ${memberWorkflow() ? '' : button('go', phrase('log.title'), { id: 'events', symbol: 'events' })}
        ${['done', 'cancelled'].includes(p.state) && canCare('plan') ? button('care-open', phrase('care.new'), { kind: 'primary' }) : ''}
        ${paused && !expired && canCare('resume', p.spec.servers) ? primary('care-resume', uncertain ? phrase('care.resume') : phrase('action.resume'), 'rotate') : ''}
        ${['running', 'waiting', 'paused'].includes(p.state) && canCare('stop', p.spec.servers) ? button('care-stop', paused ? phrase('care.cancel') : phrase('care.pause'), { kind: paused ? 'danger' : '' }) : ''}
      </div>
    </div>`,
  );
}
function pickServers(list) {
  return card(
    phrase('care.servers'),
    form(
      'care-nodes',
      html`
        <p>${phrase('care.order')}</p>
        <div class="workflow-order">
          ${list.map(
            (n) =>
              html`<div class="list-row">
                <label class="row grow"
                  ><input
                    type="checkbox"
                    class="switch"
                    name="servers"
                    value="${n.id}"
                    ${n.id === state.node && !unavailable(n) ? 'checked' : ''}
                    ${unavailable(n) ? 'disabled' : ''}
                  />
                  <span class="break"
                    >${nodeName(n)}${unavailable(n) ? html`<small>${unavailable(n)}</small>` : ''}</span
                  >
                </label>
                ${
                  list.length > 1 && !unavailable(n)
                    ? html`<div class="actions">
                        ${button('care-move', phrase('action.up'), { id: 'up', title: phrase('care.move_up', { server: nodeName(n) }) })}
                        ${button('care-move', phrase('action.down'), { id: 'down', title: phrase('care.move_down', { server: nodeName(n) }) })}
                      </div>`
                    : ''
                }
              </div>`,
          )}
        </div>
        <small role="status" data-loading></small>
      `,
      phrase('care.actions'),
    ),
  );
}

export async function care(signal) {
  const { plan, busy } = canCare('status')
    ? await panel('care-status', {}, signal)
    : { plan: null };
  const hosts = state.nodes.filter((n) => canCare('options', [{ node: n.id }]));
  if (busy)
    return {
      view: card(phrase('jobs.care'), empty(phrase('care.other'))),
    };
  const choices = hosts.filter((n) => canCare('plan', [{ node: n.id }]));
  if (!plan && !choices.length && memberWorkflow()) {
    const current = hosts.find((n) => n.id === state.node);
    if (!current)
      return {
        view: card(phrase('jobs.care'), empty(phrase('care.no_plan'))),
      };
    const options = await panel('care-options', { node: current.id }, signal);
    return {
      view: card(
        phrase('care.readiness'),
        html`<div class="col">
          <b class="break"
            >${phrase('care.space', { server: title(current.id), free: bytes(options.free) })}</b
          >
          <span
            >${phrase('care.counters', { services: options.services.length, instances: options.instances.length, packages: options.packages.length })}</span
          >
          <small>${phrase('care.one_server')}</small>
        </div>`,
      ),
    };
  }
  let timer;
  const active = plan && !['done', 'cancelled'].includes(plan.state);
  const page = { plan, signal };
  return {
    view: html`<div id="care-flow" class="col">
      ${heading(phrase('care.steps'), memberWorkflow() ? '' : button('go', phrase('care.jobs'), { id: 'jobs' }))}
      ${
        active || (plan && (state.tab === 'result' || !choices.length))
          ? summary(plan)
          : html`
              ${
                plan
                  ? html`<details class="workflow-details">
                      <summary>
                        ${phrase('care.previous', { state: states[plan.state] || phrase('operation.unconfirmed') })}
                      </summary>
                      ${summary(plan)}
                    </details>`
                  : ''
              }
              <div id="care-choose">${pickServers(choices)}</div>
              <div id="care-config" hidden></div>
              <div id="care-review" hidden></div>
            `
      }
    </div>`,
    mount() {
      contexts.set(block(), page);
      if (active && plan.state !== 'paused') {
        const watch = () => {
          if (signal.aborted) return;
          if (
            !document.hidden &&
            !$('#modal').open &&
            !document.activeElement?.closest('#care-flow') &&
            !$('#care-flow details[open]')
          )
            backgroundRefresh();
          else timer = setTimeout(watch, 4000);
        };
        timer = setTimeout(watch, 4000);
      }
    },
    dispose() {
      clearTimeout(timer);
    },
  };
}

on('care-move', (dir, b) => {
  const row = b.closest('.list-row');
  const after = dir === 'down';
  const sibling = after ? row.nextElementSibling : row.previousElementSibling;
  if (!sibling) return;
  if (after) sibling.after(row);
  else sibling.before(row);
  b.focus();
});
function checks(key, items, none) {
  return items.length
    ? html`<div class="col workflow-choices">
        ${items.map(
          (i) =>
            html`<label class="row">
              <input type="checkbox" name="${key}" value="${i.id}" ${i.checked ? 'checked' : ''} />
              <span class="grow break"
                >${i.name || i.id}${i.description ? html`<small>${i.description}</small>` : ''}</span
              >
            </label>`,
        )}
      </div>`
    : html`<small>${none}</small>`;
}
function machine(options, i) {
  const node = options.node;
  if (memberWorkflow()) {
    const allow = (key, id) => canCare('plan', [{ node, [key]: [id] }]);
    options = {
      ...options,
      services: options.services.filter((s) => allow('services', s.id)),
      packages: options.packages.filter((p) => allow('packages', p.id)),
      instances: options.instances.map((r) => ({
        ...r,
        backup: r.backup && allow('backups', r.id),
        update: r.update && allow('apps', r.id),
      })),
      channels: options.channels.filter((c) => allow('channels', c)),
    };
  }
  const monitored = options.services
    .filter((s) => s.monitor)
    .slice(0, 32)
    .map((s) => s.id);
  const updateList = options.packages.map((p) => ({
    id: p.id,
    description: joinText(
      p.current + ' → ' + p.version,
      p.security ? joinText(' ', phrase('care.security')) : '',
    ),
  }));
  return html`<section class="workflow-host" data-plan-node="${node}">
    <div class="spread wrap">
      <h3 class="break">${number(i + 1, 0)}. ${title(node)}</h3>
      <span>${phrase('care.free')} ${bytes(options.free)}</span>
    </div>
    ${options.reboot ? html`<small class="gold">${phrase('care.pending_reboot')}</small>` : ''}
    ${options.warnings.map((x, i) => html`<small>${options.warning_keys?.[i]?.startsWith('server.care.') ? phrase(options.warning_keys[i]) : x}</small>`)}
    <details class="workflow-details">
      <summary>${phrase('care.to_check', { count: options.services.length })}</summary>
      <small>${phrase('care.service_help')}</small>
      ${checks(
        'services' + i,
        options.services.map((r) => ({ ...r, checked: monitored.includes(r.id) })),
        phrase('care.no_running'),
      )}
    </details>
    <details class="workflow-details">
      <summary>${phrase('care.backup_restore')}</summary>
      ${checks(
        'backups' + i,
        options.instances.filter((r) => r.backup),
        phrase('care.no_compose'),
      )}
    </details>
    <details class="workflow-details">
      <summary>${phrase('care.system', { count: updateList.length })}</summary>
      ${updateList.length ? html`<small>${phrase('care.choose_packages')}</small>` : ''}
      ${checks('packages' + i, updateList, phrase('care.no_updates'))}
    </details>
    <details class="workflow-details">
      <summary>${phrase('care.update_apps')}</summary>
      ${checks(
        'apps' + i,
        options.instances.filter((r) => r.update),
        phrase('care.no_apps'),
      )}
    </details>
    <details class="workflow-details">
      <summary>${phrase('care.recipients')}</summary>
      ${checks(
        'channels' + i,
        options.channels.map((id) => ({ id, name: names[id] })),
        phrase('care.no_recipients'),
      )}
      <small>${phrase('care.privacy')}</small>
    </details>
    <small class="break" role="status" data-plan-count></small>
  </section>`;
}
function counts(f) {
  f.querySelectorAll('[data-plan-node]').forEach((el, i) => {
    const choices = new FormData(f);
    setText(
      el.querySelector('[data-plan-count]'),
      separateText(
        [
          ['services', phrase('services.units')],
          ['backups', phrase('care.backups')],
          ['packages', phrase('audit.packages')],
          ['apps', phrase('care.apps')],
          ['channels', phrase('alerts.recipients')],
        ].map(([key, label]) => joinText(label, ' · ', number(choices.getAll(key + i).length, 0))),
        '   ',
      ),
    );
  });
}
onForm('care-nodes', async (_, f) => {
  const page = ctx();
  const nodes = new FormData(f).getAll('servers');
  if (!nodes.length || nodes.length > 8) throw new MessageError(phrase('care.min_servers'));
  const output = f.querySelector('[data-loading]');
  const options = [];
  try {
    for (const node of nodes) {
      setText(output, phrase('care.options', { server: title(node) }));
      options.push(await panel('care-options', { node }, page.signal));
      if (!f.isConnected || ctx() !== page) return;
    }
  } finally {
    output.textContent = '';
  }
  if (nodes.join() !== new FormData(f).getAll('servers').join())
    throw new MessageError(phrase('care.changed'));
  const target = $('#care-config');
  paint(
    target,
    card(
      phrase('care.select'),
      form(
        'care-plan',
        html`
          <small>${phrase('care.always')}</small>
          ${options.map(machine)}
          ${field('minimum', phrase('care.min_space'), 512, { type: 'number', required: true, min: 1, max: 1000000000 })}
          <div class="grid2">
            ${field('start', phrase('care.start'), '', { type: 'datetime-local', hint: phrase('care.immediate') })}
            ${select(
              'duration',
              phrase('jobs.window'),
              [
                [30, phrase('care.half_hour')],
                [60, phrase('log.hour')],
                [120, phrase('care.two_hours')],
                [240, phrase('care.four_hours')],
              ],
              120,
            )}
          </div>
          <small>${phrase('care.time_help')}</small>
          <div>${button('care-edit-nodes', phrase('care.edit_servers'))}</div>
          <small role="status" data-checking></small>
        `,
        phrase('care.review_plan'),
      ),
    ),
  );
  page.options = options;
  const formEl = target.querySelector('form');
  counts(formEl);
  formEl.addEventListener('change', () => counts(formEl));
  $('#care-choose').hidden = true;
  target.hidden = false;
  target.scrollIntoView({ block: 'start' });
});
on('care-edit-nodes', () => {
  $('#care-config').hidden = true;
  $('#care-choose').hidden = false;
  $('#care-choose').scrollIntoView({ block: 'start' });
});
on('care-edit', () => {
  $('#care-review').hidden = true;
  $('#care-config').hidden = false;
  $('#care-config').scrollIntoView({ block: 'start' });
});
onForm('care-plan', async (d, f) => {
  const page = ctx();
  const selection = new FormData(f);
  const servers = page.options.map(({ node }, i) => ({
    node,
    ...Object.fromEntries(
      ['services', 'backups', 'packages', 'apps', 'channels'].map((key) => [
        key,
        selection.getAll(key + i),
      ]),
    ),
  }));
  if (!canCare('plan', servers)) throw new MessageError(phrase('care.assignment'));
  const start = d.start ? Math.floor(Date.parse(d.start) / 1000) : Math.floor(Date.now() / 1000);
  if (!Number.isFinite(start)) throw new MessageError(phrase('care.time_error'));
  const marker = f.querySelector('[data-checking]');
  setText(marker, phrase('care.checking'));
  let p;
  try {
    p = await panel(
      'care-plan',
      { servers, min_free_mib: Number(d.minimum), start, end: start + Number(d.duration) * 60 },
      page.signal,
    );
  } finally {
    marker.textContent = '';
  }
  if (!f.isConnected || ctx() !== page || $('#care-config').hidden) return;
  if (new URLSearchParams(selection).toString() !== new URLSearchParams(new FormData(f)).toString())
    throw new MessageError(phrase('care.stale'));
  page.preview = p;
  const startAllowed = canCare('start', p.spec.servers);
  const review = $('#care-review');
  paint(
    review,
    card(
      phrase('care.launch'),
      form(
        'care-confirm',
        html`
          ${planView(p, true)}
          ${!startAllowed ? html`<small>${phrase('care.review_only')}</small>` : !p.blocked.length && p.risk ? toggle('impact', phrase('care.accept'), false) : ''}
          <div>${button('care-edit', phrase('care.edit'))}</div>
        `,
        p.blocked.length || !startAllowed
          ? ''
          : memberWorkflow()
            ? phrase('clients.send')
            : p.start > Date.now() / 1000
              ? phrase('care.schedule')
              : phrase('care.run'),
      ),
    ),
  );
  $('#care-config').hidden = true;
  review.hidden = false;
  review.scrollIntoView({ block: 'start' });
});
onForm('care-confirm', async (d, f) => {
  const p = ctx().preview;
  if (!p || p.blocked.length) throw new MessageError(phrase('care.fix'));
  if (p.risk && !d.impact) throw new MessageError(phrase('care.confirm'));
  if (!canCare('start', p.spec.servers)) throw new MessageError(phrase('care.check_access'));
  if (
    !(await workflowWrite('care-start', { ...p.spec, id: p.id, confirm: true, impact: !!d.impact }))
  )
    return;
  if (f.isConnected) {
    toast(phrase('care.accepted'));
    go(memberWorkflow() ? 'workflows' : 'jobs', 'care', 'result');
  }
});
on('care-os', (node) =>
  window.dispatchEvent(
    new CustomEvent('task-open', { detail: { node, route: 'updates', id: 'system' } }),
  ),
);
on('care-resume', () => {
  const p = ctx().plan;
  const uncertain = p.steps[p.next]?.recovery === 'unknown';
  confirmAction(
    uncertain ? phrase('care.confirm_resume') : phrase('care.continue'),
    html`<div class="col">
      <p>${recoveryHint(p)}</p>
      <p>
        ${uncertain ? phrase('care.next_steps') : phrase('care.precheck')}
        ${p.risk ? phrase('care.restart_warning') : ''}
      </p>
    </div>`,
    memberWorkflow()
      ? phrase('clients.send')
      : uncertain
        ? phrase('care.resume')
        : phrase('action.resume'),
    async () => {
      if (
        !(await workflowWrite('care-resume', {
          id: p.id,
          cycle: p.cycle,
          confirm: true,
          impact: p.risk,
        }))
      )
        return;
      refresh();
    },
    'primary',
  );
});
on('care-stop', () => {
  const p = ctx().plan;
  const cancel = p.state === 'paused';
  confirmAction(
    cancel ? phrase('care.cancel_title') : phrase('care.pause_title'),
    cancel ? phrase('care.changes_kept') : phrase('care.in_progress'),
    cancel ? phrase('care.cancel_steps') : phrase('care.pause'),
    async () => {
      if (!(await workflowWrite('care-stop', { id: p.id, cycle: p.cycle, confirm: true }))) return;
      refresh();
    },
  );
});
