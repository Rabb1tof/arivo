import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  facts,
  card,
  button,
  primary,
  on,
  close,
  toast,
  stamp,
  dialog,
} from './components.js';
import { call, mutate, refresh } from './client.js';
import {
  active,
  current,
  permitted,
  step,
  secure,
  requireHttps,
  open,
  connection,
} from './ssh-screen.js';

const rootModes = {
  no: 'Запрещён',
  yes: 'Разрешён',
  'prohibit-password': 'Только ключ',
  'forced-commands-only': 'Только заданные команды',
};
const factorNames = {
  totp: 'Ключ, пароль и одноразовый код',
  'security-key': 'Аппаратный ключ с PIN или биометрией',
  off: 'Отключить второй фактор Arivo',
};
const adminList = (ctx) =>
  (ctx.config?.users || []).filter(
    (v) => v.uid !== 0 && v.allowed && v.key && v.admin && v.verified && !v.mfa,
  );
const notice =
  'Сначала войдите по постоянному ключу под обычным администратором sudo. Оставьте это подключение открытым и обновите проверку.';
function admins(ctx, skip) {
  const users = adminList(ctx).filter((u) => u.name !== skip);
  if (!users.length) throw Error('Нужен отдельный резервный администратор. ' + notice);
  return html`${select(
      'admin',
      'Кто проверит новый вход',
      users.map((u) => [u.name, u.name]),
    )}
    <small
      >Оставьте текущее подключение открытым. Для подтверждения понадобится новый сеанс по ключу
      этого администратора.</small
    >`;
}
const seconds = (v) => Math.max(0, Math.ceil(v));
function countdown(s) {
  const n = seconds(s);
  return Math.floor(n / 60) + ':' + String(n % 60).padStart(2, '0');
}
function pending(ctx, p) {
  const mfa = p.kind === 'mfa';
  return html`<section
    class="card pad col ssh-pending"
    id="ssh-pending"
    aria-label="Ожидает проверки входа"
  >
    <div class="spread wrap">
      <h2>Проверьте новый вход</h2>
      <b class="gold" data-timer>${countdown(p.seconds_left)}</b>
    </div>
    <p class="break">${p.summary}</p>
    <p>
      Оставьте прежний сеанс открытым и войдите по ключу в другом окне. Отключите повторное
      использование соединения. Если не подтвердить новый вход за 3 минуты, сервер вернёт прежние
      настройки.
    </p>
    ${connection(ctx, p.verify_user)}
    ${mfa ? html`<p>Проверьте также новый вход пользователя <b>${p.user}</b> с выбранным способом аутентификации. Оба подключения должны остаться открытыми.</p>` : ''}
    <div data-verification aria-live="polite"></div>
    <div class="actions">
      ${button('ssh-accept', 'Сохранить настройки', { kind: 'primary', disabled: !p.verified || !secure() })}
      ${button('ssh-check-now', 'Проверить вход', { symbol: 'rotate' })}
      ${button('ssh-restore', 'Вернуть прежние настройки', { kind: 'danger' })}
    </div>
  </section>`;
}

