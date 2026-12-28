import {
  $,
  html,
  paint,
  on,
  onForm,
  field,
  select,
  toggle,
  form,
  card,
  heading,
  button,
  primary,
  dialog,
  close,
  toast,
  empty,
  stamp,
  segmented,
  facts,
} from './components.js';
import { state, go, call, mutate, refresh } from './client.js';
import { allowed, assignments, matches } from './member-access.js';
import { nodeName } from './targets.js';
import { openSection } from './server-nav.js';

const screens = new WeakMap(),
  drafts = new WeakMap();
const current = () => screens.get($('#linux-directory'));
const limited = () => state.member && state.access?.role !== 'owner';
const ssh = () => !limited() || allowed('node.ssh-users', '', true);
const canChange = (remove) =>
  !limited() ||
  assignments().some(
    (p) =>
      matches(p, 'node.linux-account-plan', '', true) &&
      matches(p, remove ? 'node.linux-account-delete' : 'node.linux-account-apply', '', true),
  );
export const canListLinux = () => !limited() || allowed('node.linux-accounts', '', true);
const serverName = (node) => nodeName(state.nodes.find((n) => n.id === node) || { id: node });
const commands = {
  'user-create': 'Создать пользователя',
  'group-create': 'Создать группу',
  'user-edit': 'Изменить пользователя',
  'group-rename': 'Переименовать группу',
  'user-delete': 'Удалить пользователя',
  'group-delete': 'Удалить группу',
  join: 'Добавить в группу',
  leave: 'Исключить из группы',
};
const loginState = (u) => (u.login ? 'Есть оболочка для входа' : 'Нет оболочки для входа');
const passwordState = (u) =>
  ({ L: 'Заблокирован', P: 'Задан', NP: 'Пустой' })[u.password_state] || 'Нет данных';
const isDelete = (action) => ['user-delete', 'group-delete'].includes(action);
const memberGroups = (ctx, user, add) =>
  ctx.data.groups.filter(
    (g) => g.writable && g.gid !== user.gid && g.members.includes(user.user) !== add,
  );
const changeButton = (action, name) =>
  button('linux-action', commands[action], {
    id: action,
    kind: isDelete(action) ? 'danger' : '',
    title: commands[action] + (name ? ' · ' + name : ''),
  });
const goLinux = (view) => go('linux-users', view === 'groups' ? 'groups' : '');
on('linux-open', (node) => openSection(node, 'linux-users'));
on('linux-groups', (node) => openSection(node, 'linux-users', 'groups'));
on('linux-view', goLinux);

const canOpenSsh = () => ssh() && (!limited() || allowed('node.ssh-access', '', true));
function sessions(list) {
  if (!list) return empty('Сведения о сеансах недоступны.');
  return list.length
    ? html`<div>
        ${list.map(
          (v) =>
            html`<div class="list-row">
              <div class="grow break">
                <b>${v.user} · ${v.tty}</b><small>${v.time} · время сервера</small>
              </div>
              <span class="break">${v.ip || 'Адрес неизвестен'}</span>
            </div>`,
        )}
      </div>`
    : empty('В системном списке нет открытых сеансов.');
}
function editingBlock(data, node) {
  if (!data.available)
    return data.reason || 'Сервер не подтвердил возможность изменения записей Linux.';
  const enabled = node?.snapshot?.privileges?.enabled;
  if (Array.isArray(enabled) && !enabled.includes('linux-users'))
    return limited()
      ? 'Управление пользователями отключено на сервере. Обратитесь к его администратору.'
      : 'Изменения Linux отключены на сервере. Администратор может выполнить sudo arivo settings --enable linux-users, затем обновить страницу.';
  return '';
}

