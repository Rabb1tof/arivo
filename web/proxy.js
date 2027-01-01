import { dateTime, number } from './format.js';
import {
  phrase,
  joinText,
  translated,
  setText,
  MessageError,
  errorText,
  eventCaption,
  displayFields,
  separateText,
} from './language.js';
import {
  $,
  html,
  paint,
  button,
  card,
  heading,
  help,
  on,
  onChange,
  onForm,
  field,
  select,
  form,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  icon,
  facts,
  stamp,
  toggle,
  primary,
} from './components.js';
import {
  state,
  call,
  mutate,
  refresh,
  go,
  requestId,
  proxyTransition,
  rememberProxyTransition,
} from './client.js';
import { nodeName } from './targets.js';
import { accessIssue, accessNote } from './server-access.js';
import { domainPolicy } from './domain-policy.js';
import { confirmDetach, parseNames, reservedNames } from './catalog.js';
import { reviewPorts } from './firewall.js';
import { mountNodeRoutes } from './node-routes.js';
import { dashboardControls } from './traefik-dashboard.js';
import { allowed } from './member-access.js';

const engines = {
  caddy: ['Caddy', phrase('gateway.caddy'), 'domains'],
  traefik: ['Traefik', phrase('gateway.traefik'), 'layers'],
  none: [phrase('profile.no_proxy'), phrase('gateway.direct'), 'terminal'],
};
const engineName = (id) => engines[id]?.[0] || '—';
const permission = (s) => s && (s.local || s.control);
const supported = (s) => s && (s.local || !/^0\.[012]\./.test(s.version));
const blocked = () => new DOMException(translated('ufw.changed'), 'AbortError');
let session;
function current() {
  if (!session || session.node !== state.node || session.signal.aborted) throw blocked();
  return session;
}
function writable() {
  const ctx = current();
  if (!ctx.write) throw new MessageError(phrase('gateway.permission'));
  return ctx;
}

