import {
  $,
  html,
  paint,
  form,
  onForm,
  on,
  button,
  card,
  dialog,
  close,
  toast,
  empty,
} from './components.js';
import {
  state,
  call,
  go,
  backgroundRefresh,
  requestId,
  responseError,
  signedIn,
} from './client.js';
import { pendingReceipt, rememberReceipt } from './node-routes.js';
import { accessNode, accessIssue, accessNote } from './server-access.js';
import { phrase, MessageError, errorText } from './language.js';
import { nodeName } from './targets.js';

const controls = new WeakMap();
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
  const link =
    typeof host === 'string' && /^[a-z0-9][a-z0-9.-]{0,251}[a-z0-9]$/i.test(host)
      ? 'https://' + host + '/#traefik-dashboard/' + encodeURIComponent(node)
      : '';
  return card(
    phrase('dashboard.title'),
    html`<div class="col tight">
      <small>${phrase('dashboard.description')}</small>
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
        active && link
          ? html`<div class="row wrap">
              <code class="break">${link}</code>
              ${button('dashboard-copy', phrase('action.copy'), { id: link })}
            </div>`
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
  if (!current(node) || location.hash !== '#traefik-dashboard/' + encodeURIComponent(node))
    throw new MessageError(phrase('dashboard.denied'));
  const link = new AbortController();
  const request = (body) => {
    const deadline = AbortSignal.timeout(16000);
    return call('traefik-dashboard', body, AbortSignal.any([signal, link.signal, deadline]), node);
  };
  const check = async () => {
    const status = await request({ resource: 'status' });
    if (status?.dashboard !== true) throw new MessageError(phrase('dashboard.denied'));
  };
  await check();
  return {
    view: html`<section class="card pad col">
      <div class="spread wrap">
        <strong class="break">${nodeName(accessNode(node))}</strong>
        ${button('go', phrase('navigation.proxy'), { id: 'proxy' })}
      </div>
      <small>${phrase('dashboard.private')}</small>
      <div id="dashboard-host"><span role="status">${phrase('dashboard.loading')}</span></div>
    </section>`,
    mount() {
      const host = $('#dashboard-host');
      const channel = new MessageChannel();
      const port = channel.port1;
      const waiting = [];
      let inflight = 0;
      const active = () =>
        !signal.aborted && !link.signal.aborted && host.isConnected && current(node);
      const end = (e) => {
        if (link.signal.aborted) return;
        link.abort();
        clearTimeout(startup);
        clearInterval(timer);
        waiting.length = 0;
        port.close();
        channel.port2.close();
        host.hidden = false;
        host.replaceChildren();
        if (e && host.isConnected && !signal.aborted)
          paint(host, html`${empty(errorText(e), button('retry', phrase('action.retry')))}`);
      };
      const fail = () => end(new MessageError(phrase('dashboard.denied')));
      const startup = setTimeout(fail, 25000);
      const timer = setInterval(() => {
        if (active()) void check().catch(end);
        else end();
      }, 10000);
      signal.addEventListener('abort', () => end(), { once: true });
      window.addEventListener('session-ended', () => end(), { signal: link.signal });
      window.addEventListener('pagehide', () => end(), { signal: link.signal });
      document.addEventListener(
        'visibilitychange',
        () => {
          if (document.hidden) host.hidden = true;
          else if (active()) {
            void check()
              .then(() => {
                if (active() && !document.hidden) host.hidden = false;
              })
              .catch(end);
          }
        },
        { signal: link.signal },
      );
      const pump = () => {
        while (active() && waiting.length && inflight < 3) {
          const { id, path } = waiting.shift();
          inflight++;
          request({ resource: 'api', path })
            .then((reply) => {
              if (active())
                port.postMessage({ id, body: reply.data, next: reply.next, status: 200 });
            })
            .catch(end)
            .finally(() => {
              inflight--;
              pump();
            });
        }
      };
      port.onmessage = ({ data }) => {
        if (!active()) return;
        if (data?.ready === true) {
          clearTimeout(startup);
          return;
        }
        if (
          !Number.isSafeInteger(data?.id) ||
          typeof data?.path !== 'string' ||
          !data.path.startsWith('/api/') ||
          data.path.length > 1024 ||
          waiting.length >= 256
        )
          return fail();
        waiting.push({ id: data.id, path: data.path });
        pump();
      };
      request({ resource: 'script' })
        .then(({ script }) => {
          if (!active()) return;
          const code = Uint8Array.from(atob(script), (ch) => ch.charCodeAt(0));
          const frame = document.createElement('iframe');
          frame.id = 'traefik-dashboard';
          frame.title = String(phrase('dashboard.title'));
          frame.setAttribute('sandbox', 'allow-scripts');
          frame.referrerPolicy = 'no-referrer';
          frame.style.cssText = 'display:block;width:100%;height:72vh;border:0;border-radius:10px';
          frame.addEventListener(
            'load',
            () => {
              // A sandboxed frame has an opaque origin. Transfer only the
              // official script and this read-only port to this exact frame.
              if (active())
                frame.contentWindow.postMessage(code.buffer, '*', [channel.port2, code.buffer]);
            },
            { once: true },
          );
          frame.src = '/traefik-frame';
          host.replaceChildren(frame);
        })
        .catch(fail);
    },
  };
}
