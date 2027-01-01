import {
  displayFields,
  eventCaption,
  phrase,
  MessageError,
  errorText,
  setText,
  joinText,
  separateText,
} from './language.js';
import { searchKey, serverWallTime, listText } from './format.js';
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
  'user-create': phrase('clients.create'),
  'group-create': phrase('linux.add_group'),
  'user-edit': phrase('linux.edit_user'),
  'group-rename': phrase('linux.rename'),
  'user-delete': phrase('linux.delete_user'),
  'group-delete': phrase('linux.delete_group'),
  join: phrase('linux.join'),
  leave: phrase('linux.leave'),
};
const loginState = (u) => (u.login ? phrase('linux.shell_allowed') : phrase('linux.no_shell'));
const passwordState = (u) =>
  ({ L: phrase('linux.locked'), P: phrase('linux.set'), NP: phrase('linux.empty') })[
    u.password_state
  ] || phrase('state.no_data');
const isDelete = (action) => ['user-delete', 'group-delete'].includes(action);
const memberGroups = (ctx, user, add) =>
  ctx.data.groups.filter(
    (g) => g.writable && g.gid !== user.gid && g.members.includes(user.user) !== add,
  );
const changeButton = (action, name) =>
  button('linux-action', commands[action], {
    id: action,
    kind: isDelete(action) ? 'danger' : '',
    title: name ? joinText(commands[action], ' · ', name) : commands[action],
  });
const goLinux = (view) => go('linux-users', view === 'groups' ? 'groups' : '');
on('linux-open', (node) => openSection(node, 'linux-users'));
on('linux-groups', (node) => openSection(node, 'linux-users', 'groups'));
on('linux-view', goLinux);

const canOpenSsh = () => ssh() && (!limited() || allowed('node.ssh-access', '', true));
function sessions(list) {
  if (!list) return empty(phrase('ssh_users.no_sessions'));
  return list.length
    ? html`<div>
        ${list.map(
          (v) =>
            html`<div class="list-row">
              <div class="grow break">
                <b>${v.user} · ${v.tty}</b
                ><small>${phrase('ssh_users.server_time', { time: serverWallTime(v.time) })}</small>
              </div>
              <span class="break">${v.ip || phrase('ssh_users.unknown_ip')}</span>
            </div>`,
        )}
      </div>`
    : empty(phrase('ssh_users.no_active'));
}
function editingBlock(data, node) {
  if (!data.available) return data.reason || phrase('linux.unavailable');
  const enabled = node?.snapshot?.privileges?.enabled;
  if (Array.isArray(enabled) && !enabled.includes('linux-users'))
    return limited()
      ? phrase('linux.disabled')
      : phrase('linux.enable', { command: 'sudo arivo settings --enable linux-users' });
  return '';
}

function row(entry, group) {
  const name = group ? entry.group : entry.user;
  const subtitle = group
    ? phrase('linux.members', {
        gid: String(entry.gid),
        count: new Set([...entry.primary, ...entry.members]).size,
      })
    : joinText('UID ', entry.uid, ' · ', loginState(entry));
  return html`<div class="list-row wrap">
    <div class="grow break">
      <b>${name}</b>
      <small>${subtitle}</small>
      ${entry.writable ? '' : html`<small>${phrase('linux.read_only')}</small>`}
    </div>
    <div class="actions">
      ${!group && entry.managed && entry.login && !limited() && canOpenSsh() ? button('linux-key', phrase('ssh.add_key'), { id: name, title: phrase('linux.add_key', { name }) }) : ''}
      ${button(group ? 'linux-group' : 'linux-user', phrase('ssh_users.open'), { id: name, title: phrase(group ? 'linux.open_group' : 'linux.open_user', { name }) })}
    </div>
  </div>`;
}

