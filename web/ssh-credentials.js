import { displayFields, phrase, MessageError, errorText, setText } from './language.js';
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
import { identityOptions, inviteButton, identityLogin } from './ssh-identity.js';
import { generateKeyPair, downloadKey } from './ssh-keygen.js';
import { editSsh } from './ssh-policy.js';
import {
  active,
  current,
  open,
  requireHttps,
  secure,
  sshBusy,
  permitted,
  backupSelector,
  connection,
  step,
  verified,
} from './ssh-screen.js';

const until = (ts) =>
  ts ? dateTime(ts, { dateStyle: 'medium', timeStyle: 'short' }) : phrase('ssh_key.forever');
const restrictions = (sources) => (sources?.length ? sources.join(', ') : phrase('ssh_key.any'));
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
  const writable = secure() && !sshBusy(ctx);
  const showKeys = Array.isArray(info.keys);
  const allowPasswords =
    permitted(ctx, 'ssh-password') &&
    permitted(ctx, 'linux-users') &&
    info.terminal?.managed !== false;
  const account = config?.users?.find((v) => v.name === user);
  const methods = html`<div class="col">
    ${!secure() ? html`<p class="warn">${phrase('ssh_key.https')}</p>` : ''}
    ${ctx.accessError ? html`<p role="status" class="warn break">${ctx.accessError}</p>` : ''}
    <div class="actions">
      ${!sshBusy(ctx) ? primary('ssh-new-key', phrase('ssh.add_key'), 'plus') : ''}
      ${writable && info.key_management ? inviteButton(user) : ''}
      ${permitted(ctx, 'ssh-admin') ? button('ssh-diagnose', phrase('terminal.review')) : ''}
      ${!config?.pending ? button('ssh-terminal', phrase(config?.protection_recovery ? 'terminal.client' : 'ssh_users.web'), { symbol: 'terminal' }) : ''}
    </div>
    ${config?.pending ? '' : connection(ctx)}
    ${!sshBusy(ctx) && !info.key_management && config?.settings && !config.settings.managed_keys ? html`<small>${phrase('ssh_key.first')}</small>` : ''}
    ${
      account || (writable && allowPasswords)
        ? html`<div class="ssh-access-options">
            ${
              writable && allowPasswords
                ? html`<div>
                    <div>
                      <b>${phrase('ssh_key.linux_password')}</b
                      ><small
                        >${info.terminal?.password === false ? phrase('ssh_key.unset') : phrase('ssh_key.system')}</small
                      >
                    </div>
                    ${button('ssh-password', info.terminal?.password === false ? phrase('account.set_password') : phrase('ssh_key.set'))}
                  </div>`
                : ''
            }
            ${
              account
                ? html`<div>
                    <div>
                      <b>${phrase('sshd.password')}</b
                      ><small
                        >${!account.allowed ? phrase('ssh_key.restricted') : config.settings?.key_only ? phrase('ssh_key.requires') : account.password ? phrase('ssh_key.allowed') : phrase('ssh_key.denied')}</small
                      >
                    </div>
                    ${writable && config.editable && !config.settings?.key_only ? button('ssh-user-policy', phrase('action.edit'), { title: phrase('ssh_key.edit_password') }) : ''}
                  </div>`
                : ''
            }
            ${
              account && (account.mfa || permitted(ctx, 'ssh-mfa'))
                ? html`<div>
                    <div>
                      <b>${phrase('ssh_users.factor')}</b
                      ><small
                        >${config.settings?.publickey === false ? phrase('ssh_key.enable_key') : config.settings?.key_only ? phrase('ssh_key.requirement') : account.mfa === 'totp' ? phrase('ssh_key.code') : account.mfa ? phrase('ssh_key.hardware') : phrase('ssh_key.off')}</small
                      >
                    </div>
                    ${writable && config.settings?.publickey !== false && !config.settings?.key_only && permitted(ctx, 'ssh-mfa') ? button('ssh-factor', account.mfa ? phrase('action.edit') : phrase('ssh_key.configure'), { title: phrase('ssh_key.factor') }) : ''}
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
                      >${k.expired || k.expires ? phrase(k.expired ? 'ssh_key.expired' : 'jail.until', { time: until(k.expires) }) : until(k.expires)}
                      · ${restrictions(k.sources)}</small
                    >
                    <small><code>${k.fingerprint}</code></small>
                    ${k.replaces && info.keys.some((old) => old.id === k.replaces) ? html`<small class="warn">${phrase('ssh_key.verify')}</small>` : ''}
                  </div>
                  ${
                    writable && (info.key_revocable ?? info.key_management)
                      ? html`<div class="actions">
                          ${k.expired || !info.key_management ? '' : button('ssh-replace', phrase('ssh_key.replace'), { id: k.id })}
                          ${button('ssh-key-revoke', k.expired ? phrase('ssh_users.remove') : phrase('identity.cancel'), { id: k.id, kind: 'danger' })}
                        </div>`
                      : ''
                  }
                </div>`,
            )}
          </div>`
        : showKeys && info.key_management && !sshBusy(ctx)
          ? html`<small>${phrase('ssh_key.public')}</small>`
          : ''
    }
  </div>`;
  return card(phrase('ssh_key.sign_in'), methods);
}

