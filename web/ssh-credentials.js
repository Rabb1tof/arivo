import { dateTime } from './format.js';
import { accessIssue, accessNote } from './server-access.js';
import {
  $,
  html,
  paint,
  field,
  select,
  facts,
  card,
  button,
  primary,
  on,
  dialog,
  close,
  stamp,
  toast,
  empty,
} from './components.js';
import { call, mutate, refresh, go } from './client.js';
import { identityOptions, inviteButton } from './ssh-identity.js';
import { generateKeyPair, downloadKey } from './ssh-keygen.js';
import { editSsh } from './ssh-policy.js';
import {
  active,
  current,
  open,
  requireHttps,
  secure,
  permitted,
  backupSelector,
  connection,
  step,
  verified,
} from './ssh-screen.js';

const until = (ts) =>
  ts ? dateTime(ts, { dateStyle: 'medium', timeStyle: 'short' }) : 'Без ограничения срока';
const restrictions = (sources) => (sources?.length ? sources.join(', ') : 'Любой адрес');
const login = (u) =>
  u.login &&
  u.uid >= 1000 &&
  u.uid < 60000 &&
  !u.user.startsWith('arivo-') &&
  !['arivo', 'nobody', 'root'].includes(u.user);
const yes = (key, text) =>
  html`<label class="row ssh-check"
    ><input type="checkbox" required name="${key}" />${text}</label
  >`;

export function credentials(ctx) {
  const { info, config, user } = ctx;
  if (!info || !ctx.owner || !login(info)) return '';
  const writable = secure() && !config?.pending;
  const showKeys = Array.isArray(info.keys);
  const allowPasswords =
    permitted(ctx, 'ssh-password') &&
    permitted(ctx, 'linux-users') &&
    info.terminal?.managed !== false;
  const account = config?.users?.find((v) => v.name === user);
  const methods = html`<div class="col">
    ${!secure() ? html`<p class="warn">Для изменения доступа откройте Arivo по HTTPS.</p>` : ''}
    ${ctx.accessError ? html`<p role="status" class="warn break">${ctx.accessError}</p>` : ''}
    <div class="actions">
      ${!config?.pending ? primary('ssh-new-key', 'Добавить SSH-ключ', 'plus') : ''}
      ${writable && info.key_management ? inviteButton(user) : ''}
      ${permitted(ctx, 'ssh-admin') ? button('ssh-diagnose', 'Проверить правила SSH') : ''}
      ${!config?.pending ? button('ssh-terminal', 'Веб-терминал', { symbol: 'terminal' }) : ''}
    </div>
    ${config?.pending ? '' : connection(ctx)}
    ${!config?.pending && !info.key_management && config?.settings && !config.settings.managed_keys ? html`<small>При добавлении первого ключа поможем один раз подключить папку ключей Arivo. Действующие ключи сохранятся.</small>` : ''}
    ${
      account || (writable && allowPasswords)
        ? html`<div class="ssh-access-options">
            ${
              writable && allowPasswords
                ? html`<div>
                    <div>
                      <b>Пароль Linux</b
                      ><small
                        >${info.terminal?.password === false ? 'Ещё не задан' : 'Для системной учётной записи'}</small
                      >
                    </div>
                    ${button('ssh-password', info.terminal?.password === false ? 'Задать пароль' : 'Задать или сменить')}
                  </div>`
                : ''
            }
            ${
              account
                ? html`<div>
                    <div>
                      <b>Вход по паролю</b
                      ><small
                        >${!account.allowed ? 'Вход ограничен правилами' : config.settings?.key_only ? 'SSH требует ключ' : account.password ? 'Разрешён в SSH' : 'Запрещён в SSH'}</small
                      >
                    </div>
                    ${writable && config.editable && !config.settings?.key_only ? button('ssh-user-policy', 'Изменить', { title: 'Изменить вход по паролю' }) : ''}
                  </div>`
                : ''
            }
            ${
              account && (account.mfa || permitted(ctx, 'ssh-mfa'))
                ? html`<div>
                    <div>
                      <b>Второй фактор</b
                      ><small
                        >${config.settings?.publickey === false ? 'Сначала включите вход по ключу' : config.settings?.key_only ? 'Сначала проверьте общее требование ключа' : account.mfa === 'totp' ? 'Код из приложения' : account.mfa ? 'Аппаратный ключ' : 'Не подключён'}</small
                      >
                    </div>
                    ${writable && config.settings?.publickey !== false && !config.settings?.key_only && permitted(ctx, 'ssh-mfa') ? button('ssh-factor', account.mfa ? 'Изменить' : 'Настроить', { title: 'Настроить второй фактор' }) : ''}
                  </div>`
                : ''
            }
          </div>`
        : ''
    }
    ${
      showKeys && info.keys.length
        ? html`<div>
            ${info.keys.map(
              (k) =>
                html`<div class="list-row wrap">
                  <div class="grow break">
                    <b>${k.name}</b>
                    <small
                      >${k.expired ? 'Истёк · ' : k.expires ? 'До ' : ''}${until(k.expires)} ·
                      ${restrictions(k.sources)}</small
                    >
                    <small><code>${k.fingerprint}</code></small>
                    ${k.replaces && info.keys.some((old) => old.id === k.replaces) ? html`<small class="warn">Проверьте вход новым ключом и отдельно отзовите прежний.</small>` : ''}
                  </div>
                  ${
                    writable && (info.key_revocable ?? info.key_management)
                      ? html`<div class="actions">
                          ${k.expired || !info.key_management ? '' : button('ssh-replace', 'Заменить', { id: k.id })}
                          ${button('ssh-key-revoke', k.expired ? 'Убрать запись' : 'Отозвать', { id: k.id, kind: 'danger' })}
                        </div>`
                      : ''
                  }
                </div>`,
            )}
          </div>`
        : showKeys && info.key_management && !config?.pending
          ? html`<small
              >Можно вставить публичный ключ или выбрать файл .pub. Закрытый ключ остаётся у
              вас.</small
            >`
          : ''
    }
  </div>`;
  return card('Вход на сервер', methods);
}

