import { number } from './format.js';
import {
  phrase,
  translated,
  separateText,
  setText,
  MessageError,
  errorText,
  eventCaption,
} from './language.js';
// The server owns a job. Leaving the editor never cancels or resubmits it.
import { $, html, paint, button, icon, on, stamp } from './components.js';
import {
  state,
  signedIn,
  panel,
  mutate,
  request,
  responseError,
  backgroundRefresh,
  requestId,
  go,
  pendingJobKey,
  savedJobs,
} from './client.js';
import { checkPublication, reviewPorts } from './firewall.js';
import { instanceState } from './instance-state.js';
import { imageUpdateWarning, showServiceReceipt } from './operation-center.js';

const tasks = new Map();
const hidden = new Set();
let timer,
  epoch = 0;
// Keep job and node IDs and, for tagged launches, a fingerprint. Never save the form.
const restoring = new Map();
let portChecks = Promise.resolve();
// The server timestamps tasks in seconds. Prefer the newer submission on a tie.
const list = () =>
  Array.from(tasks.values())
    .reverse()
    .sort((a, b) => b.started - a.started);
const path = (node, op) => 'nodes/' + encodeURIComponent(node) + '/' + op;
const isActive = (t) => t.state === 'running';
const operations = {
  deploy: phrase('inbox.deploy'),
  'dependency-apply': phrase('task.dependencies'),
  'template-apply': phrase('operation.template'),
  'bind-domains': phrase('task.addresses'),
  lifecycle: phrase('task.changing'),
  'remove-instance': phrase('task.removing'),
  'service-control': phrase('operation.service'),
  'service-restart': phrase('operation.restart'),
  'project-version': phrase('task.version'),
  preview: phrase('task.compose'),
};
const isProject = (t) => !['service-control', 'preview', 'project-version'].includes(t.operation);
export const deploying = (id) =>
  list().find((t) => isProject(t) && t.node === state.node && t.target === id && isActive(t));
export const pending = () =>
  list().filter((t) => isProject(t) && t.node === state.node && isActive(t));
export const currentTask = (id) => list().find((t) => t.node === state.node && t.target === id);
const lifecycle = {
  start: phrase('task.starting'),
  stop: phrase('task.stopping'),
  restart: phrase('task.restarting'),
  rollback: phrase('task.rollback'),
  reconcile: phrase('task.reconcile'),
};
const taskLabel = (t) =>
  (t?.operation === 'lifecycle' && lifecycle[t.action]) ||
  operations[t?.operation] ||
  phrase('inbox.deploy');
export const taskBadge = (t) =>
  html`<span class="task-badge"><i class="task-ring"></i>${taskLabel(t)}</span>`;

function rememberJobs() {
  try {
    const jobs = new Map(restoring);
    for (const t of list()) if (isActive(t)) jobs.set(t.id, t);
    const saved = Array.from(jobs, ([id, { node, verifyTag }]) =>
      verifyTag ? [id, node, verifyTag] : [id, node],
    );
    if (saved.length) sessionStorage.setItem(pendingJobKey, JSON.stringify(saved));
    else sessionStorage.removeItem(pendingJobKey);
  } catch {
    /* the server remains the source of truth */
  }
}
function draw() {
  const target = $('#deploy-dock');
  if (!target) return;
  for (const badge of document.querySelectorAll('[data-operation-count]')) {
    const count = list().filter(isActive).length;
    setText(badge, number(count, 0));
    badge.hidden = !count;
  }
  const items = list().filter(
    (t) => !hidden.has(t.id) && (isActive(t) || Date.now() - t.completed < 15000),
  );
  target.hidden = !items.length;
  paint(
    target,
    html`${items.slice(0, 4).map((t) => {
      const server = state.nodes.find((n) => n.id === t.node);
      const name = server?.name || server?.snapshot?.host?.name || phrase('common.server');
      const label = isActive(t)
        ? taskLabel(t)
        : t.waiting
          ? phrase('operation.pending')
          : t.cleanup_pending || t.state === 'unknown'
            ? phrase('task.review')
            : t.state === 'done'
              ? phrase('release.done')
              : phrase('task.failed');
      return html`<div
        class="task-notice"
        data-job="${t.id}"
        data-state="${t.state}"
        data-quiet="${t.state === 'done' && !t.waiting && !t.cleanup_pending}"
      >
        <button class="task-link" type="button" data-action="jump-task" data-id="${t.id}">
          ${isActive(t) ? html`<i class="task-ring"></i>` : icon(t.state === 'done' && !t.cleanup_pending ? 'check' : 'alerts', 20)}
          <span class="grow break"
            ><b>${label} · ${t.target}</b
            ><small
              >${separateText([name, t.method, stamp(t.started, false)].filter(Boolean))}</small
            >
            ${!isActive(t) && t.message ? html`<small class="break">${t.message}</small>` : ''}</span
          >
        </button>
        ${isActive(t) ? '' : button('dismiss-task', icon('close', 16), { id: t.id, title: phrase('task.hide'), kind: 'ghost' })}
      </div>`;
    })}`,
  );
}

