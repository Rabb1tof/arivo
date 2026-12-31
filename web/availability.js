import { number } from './format.js';
import { phrase, joinText, MessageError, errorText, displayFields } from './language.js';
import {
  $,
  html,
  paint,
  on,
  onChange,
  onForm,
  form,
  field,
  select,
  dialog,
  close,
  button,
  primary,
  heading,
  card,
  empty,
  facts,
  stamp,
  duration,
  toast,
  confirmAction,
} from './components.js';
import { state, panel, go, refresh } from './client.js';
import { instanceState } from './instance-state.js';
import { nodeName } from './targets.js';

const labels = {
  up: phrase('audit.available'),
  down: phrase('probe.down'),
  unknown: phrase('probe.no_sample'),
  waiting: phrase('usage.ready'),
  warning: phrase('probe.warning'),
  paused: phrase('action.pause'),
};
const name = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const route = (c) =>
  (c.former_observer || name(c.observer)) + ' → ' + (c.former_target || name(c.node));
const url = (s) => s.kind.toUpperCase() + ' · ' + s.host + ':' + s.port;
export const probeStatus = (c) =>
  html`<span
    class="${c.state === 'down' ? 'bad' : ['warning', 'unknown'].includes(c.state) ? 'warn' : c.state === 'up' ? 'good' : 'muted'}"
    >${labels[c.state]}</span
  >`;
