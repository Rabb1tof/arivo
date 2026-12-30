// Preferences belong to one destination on the hub. Opening the bell must
// not read an SSH journal or change the current server in the background.
import {
  $,
  html,
  dialog,
  button,
  toggle,
  form,
  onChange,
  onForm,
  toast,
  stamp,
  close,
} from './components.js';
import { state, panel, signedIn } from './client.js';
import { nodeName } from './targets.js';
import { isOwner, secure, requireHttps } from './ssh-screen.js';

const forms = new WeakMap();
const target = (id) => state.nodes.find((n) => n.id === id);

export function alertAccess(n) {
  if (!n?.online) return 'Нет связи с сервером. Проверьте подключение и обновите список серверов.';
  if (n.control === false)
    return 'Режим наблюдения. Для чтения журнала подключите агент с разрешением на управление.';
  if (n.broker === false) return 'Для чтения журнала подключите локальный исполнитель.';
  if (n.snapshot?.privileges?.error)
    return 'Не удалось прочитать разрешения сервера. Обновите список серверов и проверьте локальный исполнитель.';
  const enabled = n.snapshot?.privileges?.enabled;
  if (!enabled?.includes('ssh-protection')) {
    if (!n.local && /^v?0\.(?:\d|1[0-7])\./.test(n.version || ''))
      return 'Обновите агент и исполнитель до версии 0.18 или новее.';
    if (Array.isArray(enabled))
      return 'Администратор узла может выполнить sudo arivo settings --enable ssh-protection. Это разрешит чтение журнала и управление блокировками Fail2ban.';
  }
  return '';
}

function choices(w) {
  if (!w) return 'Не настроены';
  if (!w.enabled) return 'Выключены';
  const labels = [];
  if (w.all_logins) labels.push('Каждый успешный вход');
  else {
    if (w.root) labels.push('Вход root');
    if (w.new_ip) labels.push('Вход с нового IP');
  }
  if (w.failures) labels.push('Серии отказов');
  if (w.expiry) labels.push('Сроки ключей');
  return labels.join(' · ') || 'Нет выбранных событий';
}

function row(n, w) {
  const block = alertAccess(n);
  const mayStop = w?.enabled && block && secure();
  const enabled = !!w?.enabled;
  return html`<div class="ssh-watch-row col tight break">
    <div class="spread wrap">
      <b>${nodeName(n)}</b>
      ${secure() && (!block || mayStop) ? button('ssh-watch-edit', mayStop ? 'Отключить…' : 'Настроить', { id: n.id, title: 'Уведомления SSH · ' + nodeName(n) }) : ''}
    </div>
    <span>${choices(w)}</span>
    ${enabled ? html`<small>${w.external ? 'В панели и интеграциях' : 'Только в панели'} · ${w.checked ? 'Проверено ' + stamp(w.checked) : 'Ожидаем проверку'}</small>` : ''}
    ${block ? html`<small class="gold">${block}</small>` : ''}
    ${enabled && !block && w.unavailable ? html`<small class="gold">Последняя проверка не удалась. Проверьте связь и доступ к журналу.</small>` : ''}
    ${enabled && !block && (w.new_ip || w.root || w.failures || w.all_logins) && (w.journal === false || w.partial) ? html`<small class="gold">${w.journal === false ? 'Нет доступа к журналу входов.' : 'Доступна только часть журнала входов.'} Проверьте журнал SSH на сервере.</small>` : ''}
    ${enabled && w.expiry && w.keys === false ? html`<small class="gold">Не удалось проверить сроки ключей.</small>` : ''}
  </div>`;
}

export function watchSummary(watches, expanded) {
  if (!isOwner() || !watches || !state.nodes.length) return '';
  const count = state.nodes.filter((n) => watches[n.id]?.enabled).length;
  const n = target(state.node);
  return html`<details class="ssh-watches" ${expanded ? 'open' : ''}>
    <summary>
      <b>Уведомления SSH · ${count} из ${state.nodes.length}</b>
      ${n ? html`<small class="break">${nodeName(n)} · ${choices(watches[n.id])}</small>` : ''}
    </summary>
    <p>
      Выбор действует отдельно на каждом сервере. Чтобы видеть повторные входы с того же адреса,
      выберите «Каждый успешный вход».
    </p>
    ${secure() ? '' : html`<p class="gold">Для настройки откройте панель по HTTPS.</p>`}
    ${state.nodes.map((n) => row(n, watches[n.id]))}
  </details>`;
}

