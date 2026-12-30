// Keep the actual deploy form mounted through package planning and execution.
// Only capability names and node IDs leave this component; no URL or secret.
import { $, html, paint, button, on, dialog, close, confirmAction, toast } from './components.js';
import { state, call, signedIn } from './client.js';
import { selected } from './placements.js';
import { nodeName } from './targets.js';
import { accessIssue, accessNote, accessNode } from './server-access.js';
import { confirmedMutation, needsRepair, review, writeWarning } from './packages.js';

const labels = {
  git: 'Git',
  ssh: 'Клиент OpenSSH',
  docker: 'Docker Engine',
  compose: 'Docker Compose',
  buildx: 'Docker Buildx',
  python: 'Python 3',
  venv: 'Виртуальное окружение Python',
  node: 'Node.js',
  npm: 'npm',
  dotnet: '.NET SDK',
};
const contexts = new WeakMap(),
  dialogs = new WeakMap(),
  running = new Map();
const server = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const sshLink = (s) => /^(?:ssh:\/\/|git@)/i.test((s || '').trim());
const active = (ctx) =>
  ctx.el.isConnected && contexts.get(ctx.el) === ctx && ctx.main === state.node;
const spinner = (text) =>
  html`<div role="status" class="row"><i class="task-ring" aria-hidden="true"></i>${text}</div>`;
window.addEventListener('session-ended', () => running.clear());

function busy(ctx) {
  return ctx.nodes.find((node) => running.has(node));
}
function draw(ctx) {
  if (!active(ctx)) return;
  const { el, nodes, results } = ctx;
  const missing = results.flatMap(({ tools }) => tools.filter((t) => !t.ready && t.required));
  const skipped = results.some((row) => row.reason);
  const inProgress = busy(ctx);
  const title = inProgress
    ? 'Установка и проверка'
    : missing.length
      ? 'Не хватает компонентов · ' + missing.length
      : skipped
        ? 'Проверьте компоненты сервера'
        : 'Компоненты готовы';
  const wasOpen = el.querySelector('details')?.open;
  paint(
    el,
    html`<details
      class="deploy-tools"
      ${inProgress || missing.length || ctx.note || wasOpen ? 'open' : ''}
    >
      <summary class="${missing.length ? 'gold' : ''}">${title}</summary>
      <div class="col">
        ${inProgress ? spinner(server(inProgress) + ' · ' + running.get(inProgress).message) : ''}
        ${ctx.note ? html`<small class="break ${ctx.error ? 'warn' : 'good'}" role="status">${ctx.note}</small>` : ''}
        ${results.map(({ node, reason, tools, manager }, index) => {
          const required = tools
            .filter((t) => t.required && !t.ready)
            .map((t) => labels[t.kind] || t.kind);
          const permission = accessIssue('packages', { node: accessNode(node) });
          const rows = tools.map(
            (t, i) =>
              html`<div class="list-row">
                <div class="grow break">
                  <b>${labels[t.kind]}</b>${t.version ? ' · ' + t.version : ''}
                  <small class="${t.ready ? 'good' : t.required ? 'warn' : ''}">
                    ${t.ready ? 'Готово' : t.reason}</small
                  >
                </div>
                ${manager && t.providers.length ? button('deploy-tool', t.ready ? 'Проверить обновления' : 'Проверить установку', { id: index + '/' + i, disabled: !!inProgress, title: (t.ready ? 'Проверить обновления ' : 'Проверить установку ') + labels[t.kind] + ' · ' + server(node) }) : ''}
              </div>`,
          );
          const other = rows.filter((_, i) => !missing.includes(tools[i]));
          return html`<div>
            <b class="break">${server(node)}</b>
            ${reason ? html`<small class="break">${reason}</small>` : ''}
            ${rows.filter((_, i) => missing.includes(tools[i]))}
            ${required.length ? html`<p class="break" data-required-tools>Подготовьте ${required.join(', ')} на сервере ${server(node)}. После установки нажмите «Проверить снова». Поля проекта сохранятся.</p>` : ''}
            ${manager && required.length && permission ? html`<small>Компоненты можно установить в терминале. Для установки через панель нужно отдельное разрешение.</small>${accessNote(permission, { refresh: false })}` : ''}
            ${
              other.length && missing.length
                ? html`<details>
                    <summary>Остальные компоненты · ${other.length}</summary>
                    ${other}
                  </details>`
                : other
            }
            ${!manager && tools.length ? html`<small>Установка из панели доступна на серверах с APT или DNF.</small>` : ''}
          </div>`;
        })}
        <div class="actions">
          ${button('recheck-tools', 'Проверить снова', { symbol: 'rotate', disabled: !!inProgress })}
        </div>
      </div>
    </details>`,
  );
}

