import { $, html, paint, form, field, on, onForm, button, icon, help } from './components.js';
import { auth, setSession, signedIn, clearSession, startupRead } from './client.js';
let setup, status;

function toBuffer(s) {
  const base = s.replaceAll('-', '+').replaceAll('_', '/');
  return Uint8Array.from(atob(base), (c) => c.charCodeAt(0));
}
function b64(buffer) {
  return btoa(String.fromCharCode(...new Uint8Array(buffer)))
    .replaceAll('/', '_')
    .replaceAll('+', '-')
    .replace(/=+$/g, '');
}
export async function credential(options, create) {
  // Binary conversion must not mutate the challenge kept for a second attempt.
  const publicKey = structuredClone(options.publicKey);
  if (!window.PublicKeyCredential)
    throw Error('Для ключа доступа откройте Arivo через HTTPS или localhost.');
  publicKey.challenge = toBuffer(publicKey.challenge);
  if (publicKey.user) publicKey.user.id = toBuffer(publicKey.user.id);
  for (const entry of publicKey.allowCredentials || publicKey.excludeCredentials || [])
    entry.id = toBuffer(entry.id);
  let c;
  try {
    c = await navigator.credentials[create ? 'create' : 'get']({ publicKey });
  } catch (e) {
    if (e.name === 'NotAllowedError' || e.name === 'AbortError')
      throw Error('Вход с ключом отменён. Можно повторить попытку.');
    throw e;
  }
  if (!c) throw Error('Вход отменён');
  const response = {};
  for (const k of [
    'clientDataJSON',
    'attestationObject',
    'authenticatorData',
    'signature',
    'userHandle',
  ]) {
    if (c.response[k]) response[k] = b64(c.response[k]);
  }
  if (create) response.transports = c.response.getTransports?.() || [];
  return {
    id: c.id,
    rawId: b64(c.rawId),
    type: c.type,
    response,
    extensions: c.getClientExtensionResults(),
  };
}
function frame(title, body, step = 0) {
  const steps = ['Владелец', 'Способ входа'];
  return html`<section class="fr-box ${step ? '' : 'sign-in'}">
    <div class="fr-cover">
      <div class="fr-word"><img alt="" width="42" height="42" src="/panel.svg" /><b>Arivo</b></div>
    </div>
    <div class="${step ? 'fr-work' : ''}">
      ${
        step
          ? html`<div class="fr-track">
              <h2>Первый вход</h2>
              <ol>
                ${steps.map((s, i) => html`<li ${i + 1 === step ? html`aria-current="step"` : ''} class="${i + 1 < step ? 'fr-ok' : ''}"><span>${i + 1 < step ? icon('check', 16) : i + 1}</span>${s}</li>`)}
              </ol>
            </div>`
          : ''
      }
      <div id="firstRunForm">
        <div class="fr-heading">
          <h1>${title}</h1>
          ${help(step ? 'Код активации действует 10 минут. Новый код выдаёт sudo arivo setup-code на сервере. Для восстановления используйте sudo arivo setup-code --recover. Способ входа вы выберете на следующем шаге.' : 'Для восстановления доступа используйте локальную команду arivo setup-code --recover на сервере.')}
        </div>
        ${location.protocol === 'http:' && !['localhost', '127.0.0.1', '[::1]'].includes(location.hostname) ? html`<p class="auth-hint gold" role="alert">Вход по HTTP. Пароль, код и сеанс передаются без шифрования. В недоверенной сети подключитесь через SSH.</p>` : ''}
        ${body}
      </div>
    </div>
  </section>`;
}
const passwordField = (create) =>
  field('password', 'Пароль', '', {
    type: 'password',
    required: true,
    autocomplete: create ? 'new-password' : 'current-password',
    maxLength: 256,
    placeholder: create ? 'Не менее 12 символов' : '',
  });
export const otpField = () =>
  html`<label class="field"
    >Код из приложения-аутентификатора<input
      name="otp"
      required
      inputmode="numeric"
      pattern="[0-9]{6}"
      maxlength="6"
      autocomplete="one-time-code"
      placeholder="000000"
  /></label>`;
