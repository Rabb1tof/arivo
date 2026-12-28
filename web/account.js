import {
  $,
  html,
  help,
  form,
  field,
  on,
  onForm,
  button,
  card,
  dialog,
  close,
  toast,
  facts,
  icon,
  stamp,
} from './components.js';
import { state, auth, refresh } from './client.js';
import { credential, otpField } from './auth.js';
import { teamEntry, memberSettings } from './delegation.js';
import { serverAccess } from './server-access.js';
import { profileButton } from './ssh-identity.js';

const titles = {
  password: 'Изменить пароль',
  'totp-on': 'Включить 2FA',
  'totp-off': 'Отключить 2FA',
  'key-add': 'Добавить ключ доступа',
  'key-remove': 'Удалить ключ доступа',
};
const methods = new WeakMap();
const action = (intent, title, opts = {}) => button('manage-login', title, { id: intent, ...opts });

export async function accountSettings() {
  if (state.member) return memberSettings();
  const info = await auth('account');
  const canUseKey = info.passkey && !!window.PublicKeyCredential;
  const password = info.password ? 'Изменить пароль' : 'Задать пароль';
  const passwordSection = html`<div class="auth-row">
    <div class="grow">
      <strong>${icon('lock', 17)} Пароль</strong
      ><small>${info.password ? 'Вход по логину и паролю' : 'Вход по паролю не настроен'}</small>
    </div>
    ${action('password', password)}
  </div>`;
  const factorSection = html`<div class="auth-row">
    <div class="grow">
      <strong
        >${icon('security', 17)} Двухфакторная аутентификация
        ${help('Для второго фактора сначала задайте пароль. После его ввода потребуется код из приложения-аутентификатора.', 'Вход с 2FA')}
      </strong>
      <small>${!info.password ? 'Требуется пароль' : info.totp ? 'Включена' : 'Выключена'}</small>
    </div>
    ${action(info.totp ? 'totp-off' : 'totp-on', info.totp ? 'Отключить 2FA' : 'Включить 2FA', { disabled: !info.password, kind: info.totp ? '' : 'primary' })}
  </div>`;
  const keys = info.keys.map((k) => {
    const locked = !info.password && !info.keys.some((other) => other.id !== k.id && other.here);
    return html`<div class="auth-row">
      <div class="grow break">
        <strong>${k.name}</strong>
        <small
          >${k.origin}${k.here ? ' · Текущий адрес' : ''}${k.created ? ' · ' + stamp(k.created) : ''}</small
        >
        ${locked ? html`<div class="row"><small>Удаление недоступно</small>${help('Перед удалением добавьте другой способ входа для этого адреса.', 'Почему удаление недоступно')}</div>` : ''}
      </div>
      ${button('remove-key', 'Удалить', { id: k.id, kind: 'danger', disabled: locked })}
    </div>`;
  });
  return {
    view: html`<div class="account-settings">
      <div class="col">
        ${card(
          'Вход в панель',
          html`<div>${passwordSection}${factorSection}</div>`,
          '',
          'После изменения защиты другие сеансы завершатся. Эта вкладка останется открытой.',
        )}
        ${card(
          'Ключи доступа · ' + info.keys.length,
          html`<div class="col">
            ${
              !canUseKey
                ? html`<div class="auth-hint">
                    ${info.passkey ? 'Браузер не поддерживает ключи доступа.' : 'Для добавления ключа откройте домен панели по HTTPS или localhost. На IP доступны пароль и 2FA.'}
                    ${!info.passkey ? button('go', 'Адреса панели', { id: 'addresses', symbol: 'domains' }) : ''}
                  </div>`
                : ''
            }
            ${keys.length ? html`<div>${keys}</div>` : ''}
            ${canUseKey ? html`<div class="actions">${button('add-key', 'Добавить ключ', { symbol: 'plus', disabled: keys.length >= 10 })}</div>` : ''}
          </div>`,
          '',
          'Ключ доступа позволяет войти по отпечатку, лицу или PIN устройства. Каждый ключ привязан к адресу панели.',
        )}
      </div>
      <div class="col">
        ${teamEntry()}
        ${state.serverTools ? card('Публичные ключи SSH', html`<div class="col"><small>Сохраните ключ один раз. Владелец отдельно подтверждает доступ к каждому серверу.</small>${profileButton()}</div>`) : ''}
        ${state.nodes.some((n) => n.control && n.snapshot?.privileges) ? card('Разрешения на серверах', html`<div class="col">${state.nodes.filter((n) => n.control && n.snapshot?.privileges).map((n) => html`<div><b class="break">${n.name || n.snapshot?.host?.name || n.id}</b>${serverAccess(n)}</div>`)}</div>`) : ''}
        ${
          !state.member
            ? html`<div class="card pad spread wrap">
                <div>
                  <h2>Подключения к Git</h2>
                  <small>GitHub, личные серверы и ключи репозиториев</small>
                </div>
                ${button('source-profiles', 'Настроить Git', { symbol: 'branch' })}
              </div>`
            : ''
        }
        ${card(
          'Владелец',
          html`${facts([
              ['Логин', state.owner],
              ['Текущий адрес', location.origin],
            ])}
            <div class="actions">
              ${button('go', 'Журнал входов', { id: 'security', symbol: 'list' })}${button('sign-out', 'Завершить все сеансы панели', { id: 'all', kind: 'danger' })}
            </div>`,
        )}
        ${card(
          'Восстановление',
          html`<code class="break auth-code">sudo arivo setup-code --recover</code
            ><small>После завершения восстановления прежние способы входа будут заменены.</small>`,
          '',
          'Если доступа больше нет, выполните команду через SSH на сервере панели.',
        )}
      </div>
    </div>`,
  };
}

