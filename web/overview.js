import {
  $,
  html,
  paint,
  button,
  primary,
  heading,
  icon,
  iconButton,
  segmented,
  tabs,
  status,
  card,
  empty,
  bytes,
  number,
  stamp,
  duration,
  facts,
  help,
  on,
  toast,
} from './components.js';
import { state, call, panel, go, refresh } from './client.js';
import { availability, attention } from './availability.js';
import {
  metricCards,
  detailChart,
  renderCharts,
  series,
  addPoint,
  rangePicker,
  restoreCpuPoint,
} from './charts.js';
import { setText, phrase, joinText, MessageError } from './language.js';
import { percentage } from './format.js';
import { PlotProbe } from './plot.js';
import { cpuShares } from './history.js';
import { nodeName } from './targets.js';
import { eventList, securityStrip } from './audit.js';
import { timeline } from './timeline.js';
import { showScene, appearanceSettings } from './appearance.js';

import { projectTable, projectNumbers } from './projects.js';
const overviewTabs = () =>
  tabs(
    phrase('overview.sections'),
    [
      ['overview', phrase('overview.summary')],
      ['monitor', phrase('overview.monitor')],
      ...(state.accessVersion >= 5 ? [['availability', phrase('overview.availability')]] : []),
      ['events', phrase('overview.events')],
    ],
    state.route,
    'go',
    'overview',
  );
