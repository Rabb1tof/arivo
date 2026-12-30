import { searchKey } from './format.js';
// A phase determines the valid transition. Health never changes that transition.
const phases = new Map([
  ['created', ['Создан', 'start']],
  ['running', ['Запущен', 'stop']],
  ['paused', ['На паузе']],
  ['restarting', ['Перезапускается']],
  ['exited', ['Завершён', 'start']],
  ['removing', ['Удаляется']],
  ['dead', ['Неисправен']],
]);
const checks = new Map([
  ['healthy', 'проверка Docker пройдена'],
  ['unhealthy', 'проверка Docker не прошла'],
  ['starting', 'ещё запускается'],
  ['none', 'проверка не настроена'],
]);

export function dockerState(s) {
  const [label, action] = phases.get(s.state) || ['Состояние не определено'];
  const live = s.state === 'running';
  const verified = /^[a-f0-9]{64}$/.test(s.docker?.id) && s.running === live && !s.stale;
  const health = live ? checks.get(s.docker?.health) || 'данные проверки не получены' : '';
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
  if (end.oom === true) return 'Docker подтвердил нехватку памяти (OOM)';
  if (end.code === 0) return 'Штатное завершение';
  return 'Причина не подтверждена';
}

export function portScope(p) {
  if (!p.host) return 'Внутри сети Docker, без публикации';
  if (p.address?.startsWith('127.') || p.address === '::1') return 'Только на сервере';
  const address =
    p.address === '0.0.0.0'
      ? 'Все IPv4-интерфейсы'
      : p.address === '::'
        ? 'Все IPv6-интерфейсы'
        : 'Привязка на сервере';
  return address + ' · внешний доступ не проверен';
}

export function problems(s) {
  if (s.stale) return [];
  const d = s.docker;
  const causes = [];
  if (s.state === 'dead') causes.push('неисправен');
  if (s.state === 'restarting') causes.push('перезапускается');
  if (['running', 'restarting'].includes(s.state) && d?.health === 'unhealthy')
    causes.push('проверка не прошла');
  if (s.state === 'exited' && d?.completion?.code > 0) causes.push('код ' + d.completion.code);
  if (['exited', 'restarting'].includes(s.state) && d?.completion?.oom)
    causes.push('нехватка памяти');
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
