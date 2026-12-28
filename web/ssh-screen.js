import { $, button, dialog, form, html, on, onForm, toast } from './components.js';
import { state, signedIn, go, refresh, call } from './client.js';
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
  if (!active(ctx)) throw Error('Сервер или пользователь изменился. Откройте страницу заново.');
  return ctx;
}
export function attach(ctx) {
  pages.set($('#ssh-page'), ctx);
}
export const isOwner = () => !state.member || state.access?.role === 'owner';
export const permitted = (ctx, permission) => ctx.owner && ctx.enabled.includes(permission);
export function requireHttps() {
  if (!secure()) throw Error('Откройте панель по HTTPS для этого действия.');
}
export function checkScope(ctx, el) {
  if (!open(ctx, el))
    throw Error('Окно закрыто или выбран другой сервер. Откройте действие заново.');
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
    host: target?.snapshot?.host?.name || (node === 'local' ? location.hostname : ''),
    info: null,
    config: null,
    error: '',
  };
  // The executor bounds concurrent inventory and key checks. Do these in order.
  if (permitted(ctx, 'ssh-admin')) {
    try {
      ctx.config = await call('ssh-config', {}, signal, node);
      if (user) ctx.info = await call('ssh-admin-access', { user }, signal, node);
    } catch (e) {
      if (signal.aborted) throw e;
      ctx.error = e.message;
    }
  }
  if (user && !ctx.info) ctx.info = await call('ssh-access', { user }, signal, node);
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
  status.textContent = 'Ждём ответ сервера…';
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
    Проверил независимый вход по постоянному ключу · ${name}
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
      ><span>Кто сохранит резервный вход</span>
      <select name="recovery" required>
        <option value="">
          ${candidates.length ? 'Выберите пользователя с постоянным ключом' : 'Нет подходящих пользователей'}
        </option>
        ${candidates.map((u) => html`<option value="${u.user}" ${u.user === (selected || preferred) ? 'selected' : ''}>${u.user}</option>`)}
      </select></label
    >
    <small
      >${candidates.length ? 'Перед подтверждением войдите этим ключом во втором окне. Не закрывайте резервное подключение.' : 'Проверьте правила OpenSSH. Нужен отдельный вход по постоянному ключу без дополнительных условий.'}</small
    >`;
}

export function connection(ctx, user = ctx.user, port = ctx.config?.settings?.port) {
  const address = /^[a-zA-Z0-9][a-zA-Z0-9.:-]*$/.test(ctx.host) ? ctx.host : '';
  if (!user || !/^[a-zA-Z0-9_][a-zA-Z0-9_.-]*$/.test(user)) return '';
  const cmd =
    (ctx.config?.pending ? 'ssh -o ControlMaster=no -o ControlPath=none ' : 'ssh ') +
    (port && port !== 22 ? '-p ' + Number(port) + ' ' : '') +
    user +
    '@' +
    (address || 'SERVER_IP');
  return html`<div class="ssh-connect">
    <div class="actions">
      <code class="break" data-ssh-command>${cmd}</code>
      ${button('ssh-command', 'Скопировать', { title: 'Скопировать команду подключения' })}
    </div>
    <small
      >${address ? 'Проверьте, что имя сервера доступно с вашего устройства.' : 'Замените SERVER_IP на адрес сервера.'}
      ${!port ? 'Порт не определён. Уточните его у администратора.' : ''}</small
    >
  </div>`;
}
on('ssh-command', async (_, b) => {
  const el = b.closest('.ssh-connect').querySelector('[data-ssh-command]');
  try {
    await navigator.clipboard.writeText(el.textContent);
    toast('Команда скопирована');
  } catch {
    window.getSelection().selectAllChildren(el);
    toast('Скопируйте выделенную команду');
  }
});
on('ssh-create-linux', () => go('linux-users', 'create-ssh'));
on('ssh-install-component', async (component) => {
  const ctx = current();
  if (!['fail2ban', 'libpam-google-authenticator'].includes(component)) return;
  if (!permitted(ctx, 'packages'))
    throw Error('Для установки нужно разрешение «Пакеты ОС» на выбранном сервере.');
  const { review } = await import('./packages.js');
  if (active(ctx)) await review('install', { component });
});
on('ssh-reload', () => {
  if ($('#modal').open) $('#modal').close();
  refresh();
});