const views = new WeakMap();
const request = (c) => ({ node: c.node, id: c.id, observer: c.observer });
const interval = (c) => phrase('probe.rate', { minutes: c.interval, threshold: c.threshold });
function summary(c) {
  const v = c.last;
  return html`<div class="col">
    <b class="break">${url(c.site)}</b>
    <small class="break">${route(c)} · ${c.site.instance}</small>
    <div class="row wrap">
      ${probeStatus(c)}${v ? html`<small>${stamp(v.at)}${v.ok == null ? '' : joinText(' · ', phrase('probe.ms', { count: v.elapsed_ms }))} · ${displayFields(v, 'detail').detail}</small>` : ''}
    </div>
    ${c.interrupted ? html`<small>${phrase('probe.gap')}</small>` : c.down_since ? html`<small>${phrase('probe.start', { time: stamp(c.down_since) })}</small>` : ''}
  </div>`;
}
export function attention(projects, checks) {
  const trouble = checks.filter((c) => ['down', 'warning', 'unknown'].includes(c.state));
  const affected = projects.filter(
    (p) => instanceState(p) !== 'running' && !trouble.some((c) => c.site.instance === p.id),
  );
  if (!trouble.length && !affected.length) return '';
  return card(
    phrase('probe.attention'),
    html`<div class="col">
      ${trouble
        .slice(0, 4)
        .map(
          (c) =>
            html`<div class="spread wrap">
              ${summary(c)} ${button('diagnose', phrase('action.check'), { id: c.site.instance })}
            </div>`,
        )}
      ${affected.slice(0, 4).map((p) => html`<div class="spread wrap"><span class="break">${p.id} · ${{ stopped: phrase('status.stopped'), unknown: phrase('state.no_data'), recovery: phrase('probe.verify') }[instanceState(p)]}</span>${button('diagnose', phrase('action.check'), { id: p.id })}</div>`)}
      ${trouble.length > 4 ? button('go', phrase('probe.all'), { id: 'availability' }) : ''}
    </div>`,
  );
}
export async function availability(signal, tabs) {
  const node = state.node;
  const { items } = await panel('probe-list', { node }, signal);
  const peers = state.nodes.filter((n) => n.id !== node && n.control);
  let timer;
  return {
    view: html`${tabs}
      <div class="col" id="availability-list">
        ${heading(phrase('probe.on', { node: name(node) }), peers.length ? primary('probe-new', phrase('probe.add'), 'plus') : button('go', phrase('fleet.connect'), { id: 'nodes', symbol: 'server' }))}
        <p>${phrase('probe.help')}</p>
        ${
          items.length
            ? items.map((c) =>
                card(
                  c.site.instance,
                  html`<div class="col">
                    ${summary(c)}<small
                      >${interval(c)} ·
                      ${c.paused ? phrase('docker.paused') : phrase('probe.next', { time: stamp(c.next) })}</small
                    >
                    <div class="actions">
                      ${button('probe-details', phrase('disk.history'), { id: c.id })}
                      ${
                        c.detached
                          ? html`<small class="warn">${phrase('probe.detached')}</small>`
                          : html` ${button('probe-check', phrase('jobs.run'), { id: c.id, symbol: 'rotate' })}
                            ${button('probe-toggle', c.paused ? phrase('action.resume') : phrase('action.pause'), { id: c.id })}`
                      }
                      ${button('diagnose', phrase('probe.diagnose'), { id: c.site.instance })}
                    </div>
                  </div>`,
                ),
              )
            : empty(peers.length ? phrase('probe.choose') : phrase('probe.need_servers'))
        }
      </div>`,
    mount() {
      views.set($('#availability-list'), items);
      if (items.length)
        timer = setInterval(() => {
          if (!document.hidden && !$('#modal').open) refresh();
        }, 60000);
    },
    dispose() {
      clearInterval(timer);
    },
  };
}
const find = (id) => views.get($('#availability-list'))?.find((c) => c.id === id);
on('probe-details', (id, b) => probeHistory(state.node, id, b));
export async function probeHistory(node, id, b, observer) {
  const selected = state.node;
  const { items } = await panel('probe-list', { node, id });
  if (!b.isConnected || state.node !== selected) return;
  const c = items[0];
  if (!c || c.id !== id || c.node !== node || (observer && c.observer !== observer))
    throw new MessageError(phrase('probe.changed'));
  dialog(
    phrase('probe.history'),
    html`<div class="col" data-probe-history>
      ${summary(c)} ${c.detached ? html`<p class="warn">${phrase('probe.stopped')}</p>` : ''}
      ${facts([
        [phrase('probe.interval'), interval(c)],
        [phrase('probe.failures'), number(c.failures, 0)],
        [phrase('probe.restored'), c.last_restored ? stamp(c.last_restored) : phrase('probe.none')],
        [
          phrase('probe.downtime'),
          c.last_restored
            ? c.last_interrupted
              ? phrase('probe.unknown')
              : duration(c.last_duration)
            : phrase('probe.none'),
        ],
      ])}
      <div class="actions">
        ${button('probe-remove', phrase('probe.delete'), { id, kind: 'danger' })}
      </div>
      ${c.history.map(
        (v) =>
          html`<div class="grant-row">
            <small
              >${stamp(v.at)} ·
              ${v.ok == null ? phrase('probe.no_sample') : phrase('probe.ms', { count: v.elapsed_ms })}</small
            >
            <span class="${v.ok === false ? 'bad' : ''}">${displayFields(v, 'detail').detail}</span>
          </div>`,
      )}
    </div>`,
  );
  views.set($('[data-probe-history]'), { c, selected });
}
on('probe-remove', (id) => {
  const { c, selected } = views.get($('[data-probe-history]')) || {};
  if (!c || id !== c.id) return;
  confirmAction(
    phrase('probe.delete_title'),
    phrase('probe.delete_effect', { site: url(c.site), route: route(c) }),
    phrase('action.delete'),
    async () => {
      if (selected !== state.node) throw new MessageError(phrase('probe.moved'));
      await panel('probe-delete', { ...request(c), confirm: true });
      refresh();
    },
  );
});
on('probe-check', async (id) => {
  const c = find(id);
  const result = await panel('probe-run', request(c));
  toast(displayFields(result.last, 'detail')?.detail || phrase('probe.refreshed'));
  refresh();
});
on('probe-toggle', async (id) => {
  const c = find(id);
  await panel('probe-pause', { ...request(c), paused: !c.paused });
  refresh();
});
function extra(f) {
  const site = views.get(f)?.sites[Number(f.elements.site.value)];
  if (!site) return;
  f.elements.code.closest('label').hidden = !['https', 'http'].includes(site.kind);
  f.elements.expected.closest('label').hidden = site.kind !== 'dns';
}
onChange('change-site', (_, el) => extra(el.form));
on('probe-new', async (instance, b) => {
  const node = state.node;
  const peers = state.nodes.filter((n) => n.id !== node && n.control && n.online);
  if (!peers.length) {
    dialog(
      phrase('probe.observer'),
      html`<div class="col">
        <p>${phrase('probe.connect')}</p>
        <div>${button('go', phrase('navigation.servers'), { id: 'nodes' })}</div>
      </div>`,
    );
    return;
  }
  const list = await panel('probe-options', { node });
  if (!b.isConnected) return;
  const sites = list.sites.filter((s) => !instance || s.instance === instance);
  if (!sites.length) throw new MessageError(phrase('probe.no_addresses'));
  dialog(
    phrase('probe.new', { server: name(node) }),
    form(
      'add-probe',
      html` ${select(
          'observer',
          phrase('probe.from'),
          peers.map((n) => [n.id, nodeName(n)]),
          peers[0].id,
        )}
        ${select(
          'site',
          phrase('probe.destination'),
          sites.map((s, i) => [i, s.instance + ' · ' + url(s)]),
          0,
          'change-site',
        )}
        ${field('code', phrase('probe.http'), '', { placeholder: phrase('probe.http_any'), type: 'number', min: 100, max: 599 })}
        ${field('expected', phrase('probe.ip'), '', { placeholder: phrase('probe.ip_any') })}
        <div class="grid2">
          ${select(
            'interval',
            phrase('probe.interval'),
            [1, 5, 10, 15, 30, 60].map((n) => [n, phrase('probe.minutes', { count: n })]),
            5,
          )}
          ${select(
            'threshold',
            phrase('probe.failures'),
            [1, 2, 3, 5, 10].map((n) => [n, String(n)]),
            2,
          )}
        </div>
        <small>${phrase('probe.delivery')}</small>`,
      phrase('probe.create'),
    ),
  );
  const f = $('[data-form=add-probe]');
  views.set(f, { sites, node });
  extra(f);
});
onForm('add-probe', async (d, f) => {
  const { sites, node } = views.get(f);
  const site = { ...sites[Number(d.site)] };
  if (site.kind === 'dns') site.expected = d.expected.trim() || null;
  if (['https', 'http'].includes(site.kind)) site.code = Number(d.code) || 0;
  await panel('probe-save', {
    node,
    observer: d.observer,
    site,
    interval: Number(d.interval),
    threshold: Number(d.threshold),
  });
  close();
  go('availability');
});
on('diagnose', async (id) => {
  const node = state.node;
  dialog(
    phrase('probe.diagnostics', { id }),
    html`<p id="diagnosing" role="status">${phrase('probe.progress')}</p>`,
  );
  const marker = $('#diagnosing');
  let result;
  try {
    result = await panel('diagnose', { node, id });
  } catch (e) {
    if (marker.isConnected)
      dialog(
        phrase('clean.missing'),
        html`<div class="col">
          <p>${errorText(e)}</p>
          <small>${phrase('probe.retry')}</small>
          ${button('go', phrase('probe.external'), { id: 'availability' })}
        </div>`,
      );
    return;
  }
  if (!marker.isConnected || state.node !== node) return;
  const badges = {
    ok: phrase('trigger.checked'),
    warning: phrase('probe.inspect'),
    failed: phrase('state.failed'),
    unknown: phrase('state.no_data'),
  };
  const items = result.items.map((row) => displayFields(row, 'area', 'detail', 'next'));
  const problem =
    items.find((r) => r.status === 'failed') || items.find((r) => r.status === 'warning');
  const outside = result.probes.some((c) => c.state === 'down');
  const title = problem
    ? joinText(problem.area, ' · ', problem.detail)
    : outside
      ? phrase('probe.failed')
      : phrase('probe.clear');
  dialog(
    phrase('probe.diagnostics', { id }),
    html`<div class="col">
      <small
        >${name(node)} · ${stamp(result.checked)} ·
        ${result.type === 'worker' ? phrase('probe.worker') : phrase('probe.app')}</small
      >
      <b class="break">${title}</b>
      ${problem ? html`<p class="break">${problem.next}</p>` : ''}
      ${items.map(
        (r) =>
          html`<div class="grant-row">
            <div class="spread wrap">
              <b>${r.area}</b
              ><small
                class="${r.status === 'failed' ? 'bad' : r.status === 'warning' ? 'warn' : r.status === 'ok' ? 'good' : ''}"
                >${badges[r.status]}</small
              >
            </div>
            <small class="break">${r.detail}</small>
            ${r.next && r !== problem ? html`<span>${r.next}</span>` : ''}
          </div>`,
      )}
      ${result.probes.map((c) => html`<div class="grant-row">${summary(c)}</div>`)}
      ${!result.probes.length && result.type !== 'worker' ? html`<small>${phrase('probe.no_external')}</small>` : ''}
      <div class="actions">
        ${button('project-logs', phrase('probe.logs'), { id })}
        ${button('event-target', phrase('probe.history_app'), { id })}
        ${result.access_log ? button('diagnosis-requests', phrase('probe.requests'), { id: id + '@' + result.checked }) : ''}
        ${result.probes.length ? button('go', phrase('overview.availability'), { id: 'availability' }) : result.type !== 'worker' ? button('probe-new', phrase('probe.add'), { id }) : ''}
      </div>
    </div>`,
  );
});
on('diagnosis-requests', (args) => go('requests', 'diagnosis', args));
