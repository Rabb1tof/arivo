import { panel, state } from './client.js';
import { html, select } from './components.js';

export const nameLimit = 128;
export const readCatalog = (signal, node = state.node) => panel('domain-catalog', { node }, signal);
export const changeCatalog = (action, names, zones = false, node = state.node) =>
  panel('domain-catalog', { node, action, names, zones });

export function parseNames(value) {
  const values = value
    .trim()
    .split(/[\s,;]+/)
    .filter(Boolean);
  const names = new Set();
  for (const raw of values) {
    const name = raw.toLowerCase().replace(/\.$/, '');
    if (!/^[\p{L}\p{N}.-]+$/u.test(name))
      throw Error('Укажите только доменное имя без схемы, пути и порта · ' + raw);
    let host;
    try {
      host = new URL('https://' + name).hostname;
    } catch {
      throw Error('Проверьте имя · ' + raw);
    }
    if (
      host.length > 253 ||
      !host.includes('.') ||
      /^\d+(?:\.\d+){3}$/.test(host) ||
      host.split('.').some((label) => !/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))
    )
      throw Error('Проверьте имя · ' + raw);
    names.add(host);
  }
  if (!names.size) throw Error('Введите доменное имя.');
  if (names.size > nameLimit) throw Error('Добавьте до 128 имён за один раз.');
  return [...names];
}

export function inventory(book, projects, routes, access) {
  const rows = new Map(book.names.map((host) => [host, { host, kind: 'free' }]));
  for (const p of projects)
    for (const [index, host] of p.domains.entries()) {
      rows.set(host, {
        host,
        kind: 'app',
        instance: p.id,
        primary: index === 0,
        enabled: p.runtime.running,
      });
    }
  for (const route of routes)
    rows.set(route.host, { ...rows.get(route.host), ...route, kind: 'app' });
  for (const [index, host] of (access?.domains || []).entries()) {
    rows.set(host, {
      host,
      kind: 'panel',
      primary: index === 0,
      enabled: true,
      redirect_to: index && access.redirect_aliases ? access.domain : '',
    });
  }
  if (access?.pending)
    rows.set(access.pending, { host: access.pending, kind: 'panel', pending: true });
  const rank = (r) => (r.kind === 'panel' ? 0 : r.kind === 'app' ? 1 : 2);
  return [...rows.values()].sort(
    (a, b) => rank(a) - rank(b) || Number(!!b.primary) - Number(!!a.primary),
  );
}

export function chooseName(names) {
  if (!names.length) return '';
  return select(
    'savedHost',
    'Из свободных доменов',
    [['', 'Выберите адрес'], ...names.map((n) => [n, n])],
    '',
    'use-saved-name',
  );
}

export function chooseZone(zones, active) {
  if (!zones.length) return '';
  return html`<div class="zone-picker">
    ${select(
      'zone',
      'Зона поддомена',
      zones.map((n) => [n, n]),
      active || zones[0],
    )}
  </div>`;
}
