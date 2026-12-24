import {
  $,
  html,
  paint,
  form,
  field,
  on,
  onForm,
  button,
  icon,
  help,
  toast,
} from './components.js';
import { auth, setSession } from './client.js';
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
async function credential({ publicKey }, create) {
  if (!window.PublicKeyCredential)
    throw Error('Для ключа доступа откройте Arivo через HTTPS или localhost.');
  publicKey.challenge = toBuffer(publicKey.challenge);
  if (publicKey.user) publicKey.user.id = toBuffer(publicKey.user.id);
  for (const entry of publicKey.allowCredentials || publicKey.excludeCredentials || [])
    entry.id = toBuffer(entry.id);
  const c = await navigator.credentials[create ? 'create' : 'get']({ publicKey });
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
  const steps = ['Владелец', 'Защита входа'];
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
          ${help(step ? 'Код активации действует 10 минут. Получить новый можно на сервере командой arivo setup-code.' : 'Для восстановления доступа используйте локальную команду arivo setup-code --recover на сервере.')}
        </div>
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
const otpField = () =>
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
          ${field('code', 'Одноразовый код из SSH', '', { type: 'password', required: true, maxLength: 128, autocomplete: 'off' })}
          <div class="row soft">${icon('lock', 15)} Код действует 10 минут</div>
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
        ${status.password ? form('login', html`${loginField()}${passwordField(false)}${otpField()}`, 'Войти') : ''}
        ${status.activation ? button('recover', 'Восстановить вход по коду из SSH') : ''}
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
  document.title = 'Вход · Arivo';
  setup = null;
  try {
    status = await auth('status');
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
  setSession(data);
  document.body.classList.remove('first-run');
  $('#view').replaceChildren();
  window.dispatchEvent(new Event('signed-in'));
}
on('retry-auth', showLogin);
on('recover', showCode);
onForm('begin', async (data) => {
  setup = await auth('begin', data);
  paint(
    '#view',
    frame(
      'Защита входа',
      html`
        ${setup.options && window.PublicKeyCredential ? button('activate-key', 'Настроить ключ доступа', { symbol: 'lock', kind: 'primary' }) : ''}
        <details class="enroll" ${!setup.options || !window.PublicKeyCredential ? 'open' : ''}>
          <summary>Пароль и второй фактор</summary>
          ${form(
            'activate',
            html`
              <div class="row wrap g16">
                <img
                  alt="QR-код для приложения-аутентификатора"
                  src="data:image/svg+xml;base64,${setup.qr}"
                  width="164"
                  height="164"
                />
                <div class="grow">
                  <p>Отсканируйте код в приложении-аутентификаторе.</p>
                  <details class="mt">
                    <summary>Ввести ключ вручную</summary>
                    <code class="break">${setup.secret}</code>
                  </details>
                </div>
              </div>
              ${passwordField(true)}${otpField()}
            `,
            'Открыть панель',
          )}
        </details>
      `,
      2,
    ),
  );
});
onForm('activate', async (data) =>
  finish(await auth('activate', { ...data, ticket: setup.ticket })),
);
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
on('add-key', async () => {
  const step = await auth('key-add-start');
  await auth('key-add-finish', { credential: await credential(step.options, true) });
  toast('Ключ доступа добавлен');
});
onForm('handoff', async (data) => finish(await auth('handoff', data)));
