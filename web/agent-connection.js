import { $, html, paint, button, on, facts, toast, confirmAction } from './components.js';
import { state, panel, refresh, rememberNode } from './client.js';

const connections = new WeakMap();
const current = () => connections.get($('#agent-connection'));

export function connectionsView() {
  return html`<details class="card pad agent-connection" id="agent-connection">
    <summary>Подключение агентов <small data-fleet-label>Проверяем состояние…</small></summary>
    <div data-fleet-options class="col"><small>Получаем сведения от панели…</small></div>
  </details>`;
}
function options(info) {
  if (!info)
    return html`<small class="warn"
        >Не удалось проверить приём агентов. Проверьте связь и версию панели.</small
      >
      ${button('check-fleet', 'Повторить', { symbol: 'rotate' })}`;
  return html`<small
      >Через этот порт агенты подключаются к панели для наблюдения и управления удалёнными
      серверами. Вход в панель работает отдельно.</small
    >
    ${facts([
      ['Удалённые серверы', info.servers],
      ['В сети', info.online],
      ['Активные приглашения', info.invitations],
      [
        'Порт агентов',
        info.listening
          ? info.port + ' · TCP' + (info.local_only ? ' · через локальный туннель' : '')
          : 'Приём выключен',
      ],
    ])}
    ${
      info.listening
        ? html`<div>
            ${button('stop-fleet', 'Отключить приём агентов', { kind: 'danger', symbol: 'lock' })}
          </div>`
        : html`<small
            >Чтобы открыть порт, создайте приглашение через «Добавить сервер». Для уже
            подключавшихся агентов укажите прежний адрес и порт.</small
          >`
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
    throw Error('Нет сведений о подключении агентов');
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
  ctx.box.querySelector('[data-fleet-label]').textContent = info
    ? info.listening
      ? 'Порт ' + info.port + ' · Приём включён'
      : 'Приём выключен'
    : 'Не удалось проверить';
  paint(ctx.box.querySelector('[data-fleet-options]'), options(info));
}

on('check-fleet', loadConnection);
on('stop-fleet', async (_, b) => {
  const ctx = current();
  const shown = ctx?.info;
  if (!shown?.listening) throw Error('Сначала проверьте состояние подключения.');
  await loadConnection();
  if (ctx.signal.aborted || !ctx.box.isConnected) return;
  if (ctx.info?.revision !== shown.revision || !b.isConnected) {
    toast('Состояние изменилось. Проверьте подключения перед отключением.');
    return;
  }
  confirmAction(
    'Отключить приём агентов?',
    html`Остановится мониторинг и управление удалёнными серверами. Сейчас в сети ${shown.online} из
    ${shown.servers}. Будут отозваны все активные приглашения · ${shown.invitations}. Приложения
    продолжат работать. Чтобы возобновить приём, создайте новое приглашение с тем же адресом и
    портом ${shown.port}.`,
    'Отключить приём',
    async () => {
      if (ctx !== current() || ctx.signal.aborted || ctx.info?.revision !== shown.revision)
        throw Error('Состояние изменилось. Откройте настройки подключения заново.');
      const anchor = $('#modal [data-action=confirm]');
      try {
        await panel('disable-fleet', { revision: shown.revision });
      } catch (e) {
        if (ctx !== current() || !anchor.isConnected) return;
        await loadConnection();
        if (ctx !== current() || !anchor.isConnected) return;
        if (ctx.info?.revision !== shown.revision) {
          $('#modal').close();
          toast('Подключения изменились. Сверьте текущее состояние перед новым решением.');
          return;
        }
        throw e;
      }
      if (ctx !== current()) return;
      state.node = 'local';
      state.snapshot = state.nodes.find((n) => n.local)?.snapshot;
      rememberNode();
      toast('Приём агентов отключён. Работа приложений продолжается.');
      refresh();
    },
  );
});
