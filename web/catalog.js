import { phrase, MessageError } from './language.js';
import { panel, refresh, state } from './client.js';
import { $, confirmAction, help, html, select, toast } from './components.js';
import { nodeName, unavailable } from './targets.js';

export const nameLimit = 128;
export const readCatalog = (signal, node = state.node) => panel('domain-catalog', { node }, signal);
export const changeCatalog = (action, names, zones = false, node = state.node) =>
  panel('domain-catalog', { node, action, names, zones });

// A domain may have been deployed directly, without a catalog entry. Save
// the name before detaching, but never let a late response change another view.
export function confirmDetach({ source, host, target, detail, check, detach }) {
  const node = state.node;
  const server = state.nodes.find((s) => s.id === node);
  if (unavailable(server) || source.closest('#view[aria-busy]')) return;
  confirmAction(
    phrase('domain.detach'),
    html`<span class="col break">
      <span><small>${phrase('common.server')}</small><br /><b>${nodeName(server)}</b></span>
      <span><b>${host}</b> → ${target}</span>
      ${detail}
      <span class="row">
        <span>${phrase('domain.preserve_dns')}</span>
        ${help(phrase('domain.detach_hint'), phrase('domain.effects'))}
      </span>
    </span>`,
    phrase('link.unlink'),
    async () => {
      const current = () =>
        node === state.node && source.isConnected && confirm.isConnected && $('#modal').open;
      if (!current()) return;
      const primary = $('#modal [name=next_primary]');
      if (primary) primary.disabled = true;
      try {
        const [binding, servers] = await Promise.all([
          check(node),
          server.local ? null : panel('nodes'),
        ]);
        if (!current()) return;
        if (servers && unavailable(servers.find((s) => s.id === node)))
          throw new MessageError(phrase('domain.control'));
        await changeCatalog('add', [host], false, node);
        if (!current()) return;
        await detach(node, binding, primary?.value);
        if (current()) {
          toast(phrase('domain.unlinked', { host }));
          refresh();
        }
      } catch (error) {
        if (current()) throw error;
      } finally {
        if (primary) primary.disabled = false;
      }
    },
  );
  const confirm = $('#modal [data-action=confirm]');
}

export function parseNames(value) {
  const values = value
    .trim()
    .split(/[\s,;]+/)
    .filter(Boolean);
  const names = new Set();
  for (const raw of values) {
    const name = raw.toLowerCase().replace(/\.$/, '');
    if (!/^[\p{L}\p{N}.-]+$/u.test(name))
      throw new MessageError(phrase('domain.only_name', { value: raw }));
    let host;
    try {
      host = new URL('https://' + name).hostname;
    } catch {
      throw new MessageError(phrase('domain.invalid', { value: raw }));
    }
    if (
      host.length > 253 ||
      !host.includes('.') ||
      /^\d+(?:\.\d+){3}$/.test(host) ||
      host.split('.').some((label) => !/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))
    )
      throw new MessageError(phrase('domain.invalid', { value: raw }));
    names.add(host);
  }
  if (!names.size) throw new MessageError(phrase('domain.enter'));
  if (names.size > nameLimit) throw new MessageError(phrase('domain.many'));
  return [...names];
}

export function reservedNames(gateway, panel = false) {
  const names = new Set(gateway?.routes?.filter((r) => r.enabled).map((r) => r.host));
  for (const [host, scope] of Object.entries(gateway?.route_domains || {}))
    if (scope === 'host' || (panel && scope === 'path')) names.add(host);
  return names;
}

export function inventory(book, projects, routes, access, gateway) {
  const reserved = reservedNames(gateway);
  const rows = new Map();
  for (const host of book.names) if (!reserved.has(host)) rows.set(host, { host, kind: 'free' });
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
    phrase('domain.catalog'),
    [['', phrase('domain.choose_address')], ...names.map((n) => [n, n])],
    '',
    'use-saved-name',
  );
}

export function chooseZone(zones, active) {
  if (!zones.length) return '';
  return html`<div class="zone-picker">
    ${select(
      'zone',
      phrase('domain.zone'),
      zones.map((n) => [n, n]),
      active || zones[0],
    )}
  </div>`;
}