export function connections(ctx) {
  const rows = ctx.info.ssh_sessions;
  if (!Array.isArray(rows) || !rows.length) return '';
  return card(
    'Подключения SSH',
    html`<div>
      ${rows.map(
        (s) =>
          html`<div class="list-row">
            <div class="grow break">
              <b>${s.remote || 'Адрес неизвестен'}</b>
              <small
                >${s.tty || s.session} ·
                ${s.started ? stamp(s.started) : 'Начало неизвестно'}</small
              >
              ${!s.terminable ? html`<small>${s.reason}</small>` : ''}
            </div>
            ${secure() && s.terminable && !ctx.config?.pending ? button('ssh-session-end', 'Завершить…', { id: s.session, kind: 'danger' }) : ''}
          </div>`,
      )}
    </div>`,
    '',
    'Отзыв ключа прекращает новые входы. Уже открытое подключение завершается отдельно.',
  );
}

on('ssh-access-start', () => {
  const ctx = current();
  const candidates = ctx.directory.users.filter(login);
  step(
    ctx,
    'Кому нужен доступ',
    html`
      ${
        candidates.length
          ? select(
              'user',
              'Пользователь Linux',
              candidates.map((v) => [v.user, v.user]),
            )
          : empty('Нет обычных пользователей с разрешённой оболочкой.')
      }
      <small
        >Для ключа участника Arivo сначала выберите, под каким логином Linux он будет
        подключаться.</small
      >
      ${permitted(ctx, 'linux-users') ? button('ssh-create-linux', 'Создать пользователя Linux', { symbol: 'plus' }) : ''}
    `,
    candidates.length ? 'Продолжить' : '',
    (d) => {
      if (!candidates.some((v) => v.user === d.user)) throw Error('Выберите пользователя.');
      close();
      go('ssh-users', d.user);
    },
  );
});

function verifyKey(key) {
  key = key.trim();
  if (!key || /[\r\n]/.test(key) || key.includes('PRIVATE KEY') || key.length > 16384)
    throw Error('Нужен один публичный ключ из файла .pub. Секретный ключ передавать нельзя.');
  return key;
}

