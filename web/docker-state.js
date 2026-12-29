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
  const q = query.trim().toLowerCase();
  if (!q) return true;
  if (s.kind === 'docker') {
    if (/^\d{1,5}(?:\/(tcp|udp|sctp))?$/.test(q))
      return !!s.docker?.ports?.some((p) => portMatches(p, q));
    if (s.docker?.id?.startsWith(q)) return true;
    if (s.docker?.ports?.some((p) => portText(p).toLowerCase().includes(q))) return true;
  }
  return [
    s.managed_by,
    s.name,
    s.description,
    s.stack,
    s.docker?.service,
    ...(s.docker?.domains || []),
  ].some((v) => v?.toLowerCase().includes(q));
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
