import { phrase } from './language.js';
// Treat missing counters as unknown. A stale snapshot must not skew a fleet total.
export function totals(nodes, now = Date.now() / 1000) {
  let cpu = 0,
    cores = 0,
    online = 0;
  let ram = 0,
    total = 0,
    disk = 0,
    capacity = 0,
    rx = null,
    tx = null;
  for (const n of nodes) {
    const s = n.snapshot;
    if (!n.online || !s?.ts || now - s.ts >= 60) continue;
    online++;
    if (s.cpu != null && s.host.cores > 0) {
      cpu += s.cpu * s.host.cores;
      cores += s.host.cores;
    }
    if (s.ram != null && s.host.total) {
      ram += s.ram;
      total += s.host.total;
    }
    if (s.disk != null && s.host.capacity) {
      disk += s.disk;
      capacity += s.host.capacity;
    }
    if (s.rx != null) rx = (rx ?? 0) + s.rx;
    if (s.tx != null) tx = (tx ?? 0) + s.tx;
  }
  return {
    online,
    cores,
    cpu: cores ? cpu / cores : null,
    ram: total ? ram : null,
    total,
    disk: capacity ? disk : null,
    capacity,
    rx,
    tx,
  };
}

export const nodeName = (node) =>
  node?.name || node?.snapshot?.host?.name || node?.id || phrase('common.server');
export const unavailable = (node) =>
  !node?.online
    ? phrase('state.offline')
    : !node.local && !node.control
      ? phrase('state.read_only')
      : '';
