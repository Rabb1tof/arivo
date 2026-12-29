// Read Fail2ban only when the owner opens SSH protection. A prepared
// change belongs to this page, this server and one short-lived confirmation.
import {
  $,
  html,
  on,
  button,
  card,
  dialog,
  facts,
  field,
  select,
  toggle,
  stamp,
  toast,
} from './components.js';
import { call, panel, mutate } from './client.js';
import {
  current,
  active,
  open,
  checkScope,
  permitted,
  secure,
  requireHttps,
  step,
} from './ssh-screen.js';

const forms = new WeakMap();
const rules = {
  maxretry: 'Число отказов',
  findtime: 'Окно наблюдения, с',
  bantime: 'Срок блокировки, с',
};
const actions = { ban: 'Заблокировать адрес', unban: 'Снять блокировку', rule: 'Усилить правило' };
const pageSize = 10;

export function protection(ctx) {
  if (!ctx || !permitted(ctx, 'ssh-protection')) return '';
  return card(
    'Защита SSH',
    html`<div class="col">
      <small>Активные блокировки Fail2ban и уведомления о входах и сроках действия ключей.</small>
      <div>${button('ssh-protection-open', 'Открыть защиту SSH', { symbol: 'security' })}</div>
    </div>`,
  );
}

function context(el) {
  const view = forms.get(el.closest('[data-ssh-protection]'));
  checkScope(view?.ctx, el);
  if (!view || !permitted(view.ctx, 'ssh-protection'))
    throw Error('Проверьте доступ к защите SSH.');
  return view;
}

async function load(ctx, el) {
  const wasDialog = !!el.closest('dialog');
  const [status, alerts] = await Promise.all([
    call('ssh-protection', {}, ctx.signal, ctx.node),
    panel('ssh-alerts', { node: ctx.node }, ctx.signal),
  ]);
  if (!active(ctx) || !el.isConnected || (wasDialog ? !open(ctx, el) : $('#modal').open)) return;
  show({ ctx, status, alerts }, 0);
}

