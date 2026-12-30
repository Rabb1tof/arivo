import { $, html, paint, button, dialog, on, stamp, toast } from './components.js';
import { panel, state, mutate, signedIn } from './client.js';
import { serverTitle } from './sources.js';

const views = new WeakMap();
const request = (server, action, data) => mutate('source-access', { action, ...data }, server);
const live = (v) =>
  v.root.isConnected && v.root.closest('dialog[open]') && state.node === v.active && signedIn();
const compatible = (a, b) =>
  a &&
  ['id', 'kind', 'target', 'base', 'project', 'provider'].every(
    (k) => (a[k] || '') === (b[k] || ''),
  );
const note = (c) =>
  c.kind === 'registry'
    ? 'Для полного отзыва удалите токен в реестре.'
    : c.target.startsWith('ssh:')
      ? 'Старый публичный ключ удаляется отдельно в настройках репозитория.'
      : 'Отзовите прежний токен отдельно у Git-провайдера.';
const stateText = {
  verified: 'Подтверждён',
  denied: 'Отказ',
  unknown: 'Не проверен',
  ready: 'Ожидает проверки',
  done: 'Заменён',
  uncertain: 'Результат замены неизвестен',
};
const statuses = (list) =>
  list.map(
    (r) =>
      html`<div class="box col tight">
        <b class="break">${serverTitle(r.node)} · ${stateText[r.state]}</b>
        ${r.items?.map((i) => html`<small class="break">${i.id || 'Подключение'} · ${stateText[i.status] || 'Не проверен'}</small>`)}
        ${
          r.public_key
            ? html`<label class="field"
                  >Публичный ключ · ${serverTitle(r.node)}
                  <textarea readonly rows="3" data-stage-key>${r.public_key}</textarea>
                </label>
                <div>${button('copy-replacement-key', 'Скопировать публичный ключ')}</div>`
            : ''
        }
      </div>`,
  );

// A slow or unreachable agent must not flood the hub with parallel calls.
// Queued work has not started yet and must not outlive the selected dialog.
async function forServers(view, rows, visit) {
  const values = [];
  let next = 0;
  async function worker() {
    while (live(view) && next < rows.length) {
      const index = next++;
      values[index] = await visit(rows[index]);
    }
  }
  await Promise.all(Array.from({ length: Math.min(rows.length, 4) }, worker));
  return values;
}

export async function inspectUses(c, start) {
  const active = state.node;
  dialog(
    'Где используется',
    html`<div id="connection-usage" class="col">Проверяем назначения…</div>`,
  );
  const root = $('#connection-usage');
  const view = { root, active, c, start };
  views.set(root, view);
  const servers = [...state.nodes].sort(
    (a, b) => Number(b.id === active) - Number(a.id === active),
  );
  const jobs = panel('jobs').catch(() => null);
  const list = await forServers(view, servers, async (n) => {
    const fallback = { node: n.id, unavailable: true };
    if (!n.online || n.control === false) return fallback;
    try {
      const usage = await request(n.id, 'usage', { id: c.id });
      if (usage.found === false && n.id !== active) return null;
      if (!usage.found || !compatible(usage.entry, c) || !Array.isArray(usage.instances))
        return fallback;
      return { ...usage, node: n.id };
    } catch {
      return fallback;
    }
  });
  const schedules = await jobs;
  if (!live(view)) return;
  view.rows = list.filter(Boolean);
  paint(
    root,
    html`<b class="break"
        >${c.label} ·
        ${c.project ? 'Проект ' + c.project : c.target.startsWith('ssh:') ? 'Один репозиторий' : 'Общее подключение'}</b
      >
      <small
        >Проверяем один ID подключения на доступных серверах. Остановленные инстансы также
        используют его при следующем запуске.</small
      >
      ${view.rows.map((r, i) => {
        if (r.unavailable)
          return html`<div class="box col tight">
            <b>${serverTitle(r.node)} · Не проверен</b>
            <small>Назначения неизвестны. Старый доступ может требоваться.</small>
          </div>`;
        const background = (schedules?.jobs || []).filter(
          (job) =>
            job.targets.includes(r.node) && job.action === 'updates' && job.source !== 'packages',
        );
        return html`<div class="box col tight">
          <label class="row"
            ><input
              type="checkbox"
              name="replace-node"
              value="${i}"
              ${r.node === active ? 'checked disabled' : ''}
            />
            <b class="break">${serverTitle(r.node)} · назначений ${r.instances.length}</b></label
          >
          ${r.instances.map((id) => html`<span class="break">${id}</span>`)}
          ${r.autodeploy?.map((project) => html`<small>Автодеплой · ${project}</small>`)}
          ${!schedules ? html`<small>Список заданий недоступен.</small>` : r.instances.length ? background.map((job) => html`<small class="break">Проверка обновлений · ${job.title}${job.paused ? ' · пауза' : ''}</small>`) : ''}
        </div>`;
      })}
      <small>Замена коснётся только отмеченных серверов. ${note(c)}</small>
      <div class="actions">
        ${button('retry-usage', 'Повторить проверку узлов')}
        ${button('replace-selected', 'Проверить новый доступ', { kind: 'primary', disabled: !view.rows.some((r) => r.node === active && !r.unavailable) })}
      </div>`,
  );
}
on('retry-usage', (_, b) => {
  const view = views.get(b.closest('#connection-usage'));
  if (live(view)) return inspectUses(view.c, view.start);
});
on('replace-selected', (_, b) => {
  const view = views.get(b.closest('#connection-usage'));
  if (!live(view)) return;
  const rows = [...view.root.querySelectorAll('[name=replace-node]:checked')].map(
    (el) => view.rows[Number(el.value)],
  );
  if (rows.length && rows[0].node === view.active) view.start(rows);
});

