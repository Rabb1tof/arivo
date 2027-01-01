import { phrase, MessageError, errorText, setText, joinText, separateText } from './language.js';
import { listText, number } from './format.js';
import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  form,
  dialog,
  close,
  on,
  onForm,
  button,
  heading,
  card,
  stamp,
  empty,
  facts,
  toast,
  confirmAction,
} from './components.js';
import { state, call, mutate, refresh, go } from './client.js';

import { allowed, assignments, matches, logAllowed } from './member-access.js';
import { nodeName } from './targets.js';
import { openServiceLogs } from './logs.js';
const selectedServer = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
import { accessIssue, accessNote } from './server-access.js';

const settingsDrafts = new WeakMap();
const ownsDialog = (source, node, control) =>
  node === state.node &&
  source?.isConnected &&
  !source.closest('[inert]') &&
  control?.isConnected &&
  !!control.closest('dialog[open]');
const resetOptions = {
  identify: phrase('requests.identify'),
  full_ip: phrase('requests.full_ip'),
  network: phrase('requests.network'),
  user_agent: phrase('requests.user_agent'),
};
const clients = { panel: phrase('common.panel'), caddy: 'Caddy', traefik: 'Traefik' };
const split = (value) => value.split(/[,\s]+/).filter(Boolean);
const address = (host, port) =>
  host ? (host.includes(':') ? '[' + host + ']' : host) + (port ? ':' + port : '') : '—';
let policy,
  current = [],
  before,
  appliedFilters,
  revision = 0;
let returnFilters, pageCursor;
function clearReturn() {
  returnFilters = undefined;
}
window.addEventListener('server-changing', clearReturn);
window.addEventListener('signed-out', clearReturn);
function logPermission(r) {
  if (!state.member || state.access?.role === 'owner') return true;
  if (!r.instance || r.instance === '@unknown') return false;
  if (!r.instance.startsWith('@')) return logAllowed('history', r.instance);
  return (
    r.instance.startsWith('@http:docker:') &&
    r.instance === '@http:' + r.log_target &&
    /^[a-f0-9]{64}$/.test(r.log_container) &&
    logAllowed('history', '', r.log_target)
  );
}
const servicesPermission = () =>
  !state.member || state.access?.role === 'owner' || allowed('node.services', '', true);
for (const name of ['project', 'domain', 'port'])
  on('incoming-' + name, (id) => go('requests', name, id));
function reported(event, field, value = event[field]) {
  const key = event.labels?.[field];
  return value && typeof key === 'string' && key.startsWith('server.request.')
    ? phrase(key)
    : value;
}

function claimedClient(event) {
  const parts = [reported(event, 'user_agent'), event.agent_details?.version].filter(Boolean);
  return parts.length ? separateText(parts, ' ') : '';
}
function device(event) {
  const details = event.agent_details;
  const parts = [details?.platform, reported(event, 'device', details?.device)].filter(Boolean);
  return parts.length ? separateText(parts) : '';
}
const pageName = (event) => (event.asset ? phrase('requests.assets') : event.path);