function expiry(d) {
  if (d.time === 'permanent') return 0;
  if (d.time !== 'date') return Math.floor(Date.now() / 1000) + Number(d.time) * 60;
  const value = Date.parse(d.end);
  if (!Number.isFinite(value) || value < Date.now() + 61000)
    throw Error('Укажите дату в будущем. До окончания должна оставаться хотя бы минута.');
  return Math.floor(value / 1000);
}
function inputKey() {
  return html`<label class="field"
      ><span>Публичный ключ</span>
      <textarea
        required
        autocomplete="off"
        name="key"
        rows="3"
        maxlength="16384"
        spellcheck="false"
        placeholder="ssh-ed25519 AAAA…"
      ></textarea>
    </label>
    <label class="field"
      ><span>Или загрузите файл .pub</span><input type="file" accept=".pub" data-pub-file
    /></label>
    <small
      >На своём устройстве откройте файл <code>~/.ssh/id_ed25519.pub</code> или другой ключ с
      окончанием .pub. Файл без .pub оставьте у себя.</small
    >`;
}

export async function newKey(replacing) {
  const ctx = current();
  if (!ctx.owner || !ctx.info || !login(ctx.info)) return;
  if (!secure() || !ctx.info.key_management || ctx.config?.pending) {
    const c = ctx.config;
    const prepare =
      secure() &&
      !c?.pending &&
      c?.settings &&
      c.settings.publickey !== false &&
      c.timed_keys !== false &&
      !c.settings.managed_keys &&
      (c.editable || c.prepare_root);
    if (prepare) return editSsh('prepare');
    dialog(
      'Добавить SSH-ключ',
      html`<div class="col" data-key-setup>
        <b class="break">${ctx.user} · ${ctx.server}</b>
        ${
          !secure()
            ? html`<p>
                Откройте Arivo по HTTPS. Через защищённое соединение можно вставить свой публичный
                ключ или загрузить .pub.
              </p>`
            : c?.pending
              ? html`<p>Сначала подтвердите или отмените текущее изменение SSH.</p>`
              : c?.settings?.publickey === false
                ? html`<p>
                    Вход по ключу отключён в OpenSSH. Откройте «Настроить SSH» и разрешите вход по
                    ключу для сервера.
                  </p>`
                : c?.timed_keys === false
                  ? html`<p>
                      Нужен OpenSSH 9.1 или новее для срока действия временных ключей в UTC.
                      Обновите OpenSSH и проверьте настройки заново.
                    </p>`
                  : !permitted(ctx, 'ssh-admin')
                    ? html`<p>
                          Для добавления ключей нужен доступ к настройкам SSH на этом сервере.
                        </p>
                        ${accessNote(accessIssue('ssh-admin'), { open: true, refresh: false })}`
                    : html`<p class="break">
                          ${ctx.accessError || c?.reason || ctx.info.key_reason || ctx.error || 'Проверьте настройки OpenSSH на сервере.'}
                        </p>
                        <p>
                          Убедитесь, что у администратора есть активный вход по постоянному ключу.
                          Затем обновите проверку.
                        </p>
                        <div>${button('ssh-reload', 'Проверить снова', { symbol: 'rotate' })}</div>`
        }
        ${secure() && ctx.info.managed && permitted(ctx, 'ssh') && !c?.pending ? html`<div>${button('ssh-grant', 'Выдать временный ключ')}</div>` : ''}
      </div>`,
    );
    return;
  }
  const prior = replacing && ctx.info.keys.find((k) => k.id === replacing);
  if (replacing && !prior) throw Error('Список ключей изменился.');
  dialog(
    'Добавить SSH-ключ',
    html`<p role="status" id="load-ssh-keys">Проверяем сохранённые ключи…</p>`,
  );
  const anchor = $('#load-ssh-keys');
  let identities = [],
    issue = '';
  try {
    identities = await identityOptions(ctx.node, ctx.user, ctx.signal, prior?.id);
  } catch (e) {
    issue = e.message;
  }
  if (!open(ctx, anchor)) return;
  const options = [
    ['paste', 'Готовый ключ или .pub'],
    ['generate', 'Создать на устройстве'],
  ];
  if (identities.length) options.unshift(['profile', 'Профили и приглашения']);
  let generated;
  const el = step(
    ctx,
    prior ? 'Заменить ключ SSH' : 'Добавить SSH-ключ',
    html`
      ${prior ? html`<p>Прежний ключ «${prior.name}» останется активным, пока вы не проверите новый вход и не отзовёте его.</p>` : ''}
      <div class="ssh-key-meta">
        ${field('name', 'Название ключа в Arivo', prior?.name || '', { required: true, maxLength: 64, placeholder: 'Рабочий ноутбук' })}
        ${select('method', 'Способ', options, identities.some((v) => v.invited) ? 'profile' : 'paste')}
      </div>
      <div class="col" data-input-key></div>
      ${issue ? html`<small class="warn">Не удалось загрузить сохранённые ключи. ${issue}</small>` : ''}
      <div class="ssh-key-meta">
        ${select(
          'time',
          'Разрешить новые входы',
          [
            ['15', '15 минут'],
            ['60', '1 час'],
            ['120', '2 часа'],
            ['1440', 'Сутки'],
            ['date', 'До даты и времени'],
            ['permanent', 'Бессрочно'],
          ],
          '120',
        )}
        ${field('sources', 'Разрешённые IP или подсети', prior?.sources?.join(', ') || '', { placeholder: '192.0.2.1, 2001:db8::/64', maxLength: 1024 })}
      </div>
      <div data-expiry hidden>
        ${field('end', 'Дата и время на этом устройстве', '', { type: 'datetime-local' })}
      </div>
      <small
        >Пустое поле разрешает вход с любого адреса. Укажите до 16 адресов через запятую.</small
      >
      ${backupSelector(ctx)}
    `,
    'Проверить доступ',
    async (d, f) => {
      let input;
      if (d.method === 'profile') {
        const id = identities.find((v) => v.id === d.identity);
        if (!id) throw Error('Проверьте выбранный ключ.');
        input = { identity_id: id.id, identity_fingerprint: id.fingerprint };
      } else if (d.method === 'generate') {
        if (!generated || !d.saved)
          throw Error('Сначала скачайте закрытый ключ и подтвердите сохранение.');
        input = { key: generated };
      } else {
        try {
          input = { key: verifyKey(d.key) };
        } catch (e) {
          f.elements.key.value = '';
          throw e;
        }
      }
      await review(
        ctx,
        f,
        'ssh-key',
        {
          action: prior ? 'rotate' : 'grant',
          ...(prior ? { id: prior.id } : {}),
          user: ctx.user,
          name: d.name.trim(),
          recovery: d.recovery,
          expires: expiry(d),
          sources: d.sources
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean),
          ...input,
        },
        identities.find((v) => v.id === input.identity_id)?.login,
      );
    },
  );
  const source = el.querySelector('[data-input-key]');
  function draw() {
    const method = el.elements.method.value;
    paint(
      source,
      method === 'paste'
        ? inputKey()
        : method === 'profile'
          ? html` ${select(
                'identity',
                'Публичный ключ',
                identities.map((v) => [
                  v.id,
                  (v.invited ? 'Приглашение · ' : '') + v.login + ' · ' + v.name,
                ]),
              )}
              <small class="break" data-fingerprint></small>`
          : html` <small
                >Создавайте ключ на устройстве, с которого будете входить. Для коллеги используйте
                приглашение.</small
              >
              <small class="warn"
                >Файл не защищён паролем. Сохраните его в безопасном месте. Повторно скачать его
                нельзя.</small
              >
              ${button('ssh-save-generated', 'Создать и скачать закрытый ключ')}
              <small data-saved class="break" role="status"></small>
              ${yes('saved', 'Закрытый ключ сохранён на моём устройстве')}`,
    );
    if (method === 'profile') {
      const sync = () => {
        const item = identities.find((v) => v.id === el.elements.identity.value);
        source.querySelector('[data-fingerprint]').textContent = item?.fingerprint || '';
        if (!el.elements.name.value && item) el.elements.name.value = item.name;
      };
      el.elements.identity.onchange = sync;
      sync();
    }
    if (method === 'generate') {
      const b = source.querySelector('button');
      if (generated) {
        b.disabled = true;
        source.querySelector('[data-saved]').textContent = generated;
      }
      b.onclick = async () => {
        b.disabled = true;
        const feedback = source.querySelector('[data-saved]');
        try {
          const pair = await generateKeyPair('Arivo ' + ctx.user);
          if (!open(ctx, el) || !b.isConnected) return;
          downloadKey(pair.privateKey, ctx.user + '-arivo-ed25519');
          generated = pair.publicKey;
          feedback.textContent = 'Сохраните файл. Публичный ключ · ' + generated;
        } catch (e) {
          b.disabled = false;
          feedback.textContent = e.message;
        }
      };
    }
    const upload = source.querySelector('[data-pub-file]');
    if (upload)
      upload.onchange = async () => {
        const file = upload.files[0];
        if (!file) return;
        const area = el.elements.key;
        area.value = '';
        try {
          if (file.size > 16384 || !file.name.toLowerCase().endsWith('.pub'))
            throw Error('Выберите файл .pub до 16 КиБ.');
          const key = verifyKey(await file.text());
          if (open(ctx, el) && area.isConnected && upload.files[0] === file) area.value = key;
        } catch (e) {
          upload.value = '';
          el.querySelector('[role=alert]').textContent = e.message;
        }
      };
  }
  el.elements.method.onchange = draw;
  draw();
  el.elements.time.onchange = () => {
    const date = el.elements.time.value === 'date';
    el.querySelector('[data-expiry]').hidden = !date;
    el.elements.end.required = date;
  };
}
on('ssh-new-key', () => newKey());
on('ssh-replace', (id) => newKey(id));
on('ssh-key-revoke', (id) => {
  requireHttps();
  const ctx = current();
  const key = ctx.info.keys.find((k) => k.id === id);
  if (!key) throw Error('Ключ уже удалён. Обновите список.');
  step(
    ctx,
    'Отозвать ключ «' + key.name + '»',
    html`
      <code class="break">${key.fingerprint}</code>
      <p>Новые подключения по этому ключу станут недоступны. Открытые сеансы продолжат работу.</p>
      ${backupSelector(ctx)}
    `,
    'Проверить отзыв',
    (d, f) =>
      review(ctx, f, 'ssh-key', { action: 'revoke', id, user: ctx.user, recovery: d.recovery }),
  );
});
on('ssh-session-end', (id) => {
  const ctx = current();
  requireHttps();
  const session = ctx.info.ssh_sessions.find((s) => s.session === id);
  if (!session?.terminable) throw Error('Обновите список подключений.');
  step(
    ctx,
    'Завершить подключение',
    html` <p>
        Прервётся работа в терминале ${session.tty} с адреса ${session.remote}. Несохранённые данные
        могут быть потеряны. Другие подключения останутся открытыми.
      </p>
      ${backupSelector(ctx)}`,
    'Проверить сеанс',
    (d, f) =>
      review(ctx, f, 'ssh-session', {
        session: id,
        identity: session.identity,
        user: ctx.user,
        recovery: d.recovery,
      }),
  );
});

