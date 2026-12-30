import { phrase, joinText } from './language.js';
import { searchKey } from './format.js';
// A phase determines the valid transition. Health never changes that transition.
const phases = new Map([
  ['created', [phrase('docker.created'), 'start']],
  ['running', [phrase('docker.running'), 'stop']],
  ['paused', [phrase('docker.paused')]],
  ['restarting', [phrase('docker.restarting')]],
  ['exited', [phrase('docker.exited'), 'start']],
  ['removing', [phrase('docker.removing')]],
  ['dead', [phrase('docker.dead')]],
]);
const checks = new Map([
  ['healthy', phrase('docker.healthy')],
  ['unhealthy', phrase('docker.unhealthy')],
  ['starting', phrase('docker.starting')],
  ['none', phrase('docker.unchecked')],
]);

export function dockerState(s) {
  const [label, action] = phases.get(s.state) || [phrase('docker.unknown')];
  const live = s.state === 'running';
  const verified = /^[a-f0-9]{64}$/.test(s.docker?.id) && s.running === live && !s.stale;
  const health = live ? checks.get(s.docker?.health) || phrase('docker.no_health') : '';
  return {
    label,
    health,
    attention:
      (live && s.docker?.health === 'unhealthy') || ['restarting', 'dead'].includes(s.state),
    action: verified ? action : undefined,
    verified,
  };
}

export const identity = (s) => (s?.docker?.id ? { container: s.docker.id, phase: s.state } : {});

export function portText(p) {
  const address = p.address?.includes(':') ? '[' + p.address + ']' : p.address;
  return (p.host ? address + ':' + p.host + ' → ' : '') + p.port + '/' + p.protocol;
}

export function portMatches(p, q) {
  const m = /^(\d{1,5})(?:\/(tcp|udp|sctp))?$/.exec(q);
  return (
    !!m && (!m[2] || m[2] === p.protocol) && (p.port === Number(m[1]) || p.host === Number(m[1]))
  );
}

export function serviceMatches(s, query) {
  const q = searchKey(query.trim());
  if (!q) return true;
  if (s.kind === 'docker') {
    if (/^\d{1,5}(?:\/(tcp|udp|sctp))?$/.test(q))
      return !!s.docker?.ports?.some((p) => portMatches(p, q));
    if (s.docker?.id?.startsWith(q)) return true;
    if (s.docker?.ports?.some((p) => searchKey(portText(p)).includes(q))) return true;
  }
  return [
    s.managed_by,
    s.name,
    s.description,
    s.stack,
    s.docker?.service,
    ...(s.docker?.domains || []),
  ].some((v) => searchKey(v).includes(q));
}

// Keep previously visible rows only on a partial response from the same
// authorized scope. Never merge by display name across Docker revisions.
export function mergeInventory(current, previous) {
  const items = current.items.map((s) => ({
    ...s,
    stale: !!current.unreachable || current.sources?.[s.kind]?.complete === false,
  }));
  const known = new Set(items.map((s) => s.id));
  for (const old of previous?.items || []) {
    if (current.sources?.[old.kind]?.complete === false && !known.has(old.id))
      items.push({ ...old, stale: true });
  }
  return { ...current, items };
}

export function exitReason(s) {
  const end = s.docker?.completion;
  if (s.state === 'created' || !end?.at) return '';
  if (end.oom === true) return phrase('docker.oom_confirmed');
  if (end.code === 0) return phrase('docker.normal_exit');
  return phrase('docker.unconfirmed');
}

export function portScope(p) {
  if (!p.host) return phrase('docker.internal');
  if (p.address?.startsWith('127.') || p.address === '::1') return phrase('docker.local');
  const address =
    p.address === '0.0.0.0'
      ? phrase('docker.ipv4')
      : p.address === '::'
        ? phrase('docker.ipv6')
        : phrase('docker.binding');
  return joinText(address, joinText(' ', phrase('docker.external_unchecked')));
}

export function problems(s) {
  if (s.stale) return [];
  const d = s.docker;
  const causes = [];
  if (s.state === 'dead') causes.push(phrase('docker.problem_dead'));
  if (s.state === 'restarting') causes.push(phrase('docker.problem_restart'));
  if (['running', 'restarting'].includes(s.state) && d?.health === 'unhealthy')
    causes.push(phrase('docker.problem_health'));
  if (s.state === 'exited' && d?.completion?.code > 0)
    causes.push(phrase('docker.exit_code', { code: String(d.completion.code) }));
  if (['exited', 'restarting'].includes(s.state) && d?.completion?.oom)
    causes.push(phrase('docker.oom'));
  return causes;
}
export function composeGroups(node, items) {
  const groups = new Map(),
    single = [];
  for (const s of items) {
    if (s.kind !== 'docker') continue;
    const d = s.docker;
    if (!d?.engine || !s.stack || !d.id) {
      single.push(s);
      continue;
    }
    const key = JSON.stringify([node, d.engine, s.stack]);
    if (!groups.has(key))
      groups.set(key, {
        key,
        name: s.stack,
        roles: new Map(),
        items: [],
        origins: new Set(),
        instances: new Set(),
      });
    const group = groups.get(key);
    group.items.push(s);
    if (d.origin) group.origins.add(d.origin);
    if (s.managed_by) group.instances.add(s.managed_by);
    const roleKey = JSON.stringify([d.service || null, !!d.oneoff]);
    if (!group.roles.has(roleKey))
      group.roles.set(roleKey, { name: d.service || '', oneoff: d.oneoff, items: [], issues: [] });
    const role = group.roles.get(roleKey);
    role.items.push(s);
    const causes = problems(s);
    if (causes.length) role.issues.push({ s, causes });
  }
  for (const g of groups.values()) {
    const services = [...g.roles.values()].filter((r) => r.name && !r.oneoff);
    g.total = services.length;
    g.affected = services.filter((r) => r.issues.length).length;
    g.running = g.items.filter((r) => r.running && !r.stale).length;
    g.incomplete = g.items.some((s) => s.stale || !s.docker.service) || g.origins.size > 1;
  }
  return { groups: [...groups.values()], single };
}

export function mountConsumers(items, service, mount) {
  if (!mount.source || !service.docker?.engine || !['volume', 'bind'].includes(mount.kind))
    return [];
  return items.filter(
    (s) =>
      s.docker?.engine === service.docker.engine &&
      s.docker.mounts?.some(
        (m) =>
          m.kind === mount.kind && (mount.key ? m.key === mount.key : m.source === mount.source),
      ),
  );
}

export const accessMode = (s) => (s.manage ? 'manage' : s.restart ? 'restart' : 'view');