function row(entry, group) {
  const name = group ? entry.group : entry.user;
  const subtitle = group
    ? 'GID ' + entry.gid + ' · Участников ' + new Set([...entry.primary, ...entry.members]).size
    : 'UID ' + entry.uid + ' · ' + loginState(entry);
  return html`<div class="list-row wrap">
    <div class="grow break">
      <b>${name}</b>
      <small>${subtitle}</small>
      ${entry.writable ? '' : html`<small>Только просмотр</small>`}
    </div>
    <div class="actions">
      ${!group && entry.managed && entry.login && !limited() && canOpenSsh() ? button('linux-key', 'Добавить SSH-ключ', { id: name, title: 'Добавить SSH-ключ · ' + name }) : ''}
      ${button(group ? 'linux-group' : 'linux-user', 'Открыть', { id: name, title: (group ? 'Открыть группу ' : 'Открыть пользователя ') + name })}
    </div>
  </div>`;
}

export async function linuxAccounts(signal) {
  if (!canListLinux())
    throw Error('Для просмотра нужна зона «Пользователи и группы Linux» на этом сервере.');
  const node = state.node;
  const server = state.nodes.find((n) => n.id === node);
  if (!server || server.online === false)
    throw Error('Нет связи с сервером. Обновите список серверов и повторите.');
  if (server.control === false && !server.local)
    throw Error(
      'Сервер подключён только для наблюдения. Для работы с записями Linux необходимо разрешить управление.',
    );
  const fromSsh = state.id === 'create-ssh';
  let data;
  try {
    data = await call('linux-accounts', {}, signal, node);
  } catch (error) {
    if (node !== 'local' && error.message.includes('Неизвестная операция'))
      throw Error(
        'Обновите агент Arivo на выбранном сервере. Эта версия ещё не поддерживает управление пользователями Linux.',
      );
    throw error;
  }
  const group = state.id === 'groups' || state.tab === 'groups';
  const entries = group ? data.groups : data.users;
  const block = editingBlock(data, server);
  const canCreate = !block && canChange(false);
  const hasPrimary = data.groups.some((g) => g.writable);
  const ctx = { node, data, block, signal, fromSsh };
  const render = (q) => {
    const selected = entries.filter((item) =>
      (group
        ? [item.group, item.gid, ...item.members, ...item.primary]
        : [item.user, item.uid, item.gid, item.label, item.primary, ...item.groups]
      )
        .join(' ')
        .toLowerCase()
        .includes(q),
    );
    const managed = selected.filter((v) => v.managed);
    const other = selected.filter((v) => !v.managed);
    return html`<div class="col">
      ${managed.length ? managed.map((v) => row(v, group)) : empty(q ? 'В управляемых записях совпадений нет.' : group ? 'Здесь появятся группы, созданные в Arivo.' : 'Здесь появятся пользователи, созданные в Arivo.')}
      ${
        other.length
          ? html`<details ${q ? 'open' : ''}>
              <summary>Другие записи Linux · ${other.length}</summary>
              <small>Системные и добавленные вне панели записи доступны для просмотра.</small>
              ${other.map((v) => row(v, group))}
            </details>`
          : ''
      }
    </div>`;
  };
  return {
    view: html`<div id="linux-directory" class="col">
      ${heading(
        serverName(node),
        html`<div class="actions">
          ${button('go', limited() ? 'К обзору' : 'К серверам', { id: limited() ? 'overview' : 'nodes', symbol: 'server' })}
          ${ssh() ? button('go', 'К доступу SSH', { id: 'ssh-users', symbol: 'terminal' }) : ''}
          ${button('retry', 'Обновить', { symbol: 'rotate' })}
        </div>`,
      )}
      ${card(
        'Учётные записи Linux',
        html`<div class="col">
          <small
            >Эти записи действуют на выбранном сервере. Для входа в саму панель нужны права
            участника Arivo.</small
          >
          ${block || data.reason ? html`<p class="warn break">${block || data.reason}</p>` : ''}
          ${!block && !canCreate ? html`<small>Создание записей не разрешено вашим назначением. Обратитесь к владельцу панели.</small>` : ''}
          ${segmented(
            'Тип записи Linux',
            'linux-view',
            [
              ['users', 'Пользователи'],
              ['groups', 'Группы'],
            ],
            group ? 'groups' : 'users',
          )}
          ${
            canCreate
              ? html`<div>
                  ${!group && !hasPrimary ? html`<p>Для нового пользователя нужна основная группа. Её можно создать прямо в форме пользователя.</p>` : ''}
                  <div class="actions">
                    ${
                      group
                        ? primary('linux-action', commands['group-create'], 'plus', 'group-create')
                        : html` ${primary('linux-action', commands['user-create'], 'plus', 'user-create')}
                          ${!hasPrimary ? button('linux-action', commands['group-create'], { id: 'group-create' }) : ''}`
                    }
                  </div>
                </div>`
              : ''
          }
          ${field('linux-search', group ? 'Поиск группы' : 'Поиск пользователя', '', { type: 'search', placeholder: group ? 'Название, GID или участник' : 'Имя, UID или группа' })}
          ${data.partial ? html`<small>Показана часть записей. Системные проверки учитывают полный список.</small>` : ''}
          <div id="linux-results">${render('')}</div>
        </div>`,
      )}
      ${card('Активные сеансы', sessions(data.sessions), '', 'По данным who. Фоновые процессы проверяются перед изменением отдельно.')}
      ${
        data.audit?.length
          ? card(
              'Последние изменения',
              html`<details>
                <summary>Открыть журнал Linux</summary>
                ${data.audit.map((e) => html`<div class="grant-row"><b>${e.message}</b><small>${stamp(e.ts)} · ${e.login || 'Владелец'}</small></div>`)}
              </details>`,
            )
          : ''
      }
    </div>`,
    mount() {
      screens.set($('#linux-directory'), ctx);
      const filter = $('[name=linux-search]');
      filter.oninput = () => paint('#linux-results', render(filter.value.trim().toLowerCase()));
      if (fromSsh) {
        history.replaceState({ arivoNode: node }, '', '#linux-users');
        if (canCreate && canOpenSsh())
          editAction(ctx, 'user-create', null, { login: true, to_ssh: true });
      }
    },
  };
}

