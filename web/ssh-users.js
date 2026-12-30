import { dateTime } from './format.js';
import {
  $,
  html,
  paint,
  on,
  onForm,
  field,
  area,
  select,
  form,
  card,
  heading,
  button,
  primary,
  dialog,
  close,
  toast,
  empty,
  stamp,
} from './components.js';
import { state, go, call, mutate, refresh } from './client.js';
import { nodeName } from './targets.js';
import { canListLinux } from './linux-accounts.js';
import { attach, inspect, permitted, recoveryUsers, secure } from './ssh-screen.js';
import { credentials, connections, newKey } from './ssh-credentials.js';
import { policyCard, watchPolicy } from './ssh-policy.js';
import { protection } from './ssh-protection.js';
import './ssh-bulk.js';
import { terminal } from './ssh-terminal.js';

const screens = new WeakMap();
let keyEntry;
on('find-linux-key', () => {
  keyEntry = state.node;
  go('ssh-users');
});
for (const event of ['server-changing', 'signed-out'])
  window.addEventListener(event, () => {
    keyEntry = undefined;
  });
const plans = new WeakMap();
const current = () => screens.get($('#ssh-access'));
const restricted = () => state.member && state.access?.role !== 'owner';
import { assignments, matches } from './member-access.js';
const writeAllowed = () =>
  !restricted() ||
  assignments().some(
    (p) => matches(p, 'node.ssh-apply', '', true) && matches(p, 'node.ssh-plan', '', true),
  );
const server = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const time = (ts) =>
  dateTime(ts, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    timeZoneName: 'short',
  });
const userTitle = (u) => u.user + ' · UID ' + u.uid;

