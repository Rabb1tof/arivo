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
const goLinux = (view) => go('ssh-users', '@linux', view);

on('linux-open', () => goLinux('users'));
on('linux-view', goLinux);

function row(entry, group) {
  const name = group ? entry.group : entry.user;
  const subtitle = group
    ? 'GID ' + entry.gid + ' · Участников ' + new Set([...entry.primary, ...entry.members]).size
    : 'UID ' + entry.uid + ' · ' + loginState(entry);
  return html`<div class="list-row">
    <div class="grow break">
      <b>${name}</b>
      <small>${subtitle}</small>
      ${entry.writable ? '' : html`<small>Только просмотр</small>`}
    </div>
    ${button(group ? 'linux-group' : 'linux-user', 'Открыть', { id: name, title: (group ? 'Открыть группу ' : 'Открыть пользователя ') + name })}
  </div>`;
}

export async function linuxAccounts(signal, sessions) {
  if (!canListLinux())
    throw Error('Для просмотра нужна зона «Пользователи и группы Linux» на этом сервере.');
  const node = state.node;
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
  const group = state.tab === 'groups';
  const entries = group ? data.groups : data.users;
  const canCreate = data.available && canChange(false);
  const hasPrimary = data.groups.some((g) => g.writable);
  const ctx = { node, data };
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
        'Пользователи и группы Linux',
        html`<div class="actions">
          ${button('go', ssh() ? 'К доступу SSH' : 'К обзору', { id: ssh() ? 'ssh-users' : 'overview' })}
          ${button('retry', 'Обновить', { symbol: 'rotate' })}
        </div>`,
      )}
      ${card(
        serverName(node),
        html`<div class="col">
          <small
            >Управление локальными записями сервера. Для входа в панель пригласите участника в
            настройках доступа Arivo.</small
          >
          ${data.reason ? html`<p class="warn break">${data.reason}</p>` : ''}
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
                  ${!group && !hasPrimary ? html`<p>Для нового пользователя нужна основная группа. Создайте её на этом сервере.</p>` : ''}
                  <div class="actions">
                    ${
                      group || !hasPrimary
                        ? primary('linux-action', commands['group-create'], 'plus', 'group-create')
                        : primary('linux-action', commands['user-create'], 'plus', 'user-create')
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
  const writable = entry.writable && (!group || !entry.busy);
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
        ${writable && canChange(false) ? changeButton(group ? 'group-rename' : 'user-edit', name) : ''}
        ${!group && writable && canChange(false) && memberGroups(ctx, entry, true).length ? changeButton('join', name) : ''}
        ${!group && writable && canChange(false) && memberGroups(ctx, entry, false).length ? changeButton('leave', name) : ''}
        ${!group && ssh() && (!limited() || allowed('node.ssh-access', '', true)) ? button('ssh-user', 'Ключи SSH', { id: name }) : ''}
        ${writable && canChange(true) ? changeButton(group ? 'group-delete' : 'user-delete', name) : ''}
      </div>
    </div>`,
  );
  drafts.set($('#linux-profile'), { ctx, entry });
}
on('linux-user', (name) => openEntry(name, false));
on('linux-group', (name) => openEntry(name, true));