export function connections(ctx) {
  const rows = ctx.info.ssh_sessions;
  if (!Array.isArray(rows) || !rows.length) return '';
  return card(
    phrase('ssh_key.connections'),
    html`<div>
      ${rows.map(
        (s) =>
          html`<div class="list-row">
            <div class="grow break">
              <b>${s.remote || phrase('ssh_users.unknown_ip')}</b>
              <small
                >${s.tty || s.session} ·
                ${s.started ? stamp(s.started) : phrase('ssh_key.unknown_start')}</small
              >
              ${!s.terminable ? html`<small>${displayFields(s, 'reason').reason}</small>` : ''}
            </div>
            ${secure() && s.terminable && !sshBusy(ctx) ? button('ssh-session-end', phrase('ssh_key.end'), { id: s.session, kind: 'danger' }) : ''}
          </div>`,
      )}
    </div>`,
    '',
    phrase('ssh_key.session'),
  );
}

on('ssh-access-start', () => {
  const ctx = current();
  const candidates = ctx.directory.users.filter(login);
  step(
    ctx,
    phrase('ssh_key.recipient'),
    html`
      ${
        candidates.length
          ? select(
              'user',
              phrase('terminal.linux'),
              candidates.map((v) => [v.user, v.user]),
            )
          : empty(phrase('ssh_key.no_users'))
      }
      <small>${phrase('ssh_key.member')}</small>
      ${permitted(ctx, 'linux-users') ? button('ssh-create-linux', phrase('terminal.create'), { symbol: 'plus' }) : ''}
    `,
    candidates.length ? phrase('auth.continue') : '',
    (d) => {
      if (!candidates.some((v) => v.user === d.user))
        throw new MessageError(phrase('ssh_key.choose'));
      close();
      go('ssh-users', d.user);
    },
  );
});

function verifyKey(key) {
  key = key.trim();
  if (!key || /[\r\n]/.test(key) || key.includes('PRIVATE KEY') || key.length > 16384)
    throw new MessageError(phrase('ssh_key.invalid'));
  return key;
}

function expiry(d) {
  if (d.time === 'permanent') return 0;
  if (d.time !== 'date') return Math.floor(Date.now() / 1000) + Number(d.time) * 60;
  const value = Date.parse(d.end);
  if (!Number.isFinite(value) || value < Date.now() + 61000)
    throw new MessageError(phrase('ssh_key.later'));
  return Math.floor(value / 1000);
}
function inputKey() {
  return html`<label class="field"
      ><span>${phrase('ssh_users.public')}</span>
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
      ><span>${phrase('ssh_key.upload')}</span><input type="file" accept=".pub" data-pub-file
    /></label>
    <small>${phrase('ssh_key.file_hint', { file: '~/.ssh/id_ed25519.pub' })}</small>`;
}