async function probe(ctx) {
  const seq = ++ctx.seq;
  if (!ctx.results.length) paint(ctx.el, spinner('Проверяем компоненты сервера…'));
  ctx.checking = Promise.all(
    ctx.nodes.map(async (node) => {
      try {
        const r = await call(
          'package-requirements',
          ctx.requirements,
          AbortSignal.timeout(20000),
          node,
        );
        return { ...r, node, tools: r.tools || [] };
      } catch (error) {
        return {
          node,
          tools: [],
          reason: error.message + ' Проверьте подключение и версию агента.',
        };
      }
    }),
  );
  const results = await ctx.checking;
  if (!active(ctx) || ctx.seq !== seq) return;
  ctx.checking = null;
  ctx.results = results;
  draw(ctx);
}

function check(el, nodes, method, git, ssh, runtime) {
  if (!el) return;
  const requirements = { method, git, ssh, ...(runtime ? { runtime } : {}) };
  const signature = JSON.stringify([nodes, requirements]);
  const old = contexts.get(el);
  if (old?.signature === signature) return;
  const ctx = { el, nodes, main: state.node, signature, requirements, results: [], seq: 0 };
  contexts.set(el, ctx);
  if (!nodes.length || (!git && method === 'systemd') || !(state.accessVersion >= 6)) {
    el.replaceChildren();
    el.hidden = true;
    return;
  }
  el.hidden = false;
  probe(ctx);
}
export function checkDraft(f) {
  const el = f.querySelector('[data-deploy-tools]');
  const git = !!f.recipe?.repo || f.dataset.source === 'git';
  let nodes = [];
  try {
    nodes = selected(f);
  } catch {
    /* The form reports invalid selections before submission. */
  }
  const method = f.elements.method.value;
  const profile = git && method === 'systemd' ? f.code?.item?.id : '';
  let runtime;
  if (profile === 'fastapi' || profile?.startsWith('python-'))
    runtime = f.elements.build.value.includes('-m venv') ? 'python-venv' : 'python';
  else if (profile === 'node' || profile?.startsWith('node-')) runtime = 'node';
  else if (profile === 'dotnet') runtime = 'dotnet';
  check(el, nodes, method, git, git && sshLink(f.elements.repo.value), runtime);
}
export function checkProject(p) {
  check($('#instance-tools'), [state.node], p.method, !!p.repo, sshLink(p.repo));
}
export async function verifyDraft(f, gitOnly = false) {
  checkDraft(f);
  const el = f.querySelector('[data-deploy-tools]');
  const ctx = contexts.get(el);
  if (!ctx || !active(ctx) || el.hidden) return;
  if (ctx.checking) {
    const seq = ctx.seq;
    await ctx.checking;
    if (!active(ctx) || seq !== ctx.seq)
      throw Error('Выбор сервера или способ запуска изменился. Проверьте компоненты заново.');
  }
  const pending = busy(ctx);
  const missing = ctx.results.find((row) =>
    row.tools.some((t) => t.required && !t.ready && (!gitOnly || ['git', 'ssh'].includes(t.kind))),
  );
  if (!pending && !missing) return;
  el.querySelector('details')?.setAttribute('open', '');
  el.scrollIntoView({ block: 'center' });
  if (pending) throw Error('Дождитесь проверки пакетов на сервере ' + server(pending) + '.');
  throw Error(
    'Установите нужные компоненты на сервере ' +
      server(missing.node) +
      ' или нажмите «Проверить снова».',
  );
}

async function apply(ctx, node, operation, request) {
  if (!active(ctx) || running.has(node)) throw Error('Проверьте сервер и текущие операции.');
  const message =
    operation === 'package-refresh'
      ? 'Обновляем список доступных пакетов…'
      : 'Сверяем план, применяем и проверяем версии…';
  const operationState = { message };
  running.set(node, operationState);
  close();
  ctx.note = '';
  draw(ctx);
  try {
    const result = await confirmedMutation(node, operation, request);
    if (!signedIn()) return;
    if (!result) ctx.note = 'Запрос отправлен владельцу на подтверждение.';
    else if (result.scheduled) ctx.note = 'Окно обслуживания сохранено.';
    else if (operation === 'package-refresh')
      ctx.note = 'Список пакетов обновлён. Проверьте установку ещё раз.';
    else
      ctx.note = result.unchanged
        ? 'Пакеты уже установлены.'
        : 'Версии пакетов проверены. Вы можете продолжить работу.';
    const warning = writeWarning(result);
    if (warning) ctx.note += ' ' + warning;
    ctx.error = !!warning;
  } catch (e) {
    ctx.note = e.message;
    ctx.error = true;
  } finally {
    if (running.get(node) !== operationState) return;
    running.delete(node);
    const latest = contexts.get($('[data-deploy-tools]'));
    if (latest && active(latest)) {
      if (latest.nodes.includes(node) && ctx.note) {
        latest.note = server(node) + ' · ' + ctx.note;
        latest.error = ctx.error;
      }
      await probe(latest);
    } else if (signedIn() && state.node === node && ctx.note) toast(ctx.note);
  }
}

