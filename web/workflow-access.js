// A button is enabled only if one complete assignment covers the operation.
// This is a presentation check. The hub checks the actor and nested rights
// again both when a request is filed and when it is approved.
import { state, panel, requestId, refresh, signedIn } from './client.js';
import { close, toast } from './components.js';

export const memberWorkflow = () => !!state.member && state.access?.role !== 'owner';
const writes = new Set([
  'profile-save',
  'profile-delete',
  'profile-apply',
  'profile-exceptions',
  'trigger-save',
  'trigger-pause',
  'trigger-check',
  'trigger-delete',
  'care-start',
  'care-resume',
  'care-stop',
  'save-storage',
  'save-cleanup',
  'rules-set',
  'package-install',
  'job-save',
  'backup-create',
  'backup-verify',
  'package-upgrade',
  'app-update-start',
  'service-restart',
  'cleanup-run',
]);
const global = new Set([
  'profile-list',
  'profile-save',
  'profile-delete',
  'care-plan',
  'care-status',
  'care-start',
  'care-resume',
  'care-stop',
  'job-preview',
]);

function one(action, node, needed) {
  if (!memberWorkflow()) return true;
  const access = state.access;
  return (access?.workflows || []).some(({ source, all }) => {
    const p = source ? access.groups.find((group) => group.id === source)?.policy : access.policy;
    if (!p) return false;
    const has = (scope, name, server = node, id = '') => {
      const op = scope + '.' + name;
      if (!p.operations.includes(op) || !p.targets.some((t) => t.node === server && !t.project))
        return false;
      const rules = p.rules.filter((rule) => rule.node === server && rule.operation === op);
      const match =
        rules.find((rule) => rule.resource && rule.resource === id) ||
        rules.find((rule) => !rule.resource);
      return writes.has(name)
        ? (match?.mode || p.mode) !== 'deny'
        : !match || match.mode === 'allow';
    };
    const whole = global.has(action);
    if ((whole && !all) || !has('panel', action, whole ? 'local' : node)) return false;
    return !needed || needed(has, p, all);
  });
}

export function canRule(action, spec = null) {
  return one('trigger-' + action, state.node, (has) => {
    if (!spec) return true;
    if (spec.signal === 'disk' && !has('node', 'overview')) return false;
    if (spec.signal === 'service' && !has('node', 'services')) return false;
    if (spec.signal === 'updates' && !has('panel', 'update-center')) return false;
    if (action === 'test' || spec.dry_run || spec.action === 'notify') return true;
    if (!state.nodes.find((n) => n.id === state.node)?.control) return false;
    if (spec.action === 'restart') return has('node', 'service-restart');
    return (
      spec.action === 'cleanup' &&
      ['cleanup-preview', 'cleanup-policy', 'cleanup-run'].every((name) => has('node', name))
    );
  });
}
export const availableSignal = (signal) =>
  ['test', 'save'].some((action) => canRule(action, { signal, action: 'notify' }));

export function canProfile(action, settings = null, node = state.node, only = [], instance = '') {
  return one('profile-' + action, node, (has, p, all) => {
    if (!settings) return true;
    const needs = (key) => action === 'apply' && only.includes(key);
    if ((settings.thresholds || settings.backup) && !all) return false;
    for (const pkg of settings.packages || []) {
      if (
        !p.packages.includes(pkg) ||
        !has('node', 'package-install-plan') ||
        (needs('package:' + pkg) && !has('node', 'package-install'))
      )
        return false;
    }
    for (const [enabled, key, scope, read, write] of [
      [settings.minutes, 'metrics', 'node', 'storage', 'save-storage'],
      [settings.retention, 'retention', 'node', 'cleanup-policy', 'save-cleanup'],
      [settings.thresholds, 'alerts', 'panel', 'channels', 'rules-set'],
      [settings.proxy, 'proxy', 'node', 'proxy'],
      [settings.managed_ssh, 'ssh', 'node', 'ssh-users'],
    ]) {
      if (enabled && (!has(scope, read) || (write && needs(key) && !has(scope, write))))
        return false;
    }
    if (settings.backup) {
      if (
        !has('node', 'backup-status') ||
        !has('node', 'projects') ||
        !has('panel', 'jobs') ||
        (instance && !has('node', 'projects', node, instance))
      )
        return false;
      if (
        needs('backup') &&
        (!instance ||
          !has('panel', 'job-save') ||
          !has('node', 'backup-create', node, instance) ||
          (settings.backup.verify && !has('node', 'backup-verify', node, instance)))
      )
        return false;
    }
    return true;
  });
}
export const canPreviewSchedule = () => one('job-preview', state.node);