function accept(node, task, notify = true) {
  const before = tasks.get(task.id);
  if (
    before &&
    (before.state === task.state ||
      (!isActive(before) &&
        !(
          before.state === 'unknown' &&
          before.node === node &&
          before.target === task.target &&
          ['done', 'failed'].includes(task.state)
        )))
  )
    return false;
  const saved = restoring.get(task.id);
  if (!before && !isActive(task) && saved?.node !== node) return false;
  const review = before?.review || task.review || saved?.node === node;
  restoring.delete(task.id);
  const next = { ...before, ...task, node, review, completed: isActive(task) ? 0 : Date.now() };
  if (saved?.verifyTag) next.verifyTag = saved.verifyTag;
  // The initiating form is gone after F5. Check the saved route once, even
  // when the first reply is already terminal, without replaying the deploy.
  if (review && next.state === 'done' && ['bind-domains', 'deploy'].includes(next.operation)) {
    const generation = epoch;
    portChecks = portChecks.then(() =>
      generation === epoch && signedIn() ? reviewPorts(next.target, node) : undefined,
    );
  }
  if (isActive(next)) {
    for (const old of list()) {
      if (old.node === node && old.target === task.target && !isActive(old)) hidden.add(old.id);
    }
  }
  tasks.set(task.id, next);
  if (
    notify &&
    node === state.node &&
    next.operation === 'remove-instance' &&
    next.state === 'done' &&
    !$('#modal').open
  ) {
    if (
      ['project', 'project-logs', 'project-metrics', 'branches', 'edit-project'].includes(
        state.route,
      ) &&
      state.id === next.target
    ) {
      go('projects');
      return true;
    }
    if (state.route === 'workload' && next.targets?.includes(state.id)) {
      go('services');
      return true;
    }
  }
  if (
    notify &&
    node === state.node &&
    ([
      'overview',
      'monitor',
      'projects',
      'dependencies',
      'project',
      'project-logs',
      'project-metrics',
      'branches',
      'services',
      'workload',
      'domains',
      'ports',
      'proxy',
    ].includes(state.route) ||
      (state.route === 'edit-project' &&
        state.id === task.target &&
        !isActive(task) &&
        isProject(task) &&
        !$('#deploy-form')?.dataset.dirty))
  )
    backgroundRefresh();
  return true;
}

