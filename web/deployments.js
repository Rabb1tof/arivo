// The server owns a job. Leaving the editor never cancels or resubmits it.
import { $, html, paint, button, icon, on, stamp } from './components.js';
import { state, signedIn, request, refresh } from './client.js';

const tasks = new Map();
const hidden = new Set();
let timer,
  epoch = 0;
const storage = 'arivo-pending-jobs';
// Retain only job and node identifiers across a reload, never the submitted configuration.
const restoring = new Map();
const list = () => Array.from(tasks.values()).sort((a, b) => b.started - a.started);
const path = (node, op) => 'nodes/' + encodeURIComponent(node) + '/' + op;
const isActive = (t) => t.state === 'running';
export const deploying = (id) =>
  list().find((t) => t.node === state.node && t.target === id && isActive(t));
export const pending = () => list().filter((t) => t.node === state.node && isActive(t));
export const currentTask = (id) => list().find((t) => t.node === state.node && t.target === id);
export const taskBadge = () =>
  html`<span class="task-badge"><i class="task-ring"></i>Развёртывание</span>`;

function rememberJobs() {
  try {
    const jobs = new Map(restoring);
    for (const t of list()) if (isActive(t)) jobs.set(t.id, t.node);
    if (jobs.size) sessionStorage.setItem(storage, JSON.stringify([...jobs]));
    else sessionStorage.removeItem(storage);
  } catch {
    /* the server remains the source of truth */
  }
}
function draw() {
  const target = $('#deploy-dock');
  if (!target) return;
  const items = list().filter(
    (t) => !hidden.has(t.id) && (isActive(t) || Date.now() - t.completed < 15000),
  );
  target.hidden = !items.length;
  paint(
    target,
    html`${items.slice(0, 4).map((t) => {
      const server = state.nodes.find((n) => n.id === t.node);
      const name = server?.name || server?.snapshot?.host?.name || 'Сервер';
      const label = isActive(t) ? 'Развёртывание' : t.state === 'done' ? 'Готово' : 'Ошибка деплоя';
      return html`<div class="task-notice" data-job="${t.id}" data-state="${t.state}">
        <button class="task-link" type="button" data-action="jump-task" data-id="${t.id}">
          ${isActive(t) ? html`<i class="task-ring"></i>` : icon(t.state === 'done' ? 'check' : 'alerts', 20)}
          <span class="grow break"
            ><b>${label} · ${t.target}</b
            ><small>${name} · ${t.method} · ${stamp(t.started, false)}</small>
            ${!isActive(t) && t.message ? html`<small class="break">${t.message}</small>` : ''}</span
          >
        </button>
        ${isActive(t) ? '' : button('dismiss-task', icon('close', 16), { id: t.id, title: 'Скрыть результат', kind: 'ghost' })}
      </div>`;
    })}`,
  );
}

function accept(node, task, notify = true) {
  const before = tasks.get(task.id);
  if (before && (before.state === task.state || !isActive(before))) return false;
  if (!before && !isActive(task) && restoring.get(task.id) !== node) return false;
  restoring.delete(task.id);
  const next = { ...task, node, completed: isActive(task) ? 0 : Date.now() };
  tasks.set(task.id, next);
  if (
    notify &&
    node === state.node &&
    ['overview', 'projects', 'project', 'branches'].includes(state.route) &&
    !$('#modal').open
  )
    refresh();
  return true;
}

async function sync(node, generation, notify = true) {
  try {
    const data = await request(path(node, 'deployment-tasks'), {}, AbortSignal.timeout(4500));
    if (generation !== epoch || !signedIn()) return;
    let changed = false;
    for (const task of data) changed = accept(node, task, notify) || changed;
    for (const t of list()) {
      if (
        t.node === node &&
        isActive(t) &&
        !data.some((x) => x.id === t.id) &&
        !t.submitted &&
        Date.now() - t.started * 1000 > 10000
      ) {
        changed =
          accept(
            node,
            {
              ...t,
              state: 'failed',
              message: 'Состояние задания недоступно. Проверьте историю инстанса.',
            },
            notify,
          ) || changed;
      }
    }
    // A successful snapshot is authoritative for that node. An expired
    // job is gone after a restart or after the server's retention window.
    for (const [id, source] of restoring) {
      if (source !== node) continue;
      restoring.delete(id);
      changed = true;
    }
    if (changed) {
      rememberJobs();
      draw();
    }
  } catch {
    /* retry on reconnection without repeating a deploy */
  }
}
function schedule() {
  clearTimeout(timer);
  if (!signedIn() || document.hidden) return;
  const running = list().filter(isActive);
  const recentlyFinished = list().some((t) => t.completed > 0);
  timer = setTimeout(
    async () => {
      const generation = epoch;
      const monitors = new Set([state.node, ...running.map((t) => t.node), ...restoring.values()]);
      await Promise.all([...monitors].map((id) => sync(id, generation)));
      if (generation !== epoch) return;
      for (const t of list())
        if (t.completed && Date.now() - t.completed >= 15000) {
          tasks.delete(t.id);
          hidden.delete(t.id);
        }
      draw();
      schedule();
    },
    running.length ? 2000 : recentlyFinished ? 5000 : 15000,
  );
}
export async function watchTasks() {
  const generation = ++epoch;
  clearTimeout(timer);
  const ids = new Set([
    state.node,
    ...list()
      .filter(isActive)
      .map((t) => t.node),
  ]);
  try {
    for (const [job, node] of JSON.parse(sessionStorage.getItem(storage) || '[]')) {
      if (!state.nodes.some((n) => n.id === node)) continue;
      ids.add(node);
      if (!tasks.has(job)) restoring.set(job, node);
    }
  } catch {
    /* missing storage */
  }
  await Promise.all([...ids].map((id) => sync(id, generation, false)));
  if (generation === epoch) {
    draw();
    schedule();
  }
}
export async function submitDeployment(payload, targetConfig = payload.config) {
  const node = state.node,
    { project, instance, method } = targetConfig;
  const id = crypto.randomUUID();
  const target = project + ':' + instance;
  if (deploying(target)) throw Error('Этот инстанс уже разворачивается.');
  const task = {
    node,
    id,
    target,
    method,
    started: Math.floor(Date.now() / 1000),
    state: 'running',
    submitted: true,
  };
  accept(node, task, false);
  rememberJobs();
  draw();
  schedule();
  try {
    const result = await request(path(node, 'deploy'), { ...payload, request_id: id });
    if (tasks.has(id))
      accept(node, { ...task, state: 'done', message: 'Версия ' + result.version });
    return result;
  } catch (error) {
    if (tasks.has(id)) {
      if (error instanceof TypeError) {
        tasks.get(id).submitted = false;
        await sync(node, epoch);
      } else accept(node, { ...task, state: 'failed', message: error.message });
    }
    throw error;
  } finally {
    rememberJobs();
    draw();
    schedule();
  }
}
on('dismiss-task', (id) => {
  hidden.add(id);
  draw();
});
on('jump-task', (id) => {
  const t = tasks.get(id);
  if (t)
    window.dispatchEvent(new CustomEvent('task-open', { detail: { node: t.node, id: t.target } }));
});
window.addEventListener('signed-out', () => {
  epoch++;
  clearTimeout(timer);
  tasks.clear();
  hidden.clear();
  restoring.clear();
  rememberJobs();
  draw();
});
document.addEventListener('visibilitychange', () => {
  if (document.hidden) clearTimeout(timer);
  else if (signedIn()) void watchTasks();
});