function openEntry(name, group) {
  const ctx = current();
  if (!ctx) return;
  const entry = (group ? ctx.data.groups : ctx.data.users).find(
    (v) => (group ? v.group : v.user) === name,
  );
  if (!entry) throw Error('Обновите список записей Linux.');
  const sessions = ctx.data.sessions?.filter((s) => s.user === name);
  const writable = !ctx.block && entry.writable && (!group || !entry.busy);
  const details = group
    ? [
        ['GID', entry.gid],
        ['Основная группа для', entry.primary.join(', ') || '—'],
        ['Дополнительные участники', entry.members.join(', ') || '—'],
      ]
    : [
        ['UID', entry.uid],
        ['Описание', entry.label || '—'],
        ['Оболочка', entry.shell || '—'],
        ['Вход', loginState(entry)],
        ['Пароль', passwordState(entry)],
        ['Основная группа', (entry.primary || 'Без имени') + ' · GID ' + entry.gid],
        ['Дополнительные группы', entry.groups.join(', ') || '—'],
        [
          'Открытые сеансы',
          sessions?.map((s) => [s.tty, s.ip, s.time].filter(Boolean).join(' · ')).join(', ') ||
            (sessions ? 'Нет' : 'Нет данных'),
        ],
      ];
  dialog(
    (group ? 'Группа · ' : 'Пользователь · ') + name,
    html`<div class="col" id="linux-profile">
      <small class="break">${serverName(ctx.node)}</small>
      ${facts(details)}
      ${entry.reason || entry.busy ? html`<small>${entry.reason || entry.busy}</small>` : ''}
      ${!group ? html`<small>Состояние пароля и оболочки не учитывает все правила доступа SSH.</small>` : ''}
      ${group && entry.writable ? html`<small>Чтобы добавить или исключить участника, откройте его в списке пользователей.</small>` : ''}
      <div class="actions">
        ${!group && entry.login && entry.uid >= 1000 && entry.uid < 60000 && !limited() && canOpenSsh() ? button('linux-key', 'Добавить SSH-ключ', { kind: 'primary', id: name }) : ''}
        ${!group && !entry.login && writable && canChange(false) ? html`<small>Чтобы добавить SSH-ключ, нажмите «Изменить пользователя» и разрешите оболочку Bash.</small>` : ''}
        ${writable && canChange(false) ? changeButton(group ? 'group-rename' : 'user-edit', name) : ''}
        ${!group && writable && canChange(false) && memberGroups(ctx, entry, true).length ? changeButton('join', name) : ''}
        ${!group && writable && canChange(false) && memberGroups(ctx, entry, false).length ? changeButton('leave', name) : ''}
        ${!group && canOpenSsh() ? button('ssh-user', 'Доступ SSH', { id: name }) : ''}
        ${writable && canChange(true) ? changeButton(group ? 'group-delete' : 'user-delete', name) : ''}
      </div>
    </div>`,
  );
  drafts.set($('#linux-profile'), { ctx, entry });
}
on('linux-user', (name) => openEntry(name, false));
on('linux-key', (name) => {
  const ctx = current();
  if (
    !ctx ||
    ctx.node !== state.node ||
    limited() ||
    !ctx.data.users.some((u) => u.user === name && u.login)
  )
    return;
  close();
  go('ssh-users', name, 'add-key');
});
on('linux-group', (name) => openEntry(name, true));

