// Deliberately group by immutable IDs. Matching names on different servers
// do not establish that the grants belong to the same person.
import { $, html, dialog, button, on, select, facts, empty, stamp, toast } from './components.js';
import { current, open, recoveryUsers, requireHttps, step, isOwner } from './ssh-screen.js';
import { call, mutate, panel, state, refresh, requestId, signedIn } from './client.js';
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

// Keep at most one batch in this signed-in tab. It belongs to the owner,
// not the page or modal used to submit it. Never retain plans in storage.
let batch;
const ours = (job) =>
  job &&
  job === batch &&
  signedIn() &&
  isOwner() &&
  job.owner === state.owner &&
  job.member === state.member;
const viewing = (job) => ours(job) && job.marker?.isConnected && job.marker.closest('dialog[open]');
window.addEventListener('session-ended', () => {
  batch?.controller.abort();
  batch = undefined;
});
window.addEventListener('beforeunload', (event) => {
  if (ours(batch) && batch.running) {
    event.preventDefault();
    event.returnValue = true;
  }
});

on('ssh-assignments', showAssignments);
async function showAssignments() {
  const ctx = current();
  requireHttps();
  if (ours(batch)) return display(batch);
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
      <small
        >После подтверждения закрытие окна не остановит отзыв. Результат останется в «Выданных
        ключах» до обновления списка. Не закрывайте вкладку.</small
      >
      ${count ? html`<label class="row ssh-check"><input name="verified" type="checkbox" required />Проверил вход резервным ключом на каждом сервере</label>` : button('ssh-assignments', 'Проверить заново')}
    `,
    count ? 'Отозвать ключи · ' + count : '',
    async (d, f) => {
      if (!d.verified || !open(ctx, f) || !isOwner()) return;
      if (ours(batch)) return display(batch);
      const controller = new AbortController();
      batch = {
        owner: state.owner,
        member: state.member,
        controller,
        signal: controller.signal,
        running: true,
        items: entries.map((v) => ({ label: label(v.row), state: 'unsent', reason: v.error })),
        status: 'Сверяем список назначений…',
      };
      display(batch);
      await revoke(batch, entries);
    },
  );
}

function display(job) {
  if (!ours(job)) return;
  if (job.running) {
    dialog(
      'Отзыв ключей',
      html`<div class="col" data-ssh-batch>
        <p role="status">${job.status}</p>
        <small
          >Окно можно закрыть. Отзыв продолжится в этой вкладке. Для проверки откройте «Выданные
          ключи».</small
        >
        ${button('ssh-batch-stop', 'Остановить после текущего ключа', { disabled: !!job.cancelled })}
      </div>`,
    );
    job.marker = $('#modal [data-ssh-batch]');
    return;
  }
  const count = (state) => job.items.filter((v) => v.state === state).length;
  dialog(
    'Результат отзыва',
    html`<div class="col" data-ssh-batch>
      ${facts([
        ['Подтверждён отзыв', count('done')],
        ['Нужна сверка', count('unknown')],
        ['Не отправлено', count('unsent')],
      ])}
      ${job.note ? html`<p class="warn">${job.note}</p>` : ''}
      ${job.items.map(
        (v) =>
          html`<div class="break">
            <b>${v.label}</b>
            <small class="${v.state === 'done' ? 'good' : 'warn'}"
              >${v.state === 'done' ? 'Отозван' : v.state === 'unknown' ? 'Нужна сверка' : 'Не отправлено'}${v.reason ? ' · ' + v.reason : ''}</small
            >
          </div>`,
      )}
      ${button('ssh-batch-list', 'Обновить список')}
    </div>`,
  );
  job.marker = $('#modal [data-ssh-batch]');
  $('#modal').addEventListener(
    'close',
    () => {
      if (ours(job) && state.route === 'ssh-users' && !$('#modal').open) refresh();
    },
    { once: true },
  );
}

function progress(job, message) {
  job.status = message;
  if (viewing(job)) job.marker.querySelector('[role=status]').textContent = message;
}

on('ssh-batch-stop', (_, button) => {
  if (!viewing(batch) || !batch.running) return;
  button.disabled = true;
  batch.cancelled = true;
  batch.note = 'Остановлено по вашему выбору. Новые команды не отправлены.';
  progress(batch, 'Ждём ответ на текущий запрос. Следующие ключи не будут отозваны.');
});

on('ssh-batch-list', () => {
  if (!viewing(batch) || batch.running) return;
  batch = undefined;
  return showAssignments();
});

// A receipt can finish a missing reply through the hub's read-only check.
// If the hub already committed the removal, require both a refreshed
// assignment list and an unambiguous reading of the same Linux account.
async function reconcile(job, v, id) {
  const fresh = await read(job);
  if (!ours(job)) return false;
  const receipt = fresh.pending?.find((row) => row.request_id === id);
  if (receipt) {
    if (
      receipt.action !== 'revoke' ||
      keyOf(receipt) !== keyOf(v.row) ||
      receipt.busy ||
      receipt.node_missing
    )
      return false;
    const result = await panel(
      'ssh-identity-review',
      { action: 'check', request_id: id },
      job.signal,
    );
    return result.state === 'confirmed';
  }
  if (
    !Array.isArray(fresh.assignments) ||
    !Array.isArray(fresh.pending) ||
    fresh.partial ||
    [...fresh.assignments, ...fresh.pending].some(
      (row) =>
        row.node === v.node &&
        row.user === v.row.user &&
        (row.id === v.row.id || row.fingerprint === v.row.fingerprint),
    )
  )
    return false;
  const access = await call('ssh-admin-access', { user: v.row.user }, job.signal, v.node);
  return (
    access.user === v.row.user &&
    access.uid > 0 &&
    access.uid === v.row.uid &&
    access.key_management === true &&
    !access.partial &&
    Array.isArray(access.keys) &&
    access.keys.every(
      (key) =>
        key.id && key.fingerprint && key.id !== v.row.id && key.fingerprint !== v.row.fingerprint,
    )
  );
}

async function revoke(job, entries) {
  try {
    const listed = new Set(confirmed(await read(job)).map(keyOf));
    const changed = new Set();
    for (const [index, v] of entries.entries()) {
      if (!ours(job) || job.cancelled) break;
      if (!v.plan) continue;
      const item = job.items[index];
      if (!listed.has(keyOf(v.row))) {
        item.reason = 'Назначение уже изменено.';
        continue;
      }
      const login = v.node + '/' + v.row.user;
      progress(job, `Ключ ${index + 1} из ${entries.length} · ${item.label}`);
      let plan = v.plan;
      if (changed.has(login)) {
        try {
          plan = await verify(job, v);
        } catch (e) {
          item.reason = e.message;
          continue;
        }
      }
      if (!ours(job) || job.cancelled) break;
      const id = requestId();
      item.state = 'unknown';
      try {
        const reply = await mutate(
          'ssh-key-apply',
          {
            ...v.request,
            confirm: true,
            verified_access: true,
            plan: plan.plan,
            prepared: plan.prepared,
          },
          v.node,
          { requestId: id },
        );
        if (
          !reply.applied ||
          reply.fingerprint !== v.row.fingerprint ||
          (reply.id != null && reply.id !== v.row.id) ||
          (reply.assignment != null && reply.assignment !== v.row.assignment)
        )
          throw Error('Ответ не соответствует назначению.');
      } catch (e) {
        if (!ours(job)) return;
        progress(job, 'Сверяем результат без повторной команды…');
        if (!(await reconcile(job, v, id).catch(() => false))) {
          item.reason = e.message;
          job.note =
            'Отзыв приостановлен. Обновите список и сверьте назначения на сервере. Повторных команд не было.';
          break;
        }
        item.reason = 'Подтверждено сверкой без повтора.';
      }
      item.state = 'done';
      changed.add(login);
    }
  } catch (e) {
    job.note = 'Не удалось сверить назначения. ' + e.message;
  } finally {
    job.running = false;
    if (viewing(job)) display(job);
    else if (ours(job)) toast('Итоги отзыва доступны в «Доступ SSH → Выданные ключи».');
  }
}
