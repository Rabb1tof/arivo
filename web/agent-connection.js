import { phrase, setText, joinText, MessageError } from './language.js';
import { $, html, paint, button, on, facts, toast, confirmAction, number } from './components.js';
import { state, panel, refresh, rememberNode } from './client.js';

const connections = new WeakMap();
const current = () => connections.get($('#agent-connection'));

export function connectionsView() {
  return html`<details class="card pad agent-connection" id="agent-connection">
    <summary>
      ${phrase('listener.heading')} <small data-fleet-label>${phrase('listener.checking')}</small>
    </summary>
    <div data-fleet-options class="col"><small>${phrase('listener.loading')}</small></div>
  </details>`;
}
function options(info) {
  if (!info)
    return html`<small class="warn">${phrase('listener.check_failed')}</small>
      ${button('check-fleet', phrase('action.retry'), { symbol: 'rotate' })}`;
  return html`<small>${phrase('listener.help')}</small> ${facts([
      [phrase('listener.remote'), number(info.servers, 0)],
      [phrase('state.online'), number(info.online, 0)],
      [phrase('listener.active_invites'), number(info.invitations, 0)],
      [
        phrase('listener.port'),
        info.listening
          ? joinText(
              info.port,
              ' · TCP',
              info.local_only ? joinText(' ', phrase('listener.tunnel')) : '',
            )
          : phrase('listener.disabled'),
      ],
    ])}
    ${
      info.listening
        ? html`<div>
            ${button('stop-fleet', phrase('listener.disable'), { kind: 'danger', symbol: 'lock' })}
          </div>`
        : html`<small>${phrase('listener.open')}</small>`
    }`;
}
async function statusOf(signal) {
  const info = await panel('fleet-status', {}, signal);
  if (
    typeof info?.listening !== 'boolean' ||
    typeof info.revision !== 'string' ||
    !info.revision ||
    ![info.servers, info.online, info.invitations].every(
      (v) => Number.isSafeInteger(v) && v >= 0,
    ) ||
    (info.listening && (!Number.isInteger(info.port) || info.port < 1 || info.port > 65535))
  )
    throw new MessageError(phrase('listener.unavailable'));
  return info;
}

export const connectionInfo = () => current()?.info;
export function observeConnection(signal) {
  const box = $('#agent-connection');
  connections.set(box, { box, signal, request: 0 });
  void loadConnection();
}
export async function loadConnection() {
  const ctx = current();
  if (!ctx || ctx.signal.aborted) return;
  const seq = ++ctx.request;
  const info = await statusOf(ctx.signal).catch(() => null);
  if (ctx.signal.aborted || seq !== ctx.request || !ctx.box.isConnected) return;
  if (info && ctx.info?.revision === info.revision) return;
  ctx.info = info;
  setText(
    ctx.box.querySelector('[data-fleet-label]'),
    info
      ? info.listening
        ? phrase('listener.enabled', { port: String(info.port) })
        : phrase('listener.disabled')
      : phrase('listener.unknown'),
  );
  paint(ctx.box.querySelector('[data-fleet-options]'), options(info));
}

on('check-fleet', loadConnection);
on('stop-fleet', async (_, b) => {
  const ctx = current();
  const shown = ctx?.info;
  if (!shown?.listening) throw new MessageError(phrase('listener.check_first'));
  await loadConnection();
  if (ctx.signal.aborted || !ctx.box.isConnected) return;
  if (ctx.info?.revision !== shown.revision || !b.isConnected) {
    toast(phrase('listener.stale'));
    return;
  }
  confirmAction(
    phrase('listener.disable_title'),
    phrase('listener.stop_effect', {
      online: shown.online,
      total: shown.servers,
      invitations: shown.invitations,
      port: String(shown.port),
    }),
    phrase('listener.stop'),
    async () => {
      if (ctx !== current() || ctx.signal.aborted || ctx.info?.revision !== shown.revision)
        throw new MessageError(phrase('listener.reopen'));
      const anchor = $('#modal [data-action=confirm]');
      try {
        await panel('disable-fleet', { revision: shown.revision });
      } catch (e) {
        if (ctx !== current() || !anchor.isConnected) return;
        await loadConnection();
        if (ctx !== current() || !anchor.isConnected) return;
        if (ctx.info?.revision !== shown.revision) {
          $('#modal').close();
          toast(phrase('listener.verify'));
          return;
        }
        throw e;
      }
      if (ctx !== current()) return;
      state.node = 'local';
      state.snapshot = state.nodes.find((n) => n.local)?.snapshot;
      rememberNode();
      toast(phrase('listener.stopped'));
      refresh();
    },
  );
});