function check(ctx) {
  if (ctx !== current() || ctx.node !== state.node)
    throw Error('Сервер изменился. Откройте запись заново.');
}
function nameInput(key, label, initial = '') {
  return html`${field(key, label, initial, { required: true, maxLength: 31, pattern: '[a-z][a-z0-9_\\-]{0,30}', placeholder: 'example' })}
    <small
      >До 31 символа. Начните с маленькой латинской буквы. Можно добавить цифры, дефис или
      подчёркивание.</small
    >`;
}

function checkName(ctx, name, plannedUser) {
  if (!name) return '';
  if (!/^[a-z][a-z0-9_-]{0,30}$/.test(name))
    return 'Используйте маленькие латинские буквы, цифры, дефис и подчёркивание. Начните с буквы.';
  const data = ctx.data;
  if (
    name.startsWith(data.reserved_prefix || 'arivo') ||
    (data.reserved_names || ['root', 'sudo', 'admin', 'wheel', 'docker', 'users']).includes(name)
  )
    return 'Это имя зарезервировано системой. Выберите другое.';
  if (plannedUser === name)
    return 'Укажите другое название. Группа и пользователь должны называться по-разному.';
  if (data.users.some((u) => u.user.toLowerCase() === name))
    return 'Такой пользователь Linux уже есть. Выберите другое имя.';
  if (data.groups.some((g) => g.group.toLowerCase() === name || g.members.includes(name)))
    return 'Это имя уже используется в группах Linux. Выберите другое.';
  return '';
}

function fieldError(input, reason) {
  if (!input) return;
  let note = input.closest('label').querySelector('.linux-field-warning');
  if (!note) {
    note = document.createElement('small');
    note.className = 'error linux-field-warning';
    note.id = 'linux-error-' + input.name;
    note.setAttribute('aria-live', 'polite');
    input.closest('label').append(note);
    input.setAttribute('aria-describedby', note.id);
  }
  input.setAttribute('aria-invalid', String(!!reason));
  note.textContent = reason;
  note.hidden = !reason;
}

function validateEditor(f) {
  const { ctx, parent, action } = drafts.get(f);
  f.querySelector('[data-name-suggestion]')?.remove();
  const el = f.elements;
  const name = f.querySelector('[name=name],[name=next_name]');
  const invalid = checkName(ctx, name?.value, parent?.name);
  fieldError(name, invalid);
  const badLabel =
    el.label &&
    (!/^[\p{L}\p{N} ._-]*$/u.test(el.label.value) || /private key/i.test(el.label.value));
  fieldError(
    el.label,
    badLabel ? 'В описании допустимы буквы, цифры, пробел, точка, дефис и подчёркивание.' : '',
  );
  if (el.to_ssh) {
    if (!el.login.checked) el.to_ssh.checked = false;
    el.to_ssh.disabled = !el.login.checked;
  }
  const blocked = !!invalid || badLabel || (action === 'user-create' && !el.group?.value);
  f.querySelector('[type=submit]').disabled = !!blocked;
  return !blocked;
}

