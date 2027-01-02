import { phrase, joinText, MessageError, eventCaption } from './language.js';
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

const passkeyName = (key) => eventCaption(key) || key.name;
const titles = {
  password: phrase('account.change_password'),
  'totp-on': phrase('account.enable_2fa'),
  'totp-off': phrase('account.disable_2fa'),
  'key-add': phrase('account.passkey_add'),
  'key-remove': phrase('account.passkey_remove'),
};
const methods = new WeakMap();
const action = (intent, title, opts = {}) => button('manage-login', title, { id: intent, ...opts });

export async function accountSettings(signal) {
  if (state.member) return memberSettings();
  const info = await auth('account', {}, signal);
  const canUseKey = info.passkey && !!window.PublicKeyCredential;
  const password = info.password
    ? phrase('account.change_password')
    : phrase('account.set_password');
  const passwordSection = html`<div class="auth-row">
    <div class="grow">
      <strong>${icon('lock', 17)} ${phrase('auth.password')}</strong
      ><small
        >${info.password ? phrase('account.with_password') : phrase('account.no_password')}</small
      >
    </div>
    ${action('password', password)}
  </div>`;
  const factorSection = html`<div class="auth-row">
    <div class="grow">
      <strong
        >${icon('security', 17)} ${phrase('account.two_factor')}
        ${help(phrase('account.factor_help'), phrase('account.factor_login'))}
      </strong>
      <small
        >${!info.password ? phrase('account.password_required') : info.totp ? phrase('account.factor_enabled') : phrase('account.factor_disabled')}</small
      >
    </div>
    ${action(info.totp ? 'totp-off' : 'totp-on', info.totp ? phrase('account.disable_2fa') : phrase('account.enable_2fa'), { disabled: !info.password, kind: info.totp ? '' : 'primary' })}
  </div>`;
  const keys = info.keys.map((k) => {
    const locked = !info.password && !info.keys.some((other) => other.id !== k.id && other.here);
    return html`<div class="auth-row">
      <div class="grow break">
        <strong>${passkeyName(k)}</strong>
        <small
          >${k.origin}${k.here ? joinText(' · ', phrase('account.current_address')) : ''}${k.created ? joinText(' · ', stamp(k.created)) : ''}</small
        >
        ${locked ? html`<div class="row"><small>${phrase('account.removal_locked')}</small>${help(phrase('account.removal_help'), phrase('account.removal_why'))}</div>` : ''}
      </div>
      ${button('remove-key', phrase('action.remove'), { id: k.id, kind: 'danger', disabled: locked })}
    </div>`;
  });
  return {
    view: html`<div class="account-settings">
      <div class="col">
        ${card(
          phrase('account.sign_in_settings'),
          html`<div>${passwordSection}${factorSection}</div>`,
          '',
          phrase('account.session_effect'),
        )}
        ${card(
          phrase('account.passkeys', { count: info.keys.length }),
          html`<div class="col">
            ${
              !canUseKey
                ? html`<div class="auth-hint">
                    ${info.passkey ? phrase('account.unsupported') : phrase('account.use_domain')}
                    ${!info.passkey ? button('go', phrase('account.addresses'), { id: 'addresses', symbol: 'domains' }) : ''}
                  </div>`
                : ''
            }
            ${keys.length ? html`<div>${keys}</div>` : ''}
            ${canUseKey ? html`<div class="actions">${button('add-key', phrase('account.add_key'), { symbol: 'plus', disabled: keys.length >= 10 })}</div>` : ''}
          </div>`,
          '',
          phrase('account.passkey_help'),
        )}
      </div>
      <div class="col">
        ${teamEntry()}
        ${state.serverTools ? card(phrase('account.ssh_public'), html`<div class="col"><small>${phrase('account.ssh_approval')}</small>${profileButton()}</div>`) : ''}
        ${state.nodes.some((n) => n.control && n.snapshot?.privileges) ? card(phrase('account.server_permissions'), html`<div class="col">${state.nodes.filter((n) => n.control && n.snapshot?.privileges).map((n) => html`<div><b class="break">${n.name || n.snapshot?.host?.name || n.id}</b>${serverAccess(n)}</div>`)}</div>`) : ''}
        ${
          !state.member
            ? html`<div class="card pad spread wrap">
                <div>
                  <h2>${phrase('account.git_links')}</h2>
                  <small>${phrase('account.git_summary')}</small>
                </div>
                ${button('source-profiles', phrase('account.git_setup'), { symbol: 'branch' })}
              </div>`
            : ''
        }
        ${card(
          phrase('auth.owner'),
          html`${facts([
              [phrase('auth.login_name'), state.owner],
              [phrase('account.current_address'), location.origin],
            ])}
            <div class="actions">
              ${button('go', phrase('account.logins'), { id: 'security', symbol: 'list' })}${button('sign-out', phrase('account.end_sessions'), { id: 'all', kind: 'danger' })}
            </div>`,
        )}
        ${card(
          phrase('account.recovery'),
          html`<code class="break auth-code">sudo arivo setup-code --recover</code
            ><small>${phrase('account.recovery_effect')}</small>`,
          '',
          phrase('account.recovery_command'),
        )}
      </div>
    </div>`,
  };
}