const loginField = () =>
  field('name', 'Логин', 'admin', { required: true, maxLength: 64, autocomplete: 'username' });
function showCode() {
  paint(
    '#view',
    frame(
      status.registered ? 'Восстановление доступа' : 'Создать владельца',
      form(
        'begin',
        html`
          ${loginField()}
          ${location.hostname === '127.0.0.1' ? html`<small>Для входа с ключом доступа откройте <a href="http://localhost:${location.port}/">localhost:${location.port}</a> до ввода кода.</small>` : ''}
          ${field('code', 'Одноразовый код из SSH', '', { type: 'password', required: true, maxLength: 128, autocomplete: 'one-time-code' })}
          <div class="row soft">
            ${icon('lock', 15)} Введите последний код. Он действует 10 минут.
          </div>
        `,
        'Продолжить',
      ),
      1,
    ),
  );
}
function chooseLogin() {
  paint(
    '#view',
    frame(
      'Вход в панель',
      html`
        ${status.handoff ? form('handoff', field('code', 'Код перехода на новый адрес', '', { type: 'password', required: true }), 'Подтвердить вход') : ''}
        ${status.has_key ? button('passkey-login', 'Войти с ключом доступа', { symbol: 'lock', kind: 'primary' }) : ''}
        ${status.password ? form('login', html`${loginField()}${passwordField(false)}${status.totp ? otpField() : ''}`, 'Войти') : ''}
        ${
          status.access_version
            ? html`<div class="actions">
                ${button('member-login', 'Войти как участник')}
                ${button('join-team', 'У меня есть приглашение')}
              </div>`
            : ''
        }
        ${
          status.activation
            ? button('recover', 'Восстановить вход по коду из SSH')
            : html`<details class="lost-key">
                <summary>Потеряли ключ доступа или пароль?</summary>
                <p>
                  На сервере выполните <code>sudo arivo setup-code --recover</code>. Обновите
                  страницу и выберите восстановление по коду из SSH. Завершение настройки заменит
                  старые способы входа.
                </p>
              </details>`
        }
        ${!status.handoff && !status.has_key && !status.password && !status.activation ? html`<p>Для этого адреса нет ключа. Откройте прежний адрес или запросите код восстановления через SSH.</p>` : ''}
      `,
    ),
  );
}
export async function showLogin() {
  document.body.className = 'first-run slim';
  $('#side').replaceChildren();
  $('#head').replaceChildren();
  $('#modal').close();
  $('#modal').replaceChildren();
  $('#view').replaceChildren();
  $('#view').removeAttribute('aria-busy');
  document.title = 'Вход · Arivo';
  setup = null;
  try {
    status = await startupRead('auth/status');
    if (signedIn() && status.session) return finish(status.session);
    if (signedIn()) clearSession(false);
    if (status.registered) chooseLogin();
    else if (status.activation) showCode();
    else
      paint(
        '#view',
        frame(
          'Нужен код активации',
          html`<p>
              На сервере выполните <code>arivo setup-code</code>, затем обновите эту страницу.
            </p>
            ${button('retry-auth', 'Обновить', { symbol: 'rotate' })}`,
        ),
      );
  } catch (e) {
    paint(
      '#view',
      frame(
        'Панель недоступна',
        html`<p>${e.message}</p>
          ${button('retry-auth', 'Повторить')}`,
      ),
    );
  }
}
function finish(data) {
  setup = null;
  setSession({ ...data, access_version: status.access_version, server_tools: status.server_tools });
  document.body.classList.remove('first-run');
  $('#view').replaceChildren();
  window.dispatchEvent(new Event('signed-in'));
}
on('retry-auth', showLogin);
on('recover', showCode);
function memberLogin(join) {
  paint(
    '#view',
    frame(
      join ? 'Принять приглашение' : 'Вход участника',
      html`
        ${form(
          'member-signin',
          html`
            ${field('name', 'Логин', '', { required: true, autocomplete: 'username' })}
            ${join ? field('code', 'Код приглашения', '', { type: 'password', required: true, autocomplete: 'one-time-code' }) : ''}
            ${passwordField(join)}
            ${join ? field('repeat', 'Повторите пароль', '', { type: 'password', required: true, autocomplete: 'new-password' }) : ''}
          `,
          join ? 'Создать пароль и войти' : 'Войти',
          join ? 'join' : 'member-login',
        )}
        ${button('back-login', 'Назад')}
      `,
    ),
  );
  $('#view [name=name]').focus();
}
on('member-login', () => memberLogin(false));
on('join-team', () => memberLogin(true));
on('back-login', chooseLogin);
onForm('member-signin', async (data, _, kind) => {
  if (kind === 'join' && data.password !== data.repeat) throw Error('Пароли не совпадают');
  finish(await auth(kind, { name: data.name.trim(), password: data.password, code: data.code }));
});
function methods() {
  const passkeyReady = !!(setup.options && window.PublicKeyCredential);
  const option = (action, id, symbol, title, description, disabled = false) =>
    html`<button
      type="button"
      class="login-choice"
      ${disabled ? 'disabled' : ''}
      data-action="${action}"
      data-id="${id}"
    >
      <span class="login-symbol">${icon(symbol, 21)}</span>
      <span class="grow"><b>${title}</b><small>${description}</small></span>
      <svg
        aria-hidden="true"
        width="17"
        height="17"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.7"
      >
        <path d="m9 6 6 6-6 6" />
      </svg>
    </button>`;
  paint(
    '#view',
    frame(
      'Выберите способ входа',
      html`<div class="login-choices">
        ${option('activate-key', 'passkey', 'lock', 'Ключ доступа · Passkey', passkeyReady ? 'Отпечаток, распознавание лица или PIN устройства' : setup.options ? 'Ваш браузер не поддерживает ключи доступа.' : 'Доступен на localhost или HTTPS-домене. На IP выберите пароль.', !passkeyReady)}
        ${option('enroll-mode', 'totp', 'clock', 'Пароль и 2FA', 'Пароль и одноразовый код из приложения')}
        ${option('enroll-mode', 'password', 'terminal', 'Только пароль', 'Вход по логину и паролю без второго фактора')}
      </div>`,
      2,
    ),
  );
}
on('auth-methods', methods);
onForm('begin', async (data) => {
  setup = await auth('begin', data);
  methods();
});
on('enroll-mode', (method) => {
  const second = method === 'totp';
  paint(
    '#view',
    frame(
      second ? 'Пароль и 2FA' : 'Только пароль',
      html`
        ${form(
          'activate',
          html`
            ${
              second
                ? html`<div class="row wrap g16">
                    <img
                      alt="QR-код для приложения-аутентификатора"
                      src="data:image/svg+xml;base64,${setup.qr}"
                      width="152"
                      height="152"
                    />
                    <div class="grow">
                      <p>Отсканируйте QR-код в приложении-аутентификаторе.</p>
                      <details class="enroll mt">
                        <summary>Ввести ключ вручную</summary>
                        <code class="break">${setup.secret}</code>
                      </details>
                    </div>
                  </div>`
                : html`<p class="soft">Второй фактор отключён.</p>`
            }
            ${passwordField(true)}
            ${second ? otpField() : field('repeat', 'Повторите пароль', '', { type: 'password', required: true, autocomplete: 'new-password', maxLength: 256 })}
          `,
          'Открыть панель',
          method,
        )}
        <div>${button('auth-methods', 'Другой способ входа', { kind: 'ghost' })}</div>
      `,
      2,
    ),
  );
});
onForm('activate', async (data, _, method) => {
  if (method === 'password' && data.repeat !== data.password) throw Error('Пароли не совпадают');
  const payload = { method, password: data.password, ticket: setup.ticket };
  if (method === 'totp') payload.otp = data.otp;
  finish(await auth('activate', payload));
});
onForm('login', async (data) => finish(await auth('login', data)));
on('activate-key', async () => {
  const key = await credential(setup.options, true);
  finish(await auth('activate', { ticket: setup.ticket, credential: key }));
});
on('passkey-login', async () => {
  const step = await auth('key-start');
  finish(
    await auth('key-login', {
      ticket: step.ticket,
      credential: await credential(step.options, false),
    }),
  );
});
onForm('handoff', async (data) => finish(await auth('handoff', data)));