on('linux-action', async (action, b) => {
  const create = action.endsWith('-create');
  const { ctx, entry } = create ? { ctx: current() } : drafts.get($('#linux-profile'));
  check(ctx);
  if (isDelete(action)) return review(ctx, { action, name: entry?.user || entry?.group }, b);
  editAction(ctx, action, entry);
});

function editAction(ctx, action, entry, initial = {}, parent = null) {
  check(ctx);
  if (ctx.block || !canChange(false))
    throw Error(ctx.block || 'Недостаточно прав на изменение записей Linux.');
  const create = action.endsWith('-create');
  const name = entry?.user || entry?.group;
  const user = action.startsWith('user-');
  const membership = action === 'join' || action === 'leave';
  const options = membership
    ? memberGroups(ctx, entry, action === 'join')
    : ctx.data.groups.filter((g) => g.writable);
  const createUser = action === 'user-create';
  dialog(
    commands[action],
    form(
      'linux-editor',
      html`
        <small class="break">${[serverName(ctx.node), name].filter(Boolean).join(' · ')}</small>
        ${create ? nameInput('name', user ? 'Логин Linux' : 'Название группы Linux', initial.name) : ''}
        ${action === 'group-rename' ? nameInput('next_name', 'Новое название группы', initial.next_name) : ''}
        ${
          (createUser || membership) && options.length
            ? select(
                'group',
                membership ? 'Дополнительная группа' : 'Основная группа',
                options.map((g) => [g.group, g.group + ' · GID ' + g.gid]),
                initial.group,
              )
            : ''
        }
        ${
          createUser
            ? html`
                ${!options.length ? html`<small class="warn">Нет подходящей основной группы. Создайте группу и вернитесь к этому пользователю. Введённые данные сохранятся в форме.</small>` : ''}
                <div>${button('linux-add-primary', 'Создать группу', { symbol: 'plus' })}</div>
              `
            : ''
        }
        ${
          user
            ? html`
                ${field('label', 'Описание по желанию', initial.label ?? entry?.label ?? '', { maxLength: 64, placeholder: 'Команда сайта' })}
                ${toggle('login', 'Разрешить оболочку Bash для SSH', initial.login ?? entry?.login ?? false)}
                <small
                  >Включите, если пользователь будет входить на сервер. Ключ или пароль задаётся
                  отдельно.</small
                >
                ${create ? html`<small>Arivo создаст домашний каталог в ${ctx.data.homes}. Пароль не задаётся.</small>` : ''}
                ${createUser && canOpenSsh() ? toggle('to_ssh', 'После создания добавить SSH-ключ', !!initial.to_ssh) : ''}
              `
            : ''
        }
        ${!user && create ? html`<small>У новой группы пока нет участников. ${parent ? 'После подтверждения вернёмся к пользователю и выберем эту группу.' : 'Назначьте её пользователю при создании или в его карточке.'}</small>` : ''}
        ${parent ? button('linux-return-user', 'Вернуться к пользователю') : ctx.fromSsh && ssh() ? button('go', 'Вернуться к SSH', { id: 'ssh-users' }) : ''}
      `,
      'Проверить изменения',
    ),
  );
  const f = $('[data-form=linux-editor]');
  drafts.set(f, { ctx, action, entry, name, parent });
  f.oninput = () => validateEditor(f);
  validateEditor(f);
  f.querySelector('input,select')?.focus();
}

function values(f) {
  const data = Object.fromEntries(new FormData(f));
  return { ...data, login: !!data.login, to_ssh: !!data.to_ssh };
}
on('linux-add-primary', (_, b) => {
  const { ctx } = drafts.get(b.form);
  const draft = values(b.form);
  const suggestion = /^[a-z][a-z0-9_-]*$/.test(draft.name) ? draft.name.slice(0, 25) + '_team' : '';
  editAction(ctx, 'group-create', null, { name: suggestion }, draft);
});
on('linux-return-user', (_, b) => {
  const { ctx, parent } = drafts.get(b.form);
  editAction(ctx, 'user-create', null, parent);
});
on('linux-back', (_, b) => {
  const { ctx, editor, request } = drafts.get(b.form);
  if (editor) editAction(ctx, request.action, editor.entry, editor.fields, editor.parent);
  else openEntry(request.name, request.action === 'group-delete');
});