async function begin(intent, key_id) {
  const info = await auth('account');
  if (state.route !== 'settings') return;
  const item = key_id ? info.keys.find((k) => k.id === key_id) : null;
  if (key_id && !item) throw Error('Ключ уже удалён. Обновите список.');
  const ctx = {
    intent,
    key_id,
    title: intent === 'password' && !info.password ? 'Задать пароль' : titles[intent],
    item,
  };
  if (intent === 'key-add' && info.pair) {
    await authorize(ctx, { handoff: true });
    return;
  }
  const canVerify = window.PublicKeyCredential && info.keys.some((k) => k.here && k.id !== key_id);
  if (!canVerify && !info.password)
    throw Error(
      'Подтвердите доступ на адресе с действующим ключом или войдите по новому коду перехода.',
    );
  const password = field('password', 'Текущий пароль', '', {
    type: 'password',
    required: true,
    autocomplete: 'current-password',
    maxLength: 256,
    hint: info.totp ? 'Если вы только что вошли, дождитесь следующего кода из приложения.' : '',
  });
  dialog(
    ctx.title,
    form(
      'confirm-owner',
      html`
        <p>
          Подтвердите, что это
          вы.${item ? ' Выбран ключ «' + item.name + '» для ' + item.origin + '.' : ''}
        </p>
        ${canVerify ? html`<div class="actions">${button('confirm-key', 'Подтвердить ключом доступа', { symbol: 'lock', kind: 'primary' })}</div>` : ''}
        ${info.password ? html`${password}${info.totp ? otpField() : ''}` : ''}
      `,
      info.password ? 'Продолжить' : '',
    ),
  );
  methods.set($('#modal [data-form=confirm-owner]'), ctx);
}
on('manage-login', (intent) => begin(intent));
on('add-key', () => begin('key-add'));
on('remove-key', (id) => begin('key-remove', id));
on('confirm-key', async (_, el) => {
  const ctx = methods.get(el.form);
  const proof = await auth('account-challenge', { intent: ctx.intent, key_id: ctx.key_id });
  const key = await credential(proof.options, false);
  if (el.isConnected) await authorize(ctx, { ticket: proof.ticket, credential: key }, el.form);
});
onForm('confirm-owner', async (data, f) => authorize(methods.get(f), data, f));

async function authorize(ctx, proof, previous) {
  const { intent, key_id, title, item } = ctx;
  const step = await auth('account-verify', { intent, key_id, ...proof });
  if ((previous && !previous.isConnected) || state.route !== 'settings') return;
  let fields, save;
  if (intent === 'password') {
    const attrs = {
      type: 'password',
      autocomplete: 'new-password',
      required: true,
      maxLength: 256,
    };
    fields = html`${field('new_password', 'Новый пароль', '', { ...attrs, hint: 'От 12 до 256 байт. Используйте длинный уникальный пароль.' })}${field('repeat', 'Повторите пароль', '', attrs)}`;
    save = 'Сохранить пароль';
  } else if (intent === 'totp-on') {
    fields = html`<div class="row">
        <strong>QR-код для 2FA</strong>
        ${help('Отсканируйте QR-код в приложении-аутентификаторе и введите полученный код.', 'Подключение 2FA')}
      </div>
      <img
        class="factor-qr"
        width="196"
        height="196"
        alt="QR-код для подключения 2FA"
        src="data:image/svg+xml;base64,${step.qr}"
      />
      <details>
        <summary>Ввести ключ вручную</summary>
        <code class="break auth-code" data-factor-key>${step.secret}</code>
      </details>
      ${otpField()}<small>Не передавайте ключ или QR-код другим людям.</small>`;
    save = 'Включить 2FA';
  } else if (intent === 'key-add') {
    fields = field('label', 'Название устройства', '', {
      placeholder: 'Например, ноутбук',
      maxLength: 48,
      hint: 'Браузер запросит подтверждение для ' + location.hostname + '.',
    });
    save = 'Создать ключ';
  } else {
    fields = html`<p>
      ${item ? 'Удалить «' + item.name + '» для ' + item.origin + '? Этот ключ перестанет открывать панель.' : 'После отключения второго фактора для входа будет достаточно логина и пароля.'}
    </p>`;
    save = item ? 'Удалить ключ' : 'Отключить 2FA';
  }
  dialog(title, form('save-method', fields, save), 'Подтверждение действует 5 минут.');
  methods.set($('#modal [data-form=save-method]'), {
    intent,
    key_id,
    ticket: step.ticket,
    options: step.options,
  });
}
onForm('save-method', async (data, f) => {
  const { intent, key_id, ticket, options } = methods.get(f);
  if (intent === 'password' && data.new_password !== data.repeat)
    throw Error('Пароли не совпадают');
  if (intent === 'key-add') data.credential = await credential(options, true);
  if (!f.isConnected) return;
  const result = await auth('account-save', { ...data, ticket, key_id, confirm: true });
  if (!f.isConnected) return;
  close();
  toast(result.message);
  refresh();
});