function check(ctx) {
  if (ctx !== current() || ctx.node !== state.node)
    throw Error('Сервер изменился. Откройте запись заново.');
}
const nameInput = (key, label) => html`
  ${field(key, label, '', { required: true, maxLength: 31, pattern: '[a-z][a-z0-9_\\-]{0,30}', placeholder: 'example' })}
  <small
    >Начните с маленькой латинской буквы. Затем можно использовать цифры, дефис или подчёркивание.
    До 31 символа.</small
  >
`;
on('linux-action', async (action, b) => {
  const create = action.endsWith('-create');
  const { ctx, entry } = create ? { ctx: current() } : drafts.get($('#linux-profile'));
  check(ctx);
  const name = entry?.user || entry?.group;
  if (isDelete(action)) return review(ctx, { action, name }, b);
  const user = action.startsWith('user-');
  const membership = action === 'join' || action === 'leave';
  const options = membership
    ? memberGroups(ctx, entry, action === 'join')
    : ctx.data.groups.filter((g) => g.writable);
  dialog(
    commands[action],
    form(
      'linux-editor',
      html`
        <small class="break">${[serverName(ctx.node), name].filter(Boolean).join(' · ')}</small>
        ${create ? nameInput('name', user ? 'Логин Linux' : 'Название группы Linux') : ''}
        ${action === 'group-rename' ? nameInput('next_name', 'Новое название группы') : ''}
        ${
          (create && user) || membership
            ? select(
                'group',
                membership ? 'Дополнительная группа' : 'Основная группа',
                options.map((g) => [g.group, g.group + ' · GID ' + g.gid]),
              )
            : ''
        }
        ${
          user
            ? html`
                ${field('label', 'Описание по желанию', entry?.label || '', { maxLength: 64, placeholder: 'Команда сайта' })}
                ${toggle('login', 'Разрешить интерактивную оболочку Bash', entry?.login || false)}
                <small
                  >Если выключено, у пользователя будет оболочка nologin. Настройки паролей и входа
                  по SSH отдельные.</small
                >
                ${create ? html`<small>Arivo создаст домашний каталог в ${ctx.data.homes}. Пароль не задаётся. Доступ по ключу настраивается после создания записи.</small>` : ''}
              `
            : ''
        }
        ${!user && create ? html`<small>У группы пока не будет участников. Назначьте её пользователю Linux при создании или в его карточке.</small>` : ''}
      `,
      'Проверить изменения',
    ),
  );
  const f = $('[data-form=linux-editor]');
  drafts.set(f, { ctx, action, name });
  f.querySelector('input,select')?.focus();
});
onForm('linux-editor', async (d, f) => {
  const { ctx, action, name } = drafts.get(f);
  check(ctx);
  const request = { action, name: name || d.name.trim() };
  if (action.startsWith('user-')) {
    request.login = !!d.login;
    request.label = d.label.trim();
  }
  if (d.group) request.group = d.group;
  if (d.next_name) request.next_name = d.next_name.trim();
  await review(ctx, request, f);
});

async function review(ctx, request, anchor) {
  const preview = await call('linux-account-plan', request, undefined, ctx.node);
  if (!anchor.isConnected || !anchor.closest('dialog[open]')) return;
  check(ctx);
  const remove = isDelete(request.action);
  const op = remove ? 'linux-account-delete' : 'linux-account-apply';
  if (
    preview.operation !== op ||
    !preview.plan ||
    !preview.prepared ||
    preview.name !== request.name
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
        ${limited() ? html`<small>Запрос получит владелец панели. Изменения произойдут только после его подтверждения.</small>` : ''}
      `,
      limited() ? 'Отправить владельцу' : remove ? commands[request.action] : 'Применить изменения',
    ),
  );
  const f = $('[data-form=linux-apply]');
  drafts.set(f, { ctx, request, preview, op });
  if (remove) {
    f.elements.confirm_name.focus();
    f.elements.confirm_name.oninput = () => {
      if (f.elements.confirm_name.value === request.name)
        f.querySelector('[role=alert]').textContent = '';
    };
  }
}

onForm('linux-apply', async (d, f) => {
  const { ctx, request, preview, op } = drafts.get(f);
  check(ctx);
  if (isDelete(request.action) && d.confirm_name !== request.name)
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
  if (!f.isConnected || ctx !== current() || state.node !== ctx.node) return;
  close();
  if (result.state === 'pending')
    toast('Запрос отправлен владельцу. Решение появится в уведомлениях.');
  else if (result.applied) toast('Изменения Linux подтверждены сервером');
  else toast('Обновите список и проверьте состояние на сервере');
  refresh();
});