on('recheck-tools', async (_, b) => {
  const ctx = contexts.get(b.closest('[data-deploy-tools]'));
  if (!ctx) return;
  ctx.note = '';
  b.disabled = true;
  b.textContent = 'Проверяем…';
  await probe(ctx);
});
on('deploy-tool', async (id, b) => {
  const ctx = contexts.get(b.closest('[data-deploy-tools]'));
  const [i, j] = id.split('/').map(Number);
  const { node, tools } = ctx.results[i];
  const tool = tools[j];
  dialog(
    labels[tool.kind] + ' · ' + server(node),
    html`<div id="deploy-package-check">${spinner('Читаем доступные версии…')}</div>`,
  );
  const slot = $('#deploy-package-check');
  let available;
  try {
    available = await call('package-list', {}, undefined, node);
  } catch (error) {
    if (slot.isConnected)
      paint(
        slot,
        html`<p role="alert">${error.message}</p>
          ${button('close', 'Закрыть')}`,
      );
    return;
  }
  if (!slot.isConnected || !active(ctx)) return;
  if (needsRepair(available)) {
    paint(
      slot,
      html`<p role="alert">
        Сначала завершите настройку dpkg в системных пакетах выбранного сервера.
      </p>`,
    );
    return;
  }
  if (available.busy || !available.available || available.pending) {
    paint(
      slot,
      html`<p>
        ${available.busy ? 'Пакетный менеджер уже занят. Дождитесь окончания операции.' : available.pending ? 'Для этого сервера уже запланировано обслуживание ОС.' : available.reason || 'Проверка пакетов недоступна.'}
      </p>`,
    );
    return;
  }
  const candidates = available.choices.filter((p) => tool.providers.includes(p.name));
  const installed = candidates.filter((p) => p.current);
  const rows = (installed.length && tool.ready ? installed : candidates).map((p) => {
    const update = available.updates.find((row) => row.id === p.id);
    const item = update || p;
    let reason = '';
    if (item.held) reason = 'Версия удерживается на сервере.';
    else if (item.name === 'docker-compose' && !/^(?:\d+:)?(?:[2-9]|\d{2,})\./.test(item.version))
      reason = 'Нужен Docker Compose версии 2 или новее.';
    else if (p.current && !update)
      reason = tool.ready
        ? 'Обновлений нет.'
        : 'Пакет установлен. Проверьте программу и состояние службы.';
    else if (!item.trusted) reason = 'Подпись или источник не подтверждены.';
    return { item, reason, mode: p.current ? 'upgrade' : 'install' };
  });
  const permission = accessIssue('packages', { node: accessNode(node) });
  dialogs.set(slot, { ctx, node, rows });
  paint(
    slot,
    html`<div class="col">
      <p>
        Проверка и установка не закроют форму. Адрес проекта и введённые параметры останутся в этой
        вкладке.
      </p>
      ${accessNote(permission, { open: true, refresh: false })}
      ${!rows.length ? html`<p class="warn">В подключённых источниках нет подходящего компонента. Проверьте репозитории и обновите список пакетов.</p>` : ''}
      ${rows.map(
        ({ item, reason, mode }, idx) =>
          html`<div class="grant-row">
            <b class="break">${item.name} · ${item.arch}</b>
            <small class="break"
              >${item.current ? item.current + (item.version && item.current !== item.version ? ' → ' + item.version : '') : item.version}
              · ${item.source}</small
            >
            ${reason ? html`<small class="warn">${reason}</small>` : button('deploy-package-plan', mode === 'upgrade' ? 'План обновления' : 'План установки', { id: idx, kind: 'primary' })}
          </div>`,
      )}
      <div class="actions">
        ${button('close', 'Закрыть')}
        ${button('deploy-package-refresh', 'Обновить список из репозиториев', { symbol: 'rotate', disabled: !!permission })}
      </div>
    </div>`,
  );
});
on('deploy-package-plan', (idx) => {
  const { ctx, node, rows } = dialogs.get($('#deploy-package-check'));
  const { item, mode, reason } = rows[Number(idx)];
  if (!active(ctx) || reason) throw Error('Проверьте доступные версии заново.');
  return review(mode, mode === 'upgrade' ? { packages: [item.id] } : { component: item.name }, {
    node,
    valid: () => active(ctx),
    apply: (op, payload) => apply(ctx, node, op, payload),
  });
});
on('deploy-package-refresh', () => {
  const { ctx, node } = dialogs.get($('#deploy-package-check'));
  confirmAction(
    'Обновить список пакетов?',
    server(node) + ' запросит сведения у подключённых репозиториев. Сами пакеты не изменятся.',
    'Обновить список',
    () => apply(ctx, node, 'package-refresh', {}),
    'primary',
  );
});