function show(view, offset) {
  const { ctx, status: s, alerts: a } = view;
  if (!active(ctx)) return;
  const r = s.rules || s.observed;
  const known = s.blocked_known ?? s.writable;
  const canWrite = known && s.writable && s.rules && secure();
  const unknown = 'Нет данных';
  const seconds = (value) => (value == null ? unknown : value + ' с');
  const blocked = s.blocked || [];
  const page = blocked.slice(offset, offset + pageSize);
  dialog(
    'Защита SSH · ' + ctx.server,
    html`<div class="col" data-ssh-protection>
      ${facts([
        ['Fail2ban', !s.installed ? 'Не установлен' : s.running ? 'Работает' : 'Не отвечает'],
        ['Правила', s.jails?.join(', ') || (s.jails_known ? 'Нет активных' : unknown)],
        [
          'Журнал SSH',
          s.journal ? (s.partial ? 'Доступна часть записей' : 'Доступен') : 'Недоступен',
        ],
        [
          'Уведомления',
          a.settings.enabled
            ? a.settings.external
              ? 'В панели и интеграциях'
              : 'В панели'
            : 'Выключены',
        ],
      ])}
      ${
        a.settings.enabled
          ? html`<small
              >${a.unavailable ? 'Сервер не ответил при последней проверке.' : a.checked ? 'Проверено ' + stamp(a.checked) : 'Ожидаем первую проверку.'}
              ${a.journal === false ? 'Не удалось прочитать журнал входов.' : a.partial ? 'Получена только часть журнала входов.' : ''}
              ${a.gap && Date.now() / 1000 - a.gap < 86400 ? 'Возможен пропуск событий около ' + stamp(a.gap) + '. Сверьте журнал на сервере.' : ''}
              ${a.keys === false ? 'Не удалось проверить сроки ключей.' : ''}</small
            >`
          : ''
      }
      ${!secure() ? html`<small class="gold">Для изменений откройте панель по HTTPS.</small>` : ''}
      <div class="actions">
        ${button('ssh-protection-reload', 'Обновить', { symbol: 'rotate' })}
        ${secure() ? button('ssh-alert-edit', 'Уведомления SSH', { symbol: 'settings' }) : ''}
      </div>
      ${s.reason ? html`<p class="gold break" role="status">${!s.writable && s.jails?.includes('sshd') ? 'Только просмотр. ' : ''}${s.reason}</p>` : ''}
      ${!s.installed && secure() && permitted(ctx, 'packages') ? button('ssh-install-component', 'Установить Fail2ban…', { id: 'fail2ban' }) : ''}
      ${
        r
          ? html`<details>
              <summary>Параметры правила sshd</summary>
              ${facts([
                ['Отказов до блокировки', r.maxretry ?? unknown],
                ['За период', seconds(r.findtime)],
                ['Срок блокировки', r.bantime < 0 ? 'Без срока' : seconds(r.bantime)],
                ['Действие', r.action || 'Не подтверждено'],
                ['TCP-порт', r.port || 'Не подтверждён'],
                ['Исключения', r.ignored ? r.ignored.join(', ') || 'Нет' : unknown],
              ])}
              ${canWrite ? button('ssh-rule-edit', 'Усилить правило') : ''}
            </details>`
          : ''
      }
      ${
        s.jails?.includes('sshd')
          ? html`<div class="spread wrap">
                <h3>Блокировки SSH${known ? ' · ' + blocked.length : ''}</h3>
                ${canWrite ? button('ssh-ban-edit', 'Заблокировать IP') : ''}
              </div>
              ${!known ? html`<small>Полный список блокировок недоступен.</small>` : ''}
              ${page.length ? html`<small>Срок показан по времени сервера. Fail2ban не указывает причину. Число отказов за последние 10 минут помогает проверить адрес.</small>` : known ? html`<small>В правиле sshd сейчас нет заблокированных адресов.</small>` : ''}
              ${page.map(
                (row) =>
                  html`<div class="spread wrap">
                    <div class="col">
                      <b class="break">${row.ip}</b>
                      <small
                        >${row.until ? 'До ' + row.until : row.seconds < 0 ? 'Без срока' : 'Срок неизвестен'}
                        ${row.recent_failures != null ? ' · Отказов — ' + row.recent_failures : ''}</small
                      >
                    </div>
                    ${canWrite ? button('ssh-unban-edit', 'Снять блокировку', { id: row.ip, title: 'Снять блокировку ' + row.ip }) : ''}
                  </div>`,
              )}
              <div class="actions">
                ${offset ? button('ssh-ban-page', 'Назад', { id: String(Math.max(0, offset - pageSize)) }) : ''}
                ${offset + page.length < blocked.length ? button('ssh-ban-page', 'Далее', { id: String(offset + page.length) }) : ''}
              </div>`
          : ''
      }
    </div>`,
  );
  forms.set($('#modal [data-ssh-protection]'), view);
}

on('ssh-protection-open', (_, el) => load(current(), el));
on('ssh-protection-reload', (_, el) => load(context(el).ctx, el));
on('ssh-ban-page', (offset, el) => show(context(el), Number(offset)));

on('ssh-alert-edit', (_, el) => {
  requireHttps();
  const { ctx, alerts } = context(el);
  const a = alerts.settings;
  step(
    ctx,
    'Уведомления SSH',
    html`
      ${toggle('enabled', 'Проверять события на этом сервере', a.enabled)}
      <small
        >Входы проверяем примерно каждые 10 секунд. Если выбраны только сроки ключей, проверяем их
        раз в минуту. При включении учтём уже известные адреса за сутки и не отправим старые
        события.</small
      >
      ${toggle('all_logins', 'Каждый успешный вход с именем пользователя', a.all_logins)}
      <small
        >Повторные входы с одного IP тоже будут видны. Несколько входов за одну проверку придут
        вместе. Старые агенты могут не передавать имя.</small
      >
      ${toggle('new_ip', 'Отмечать вход с нового IP', a.new_ip)}
      ${toggle('root', 'Вход под root', a.root)}
      ${toggle('failures', 'Пять отказов с одного IP за 10 минут', a.failures)}
      <small>
        Учитываем отказы SSH и попытки с неизвестным пользователем, если соединение закрыто до
        входа. Одну попытку считаем один раз. Ошибочные логины не отправляем.
      </small>
      ${toggle('expiry', 'Ключ Arivo истекает в течение суток или уже истёк', a.expiry)}
      <small
        >Без опции «Каждый успешный вход» повторные входы root с того же IP группируются за 10
        минут. Отказы также группируются по адресу. Отметки об известных адресах хранятся до 30
        дней.</small
      >
      ${toggle('external', 'Отправлять получателям срочных сообщений', a.external && !!alerts.routes, '', '', !alerts.routes)}
      ${
        alerts.routes
          ? html`<small
              >Получателей · ${alerts.routes}. Им будут видны время, сервер и IP. Имя пользователя
              отправляется для всех успешных входов при выборе этой опции и для истекающих
              ключей.</small
            >`
          : html`<small
              >Для внешней отправки выберите получателей срочных сообщений в интеграциях.</small
            >`
      }
    `,
    'Сохранить выбор',
    async (data, f) => {
      if (!open(ctx, f)) return;
      const settings = Object.fromEntries(
        ['enabled', 'all_logins', 'new_ip', 'root', 'failures', 'expiry', 'external'].map((k) => [
          k,
          !!data[k],
        ]),
      );
      await panel('ssh-alerts-save', {
        node: ctx.node,
        revision: alerts.revision,
        settings,
        confirm: true,
      });
      window.dispatchEvent(new Event('workflow-request'));
      if (!open(ctx, f)) return;
      toast(settings.enabled ? 'Уведомления SSH настроены' : 'Уведомления SSH отключены');
      await load(ctx, f);
    },
  );
});