export function policyCard(ctx) {
  if (!ctx.owner) return '';
  const c = ctx.config;
  if (c?.pending) return pending(ctx, c.pending);
  if (!permitted(ctx, 'ssh-admin')) {
    return ctx.user
      ? ''
      : html`<details class="card pad">
          <summary>Как включить расширенные настройки SSH</summary>
          <p>
            Временный доступ и управление настройками сервера разрешаются отдельно. Сначала
            проверьте разрешения исполнителя и версию агента.
          </p>
          <p>
            На сервере с Arivo 0.18 или новее локальный администратор может выполнить
            <code>sudo arivo settings</code> и выбрать «Настройки SSH».
          </p>
        </details>`;
  }
  if (!c?.settings)
    return html`<div role="status" class="card pad col">
      ${c?.last?.notice ? html`<p class="warn">${c.last.notice}</p>` : ''}
      <b>Не удалось проверить все настройки SSH</b
      ><span class="break"
        >${ctx.error || c?.reason || 'Проверьте службу OpenSSH на сервере.'}</span
      >
      <div class="actions">${button('ssh-reload', 'Повторить проверку')}</div>
    </div>`;
  const s = c.settings;
  const canWrite = c.editable && secure();
  const recent = c.last && Date.now() / 1000 - c.last.at < 86400;
  const details = html`<div class="col">
    ${
      !ctx.user
        ? html`<div class="ssh-stats">
            ${[
              ['Порт', s.port],
              ['По ключу', 'Разрешено'],
              ['Пароль по умолчанию', s.password ? 'Разрешён' : 'Запрещён'],
              ['Вход root', rootModes[s.root] || s.root],
            ].map(([label, v]) => html`<div><small>${label}</small><b>${v}</b></div>`)}
          </div>`
        : ''
    }
    ${recent ? html`<p class="small break" role="status">${c.last.state === 'confirmed' ? 'Сохранено' : c.last.state === 'expired' ? 'Время истекло. Прежние настройки восстановлены' : 'Изменения отменены'} · ${stamp(c.last.at)} · ${c.last.summary}</p>` : ''}
    ${recent && c.last.notice ? html`<p class="warn">${c.last.notice}</p>` : ''}
    ${ctx.error ? html`<p class="warn">${ctx.error}</p>` : ''}
    ${!secure() ? html`<small class="warn">Для изменения настроек SSH откройте Arivo по HTTPS.</small>` : ''}
    ${!s.managed_keys ? html`<p>Чтобы выдавать ключи через Arivo, подключите отдельный источник. Ключи, установленные вручную, сохранятся.</p>` : ''}
    ${!c.editable ? html`<small>${c.reason || notice}</small>` : ''}
    <div class="actions">
      ${!s.managed_keys && canWrite ? primary('ssh-policy', 'Подготовить SSH', 'terminal', 'prepare') : ''}
      ${canWrite ? button('ssh-policy', 'Настроить SSH') : ''}
      ${button('ssh-reload', 'Проверить конфигурацию', { symbol: 'rotate' })}
    </div>
    <details>
      <summary>Как проверены настройки</summary>
      ${(c.diagnostics || []).map((line) => html`<p class="small break">${line}</p>`)}
      <small
        >Параметры на диске не подтверждают вход с другого устройства. Внешний firewall и
        маршрутизацию проверяйте отдельно.</small
      >
    </details>
  </div>`;
  if (ctx.user && s.managed_keys && c.editable && !ctx.error) return '';
  return card('OpenSSH', details);
}

export function watchPolicy(ctx) {
  const p = ctx.config?.pending;
  const box = $('#ssh-pending');
  if (!box || !p) return;
  let deadline = performance.now() + p.seconds_left * 1000;
  let fetching = false;
  const reflect = (item) => {
    ctx.confirmed = !!item.verified;
    box.querySelector('[data-action=ssh-accept]').disabled = !item.verified || !secure();
    const status = box.querySelector('[data-verification]');
    status.textContent = item.verified
      ? 'Сервер подтвердил контрольный вход. Теперь можно сохранить настройки.'
      : item.reason || 'Ожидаем новый вход…';
    status.classList.toggle('good', !!item.verified);
  };
  reflect(p);
  const poll = async () => {
    if (!active(ctx) || fetching || ctx.saving || document.hidden) return;
    fetching = true;
    try {
      const data = await call('ssh-config', {}, ctx.signal, ctx.node);
      if (!active(ctx) || ctx.saving) return;
      if (data.pending?.ticket !== p.ticket) {
        refresh();
        return;
      }
      deadline = Math.min(deadline, performance.now() + data.pending.seconds_left * 1000);
      reflect(data.pending);
    } catch (e) {
      if (active(ctx))
        reflect({
          reason: 'Нет свежих данных. Сервер сам отменит неподтверждённое изменение. ' + e.message,
        });
    } finally {
      fetching = false;
    }
  };
  ctx.poll = poll;
  const timer = setInterval(() => {
    if (!active(ctx)) return;
    const left = seconds((deadline - performance.now()) / 1000);
    box.querySelector('[data-timer]').textContent = left
      ? 'До отката · ' + countdown(left)
      : 'Время истекло. Проверьте результат возврата на сервере.';
    if (!left) box.querySelector('[data-action=ssh-accept]').disabled = true;
  }, 1000);
  const interval = setInterval(poll, 5000);
  return () => {
    clearInterval(timer);
    clearInterval(interval);
  };
}
on('ssh-check-now', () => current().poll?.());
async function finish(confirm) {
  const ctx = current(),
    p = ctx.config?.pending;
  if (!p || ctx.saving) return;
  if (confirm) {
    requireHttps();
    if (!ctx.confirmed) throw Error('Нужен новый подтверждённый вход.');
  }
  ctx.saving = true;
  const el = $('#ssh-pending');
  const buttons = el.querySelectorAll('button');
  buttons.forEach((b) => (b.disabled = true));
  try {
    const reply = await mutate(
      (p.kind === 'mfa' ? 'ssh-mfa' : 'ssh-config') + (confirm ? '-confirm' : '-revert'),
      { ticket: p.ticket, ...(confirm ? { confirm: true } : {}) },
      ctx.node,
    );
    if (!active(ctx)) return;
    if (reply.pending || (confirm && reply.last?.state !== 'confirmed'))
      throw Error('Обновите сведения о состоянии сервера.');
    toast(confirm ? 'Настройки SSH сохранены' : 'Прежние настройки восстановлены');
    refresh();
  } finally {
    ctx.saving = false;
    buttons.forEach((b) => (b.disabled = false));
    if (active(ctx))
      el.querySelector('[data-action=ssh-accept]').disabled = !ctx.confirmed || !secure();
  }
}
on('ssh-accept', () => finish(true));
on('ssh-restore', () => finish(false));