async function sync(node, generation, notify = true) {
  try {
    const data = await request(path(node, 'deployment-tasks'), {}, AbortSignal.timeout(4500));
    if (generation !== epoch || !signedIn()) return;
    let changed = false;
    for (const task of data) {
      // Progress can finish before the receipt. It cannot confirm which
      // tag started or resolve a mismatch reported by the full reply.
      const current = tasks.get(task.id) || restoring.get(task.id);
      if (current?.verifyTag) {
        if (current.node !== node || task.operation !== 'deploy') continue;
        if (task.state === 'done') {
          if (current.submitted || current.completed) continue;
          // The original poll was lost on reload. Keep the task active until
          // its own receipt arrives, even if this was the first snapshot.
          if (!tasks.has(task.id)) {
            changed = accept(node, { ...task, state: 'running' }, notify) || changed;
          }
          const pending = tasks.get(task.id);
          pending.submitted = true;
          void recoverTaggedDeploy(pending);
          continue;
        }
      }
      // The progress stream can finish before the receipt poll after a reload.
      const key = task.presentation?.key;
      const label = typeof key === 'string' && key.startsWith('server.') && eventCaption(task);
      changed = accept(node, label ? { ...task, message: label } : task, notify) || changed;
    }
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
              state: 'unknown',
              message: phrase('task.lost'),
            },
            notify,
          ) || changed;
      }
    }
    // F5 can race the first task snapshot while the operation is still
    // reserving its id. Keep the marker briefly without replaying the POST.
    for (const [id, saved] of restoring) {
      if (saved.node !== node) continue;
      if (Date.now() - saved.since < 15000) continue;
      restoring.delete(id);
      changed = true;
      if (node === state.node) backgroundRefresh();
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
      const monitors = new Set([state.node, ...running.map((t) => t.node)]);
      for (const saved of restoring.values()) monitors.add(saved.node);
      await Promise.all([...monitors].map((id) => sync(id, generation)));
      if (generation !== epoch) return;
      for (const t of list())
        if (t.completed && Date.now() - t.completed >= 15000) {
          tasks.delete(t.id);
          hidden.delete(t.id);
        }
      rememberJobs();
      draw();
      schedule();
    },
    running.length || restoring.size ? 2000 : recentlyFinished ? 5000 : 15000,
  );
}
export async function watchTasks(notify = false) {
  const generation = ++epoch;
  clearTimeout(timer);
  const ids = new Set([
    state.node,
    ...list()
      .filter(isActive)
      .map((t) => t.node),
  ]);
  for (const [job, node, verifyTag] of savedJobs()) {
    if (!state.nodes.some((n) => n.id === node)) continue;
    ids.add(node);
    if (!tasks.has(job) && !restoring.has(job)) {
      restoring.set(job, { node, verifyTag, since: Date.now() });
    }
  }
  await Promise.all([...ids].map((id) => sync(id, generation, notify)));
  if (generation === epoch) {
    draw();
    schedule();
  }
}
export function observePlacement(plan) {
  for (const step of plan.targets) {
    accept(
      step.node,
      {
        id: step.request_id,
        target: plan.instance,
        operation: 'deploy',
        review: !!(plan.publish || plan.domains.some((name) => !name.endsWith('.test'))),
        method: plan.method,
        started: plan.created,
        state: step.state,
        message: step.message,
      },
      false,
    );
  }
  rememberJobs();
  draw();
  schedule();
}
export const submitDeployment = (payload, targetConfig = payload.config, node = state.node) =>
  submitTask('deploy', payload, targetConfig, node);

const interrupted = (error) =>
  error instanceof TypeError ||
  error.name === 'SyntaxError' ||
  error.name === 'TimeoutError' ||
  (!error.apiError && [404, 502, 503, 504].includes(error.status)) ||
  error.code === 'task_pending';

const unconfirmed = () =>
  Object.assign(new MessageError(phrase('task.unconfirmed')), { unknownOutcome: true });

async function tagFingerprint({ id, node, target }, { template, image_tag }) {
  try {
    const data = JSON.stringify([id, node, target, template, image_tag]);
    const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(data));
    return btoa(String.fromCharCode(...new Uint8Array(hash)));
  } catch {
    // Web Crypto may be unavailable on an HTTP origin.
    return null;
  }
}