function report(v) {
  if (!live(v)) return;
  const ready = v.rows.every((r) => r.state === 'verified' && r.proof);
  const done = v.rows.filter((r) => r.state === 'done').length;
  const count = v.rows.reduce((n, r) => n + (r.state === 'verified' ? r.instances.length : 0), 0);
  paint(
    v.root,
    html` <b class="break">${v.entry.label}</b>
      <div role="status">
        ${
          v.finished
            ? 'Заменено на выбранных серверах · ' + done + ' из ' + v.rows.length
            : v.busy
              ? 'Проверяем выбранные назначения…'
              : ready
                ? 'Подтверждено назначений · ' + count
                : 'Доступ не переключён. Проверьте отмеченные серверы.'
        }
      </div>
      ${!v.finished && v.rows.some((r) => r.public_key) ? html`<small>Добавьте каждый новый публичный ключ к репозиторию только для чтения. Старые ключи пока сохраните.</small>` : ''}
      ${statuses(v.rows)}
      <small
        >${v.finished ? 'При потере ответа сверьте назначения на указанном сервере.' : v.until ? 'Проверка действует до ' + stamp(v.until) + '. Изменения требуют отдельного подтверждения.' : 'Проверка доступна только на подключённых серверах.'}
        ${note(v.entry)}</small
      >
      <div class="actions">
        ${
          v.finished
            ? button('close', 'Закрыть')
            : html`${button('close', 'Отмена')}
              ${button('verify-candidate', 'Проверить доступ', { disabled: v.busy || v.rows.some((r) => !r.ticket) })}
              ${button('switch-candidate', 'Подтвердить замену', { kind: 'primary', disabled: v.busy || !ready })}`
        }
      </div>`,
  );
}
function cancel(v) {
  if (!signedIn() || v.active !== state.node) return;
  for (const r of v.rows)
    if (r.ticket && !r.sent) {
      request(r.node, 'cancel-replacement', { id: v.entry.id, ticket: r.ticket }).catch(() => {});
    }
}

export async function stageReplacement(form, entry, targets, payload) {
  const active = state.node;
  const rows = targets.map((r) => ({ node: r.node, instances: r.instances, state: 'ready' }));
  // Never keep a submitted secret in dialog state or retarget it on navigation.
  form.reset();
  dialog('Проверка нового доступа', html`<div class="col" id="replacement-review"></div>`);
  const root = $('#replacement-review');
  const view = { active, root, entry, rows, busy: true };
  views.set(root, view);
  $('#modal').addEventListener('close', () => cancel(view), { once: true });
  report(view);
  await forServers(view, rows, async (r) => {
    try {
      const staged = await request(r.node, 'prepare-replacement', {
        ...payload,
        expected_instances: r.instances,
      });
      if (!staged?.ticket) throw Error();
      r.ticket = staged.ticket;
      r.public_key = staged.public_key;
      view.until = Math.min(view.until || Infinity, staged.expires);
    } catch {
      r.state = 'unknown';
    }
  });
  if (!live(view)) {
    cancel(view);
    return;
  }
  view.busy = false;
  if (rows.every((r) => r.ticket) && !rows.some((r) => r.public_key)) return verify(view);
  report(view);
}
async function verify(v) {
  if (!live(v) || v.busy || v.finished) return;
  v.busy = true;
  report(v);
  await forServers(v, v.rows, async (r) => {
    r.proof = undefined;
    r.items = [];
    try {
      const reply = await request(r.node, 'verify-replacement', {
        id: v.entry.id,
        ticket: r.ticket,
      });
      r.items = reply.items;
      const ids = r.instances.length ? r.instances : [null];
      if (
        !Array.isArray(r.items) ||
        ids.length !== r.items.length ||
        !ids.every((id, i) => r.items[i].id === id)
      )
        throw Error();
      if (r.items.every((a) => a.status === 'verified') && reply.proof) {
        r.proof = reply.proof;
        r.state = 'verified';
      } else r.state = r.items.some((a) => a.status === 'denied') ? 'denied' : 'unknown';
    } catch {
      r.items = [];
      r.state = 'unknown';
    }
  });
  v.busy = false;
  report(v);
}
on('verify-candidate', (_, b) => verify(views.get(b.closest('#replacement-review'))));
on('switch-candidate', async (_, b) => {
  const v = views.get(b.closest('#replacement-review'));
  if (!live(v) || v.busy || v.finished || !v.rows.every((r) => r.proof && r.state === 'verified'))
    return;
  if (Date.now() >= v.until * 1000) throw Error('Срок проверки истёк. Начните заново.');
  v.busy = true;
  for (const button of v.root.querySelectorAll('button')) button.disabled = true;
  await forServers(v, v.rows, async (r) => {
    r.sent = true;
    try {
      const result = await request(r.node, 'switch-replacement', {
        id: v.entry.id,
        ticket: r.ticket,
        proof: r.proof,
        confirm: true,
      });
      r.state = result.id === v.entry.id ? 'done' : 'uncertain';
    } catch {
      r.state = 'uncertain';
    }
  });
  v.finished = true;
  v.busy = false;
  report(v);
});
on('copy-replacement-key', async (_, b) => {
  const text = b.closest('.box').querySelector('[data-stage-key]');
  text.select();
  if (!navigator.clipboard) throw Error('Скопируйте выделенный публичный ключ.');
  await navigator.clipboard.writeText(text.value);
  toast('Публичный ключ скопирован');
});
