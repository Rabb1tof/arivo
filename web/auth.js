import { $, html, paint, form, field, on, onForm, button, icon, help } from './components.js';
import { auth, setSession, signedIn, clearSession, startupRead } from './client.js';
import { languagePicker, accountLanguage } from './language-picker.js';
import { phrase, setText, MessageError, errorText } from './language.js';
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
  if (!window.PublicKeyCredential) throw new MessageError(phrase('auth.passkey_secure'));
  publicKey.challenge = toBuffer(publicKey.challenge);
  if (publicKey.user) publicKey.user.id = toBuffer(publicKey.user.id);
  for (const entry of publicKey.allowCredentials || publicKey.excludeCredentials || [])
    entry.id = toBuffer(entry.id);
  let c;
  try {
    c = await navigator.credentials[create ? 'create' : 'get']({ publicKey });
  } catch (e) {
    if (e.name === 'NotAllowedError' || e.name === 'AbortError')
      throw new MessageError(phrase('auth.passkey_cancelled'));
    throw e;
  }
  if (!c) throw new MessageError(phrase('auth.cancelled'));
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
  const steps = [phrase('auth.owner'), phrase('auth.method')];
  return html`<section class="fr-box ${step ? '' : 'sign-in'}">
    <div class="fr-cover">
      <div class="fr-word"><img alt="" width="42" height="42" src="/panel.svg" /><b>Arivo</b></div>
      ${languagePicker('login')}
    </div>
    <div class="${step ? 'fr-work' : ''}">
      ${
        step
          ? html`<div class="fr-track">
              <h2>${phrase('auth.first')}</h2>
              <ol>
                ${steps.map((s, i) => html`<li ${i + 1 === step ? html`aria-current="step"` : ''} class="${i + 1 < step ? 'fr-ok' : ''}"><span>${i + 1 < step ? icon('check', 16) : i + 1}</span>${s}</li>`)}
              </ol>
            </div>`
          : ''
      }
      <div id="firstRunForm">
        <div class="fr-heading">
          <h1>${title}</h1>
          ${help(step ? phrase('auth.setup_help') : phrase('auth.login_help'))}
        </div>
        ${location.protocol === 'http:' && !['localhost', '127.0.0.1', '[::1]'].includes(location.hostname) ? html`<p class="auth-hint gold" role="alert">${phrase('auth.http_warning')}</p>` : ''}
        ${body}
      </div>
    </div>
  </section>`;
}
const passwordField = (create) =>
  field('password', phrase('auth.password'), '', {
    type: 'password',
    required: true,
    autocomplete: create ? 'new-password' : 'current-password',
    maxLength: 256,
    placeholder: create ? phrase('auth.password_length') : '',
  });
export const otpField = () =>
  html`<label class="field"
    >${phrase('auth.otp')}<input
      name="otp"
      required
      inputmode="numeric"
      pattern="[0-9]{6}"
      maxlength="6"
      autocomplete="one-time-code"
      placeholder="000000"
  /></label>`;
const loginField = () =>
  field('name', phrase('auth.login_name'), 'admin', {
    required: true,
    maxLength: 64,
    autocomplete: 'username',
  });
function showCode() {
  paint(
    '#view',
    frame(
      status.registered ? phrase('auth.recovery') : phrase('auth.create'),
      form(
        'begin',
        html`
          ${loginField()}
          ${location.hostname === '127.0.0.1' ? html`<small>${phrase('auth.localhost')} <a href="http://localhost:${location.port}/">localhost:${location.port}</a></small>` : ''}
          ${field('code', phrase('auth.ssh_code'), '', { type: 'password', required: true, maxLength: 128, autocomplete: 'one-time-code' })}
          <div class="row soft">${icon('lock', 15)} ${phrase('auth.newest_code')}</div>
        `,
        phrase('auth.continue'),
      ),
      1,
    ),
  );
}
function chooseLogin() {
  paint(
    '#view',
    frame(
      phrase('auth.title'),
      html`
        ${status.handoff ? form('handoff', field('code', phrase('auth.handoff'), '', { type: 'password', required: true }), phrase('auth.confirm')) : ''}
        ${status.has_key ? button('passkey-login', phrase('auth.with_passkey'), { symbol: 'lock', kind: 'primary' }) : ''}
        ${status.password ? form('login', html`${loginField()}${passwordField(false)}${status.totp ? otpField() : ''}`, phrase('auth.sign_in')) : ''}
        ${
          status.access_version
            ? html`<div class="actions">
                ${button('member-login', phrase('auth.member'))}
                ${button('join-team', phrase('auth.invited'))}
              </div>`
            : ''
        }
        ${
          status.activation
            ? button('recover', phrase('auth.use_recovery'))
            : html`<details class="lost-key">
                <summary>${phrase('auth.lost')}</summary>
                <p>
                  ${phrase('auth.run_server')} <code>sudo arivo setup-code --recover</code>
                  ${phrase('auth.recovery_steps')}
                </p>
              </details>`
        }
        ${!status.handoff && !status.has_key && !status.password && !status.activation ? html`<p>${phrase('auth.no_key')}</p>` : ''}
      `,
    ),
  );
}
function connecting() {
  paint('#view', html`<div class="muted" role="status">${phrase('startup.connecting')}</div>`);
}