async function preview(ctx, el, request) {
  requireHttps();
  checkScope(ctx, el);
  const plan = await call('ssh-protection-plan', request, ctx.signal, ctx.node);
  if (!open(ctx, el)) return;
  step(
    ctx,
    actions[request.action],
    html`
      ${facts([
        ['Правило', 'sshd · TCP ' + plan.port],
        ...(plan.ip
          ? [['Адрес', plan.ip]]
          : [[rules[plan.field], plan.before + ' → ' + plan.value]]),
      ])}
      <p>${plan.impact}</p>
      <small
        >План действует 2 минуты. Не закрывайте резервное подключение. После применения повторно
        проверим состояние Fail2ban.</small
      >
      <label class="row ssh-check"
        ><input type="checkbox" name="verified" required />Проверил независимый вход на
        сервер</label
      >
    `,
    actions[request.action],
    async (data, f) => {
      if (!open(ctx, f) || !data.verified) return;
      const receipt = await mutate(
        'ssh-protection-apply',
        {
          ...request,
          plan: plan.plan,
          prepared: plan.prepared,
          verified_access: true,
          confirm: true,
        },
        ctx.node,
      );
      if (!open(ctx, f)) return;
      if (!receipt.applied) throw Error('Обновите список и проверьте действие в Fail2ban.');
      toast('Изменение подтверждено в Fail2ban');
      await load(ctx, f);
    },
  );
}

on('ssh-unban-edit', (ip, el) => preview(context(el).ctx, el, { action: 'unban', ip }));
on('ssh-ban-edit', (_, el) => {
  requireHttps();
  const { ctx } = context(el);
  step(
    ctx,
    'Заблокировать IP для SSH',
    html`
      ${field('ip', 'Внешний IP-адрес', '', { required: true, placeholder: 'IPv4 или IPv6', maxLength: 45 })}
      <small
        >Блокировка затронет всех клиентов с этого IP. Адрес администратора, сервера и активных
        SSH-подключений защищён.</small
      >
    `,
    'Проверить последствия',
    (data, f) => preview(ctx, f, { action: 'ban', ip: data.ip.trim() }),
  );
});
on('ssh-rule-edit', (_, el) => {
  requireHttps();
  const { ctx, status } = context(el);
  step(
    ctx,
    'Усилить правило sshd',
    html`
      ${select(
        'field',
        'Параметр',
        Object.entries(rules).map(([id, title]) => [id, title + ' · сейчас ' + status.rules[id]]),
        'maxretry',
      )}
      ${field('value', 'Новое значение', '', { type: 'number', min: 1, max: 86400, required: true })}
      <small
        >Можно уменьшить число попыток до трёх или увеличить интервал наблюдения и срок блокировки
        до суток. Заранее добавьте адрес администратора в исключения Fail2ban. Настройка действует
        до перезагрузки правил или службы.</small
      >
    `,
    'Проверить последствия',
    (data, f) => preview(ctx, f, { action: 'rule', field: data.field, value: Number(data.value) }),
  );
});