async function review(ctx, f, prefix, request, holder) {
  requireHttps();
  const plan = await call(prefix + '-plan', request, ctx.signal, ctx.node);
  if (!open(ctx, f)) return;
  const end = prefix === 'ssh-session',
    revoke = request.action === 'revoke';
  if (
    !plan.plan ||
    plan.user !== ctx.user ||
    plan.recovery !== request.recovery ||
    (request.identity_fingerprint && plan.fingerprint !== request.identity_fingerprint) ||
    (end ? plan.identity !== request.identity : plan.action !== request.action)
  )
    throw Error('Ответ не соответствует выбранному действию. Обновите страницу.');
  const label = end
    ? 'Завершить сеанс'
    : revoke
      ? 'Отозвать ключ'
      : request.action === 'rotate'
        ? 'Добавить замену'
        : 'Выдать доступ';
  step(
    ctx,
    label,
    html`
      ${facts(
        end
          ? [
              ['Откуда', plan.remote],
              ['Терминал', plan.tty],
              ['Начало', plan.started ? stamp(plan.started) : 'Начало неизвестно'],
            ]
          : [
              ...(holder
                ? [
                    ['Получатель', holder],
                    ['Пользователь Linux', ctx.user],
                  ]
                : []),
              ['Ключ', plan.name],
              ['Отпечаток', plan.fingerprint],
              ['Срок', until(plan.expires)],
              ['Адреса', restrictions(plan.sources)],
            ],
      )}
      ${!end && !revoke ? html`<p>Ключ даёт права пользователя ${ctx.user}. Срок ограничивает только новые входы с этим ключом.</p>` : ''}
      ${verified(plan.recovery)}
      ${plan.permanent && !revoke ? yes('forever', 'Разрешаю бессрочный доступ до явного отзыва') : ''}
    `,
    label,
    async (d, el, status) => {
      if (!d.verified || (plan.permanent && !revoke && !d.forever))
        throw Error('Подтвердите условия доступа.');
      status.textContent = 'Применяем и проверяем результат…';
      let result;
      try {
        result = await mutate(
          prefix + '-apply',
          {
            ...request,
            plan: plan.plan,
            prepared: plan.prepared,
            confirm: true,
            verified_access: true,
            ...(d.forever ? { confirm_permanent: true } : {}),
          },
          ctx.node,
        );
        if (!result.applied) throw Error('Результат не подтверждён.');
      } catch (e) {
        if (!open(ctx, el)) return;
        dialog(
          'Проверьте результат',
          html`<div class="col">
            <b class="break">${ctx.user} · ${ctx.server}</b>
            <p role="alert" class="break">${e.message}</p>
            <p>
              ${end ? 'Обновите список подключений.' : 'Проверьте ключи пользователя. Для ключа из профиля или приглашения откройте «Выданные ключи» и сверьте ответ с сервером.'}
              Повторная команда не отправлена.
            </p>
            <div class="actions">
              ${!end ? button('ssh-assignments', 'Выданные ключи') : ''}
              ${button('ssh-reload', 'Обновить состояние')}
            </div>
          </div>`,
        );
        return;
      }
      if (!open(ctx, el)) return;
      if (revoke || end) {
        close();
        toast(end ? 'Сеанс завершён' : 'Ключ отозван');
        refresh();
        return;
      }
      dialog(
        'Ключ добавлен',
        html`<div class="col">
          <p>${ctx.user} · ${ctx.server}</p>
          ${connection(ctx)}<small
            >Проверьте адрес и укажите путь к своему закрытому ключу в SSH-клиенте.</small
          >
          ${request.action === 'rotate' ? html`<p>После проверки входа отзовите старый ключ отдельно.</p>` : ''}
          ${button('close', 'Готово', { kind: 'primary' })}
        </div>`,
      );
      $('#modal').addEventListener(
        'close',
        () => {
          if (active(ctx)) refresh();
        },
        { once: true },
      );
    },
  );
}