function runningTaggedDeploy(result, target) {
  return (
    result?.id === target &&
    typeof result.template === 'string' &&
    typeof result.image_tag === 'string' &&
    (!result.template_images || result.template_images.selected_tag === result.image_tag) &&
    instanceState(result) === 'running' &&
    typeof result.runtime.release === 'string' &&
    /^[a-f0-9]{32}$/.test(result.runtime.release)
  );
}

async function recoverTaggedDeploy(task) {
  const { node, id, target, verifyTag } = task;
  let outcome;
  try {
    // Only the local executor provides the original browser receipt.
    if (node !== 'local' || typeof verifyTag !== 'string') throw unconfirmed();
    const result = await projectResult(node, id, target, true);
    if (!runningTaggedDeploy(result, target) || (await tagFingerprint(task, result)) !== verifyTag)
      throw unconfirmed();
    outcome = { state: 'done', message: phrase('template_tag.current', { tag: result.image_tag }) };
  } catch {
    outcome = { state: 'unknown', message: phrase('task.unconfirmed') };
  }
  if (!signedIn() || tasks.get(id) !== task) return;
  accept(node, { ...task, ...outcome });
  rememberJobs();
  draw();
  schedule();
}

async function sendTask({ node, id, operation, target }, payload) {
  const imageWrite = operation === 'template-apply' || operation === 'deploy';
  const delegated = state.member && state.access?.role !== 'owner';
  const local =
    node === 'local' &&
    [
      'deploy',
      'dependency-apply',
      'template-apply',
      'bind-domains',
      'lifecycle',
      'remove-instance',
    ].includes(operation);
  // This is the only write. The local proxy can close it even before the
  // acknowledgement reaches the browser when a listener is added or removed.
  try {
    const reply = await request(
      path(node, operation),
      { ...payload, request_id: id },
      local ? AbortSignal.timeout(8000) : undefined,
      local && ['lifecycle', 'remove-instance'].includes(operation),
      local,
    );
    if (!local || !reply?.accepted) return reply;
  } catch (error) {
    if (imageWrite && delegated && interrupted(error)) {
      // Delegated writes have a separate panel receipt. The node operation
      // ID differs, so never try to locate this request on the executor.
      const inbox = await panel('inbox', {}, AbortSignal.timeout(4500)).catch(() => null);
      const row = inbox?.items?.find(
        (r) =>
          r.operation_id === id &&
          r.operation === 'node.' + operation &&
          r.node === node &&
          r.resource === target,
      );
      if (['pending', 'running'].includes(row?.state)) return row;
      if (row?.state === 'done' && operation === 'template-apply' && row.result?.release)
        return { ...row.result, id: target };
      throw unconfirmed();
    }
    if (!local || !interrupted(error)) throw error;
  }
  return projectResult(node, id, target, imageWrite);
}

async function projectResult(node, id, target, imageWrite) {
  let unreachable = Date.now();
  for (let delay = 200; signedIn() && tasks.has(id); delay = Math.min(delay * 1.5, 2000)) {
    await new Promise((resolve) => setTimeout(resolve, delay));
    if (!signedIn() || !tasks.has(id)) break;
    let response;
    try {
      response = await request(path(node, 'project-result'), { id }, AbortSignal.timeout(4500));
    } catch (error) {
      if (imageWrite && !interrupted(error)) throw unconfirmed();
      if (!interrupted(error)) throw error;
    }
    if (response?.state === 'done') {
      if (imageWrite && (!response.result || response.result.id !== target)) throw unconfirmed();
      return response.result;
    }
    if (response?.state === 'failed') throw responseError(response, phrase('task.failed'));
    if (response?.state === 'unknown') throw unconfirmed();
    if (response?.state === 'running') unreachable = Date.now();
    if (Date.now() - unreachable > (response?.state === 'missing' ? 15000 : 60000))
      throw Object.assign(new MessageError(phrase('task.verify')), { unknownOutcome: true });
  }
  throw new DOMException(translated('task.running'), 'AbortError');
}

