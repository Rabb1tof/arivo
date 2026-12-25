import { html, on, paint, toast, button } from './components.js';
import { mutate, signedIn, state } from './client.js';
import { nodeName } from './targets.js';

const states = {
  inactive: 'UFW на сервере выключен или не установлен.',
  permissive: 'UFW разрешает входящие подключения по умолчанию. Проверьте отдельные ограничения.',
  unmanaged:
    'Нет активного публичного маршрута Arivo. Проверьте запуск приложения и настройки внешнего прокси.',
  private: 'Не найден публичный IPv4. Проверьте правила сети и проброс портов на хосте.',
  active: 'Для этих портов уже есть разрешающие правила UFW.',
};

// A separate dialog keeps the current editor (and domain handoff code) intact.
function ask(plan, target, node) {
  const d = document.createElement('dialog');
  d.className = 'firewall-review';
  d.setAttribute('aria-label', 'Порты сервера');
  const name = nodeName(state.nodes.find((n) => n.id === node) || { id: node });
  const toOpen = plan.ports.length > 0;
  paint(
    d,
    html`<div class="col">
      <h2>${toOpen ? 'Открыть доступ в UFW?' : 'Проверьте правила UFW'}</h2>
      <div class="break">
        <b>${name}</b> · <code>${plan.ip}</code
        ><small>${target === '@panel' ? 'Домены панели' : target}</small>
      </div>
      ${
        toOpen
          ? html`<p>
                Разрешить входящие подключения с любых IPv4-адресов на TCP
                <b>${plan.ports.join(', ')}</b>?
              </p>
              <div class="col tight">
                ${plan.ports.map((port) => html`<span><b>${port}</b> · ${port === 80 ? 'Переход на HTTPS и проверка адреса по HTTP' : port === 443 ? 'HTTPS для сайтов и проверка TLS в Traefik' : 'Доступ к приложению по HTTP без шифрования'}</span>`)}
              </div>`
          : ''
      }
      ${plan.manual.length ? html`<p>TCP ${plan.manual.join(', ')} · уже действуют ограничения или нестандартные правила. Проверьте их вручную. Arivo их сохранит.</p>` : ''}
      <small
        >Адрес уже сохранён. Если пропустить этот шаг, он может остаться недоступным извне. Фильтры
        хостинга настраиваются отдельно.</small
      >
      <div role="alert" class="error"></div>
      <div class="actions end">
        <button type="button" class="btn" autofocus>${toOpen ? 'Пропустить' : 'Понятно'}</button>
        ${toOpen ? html`<button type="button" class="btn primary">Открыть порты</button>` : ''}
      </div>
    </div>`,
  );
  const [skip, yes] = d.querySelectorAll('button');
  skip.onclick = () => d.close();
  if (yes)
    yes.onclick = async () => {
      skip.disabled = yes.disabled = true;
      yes.textContent = 'Открываем…';
      try {
        const change = await mutate('route-firewall', { target, confirmation: plan.key }, node);
        if (!change.applied) throw Error('Состояние портов изменилось. Повторите проверку.');
        d.querySelector('[role=alert]').replaceWith(
          Object.assign(document.createElement('strong'), {
            textContent: 'UFW разрешает входящие TCP ' + change.ports.join(', ') + ' на ' + plan.ip,
          }),
        );
      } catch (e) {
        d.querySelector('[role=alert]').textContent = e.message;
      }
      yes.remove();
      skip.disabled = false;
      skip.textContent = 'Готово';
      skip.focus();
    };
  d.oncancel = (e) => {
    if (skip.disabled) e.preventDefault();
  };
  return new Promise((resolve) => {
    d.onclose = () => {
      d.remove();
      resolve();
    };
    document.body.append(d);
    d.showModal();
  });
}

export function portButton(target) {
  return button('review-ports', 'Проверить порты', { id: target, symbol: 'security' });
}
export async function reviewPorts(target, node, automatic = true) {
  const server = state.nodes.find((n) => n.id === node);
  if (automatic && server && !server.local && /^0\.(?:[01]\.|2\.0$)/.test(server.version)) return;
  try {
    const result = await mutate('route-firewall', { target }, node);
    if (!signedIn()) return;
    if (result.ports?.length || result.manual?.length) await ask(result, target, node);
    else if (!automatic) toast(states[result.state] || 'Проверьте версию агента.');
  } catch (e) {
    if (e.name !== 'AbortError') toast('Проверка портов · ' + e.message);
  }
}
export async function checkPublication(app, node) {
  if (app?.direct_public && app.method !== 'systemd') return;
  if (app?.runtime?.running && (app.publish || app.domains?.some((d) => !d.endsWith('.test'))))
    await reviewPorts(app.id, node);
}
on('review-ports', (id) => reviewPorts(id, id === '@panel' ? 'local' : state.node, false));