function listUsers(list, ctx) {
  const hints = new Map((ctx.config?.users || []).map((u) => [u.name, u]));
  const summary = (u) => {
    const v = hints.get(u.user);
    if (!v) return '';
    const words = [
      v.key ? 'Постоянный ключ' : '',
      v.mfa ? 'Второй фактор' : v.password ? 'Пароль разрешён' : '',
      !v.allowed ? 'Вход ограничен' : '',
    ].filter(Boolean);
    return words.length ? html`<small class="ssh-methods">${words.join(' · ')}</small>` : '';
  };
  return list.length
    ? html`<div>
        ${list.map(
          (u) =>
            html`<div class="list-row">
              <div class="grow break">
                <b>${userTitle(u)}</b><small>${u.shell || 'Оболочка не задана'}</small>
                ${summary(u)}
              </div>
              ${button('ssh-user', 'Открыть', { id: u.user, title: 'Открыть профиль Linux · ' + u.user })}
            </div>`,
        )}
      </div>`
    : empty('Пользователи не найдены.');
}
function sessions(list) {
  if (list == null) return empty('Сведения о сеансах недоступны.');
  return list.length
    ? html`<div>
        ${list.map(
          (v) =>
            html`<div class="list-row">
              <div class="grow break ssh-session-label">
                <b>${v.user} · ${v.tty}</b><small>${v.time} · время сервера</small>
              </div>
              <span class="break">${v.ip || 'Адрес неизвестен'}</span>
            </div>`,
        )}
      </div>`
    : empty('В системном списке нет открытых сеансов.');
}
function setup(info) {
  if (!info.suggestion) return '';
  return html`<details class="ssh-how">
    <summary>Как включить временные ключи один раз</summary>
    <p>
      Попросите администратора сервера подключить отдельный источник ключей. Нужен OpenSSH 9.1 или
      новее. Панель не может подтвердить резервный вход из вашей сети.
    </p>
    <ol>
      <li>
        Оставьте открытым рабочий сеанс администратора. Убедитесь, что получится войти постоянным
        ключом ещё раз в отдельном окне.
      </li>
      <li>
        Сохраните копию конфигурации sshd. Проверьте <code>/etc/ssh/sshd_config</code>, подключённые
        файлы <code>Include</code> и условия <code>Match</code>.
      </li>
      <li>
        В первой действующей строке <code>AuthorizedKeysFile</code> сохраните текущие пути и
        добавьте путь Arivo. Если строки нет, задайте её до первого блока <code>Match</code>.
      </li>
    </ol>
    <small>Пример для текущих источников ключей</small>
    <code class="break" data-ssh-source>${info.suggestion}</code>
    ${button('ssh-copy-source', 'Скопировать строку')}
    <ol start="4">
      <li>Выполните <code>sudo sshd -t</code>. При ошибке верните копию и повторите проверку.</li>
      <li>
        Перечитайте конфигурацию SSH штатным способом. На Debian и Ubuntu со службой ssh это
        <code>sudo systemctl reload ssh</code>.
      </li>
      <li>
        До закрытия старого сеанса проверьте независимый вход постоянным ключом. При отказе верните
        копию, проверьте конфигурацию и перечитайте её снова.
      </li>
    </ol>
    ${button('retry', 'Проверить готовность SSH', { symbol: 'rotate' })}
  </details>`;
}
on('ssh-copy-source', async () => {
  const source = $('[data-ssh-source]');
  if (!source) return;
  if (!navigator.clipboard) {
    const range = document.createRange();
    range.selectNodeContents(source);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    toast('Скопируйте выделенную строку');
    return;
  }
  await navigator.clipboard.writeText(source.textContent);
  toast('Строка для sshd скопирована');
});
function access(info, ctx) {
  const legacy = !ctx.limitsKnown || permitted(ctx, 'ssh') || !ctx.owner;
  const extended = secure() && info.key_management;
  const showTemporary =
    info.grants?.length ||
    (!extended &&
      (!ctx.owner ||
        !permitted(ctx, 'ssh-admin') ||
        (!ctx.config?.editable && !ctx.config?.prepare_root)));
  return html`<div class="col" id="ssh-access">
    ${credentials(ctx)}
    ${
      showTemporary
        ? card(
            'Временные ключи',
            html`<div class="col">
              ${!legacy && ctx.owner ? html`<small>Выдача временных ключей отключена в разрешениях сервера.</small>` : ''}
              ${info.reason ? html`<p>${info.reason}</p>` : ''} ${setup(info)}
              ${
                info.grants == null
                  ? empty('Управляемый файл недоступен.')
                  : info.grants.length
                    ? info.grants.map(
                        (g) =>
                          html`<div class="list-row">
                            <div class="grow break">
                              <code>${g.fingerprint}</code
                              ><small
                                >${g.expired ? 'Истёк' : 'Действует до'} · ${time(g.expires)}</small
                              >
                            </div>
                            ${legacy && !ctx.config?.pending && (info.revocable ?? info.managed) && writeAllowed() ? button('ssh-revoke', g.expired ? 'Убрать запись' : 'Отозвать', { id: g.id, kind: 'danger' }) : ''}
                          </div>`,
                      )
                    : html`<small>Выданных ключей нет.</small>`
              }
              ${legacy && !ctx.config?.pending && info.managed && writeAllowed() ? html`<div class="actions">${primary('ssh-grant', 'Выдать временный доступ', 'plus')}</div>` : ''}
              <small
                >По истечении срока OpenSSH отклонит новые входы по этому ключу даже при выключенной
                панели. Уже открытые сеансы останутся активными.</small
              >
            </div>`,
          )
        : ''
    }
    ${connections(ctx)}
    ${card(
      'Другие ключи пользователя',
      html`<div>
        ${
          info.original == null
            ? empty('Не удалось получить отпечатки из домашнего каталога.')
            : info.original.length
              ? info.original.map(
                  (k) =>
                    html`<div class="list-row">
                      <div class="grow break">
                        <code>${k.fingerprint}</code
                        ><small>${k.source}${!k.plain ? ' · с параметрами' : ''}</small>
                      </div>
                    </div>`,
                )
              : empty('В стандартных источниках нет распознанных ключей.')
        }
        <small
          >Видны только отпечатки публичных ключей из стандартных файлов, разрешённых sshd. Удалять
          их здесь нельзя.</small
        >
      </div>`,
    )}
    ${card('Активные сеансы', sessions(info.sessions), '', 'Сеансы с терминалом по данным who. Фоновые подключения и некоторые сеансы без терминала могут быть не видны.')}
    ${card(
      'Входы по SSH за сутки',
      info.history == null
        ? empty('Системный журнал недоступен.')
        : info.history.length
          ? html`<div>
              ${info.history.map(
                (v) =>
                  html`<div class="list-row">
                    <div class="grow break">
                      <b>${v.ip || 'Адрес неизвестен'} · ${v.method}</b
                      ><small>${stamp(v.ts)}</small>
                    </div>
                    <span class="${v.outcome === 'accepted' ? 'good' : 'gold'}"
                      >${v.outcome === 'accepted' ? 'Вход' : 'Отказ'}</span
                    >
                  </div>`,
              )}
            </div>`
          : empty('В последних записях sshd нет сведений о входах.'),
      '',
      'Последние 24 входа и отказа среди 240 доступных строк системного журнала.',
    )}
    ${card(
      'История временного доступа',
      info.audit?.length
        ? html`<div>
            ${info.audit.map(
              (e) =>
                html`<div class="list-row">
                  <div class="grow break">
                    <b>${e.message}</b>
                    <small
                      >${e.login || 'Владелец'} · ${e.method || 'Панель'} · ${stamp(e.ts)}</small
                    >
                  </div>
                </div>`,
            )}
          </div>`
        : empty('Операций пока нет.'),
    )}
  </div>`;
}
export async function sshUsers(signal) {
  const node = state.node,
    user = state.id;
  const directory = await call('ssh-users', {}, signal, node);
  const ctx = await inspect(node, user, signal, directory);
  const { info } = ctx;
  let stop;
  const mount = () => {
    attach(ctx);
    stop = watchPolicy(ctx);
  };
  const dispose = () => stop?.();
  const top = heading(
    info ? userTitle(info) + ' · ' + server(node) : server(node),
    html`<div class="actions">
      ${!user && !ctx.config?.pending && writeAllowed() && (permitted(ctx, 'ssh-admin') || permitted(ctx, 'ssh') || !ctx.limitsKnown || !ctx.owner) ? primary('ssh-access-start', 'SSH-ключ пользователя Linux и доступ', 'plus') : ''}
      ${!user && ctx.owner ? button('ssh-terminal-picker', 'Веб-терминал', { symbol: 'terminal' }) : ''}
      ${!user && ctx.owner && secure() ? button('ssh-assignments', 'Выданные ключи') : ''}
      ${canListLinux() ? button('go', 'Пользователи и группы Linux', { id: 'linux-users' }) : ''}
      ${info ? button('go', 'Все пользователи SSH', { id: 'ssh-users' }) : ''}
      ${info || !ctx.config?.settings ? button('retry', 'Обновить', { symbol: 'rotate' }) : ''}
    </div>`,
  );
  const notice = html`<p class="small break">
    Это системные учётные записи Linux. Пользователи самой панели настраиваются отдельно в разделе
    «Доступ».
  </p>`;
  if (info)
    return {
      view: html`<div class="col" id="ssh-page">${top}${policyCard(ctx)}${access(info, ctx)}</div>`,
      mount() {
        mount();
        screens.set($('#ssh-access'), ctx);
        if (
          ctx.owner &&
          ctx.user === info.user &&
          ['add-key', 'terminal'].includes(state.tab) &&
          !ctx.config?.pending
        ) {
          const next = state.tab;
          history.replaceState({ arivoNode: node }, '', '#ssh-users/' + encodeURIComponent(user));
          state.tab = '';
          if (next === 'add-key') newKey().catch((e) => toast(e.message));
          else terminal();
        }
      },
      dispose,
    };
  const render = (q) => {
    const users = directory.users.filter((u) =>
      (u.user + ' ' + u.uid + ' ' + u.shell).toLocaleLowerCase('ru').includes(q),
    );
    const login = users.filter((u) => u.login),
      others = users.filter((u) => !u.login);
    return html`<div class="col">
      ${login.length ? listUsers(login, ctx) : !others.length ? empty('Уточните имя, UID или оболочку.') : ''}
      ${
        others.length
          ? html`<details ${q ? 'open' : ''}>
              <summary>Системные записи и пользователи без входа · ${others.length}</summary>
              ${listUsers(others, ctx)}
            </details>`
          : ''
      }
    </div>`;
  };
  return {
    view: html`<div class="col" id="ssh-page">
      ${top}${notice}${policyCard(ctx)}
      ${card(
        'Пользователи Linux',
        html`<div class="col">
          ${field('ssh-filter', 'Поиск пользователя', '', { type: 'search', placeholder: 'Имя, UID или оболочка' })}
          ${directory.partial ? html`<small>Список ограничен первыми 2048 записями.</small>` : ''}
          <div id="ssh-directory">${render('')}</div>
        </div>`,
      )}
      ${card('Активные сеансы', sessions(directory.sessions), '', 'Сеансы с терминалом по данным who. Фоновые подключения и некоторые сеансы без терминала могут быть не видны.')}
      ${protection(ctx)}
    </div>`,
    dispose,
    mount() {
      mount();
      const search = $('[name=ssh-filter]');
      if (keyEntry === node) {
        keyEntry = undefined;
        const entry = $('#ssh-page [data-action=ssh-access-start]') || search;
        entry.focus({ preventScroll: true });
        entry.scrollIntoView({ block: 'center' });
      }
      search.oninput = () =>
        paint('#ssh-directory', render(search.value.trim().toLocaleLowerCase('ru')));
    },
  };
}
on('ssh-open', (node) => {
  if (!node || node === state.node) return go('ssh-users');
  window.dispatchEvent(
    new CustomEvent('task-open', { detail: { node, route: 'ssh-users', id: '' } }),
  );
});
on('ssh-user', (id) => go('ssh-users', id));
function editor(ctx, grant) {
  const { node, info, directory } = ctx;
  const accounts = recoveryUsers(directory.users, ctx.config).map((u) => [u.user, userTitle(u)]);
  if (!accounts.length)
    throw Error('Нет подходящей резервной записи. Проверьте правила входа OpenSSH.');
  const own = accounts.some(([name]) => name === info.user) && info.original?.some((k) => k.plain);
  dialog(
    grant ? 'Отозвать ключ' : 'Временный доступ SSH',
    form(
      'ssh-plan',
      html`
        <b class="break">${info.user} · ${server(node)}</b>
        ${
          grant
            ? html`<code class="break">${grant.fingerprint}</code>`
            : html`
                ${area('key', 'Публичный ключ', '', 'ssh-ed25519 AAAA…', 3)}
                <small
                  >Вставьте одну строку из файла с расширением .pub. Приватный ключ никому не
                  передавайте.</small
                >
                ${select(
                  'minutes',
                  'Срок от момента проверки',
                  [
                    [15, '15 минут'],
                    [60, '1 час'],
                    [120, '2 часа'],
                    [240, '4 часа'],
                    [480, '8 часов'],
                    [1440, '24 часа'],
                  ],
                  120,
                )}
              `
        }
        ${select('recovery', 'Кто сохранит постоянный доступ', accounts, own ? info.user : accounts.find(([name]) => name !== info.user)?.[0] || info.user)}
        <small
          >Arivo проверит, что у выбранного пользователя есть другой постоянный ключ без
          ограничений. Подтвердите его работоспособность отдельным входом.</small
        >
      `,
      'Проверить доступ',
    ),
  );
  plans.set($('[data-form=ssh-plan]'), { ctx, grant });
}
on('ssh-grant', () => editor(current(), null));
on('ssh-revoke', (id) => {
  const ctx = current(),
    key = ctx.info.grants.find((r) => r.id === id);
  if (!key) throw Error('Разрешение больше недоступно.');
  editor(ctx, key);
});
onForm('ssh-plan', async (data, f) => {
  const { ctx, grant } = plans.get(f);
  if (ctx !== current() || ctx.node !== state.node) throw Error('Откройте пользователя заново.');
  const request = {
    user: ctx.info.user,
    recovery: data.recovery,
    action: grant ? 'revoke' : 'grant',
  };
  if (grant) request.id = grant.id;
  else {
    const key = data.key.trim();
    if (!key || key.includes('PRIVATE KEY') || /[\r\n]/.test(key)) {
      f.elements.key.value = '';
      throw Error('Нужна только одна строка публичного ключа из файла .pub.');
    }
    request.key = key;
    request.minutes = Number(data.minutes);
  }
  const review = await call('ssh-plan', request, undefined, ctx.node);
  if (!f.isConnected || ctx !== current() || ctx.node !== state.node) return;
  dialog(
    grant ? 'Подтвердите отзыв ключа' : 'Подтвердите доступ к системе',
    form(
      'ssh-apply',
      html`
        <div class="break">
          <b>${review.user} · ${server(ctx.node)}</b>
          <p>
            ${grant ? 'Отозвать ключ со сроком до' : 'Разрешить вход до'} ${time(review.expires)}
          </p>
          <code class="break">${review.fingerprint}</code>
        </div>
        ${
          grant
            ? html`<p>Новые входы будут закрыты. Открытые сеансы продолжат работу.</p>`
            : html`<p>
                Ключ даёт права выбранного пользователя Linux. Срок ограничивает новые подключения
                только по выданному ключу. Другие способы входа останутся доступными.
              </p>`
        }
        <label class="row"
          ><input type="checkbox" class="switch" name="verified" required />
          <span class="break"
            >Проверил отдельный вход постоянным ключом пользователя ${review.recovery}</span
          ></label
        >
      `,
      grant ? 'Отозвать доступ' : 'Выдать доступ',
    ),
  );
  plans.set($('[data-form=ssh-apply]'), { ctx, request, review });
});
onForm('ssh-apply', async (data, f) => {
  const { ctx, request, review } = plans.get(f);
  if (!data.verified || ctx !== current() || ctx.node !== state.node)
    throw Error('Проверьте доступ заново.');
  const result = await mutate(
    'ssh-apply',
    {
      ...request,
      verified_access: true,
      confirm: true,
      prepared: review.prepared,
      plan: review.plan,
    },
    ctx.node,
  );
  if (!f.isConnected || ctx !== current() || ctx.node !== state.node) return;
  close();
  refresh();
  toast(
    result.state === 'pending'
      ? 'Отправлено владельцу на подтверждение'
      : request.action === 'grant'
        ? 'Ключ добавлен'
        : 'Ключ отозван',
  );
});