export async function serverProxy(signal, node = state.node) {
  const server = state.nodes.find((n) => n.id === node);
  if (!supported(server)) return null;
  return call('proxy', {}, signal, node);
}
export function disabledProxy() {
  return html`<div class="proxy-callout">
    ${icon('terminal', 22)}
    <div class="grow">
      <div class="row">
        <b>${phrase('gateway.inactive')}</b>
        ${help(phrase('gateway.direct_hint'), phrase('gateway.domains'))}
      </div>
    </div>
    ${button('go', phrase('gateway.select'), { id: 'proxy' })}
  </div>`;
}
function pending(ctx) {
  const p = ctx.info.pending;
  if (!p) return '';
  if (p.kind === 'ports')
    return card(
      phrase('gateway.confirm'),
      html`<p>${phrase('gateway.before')}</p>
        ${button('go', phrase('ufw.review_ports'), { id: 'ports' })}`,
    );
  return html`<section class="card pad col proxy-pending">
    <div class="spread wrap">
      <h2>${phrase('gateway.check')}</h2>
      <strong id="proxy-deadline"></strong>
    </div>
    <strong>${engineName(ctx.info.engine)} → ${engineName(ctx.info.trial)}</strong>
    <p>${phrase('gateway.check_hint')}</p>
    ${
      ctx.control
        ? html`<div class="actions">
            ${button('undo-switch', phrase('gateway.undo'))}
            ${!ctx.limit && canConfirm(ctx.info) ? primary('keep-switch', phrase('gateway.keep'), 'check') : ''}
          </div>`
        : ''
    }
  </section>`;
}
function routes(ctx) {
  const info = ctx.info;
  return card(
    phrase('domain.routes'),
    html`<div class="gateway-stats">
        ${[
          [phrase('navigation.domains'), info.sites.filter((r) => !r.host.startsWith(':')).length],
          [phrase('gateway.ports'), info.sites.filter((r) => r.host.startsWith(':')).length],
          [phrase('gateway.additional'), info.routes.length],
        ].map(([label, n]) => html`<div><b>${number(n, 0)}</b><small>${label}</small></div>`)}
      </div>
      <div class="actions">
        ${button('go', phrase('navigation.domains'), { id: 'domains', symbol: 'domains' })}
        ${button('gateway-routes', phrase('domain.routes'), { symbol: 'layers' })}
        ${button('go', phrase('navigation.ports'), { id: 'ports', symbol: 'net' })}
      </div>
      ${
        info.local_ca
          ? html`<div class="proxy-ca">
              ${button('download-proxy-ca', phrase('gateway.download'), { symbol: 'download' })}
              <div class="row">
                <small>${phrase('gateway.fingerprint')}</small
                >${help(phrase('gateway.verify'), phrase('gateway.verification'))}
              </div>
              <code id="ca-digest" class="break"></code>
            </div>`
          : ''
      }`,
  );
}
export async function proxy(signal) {
  const node = state.node,
    server = state.nodes.find((n) => n.id === node);
  if (state.member && state.access?.role !== 'owner') {
    // The full-node route grant is independent of managing the proxy itself.
    const back = button('go', phrase('delegation.back'), { id: 'overview' });
    const info = allowed('node.proxy', '', true)
      ? await serverProxy(signal, node).catch(() => null)
      : null;
    if (!info || info.managed === false || info.engine !== 'traefik')
      return { view: empty(phrase('node_routes.unavailable'), back) };
    return {
      view: html`<div class="col proxy-screen">
        ${back}
        <div data-node-routes class="col"></div>
      </div>`,
      mount() {
        void mountNodeRoutes($('[data-node-routes]'), node, signal, info, dashboardControls);
      },
    };
  }
  if (!supported(server))
    return {
      view: empty(
        phrase('gateway.upgrade'),
        button('go', phrase('navigation.updates'), { id: 'updates' }),
      ),
    };
  const ctx = {
    node,
    signal,
    control: permission(server),
    limit: accessIssue('network', { node: server }),
    title: nodeName(server),
    local: node === 'local',
  };
  return {
    view: html`<div class="col proxy-screen"></div>`,
    mount() {
      session = ctx;
      ctx.root = $('.proxy-screen');
      document.addEventListener(
        'visibilitychange',
        () => {
          if (
            !document.hidden &&
            ctx.info?.pending?.kind === 'proxy' &&
            !ctx.job &&
            session === ctx
          )
            void inspect(ctx, start(ctx, {}));
        },
        { signal },
      );
      const marker = proxyTransition(node);
      const job = start(ctx, marker ? { ...marker, restored: true } : {});
      void inspect(ctx, job);
    },
    dispose() {
      stop(ctx);
      if (session === ctx) session = null;
    },
  };
}
function dashboard(ctx) {
  const { info, control } = ctx;
  const mode = info.trial || info.engine;
  const engine = engines[mode];
  const text = info.running
    ? phrase('status.running')
    : mode === 'none'
      ? phrase('gateway.off')
      : info.warning
        ? phrase('probe.attention')
        : phrase('gateway.idle');
  return html`${pending(ctx)}
    <section class="card pad col gateway-main">
      <div class="spread wrap">
        <div class="row">
          <span class="gateway-symbol">${icon(engine[2], 24)}</span>
          <div class="col tight">
            <small class="break">${ctx.title}</small>
            <h2>
              ${engine[0]}
              ${mode !== 'none' && info.version ? html`<small>${phrase('gateway.installed', { version: info.version })}</small>` : ''}
            </h2>
          </div>
        </div>
        <div class="row">
          <span class="status ${info.running ? '' : 'off'}"><i class="dot"></i>${text}</span
          >${button('reload-proxy', phrase('action.check'), { symbol: 'rotate' })}
        </div>
      </div>
      ${info.warning ? html`<div class="error">${displayFields(info, 'warning').warning}</div>` : ''}
      ${
        mode !== 'none' && info.pinned_version && info.pinned_version !== info.version
          ? html`<div class="proxy-callout">
              <span
                >${info.version ? '' : joinText(phrase('gateway.unknown_version'), ' ')}${phrase('gateway.available', { engine: engine[0], version: info.pinned_version })}</span
              >
              ${help(phrase('gateway.pinned'), phrase('gateway.version'))}
            </div>`
          : ''
      }
      ${!control ? html`<small>${phrase('gateway.observer')}</small>` : accessNote(ctx.limit, { open: !!info.pending })}
      ${
        info.conflicts.length
          ? html`<div class="proxy-callout">
              <div>
                <div class="row">
                  <b>${phrase('gateway.busy')}</b>
                  ${help(phrase('gateway.external_hint'), phrase('gateway.external'))}
                </div>
                <p>
                  ${separateText(info.conflicts.map((item, index) => eventCaption({ presentation: info.conflicts_labels?.[index] }) || item))}
                </p>
              </div>
            </div>`
          : ''
      }
    </section>
    ${mode === 'traefik' ? html`<div data-node-routes class="col"></div>` : ''}
    <div class="gateway-split">
      ${card(
        phrase('gateway.options'),
        html`<div class="proxy-options">
          ${Object.entries(engines).map(
            ([id, [label, hint, symbol]]) =>
              html`<div class="row proxy-option">
                <button
                  type="button"
                  class="engine-option"
                  data-action="choose-proxy"
                  data-id="${id}"
                  aria-pressed="${mode === id}"
                  ${mode === id || !ctx.write ? 'disabled' : ''}
                >
                  ${icon(symbol, 20)}<span class="grow"><b>${label}</b></span
                  ><i>${mode === id ? icon('check', 16) : ''}</i></button
                >${help(hint, phrase('gateway.help', { engine: label }))}
              </div>`,
          )}
        </div>`,
        '',
        phrase('gateway.switch_hint'),
      )}
      <div class="col">
        ${routes(ctx)}
        ${
          info.outcome?.time
            ? card(
                phrase('gateway.last'),
                html`<p class="break">${displayFields(info.outcome, 'summary').summary}</p>
                  <small>${stamp(info.outcome.time)}</small>`,
              )
            : ''
        }
      </div>
    </div>`;
}
function canConfirm(info) {
  const t = info.transition;
  return (
    info.pending?.kind === 'proxy' &&
    !!info.trial &&
    !info.warning &&
    t?.state !== 'running' &&
    !(
      t?.state === 'failed' &&
      t.action === 'proxy-apply' &&
      t.engine === info.trial &&
      (!info.pending.verified_request || info.pending.verified_request === t.request_id)
    )
  );
}
function active(ctx, job) {
  return session === ctx && state.node === ctx.node && !ctx.signal.aborted && ctx.job === job;
}
function stop(ctx) {
  clearTimeout(ctx.poll);
  clearInterval(ctx.tick);
  ctx.job = null;
}
function notice(job, phase, message = '') {
  const error = phase === 'failed' || phase === 'timeout';
  const title =
    phase === 'reconnecting'
      ? phrase('connection.panel')
      : phase === 'rollback'
        ? phrase('gateway.rollback')
        : phase === 'timeout'
          ? phrase('gateway.timeout')
          : phase === 'failed'
            ? phrase('packages.failed')
            : job.action === 'proxy-cancel'
              ? phrase('gateway.restoring')
              : job.action === 'proxy-confirm'
                ? phrase('gateway.saving')
                : job.action === 'proxy-apply'
                  ? phrase('gateway.applying')
                  : phrase('gateway.loading');
  return html`<section
    class="card pad col proxy-transition"
    data-state="${phase}"
    data-action-name="${job.action || ''}"
    role="${error ? 'alert' : 'status'}"
  >
    <div class="row">
      ${error ? icon('alerts') : html`<i class="task-ring" aria-hidden="true"></i>`}
      <h2>${title}</h2>
      ${error || !job.action ? '' : help(phrase('gateway.transition'), phrase('gateway.transition_help'))}
    </div>
    ${job.engine ? html`<strong>${job.title} · ${engineName(job.engine)}</strong>` : ''}
    ${message ? html`<p class="break">${message}</p>` : ''}
    ${phase === 'timeout' ? html`<div>${button('reload-proxy', phrase('gateway.again'), { symbol: 'rotate' })}</div>` : ''}
  </section>`;
}
function progress(ctx, job, phase) {
  if (job.phase === phase) return;
  job.phase = phase;
  paint(ctx.root, notice(job, phase));
}
function start(ctx, draft) {
  stop(ctx);
  ctx.write = false;
  const job = (ctx.job = {
    started: Date.now(),
    ...draft,
    title: ctx.title,
    attempt: 0,
    since: performance.now(),
  });
  const pending = ctx.root.querySelector('.proxy-pending');
  if (pending && job.action === 'proxy-confirm') {
    pending.querySelectorAll('button').forEach((button) => (button.disabled = true));
    setText(pending.querySelector('#proxy-deadline'), phrase('gateway.saving'));
  } else progress(ctx, job, job.expired ? 'rollback' : job.action ? 'running' : 'loading');
  return job;
}
function show(ctx, job, info, error = '') {
  stop(ctx);
  const trial = info?.pending?.kind === 'proxy';
  if (ctx.local && (!trial || error || job.action !== 'proxy-apply'))
    rememberProxyTransition(ctx.node, null);
  if (!info || info.managed === false) {
    paint(
      ctx.root,
      empty(
        error || phrase('gateway.executor'),
        error ? button('reload-proxy', phrase('gateway.again')) : '',
      ),
    );
    return;
  }
  ctx.info = {
    ...info,
    sites: info.sites || [],
    routes: info.routes || [],
    conflicts: info.conflicts || [],
  };
  ctx.write = ctx.control && !ctx.limit && !info.pending;
  paint(ctx.root, html`${error ? notice(job, 'failed', error) : ''}${dashboard(ctx)}`);
  const editor = ctx.root.querySelector('[data-node-routes]');
  if (editor) void mountNodeRoutes(editor, ctx.node, ctx.signal, ctx.info, dashboardControls);
  if (!trial) return;
  // Use the server's clock even when the browser's clock differs. Recompute
  // from elapsed time so a suspended tab cannot extend the confirmation.
  const until = performance.now() + (info.pending.deadline - info.time) * 1000;
  const deadline = $('#proxy-deadline');
  const tick = () => {
    const seconds = Math.max(0, Math.ceil((until - performance.now()) / 1000));
    if (seconds) setText(deadline, phrase('gateway.deadline', { seconds }));
    else {
      const rollback = start(ctx, {
        action: 'proxy-cancel',
        engine: info.engine,
        expired: info.pending.ticket,
      });
      void inspect(ctx, rollback);
    }
  };
  ctx.tick = setInterval(tick, 1000);
  tick();
}
async function probe(ctx) {
  const timeout = AbortSignal.timeout(ctx.local ? 5000 : 15000);
  const info = await serverProxy(
    AbortSignal.any ? AbortSignal.any([ctx.signal, timeout]) : timeout,
    ctx.node,
  );
  // An intermediate listener may answer with a success status and no useful
  // state. Do not lose the tab's operation id or stop polling on that response.
  if (info?.managed === false) return info;
  if (
    !Object.hasOwn(engines, info?.engine) ||
    (info.trial && !Object.hasOwn(engines, info.trial)) ||
    (info.pending?.kind === 'proxy' &&
      (!info.pending.ticket ||
        !Number.isFinite(info.time) ||
        !Number.isFinite(info.pending.deadline))) ||
    (info.transition && !['running', 'failed', 'done'].includes(info.transition.state)) ||
    ['sites', 'routes', 'conflicts'].some(
      (key) => info[key] != null && !Array.isArray(info[key]),
    ) ||
    info.sites?.some((site) => typeof site?.host !== 'string')
  )
    throw new MessageError(phrase('gateway.no_status'));
  return info;
}
// A temporary 404/502 from the front proxy is not an API refusal.
function rejected(e) {
  return e.apiError && e.status >= 400 && e.status < 500 && e.status !== 408 && e.status !== 429;
}
function retry(ctx, job, phase) {
  if (
    job.attempt >= 60 ||
    performance.now() - job.since >= (job.expired ? 60000 : job.action ? 240000 : 20000)
  ) {
    stop(ctx);
    if (ctx.local) rememberProxyTransition(ctx.node, null);
    paint(ctx.root, notice(job, 'timeout', phrase('gateway.no_reply')));
    return;
  }
  progress(ctx, job, phase);
  const delay = Math.min(5000, 600 * 1.5 ** job.attempt++);
  ctx.poll = setTimeout(() => inspect(ctx, job), delay);
}
// Only this read is retried. A server may finish a switch after its HTTP
// response was lost, or after the tab initiating it has been reloaded.
async function inspect(ctx, job) {
  if (!active(ctx, job)) return;
  let info;
  try {
    info = await probe(ctx);
  } catch (e) {
    if (!active(ctx, job)) return;
    if (rejected(e)) return show(ctx, job, null, errorText(e));
    return retry(ctx, job, 'reconnecting');
  }
  if (!active(ctx, job)) return;
  if (!info || info.managed === false) return show(ctx, job, info);
  const t = info.transition;
  const trial = info.pending?.kind === 'proxy';
  if (trial && info.pending.deadline <= info.time) {
    if (!job.expired) {
      job.since = performance.now();
      job.attempt = 0;
      job.expired = info.pending.ticket;
    }
    return retry(ctx, job, 'rollback');
  }
  if (t?.state === 'running') {
    if (!job.action || (job.restored && t.request_id !== job.request_id)) {
      Object.assign(job, { action: t.action, request_id: t.request_id, engine: t.engine });
      if (ctx.local) rememberProxyTransition(ctx.node, job);
    }
    return retry(ctx, job, job.expired ? 'rollback' : 'running');
  }
  const matches = t && t.request_id === job.request_id && t.action === job.action;
  if (job.error || (matches && t.state === 'failed'))
    return show(
      ctx,
      job,
      info,
      job.error || eventCaption(t) || t.error || phrase('gateway.refused'),
    );
  if (job.sending && !matches) return retry(ctx, job, 'running');
  // The transition and the proxy inventory can be sampled on opposite
  // sides of a commit. Confirm that snapshot once before leaving progress.
  if (matches && t.state === 'done' && trial !== (job.action === 'proxy-apply') && !job.rechecked) {
    job.rechecked = true;
    return retry(ctx, job, 'running');
  }
  if (!job.expired && job.action && !job.sync && !matches) {
    // On F5 the first read can overtake the keepalive POST. Ignore the
    // previous transition (including its error) while awaiting our own id.
    const settled =
      job.action === 'proxy-apply'
        ? trial &&
          info.trial === job.engine &&
          (!t || info.pending.verified_request === job.request_id)
        : !trial;
    if (!settled) {
      if (performance.now() - job.since < 15000) return retry(ctx, job, 'reconnecting');
      return show(ctx, job, info, phrase('gateway.uncertain'));
    }
  }
  show(ctx, job, info);
}
on('reload-proxy', refresh);
on('gateway-routes', () => go('domains', 'routes'));
on('download-proxy-ca', async () => {
  const ctx = current();
  const { pem, sha256 } = await call('proxy-ca', {}, ctx.signal, ctx.node);
  if (!pem.includes('BEGIN CERTIFICATE') || pem.includes('PRIVATE KEY'))
    throw new MessageError(phrase('gateway.invalid'));
  const link = document.createElement('a');
  link.download = 'arivo-test-ca.crt';
  link.href = URL.createObjectURL(new Blob([pem], { type: 'application/x-pem-file' }));
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 3000);
  $('#ca-digest').textContent = 'SHA-256 · ' + sha256;
});
on('choose-proxy', async (engine) => {
  const ctx = writable();
  const plan = await mutate('proxy-preview', { engine }, ctx.node, {
    signal: AbortSignal.timeout(25000),
  });
  if (current() !== ctx || !ctx.write) return;
  ctx.plan = plan;
  dialog(
    phrase('gateway.review'),
    form(
      'switch-proxy',
      html` ${facts([
        [phrase('common.server'), ctx.title],
        [phrase('unit.current'), engineName(plan.from)],
        [phrase('gateway.next'), engineName(plan.engine)],
        [phrase('gateway.addresses'), number(plan.routes.length, 0)],
        [
          phrase('gateway.local_ca'),
          plan.local_ca ? phrase('gateway.keep_trust') : phrase('gateway.unused'),
        ],
      ])}
      ${
        plan.routes.length
          ? html`<details>
              <summary>${phrase('gateway.show')}</summary>
              <p class="break">${plan.routes.join(' · ')}</p>
            </details>`
          : ''
      }
      ${
        plan.certificates?.length
          ? html`<details data-certificate-review>
              <summary>
                ${phrase('gateway.certificates', { count: plan.certificates.length })}
              </summary>
              ${facts(plan.certificates.map((c) => [c.host, c.expires ? joinText(phrase(c.transfer ? 'certificate.transfer_end' : 'certificate.existing_end', { date: dateTime(c.expires, { day: 'numeric', month: 'numeric', year: 'numeric' }) }), c.renewal_due ? joinText(' · ', phrase('certificate.renew_soon')) : '') : phrase('gateway.not_ready')]))}
            </details>`
          : ''
      }
      ${plan.certificates?.some((c) => c.transfer) ? html`<div class="row"><small>${phrase('gateway.port')}</small>${help(phrase('gateway.renewal_hint'), phrase('gateway.renewal'))}</div>` : ''}
      ${
        plan.blockers.length
          ? html`<div role="status" class="proxy-callout col">
              <b>${phrase('gateway.blocked')}</b
              >${plan.blockers.map((reason, index) => html`<span class="break">${eventCaption({ presentation: plan.blockers_labels?.[index] }) || reason}</span>`)}
              <div class="actions">
                ${button('gateway-routes', phrase('gateway.review_routes'))}${button('close', phrase('action.close'))}
              </div>
            </div>`
          : html`<p>${plan.restart ? phrase('gateway.restart') : phrase('gateway.lazy')}</p>
              <p>${phrase('gateway.timer')}</p>
              <label class="row"
                ><input type="checkbox" name="ack" required />${phrase('gateway.consent')}</label
              >`
      }`,
      plan.blockers.length ? '' : phrase('gateway.switch', { engine: engineName(engine) }),
    ),
  );
});
onForm('switch-proxy', async (data, f) => {
  const ctx = writable();
  const plan = ctx.plan;
  if (!f.isConnected || !data.ack || !plan || plan.blockers.length) return;
  ctx.plan = null;
  close();
  await change(
    ctx,
    'proxy-apply',
    { engine: plan.engine, key: plan.key, acknowledged: true },
    plan.engine,
  );
});
for (const [button, action] of [
  ['keep-switch', 'proxy-confirm'],
  ['undo-switch', 'proxy-cancel'],
]) {
  on(button, async () => {
    const ctx = current();
    if (
      ctx.job ||
      !ctx.control ||
      ctx.info.pending?.kind !== 'proxy' ||
      (ctx.limit && action === 'proxy-confirm')
    )
      return;
    await change(
      ctx,
      action,
      { ticket: ctx.info.pending.ticket },
      action === 'proxy-confirm' ? ctx.info.trial : ctx.info.engine,
    );
  });
}