export async function linuxAccounts(signal) {
  if (!canListLinux()) throw new MessageError(phrase('linux.permission'));
  const node = state.node;
  const server = state.nodes.find((n) => n.id === node);
  if (!server || server.online === false) throw new MessageError(phrase('linux.offline'));
  if (server.control === false && !server.local) throw new MessageError(phrase('linux.observe'));
  const fromSsh = state.id === 'create-ssh';
  let data;
  try {
    data = displayFields(await call('linux-accounts', {}, signal, node), 'reason');
    for (const field of ['users', 'groups']) {
      if (Array.isArray(data[field]))
        data[field] = data[field].map((row) => displayFields(row, 'reason', 'busy'));
    }
  } catch (error) {
    if (node !== 'local' && error.code === 'unknown_operation')
      throw new MessageError(phrase('linux.upgrade'));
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
      searchKey(
        (group
          ? [item.group, item.gid, ...item.members, ...item.primary]
          : [item.user, item.uid, item.gid, item.label, item.primary, ...item.groups]
        ).join(' '),
      ).includes(q),
    );
    const managed = selected.filter((v) => v.managed);
    const other = selected.filter((v) => !v.managed);
    return html`<div class="col">
      ${managed.length ? managed.map((v) => row(v, group)) : empty(q ? phrase('linux.no_matches') : group ? phrase('linux.no_groups') : phrase('linux.no_users'))}
      ${
        other.length
          ? html`<details ${q ? 'open' : ''}>
              <summary>${phrase('linux.other', { count: other.length })}</summary>
              <small>${phrase('linux.external')}</small>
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
          ${button('go', limited() ? phrase('navigation.to_overview') : phrase('navigation.to_servers'), { id: limited() ? 'overview' : 'nodes', symbol: 'server' })}
          ${ssh() ? button('go', phrase('inbox.ssh'), { id: 'ssh-users', symbol: 'terminal' }) : ''}
          ${button('retry', phrase('action.refresh'), { symbol: 'rotate' })}
        </div>`,
      )}
      ${card(
        phrase('linux.accounts'),
        html`<div class="col">
          <small>${phrase('linux.scope')}</small>
          ${block || data.reason ? html`<p class="warn break">${block || data.reason}</p>` : ''}
          ${!block && !canCreate ? html`<small>${phrase('linux.no_create')}</small>` : ''}
          ${segmented(
            phrase('linux.type'),
            'linux-view',
            [
              ['users', phrase('clients.users')],
              ['groups', phrase('linux.groups')],
            ],
            group ? 'groups' : 'users',
          )}
          ${
            canCreate
              ? html`<div>
                  ${!group && !hasPrimary ? html`<p>${phrase('linux.need_group')}</p>` : ''}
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
          ${field('linux-search', group ? phrase('linux.find_group') : phrase('ssh_users.search'), '', { type: 'search', placeholder: group ? phrase('linux.group_query') : phrase('linux.user_query') })}
          ${data.partial ? html`<small>${phrase('linux.partial')}</small>` : ''}
          <div id="linux-results">${render('')}</div>
        </div>`,
      )}
      ${card(phrase('ssh_users.sessions'), sessions(data.sessions), '', phrase('linux.who'))}
      ${
        data.audit?.length
          ? card(
              phrase('linux.recent'),
              html`<details>
                <summary>${phrase('linux.log')}</summary>
                ${data.audit.map((e) => html`<div class="grant-row"><b>${eventCaption(e) || phrase('server.detail.original', { text: e.message })}</b><small>${stamp(e.ts)} · ${e.login || phrase('auth.owner')}</small></div>`)}
              </details>`,
            )
          : ''
      }
    </div>`,
    mount() {
      screens.set($('#linux-directory'), ctx);
      const filter = $('[name=linux-search]');
      filter.oninput = () => paint('#linux-results', render(searchKey(filter.value.trim())));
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
  if (!entry) throw new MessageError(phrase('linux.refresh'));
  const sessions = ctx.data.sessions?.filter((s) => s.user === name);
  const writable = !ctx.block && entry.writable && (!group || !entry.busy);
  const details = group
    ? [
        ['GID', entry.gid],
        [phrase('linux.primary_for'), entry.primary.length ? listText(entry.primary) : '—'],
        [phrase('linux.extra_members'), entry.members.length ? listText(entry.members) : '—'],
      ]
    : [
        ['UID', entry.uid],
        [phrase('linux.description'), entry.label || '—'],
        [phrase('linux.shell'), entry.shell || '—'],
        [phrase('linux.login'), loginState(entry)],
        [phrase('auth.password'), passwordState(entry)],
        [
          phrase('linux.primary'),
          joinText(entry.primary || phrase('linux.unnamed'), ' · GID ', entry.gid),
        ],
        [phrase('linux.extra_groups'), entry.groups.length ? listText(entry.groups) : '—'],
        [
          phrase('linux.sessions'),
          sessions?.length
            ? listText(
                sessions.map((s) =>
                  separateText([s.tty, s.ip, s.time && serverWallTime(s.time)].filter(Boolean)),
                ),
              )
            : sessions
              ? phrase('common.no')
              : phrase('state.no_data'),
        ],
      ];
  dialog(
    phrase(group ? 'linux.group' : 'linux.user', { name }),
    html`<div class="col" id="linux-profile">
      <small class="break">${serverName(ctx.node)}</small>
      ${facts(details)}
      ${entry.reason || entry.busy ? html`<small>${entry.reason || entry.busy}</small>` : ''}
      ${!group ? html`<small>${phrase('linux.limits')}</small>` : ''}
      ${group && entry.writable ? html`<small>${phrase('linux.membership')}</small>` : ''}
      <div class="actions">
        ${!group && entry.login && entry.uid >= 1000 && entry.uid < 60000 && !limited() && canOpenSsh() ? button('linux-key', phrase('ssh.add_key'), { kind: 'primary', id: name }) : ''}
        ${!group && !entry.login && writable && canChange(false) ? html`<small>${phrase('linux.enable_bash')}</small>` : ''}
        ${writable && canChange(false) ? changeButton(group ? 'group-rename' : 'user-edit', name) : ''}
        ${!group && writable && canChange(false) && memberGroups(ctx, entry, true).length ? changeButton('join', name) : ''}
        ${!group && writable && canChange(false) && memberGroups(ctx, entry, false).length ? changeButton('leave', name) : ''}
        ${!group && canOpenSsh() ? button('ssh-user', phrase('navigation.ssh'), { id: name }) : ''}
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
  if (ctx !== current() || ctx.node !== state.node) throw new MessageError(phrase('linux.changed'));
}
function nameInput(key, label, initial = '') {
  return html`${field(key, label, initial, { required: true, maxLength: 31, pattern: '[a-z][a-z0-9_\\-]{0,30}', placeholder: 'example' })}
    <small>${phrase('linux.format')}</small>`;
}