// A delegated write returns a panel receipt. The executor has a different
// request ID, so a lost reply must be reconciled in the inbox, never by POSTing again.
const serviceRequests = new Set();
export async function serviceRequest(operation, payload, node, marker) {
  const member = state.member;
  if (!member || state.access?.role === 'owner') return mutate(operation, payload, node);
  const target = payload.id;
  const key = JSON.stringify([member, node, target]);
  if (serviceRequests.has(key))
    throw new MessageError(phrase('task.wait', { task: operations[operation], target }));
  const id = requestId();
  const hash = location.hash;
  const access = state.access;
  const current = () =>
    signedIn() &&
    state.member === member &&
    state.access === access &&
    node === state.node &&
    hash === location.hash &&
    (!marker || (marker.isConnected && marker.closest('dialog[open]')));
  serviceRequests.add(key);
  let reply;
  try {
    reply = await mutate(operation, payload, node, { requestId: id });
  } catch (error) {
    if (!current()) return null;
    if (error.apiError && !error.unknownOutcome && error.status < 500) throw error;
    const inbox = await panel('inbox').catch(() => null);
    reply = inbox?.items?.find((row) => row.operation_id === id);
  } finally {
    serviceRequests.delete(key);
  }
  if (!current()) return null;
  if (
    reply?.operation_id !== id ||
    reply.operation !== 'node.' + operation ||
    (reply.summary?.action !== undefined &&
      reply.summary.action !== (operation === 'service-restart' ? 'restart' : payload.action)) ||
    reply.node !== node ||
    reply.resource !== target
  )
    throw new MessageError(phrase('task.lost'));
  if (reply.state === 'done') {
    const result = reply.result;
    const valid =
      payload.action === 'check'
        ? Array.isArray(result?.items) &&
          result.items.length &&
          typeof result.available === 'boolean' &&
          (!result.available || (typeof result.check === 'string' && result.check))
        : payload.action === 'update'
          ? Number.isSafeInteger(result?.updated) && result.updated > 0
          : result?.ok === true;
    if (!valid || result.error || (result.state && result.state !== 'done'))
      throw new MessageError(phrase('task.lost'));
    if (operation === 'service-control' && payload.action !== 'check') backgroundRefresh();
    return result;
  }
  if (marker || !$('#modal').open) showServiceReceipt(reply);
  return null;
}