async function change(ctx, action, data, engine) {
  const job = start(ctx, { action, engine, request_id: requestId() });
  const background = ctx.local && action !== 'proxy-confirm';
  if (action === 'proxy-confirm') {
    let fresh;
    try {
      fresh = await probe(ctx);
    } catch {
      if (active(ctx, job)) {
        job.error = phrase('gateway.not_saved');
        progress(ctx, job, 'reconnecting');
        await inspect(ctx, job);
      }
      return;
    }
    if (!active(ctx, job)) return;
    if (
      fresh?.transition?.state === 'running' ||
      fresh?.pending?.ticket !== data.ticket ||
      fresh.trial !== engine ||
      !canConfirm(fresh) ||
      fresh.pending.deadline <= fresh.time
    ) {
      await inspect(ctx, start(ctx, {}));
      return;
    }
  }
  if (ctx.local) rememberProxyTransition(ctx.node, job);
  // The old proxy can hold the initiating response while draining. The
  // status read must be able to finish even if that response never arrives.
  if (background) {
    job.sending = true;
    ctx.poll = setTimeout(() => {
      job.polling = true;
      void inspect(ctx, job);
    }, 900);
  }
  try {
    const result = await mutate(
      action,
      background ? { ...data, background: true } : data,
      ctx.node,
      {
        requestId: job.request_id,
        keepalive: background,
        signal: AbortSignal.timeout(background ? 6000 : ctx.local ? 45000 : 120000),
      },
    );
    if (!active(ctx, job)) return;
    job.sync = !result.accepted;
    if (result.accepted && result.request_id !== job.request_id)
      job.error = phrase('gateway.other');
    if (result.summary) toast(displayFields(result, 'summary').summary);
  } catch (e) {
    if (!active(ctx, job)) return;
    if (rejected(e)) job.error = errorText(e);
    else progress(ctx, job, 'reconnecting');
  }
  job.sending = false;
  if (!job.polling) {
    clearTimeout(ctx.poll);
    await inspect(ctx, job);
  }
}

