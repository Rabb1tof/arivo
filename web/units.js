import { listText, number, percentage } from './format.js';
import { phrase, joinText, errorText, MessageError } from './language.js';
import {
  $,
  html,
  field,
  form,
  on,
  onForm,
  button,
  card,
  stamp,
  bytes,
  facts,
  dialog,
  close,
  toast,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';

const labels = {
  enabled: phrase('unit.enabled'),
  disabled: phrase('state.disabled'),
  'enabled-runtime': phrase('unit.until_boot'),
  static: phrase('unit.dependencies_only'),
  masked: phrase('unit.masked'),
  'masked-runtime': phrase('unit.masked_runtime'),
  indirect: phrase('unit.indirect'),
  generated: phrase('unit.generated'),
  transient: phrase('unit.transient'),
  alias: phrase('unit.alias'),
  linked: phrase('unit.linked'),
  'linked-runtime': phrase('unit.linked_runtime'),
  active: phrase('unit.active'),
  inactive: phrase('unit.inactive'),
  activating: phrase('unit.starting'),
  deactivating: phrase('unit.stopping'),
  failed: phrase('state.failed'),
  reloading: phrase('unit.reloading'),
  running: phrase('status.running'),
  dead: phrase('unit.stopped'),
  exited: phrase('unit.exited'),
  success: phrase('unit.success'),
  'exit-code': phrase('unit.exit_error'),
  'oom-kill': phrase('unit.oom'),
  timeout: phrase('unit.timeout'),
  signal: phrase('unit.signal'),
  resources: phrase('unit.resources'),
};
const wording = (v) => labels[v] || v || phrase('state.no_data');
const list = (rows) => (rows?.length ? listText(rows) : phrase('unit.none'));
const tick = (time) =>
  Number.isFinite(time) && time > 0 && time < 9e18
    ? stamp(time > 1e14 ? time / 1e6 : time > 1e11 ? time / 1000 : time)
    : phrase('state.no_data');
const limit = (v, format) => (v != null ? format(v) : phrase('unit.unset'));
const snapshots = new WeakMap();
export const startup = (s) =>
  s.autostart ? phrase('unit.autostart', { state: wording(s.autostart) }) : '';
function outcome(u) {
  if (!u.exit?.time) return phrase('unit.no_exit');
  const code =
    u.exit.code === 1
      ? phrase('unit.code')
      : u.exit.code === 2
        ? phrase('unit.signal_label')
        : phrase('unit.status_label');
  return joinText(wording(u.result), ' · ', code, ' ', u.exit.status ?? '—', ' · ', u.exit.time);
}
export function unitPanel(s, info, canChange) {
  if (!info) return '';
  if (info.error) return card(phrase('unit.state'), html`<p>${info.error}</p>`);
  const allowed = canChange && s.manage && info.managed && !s.managed_by && !info.protected;
  const action = info.autostart === 'disabled' ? 'enable' : 'disable';
  const toggleable = ['enabled', 'enabled-runtime', 'disabled'].includes(info.autostart);
  const ports = info.ports?.map(
    (p) => p.protocol.toUpperCase() + ' · ' + p.address + ' · ' + p.port,
  );
  return card(
    phrase('unit.state'),
    html`<div class="col" data-unit="${s.id}">
      ${facts([
        [phrase('unit.current'), joinText(wording(info.state), ' · ', wording(info.sub))],
        [phrase('unit.startup'), wording(info.autostart)],
        [phrase('unit.last_exit'), outcome(info)],
        [
          phrase('unit.restarts'),
          info.restarts == null ? phrase('state.no_data') : number(info.restarts, 0),
        ],
        [
          phrase('unit.listening'),
          ports
            ? ports.length
              ? listText(ports)
              : phrase('unit.no_ports')
            : phrase('unit.ports_unavailable'),
        ],
      ])}
      <div class="actions">
        ${allowed && toggleable ? button('unit-preview', action === 'enable' ? phrase('unit.enable') : phrase('unit.disable'), { id: action }) : ''}
        ${allowed ? button('unit-limits', phrase('unit.edit'), { id: s.id }) : ''}
        ${button('event-target', phrase('unit.activity'), { id: s.id, symbol: 'events' })}
      </div>
      ${
        info.protected
          ? html`<small>${phrase('unit.protected')}</small>`
          : !allowed
            ? html`<small>${phrase('unit.needs_management')}</small>`
            : ''
      }
      ${!toggleable && info.autostart === 'static' ? html`<small>${phrase('unit.static')}</small>` : ''}
      <details>
        <summary>${phrase('unit.limits')}</summary>
        ${facts([
          [phrase('chart.cpu'), limit(info.cpu_percent, (v) => percentage(v, 2))],
          [
            phrase('unit.memory_current'),
            info.memory_current == null ? phrase('state.no_data') : bytes(info.memory_current),
          ],
          [phrase('unit.memory_high'), limit(info.memory_high, bytes)],
          [phrase('unit.memory_max'), limit(info.memory_max, bytes)],
          [
            phrase('unit.tasks_current'),
            info.tasks_current == null ? phrase('state.no_data') : number(info.tasks_current, 0),
          ],
          [phrase('unit.tasks_max'), limit(info.tasks_max, (v) => number(v, 0))],
        ])}
      </details>
      <details>
        <summary>${phrase('unit.dependencies')}</summary>
        ${facts([
          [phrase('unit.requires'), list(info.Requires)],
          [phrase('unit.wants'), list(info.Wants)],
          [phrase('unit.after'), list(info.After)],
          [phrase('unit.before'), list(info.Before)],
          [phrase('unit.triggers'), list(info.TriggeredBy)],
        ])}
      </details>
      <details>
        <summary>
          ${phrase('unit.timers', { total: info.timers ? number(info.timers.length, 0) : phrase('unit.no_data') })}
        </summary>
        ${info.timers?.map((t) => html`<article class="grant-row"><b class="break">${t.unit}</b><small>${phrase('unit.timer_run', { previous: tick(t.last), next: tick(t.next) })}</small></article>`)}
        <small>${phrase('unit.timer_help')}</small>
      </details>
    </div>`,
  );
}

export async function inspectUnit(s, signal) {
  if (s.kind !== 'systemd' || state.accessVersion < 6) return null;
  try {
    return await call('unit-info', { id: s.id }, signal);
  } catch (e) {
    if (signal.aborted) throw e;
    return { error: errorText(e) };
  }
}
const limitFields = [
  ['cpu_percent', phrase('unit.cpu_percent'), 102400],
  ['memory_high_mib', phrase('unit.memory_mib'), 16777216],
  ['tasks_max', phrase('unit.tasks'), 4000000],
];
on('unit-limits', (id) => {
  dialog(
    phrase('unit.limit_title', { service: id.slice(8) }),
    form(
      'unit-limits',
      html`
        <p>${phrase('unit.keep')}</p>
        ${limitFields.map(([key, label, max]) => field(key, label, '', { type: 'number', min: 0, max, placeholder: phrase('unit.unchanged') }))}
        <small>${phrase('unit.limits_help')}</small>
      `,
      phrase('unit.review'),
      id,
    ),
  );
});
onForm('unit-limits', async (d, _, id) => {
  const limits = Object.fromEntries(
    limitFields.filter(([k]) => d[k] !== '').map(([k]) => [k, Number(d[k])]),
  );
  if (!Object.keys(limits).length) throw new MessageError(phrase('unit.choose'));
  return preview({ id, limits, action: 'limits' });
});
on('unit-preview', (action, b) => preview({ action, id: b.closest('[data-unit]').dataset.unit }));
async function preview(request) {
  const node = state.node;
  const data = await mutate('unit-plan', request, node);
  if (node !== state.node) return;
  const before = data.before;
  const limits = request.action === 'limits';
  const previous = {
    cpu_percent: before.cpu_percent,
    memory_high_mib: before.memory_high == null ? null : before.memory_high / 1024 ** 2,
    tasks_max: before.tasks_max,
  };
  const fields = limits
    ? limitFields
        .filter(([k]) => k in data.limits)
        .map(([k, label]) => [
          label,
          joinText(
            previous[k] == null ? phrase('unit.missing') : number(previous[k], 3),
            ' → ',
            data.limits[k] ? number(data.limits[k], 3) : phrase('unit.remove'),
          ),
        ])
    : [
        [
          phrase('unit.startup'),
          joinText(
            wording(before.autostart),
            ' → ',
            request.action === 'enable' ? phrase('action.enable') : phrase('action.disable'),
          ),
        ],
        [phrase('unit.current'), wording(before.state)],
      ];
  dialog(
    phrase('unit.check_title', { service: request.id.slice(8) }),
    form(
      'unit-apply',
      html`
        ${facts(fields)}
        <p>${limits ? phrase('unit.apply_effect') : phrase('unit.boot_effect')}</p>
      `,
      phrase('action.apply'),
    ),
  );
  snapshots.set($('[data-form=unit-apply]'), { request, plan: data.plan, node });
}
onForm('unit-apply', async (_, f) => {
  const { node, request, plan } = snapshots.get(f);
  if (node !== state.node) throw new MessageError(phrase('unit.select_original'));
  await mutate('unit-apply', { ...request, plan, confirm: true }, node);
  close();
  refresh();
  toast(phrase('unit.verified'));
});