// Group this page only. Keep the unmodified rows and their indices so
// opening one entry never substitutes the first or the most recent request.
function list(rows) {
  const groups = new Map();
  rows.forEach((entry, index) => {
    const key = JSON.stringify([
      entry.origin,
      entry.peer,
      entry.client,
      entry.actor,
      entry.network,
      entry.trusted_proxy,
      entry.host,
      entry.address,
      entry.port,
      entry.instance,
      entry.backend,
      entry.log_container,
      entry.log_target,
      entry.backend_observed,
      entry.protocol,
      entry.method,
      // Interface assets can share a group. A request path is never a UI label.
      entry.asset ? ['asset'] : ['path', entry.path],
      entry.status,
      entry.upstream,
      entry.reason,
      entry.stage,
      entry.user_agent,
      entry.agent_details,
      entry.labels,
    ]);
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(index);
  });
  const result = Array.from(groups.values());
  return html`<div class="component-grid request-groups">
    ${result.length < rows.length ? html`<small>${phrase('requests.page', { count: rows.length })}</small>` : ''}
    ${result.map((indexes) => {
      const entry = rows[indexes[0]];
      const many = indexes.length > 1;
      const client = claimedClient(entry);
      const info = html` <span class="break">
          <b>${entry.actor || entry.client || phrase('ssh_users.unknown_ip')}</b>
          <small
            >${entry.actor && entry.client ? entry.client + ' · ' : ''}${client || reported(entry, 'network') || phrase('requests.unknown')}${device(entry) ? joinText(' · ', device(entry)) : ''}</small
          >
          <small>${stamp(entry.ts)}</small>
        </span>
        <span class="break">
          <b>${address(entry.host || entry.address, entry.port)}</b>
          <small>${entry.method} ${many ? pageName(entry) : entry.asset || entry.path}</small>
          <small
            >${separateText([clients[entry.origin] || entry.origin, entry.instance === '@panel' ? '' : entry.instance === '@unknown' ? phrase('requests.project') : entry.instance].filter(Boolean))}</small
          >
        </span>
        <span class="break">
          <b class="${entry.status >= 400 ? 'warn' : 'good'}">HTTP ${entry.status}</b>
          ${many ? html`<span class="request-count">${phrase('requests.similar', { count: indexes.length })}</span>` : joinText(' · ', phrase('probe.ms', { count: entry.duration_ms }))}
          ${entry.reason ? html`<small>${entry.stage ? joinText(reported(entry, 'stage'), ' · ') : ''}${reported(entry, 'reason')}</small>` : ''}
        </span>`;
      if (!many)
        return html`<button
          type="button"
          class="component-entry"
          data-action="request-detail"
          data-id="${indexes[0]}"
        >
          ${info}
        </button>`;
      return html`<details class="request-group">
        <summary class="component-entry">${info}</summary>
        <div class="request-events">
          ${indexes.map((index, pos) => {
            const row = rows[index];
            return html`<button
              type="button"
              class="request-event"
              data-action="request-detail"
              data-id="${index}"
            >
              <span>${number(pos + 1, 0)}. ${stamp(row.ts)}</span>
              <span class="break">${row.asset || address(row.peer, row.peer_port)}</span>
              <span>${phrase('requests.open', { ms: row.duration_ms })}</span>
            </button>`;
          })}
        </div>
      </details>`;
    })}
  </div>`;
}
async function load(f, older = false) {
  const values = Object.fromEntries(new FormData(f));
  const options = {
    address: values.address,
    host: values.host.trim().toLowerCase(),
    instance: values.instance.trim(),
    origin: values.origin,
    agent: values.agent?.trim() || '',
    denied: !!values.denied,
  };
  if (policy.user_agent_raw && (!state.member || state.access?.role === 'owner'))
    options.include_user_agent_raw = true;
  for (const key of ['port', 'status']) if (values[key]) options[key] = Number(values[key]);
  for (const key of ['from', 'to'])
    if (values[key]) options[key] = Math.floor(new Date(values[key]).getTime() / 1000);
  // A cursor belongs to one node, visibility mode and normalized filter.
  const filters = JSON.stringify([state.node, !!values.full, options]);
  const changed = older && filters !== appliedFilters;
  const paging = older && !changed && !!before;
  if (paging) options.before = before;
  const cursor = options.before;
  const stamp = ++revision;
  const r = await call(values.full ? 'access-log-full' : 'access-log', options);
  if (!f.isConnected || stamp !== revision) return;
  appliedFilters = filters;
  pageCursor = cursor;
  current = r.items;
  before = r.before;
  paint(
    '#request-entries',
    html`${changed ? html`<small role="status">${phrase('requests.new')}</small>` : ''}
      ${current.length ? list(current) : empty(policy.enabled ? phrase('requests.empty') : phrase('requests.off'))}
      ${before ? html`<small>${phrase('requests.shown', { count: current.length })}</small>` : ''}
      <div class="actions end">
        ${paging ? button('request-newest', phrase('audit.recent')) : ''}${before ? button('request-older', phrase('requests.older')) : ''}
      </div>`,
  );
}