function hero(s) {
  const h = s.host;
  if (state.mode === 'compact')
    return html`<div class="spread wrap">
      <div class="row wrap">
        <b>${h.name}</b>${status(true, phrase('state.online'))}<small
          >${duration(s.uptime)} · ${h.os}</small
        >
      </div>
      ${rangePicker()}
    </div>`;
  if (state.mode === 'overview')
    return html`<div class="overviewTop">
      <div class="row wrap">
        <h2>${h.name}</h2>
        ${status(true, phrase('state.online'))}<small>${duration(s.uptime)}</small>
      </div>
      ${rangePicker()}
    </div>`;
  return html`<section class="hero">
    <canvas id="scene" aria-hidden="true"></canvas>
    <button class="editScene" data-action="choose-image" aria-label="${phrase('overview.picture')}">
      ${icon('scenic')}
    </button>
    <div class="row">
      <span class="pill"><i class="dot"></i>${phrase('state.online')}</span
      ><span class="uptime">${phrase('overview.uptime')} ${duration(s.uptime)}</span>
    </div>
    <h2>${h.name}</h2>
    <div class="details">
      <span>${h.os}</span><i></i><span>${h.cores} vCPU</span><i></i
      ><span>${bytes(h.total, 1)} RAM</span><i></i
      ><span>${h.capacity ? bytes(h.capacity, 1) : phrase('overview.no_disk')}</span>
    </div>
  </section>`;
}
function hostDetails(s) {
  return html`<div class="split">
    ${facts([
      [
        phrase('overview.load'),
        joinText(...s.load.flatMap((v, i) => [i ? ' / ' : '', number(v, 2)])),
      ],
      [phrase('overview.steal'), percentage(s.steal, 2)],
      [
        phrase('overview.swap'),
        phrase('overview.of', { current: bytes(s.swap), total: bytes(s.swap_total) }),
      ],
      [phrase('overview.root_free'), s.host.capacity ? bytes(s.free) : phrase('state.no_data')],
    ])}
    ${facts([
      [
        phrase('overview.io'),
        s.rd == null
          ? '—'
          : joinText(
              phrase('unit.per_second', { value: bytes(s.rd) }),
              ' · ',
              s.wr == null ? '—' : phrase('unit.per_second', { value: bytes(s.wr) }),
            ),
      ],
      [phrase('overview.io_wait'), percentage(s.iowait, 2)],
      [
        phrase('overview.io_pressure'),
        s.psi == null ? phrase('state.no_data') : percentage(s.psi, 2),
      ],
      [phrase('overview.interface'), s.host.interface || '—'],
    ])}
  </div>`;
}
export async function overview(signal) {
  if (state.route === 'availability') return availability(signal, overviewTabs());
  const monitor = state.route === 'monitor';
  const [s, points, events, projects, accessSummary, checks] = await Promise.all([
    call('overview', {}, signal),
    call('history', { range: state.range }, signal),
    call('events', {}, signal),
    call('projects', {}, signal),
    call('security-summary', {}, signal).catch(() => null),
    !monitor && state.accessVersion >= 5
      ? panel('probe-list', { node: state.node }, signal).catch(() => null)
      : null,
  ]);
  if (!s.ts) throw new MessageError(phrase('overview.waiting'));
  state.snapshot = s;
  addPoint(points, s);
  const eventButton = button('go', phrase('overview.all_events'), { id: 'events' });
  const view = html`${
      monitor
        ? overviewTabs()
        : html`<div class="overview-toolbar">
            ${overviewTabs()}
            ${segmented(
              phrase('navigation.mode'),
              'mode',
              [
                ['overview', phrase('navigation.charts'), 'overview'],
                ['panorama', phrase('navigation.panorama'), 'scenic'],
                ['compact', phrase('navigation.table'), 'table'],
              ],
              state.mode,
              'mode',
            )}
          </div>`
    }
    ${monitor ? '' : hero(s)}
    <section>
      ${monitor || state.mode === 'panorama' ? heading(phrase('overview.resources'), rangePicker()) : ''}
      <div id="metric-grid">${metricCards(s)}</div>
    </section>
    ${
      monitor
        ? html`<section class="card pad">
            ${heading(series[state.metric][0], html`<small id="sample-time">${stamp(s.ts)}</small>`)}
            <div id="detail">${detailChart(state.metric, points)}</div>
            ${
              state.metric === 'cpu'
                ? html`<div class="col tight mt" id="cpu-detail">
                    <small>${phrase('overview.select_point')}</small>
                    <div id="cpu-window" aria-live="polite"></div>
                    <div>
                      ${button('go', phrase('overview.usage'), { id: 'usage', symbol: 'monitor' })}
                    </div>
                  </div>`
                : ''
            }
            ${state.metric === 'net' ? html`<div class="row mt"><span style="color:var(--graph3)">${phrase('chart.in')}</span><span style="color:var(--graph4)">${phrase('chart.out')}</span></div>` : ''}
          </section>`
        : ''
    }
    ${monitor ? '' : securityStrip(accessSummary)}
    ${checks ? attention(projects, checks.items) : ''}
    <section id="home-projects">
      ${heading(monitor ? phrase('overview.active_projects') : phrase('navigation.projects'), primary('go', phrase('action.deploy'), 'plus', 'deploy'))}
      ${projectTable(projects)}
    </section>
    ${monitor ? card(phrase('overview.system'), html`<div id="host-details">${hostDetails(s)}</div>`) : card(phrase('overview.recent'), eventList(events.slice(0, 4)), eventButton)} `;
  return {
    view,
    mount() {
      showScene();
      projectNumbers(projects, s);
      renderCharts(points);
      if (monitor && state.metric === 'cpu') attachCpu(points, signal);
    },
    update(next) {
      addPoint(points, next, signal);
      projectNumbers(projects, next);
      const active = document.activeElement;
      if (
        active?.closest('#metric-grid,#detail') ||
        $('#metric-grid .spark:hover') ||
        $('#detail svg:hover')
      )
        return;
      PlotProbe.hide();
      paint('#metric-grid', metricCards(next));
      if (monitor) {
        paint('#detail', detailChart(state.metric, points));
        paint('#host-details', hostDetails(next));
        setText($('#sample-time'), stamp(next.ts));
      }
      renderCharts(points);
    },
  };
}
export async function activity(signal) {
  if (state.accessVersion >= 5) return timeline(signal);
  const items = await call('events', {}, signal);
  return {
    view: html`${card(phrase('navigation.event_log'), eventList(items), iconButton('retry', phrase('action.refresh'), 'rotate'))}`,
  };
}
export function appearance() {
  return {
    view: html`<div class="settings-single">
      ${card(phrase('navigation.appearance'), appearanceSettings(), '', phrase('overview.appearance_help'))}
    </div>`,
  };
}
function attachCpu(points, signal) {
  let generation = 0,
    request;
  const node = state.node;
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const box = $('#cpu-window');
  async function show(p) {
    request?.abort();
    request = new AbortController();
    const ticket = ++generation;
    if (p.gap || p.cpu == null) {
      paint(
        box,
        html`<p class="warn">
          ${phrase('overview.no_samples', { start: stamp(p.from || p.ts), end: stamp(p.to || p.ts), zone })}
        </p>`,
      );
      return;
    }
    const modern = state.snapshot?.logical_cpus > 0;
    if (p.unknownDuration || (!modern && p.step < 60)) {
      paint(
        box,
        html`<p>
          ${phrase('overview.legacy_sample', { time: stamp(p.ts), zone, load: percentage(p.cpu, 2) })}
        </p>`,
      );
      return;
    }
    const sample = p.sample || p.step < 60;
    const from = sample ? p.ts - p.step : p.ts,
      to = sample ? p.ts : p.ts + p.step;
    const duration = p.interval || p.step;
    const text = html`<b>${stamp(from)} — ${stamp(to)} · ${zone}</b>
      <span
        >${phrase('overview.interval', { seconds: number(duration, 2), load: percentage(p.cpu, 2), method: phrase(sample ? 'overview.sample' : 'overview.weighted') })}</span
      >`;
    paint(
      box,
      html`<div class="col tight">
        ${text}<small>${phrase('overview.loading_history')}</small>
      </div>`,
    );
    const allowed = !state.member || state.access?.role === 'owner';
    const result =
      allowed && modern
        ? await call(
            'cpu-interval',
            { ts: p.ts, step: p.step, sample: !!sample },
            request.signal,
            node,
          ).catch(() => null)
        : null;
    if (signal.aborted || node !== state.node || ticket !== generation || !box.isConnected) return;
    // The open minute can change during a flush. A new measurement cannot
    // explain a different point that was already shown.
    const changed = result?.cpu != null && Math.abs(result.cpu - p.cpu) > 0.000001;
    const data = changed ? null : result;
    const values = data?.items || [];
    paint(
      box,
      html`<div class="col tight">
        ${text}
        ${data?.seconds > 0 ? html`<small>${phrase('overview.coverage', { seconds: number(data.seconds, 2), cores: data.cores, kind: phrase(sample ? 'overview.samples' : 'overview.intervals'), count: data.samples })}</small>` : ''}
        ${
          values.length
            ? html`<div>${phrase('overview.recorded', { count: data.recorded })}</div>
                ${facts(values.map((row) => [row.id, row.host == null ? '—' : phrase('overview.percent_of_host', { value: percentage(row.host, 2) })]))}`
            : html`<span
                >${changed ? phrase('overview.changed') : allowed ? phrase('overview.no_history') : phrase('overview.history_owner')}
                ${phrase('overview.no_cause')}</span
              >`
        }
        <small
          >${data?.partial ? joinText(phrase('overview.partial'), ' ') : ''}${phrase('overview.scope')}</small
        >
        <div>${button('go', phrase('overview.services'), { id: 'services' })}</div>
      </div>`,
    );
  }
  signal.addEventListener('abort', () => request?.abort(), { once: true });
  $('#detail').addEventListener('cpu-point', (e) => show(e.detail));
  const saved = restoreCpuPoint(points);
  if (saved) void show(saved);
}
function overhead(s) {
  const node = state.nodes.find((n) => n.id === state.node);
  const local = state.node === 'local';
  const elapsed = s.interval;
  const cpu = s.overhead ?? (s.sampled ? s.cpu : null);
  const percent = (v) => percentage(v, 3);
  const memory = (v) => (v == null ? '—' : bytes(v, 2));
  const cost = Number.isFinite(cpu) && elapsed > 0 ? (cpu * elapsed) / 100 : null;
  const shares = cpuShares(cost, elapsed, s.logical_cpus);
  return html`<div class="col">
    ${facts([
      [phrase('common.server'), nodeName(node)],
      [
        phrase('overview.measure'),
        elapsed > 0
          ? phrase('overview.measured', {
              time: stamp(s.sampled || s.ts),
              seconds: number(elapsed, 2),
            })
          : phrase('overview.unknown_interval'),
      ],
      [local ? phrase('overview.panel_core') : phrase('overview.agent_core'), percent(cpu)],
      [phrase('overview.share'), percent(shares?.host)],
      [
        phrase('overview.cpu_limit'),
        s.cpu_limit
          ? phrase('overview.quota', { limit: number(s.cpu_limit, 2) })
          : phrase('overview.no_limit'),
      ],
      [phrase('overview.rss'), memory(s.rss)],
      [phrase('overview.peak'), memory(s.peak)],
      [phrase('overview.executor'), phrase('state.no_data')],
    ])}
    <details>
      <summary>${phrase('overview.math')}</summary>
      <p>
        ${local ? phrase('overview.one_panel') : phrase('overview.one_agent')}
        ${phrase('overview.excluded')}
      </p>
      ${shares ? html`<p>${phrase('overview.math_detail', { cost: number(cost, 4), cores: s.logical_cpus, seconds: number(elapsed, 2), share: percent(shares.host) })}</p>` : ''}
      <p>${phrase('overview.example')}</p>
    </details>
  </div>`;
}
export async function usage(signal) {
  const info = await call('usage', {}, signal);
  return {
    view: html`<div class="split">
      ${card('Arivo ' + info.version, html`<div id="overhead">${overhead(info)}</div>`, iconButton('retry', phrase('action.refresh'), 'rotate'), phrase('overview.scope_help'))}
      ${card(
        phrase('overview.data'),
        facts([
          ['SQLite', bytes(info.db)],
          [phrase('overview.wal'), bytes(info.wal)],
          [phrase('overview.descriptors'), info.fd],
          [phrase('overview.subscriptions'), info.subscribers],
          [
            phrase('overview.executor_label'),
            info.broker ? phrase('overview.configured') : phrase('state.disabled'),
          ],
        ]),
      )}
    </div>`,
    update(s) {
      const box = $('#overhead');
      const opened = box.querySelector('details')?.open;
      const focused = document.activeElement === box.querySelector('summary');
      paint(box, overhead(s));
      if (opened) box.querySelector('details').open = true;
      if (focused) box.querySelector('summary').focus({ preventScroll: true });
    },
  };
}
