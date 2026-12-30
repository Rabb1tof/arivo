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
  onChange,
  close,
  toast,
  stamp,
  dialog,
} from './components.js';
import { call, mutate, refresh, go } from './client.js';
import { accessIssue, accessNote, accessNode } from './server-access.js';
let continueKey;
import {
  active,
  current,
  permitted,
  step,
  secure,
  requireHttps,
  open,
  connection,
  ipAddress,
  localPort,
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
const adminList = (ctx, general = false) =>
  (ctx.config?.users || [])
    .filter(
      (v) =>
        v.allowed &&
        !v.mfa &&
        ((v.uid !== 0 && v.admin) ||
          (general && ctx.config.root_admin && v.uid === 0 && v.name === 'root')) &&
        ((v.key && v.verified) || (general && ctx.config.can_draft)),
    )
    .sort(
      (a, b) =>
        Number(!!b.verified) - Number(!!a.verified) || Number(a.uid === 0) - Number(b.uid === 0),
    );
const notice =
  'Сначала войдите по постоянному ключу под обычным администратором sudo. Оставьте это подключение открытым и обновите проверку.';
function admins(ctx, skip, password = ctx.config.settings?.publickey === false, preferred) {
  if (password) {
    const choices = adminList(ctx, true)
      .filter((u) => u.uid !== 0 && u.admin && u.password && u.name !== skip)
      .sort((a, b) => Number(!!b.password_verified) - Number(!!a.password_verified));
    if (!ctx.config.settings.password)
      return html`<p class="gold">
        Сначала разрешите вход по паролю отдельной правкой и проверьте его под администратором sudo.
      </p>`;
    if (!choices.length)
      return html`<p class="gold">
        Для отключения ключей нужен другой вход. Разрешите пароль обычному администратору sudo и
        проверьте подключение.
      </p>`;
    return html`${select(
        'admin',
        'Кто проверит новый вход',
        choices.map((u) => [
          u.name,
          u.name + (u.password_verified ? ' · пароль проверен' : ' · нужен вход по паролю'),
        ]),
        preferred,
      )}
      <small
        >Войдите под этим администратором по паролю в SSH-клиенте. Оставьте соединение открытым и
        повторите вход после применения. Пароль в панель вводить не нужно.</small
      >`;
  }
  const users = adminList(ctx, !skip).filter((u) => u.name !== skip);
  if (!users.length) throw Error('Нужен отдельный резервный администратор. ' + notice);
  return html`${select(
      'admin',
      'Кто проверит новый вход',
      users.map((u) => [u.name, u.verified ? u.name : u.name + ' · нужен вход по ключу']),
      preferred,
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
      Оставьте прежний сеанс открытым и войдите
      ${p.verify_password ? 'по паролю в SSH-клиенте' : 'по ключу'} в другом окне. Отключите
      повторное использование соединения. Если не подтвердить новый вход за 3 минуты, сервер вернёт
      прежние настройки.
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

function observation(o) {
  const flag = (v) => (v == null ? 'Нет данных' : v ? 'Включено' : 'Выключено');
  return html`<div class="col" data-ssh-observed>
    ${facts([
      ['Порт по конфигурации', o.ports?.join(', ') || 'Нет данных'],
      ['Ключи', flag(o.publickey)],
      ['Пароли', flag(o.password)],
      ['Запросы с клавиатуры', flag(o.interactive)],
      ['Вход root', rootModes[o.root] || 'Нет данных'],
    ])}
    ${
      o.methods && o.methods !== 'any'
        ? html`<div class="col">
            <strong>Условия входа</strong>
            <code class="break">${o.methods}</code>
            <small>Запятая связывает обязательные шаги. Пробел разделяет варианты входа.</small>
          </div>`
        : ''
    }
    <small
      >Это общие параметры из sshd -T. Для конкретного адреса и пользователя могут действовать
      дополнительные условия. Выберите пользователя и нажмите «Проверить правила SSH».</small
    >
  </div>`;
}

export function policyCard(ctx) {
  if (!ctx.owner) return '';
  const c = ctx.config;
  if (c?.pending) return pending(ctx, c.pending);
  if (!permitted(ctx, 'ssh-admin')) {
    if (ctx.user) return '';
    const node = accessNode(ctx.node);
    const issue = accessIssue('ssh-admin', { node });
    return html`<section class="card pad col">
      <h2>Настройки SSH</h2>
      <small
        >Чтобы изменить порт, способы входа или постоянные ключи, получите доступ к настройкам SSH.
        Временные ключи разрешаются отдельно.</small
      >
      ${issue ? accessNote(issue, { open: true }) : html`<p class="break">${ctx.server} · Не удалось подтвердить разрешения. Проверьте версию агента и обновите сведения.</p>`}
      ${issue?.kind === 'policy' ? accessNote(accessIssue('ssh', { node })) : ''}
    </section>`;
  }
  if (!c?.settings)
    return html`<div role="status" class="card pad col">
      ${c?.last?.notice ? html`<p class="warn">${c.last.notice}</p>` : ''}
      <b>${c?.observed ? 'OpenSSH · только просмотр' : 'Настройки OpenSSH недоступны'}</b>
      <span class="break">${c?.reason || ctx.error || 'Проверьте службу OpenSSH на сервере.'}</span>
      ${c?.observed ? observation(c.observed) : ''}
      <div class="actions">${button('ssh-reload', 'Повторить проверку')}</div>
    </div>`;
  const s = c.settings;
  const canWrite = c.editable && secure();
  const canDraft = (c.can_draft || c.editable) && secure();
  const recent = c.last && Date.now() / 1000 - c.last.at < 86400;
  const details = html`<div class="col">
    ${
      !ctx.user
        ? html`<div class="ssh-stats">
            ${[
              ['Порт', s.port],
              ['По ключу', s.publickey === false ? 'Запрещено' : 'Разрешено'],
              [
                'Пароль по умолчанию',
                s.key_only ? 'Только ключ' : s.password ? 'Разрешён' : 'Запрещён',
              ],
              [
                'Вход root',
                s.publickey === false && s.root === 'prohibit-password'
                  ? 'Закрыт без ключа'
                  : rootModes[s.root] || s.root,
              ],
            ].map(([label, v]) => html`<div><small>${label}</small><b>${v}</b></div>`)}
          </div>`
        : ''
    }
    ${recent ? html`<p class="small break" role="status">${c.last.state === 'confirmed' ? 'Сохранено' : c.last.state === 'expired' ? 'Время истекло. Прежние настройки восстановлены' : 'Изменения отменены'} · ${stamp(c.last.at)} · ${c.last.summary}</p>` : ''}
    ${recent && c.last.notice ? html`<p class="warn">${c.last.notice}</p>` : ''}
    ${ctx.error ? html`<p class="warn">${ctx.error}</p>` : ''}
    ${s.key_only ? html`<p class="small break">Сервер требует ключ (AuthenticationMethods publickey). ${c.auth_controls ? 'Чтобы разрешить пароль, откройте «Настроить SSH» и подтвердите замену этого требования.' : 'Обновите агент и исполнитель для изменения этого требования.'} Пароль Linux можно изменить отдельно.</p>` : ''}
    ${!s.key_only && !c.auth_controls ? html`<small>Для отдельного переключателя «Вход по ключу» обновите агент и исполнитель до версии 0.19 или новее.</small>` : ''}
    ${!secure() ? html`<small class="warn">Для изменения настроек SSH откройте Arivo по HTTPS.</small>` : ''}
    ${s.publickey === false ? html`<small>Ключи отключены для всех пользователей. Файлы ключей сохранены. Чтобы снова их использовать, разрешите вход по ключу в настройках SSH.</small>` : c.timed_keys === false ? html`<small>Выдача временных ключей требует OpenSSH 9.1 или новее. Текущие постоянные ключи сохраняются.</small>` : !s.managed_keys ? html`<p>Чтобы выдавать ключи через Arivo, подключите отдельный источник. Ключи, установленные вручную, сохранятся.</p>` : ''}
    ${!c.editable ? html`<small>${c.reason || notice}</small>` : ''}
    <div class="actions">
      ${s.publickey !== false && c.timed_keys !== false && !s.managed_keys && (canWrite || (c.prepare_root && secure())) ? primary('ssh-policy', 'Подготовить SSH', 'terminal', 'prepare') : ''}
      ${canDraft || c.can_draft === false ? button('ssh-policy', 'Настроить SSH', { disabled: !canDraft }) : ''}
      ${button('ssh-reload', 'Проверить конфигурацию', { symbol: 'rotate', title: 'Проверить конфигурацию и разрешения SSH' })}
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
  if (
    ctx.user &&
    ((s.managed_keys && c.editable) || (!s.managed_keys && (c.editable || c.prepare_root))) &&
    ctx.info?.login &&
    ctx.info.uid >= 1000 &&
    !ctx.error
  )
    return '';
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
    const resume =
      confirm &&
      ctx.user &&
      continueKey?.ticket === p.ticket &&
      continueKey?.node === ctx.node &&
      continueKey?.user === ctx.user;
    continueKey = null;
    if (resume) return go('ssh-users', ctx.user, 'add-key');
    refresh();
  } catch (e) {
    if (!active(ctx)) return;
    if (!e.status || e.status >= 500 || e.unknownOutcome) {
      refresh();
      toast('Ответ не получен. Проверяем состояние SSH без повтора действия.');
      return;
    }
    throw e;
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
  const port = payload.changes?.port;
  const network = review.port_change;
  if (
    !review.plan ||
    (port != null && review.after?.port !== port) ||
    (network != null &&
      (port == null ||
        network.port !== port ||
        !ctx.config.port_source ||
        network.source !== ctx.config.port_source ||
        network.socket !== ctx.config.socket ||
        typeof network.manual_firewall !== 'boolean')) ||
    (port != null && ctx.config.port_source && !network) ||
    !review.changes?.length ||
    review.verify_user !== payload.verify_user ||
    (!mfa &&
      ctx.config.auth_controls &&
      (review.verify_password !==
        (ctx.config.settings.publickey === false || payload.changes.publickey === false) ||
        ['password', 'publickey', 'key_only'].some(
          (key) =>
            Object.hasOwn(payload.changes, key) && review.after?.[key] !== payload.changes[key],
        ))) ||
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
      ${review.warnings.map((v) => html`<small class="break">${v}</small>`)}
      ${network ? html`<label class="row ssh-check"><input type="checkbox" required name="network" />Проверил доступ к TCP-порту ${port} в сетевых правилах и могу открыть консоль сервера без SSH</label>` : ''}
      <label class="row ssh-check"
        ><input type="checkbox" required name="keep" />Оставлю вход ${payload.verify_user} открытым
        и проверю подключение в новом окне
        ${review.verify_password ? 'по паролю' : 'по ключу'}</label
      >
    `,
    'Применить на 3 минуты',
    async (d, el, status) => {
      if (!d.keep || (network && !d.network) || !open(ctx, el)) return;
      status.textContent = 'Проверяем настройки и запускаем таймер возврата на сервере…';
      try {
        const res = await mutate(
          prefix + '-apply',
          {
            ...payload,
            plan: review.plan,
            confirm: true,
            ...(network ? { verified_network: true } : {}),
          },
          ctx.node,
        );
        if (!active(ctx)) return;
        if (!res.pending) throw Error('Обновите сведения о сервере. Изменения не подтверждены.');
        if (ctx.user && payload.changes?.managed_keys && res.pending.ticket)
          continueKey = { node: ctx.node, user: ctx.user, ticket: res.pending.ticket };
        if (open(ctx, el)) close();
        refresh();
      } catch (e) {
        if (!active(ctx)) return;
        if (!e.status || e.status >= 500 || e.unknownOutcome) {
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
function loginMethods(c, s) {
  const choices = [
    ['no', 'Запретить'],
    ['yes', 'Разрешить'],
  ];
  return html`
    ${
      c.auth_controls
        ? html`${select('publickey', 'Вход по ключу', choices, s.publickey ? 'yes' : 'no', 'ssh-login-method')}
            <small
              >Меняется для всех пользователей, включая root. Ключи остаются в файлах. Отключение и
              включение ключей подтверждаются отдельно.</small
            >`
        : ''
    }
    ${
      !s.key_only || c.auth_controls
        ? html` ${select('password', 'Вход по паролю по умолчанию', choices, s.password ? 'yes' : 'no', 'ssh-login-method')}
            <small
              >Для всех пользователей без отдельного правила. Пароль Linux не меняется. Разрешить
              вход только одному человеку можно в его карточке.</small
            >
            ${
              s.key_only
                ? html`<div data-ssh-methods-consent hidden>
                    <label class="row ssh-check"
                      ><input name="replaceRequirement" type="checkbox" />Разрешаю использовать
                      пароль без ключа вместо AuthenticationMethods publickey</label
                    >
                    <small
                      >Вход root по паролю останется закрытым. Принудительные правила второго
                      фактора не меняются.</small
                    >
                  </div>`
                : ''
            }
            <small class="gold" data-ssh-method-warning hidden></small>`
        : html`<p>Для SSH требуется ключ. Ручное правило AuthenticationMethods сохранится.</p>`
    }
  `;
}

onChange('ssh-login-method', (_, input) => {
  const ctx = current(),
    f = input.form;
  if (!open(ctx, f)) return;
  const s = ctx.config.settings;
  const password = f.elements.password?.value === 'yes';
  const keys = f.elements.publickey?.value !== 'no';
  const consent = f.querySelector('[data-ssh-methods-consent]');
  if (consent) {
    consent.hidden = !password;
    if (!password) f.elements.replaceRequirement.checked = false;
  }
  const warning = f.querySelector('[data-ssh-method-warning]');
  const changeKeys = keys !== (s.publickey !== false);
  let reason = '';
  if (!password && !keys)
    reason = 'Выберите хотя бы один способ входа. Одновременно отключить пароль и ключи нельзя.';
  else if (changeKeys && password !== s.password)
    reason = 'Сначала отдельно подтвердите доступ по паролю, затем меняйте вход по ключу.';
  else if (!keys && ctx.config.users.some((u) => u.mfa))
    reason = 'Для второго фактора требуется вход по ключу. Сначала проверьте настройки MFA.';
  else if (!keys && !s.password) reason = 'Сначала разрешите пароль и войдите по нему.';
  if (warning) {
    warning.textContent = reason;
    warning.hidden = !reason;
  }
  if (input.name === 'publickey') {
    const holder = f.querySelector('[data-ssh-proof]');
    paint(holder, admins(ctx, undefined, !keys || s.publickey === false, f.elements.admin?.value));
  }
  f.querySelector('[type=submit]').disabled = !!reason || !f.elements.admin;
});
export function editSsh(id) {
  const ctx = current();
  requireHttps();
  const { settings: s, port_editable, port_reason } = ctx.config;
  const setup = id === 'prepare';
  if (setup && ctx.config.timed_keys === false)
    throw Error('Для временных ключей требуется OpenSSH 9.1 или новее.');
  const bootstrap = setup && ctx.config.prepare_root && !s?.managed_keys;
  if ((!ctx.config.editable && !bootstrap && !ctx.config.can_draft) || ctx.config.pending || !s)
    throw Error('Обновите проверку SSH перед изменением.');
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
            Перед первым ключом подключите отдельную папку Arivo. Уже настроенные файлы и ключи
            сохранятся. На проверку нового входа будет три минуты. После сохранения можно добавить
            ключ.
          </p>`
        : html` ${!ctx.config.editable ? html`<small class="gold">${ctx.config.reason}</small>` : ''}
            ${ctx.config.root_admin ? html`<small>Вы можете проверить вход под root. Чтобы ограничить доступ самого root, выберите другого администратора sudo.</small>` : ''}
            ${s.publickey !== false && ctx.config.timed_keys !== false && !s.managed_keys && !ctx.config.root_admin ? toggle('managed', 'Подключить ключи Arivo', false) : ''}
            ${loginMethods(ctx.config, s)}
            ${select(
              'root',
              'Вход root',
              modes.filter(
                ([k]) =>
                  (s.root !== 'forced-commands-only' && !(s.key_only && s.root === 'no')) ||
                  k !== 'prohibit-password',
              ),
              s.root,
            )}
            ${
              port_editable
                ? field('port', 'TCP-порт SSH', s.port, {
                    type: 'number',
                    min: 1,
                    max: 65535,
                    required: true,
                  })
                : html`<div>
                    <b>TCP-порт SSH · ${s.port}</b>
                    <p class="break">
                      ${port_reason || 'Сервер не подтвердил способ смены порта. Проверьте конфигурацию OpenSSH.'}
                    </p>
                  </div>`
            }
            ${port_editable && ctx.config.port_source ? html`<small class="break">Файл порта · ${ctx.config.port_source}${ctx.config.socket ? '. За подключение отвечает ssh.socket.' : ''}</small>` : ''}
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
    ${
      bootstrap
        ? html`<p>
            Проверять доступ будет root. Оставьте текущий сеанс открытым и войдите тем же постоянным
            ключом в новом окне после применения. Другие настройки SSH не меняются.
          </p>`
        : html`<div class="col" data-ssh-proof>${admins(ctx)}</div>`
    }`,
    'Проверить изменения',
    (d, f) => {
      const changes = {};
      if (setup || d.managed) changes.managed_keys = true;
      if (!setup) {
        if ((!s.key_only || ctx.config.auth_controls) && s.password !== (d.password === 'yes')) {
          changes.password = d.password === 'yes';
          if (s.key_only) {
            if (!d.replaceRequirement)
              throw Error('Подтвердите замену требования ключа для входа по паролю.');
            changes.key_only = false;
          }
        }
        if (ctx.config.auth_controls && s.publickey !== (d.publickey === 'yes'))
          changes.publickey = d.publickey === 'yes';
        if (s.root !== d.root) changes.root = d.root;
        if (port_editable && Number(d.port) !== s.port) changes.port = Number(d.port);
        for (const [key] of filters) {
          const names = parsedList(d[key]);
          if (JSON.stringify([...s[key]].sort()) !== JSON.stringify(names)) changes[key] = names;
        }
      }
      if (!Object.keys(changes).length) throw Error('Настройки не изменились.');
      if (!bootstrap && !d.admin) throw Error('Проверьте резервный вход администратора.');
      if (Object.hasOwn(changes, 'publickey') && Object.keys(changes).length !== 1)
        throw Error('Меняйте вход по ключу отдельно от остальных параметров SSH.');
      if (changes.password && d.root === 'yes' && !s.password)
        throw Error('Выберите вход root только по ключу или запретите вход root.');
      return review(ctx, f, { verify_user: bootstrap ? 'root' : d.admin, changes });
    },
  );
}
on('ssh-policy', editSsh);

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

on('ssh-diagnose', (intent) => {
  const ctx = current();
  const client = ipAddress(ctx.config?.client_ip);
  const number = localPort(ctx);
  const origin = intent === 'terminal' || !client ? 'terminal' : 'mine';
  const form = step(
    ctx,
    'Проверить правила SSH',
    html`
      <p>
        Проверим, какие правила входа действуют для этого пользователя. Не подключаемся к серверу по
        SSH и не запрашиваем пароль.
      </p>
      ${select(
        'source',
        'Откуда планируете войти',
        [
          ...(client ? [['mine', 'С моего адреса · ' + client]] : []),
          ['terminal', 'Из веб-терминала Arivo'],
          ['other', 'С другого IP'],
        ],
        origin,
      )}
      <small data-origin-help></small>
      <div data-client-field>
        ${field('address', 'IP устройства, с которого подключаетесь', '', { required: true, placeholder: '192.0.2.12' })}
      </div>
      ${field('port', 'Порт SSH на сервере', number, { type: 'number', min: 1, max: 65535, required: true, placeholder: 'Уточните порт SSH' })}
      <details data-local-field>
        <summary>Адрес назначения для особых правил</summary>
        ${field('local', 'IP сервера, если известен', '', { placeholder: 'Для правил Match LocalAddress' })}
        <small
          >Обычно можно оставить пустым. При пробросе порта используйте адрес, который видит sshd на
          сервере.</small
        >
      </details>
    `,
    'Проверить правила',
    async (d, f) => {
      const address =
        d.source === 'mine' ? client : d.source === 'terminal' ? '127.0.0.1' : ipAddress(d.address);
      const local = d.source === 'terminal' ? '127.0.0.1' : d.local?.trim();
      if (!address || (local && !ipAddress(local)))
        throw Error('Проверьте IP. Подойдёт IPv4 или IPv6 без порта.');
      const reply = await call(
        'ssh-diagnose',
        {
          user: ctx.user,
          address,
          port: Number(d.port),
          local_address: local || null,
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
  const choose = () => {
    const source = form.elements.source.value;
    form.querySelector('[data-origin-help]').textContent = {
      mine: 'Этот IP видит панель. При VPN или прокси сервер SSH может видеть другой адрес.',
      terminal: 'Веб-терминал подключается с самого сервера (127.0.0.1). Внешний IP не нужен.',
      other:
        'SSH может разрешать вход только из отдельных сетей. Адрес нужен для проверки этих правил и поиска событий.',
    }[source];
    form.querySelector('[data-client-field]').hidden = source !== 'other';
    form.elements.address.disabled = source !== 'other';
    form.querySelector('[data-local-field]').hidden = source === 'terminal';
    form.elements.local.disabled = source === 'terminal';
    if (source === 'terminal' && number) form.elements.port.value = number;
    form.elements.port.readOnly = source === 'terminal' && !!number;
  };
  form.elements.source.onchange = choose;
  choose();
});