let routesSession;
function routeContext() {
  const c = routesSession;
  if (
    !c ||
    state.route !== 'domains' ||
    state.id !== 'routes' ||
    state.node !== c.node ||
    c.signal.aborted
  )
    throw blocked();
  return c;
}
export function routeCards(info, projects, free, signal) {
  if (!info || info.managed === false) return empty(phrase('gateway.older'));
  if (info.engine === 'none') return disabledProxy();
  const server = state.nodes.find((n) => n.id === state.node);
  const limit = accessIssue('network', {
    node: server,
    busy: info.pending || info.transition?.state === 'running' ? phrase('gateway.wait') : '',
  });
  const canEdit = permission(server) && !limit;
  routesSession = { info, node: state.node, projects, signal, free, canEdit };
  return html`<div class="col route-cards">
    ${accessNote(limit)}
    ${heading(
      phrase('gateway.routes'),
      canEdit
        ? html`<div class="actions">
            ${button('new-route', phrase('gateway.service'), { id: 'http', symbol: 'plus' })}
            ${button('new-route', phrase('gateway.sni'), { id: 'tcp', symbol: 'layers', kind: info.engine === 'traefik' ? 'primary' : '' })}
          </div>`
        : '',
      phrase('gateway.forward'),
    )}
    <div class="proxy-callout">
      ${icon('server', 20)}
      <div class="grow">
        <b class="break">${nodeName(server)} · ${engineName(info.engine)}</b>
        <small
          >${!permission(server) ? phrase('gateway.observe') : info.pending ? phrase('gateway.pending') : info.engine === 'caddy' ? phrase('gateway.needs_traefik') : phrase('gateway.shared')}</small
        >
      </div>
      ${button('go', phrase('navigation.proxy'), { id: 'proxy', symbol: 'settings' })}
    </div>
    ${
      info.routes.length
        ? html`<section class="card pad">
            ${info.routes.map((route) => {
              const live = route.enabled && route.reachable;
              return html`<article class="extra-route" data-rule="${route.host}">
                <div class="grow break">
                  <strong>${route.host}</strong>
                  <small
                    >${route.kind === 'tcp' ? 'TCP · SNI' : 'HTTPS'} → ${route.target} ·
                    ${route.port}</small
                  >
                  <small role="status"></small>
                </div>
                <div class="actions">
                  <span class="status ${live ? '' : 'off'}"
                    ><i class="dot"></i
                    >${live ? phrase('unit.enabled') : route.enabled ? phrase('gateway.unreachable') : phrase('state.disabled')}</span
                  >
                  ${
                    canEdit
                      ? html`${button('inspect-route', phrase('action.check'), { id: route.host })}
                        ${button('edit-route', phrase('action.edit'), { id: route.host })}
                        ${button('toggle-route', route.enabled ? phrase('action.disable') : phrase('action.enable'), { id: route.host })}
                        ${button('delete-route', phrase('link.unlink'), { id: route.host, title: phrase('gateway.detach', { host: route.host }) })}`
                      : ''
                  }
                </div>
              </article>`;
            })}
          </section>`
        : empty(phrase('gateway.no_routes'))
    }
  </div>`;
}
function routeDetail(host) {
  const ctx = routeContext();
  if (!ctx.canEdit) throw new MessageError(phrase('gateway.read_only'));
  const route = ctx.info.routes.find((r) => r.host === host);
  if (host && !route) throw new MessageError(phrase('gateway.stale'));
  return { route, ctx };
}

