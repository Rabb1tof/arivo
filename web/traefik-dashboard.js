import { $, html, form, onForm, on, button, card, dialog, close, toast } from './components.js';
import {
  state,
  call,
  go,
  backgroundRefresh,
  requestId,
  responseError,
  signedIn,
  canResumeTab,
} from './client.js';
import { pendingReceipt, rememberReceipt } from './node-routes.js';
import { accessNode, accessIssue, accessNote } from './server-access.js';
import { displayFields, phrase, MessageError, errorText } from './language.js';
import { nodeName } from './targets.js';

const controls = new WeakMap();
const siteKey = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const hostName =
  /^(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
const owner = () => !state.member || state.access?.role === 'owner';
const current = (node) => signedIn() && node === state.node && accessNode(node)?.online === true;

export function dashboardControls(info, node) {
  if (
    info.engine !== 'traefik' ||
    info.traefik_routes !== true ||
    typeof info.dashboard !== 'boolean'
  )
    return '';
  const edit = owner() && info.can_dashboard === true;
  const pending = edit && pendingReceipt(node, true);
  const active = info.dashboard && info.running && !info.pending && !pending;
  const reason = edit && accessIssue('network', { node: accessNode(node) });
  const host = info.panel_domain;
  const sites =
    node === 'local' && active && hostName.test(host)
      ? (info.rules || []).filter(
          (r) =>
            r.reachable &&
            r.rule?.kind === 'dashboard' &&
            r.enabled &&
            hostName.test(r.rule.host) &&
            r.rule.host !== host &&
            siteKey.test(r.id),
        )
      : [];
  const links = sites.length
    ? sites.map((r) => 'https://' + r.rule.host + '/')
    : hostName.test(host)
      ? ['https://' + host + '/traefik.html#' + encodeURIComponent(node)]
      : [];
  return card(
    phrase('dashboard.title'),
    html`<div class="col tight">
      <small>${phrase('dashboard.description')}</small>
      ${info.dashboard_reason ? html`<small class="gold break" role="status">${displayFields(info, 'dashboard_reason').dashboard_reason}</small>` : ''}
      <div class="actions">
        <button
          type="button"
          class="btn"
          role="switch"
          aria-label="${phrase('dashboard.title')}"
          aria-checked="${String(info.dashboard)}"
          data-action="dashboard-toggle"
          data-id="${node}"
          ${!edit || pending || info.pending || reason || info.network_enabled !== true ? 'disabled' : ''}
        >
          ${phrase(info.dashboard ? 'dashboard.on' : 'gateway.off')}
        </button>
        ${button('dashboard-open', phrase('dashboard.open'), { id: node, disabled: !active, kind: 'primary' })}
      </div>
      ${!edit ? html`<small>${phrase('dashboard.owner')}</small>` : reason ? accessNote(reason) : info.network_enabled !== true ? html`<small>${phrase('node_routes.network')}</small>` : ''}
      ${
        pending
          ? html`<div class="col tight" data-dashboard-pending>
              <span role="status"
                >${phrase(pending.busy ? 'node_routes.remaining' : 'dashboard.unconfirmed')}</span
              >
              <small class="break"
                >${phrase('node_routes.request')} · ${pending.payload.request_id}</small
              >
              <div class="actions">
                ${button('dashboard-status', phrase('node_routes.recheck'), { id: node, disabled: pending.busy })}
                ${pending.unknown ? button('dashboard-ack', phrase('action.close'), { id: node, disabled: pending.busy }) : ''}
              </div>
            </div>`
          : info.pending
            ? html`<small>${phrase('gateway.pending')}</small>`
            : !info.dashboard
              ? html`<small>${phrase('dashboard.off')}</small>`
              : !active
                ? html`<small>${phrase('dashboard.idle')}</small>`
                : ''
      }
      ${
        active
          ? links.map(
              (link) =>
                html`<div class="row wrap">
                  <a class="break" data-dashboard-link href="${link}" rel="noreferrer">${link}</a>
                  ${button('dashboard-copy', phrase('action.copy'), { id: link })}
                </div>`,
            )
          : ''
      }
    </div>`,
  );
}

on('dashboard-copy', async (link) => {
  await navigator.clipboard.writeText(link);
  toast(phrase('action.copied'));
});
on('dashboard-open', (node) => {
  if (current(node)) go('traefik-dashboard', node);
});
on('dashboard-toggle', (node, buttonEl) => {
  if (!owner() || !current(node) || pendingReceipt(node, true))
    throw new MessageError(phrase('connection.changed'));
  const expected = buttonEl.getAttribute('aria-checked') === 'true';
  dialog(
    phrase(expected ? 'dashboard.disable' : 'dashboard.enable', {
      server: nodeName(accessNode(node)),
    }),
    form(
      'dashboard-confirm',
      html`<p>${phrase(expected ? 'dashboard.close' : 'dashboard.allow')}</p>
        <p class="warn">${phrase('dashboard.restart')}</p>
        ${button('close', phrase('action.cancel'))}`,
      phrase(expected ? 'action.disable' : 'action.enable'),
      node,
    ),
  );
  controls.set($('[data-form=dashboard-confirm]'), {
    node,
    expected,
    user: state.owner,
    member: state.member,
  });
});

function sameRequest(node, check) {
  return current(node) && owner() && pendingReceipt(node, true) === check;
}
async function checkToggle(node, check, form) {
  const { payload } = check;
  const confirmed = (reply) =>
    reply?.request_id === payload.request_id &&
    reply.applied === true &&
    reply.dashboard === payload.enabled;
  const refreshProxy = () => {
    if (current(node) && state.route === 'proxy') backgroundRefresh();
  };
  check.busy = true;
  if (form) refreshProxy(); // Defer until close, even if dismissed before the reply.
  try {
    let result;
    if (form) {
      try {
        result = await call('traefik-dashboard-set', payload, AbortSignal.timeout(60000), node);
      } catch (e) {
        if (e.apiError && !e.unknownOutcome && e.status < 500 && ![408, 429].includes(e.status))
          throw e;
      }
    }
    // A restart can interrupt the original POST. Closing its dialog does
    // not cancel the operation. Only poll the exact receipt, never resend.
    for (let tries = 0; !confirmed(result) && tries < 24 && sameRequest(node, check); tries++) {
      if (form || tries)
        await new Promise((resolve) => setTimeout(resolve, Math.min(250 * (tries + 1), 2000)));
      if (!sameRequest(node, check)) return;
      const read = await call(
        'traefik-result',
        { dashboard: true, payload },
        AbortSignal.timeout(3500),
        node,
      ).catch(() => null);
      if (read?.state === 'failed') throw responseError(read, phrase('dashboard.unconfirmed'));
      if (read?.state === 'done') {
        result = read.result;
        break;
      }
      check.unknown = read?.state === 'unknown';
      if (check.unknown && tries > 2) break;
    }
    if (!sameRequest(node, check)) return;
    if (confirmed(result)) {
      rememberReceipt({ node }, null, true);
      toast(phrase(payload.enabled ? 'dashboard.enabled' : 'dashboard.disabled'));
    }
    if (form?.closest('dialog[open]')) close();
  } catch (error) {
    if (!sameRequest(node, check)) return;
    rememberReceipt({ node }, null, true);
    if (form?.closest('dialog[open]')) throw error;
    toast(errorText(error));
  } finally {
    check.busy = false;
    refreshProxy();
  }
}
onForm('dashboard-confirm', async (_, f, node) => {
  const ctx = controls.get(f);
  if (
    !current(node) ||
    !owner() ||
    ctx?.node !== node ||
    ctx.user !== state.owner ||
    ctx.member !== state.member ||
    pendingReceipt(node, true)
  )
    throw new MessageError(phrase('connection.changed'));
  const check = {
    payload: {
      expected: ctx.expected,
      enabled: !ctx.expected,
      confirm: true,
      request_id: requestId(),
    },
  };
  f.querySelector('[type=submit]').disabled = true;
  rememberReceipt(ctx, check, true);
  return checkToggle(node, check, f);
});
on('dashboard-status', (node) => {
  const check = pendingReceipt(node, true);
  if (!check || check.busy || !sameRequest(node, check))
    throw new MessageError(phrase('connection.changed'));
  return checkToggle(node, check);
});
on('dashboard-ack', (node) => {
  const check = pendingReceipt(node, true);
  if (!check?.unknown || check.busy || !sameRequest(node, check))
    throw new MessageError(phrase('connection.changed'));
  rememberReceipt({ node }, null, true);
  backgroundRefresh();
});

export async function dashboardPage(signal) {
  const node = state.id;
  const site = state.tab;
  const valid =
    current(node) &&
    /^[a-zA-Z0-9_-]{1,64}$/.test(node) &&
    (!site || (node === 'local' && siteKey.test(site))) &&
    location.hash === '#traefik-dashboard/' + node + (site ? '/' + site : '');
  if (!valid) throw new MessageError(phrase('dashboard.denied'));
  const { languageBeforeRedirect, languagePicker } = await import('./language-picker.js');
  if (!(await languageBeforeRedirect(signal))) {
    return {
      view: card(
        phrase('language.display'),
        html`<div class="col">
          ${languagePicker('profile')}
          <div class="actions">
            ${button('retry', phrase('dashboard.open'), { symbol: 'external' })}
          </div>
        </div>`,
      ),
    };
  }
  signal.throwIfAborted();
  if (!current(node) || site !== state.tab || node !== state.id)
    throw new MessageError(phrase('dashboard.denied'));
  if (!site) {
    // A login without sessionStorage must stay in the current document.
    if (!canResumeTab()) return temporaryPage(node, signal);
    return {
      view: html`<p role="status">${phrase('dashboard.loading')}</p>`,
      mount() {
        location.replace('/traefik.html#' + node);
      },
    };
  }
  const { code } = await call(
    'traefik-dashboard',
    { resource: 'authorize', id: site },
    signal,
    node,
  );
  if (!current(node) || typeof code !== 'string' || !/^[a-zA-Z0-9_-]{43}$/.test(code))
    throw new MessageError(phrase('dashboard.denied'));
  return {
    view: html`<p role="status">${phrase('dashboard.loading')}</p>`,
    mount() {
      // Only a short-lived navigation code crosses the form boundary.
      // The panel session, route destination and query never enter the URL.
      const relay = document.createElement('form');
      relay.method = 'post';
      relay.action = '/traefik-launch';
      const input = document.createElement('input');
      input.type = 'hidden';
      input.name = 'code';
      input.value = code;
      relay.append(input);
      document.body.append(relay);
      history.replaceState(null, '', '#proxy');
      relay.submit();
    },
  };
}

async function temporaryPage(node, signal) {
  const { showDashboard } = await import('./traefik-view.js');
  const read = (body, requestSignal) => call('traefik-dashboard', body, requestSignal, node);
  return {
    view: html`<section id="dashboard-host" class="dashboard-only"></section>`,
    mount() {
      showDashboard(
        $('#dashboard-host'),
        {
          title: String(phrase('dashboard.title')),
          loading: String(phrase('dashboard.loading')),
          denied: String(phrase('dashboard.denied')),
          retry: String(phrase('action.retry')),
        },
        read,
        () => go('traefik-dashboard', node),
        signal,
      );
    },
  };
}