export async function showLogin() {
  document.body.className = 'first-run slim';
  $('#side').replaceChildren();
  $('#head').replaceChildren();
  $('#modal').close();
  $('#modal').replaceChildren();
  connecting();
  $('#view').removeAttribute('aria-busy');
  setText($('title'), phrase('auth.window'));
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
          phrase('auth.code_needed'),
          html`<p>
              ${phrase('auth.run_server')}
              <code>arivo setup-code</code> ${phrase('auth.refresh_after')}
            </p>
            ${button('retry-auth', phrase('action.refresh'), { symbol: 'rotate' })}`,
        ),
      );
  } catch (e) {
    paint(
      '#view',
      frame(
        phrase('auth.offline'),
        html`<p>${errorText(e)}</p>
          ${button('retry-auth', phrase('action.retry'))}`,
      ),
    );
  }
}
async function finish(data) {
  setup = null;
  setSession({ ...data, access_version: status.access_version, server_tools: status.server_tools });
  connecting();
  if (!(await accountLanguage(data.language))) return;
  document.body.classList.remove('first-run');
  window.dispatchEvent(new Event('signed-in'));
}
on('retry-auth', showLogin);
on('recover', showCode);
function memberLogin(join) {
  paint(
    '#view',
    frame(
      join ? phrase('auth.accept_invite') : phrase('auth.member_title'),
      html`
        ${form(
          'member-signin',
          html`
            ${field('name', phrase('auth.login_name'), '', { required: true, autocomplete: 'username' })}
            ${join ? field('code', phrase('auth.invitation_code'), '', { type: 'password', required: true, autocomplete: 'one-time-code' }) : ''}
            ${passwordField(join)}
            ${join ? field('repeat', phrase('auth.repeat_password'), '', { type: 'password', required: true, autocomplete: 'new-password' }) : ''}
          `,
          join ? phrase('auth.create_password') : phrase('auth.sign_in'),
          join ? 'join' : 'member-login',
        )}
        ${button('back-login', phrase('action.back'))}
      `,
    ),
  );
  $('#view [name=name]').focus();
}
on('member-login', () => memberLogin(false));
on('join-team', () => memberLogin(true));
on('back-login', chooseLogin);
onForm('member-signin', async (data, _, kind) => {
  if (kind === 'join' && data.password !== data.repeat)
    throw new MessageError(phrase('auth.mismatch'));
  await finish(
    await auth(kind, { name: data.name.trim(), password: data.password, code: data.code }),
  );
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
      phrase('auth.pick'),
      html`<div class="login-choices">
        ${option('activate-key', 'passkey', 'lock', phrase('auth.passkey'), passkeyReady ? phrase('auth.passkey_detail') : setup.options ? phrase('auth.passkey_unavailable') : phrase('auth.passkey_requirements'), !passkeyReady)}
        ${option('enroll-mode', 'totp', 'clock', phrase('auth.password_totp'), phrase('auth.password_totp_detail'))}
        ${option('enroll-mode', 'password', 'terminal', phrase('auth.password_only'), phrase('auth.password_only_detail'))}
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
      second ? phrase('auth.password_totp') : phrase('auth.password_only'),
      html`
        ${form(
          'activate',
          html`
            ${
              second
                ? html`<div class="row wrap g16">
                    <img
                      alt="${phrase('auth.qr_alt')}"
                      src="data:image/svg+xml;base64,${setup.qr}"
                      width="152"
                      height="152"
                    />
                    <div class="grow">
                      <p>${phrase('auth.scan')}</p>
                      <details class="enroll mt">
                        <summary>${phrase('auth.manual')}</summary>
                        <code class="break">${setup.secret}</code>
                      </details>
                    </div>
                  </div>`
                : html`<p class="soft">${phrase('auth.factor_off')}</p>`
            }
            ${passwordField(true)}
            ${second ? otpField() : field('repeat', phrase('auth.repeat_password'), '', { type: 'password', required: true, autocomplete: 'new-password', maxLength: 256 })}
          `,
          phrase('auth.open'),
          method,
        )}
        <div>${button('auth-methods', phrase('auth.other_method'), { kind: 'ghost' })}</div>
      `,
      2,
    ),
  );
});
onForm('activate', async (data, _, method) => {
  if (method === 'password' && data.repeat !== data.password)
    throw new MessageError(phrase('auth.mismatch'));
  const payload = { method, password: data.password, ticket: setup.ticket };
  if (method === 'totp') payload.otp = data.otp;
  await finish(await auth('activate', payload));
});
onForm('login', async (data) => finish(await auth('login', data)));
on('activate-key', async () => {
  const key = await credential(setup.options, true);
  await finish(await auth('activate', { ticket: setup.ticket, credential: key }));
});
on('passkey-login', async () => {
  const step = await auth('key-start');
  await finish(
    await auth('key-login', {
      ticket: step.ticket,
      credential: await credential(step.options, false),
    }),
  );
});
onForm('handoff', async (data) => finish(await auth('handoff', data)));