async function review(ctx, f, payload, mfa = false) {
  requireHttps();
  const prefix = mfa ? 'ssh-mfa' : 'ssh-config';
  const review = await call(prefix + '-plan', payload, ctx.signal, ctx.node);
  if (!open(ctx, f)) return;
  if (
    !review.plan ||
    !review.changes?.length ||
    review.verify_user !== payload.verify_user ||
    (mfa && (review.user !== payload.user || review.method !== payload.method)) ||
    (!mfa &&
      Object.keys(payload.changes).some(
        (key) => JSON.stringify(review.before?.[key]) !== JSON.stringify(ctx.config.settings[key]),
      ))
  )
    throw Error('Настройки изменились. Обновите страницу и проверьте ещё раз.');
  step(
    ctx,
    'Проверка настроек SSH',
    html`
      <ul class="ssh-changes">
        ${review.changes.map((v) => html`<li>${v}</li>`)}
      </ul>
      ${review.warnings.map((v) => html`<small>${v}</small>`)}
      <label class="row ssh-check"
        ><input type="checkbox" required name="keep" />Оставлю вход ${payload.verify_user} открытым
        и проверю подключение в новом окне</label
      >
    `,
    'Применить на 3 минуты',
    async (d, el, status) => {
      if (!d.keep || !open(ctx, el)) return;
      status.textContent = 'Проверяем настройки и запускаем таймер возврата на сервере…';
      try {
        const res = await mutate(
          prefix + '-apply',
          { ...payload, plan: review.plan, confirm: true },
          ctx.node,
        );
        if (!active(ctx)) return;
        if (!res.pending) throw Error('Обновите сведения о сервере. Изменения не подтверждены.');
        if (open(ctx, el)) close();
        refresh();
      } catch (e) {
        if (!active(ctx)) return;
        if (!e.status || e.status >= 500) {
          if (open(ctx, el)) close();
          refresh();
          toast('Связь прервалась. Проверяем состояние без повтора действия.');
          return;
        }
        throw e;
      }
    },
  );
}
const parsedList = (value) => [...new Set(value.split(/[,\s]+/).filter(Boolean))].sort();
const filters = [
  ['allow_users', 'Разрешённые пользователи'],
  ['deny_users', 'Запрещённые пользователи'],
  ['allow_groups', 'Разрешённые группы'],
  ['deny_groups', 'Запрещённые группы'],
];
on('ssh-policy', (id) => {
  const ctx = current();
  requireHttps();
  const { settings: s, port_editable, port_reason } = ctx.config;
  const setup = id === 'prepare';
  const modes = [
    ['no', rootModes.no],
    ['prohibit-password', rootModes['prohibit-password']],
  ];
  if (!modes.some(([v]) => v === s.root))
    modes.unshift([s.root, 'Сохранить текущий режим · ' + rootModes[s.root]]);
  step(
    ctx,
    setup ? 'Подготовить ключи Arivo' : 'Настроить SSH',
    html` ${
      setup
        ? html`<p>
            Подключим отдельный каталог для ключей Arivo. Уже настроенные файлы и ключи останутся на
            месте.
          </p>`
        : html` ${!s.managed_keys ? toggle('managed', 'Подключить ключи Arivo', false) : ''}
            ${select(
              'password',
              'Вход по паролю по умолчанию',
              [
                ['no', 'Запретить'],
                ['yes', 'Разрешить'],
              ],
              s.password ? 'yes' : 'no',
            )}
            <small
              >Действует для всех пользователей без отдельного правила. Чтобы открыть вход одному
              человеку, выберите его карточку.</small
            >
            ${select(
              'root',
              'Вход root',
              modes.filter(([k]) => s.root !== 'forced-commands-only' || k !== 'prohibit-password'),
              s.root,
            )}
            ${port_editable ? field('port', 'TCP-порт SSH', s.port, { type: 'number', min: 1, max: 65535, required: true }) : html`<small>Порт ${s.port} · ${port_reason}</small>`}
            <details>
              <summary>Правила для пользователей и групп</summary>
              <p>
                Перечислите имена через запятую. Если заполнить список разрешённых, остальные
                потеряют доступ. Запрет имеет приоритет.
              </p>
              <div class="col">
                ${filters.map(([name, label]) => field(name, label, s[name].join(', '), { maxLength: 2048 }))}
              </div>
            </details>`
    }
    ${admins(ctx)}`,
    'Проверить изменения',
    (d, f) => {
      const changes = {};
      if (setup || d.managed) changes.managed_keys = true;
      if (!setup) {
        if (s.password !== (d.password === 'yes')) changes.password = d.password === 'yes';
        if (s.root !== d.root) changes.root = d.root;
        if (port_editable && Number(d.port) !== s.port) changes.port = Number(d.port);
        for (const [key] of filters) {
          const names = parsedList(d[key]);
          if (JSON.stringify([...s[key]].sort()) !== JSON.stringify(names)) changes[key] = names;
        }
      }
      if (!Object.keys(changes).length) throw Error('Настройки не изменились.');
      return review(ctx, f, { verify_user: d.admin, changes });
    },
  );
});