// A local inventory can omit previously used names and external NSS
// entries. Offer only a separate name for which the agent returned a new
// group plan. The user must still select it, review and approve normally.
async function suggestGroup(f, input, original) {
  const { ctx, parent } = drafts.get(f);
  const visible = () =>
    input.isConnected &&
    input.closest('dialog[open]') &&
    input.value === original &&
    current() === ctx &&
    state.node === ctx.node &&
    !ctx.signal?.aborted;
  let attempts = 0;
  for (let n = 2; n <= 20 && attempts < 3 && visible(); n++) {
    const suffix = '-' + n;
    const name = original.slice(0, 31 - suffix.length) + suffix;
    if (name === original || checkName(ctx, name, parent?.name)) continue;
    attempts++;
    try {
      const preview = await call(
        'linux-account-plan',
        { action: 'group-create', name },
        ctx.signal,
        ctx.node,
      );
      if (!visible()) return;
      if (
        preview.name !== name ||
        preview.operation !== 'linux-account-apply' ||
        !preview.prepared ||
        !preview.plan ||
        preview.previous_gid != null
      )
        continue;
      const hint = document.createElement('div');
      hint.dataset.nameSuggestion = original;
      paint(hint, html`${button('linux-other-name', 'Использовать «' + name + '»', { id: name })}`);
      input.closest('label').after(hint);
      return;
    } catch (error) {
      if (!error.apiError || error.status !== 400) return;
    }
  }
}

on('linux-other-name', (name, b) => {
  const f = b.form;
  const { ctx, action } = drafts.get(f);
  check(ctx);
  const input = f.elements.name;
  if (
    action !== 'group-create' ||
    b.closest('[data-name-suggestion]').dataset.nameSuggestion !== input.value
  )
    return;
  input.value = name;
  validateEditor(f);
  input.focus();
});

onForm('linux-editor', async (d, f) => {
  const { ctx, action, name, entry, parent } = drafts.get(f);
  check(ctx);
  if (!validateEditor(f)) return;
  const request = { action, name: name || d.name.trim() };
  if (action.startsWith('user-')) {
    request.login = !!d.login;
    request.label = d.label.trim();
  }
  if (d.group) request.group = d.group;
  if (d.next_name) request.next_name = d.next_name.trim();
  const editor = { entry, parent, fields: values(f) };
  try {
    await review(ctx, request, f, editor);
  } catch (e) {
    if (
      !f.isConnected ||
      !f.closest('dialog[open]') ||
      current() !== ctx ||
      ctx.node !== state.node
    )
      return;
    if (e.apiError) {
      const input = f.querySelector('[name=next_name],[name=name]');
      if (input && input.value !== (request.next_name || request.name)) return;
      if (input && /имя|логин|названи|занят|зарезерв|системная запись/i.test(e.message)) {
        fieldError(input, e.message);
        if (
          action === 'group-create' &&
          /зарезерв|использовал|занят|другое имя|новое имя/i.test(e.message)
        )
          await suggestGroup(f, input, request.name);
        return;
      }
    }
    throw e;
  }
});