export async function configureAlerts(id, opener, saved, preset) {
  requireHttps();
  const node = target(id),
    selected = state.node,
    owner = state.owner,
    member = state.member;
  const current = () =>
    signedIn() &&
    isOwner() &&
    node === target(id) &&
    selected === state.node &&
    owner === state.owner &&
    member === state.member;
  if (!current() || !node || !opener.isConnected) return;
  const parent = opener.closest('dialog');
  const alerts = preset || (await panel('ssh-alerts', { node: id }));
  if (!current() || !opener.isConnected || (parent ? !parent.open : $('#modal').open)) return;
  if ((alerts.node && alerts.node !== id) || !alerts.revision || !alerts.settings)
    throw Error('Сервер изменился. Откройте настройки заново.');
  const a = alerts.settings;
  const blocked = alertAccess(node);
  if (blocked && !a.enabled) throw Error(blocked);
  dialog(
    'Уведомления SSH',
    form(
      'ssh-alert-settings',
      html`
        <b class="break">${nodeName(node)}</b>
        ${
          blocked
            ? html`<p class="gold">
                ${blocked} Вы можете отключить оповещения этого сервера в панели.
              </p>`
            : html`
                <small
                  >Для каждого сервера нужен отдельный выбор, поскольку журнал содержит имена и IP.
                  Новые уведомления появятся в колокольчике. Старые события не рассылаются.</small
                >
                ${toggle('enabled', 'Проверять события на этом сервере', a.enabled, 'ssh-watch-toggle')}
                <fieldset class="col ssh-watch-options" ${a.enabled ? '' : 'disabled'}>
                  <legend>Какие события показывать</legend>
                  ${toggle('all_logins', 'Каждый успешный вход с именем пользователя', a.all_logins)}
                  <small
                    >Повторные входы с одного IP тоже будут видны. Несколько входов за одну проверку
                    придут вместе. Старые агенты могут не передавать имя.</small
                  >
                  ${toggle('new_ip', 'Отмечать вход с нового IP', a.new_ip)}
                  ${toggle('root', 'Вход под root', a.root)}
                  ${toggle('failures', 'Пять отказов с одного IP за 10 минут', a.failures)}
                  <small>
                    Учитываем отказы SSH и попытки с неизвестным пользователем, если соединение
                    закрыто до входа. Одну попытку считаем один раз. Ошибочные логины не отправляем.
                  </small>
                  ${toggle('expiry', 'Ключ Arivo истекает в течение суток или уже истёк', a.expiry)}
                  <small
                    >Без опции «Каждый успешный вход» повторные входы root с того же IP группируются
                    за 10 минут. Отказы также группируются по адресу. Отметки об известных адресах
                    хранятся до 30 дней.</small
                  >
                  ${toggle('external', 'Отправлять получателям срочных сообщений', a.external && !!alerts.routes, '', '', !alerts.routes)}
                  ${
                    alerts.routes
                      ? html`<small
                          >Получателей · ${alerts.routes}. Им будут видны время, сервер и IP. Имя
                          пользователя отправляется для всех успешных входов при выборе этой опции и
                          для истекающих ключей.</small
                        >`
                      : html`<small
                          >Для внешней отправки выберите получателей срочных сообщений в
                          интеграциях.</small
                        >`
                  }
                </fieldset>
              `
        }
      `,
      blocked ? 'Отключить уведомления' : 'Сохранить выбор',
    ),
  );
  const f = $('#modal [data-form=ssh-alert-settings]');
  forms.set(f, { node, current, alerts, blocked, saved });
  (f.elements.enabled || f.querySelector('[type=submit]')).focus({ preventScroll: true });
}

onChange('ssh-watch-toggle', (_, input) => {
  input.form.querySelector('fieldset').disabled = !input.checked;
});

onForm('ssh-alert-settings', async (data, f) => {
  const task = forms.get(f);
  const open = () => task?.current() && f.isConnected && !!f.closest('dialog[open]');
  if (!open()) return;
  requireHttps();
  const { node, alerts, blocked, saved } = task;
  const choices = ['all_logins', 'new_ip', 'root', 'failures', 'expiry'];
  const settings = { enabled: !blocked && !!data.enabled };
  for (const key of [...choices, 'external'])
    settings[key] = settings.enabled ? !!data[key] : !!alerts.settings[key];
  if (settings.enabled) {
    const reason = alertAccess(node);
    if (reason) throw Error(reason);
    if (!choices.some((k) => settings[k])) throw Error('Выберите хотя бы одно событие SSH.');
  }
  const fields = [...f.querySelectorAll('input,button')].filter((el) => !el.disabled);
  for (const field of fields) field.disabled = true;
  try {
    await panel('ssh-alerts-save', {
      node: node.id,
      revision: alerts.revision,
      settings,
      confirm: true,
    });
    if (!open()) return;
    window.dispatchEvent(new Event('workflow-request'));
    toast(
      (settings.enabled ? 'Уведомления SSH настроены' : 'Уведомления SSH отключены') +
        ' · ' +
        nodeName(node),
    );
    if (saved) await saved(f);
    else close();
  } finally {
    for (const field of fields) field.disabled = false;
  }
});