on('ssh-password', async () => {
  const ctx = current();
  requireHttps();
  dialog(
    'Пароль Linux',
    html`<p id="pw-review" role="status">Проверяем права и состояние записи…</p>`,
  );
  const marker = $('#pw-review');
  try {
    const plan = await call('ssh-password-plan', { user: ctx.user }, ctx.signal, ctx.node);
    if (!open(ctx, marker)) return;
    if (plan.user !== ctx.user || !plan.plan) throw Error('Сверьте пользователя Linux.');
    const label = plan.changing ? 'Сменить пароль' : 'Задать пароль';
    step(
      ctx,
      label + ' Linux',
      html`
        <p>
          Пароль меняется в Linux и может использоваться другими системными службами. Правила входа
          в SSH останутся прежними.
        </p>
        ${!plan.login ? html`<small class="warn">У пользователя нет оболочки для входа.</small>` : ''}
        ${field('password', 'Новый пароль', '', { type: 'password', maxLength: 128, required: true, autocomplete: 'new-password' })}
        <small
          >От 15 до 128 символов, без двоеточия и переносов строки. Старый пароль восстановить
          нельзя.</small
        >
        ${field('repeat', 'Повторите пароль', '', { type: 'password', maxLength: 128, required: true, autocomplete: 'new-password' })}
        ${field('who', 'Для подтверждения введите ' + ctx.user, '', { required: true })}
      `,
      label,
      async (d, el) => {
        if (d.password !== d.repeat) throw Error('Пароли не совпадают.');
        if (d.who !== ctx.user) throw Error('Сверьте логин пользователя.');
        if ([...d.password].length < 15 || /[:\r\n]/.test(d.password))
          throw Error('Проверьте длину и символы пароля.');
        const body = {
          user: ctx.user,
          confirm_user: d.who,
          plan: plan.plan,
          prepared: plan.prepared,
          confirm: true,
          password: d.password,
        };
        el.elements.password.value = '';
        el.elements.repeat.value = '';
        const answer = await mutate('ssh-password-apply', body, ctx.node);
        if (!open(ctx, el)) return;
        if (!answer.applied)
          throw Error('Linux не подтвердил изменение. Проверьте состояние пользователя.');
        close();
        toast('Пароль изменён. Правила SSH остались прежними.');
        refresh();
      },
    );
  } catch (e) {
    if (open(ctx, marker)) marker.textContent = e.message;
  }
});