on('ssh-user-policy', () => {
  const ctx = current();
  requireHttps();
  const s = ctx.config.settings,
    map = s.password_users;
  const original = Object.hasOwn(map, ctx.user) ? String(map[ctx.user]) : 'inherit';
  step(
    ctx,
    'Вход по паролю',
    html` ${select(
        'mode',
        'Только для ' + ctx.user,
        [
          ['inherit', 'Как на сервере · ' + (s.password ? 'разрешён' : 'запрещён')],
          ['false', 'Запретить'],
          ['true', 'Разрешить'],
        ],
        original,
      )}
      <small
        >Для входа нужен пароль Linux и разрешённая оболочка. Пароль здесь не устанавливается.
        Правила других пользователей сохранятся.</small
      >
      ${admins(ctx)}`,
    'Проверить изменения',
    (d, f) => {
      if (original === d.mode) throw Error('Настройки не изменились.');
      const rules = { ...map };
      if (d.mode === 'inherit') delete rules[ctx.user];
      else rules[ctx.user] = d.mode === 'true';
      return review(ctx, f, { verify_user: d.admin, changes: { password_users: rules } });
    },
  );
});

on('ssh-factor', () => {
  const ctx = current();
  requireHttps();
  const c = ctx.config;
  const u = c.users.find((v) => v.name === ctx.user);
  const methods = u.mfa ? ['off'] : ['totp', 'security-key'];
  const canConfirm = adminList(ctx).some((v) => v.name !== ctx.user);
  step(
    ctx,
    'Второй фактор SSH',
    html` <p>
        Проверять доступ будет другой администратор. Оба пользователя должны войти повторно в
        течение трёх минут.
      </p>
      ${
        !u.mfa
          ? html`<p>
                Для кода из приложения нужны постоянный SSH-ключ, действующий пароль Linux и личная
                настройка кодов.
              </p>
              ${
                !c.totp_available
                  ? html`<p class="warn">${c.totp_reason}</p>
                      ${button('ssh-install-component', 'Установить модуль кодов…', { id: 'libpam-google-authenticator' })}`
                  : ''
              }
              ${c.totp_available && !u.totp_ready ? html`<small>В терминале самого пользователя ${u.name} выполните команду без sudo. Сохраните резервные коды. Существующую настройку не перезаписывайте.</small><code class="break">${c.mfa_setup?.command}</code>` : ''}
              <small
                >Для аппаратного ключа нужен подтверждённый вход с совместимым устройством FIDO2.
                PIN или биометрию проверяет устройство.</small
              >`
          : html`<p>
              Сейчас действует · ${factorNames[u.mfa]}. Отключение изменит требования только для
              пользователя ${u.name}.
            </p>`
      }
      ${u.mfa_reason ? html`<small class="warn">${u.mfa_reason}</small>` : ''}
      ${select(
        'method',
        'Способ',
        methods.map((key) => [key, factorNames[key]]),
      )}
      ${canConfirm ? admins(ctx, ctx.user) : html`<p class="warn">${notice}</p>`}
      ${button('ssh-reload', 'Обновить проверку')}`,
    canConfirm ? 'Проверить изменения' : '',
    (d, f) => review(ctx, f, { user: ctx.user, method: d.method, verify_user: d.admin }, true),
  );
});