async function review(ctx, request, anchor, editor) {
  const preview = await call('linux-account-plan', request, undefined, ctx.node);
  if (!anchor.isConnected || !anchor.closest('dialog[open]')) return;
  check(ctx);
  if (editor && JSON.stringify(values(anchor)) !== JSON.stringify(editor.fields))
    throw Error('Поля изменились во время проверки. Проверьте их ещё раз.');
  const remove = isDelete(request.action);
  const reuse = preview.previous_gid != null;
  const op = remove ? 'linux-account-delete' : 'linux-account-apply';
  if (
    preview.operation !== op ||
    !preview.plan ||
    !preview.prepared ||
    preview.name !== request.name ||
    (reuse &&
      (request.action !== 'group-create' ||
        !Number.isInteger(preview.previous_gid) ||
        preview.previous_gid < 20000 ||
        !Number.isInteger(preview.number) ||
        preview.number <= preview.previous_gid ||
        preview.number >= 60000))
  )
    throw Error('Сервер вернул неполный план. Обновите список.');
  dialog(
    'Подтвердите изменения Linux',
    form(
      'linux-apply',
      html`
        <small class="break">${serverName(ctx.node)}</small>
        <div class="grant-review">
          <b>${preview.summary}</b>
          ${preview.label ? html`<span>Описание · ${preview.label}</span>` : ''}
          <span>${preview.notice}</span>
        </div>
        <small
          >Проверено ${stamp(preview.prepared)}. Перед выполнением сервер проверит запись
          повторно.</small
        >
        ${remove ? field('confirm_name', 'Для удаления введите «' + request.name + '»', '', { required: true, autocomplete: 'off' }) : ''}
        ${reuse ? field('confirm_name', 'Для создания новой группы с прежним именем введите «' + request.name + '»', '', { required: true, autocomplete: 'off' }) : ''}
        <div>${button('linux-back', editor ? 'Изменить параметры' : 'К записи')}</div>
        ${limited() ? html`<small>Запрос получит владелец панели. Изменения произойдут только после его подтверждения.</small>` : ''}
      `,
      limited()
        ? 'Отправить владельцу'
        : reuse
          ? 'Создать группу заново'
          : remove
            ? commands[request.action]
            : 'Применить изменения',
    ),
  );
  const f = $('[data-form=linux-apply]');
  drafts.set(f, { ctx, request, preview, op, editor });
  if (remove || reuse) {
    f.elements.confirm_name.focus();
    f.elements.confirm_name.oninput = () => {
      if (f.elements.confirm_name.value === request.name)
        f.querySelector('[role=alert]').textContent = '';
    };
  }
}

onForm('linux-apply', async (d, f) => {
  const { ctx, request, preview, op, editor } = drafts.get(f);
  check(ctx);
  if ((isDelete(request.action) || preview.previous_gid != null) && d.confirm_name !== request.name)
    throw Error('Введите имя записи точно как показано выше.');
  const result = await mutate(
    op,
    {
      ...request,
      plan: preview.plan,
      prepared: preview.prepared,
      confirm: true,
      confirm_name: d.confirm_name,
    },
    ctx.node,
  );
  if (!f.isConnected || !f.closest('dialog[open]') || ctx !== current() || state.node !== ctx.node)
    return;
  if (result.applied && (editor?.parent || editor?.fields?.to_ssh)) {
    f.querySelector('[type=submit]').disabled = true;
    const updated = await call('linux-accounts', {}, ctx.signal, ctx.node).catch(() => null);
    if (
      !f.isConnected ||
      !f.closest('dialog[open]') ||
      ctx !== current() ||
      ctx.node !== state.node
    )
      return;
    if (
      updated &&
      editor.parent &&
      updated.groups.some((g) => g.group === request.name && g.writable && g.managed)
    ) {
      ctx.data = updated;
      ctx.block = editingBlock(
        updated,
        state.nodes.find((n) => n.id === ctx.node),
      );
      if (!ctx.block) {
        editAction(ctx, 'user-create', null, { ...editor.parent, group: request.name });
        toast('Группа создана и выбрана для пользователя');
        $('#modal').addEventListener(
          'close',
          () => {
            if (current() === ctx && !ctx.signal.aborted) refresh();
          },
          { once: true, signal: ctx.signal },
        );
        return;
      }
    }
    if (
      !editor.parent &&
      request.action === 'user-create' &&
      request.login &&
      canOpenSsh() &&
      updated?.users.some(
        (u) => u.user === request.name && u.login && u.managed && u.primary === request.group,
      )
    ) {
      close();
      toast('Пользователь создан. Настройте доступ по SSH.');
      go('ssh-users', request.name, limited() ? '' : 'add-key');
      return;
    }
    close();
    toast('Изменение выполнено. Обновите список и проверьте запись перед следующим шагом.');
    refresh();
    return;
  }
  close();
  if (result.state === 'pending')
    toast('Запрос отправлен владельцу. Решение появится в уведомлениях.');
  else if (result.applied) toast('Изменения Linux подтверждены сервером');
  else toast('Обновите список и проверьте состояние на сервере');
  refresh();
});
