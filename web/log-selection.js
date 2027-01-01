// Logical selections follow only members of the current Compose scope.
// A concrete replica is pinned to one immutable ID, even after a refresh.
export const logId = (s) => s.docker?.id || s.id;
const role = (s) =>
  s.docker?.service && !s.docker?.oneoff ? 'service:' + s.docker.service : 'replica:' + logId(s);
export class LogSelection {
  constructor(items, selected = [], logical = false) {
    this.whole = new Set();
    this.pinned = new Set();
    this.replace(items);
    for (const s of items)
      if (selected.includes(s.id)) {
        if (logical) this.whole.add(role(s));
        else this.pinned.add(logId(s));
      }
  }
  replace(items) {
    this.items = items;
    this.groups = new Map();
    for (const s of items) {
      const key = role(s);
      if (!this.groups.has(key))
        this.groups.set(key, { key, name: s.docker?.service || s.name, items: [] });
      this.groups.get(key).items.push(s);
    }
    const ids = new Set(items.map(logId));
    for (const id of this.pinned) if (!ids.has(id)) this.pinned.delete(id);
    for (const key of this.whole) if (!this.groups.has(key)) this.whole.delete(key);
  }
  has(s) {
    return this.whole.has(role(s)) || this.pinned.has(logId(s));
  }
  selected() {
    return this.items.filter((s) => this.has(s));
  }
  toggle(group, id) {
    const members = this.groups.get(group)?.items;
    if (!members) return;
    const active = members.filter((s) => this.has(s));
    this.whole.delete(group);
    for (const s of members) this.pinned.delete(logId(s));
    if (!id) {
      if (active.length !== members.length) this.whole.add(group);
    } else {
      for (const s of members)
        if (active.includes(s) !== (id === logId(s))) this.pinned.add(logId(s));
    }
  }
  all(enabled) {
    this.pinned.clear();
    this.whole = enabled ? new Set(this.groups.keys()) : new Set();
  }
}

export function parseLogLine(s, line, seq) {
  const token = line.match(/^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:?\d\d))\s*/);
  const ts = Date.parse(token?.[1]);
  const text = line.slice(token?.[0].length || 0, 4096);
  const level = text.match(/\b(error|fatal|warn(?:ing)?|debug|info)\b/i)?.[1]?.toUpperCase() || '';
  return {
    seq,
    source: s.id,
    label: [s.docker?.service, s.name].filter(Boolean).join(' · '),
    level: level === 'FATAL' ? 'ERROR' : level === 'WARNING' ? 'WARN' : level,
    text,
    ts: Number.isFinite(ts) ? ts : null,
    fraction: Number((token?.[1].match(/\.(\d+)/)?.[1] || '').slice(0, 9).padEnd(9, '0')),
    raw: line.slice(0, 4096),
  };
}
export const compareLogRows = (a, b) =>
  (a.ts ?? Infinity) - (b.ts ?? Infinity) || a.fraction - b.fraction || a.seq - b.seq;