on('ssh-diagnose', () => {
  const ctx = current();
  step(
    ctx,
    'Проверить вход',
    html`
      <p>Сверим правила на сервере и последние события. Пароль и попытка подключения не нужны.</p>
      ${field('address', 'IP клиента', '', { required: true, placeholder: '192.0.2.12' })}
      ${field('port', 'Порт на сервере', ctx.config?.settings?.port || 22, { type: 'number', min: 1, max: 65535, required: true })}
      ${field('local', 'IP сервера, если известен', '', { placeholder: 'Для правил с адресом назначения' })}
    `,
    'Проверить',
    async (d, f) => {
      const reply = await call(
        'ssh-diagnose',
        {
          user: ctx.user,
          address: d.address.trim(),
          port: Number(d.port),
          local_address: d.local.trim() || null,
        },
        ctx.signal,
        ctx.node,
      );
      if (!open(ctx, f)) return;
      dialog(
        'Проверка входа · ' + ctx.user,
        html`<div class="col">
          <b class="break">${reply.address} → ${ctx.server} · ${reply.port}</b>
          ${facts([
            ['По ключу', reply.key ? 'Разрешено' : 'Запрещено'],
            ['По паролю', reply.password ? 'Разрешено' : 'Запрещено'],
            ['Запросы с клавиатуры', reply.interactive ? 'Разрешены' : 'Отключены'],
          ])}
          ${reply.findings.length ? reply.findings.map((row) => html`<p class="${row.state === 'blocked' ? 'warn' : ''}">${row.message}</p>`) : html`<p>Явных запретов в проверенных правилах не найдено.</p>`}
          ${reply.requirements && reply.requirements !== 'any' ? html`<code class="break">${reply.requirements}</code>` : ''}
          <h3>События с этого адреса</h3>
          ${
            reply.events?.length
              ? reply.events.map(
                  (v) => html`<small>${stamp(v.time)} · ${v.method} · ${v.reason}</small>`,
                )
              : html`<small
                  >${reply.events ? 'В последних 500 записях за сутки совпадений нет.' : 'Журнал недоступен.'}</small
                >`
          }
          <small
            >Журнал не подтверждает порт назначения. Сеть, правила PAM и доступность нужного ключа
            могут повлиять на результат.</small
          >
          ${button('ssh-diagnose', 'Проверить другой адрес')}
        </div>`,
      );
    },
  );
});