function checkName(ctx, name, plannedUser) {
  if (!name) return '';
  if (!/^[a-z][a-z0-9_-]{0,30}$/.test(name)) return phrase('linux.invalid');
  const data = ctx.data;
  if (
    name.startsWith(data.reserved_prefix || 'arivo') ||
    (data.reserved_names || ['root', 'sudo', 'admin', 'wheel', 'docker', 'users']).includes(name)
  )
    return phrase('linux.reserved');
  if (plannedUser === name) return phrase('linux.distinct');
  if (data.users.some((u) => u.user.toLowerCase() === name)) return phrase('linux.exists');
  if (data.groups.some((g) => g.group.toLowerCase() === name || g.members.includes(name)))
    return phrase('linux.taken');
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
  setText(note, reason);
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
  fieldError(el.label, badLabel ? phrase('linux.bad_label') : '');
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
  if (ctx.block || !canChange(false)) throw new MessageError(ctx.block || phrase('linux.denied'));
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
        <small class="break">${separateText([serverName(ctx.node), name].filter(Boolean))}</small>
        ${create ? nameInput('name', user ? phrase('linux.user_name') : phrase('linux.group_name'), initial.name) : ''}
        ${action === 'group-rename' ? nameInput('next_name', phrase('linux.new_name'), initial.next_name) : ''}
        ${
          (createUser || membership) && options.length
            ? select(
                'group',
                membership ? phrase('linux.supplementary') : phrase('linux.primary'),
                options.map((g) => [g.group, g.group + ' · GID ' + g.gid]),
                initial.group,
              )
            : ''
        }
        ${
          createUser
            ? html`
                ${!options.length ? html`<small class="warn">${phrase('linux.need_primary')}</small>` : ''}
                <div>
                  ${button('linux-add-primary', phrase('linux.add_group'), { symbol: 'plus' })}
                </div>
              `
            : ''
        }
        ${
          user
            ? html`
                ${field('label', phrase('linux.optional'), initial.label ?? entry?.label ?? '', { maxLength: 64, placeholder: phrase('linux.example') })}
                ${toggle('login', phrase('linux.bash'), initial.login ?? entry?.login ?? false)}
                <small>${phrase('linux.bash_hint')}</small>
                ${create ? html`<small>${phrase('linux.home', { path: ctx.data.homes || '—' })}</small>` : ''}
                ${createUser && canOpenSsh() ? toggle('to_ssh', phrase('linux.add_ssh'), !!initial.to_ssh) : ''}
              `
            : ''
        }
        ${!user && create ? html`<small>${phrase('linux.empty_group')} ${parent ? phrase('linux.select_group') : phrase('linux.assign')}</small>` : ''}
        ${parent ? button('linux-return-user', phrase('linux.return_user')) : ctx.fromSsh && ssh() ? button('go', phrase('linux.return_ssh'), { id: 'ssh-users' }) : ''}
      `,
      phrase('unit.review'),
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
      paint(
        hint,
        html`${button('linux-other-name', phrase('linux.suggest', { name }), { id: name })}`,
      );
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
      if (input && ['linux_name', 'linux_name_taken'].includes(e.code)) {
        fieldError(input, errorText(e));
        if (action === 'group-create' && e.code === 'linux_name_taken')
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
    throw new MessageError(phrase('linux.fields_changed'));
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
    throw new MessageError(phrase('linux.incomplete'));
  const display = displayFields(preview, 'summary', 'notice');
  dialog(
    phrase('linux.confirm'),
    form(
      'linux-apply',
      html`
        <small class="break">${serverName(ctx.node)}</small>
        <div class="grant-review">
          <b>${display.summary}</b>
          ${preview.label ? html`<span>${phrase('linux.label', { label: preview.label })}</span>` : ''}
          <span>${display.notice}</span>
        </div>
        <small>${phrase('linux.checked', { time: stamp(preview.prepared) })}</small>
        ${remove ? field('confirm_name', phrase('linux.confirm_delete', { name: request.name }), '', { required: true, autocomplete: 'off' }) : ''}
        ${reuse ? field('confirm_name', phrase('linux.confirm_reuse', { name: request.name }), '', { required: true, autocomplete: 'off' }) : ''}
        <div>${button('linux-back', editor ? phrase('linux.edit') : phrase('linux.back'))}</div>
        ${limited() ? html`<small>${phrase('linux.approval')}</small>` : ''}
      `,
      limited()
        ? phrase('clients.send')
        : reuse
          ? phrase('linux.recreate')
          : remove
            ? commands[request.action]
            : phrase('linux.apply'),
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
    throw new MessageError(phrase('linux.exact'));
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
        toast(phrase('linux.created'));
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
      toast(phrase('linux.created_user'));
      go('ssh-users', request.name, limited() ? '' : 'add-key');
      return;
    }
    close();
    toast(phrase('linux.verify'));
    refresh();
    return;
  }
  close();
  if (result.state === 'pending') toast(phrase('clients.requested'));
  else if (result.applied) toast(phrase('linux.confirmed'));
  else toast(phrase('linux.check'));
  refresh();
});