export async function submitTask(operation, payload, targetConfig, node = state.node) {
  if (operation === 'service-control' && state.member && state.access?.role !== 'owner')
    return serviceRequest(operation, payload, node);
  const { project, instance, method } = targetConfig;
  const id = requestId();
  const target = targetConfig.id || project + ':' + instance;
  const active = list().find(
    (t) =>
      t.target === target &&
      t.node === node &&
      isActive(t) &&
      !['preview', 'project-version'].includes(t.operation),
  );
  if (active)
    throw new MessageError(
      phrase('task.wait', {
        task: operations[active.operation] || phrase('inbox.job'),
        target,
      }),
    );
  const task = {
    node,
    id,
    target,
    operation,
    action: payload.action,
    targets: targetConfig.runtime?.targets,
    method,
    started: Math.floor(Date.now() / 1000),
    state: 'running',
    submitted: true,
    verifyTag: operation === 'deploy' && !!payload.config?.image_tag,
  };
  accept(node, task, operation === 'lifecycle' || operation === 'remove-instance');
  rememberJobs();
  draw();
  schedule();
  try {
    if (task.verifyTag) {
      const fingerprint = await tagFingerprint(task, payload.config);
      if (!signedIn() || !tasks.has(id)) throw new DOMException('', 'AbortError');
      tasks.get(id).verifyTag = fingerprint || true;
      rememberJobs();
    }
    const result = await sendTask(task, payload);
    if (!tasks.has(id) || !signedIn()) return result;
    if (result?.state === 'unknown')
      throw Object.assign(new MessageError(phrase('task.unknown')), {
        unknownOutcome: true,
      });
    const waiting =
      (operation === 'dependency-apply' && result?.state === 'pending') ||
      (['template-apply', 'deploy'].includes(operation) &&
        ['pending', 'running'].includes(result?.state));
    // Both direct replies and recovered receipts must confirm the selection.
    // Legacy deployments without an explicit tag retain their original contract.
    if (
      task.verifyTag &&
      !waiting &&
      (!runningTaggedDeploy(result, target) ||
        result.template !== payload.config.template ||
        result.image_tag !== payload.config.image_tag)
    )
      throw unconfirmed();
    if (
      operation === 'template-apply' &&
      !waiting &&
      payload.image_tag &&
      (result?.id !== target ||
        !result.release ||
        (result.release === targetConfig.release) !== targetConfig.selection_only ||
        result.healthy !== true ||
        result.image_tag !== payload.image_tag ||
        result.selection_only !== targetConfig.selection_only)
    ) {
      throw Object.assign(new MessageError(phrase('task.unconfirmed')), { unknownOutcome: true });
    }
    const message = waiting
      ? phrase('task.forwarded')
      : operation === 'dependency-apply'
        ? phrase('task.updated', { version: result.version })
        : operation === 'remove-instance'
          ? eventCaption(result) || result.message || phrase('task.removed')
          : operation === 'bind-domains'
            ? payload.publish && result.publish
              ? phrase(result.runtime?.running ? 'task.port' : 'task.port_later', {
                  port: String(result.publish),
                })
              : phrase('task.bound')
            : operation === 'deploy'
              ? result.image_tag
                ? phrase('template_tag.current', { tag: result.image_tag })
                : phrase('task.release', { version: result.version })
              : operation === 'lifecycle' && payload.action === 'reconcile'
                ? result.runtime?.running
                  ? phrase('task.confirmed_running')
                  : phrase('task.confirmed_stopped')
                : operation === 'service-control' && result.updated != null
                  ? imageUpdateWarning(result) ||
                    phrase('task.containers', { count: result.updated })
                  : phrase('task.applied');
    accept(node, {
      ...task,
      state: 'done',
      message,
      waiting,
      cleanup_pending: result.cleanup_pending,
    });
    const detachOnly =
      !payload.publish &&
      payload.previous_domains &&
      payload.domains?.every((d) => payload.previous_domains.includes(d));
    if ((operation === 'deploy' && !waiting) || (operation === 'bind-domains' && !detachOnly)) {
      draw();
      await checkPublication(result, node);
    }
    return result;
  } catch (error) {
    if (tasks.has(id)) {
      if (error.unknownOutcome) {
        accept(node, { ...task, state: 'unknown', message: errorText(error) });
      } else if (interrupted(error)) {
        tasks.get(id).submitted = false;
        await sync(node, epoch);
        if (
          ['deploy', 'template-apply'].includes(operation) &&
          tasks.get(id)?.state === 'running'
        ) {
          const uncertain = unconfirmed();
          accept(node, { ...task, state: 'unknown', message: errorText(uncertain) });
          throw uncertain;
        }
      } else accept(node, { ...task, state: 'failed', message: errorText(error) });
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
  rememberJobs();
  draw();
});
on('jump-task', (id) => {
  const t = tasks.get(id);
  if (t)
    window.dispatchEvent(
      new CustomEvent('task-open', {
        detail: {
          node: t.node,
          id: t.operation === 'remove-instance' && t.state === 'done' ? '' : t.target,
          route:
            t.operation === 'remove-instance' && t.state === 'done'
              ? 'projects'
              : t.operation === 'service-control'
                ? 'workload'
                : t.operation === 'dependency-apply'
                  ? 'dependencies'
                  : 'project',
        },
      }),
    );
});
export function initTasks(isReady) {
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
    else if (signedIn() && isReady()) void watchTasks(true);
  });
}