async function begin(intent, key_id) {
  const info = await auth('account');
  if (state.route !== 'settings') return;
  const item = key_id ? info.keys.find((k) => k.id === key_id) : null;
  if (key_id && !item) throw new MessageError(phrase('account.removed'));
  const ctx = {
    intent,
    key_id,
    title:
      intent === 'password' && !info.password ? phrase('account.set_password') : titles[intent],
    item,
  };
  if (intent === 'key-add' && info.pair) {
    await authorize(ctx, { handoff: true });
    return;
  }
  const canVerify = window.PublicKeyCredential && info.keys.some((k) => k.here && k.id !== key_id);
  if (!canVerify && !info.password) throw new MessageError(phrase('account.verify_elsewhere'));
  const password = field('password', phrase('account.current_password'), '', {
    type: 'password',
    required: true,
    autocomplete: 'current-password',
    maxLength: 256,
    hint: info.totp ? phrase('account.next_code') : '',
  });
  dialog(
    ctx.title,
    form(
      'confirm-owner',
      html`
        <p>
          ${phrase('account.identity')}${item ? joinText(' ', phrase('account.key_at', { name: passkeyName(item), origin: item.origin })) : ''}
        </p>
        ${canVerify ? html`<div class="actions">${button('confirm-key', phrase('account.verify_key'), { symbol: 'lock', kind: 'primary' })}</div>` : ''}
        ${info.password ? html`${password}${info.totp ? otpField() : ''}` : ''}
      `,
      info.password ? phrase('auth.continue') : '',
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
    fields = html`${field('new_password', phrase('account.new_password'), '', { ...attrs, hint: phrase('account.password_size') })}${field('repeat', phrase('auth.repeat_password'), '', attrs)}`;
    save = phrase('account.save_password');
  } else if (intent === 'totp-on') {
    fields = html`<div class="row">
        <strong>${phrase('account.qr_title')}</strong>
        ${help(phrase('account.qr_help'), phrase('account.setup_factor'))}
      </div>
      <img
        class="factor-qr"
        width="196"
        height="196"
        alt="${phrase('account.qr_alt')}"
        src="data:image/svg+xml;base64,${step.qr}"
      />
      <details>
        <summary>${phrase('auth.manual')}</summary>
        <code class="break auth-code" data-factor-key>${step.secret}</code>
      </details>
      ${otpField()}<small>${phrase('account.qr_private')}</small>`;
    save = phrase('account.enable_2fa');
  } else if (intent === 'key-add') {
    fields = field('label', phrase('account.device'), '', {
      placeholder: phrase('account.example_device'),
      maxLength: 48,
      hint: phrase('account.confirm_host', { host: location.hostname }),
    });
    save = phrase('account.create');
  } else {
    fields = html`<p>
      ${item ? phrase('account.remove_named', { name: passkeyName(item), origin: item.origin }) : phrase('account.disable_effect')}
    </p>`;
    save = item ? phrase('account.delete') : phrase('account.disable_2fa');
  }
  dialog(title, form('save-method', fields, save), phrase('account.verification_expires'));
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
    throw new MessageError(phrase('auth.mismatch'));
  if (intent === 'key-add') data.credential = await credential(options, true);
  if (!f.isConnected) return;
  const result = await auth('account-save', { ...data, ticket, key_id, confirm: true });
  if (!f.isConnected) return;
  close();
  toast(eventCaption(result) || result.message);
  refresh();
});