function journalWarning(result) {
  const keys = result.warning_keys;
  if (
    Array.isArray(keys) &&
    keys.length > 0 &&
    keys.length <= 2 &&
    keys.every((k) => typeof k === 'string' && k.startsWith('server.request.'))
  ) {
    return separateText(
      keys.map((k) => phrase(k)),
      ' ',
    );
  }
  return joinText(phrase('language.original'), ' · ', result.warning);
}

export async function requests(signal) {
  const limited = state.member && state.access?.role !== 'owner';
  if (limited && !allowed('node.access-log')) throw new MessageError(phrase('requests.access'));
  const result = limited
    ? {
        settings: {
          enabled: true,
          full_ip: assignments().some(
            (p) => matches(p, 'node.access-log-full', '', true) && matches(p, 'node.access-log'),
          ),
        },
      }
    : await call('access-log-settings', {}, signal);
  if (signal.aborted) return;
  policy = result.settings;
  const diagnostic = state.id === 'diagnosis' ? state.tab.split('@') : [];
  const { domain, port, project = diagnostic[0] } = { [state.id]: state.tab };
  const time = (delta) => {
    const date = new Date((Number(diagnostic[1]) + delta) * 1000);
    return Number.isFinite(date.getTime())
      ? new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16)
      : '';
  };
  return {
    view: html`<div class="col">
      ${heading(
        phrase('team.requests'),
        limited
          ? button('go', phrase('requests.projects'), { id: 'overview' })
          : html`<div class="actions">
              ${button('request-settings', policy.enabled ? phrase('requests.settings') : phrase('requests.enable'), { symbol: 'settings', kind: policy.enabled ? '' : 'primary', disabled: !policy.enabled && !!accessIssue('requests') })}
              ${button('request-clear', phrase('requests.clear'))}
            </div>`,
      )}
      ${limited ? '' : accessNote(accessIssue('requests'))}
      <div class="card pad col">
        <small
          >${limited ? phrase('requests.scoped') : policy.enabled ? phrase('requests.retention', { sources: listText([policy.panel ? 'Arivo' : '', policy.proxy ? phrase('requests.managed') : ''].filter(Boolean)), days: policy.days, mib: policy.mib }) : phrase('requests.separate')}</small
        >
        ${result.warning ? html`<small class="warn" data-request-warning>${journalWarning(result)}</small>` : ''}
        ${result.missing ? html`<small class="warn">${phrase('requests.gaps', { count: result.missing })}</small>` : ''}
        <form class="col" data-form="request-filters">
          <div class="component-filters">
            ${field('host', phrase('common.domain'), domain || '', { placeholder: 'api.example.org' })}
            ${field('address', phrase('requests.client_address'), '', { placeholder: '192.0.2.' })}
            ${field('port', phrase('channel.port'), port || '', { type: 'number', min: 1, max: 65535 })}
            ${field('status', phrase('requests.response'), '', { type: 'number', min: 100, max: 599 })}
          </div>
          <details ${project ? 'open' : ''}>
            <summary>${phrase('requests.filters')}</summary>
            <div class="component-filters">
              ${field('from', phrase('requests.from'), time(-3600), { type: 'datetime-local' })}
              ${field('to', phrase('requests.until'), time(60), { type: 'datetime-local' })}
              ${field('instance', phrase('common.instance'), project || '', { placeholder: 'shop:prod' })}
              ${select('origin', phrase('traffic.source'), [['', phrase('inbox.all')], ...Object.entries(clients)], '')}
              ${policy.user_agent || limited ? field('agent', phrase('requests.agent'), '', { placeholder: 'Googlebot, TelegramBot, curl' }) : ''}
            </div>
          </details>
          <div class="actions">
            ${toggle('denied', phrase('requests.denied'), false)}
            ${policy.full_ip ? toggle('full', phrase('requests.show_ip'), false) : ''}
          </div>
          ${!limited && policy.enabled && policy.user_agent === false ? html`<small>${phrase('requests.disabled')}</small>` : ''}
          <div class="actions">
            ${button('request-reset', phrase('requests.reset'))}<button
              class="btn primary"
              type="submit"
            >
              ${phrase('advisory.show')}
            </button>
          </div>
          <div class="error" role="alert"></div>
        </form>
        <div id="request-entries" class="col"><small>${phrase('requests.loading')}</small></div>
      </div>
    </div>`,
    dispose() {
      ++revision;
      current = [];
      before = null;
      appliedFilters = null;
    },
    mount() {
      const f = $('[data-form=request-filters]');
      const saved = returnFilters;
      clearReturn();
      if (saved && saved.node === state.node && saved.route === location.hash) {
        for (const [key, value] of saved.values) {
          const el = f.elements.namedItem(key);
          if (!el) continue;
          if (el.type === 'checkbox') el.checked = true;
          else el.value = value;
        }
        f.querySelector('details').open = saved.expanded;
        before = saved.cursor;
        appliedFilters = saved.applied;
      }
      load(f, !!before)
        .then(() => {
          if (!saved || !f.isConnected) return;
          const index = current.findIndex(
            (e) =>
              e.ts === saved.ts &&
              e.origin === saved.origin &&
              e.host === saved.host &&
              e.status === saved.status,
          );
          const anchor = $(`[data-action=request-detail][data-id="${index}"]`);
          const group = anchor?.closest('details');
          if (group) group.open = true;
          anchor?.focus({ preventScroll: true });
          window.scrollTo(0, saved.scroll);
        })
        .catch((e) => {
          if (f.isConnected) setText(f.querySelector('[role=alert]'), errorText(e));
        });
    },
  };
}
onForm('request-filters', (_, f) => load(f));
on('request-older', () => load($('[data-form=request-filters]'), true));
on('request-newest', () => load($('[data-form=request-filters]')));
on('request-reset', () => go('requests'));
on('request-detail', (idx) => {
  const r = current[idx];
  dialog(
    phrase('requests.at', { time: stamp(r.ts) }),
    html`<div class="col" data-request-detail>
      <div class="spread wrap">
        <b>HTTP ${r.status} · ${phrase('probe.ms', { count: r.duration_ms })}</b
        ><span>${clients[r.origin] || r.origin}</span>
      </div>
      ${
        r.status >= 400
          ? html`<div class="grant-review">
              <b>${reported(r, 'stage') || phrase('requests.no_stage')}</b>
              <span class="break"
                >${r.reason && !r.labels?.reason ? joinText(phrase('language.original'), ' · ', r.reason) : reported(r, 'reason') || phrase('requests.only_status')}</span
              >
            </div>`
          : ''
      }
      ${
        r.status >= 400 && ['caddy', 'traefik'].includes(r.origin)
          ? html`<div class="col tight">
              <b class="break"
                >${r.host} → ${clients[r.origin]} → ${r.log_target || phrase('requests.replica')}</b
              >
              ${logPermission(r) ? button('request-logs', phrase('requests.nearby'), { id: idx, symbol: 'list' }) : html`<small>${phrase('requests.no_logs')}</small>`}
            </div>`
          : ''
      }
      <h3>${phrase('requests.source')}</h3>
      ${facts([
        [phrase('requests.client'), r.client || phrase('software.unknown')],
        [
          phrase('requests.reported'),
          claimedClient(r) ||
            (policy.user_agent === false ? phrase('requests.agent_off') : phrase('state.no_data')),
        ],
        ...(r.agent_details?.kind
          ? [[phrase('requests.type'), reported(r, 'kind', r.agent_details.kind)]]
          : []),
        ...(device(r) ? [[phrase('requests.device'), device(r)]] : []),
        [phrase('requests.account'), r.actor || phrase('software.unknown')],
        [phrase('requests.connection'), address(r.peer, r.peer_port)],
        [
          phrase('requests.forwarded'),
          r.trusted_proxy ? phrase('requests.trusted') : phrase('software.no_offer'),
        ],
        [phrase('navigation.network'), reported(r, 'network') || '—'],
      ])}
      ${
        r.user_agent_raw
          ? html`<details class="request-agent">
              <summary>${phrase('requests.header')}</summary>
              <code class="break">${r.user_agent_raw}</code>
            </details>`
          : r.user_agent_hidden
            ? html`<small>${phrase('requests.hidden')}</small>`
            : ''
      }
      <h3>${phrase('requests.destination')}</h3>
      ${facts([
        [phrase('requests.address'), address(r.host || r.address, r.port)],
        [
          phrase('requests.app'),
          r.instance === '@panel'
            ? phrase('release.panel')
            : r.instance === '@unknown'
              ? phrase('requests.project')
              : r.instance || '—',
        ],
        [
          phrase('requests.request'),
          r.protocol + ' · ' + r.method + ' ' + (r.asset ? '/' + r.asset : r.path),
        ],
        ...(r.asset ? [[phrase('requests.request_type'), phrase('requests.file')]] : []),
        [
          phrase('requests.listen'),
          r.address && r.address !== '0.0.0.0' && r.address !== '::'
            ? r.address
            : phrase('state.no_data'),
        ],
        [phrase('services.service'), r.backend || phrase('state.no_data')],
        [phrase('requests.backend'), r.upstream ? 'HTTP ' + r.upstream : phrase('state.no_data')],
      ])}
      ${r.user_agent ? html`<small>${phrase('requests.claims')}</small>` : ''}
      ${!r.asset && r.path?.includes('…') ? html`<small>${phrase('requests.private')}</small>` : ''}
      <small>${phrase('requests.address_hint')}</small>
    </div>`,
  );
});
on('request-back', () => go('requests', returnFilters?.id || '', returnFilters?.tab || ''));
on('request-logs', async (index, anchor) => {
  const event = current[index],
    node = state.node;
  if (!event || !logPermission(event)) throw new MessageError(phrase('log.denied'));
  const { ts, host, origin, status, log_target: target, log_container: hash, instance } = event;
  const resolve = async (signal) => {
    if (!servicesPermission()) {
      if (!target) return { items: [] };
      const meta = await call('service-log-read', { id: target }, signal, node);
      return { items: meta.docker?.id ? [{ ...meta, id: target }] : [], free: meta.free };
    }
    const view = await call('services', {}, signal, node);
    const all = view.items.filter((s) => s.docker?.id);
    const exact = all.find((s) => s.id === target && s.docker.id === hash);
    const live = all.filter((s) => s.docker.domains?.includes(host));
    const known = exact || all.find((s) => s.managed_by === instance) || live[0];
    const items = known
      ? all.filter(
          (s) =>
            s.id === known.id ||
            (known.managed_by
              ? s.managed_by === known.managed_by
              : known.stack && s.stack === known.stack && s.docker.engine === known.docker.engine),
        )
      : [];
    return { items, free: view.free_logs, live };
  };
  const data = await resolve();
  if (node !== state.node || !anchor.isConnected || !anchor.closest('dialog[open]')) return;
  const f = $('[data-form=request-filters]');
  returnFilters = {
    node,
    ts,
    host,
    origin,
    status,
    values: [...new FormData(f)],
    route: location.hash,
    id: state.id,
    tab: state.tab,
    scroll: window.scrollY,
    expanded: f.querySelector('details').open,
    cursor: pageCursor,
    applied: appliedFilters,
  };
  const source = data.items.find((s) => s.id === target && s.docker.id === hash);
  const title = joinText('HTTP ', status, ' · ', stamp(ts));
  const header = html`${heading(title, button('request-back', phrase('requests.back')))}
    <div class="col tight break">
      <b>${host} → ${clients[origin]}</b>
      <span
        >${phrase('requests.historical')}
        ${target && hash ? target + ' · ' + hash.slice(0, 12) : phrase('requests.no_target')}</span
      >
      <span
        >${phrase('requests.current')}
        ${data.live?.length ? listText(data.live.map((s) => s.name)) : phrase('requests.missing')}</span
      >
      ${!source ? html`<small class="warn">${phrase('requests.unverified')}</small>` : ''}
    </div>`;
  close();
  openServiceLogs(title, source ? [source] : [], {
    ...data,
    name: phrase('requests.log'),
    header,
    at: ts,
    refresh: resolve,
    project:
      source?.managed_by ||
      (!servicesPermission() && instance && !instance.startsWith('@') ? instance : ''),
  });
});
on('request-settings', async (_, source) => {
  const node = state.node;
  // An earlier save may have completed after its dialog closed. Always
  // review the server's current policy and revision together when reopening.
  dialog(
    phrase('requests.journal'),
    html`<p data-request-loading role="status">${phrase('requests.read')}</p>`,
  );
  const marker = $('#modal [data-request-loading]');
  let latest;
  try {
    latest = await call('access-log-settings', {}, undefined, node);
  } catch (error) {
    if (ownsDialog(source, node, marker)) setText(marker, errorText(error));
    return;
  }
  if (!ownsDialog(source, node, marker)) return;
  const policy = latest.settings;
  dialog(
    phrase('requests.journal'),
    form(
      'request-settings',
      html`
        <b class="break">${selectedServer(node)}</b>
        ${accessNote(accessIssue('requests'), { refresh: false })}
        ${toggle('enabled', phrase('requests.collect'), policy.enabled, '', '', !policy.enabled && !!accessIssue('requests'))}
        ${toggle('panel', phrase('requests.panel'), policy.panel)}
        ${toggle('proxy', phrase('requests.proxy'), policy.proxy)}
        <small>${phrase('requests.restart')}</small>
        <details ${policy.domains.length || policy.projects.length ? 'open' : ''}>
          <summary>${phrase('requests.restrict')}</summary>
          ${field('projects', phrase('requests.project_list'), policy.projects.join(', '), { placeholder: phrase('audit.all_projects') })}
          ${field('domains', phrase('requests.domains'), policy.domains.join(', '), { placeholder: phrase('requests.all_domains') })}
        </details>
        ${toggle('identify', phrase('requests.account_identity'), policy.identify)}
        ${
          Object.hasOwn(policy, 'user_agent')
            ? html`${toggle('user_agent', phrase('requests.detect'), policy.user_agent)}
                <small>${phrase('requests.supplied')}</small>`
            : ''
        }
        ${
          latest.supports_user_agent_raw && latest.revision
            ? html` <div
                  class="col"
                  data-agent-settings
                  ${policy.enabled && policy.user_agent ? '' : 'hidden'}
                >
                  ${toggle('user_agent_raw', phrase('requests.raw'), !!policy.user_agent_raw)}
                  <small>${phrase('requests.raw_hint')}</small>
                </div>
                <div class="warn col" hidden data-agent-reset>
                  <b>${phrase('requests.delete_headers', { server: selectedServer(node) })}</b>
                  <span>${phrase('requests.preserve')}</span>
                  <label class="row"
                    ><input
                      type="checkbox"
                      name="clear_agent_headers"
                      disabled
                    />${phrase('requests.erase')}</label
                  >
                </div>`
            : ''
        }
        ${toggle('network', phrase('requests.local_type'), policy.network)}
        ${toggle('full_ip', phrase('requests.store_ip'), policy.full_ip)}
        <small>${phrase('requests.privacy')}</small>
        <div class="grid2">
          ${field('days', phrase('requests.days'), policy.days, { type: 'number', min: 1, max: 90, required: true })}
          ${field('mib', phrase('requests.mib'), policy.mib, { type: 'number', min: 1, max: 1024, required: true })}
        </div>
        <div class="warn col" hidden data-clear-note>
          <b>${phrase('requests.history', { server: selectedServer(node) })}</b>
          <span data-clear-options></span>
          <label class="row"
            ><input
              type="checkbox"
              name="clear_history"
              disabled
            />${phrase('requests.all_confirm')}</label
          >
        </div>
      `,
      phrase('action.save'),
    ),
  );
  const el = $('[data-form=request-settings]');
  const note = el.querySelector('[data-clear-note]');
  const check = el.elements.clear_history;
  const previous = policy;
  let saveAction = 'save';
  settingsDrafts.set(el, { node, source, previous, revision: latest.revision });
  el.addEventListener('change', (e) => {
    const removeHeaders = el.elements.clear_agent_headers;
    if (e.target === check || e.target === removeHeaders) return;
    const lost = Object.keys(resetOptions).filter((k) => previous[k] && !el.elements[k]?.checked);
    if (removeHeaders) {
      const field = el.elements.user_agent_raw;
      const available = el.elements.enabled.checked && el.elements.user_agent.checked;
      el.querySelector('[data-agent-settings]').hidden = !available;
      if (!available) field.checked = false;
      const scrub = !lost.length && previous.user_agent_raw && !field.checked;
      removeHeaders.checked = false;
      removeHeaders.disabled = !scrub;
      removeHeaders.required = !!scrub;
      el.querySelector('[data-agent-reset]').hidden = !scrub;
    }
    check.checked = false;
    note.hidden = !lost.length;
    check.disabled = !lost.length;
    check.required = !!lost.length;
    setText(
      note.querySelector('[data-clear-options]'),
      lost.length
        ? phrase('requests.stop', { items: listText(lost.map((k) => resetOptions[k])) })
        : '',
    );
    // A numeric field can commit on blur between pointerdown and click.
    // Replacing an unchanged button label at that point cancels a WebKit click.
    const action = lost.length ? 'clear' : removeHeaders?.required ? 'scrub' : 'save';
    if (action !== saveAction) {
      saveAction = action;
      setText(
        el.querySelector('[type=submit]'),
        action === 'clear'
          ? phrase('requests.save_clear')
          : action === 'scrub'
            ? phrase('requests.save_erase')
            : phrase('action.save'),
      );
    }
  });
});
onForm('request-settings', async (d, el) => {
  const draft = settingsDrafts.get(el);
  if (!draft || !ownsDialog(draft.source, draft.node, el))
    throw new MessageError(phrase('requests.changed'));
  const settings = {
    days: Number(d.days),
    mib: Number(d.mib),
    projects: split(d.projects),
    domains: split(d.domains.toLowerCase()),
  };
  for (const k of ['enabled', 'panel', 'proxy', 'identify', 'full_ip', 'network'])
    settings[k] = !!d[k];
  if (Object.hasOwn(draft.previous, 'user_agent')) settings.user_agent = !!d.user_agent;
  if (el.elements.user_agent_raw && settings.enabled && settings.user_agent && d.user_agent_raw)
    settings.user_agent_raw = true;
  const reset = Object.keys(resetOptions).some((k) => draft.previous[k] && !settings[k]);
  if (reset && !d.clear_history) throw new MessageError(phrase('requests.confirm'));
  const scrub = !reset && draft.previous.user_agent_raw && !settings.user_agent_raw;
  if (scrub && !d.clear_agent_headers) throw new MessageError(phrase('requests.confirm_headers'));
  await mutate(
    'access-log-save',
    {
      settings,
      confirm: true,
      ...(scrub ? { clear_agent_headers: true } : {}),
      ...(draft.revision ? { revision: draft.revision, clear_history: reset } : {}),
    },
    draft.node,
  );
  if (!ownsDialog(draft.source, draft.node, el)) return;
  close();
  toast(phrase('requests.saved'));
  refresh();
});
on('request-clear', (_, source) => {
  const node = state.node;
  return confirmAction(
    phrase('requests.purge', { server: selectedServer(node) }),
    html`<p>${phrase('requests.warning')}</p>`,
    phrase('requests.erase_all'),
    async () => {
      const approval = $('#modal [data-action=confirm]');
      if (!ownsDialog(source, node, approval)) throw new MessageError(phrase('requests.reload'));
      await mutate('access-log-clear', { confirm: true }, node);
      if (ownsDialog(source, node, approval)) refresh();
    },
  );
});