export function canCare(action, servers = []) {
  const write = !['options', 'plan', 'status'].includes(action);
  return one('care-' + action, servers[0]?.node || state.node, (has, p) =>
    servers.every((host) => {
      const n = (name, id = '') => has('node', name, host.node, id);
      if (!n('overview')) return false;
      if (host.services?.length && !n('services')) return false;
      if (host.channels?.length && !has('panel', 'channels', host.node)) return false;
      if (
        host.packages?.length &&
        (!n('package-list') ||
          !n('system-boot') ||
          !n('package-upgrade-plan') ||
          (write && !n('package-upgrade')))
      )
        return false;
      if ((host.backups?.length || host.apps?.length) && !n('projects')) return false;
      for (const id of host.backups || []) {
        if (
          !n('projects', id) ||
          !n('backup-status') ||
          (write && (!n('backup-create', id) || !n('backup-verify', id)))
        )
          return false;
      }
      if (
        host.apps?.length &&
        (p.templates.length ||
          !has('panel', 'app-update-plan', host.node) ||
          (write && !has('panel', 'app-update-start', host.node)))
      )
        return false;
      return (host.apps || []).every((id) => n('projects', id) && n('verify-instance', id));
    }),
  );
}

export function workflowAreas() {
  if (!memberWorkflow()) return [];
  const canTrigger = canRule('list') || ['service', 'disk', 'updates'].some(availableSignal);
  const canPlan =
    canCare('status') || state.nodes.some((n) => canCare('options', [{ node: n.id }]));
  return [
    ...(canTrigger ? [['rules', 'По событию']] : []),
    ...(canProfile('list') || canProfile('review') || canProfile('save')
      ? [['profiles', 'Профили']]
      : []),
    ...(canPlan ? [['care', 'Обслуживание']] : []),
  ];
}

// Keep only live form requests in memory, never tokens or browser storage.
// A lost response must reuse the original UUID, not create another proposal.
const requests = new Map();
globalThis.addEventListener?.('signed-out', () => requests.clear());
export function updateRequests(items) {
  const final = new Set(
    items.filter((r) => !['pending', 'running'].includes(r.state)).map((r) => r.operation_id),
  );
  for (const [key, id] of requests) if (final.has(id)) requests.delete(key);
}
export async function workflowWrite(action, data) {
  if (!memberWorkflow()) return panel(action, data);
  const member = state.member,
    node = state.node,
    hash = location.hash;
  const key = JSON.stringify([member, node, action, data]);
  const id = requests.get(key) || requestId();
  requests.set(key, id);
  let reply;
  try {
    reply = await panel(action, { ...data, request_id: id });
    if (!['pending', 'running'].includes(reply.state)) requests.delete(key);
  } catch (e) {
    if (e.apiError) requests.delete(key);
    throw e;
  }
  if (!signedIn() || member !== state.member || node !== state.node || hash !== location.hash)
    return null;
  if (reply.state === 'pending' || reply.state === 'running') {
    close();
    toast(
      reply.state === 'pending'
        ? 'Отправлено владельцу на подтверждение. Решение появится в уведомлениях.'
        : 'Операция выполняется. Проверьте уведомления.',
    );
    window.dispatchEvent(new Event('workflow-request'));
    refresh();
    return null;
  }
  if (reply.state !== 'done') throw Error('Запрос не выполнен. Проверьте решение в уведомлениях.');
  return reply.result || { ok: true };
}
