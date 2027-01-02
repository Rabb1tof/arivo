import { displayFields, phrase, setText, joinText, MessageError, errorText } from './language.js';
import { $, button, field, dialog, form, html, on, onForm, toast } from './components.js';
import { state, signedIn, go, call } from './client.js';
import { nodeName } from './targets.js';

export const secure = () => location.protocol === 'https:' && globalThis.isSecureContext;
const pages = new WeakMap();
const steps = new WeakMap();
export const active = (ctx) =>
  !!ctx &&
  signedIn() &&
  ctx.node === state.node &&
  ctx.user === state.id &&
  ctx === pages.get($('#ssh-page')) &&
  !ctx.signal?.aborted;
export const open = (ctx, el) => active(ctx) && el?.isConnected && !!el.closest('dialog[open]');
export function current() {
  const ctx = pages.get($('#ssh-page'));
  if (!active(ctx)) throw new MessageError(phrase('ssh.changed'));
  return ctx;
}
export function attach(ctx) {
  pages.set($('#ssh-page'), ctx);
}
export const isOwner = () => !state.member || state.access?.role === 'owner';
export const permitted = (ctx, permission) => ctx.owner && ctx.enabled.includes(permission);
// A Fail2ban recovery can hold the system lock without a confirmable SSH trial.
export const sshBusy = (ctx) => !!(ctx.config?.pending || ctx.config?.protection_recovery);
export function requireHttps() {
  if (!secure()) throw new MessageError(phrase('ssh.https'));
}
export function checkScope(ctx, el) {
  if (!open(ctx, el)) throw new MessageError(phrase('ssh.closed'));
}

export async function inspect(node, user, signal, directory) {
  const target = state.nodes.find((v) => v.id === node);
  const owner = isOwner();
  const enabled =
    owner && target?.control !== false ? target?.snapshot?.privileges?.enabled || [] : [];
  const ctx = {
    node,
    user,
    directory,
    signal,
    owner,
    enabled,
    limitsKnown: Array.isArray(target?.snapshot?.privileges?.enabled),
    server: nodeName(target || { id: node }),
    info: null,
    config: null,
    error: '',
  };
  // The executor bounds concurrent inventory and key checks. Do these in order.
  if (permitted(ctx, 'ssh-admin')) {
    try {
      const config = await call('ssh-config', {}, signal, node);
      ctx.config = {
        ...displayFields(config, 'reason', 'port_reason', 'totp_reason'),
        pending: displayFields(config.pending, 'summary', 'reason'),
        last: displayFields(config.last, 'summary', 'notice'),
        users: config.users?.map((row) => displayFields(row, 'login_reason', 'mfa_reason')),
      };
    } catch (e) {
      if (signal.aborted) throw e;
      ctx.error = errorText(e);
    }
    // A nonstandard global authentication policy need not block an
    // independent check of the selected user's managed key source.
    if (user)
      try {
        ctx.info = await call('ssh-admin-access', { user }, signal, node);
      } catch (e) {
        if (signal.aborted) throw e;
        ctx.accessError = errorText(e);
      }
  }
  if (user && !ctx.info) ctx.info = await call('ssh-access', { user }, signal, node);
  if (ctx.info) ctx.info = displayFields(ctx.info, 'reason', 'key_reason');
  return ctx;
}

export function targetLine(ctx) {
  return html`<p class="ssh-target break">${ctx.user ? ctx.user + ' · ' : ''}${ctx.server}</p>`;
}

export function step(ctx, title, content, label, submit) {
  if (!active(ctx)) return;
  dialog(
    title,
    form(
      'ssh-step',
      html`${targetLine(ctx)}${content}<span role="status" data-ssh-progress hidden></span>`,
      label,
    ),
  );
  const el = $('#modal [data-form=ssh-step]');
  steps.set(el, { ctx, submit });
  return el;
}

onForm('ssh-step', async (data, el) => {
  const task = steps.get(el);
  if (!task || !open(task.ctx, el)) return;
  const status = el.querySelector('[data-ssh-progress]');
  const fields = [...el.querySelectorAll('input,textarea,select,button')].filter(
    (v) => !v.disabled,
  );
  for (const field of fields) field.disabled = true;
  el.setAttribute('aria-busy', 'true');
  status.hidden = false;
  setText(status, phrase('ssh.waiting'));
  try {
    await task.submit(data, el, status);
  } finally {
    for (const field of fields) field.disabled = false;
    el.removeAttribute('aria-busy');
    status.hidden = true;
  }
});

export const verified = (name) =>
  html`<label class="row ssh-check">
    <input type="checkbox" name="verified" required />
    ${phrase('ssh.backup_check', { user: name })}
  </label>`;

// Older agents lack the recovery hint. A plan always checks the chosen account
// again with its own effective SSH rules and independent permanent key.
export function recoveryUsers(users, config) {
  const known = new Map((config?.users || []).map((u) => [u.name, u]));
  return users.filter((u) => {
    const details = known.get(u.user);
    return (
      u.login &&
      u.recovery !== false &&
      details?.allowed !== false &&
      !details?.mfa &&
      !(u.uid === 0 && ['no', 'forced-commands-only'].includes(config?.settings?.root))
    );
  });
}

