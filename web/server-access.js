import { html, icon, button, help } from './components.js';
import { state, call } from './client.js';
import { nodeName } from './targets.js';
import { labels, hasGrant, restriction, explanation } from './access-rules.js';

const member = () => !!state.member && state.access?.role !== 'owner';
export const accessNode = (id = state.node) => state.nodes.find((n) => n.id === id);
// A slow disk or the first sample after joining can delay the privilege
// snapshot. Read only the chosen owner's node. A failed read is not a grant.
export async function resolvePermissions(node, signal, force = false) {
  if (
    signal?.aborted ||
    member() ||
    !node?.online ||
    !node.control ||
    node.broker === false ||
    !node.snapshot
  )
    return;
  const known = Array.isArray(node.snapshot.privileges?.enabled);
  if (!force) {
    if (known || state.accessVersion < 8 || !node.version) return;
    if (node.local ? node.broker !== true : /^v?0\.(?:\d|1[0-8])\./.test(node.version)) return;
  } else if (!node.local && !known && /^v?0\.(?:\d|1[0-6])\./.test(node.version || '')) return;
  const limit = AbortSignal.timeout(12000);
  const scope = signal && AbortSignal.any ? AbortSignal.any([signal, limit]) : limit;
  const data = await call('server-permissions', {}, scope, node.id).catch(() => null);
  if (signal?.aborted || member()) return;
  node.snapshot = {
    ...node.snapshot,
    privileges: Array.isArray(data?.enabled)
      ? data
      : { enabled: [], error: true, readFailed: true },
  };
}

export function accessIssue(key, options = {}) {
  // A missing explicitly selected target is never the current server.
  const node = Object.hasOwn(options, 'node') ? options.node : accessNode();
  return restriction(node, key, { ...options, member: member() });
}
export function accessHelp(problem, label) {
  return problem ? help(explanation(problem), 'Почему недоступно · ' + label) : '';
}

function advice(item) {
  return html`<div class="grant-step">
    <small class="break">${item.step}</small>
    ${item.command ? html`<code class="break">${item.command}</code>` : ''}
  </div>`;
}

export function accessNote(item, { open = false, refresh = true } = {}) {
  if (!item) return '';
  return html`<details
    class="grant-note"
    data-reason="${item.kind}"
    data-grant="${item.key}"
    ${open ? 'open' : ''}
  >
    <summary class="break">${item.server} · ${item.title}</summary>
    ${advice(item)}
    ${refresh ? button('refresh-limits', 'Проверить заново', { symbol: 'rotate' }) : ''}
  </details>`;
}

export function serverAccess(node) {
  if (member() || !node) return '';
  const access = node.snapshot?.privileges;
  if (node.online === false || node.control === false || node.broker === false || access?.error)
    return accessNote(accessIssue('services', { node }), { refresh: false });
  if (!Array.isArray(access?.enabled)) {
    if (!node.local && /^v?0\.(?:[0-9]|1[0-6])\./.test(node.version || '')) return '';
    return html`<div class="col tight">
      <small
        >Сервер ещё не сообщил разрешения. Обновите сведения или проверьте локальный
        исполнитель.</small
      >
    </div>`;
  }
  const keys = Object.keys(labels);
  const granted = keys.filter((k) => hasGrant(node, k));
  const locked = keys.filter((k) => !hasGrant(node, k));
  const basic = ['app-deploy', 'app-logs', 'app-backups', 'connections', 'monitoring'];
  const summary = access.review
    ? 'Проверьте разрешения после обновления'
    : !granted.length
      ? 'Только наблюдение'
      : !locked.length
        ? 'Все функции сервера разрешены'
        : granted.length === basic.length && basic.every((k) => granted.includes(k))
          ? 'Базовый профиль · 5 разрешений'
          : 'Разрешения сервера · ' + granted.length;
  return html`<details class="server-rights">
    <summary class="break ${access.review ? 'warn' : ''}">${icon('lock', 15)} ${summary}</summary>
    <div class="col">
      ${access.review ? html`<small>Сохранены прежние разрешения${access.previous ? ' версии ' + access.previous : ''}. Новые функции выключены до решения администратора сервера.</small>` : ''}
      <small class="break"
        >Настройки для ${nodeName(node)}. Права пользователя, ключа и разрешения на конкретные
        службы проверяются отдельно.</small
      >
      ${granted.length ? html`<small class="break"><b>Разрешено</b> · ${granted.map((k) => labels[k]).join(', ')}</small>` : ''}
      ${
        locked.length
          ? html`<div class="grant-list">
              <small
                ><b>Отключено · ${locked.length}</b> · Выберите действие, чтобы узнать, как его
                включить.</small
              >
              ${locked.map(
                (key) =>
                  html`<details data-grant="${key}">
                    <summary class="break">${labels[key]}</summary>
                    ${advice(restriction(node, key))}
                  </details>`,
              )}
            </div>`
          : ''
      }
      <small
        >Локальный администратор может проверить текущий выбор в терминале этого сервера.</small
      >
      <code class="break">sudo arivo settings --show</code>
    </div>
  </details>`;
}
