// Deliberately group by immutable IDs. Matching names on different servers
// do not establish that the grants belong to the same person.
import { $, html, dialog, button, on, select, facts, empty, stamp } from './components.js';
import { current, open, recoveryUsers, requireHttps, step } from './ssh-screen.js';
import { call, mutate, panel, state, refresh } from './client.js';
import { nodeName } from './targets.js';
import { pendingAssignments, trackAssignments } from './ssh-identity.js';

const nodeLabel = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const identity = (row) =>
  row.invited ? 'invite/' + row.assignment : 'member/' + (row.member || 'owner');
const title = (row) =>
  row.invited
    ? 'Приглашение · ' +
      row.name +
      ' · ' +
      row.user +
      ' · ' +
      nodeLabel(row.node) +
      ' · ' +
      row.assignment.slice(0, 8)
    : row.login + (row.member_missing ? ' · удалённый участник · ' + row.member.slice(0, 8) : '');
const label = (row) => nodeLabel(row.node) + ' · ' + row.user + ' · ' + row.name;
const keyOf = (row) => [row.node, row.user, row.id, row.fingerprint, row.assignment].join('|');
const read = (ctx) => panel('ssh-identities', { action: 'assignments' }, ctx.signal);
const confirmed = ({ assignments, pending = [] }) => {
  const unknown = new Set(pending.map(identity));
  return assignments.filter((row) => !unknown.has(identity(row)));
};

on('ssh-assignments', showAssignments);
async function showAssignments() {
  const ctx = current();
  requireHttps();
  dialog(
    'Выданные ключи',
    html`<p id="ssh-assignment-loader" role="status">Получаем список назначений…</p>`,
  );
  const marker = $('#ssh-assignment-loader');
  try {
    const status = await read(ctx);
    if (!open(ctx, marker)) return;
    const rows = confirmed(status);
    const review = pendingAssignments(status.pending, 'ssh-assignments');
    if (!rows.length) {
      dialog(
        'Выданные ключи',
        review ||
          empty(
            'Ключей из профилей и приглашений пока нет. Ключи, добавленные вручную, показаны в карточках пользователей Linux.',
          ),
      );
      trackAssignments(status.pending, showAssignments, 'ssh-assignments');
      return;
    }
    const people = new Map(rows.map((row) => [identity(row), title(row)]));
    step(
      ctx,
      'Чьи ключи проверить',
      html`
        ${review}
        ${review ? html`<small>Выбрать получателя для массового отзыва можно после сверки всех его назначений.</small>` : ''}
        <p>
          Показаны ключи, связанные с профилями и приглашениями на всех серверах. Ключи, добавленные
          вручную, проверяйте у конкретного пользователя Linux.
        </p>
        ${select('who', 'Участник или приглашение', [...people])}
        <small
          >Вход в Arivo, пароли Linux, сторонние ключи и открытые подключения останутся без
          изменений.</small
        >
      `,
      'Проверить назначения',
      async (d, f, progress) => {
        const targets = rows.filter((v) => identity(v) === d.who);
        const groups = [];
        for (const node of new Set(targets.map((v) => v.node))) {
          if (!open(ctx, f)) return;
          progress.textContent = 'Проверяем ' + nodeLabel(node) + '…';
          const group = {
            node,
            items: targets.filter((v) => v.node === node),
            users: [],
            error: '',
            id: 'r' + groups.length,
          };
          groups.push(group);
          try {
            if (group.items.some((v) => v.node_missing)) throw Error('Сервер отключён от панели.');
            const dir = await call('ssh-users', {}, ctx.signal, node);
            group.users = recoveryUsers(dir.users, node === ctx.node ? ctx.config : null);
            if (!group.users.length) throw Error('Резервная запись для входа не найдена.');
          } catch (e) {
            group.error = e.message;
          }
        }
        if (open(ctx, f) && targets.length) choose(ctx, groups, title(targets[0]));
      },
    );
    trackAssignments(status.pending, showAssignments, 'ssh-assignments');
  } catch (e) {
    if (open(ctx, marker)) marker.textContent = e.message;
  }
}