export function backupSelector(ctx, selected) {
  const candidates = recoveryUsers(ctx.directory.users, ctx.config);
  const preferred = ctx.config?.users?.find(
    (v) => v.admin && v.key && v.verified && candidates.some((u) => u.user === v.name),
  )?.name;
  return html`<label class="field"
      ><span>${phrase('ssh.recovery')}</span>
      <select name="recovery" required>
        <option value="">
          ${candidates.length ? phrase('ssh.permanent') : phrase('ssh.no_candidates')}
        </option>
        ${candidates.map((u) => html`<option value="${u.user}" ${u.user === (selected || preferred) ? 'selected' : ''}>${u.user}</option>`)}
      </select></label
    >
    <small>${candidates.length ? phrase('ssh.second_window') : phrase('ssh.check_rules')}</small>`;
}

// An OS hostname is just a label. Only numerical destinations belong in
// copyable commands. The web terminal always uses the agent's own loopback.
export function ipAddress(v) {
  const value = typeof v === 'string' ? v.trim() : '';
  if (
    /^(?:\d{1,3}\.){3}\d{1,3}$/.test(value) &&
    value.split('.').every((p) => Number(p) <= 255 && String(Number(p)) === p)
  )
    return Number(value.split('.')[0]) > 0 && Number(value.split('.')[0]) < 224 ? value : '';
  if (value.includes(':') && /^[\da-fA-F.:]{2,45}$/.test(value)) {
    try {
      const normalized = new URL('http://[' + value + ']/').hostname.slice(1, -1);
      return normalized === '::' || normalized.startsWith('ff') ? '' : normalized;
    } catch {
      return '';
    }
  }
  return '';
}
export function localPort(ctx) {
  const ports = ctx.config?.observed?.ports;
  const n = ctx.config?.settings?.port ?? (ports?.length === 1 ? ports[0] : null);
  return Number.isInteger(n) && n > 0 && n <= 65535 ? n : '';
}
function connectCommand(user, address, port, pending) {
  if (
    !/^[a-zA-Z0-9_][a-zA-Z0-9_.-]*$/.test(user) ||
    !ipAddress(address) ||
    !Number.isInteger(port) ||
    port < 1 ||
    port > 65535
  )
    return '';
  return (
    (pending ? 'ssh -o ControlMaster=no -o ControlPath=none ' : 'ssh ') +
    (pending?.verify_password
      ? '-o PreferredAuthentications=password -o PubkeyAuthentication=no '
      : '') +
    (port === 22 ? '' : '-p ' + port + ' ') +
    user +
    '@' +
    ipAddress(address)
  );
}
export function connection(ctx, user = ctx.user) {
  if (!user || !/^[a-zA-Z0-9_][a-zA-Z0-9_.-]*$/.test(user)) return '';
  const suggestions = (ctx.config?.addresses || []).map(ipAddress).filter(Boolean);
  const address = ctx.destination?.address || suggestions[0] || '';
  const pending = ctx.config?.pending;
  const port =
    (ctx.destination?.ticket === pending?.ticket && ctx.destination?.port) || localPort(ctx);
  const cmd = connectCommand(user, address, port, pending);
  return html`<div class="ssh-connect" data-login="${user}">
    <div class="actions">
      <code class="break" data-ssh-command>${cmd || phrase('ssh.command')}</code>
      ${button('ssh-command', phrase('action.copy'), { title: phrase('ssh.copy_command'), disabled: !cmd })}
    </div>
    <details ${cmd ? '' : 'open'}>
      <summary>${cmd ? phrase('ssh.edit_target') : phrase('ssh.target')}</summary>
      <div class="ssh-address">
        ${field('ssh-ip', phrase('ssh.ip'), address, { placeholder: '192.0.2.10', maxLength: 45 })}
        ${field('ssh-port', phrase('ssh.port'), port, { type: 'number', min: 1, max: 65535, placeholder: '22' })}
      </div>
      ${suggestions.length ? html`<div class="actions">${suggestions.map((v) => button('ssh-ip', v, { id: v }))}</div>` : ''}
      <small>${port ? '' : joinText(phrase('ssh.unknown_port'), ' ')}${phrase('ssh.nat')}</small>
    </details>
  </div>`;
}
function setCommand(box) {
  const ctx = current();
  const address = box.querySelector('[name=ssh-ip]').value.trim();
  const port = Number(box.querySelector('[name=ssh-port]').value);
  const cmd = connectCommand(box.dataset.login, address, port, ctx.config?.pending);
  setText(box.querySelector('[data-ssh-command]'), cmd || phrase('ssh.valid_target'));
  box.querySelector('[data-action=ssh-command]').disabled = !cmd;
  ctx.destination = cmd ? { address, port, ticket: ctx.config?.pending?.ticket } : null;
}
document.addEventListener('input', (e) => {
  const box = e.target.closest('.ssh-connect');
  if (box) setCommand(box);
});
on('ssh-ip', (address, b) => {
  const box = b.closest('.ssh-connect');
  box.querySelector('[name=ssh-ip]').value = address;
  setCommand(box);
});
on('ssh-command', async (_, b) => {
  const el = b.closest('.ssh-connect').querySelector('[data-ssh-command]');
  try {
    await navigator.clipboard.writeText(el.textContent);
    toast(phrase('ssh.copied'));
  } catch {
    window.getSelection().selectAllChildren(el);
    toast(phrase('ssh.copy_selection'));
  }
});
on('ssh-create-linux', () => go('linux-users', 'create-ssh'));
on('ssh-install-component', async (component) => {
  const ctx = current();
  if (!['fail2ban', 'libpam-google-authenticator'].includes(component)) return;
  if (!permitted(ctx, 'packages')) throw new MessageError(phrase('ssh.packages'));
  const { review } = await import('./packages.js');
  if (active(ctx)) await review('install', { component });
});