export async function newKey(replacing) {
  const ctx = current();
  if (!ctx.owner || !ctx.info || !login(ctx.info)) return;
  if (!secure() || !ctx.info.key_management || sshBusy(ctx)) {
    const c = ctx.config;
    const prepare =
      secure() &&
      !sshBusy(ctx) &&
      c?.settings &&
      c.settings.publickey !== false &&
      c.timed_keys !== false &&
      !c.settings.managed_keys &&
      (c.editable || c.prepare_root);
    if (prepare) return editSsh('prepare');
    dialog(
      phrase('ssh.add_key'),
      html`<div class="col" data-key-setup>
        <b class="break">${ctx.user} · ${ctx.server}</b>
        ${
          !secure()
            ? html`<p>${phrase('ssh_key.protected')}</p>`
            : c?.protection_recovery
              ? html`<p>${c.reason}</p>`
              : c?.pending
                ? html`<p>${phrase('terminal.pending')}</p>`
                : c?.settings?.publickey === false
                  ? html`<p>${phrase('ssh_key.enable')}</p>`
                  : c?.timed_keys === false
                    ? html`<p>${phrase('ssh_key.upgrade')}</p>`
                    : !permitted(ctx, 'ssh-admin')
                      ? html`<p>${phrase('ssh_key.need_access')}</p>
                          ${accessNote(accessIssue('ssh-admin'), { open: true, refresh: false })}`
                      : html`<p class="break">
                            ${ctx.accessError || c?.reason || ctx.info.key_reason || ctx.error || phrase('ssh_key.check')}
                          </p>
                          <p>${phrase('ssh_key.admin')}</p>
                          <div>
                            ${button('ssh-reload', phrase('ssh_key.again'), { symbol: 'rotate' })}
                          </div>`
        }
        ${secure() && ctx.info.managed && permitted(ctx, 'ssh') && !sshBusy(ctx) ? html`<div>${button('ssh-grant', phrase('ssh_key.temporary'))}</div>` : ''}
      </div>`,
    );
    return;
  }
  const prior = replacing && ctx.info.keys.find((k) => k.id === replacing);
  if (replacing && !prior) throw new MessageError(phrase('ssh_key.changed'));
  dialog(
    phrase('ssh.add_key'),
    html`<p role="status" id="load-ssh-keys">${phrase('ssh_key.checking')}</p>`,
  );
  const anchor = $('#load-ssh-keys');
  let identities = [],
    issue = '';
  try {
    identities = await identityOptions(ctx.node, ctx.user, ctx.signal, prior?.id);
  } catch (e) {
    issue = errorText(e);
  }
  if (!open(ctx, anchor)) return;
  const options = [
    ['paste', phrase('ssh_key.paste')],
    ['generate', phrase('ssh_key.generate')],
  ];
  if (identities.length) options.unshift(['profile', phrase('ssh_key.profiles')]);
  let generated;
  const el = step(
    ctx,
    prior ? phrase('ssh_key.replace_ssh') : phrase('ssh.add_key'),
    html`
      ${prior ? html`<p>${phrase('ssh_key.previous', { name: prior.name })}</p>` : ''}
      <div class="ssh-key-meta">
        ${field('name', phrase('ssh_key.name'), prior?.name || '', { required: true, maxLength: 64, placeholder: phrase('identity.laptop') })}
        ${select('method', phrase('sshd.method'), options, identities.some((v) => v.invited) ? 'profile' : 'paste')}
      </div>
      <div class="col" data-input-key></div>
      ${issue ? html`<small class="warn">${phrase('ssh_key.load_failed')} ${issue}</small>` : ''}
      <div class="ssh-key-meta">
        ${select(
          'time',
          phrase('ssh_key.allow'),
          [
            ['15', phrase('log.fifteen_minutes')],
            ['60', phrase('log.hour')],
            ['120', phrase('care.two_hours')],
            ['1440', phrase('ssh_key.day')],
            ['date', phrase('ssh_key.date')],
            ['permanent', phrase('ssh_key.permanent')],
          ],
          '120',
        )}
        ${field('sources', phrase('ssh_key.sources'), prior?.sources?.join(', ') || '', { placeholder: '192.0.2.1, 2001:db8::/64', maxLength: 1024 })}
      </div>
      <div data-expiry hidden>
        ${field('end', phrase('ssh_key.device'), '', { type: 'datetime-local' })}
      </div>
      <small>${phrase('ssh_key.scope')}</small>
      ${backupSelector(ctx)}
    `,
    phrase('services.recheck'),
    async (d, f) => {
      let input;
      if (d.method === 'profile') {
        const id = identities.find((v) => v.id === d.identity);
        if (!id) throw new MessageError(phrase('ssh_key.select'));
        input = { identity_id: id.id, identity_fingerprint: id.fingerprint };
      } else if (d.method === 'generate') {
        if (!generated || !d.saved) throw new MessageError(phrase('ssh_key.download'));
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
        identityLogin(identities.find((v) => v.id === input.identity_id)),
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
                phrase('ssh_users.public'),
                identities.map((v) => [
                  v.id,
                  v.invited
                    ? phrase('ssh_key.invitation', { name: v.name })
                    : v.login + ' · ' + v.name,
                ]),
              )}
              <small class="break" data-fingerprint></small>`
          : html` <small>${phrase('ssh_key.device_hint')}</small>
              <small class="warn">${phrase('ssh_key.once')}</small>
              ${button('ssh-save-generated', phrase('ssh_key.create'))}
              <small data-saved class="break" role="status"></small>
              ${yes('saved', phrase('ssh_key.saved'))}`,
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
          setText(feedback, phrase('ssh_key.save_file', { key: generated }));
        } catch (e) {
          b.disabled = false;
          setText(feedback, errorText(e));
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
            throw new MessageError(phrase('ssh_key.size'));
          const key = verifyKey(await file.text());
          if (open(ctx, el) && area.isConnected && upload.files[0] === file) area.value = key;
        } catch (e) {
          upload.value = '';
          setText(el.querySelector('[role=alert]'), errorText(e));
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
  if (!key) throw new MessageError(phrase('ssh_key.removed'));
  step(
    ctx,
    phrase('ssh_key.revoke_name', { name: key.name }),
    html`
      <code class="break">${key.fingerprint}</code>
      <p>${phrase('ssh_key.revoke')}</p>
      ${backupSelector(ctx)}
    `,
    phrase('ssh_key.review_revoke'),
    (d, f) =>
      review(ctx, f, 'ssh-key', { action: 'revoke', id, user: ctx.user, recovery: d.recovery }),
  );
});
on('ssh-session-end', (id) => {
  const ctx = current();
  requireHttps();
  const session = ctx.info.ssh_sessions.find((s) => s.session === id);
  if (!session?.terminable) throw new MessageError(phrase('ssh_key.refresh'));
  step(
    ctx,
    phrase('ssh_key.disconnect'),
    html` <p>
        ${phrase('ssh_key.end_session', { tty: session.tty || session.session, address: session.remote || phrase('ssh_users.unknown_ip') })}
      </p>
      ${backupSelector(ctx)}`,
    phrase('ssh_key.review_session'),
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
    throw new MessageError(phrase('ssh_key.mismatch'));
  const label = end
    ? phrase('terminal.end')
    : revoke
      ? phrase('clients.revoke')
      : request.action === 'rotate'
        ? phrase('ssh_key.add_replacement')
        : phrase('ssh_users.issue');
  step(
    ctx,
    label,
    html`
      ${facts(
        end
          ? [
              [phrase('ssh_key.from'), plan.remote],
              [phrase('ssh_key.terminal'), plan.tty],
              [
                phrase('audit.start'),
                plan.started ? stamp(plan.started) : phrase('ssh_key.unknown_start'),
              ],
            ]
          : [
              ...(holder
                ? [
                    [phrase('channel.recipient'), holder],
                    [phrase('terminal.linux'), ctx.user],
                  ]
                : []),
              [phrase('ssh_key.key'), plan.name],
              [phrase('ssh_key.fingerprint'), plan.fingerprint],
              [phrase('ssh_key.expiry'), until(plan.expires)],
              [phrase('navigation.addresses'), restrictions(plan.sources)],
            ],
      )}
      ${!end && !revoke ? html`<p>${phrase('ssh_key.scope_user', { user: ctx.user })}</p>` : ''}
      ${verified(plan.recovery)}
      ${plan.permanent && !revoke ? yes('forever', phrase('ssh_key.consent')) : ''}
    `,
    label,
    async (d, el, status) => {
      if (!d.verified || (plan.permanent && !revoke && !d.forever))
        throw new MessageError(phrase('ssh_key.confirm'));
      setText(status, phrase('ssh_key.applying'));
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
        if (!result.applied) throw new MessageError(phrase('ssh_key.unconfirmed'));
      } catch (e) {
        if (!open(ctx, el)) return;
        dialog(
          phrase('inbox.unknown'),
          html`<div class="col">
            <b class="break">${ctx.user} · ${ctx.server}</b>
            <p role="alert" class="break">${errorText(e)}</p>
            <p>
              ${end ? phrase('ssh_key.refresh') : phrase('ssh_key.check_result')}
              ${phrase('ssh_key.no_repeat')}
            </p>
            <div class="actions">
              ${!end ? button('ssh-assignments', phrase('ssh_users.issued')) : ''}
              ${button('ssh-reload', phrase('services.refresh'))}
            </div>
          </div>`,
        );
        return;
      }
      if (!open(ctx, el)) return;
      if (revoke || end) {
        close();
        toast(end ? phrase('ssh_key.ended') : phrase('ssh_users.revoked'));
        refresh();
        return;
      }
      dialog(
        phrase('ssh_users.added'),
        html`<div class="col">
          <p>${ctx.user} · ${ctx.server}</p>
          ${connection(ctx)}<small>${phrase('ssh_key.client')}</small>
          ${request.action === 'rotate' ? html`<p>${phrase('ssh_key.old')}</p>` : ''}
          ${button('close', phrase('release.done'), { kind: 'primary' })}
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
    phrase('ssh_key.linux_password'),
    html`<p id="pw-review" role="status">${phrase('ssh_key.account')}</p>`,
  );
  const marker = $('#pw-review');
  try {
    const plan = await call('ssh-password-plan', { user: ctx.user }, ctx.signal, ctx.node);
    if (!open(ctx, marker)) return;
    if (plan.user !== ctx.user || !plan.plan) throw new MessageError(phrase('ssh_key.check_user'));
    const label = plan.changing
      ? phrase('ssh_key.change_password')
      : phrase('account.set_password');
    step(
      ctx,
      phrase(plan.changing ? 'ssh_key.change_linux' : 'terminal.password'),
      html`
        <p>${phrase('ssh_key.password_scope')}</p>
        ${!plan.login ? html`<small class="warn">${phrase('ssh_key.no_shell')}</small>` : ''}
        ${field('password', phrase('account.new_password'), '', { type: 'password', maxLength: 128, required: true, autocomplete: 'new-password' })}
        <small>${phrase('ssh_key.password_rules')}</small>
        ${field('repeat', phrase('auth.repeat_password'), '', { type: 'password', maxLength: 128, required: true, autocomplete: 'new-password' })}
        ${field('who', phrase('ssh_key.type_user', { user: ctx.user }), '', { required: true })}
      `,
      label,
      async (d, el) => {
        if (d.password !== d.repeat) throw new MessageError(phrase('ssh_key.different'));
        if (d.who !== ctx.user) throw new MessageError(phrase('ssh_key.check_login'));
        if ([...d.password].length < 15 || /[:\r\n]/.test(d.password))
          throw new MessageError(phrase('ssh_key.invalid_password'));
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
        if (!answer.applied) throw new MessageError(phrase('ssh_key.failed'));
        close();
        toast(phrase('ssh_key.changed_password'));
        refresh();
      },
    );
  } catch (e) {
    if (open(ctx, marker)) setText(marker, errorText(e));
  }
});
