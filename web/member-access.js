// Match a complete grant on one node and, where applicable, one instance.
// The server repeats all checks and separately validates nested requests.
import { state } from './client.js';

export const assignments = () =>
  [state.access?.policy, ...(state.access?.groups || []).map((g) => g.policy)].filter(Boolean);
export const matches = (p, op, id = '', whole = false) => {
  if (!p?.operations?.includes(op)) return false;
  const [project, instance] = id.split(':');
  if (
    !p.targets.some(
      (t) =>
        t.node === state.node &&
        (!t.project ||
          (!whole && (!id || (t.project === project && (!t.instance || t.instance === instance))))),
    )
  )
    return false;
  const rules = (p.rules || []).filter((r) => r.node === state.node && r.operation === op);
  const rule = rules.find((r) => r.resource && r.resource === id) || rules.find((r) => !r.resource);
  const write = [
    'node.deploy',
    'node.service-restart',
    'node.service-control',
    'node.service-config',
    'node.lifecycle',
    'node.ssh-apply',
    'node.linux-account-apply',
    'node.linux-account-delete',
  ].includes(op);
  if (op === 'node.deploy' && p.templates?.length) return false;
  return write ? (rule?.mode || p.mode) !== 'deny' : !rule || rule.mode === 'allow';
};
export const allowed = (op, id = '', whole = false) =>
  assignments().some((p) => matches(p, op, id, whole));