function choose(ctx, groups, person) {
  step(
    ctx,
    'Доступ · ' + person,
    html`
      <small
        >Отметьте ключи для отзыва и укажите подтверждённый резервный вход на каждом выбранном
        сервере.</small
      >
      ${groups.map(
        (g) =>
          html`<section class="col">
            <b class="break">${nodeLabel(g.node)}</b>
            ${
              g.error
                ? html`<p class="warn">${g.error} Состояние ключей требует сверки.</p>`
                : select(g.id, 'Резервный вход', [
                    ['', 'Выберите пользователя'],
                    ...g.users.map((v) => [v.user, v.user]),
                  ])
            }
            ${g.items.map(
              (row, i) =>
                html`<label class="row ssh-check">
                  <input type="checkbox" name="${g.id + '-' + i}" ${g.error ? 'disabled' : ''} />
                  <span class="break"
                    >${row.user} · ${row.name} ·
                    ${row.expired ? 'Истёк' : row.expires ? stamp(row.expires) : 'Бессрочно'}
                    <small>${row.fingerprint}</small></span
                  >
                </label>`,
            )}
          </section>`,
      )}
    `,
    'Проверить отзыв',
    async (d, f, status) => {
      const selected = groups.flatMap((g) =>
        g.items.flatMap((row, i) =>
          d[g.id + '-' + i] ? [{ row, recovery: d[g.id], node: g.node }] : [],
        ),
      );
      if (!selected.length || selected.some((v) => !v.recovery))
        throw Error('Выберите ключи и резервный вход на каждом их сервере.');
      if (selected.length > 50) throw Error('Проверяйте не более 50 ключей за раз.');
      for (const v of selected) {
        if (!open(ctx, f)) return;
        status.textContent = 'Сверяем ключ · ' + label(v.row);
        try {
          v.request = {
            user: v.row.user,
            id: v.row.id,
            assignment: v.row.assignment,
            action: 'revoke',
            recovery: v.recovery,
          };
          v.plan = await verify(ctx, v);
        } catch (e) {
          v.error = e.message;
        }
      }
      if (open(ctx, f)) approve(ctx, selected);
    },
  );
}

async function verify(ctx, v) {
  const plan = await call('ssh-key-plan', v.request, ctx.signal, v.node);
  if (
    !plan.plan ||
    plan.action !== 'revoke' ||
    plan.user !== v.row.user ||
    plan.id !== v.row.id ||
    plan.assignment !== v.row.assignment ||
    (v.row.uid != null && plan.uid !== v.row.uid) ||
    plan.fingerprint !== v.row.fingerprint ||
    plan.recovery !== v.recovery ||
    plan.name !== v.row.name
  )
    throw Error('Назначение изменилось. Нужна повторная сверка.');
  return plan;
}

function approve(ctx, entries) {
  const count = entries.filter((v) => v.plan).length;
  step(
    ctx,
    'Проверка отзыва',
    html`
      ${entries.map(
        (v) =>
          html`<div>
            <b class="break">${label(v.row)}</b>
            <small class="break">${v.row.fingerprint}</small>
            ${v.error ? html`<p class="warn">Пропускаем. ${v.error}</p>` : html`<small>Резервный вход · ${v.recovery}</small>`}
          </div>`,
      )}
      <p>
        Уже начатые подключения продолжат работу. Вход по паролю и права в Arivo сохранятся. Другие
        ключи не затрагиваются.
      </p>
      ${count ? html`<label class="row ssh-check"><input name="verified" type="checkbox" required />Проверил вход резервным ключом на каждом сервере</label>` : button('ssh-assignments', 'Проверить заново')}
    `,
    count ? 'Отозвать ключи · ' + count : '',
    async (d, f, status) => {
      if (!d.verified || !open(ctx, f)) return;
      const listed = new Set(confirmed(await read(ctx)).map(keyOf));
      const changed = new Set();
      for (const v of entries) {
        if (!open(ctx, f)) return;
        if (!v.plan) continue;
        status.textContent = 'Отзываем ключ · ' + label(v.row);
        try {
          if (!listed.has(keyOf(v.row))) throw Error('Назначение уже изменено.');
          const login = v.node + '/' + v.row.user;
          // The previous removal changed the same managed file. Confirm the
          // exact next fingerprint, never replay a write with an unknown result.
          const plan = changed.has(login) ? await verify(ctx, v) : v.plan;
          if (!open(ctx, f)) return;
          const result = await mutate(
            'ssh-key-apply',
            {
              ...v.request,
              confirm: true,
              verified_access: true,
              plan: plan.plan,
              prepared: plan.prepared,
            },
            v.node,
          );
          if (!result.applied || result.fingerprint !== v.row.fingerprint)
            throw Error('Проверьте ключ на сервере.');
          changed.add(login);
          v.done = true;
        } catch (e) {
          v.error = e.message;
        }
      }
      if (!open(ctx, f)) return;
      const done = entries.filter((v) => v.done).length;
      dialog(
        'Результат отзыва',
        html`<div class="col">
          ${facts([
            ['Подтверждён отзыв', done],
            ['Требуется сверка', entries.length - done],
          ])}
          ${entries.map(
            (v) =>
              html`<div class="break">
                <b>${label(v.row)}</b>
                <small class="${v.done ? 'good' : 'warn'}">${v.done ? 'Отозван' : v.error}</small>
              </div>`,
          )}
          ${button('ssh-assignments', 'Обновить список')}
        </div>`,
      );
      $('#modal').addEventListener(
        'close',
        () => {
          if (ctx.node === state.node && !ctx.signal.aborted) refresh();
        },
        { once: true },
      );
    },
  );
}