async function editor(host, kind) {
  const { ctx, route } = routeDetail(host);
  const tcp = (route?.kind || kind) === 'tcp';
  if (tcp && ctx.info.engine !== 'traefik') {
    dialog(
      phrase('gateway.sni_required'),
      html`<div class="col">
        <p>${phrase('gateway.caddy_hint')}</p>
        <div class="actions">
          ${button('close', phrase('action.close'))}${primary('go', phrase('gateway.configure'), 'settings', 'proxy')}
        </div>
      </div>`,
    );
    return;
  }
  const services = await call('services', {}, ctx.signal, ctx.node);
  if (routeContext() !== ctx) return;
  const targets = (services.items || [])
    .filter((s) => s.manage && !s.managed_by && s.running)
    .map((s) => [s.id, s.name + ' · ' + s.kind]);
  if (tcp)
    for (const p of ctx.projects) {
      if (/^(docker|systemd):/.test(p.id)) continue;
      const ports = routePorts(p);
      if (ports.length && p.runtime.running) targets.push([p.id, p.id + ' · ' + ports.join(', ')]);
    }
  if (!targets.length) {
    dialog(
      phrase('gateway.choose'),
      html`<div class="col">
        <p>${phrase('gateway.control')} ${tcp ? phrase('gateway.target') : ''}</p>
        <div class="actions">
          ${primary('go', phrase('overview.services'), 'layers', 'services')}
        </div>
      </div>`,
    );
    return;
  }
  const target = route?.target || targets[0][0];
  const port = route?.port || routePorts(ctx.projects.find((p) => p.id === target))[0] || '';
  const reserved = tcp ? reservedNames(ctx.info, true) : null;
  const free = reserved ? ctx.free.filter((name) => !reserved.has(name)) : ctx.free;
  dialog(
    tcp ? phrase('gateway.passthrough') : phrase('gateway.host'),
    form(
      'save-route',
      html`
        ${free.length ? select('saved_domain', phrase('gateway.free'), [['', phrase('gateway.manual')], ...free.map((value) => [value, value])], '', 'route-domain') : ''}
        ${field('host', tcp ? phrase('gateway.name') : phrase('common.domain'), host, { required: true, maxLength: 253, hint: tcp ? phrase('gateway.sni_help') : phrase('gateway.http'), placeholder: tcp ? 'stream.example.org' : 'app.example.org' })}
        ${select('target', phrase('services.service'), targets, target, 'route-target')}
        ${field('port', phrase('gateway.internal'), port, { type: 'number', min: 1, max: 65535, required: true, placeholder: '8080', hint: joinText(phrase('gateway.private'), ' ', tcp ? phrase('gateway.tls') : phrase('gateway.expose')) })}
        ${toggle('enabled', phrase('gateway.enable'), route?.enabled ?? true)}
      `,
      phrase('gateway.save'),
      host,
    ),
  );
  ctx.edit = { kind: tcp ? 'tcp' : 'http', previous: host };
}
on('new-route', (kind) => editor('', kind));
function routePorts(p) {
  if (!p || p.runtime.publication_pending) return [];
  const rules = domainPolicy(p);
  if (rules.local || rules.single) return [];
  return [
    ...(p.template !== '3x-ui' && p.port ? [p.port] : []),
    ...Object.keys(p.runtime.tcp_targets || {}),
  ];
}
on('edit-route', (host) => editor(host));
onChange('route-domain', (v, el) => {
  if (v) el.form.elements.host.value = v;
});
onChange('route-target', (id, el) => {
  const p = routeContext().projects.find((p) => p.id === id);
  el.form.elements.port.value = routePorts(p)[0] || '';
});
async function saveBinding(ctx, v) {
  const result = await mutate('route-save', v, ctx.node);
  if (ctx.signal.aborted) return;
  if (v.enabled && (v.kind === 'tcp' || !v.host.endsWith('.test')))
    await reviewPorts('@' + v.kind + ':' + v.target, ctx.node);
  if (!ctx.signal.aborted) {
    toast(displayFields(result, 'summary').summary);
    close();
    refresh();
  }
}
onForm('save-route', async (data, f) => {
  const { ctx } = routeDetail(f.dataset.id);
  const names = parseNames(data.host);
  if (names.length !== 1) throw new MessageError(phrase('gateway.single'));
  await saveBinding(ctx, {
    ...ctx.edit,
    host: names[0],
    target: data.target,
    port: Number(data.port),
    enabled: !!data.enabled,
  });
});
on('inspect-route', async (host, el) => {
  const { ctx } = routeDetail(host);
  const info = await mutate('route-check', { host }, ctx.node);
  if (!el.isConnected) return;
  const line = el.closest('article').querySelector('[role=status]');
  setText(
    line,
    info.reachable
      ? phrase('gateway.reachable')
      : displayFields(info, 'reason').reason || phrase('gateway.failed'),
  );
  line.className = info.reachable ? 'good' : 'bad';
});
on('toggle-route', (host) => {
  const { ctx, route } = routeDetail(host);
  const { kind, target, port, enabled } = route;
  if (!enabled && kind === 'tcp' && ctx.info.engine !== 'traefik') return editor(host);
  confirmAction(
    enabled ? phrase('gateway.disable') : phrase('gateway.enable_title'),
    host + ' → ' + target + ' · ' + port,
    enabled ? phrase('action.disable') : phrase('action.enable'),
    () => saveBinding(ctx, { kind, target, port, host, previous: host, enabled: !enabled }),
    enabled ? 'danger' : 'primary',
  );
});
on('delete-route', (host, source) => {
  const { ctx, route } = routeDetail(host);
  const { kind, target, port, enabled } = route;
  const expected = { kind, target, port, enabled };
  confirmDetach({
    source,
    host,
    target: target + ' · ' + port,
    detail: html`<span
      >${kind === 'tcp' ? phrase(enabled ? 'gateway.remove_tcp' : 'gateway.remove_parked_tcp') : phrase(enabled ? 'gateway.remove_http' : 'gateway.remove_parked_http')}</span
    >`,
    async check(node) {
      const current = await serverProxy(ctx.signal, node);
      if (current?.pending || current?.transition?.state === 'running')
        throw new MessageError(phrase('gateway.pending'));
      const rule = current?.routes?.find((r) => r.host === host);
      if (!rule || Object.keys(expected).some((key) => rule[key] !== expected[key]))
        throw new MessageError(phrase('gateway.changed'));
    },
    detach: (node) => mutate('route-delete', { host, expected }, node),
  });
});
