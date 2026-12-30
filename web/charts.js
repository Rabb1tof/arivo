import {
  html,
  icon,
  number,
  bytes,
  stamp,
  segmented,
  paint,
  on,
  help,
  button,
} from './components.js';
import { state, refresh, go, call } from './client.js';
import { phrase, setText, joinText } from './language.js';
import { percentage } from './format.js';
import { PlotProbe } from './plot.js';
import { appendSample, timeline, missingInterval, restoreSamples, windowAt } from './history.js';

const percent = (n) => percentage(n);
const speed = (n) => (n == null ? '—' : joinText(number(n / 125000, 3), ' ', phrase('unit.mbps')));
const volume = (n) => bytes(n, 2);
const io = (n) => (n == null ? '—' : phrase('unit.per_second', { value: bytes(n) }));
export const series = {
  cpu: [phrase('chart.cpu'), 'cpu', '--graph0', percent],
  ram: [phrase('chart.ram'), 'ram', '--graph1', volume],
  disk: [phrase('chart.disk'), 'disk', '--graph2', volume],
  net: [phrase('chart.net'), 'net', '--graph3', speed],
  rx: [phrase('chart.in'), 'down', '--graph3', speed],
  tx: [phrase('chart.out'), 'up', '--graph4', speed],
  rd: [phrase('chart.read'), 'down', '--graph2', io],
  wr: [phrase('chart.write'), 'up', '--graph3', io],
};
export const periods = [
  [3600, phrase('charts.hours', { hours: 1 })],
  [21600, phrase('charts.hours', { hours: 6 })],
  [86400, phrase('charts.hours', { hours: 24 })],
  [604800, phrase('charts.days', { days: 7 })],
];
export const rangePicker = () => segmented(phrase('charts.period'), 'range', periods, state.range);
on('range', (id) => {
  state.range = Number(id);
  refresh();
});
on('inspect', (id) => {
  state.metric = id;
  go('monitor');
});

function describe(metric, s) {
  const [label, symbol, color] = series[metric],
    h = s.host;
  const n = metric === 'net' ? s.rx : s[metric];
  const total = { ram: h.total, disk: h.capacity, cpu: 100 }[metric];
  const [unitScale, unit] =
    metric === 'net'
      ? [125000, phrase('unit.mbps')]
      : metric === 'cpu'
        ? [1, '']
        : total < 1024 ** 3
          ? [1024 ** 2, phrase('unit.mib')]
          : [1024 ** 3, phrase('unit.gib')];
  const value = metric === 'cpu' ? percent(n) : n == null ? '—' : number(n / unitScale, 2);
  const extra =
    metric === 'cpu'
      ? h.cores + ' vCPU'
      : metric === 'net'
        ? speed(s.tx)
        : phrase('chart.capacity', {
            total: number(total / unitScale, 1),
            unit,
            used: n == null || !total ? '—' : percentage((n / total) * 100, 0),
          });
  return {
    label,
    symbol,
    color,
    value,
    unit,
    extra,
    ratio: total && n != null ? Math.min(100, (n / total) * 100) : 0,
  };
}
export function metricCards(s) {
  const compact = state.mode === 'compact' && state.route === 'overview';
  const cards = ['cpu', 'ram', 'disk', 'net'].map((key) => {
    const { label, symbol, color, value, unit, extra, ratio } = describe(key, s);
    const net = key === 'net';
    const title = html`<span class="metricTitle">${icon(symbol, 19)}<span>${label}</span></span>`;
    if (compact)
      return html`<button data-action="inspect" data-id="${key}" style="--mc:var(${color})">
        ${title}<b>${value} ${unit}</b>
        ${!net ? html`<span class="track"><i style="width:${ratio}%"></i></span>` : ''}<small
          >${net ? phrase('chart.outbound', { speed: extra }) : extra}</small
        >
      </button>`;
    return html`<button
      class="metric ${state.route === 'monitor' && state.metric === key ? 'sel' : ''}"
      data-action="inspect"
      data-id="${key}"
      style="--mc:var(${color})"
    >
      ${title}<span class="metricValue"
        >${net ? html`<span style="color:var(--graph3)">${icon('down', 19)}</span>` : ''}${value}<span
          class="unit"
          >${unit}</span
        ></span
      >
      <small
        >${net ? html`<span style="color:var(--graph4)">${icon('up', 15)}</span>` : ''}${extra}</small
      >
      <svg
        class="spark"
        data-plot="${key}"
        aria-label="${label}"
        viewBox="0 0 360 70"
        preserveAspectRatio="none"
      ></svg>
    </button>`;
  });
  return html`<div class="${compact ? 'card summary' : 'metrics'}">${cards}</div>`;
}
let selected, pinned;
for (const event of ['server-changing', 'signed-out'])
  window.addEventListener(event, () => {
    pinned = selected = undefined;
  });
const chartScope = (key) => [state.node, state.route, state.id, state.tab, key].join('/');
on('chart-events', (key) => {
  const target = ['project-metrics', 'workload'].includes(state.route) ? state.id : 'host';
  const anchor = pinned?.scope === chartScope(key) ? pinned : selected;
  const instant = anchor?.scope === chartScope(key) ? anchor.ts : Math.floor(Date.now() / 1000);
  go('events', target, String(instant));
});
export function detailChart(key, points) {
  return html`<div class="history-plot">
      <svg
        data-detail="${key}"
        role="img"
        aria-label="${series[key][0]}"
        viewBox="0 0 900 260"
        preserveAspectRatio="none"
      ></svg
      >${!points.length ? html`<div class="empty-graph">${phrase('chart.initial')}</div>` : ''}
    </div>
    <div class="history-axis">
      ${points.length ? [points[0], points.at(-1)].map((p) => html`<span>${stamp(p.ts)}</span>`) : ''}
    </div>
    <small class="history-gap" hidden
      >${phrase('chart.gaps')}
      ${help(phrase('chart.gap_explain'), phrase('chart.gap_title'))}</small
    >
    ${
      state.accessVersion >= 5 && (!state.member || state.access?.role === 'owner')
        ? html`<div class="actions">
            ${button('chart-events', phrase('chart.events'), { id: key, symbol: 'events' })}
            <small data-cursor
              >${pinned?.scope === chartScope(key) ? stamp(pinned.ts) : selected?.scope === chartScope(key) ? stamp(selected.ts) : phrase('chart.time')}</small
            >
          </div>`
        : ''
    }`;
}
function pathFor(values, positions, width, height, min, max) {
  let d = '',
    prev = null;
  for (let i = 0; i < values.length; i++) {
    const v = values[i];
    if (!Number.isFinite(v)) {
      prev = null;
      continue;
    }
    const x = values.length === 1 ? width - 2 : positions[i] * width,
      dx = i ? (positions[i] - positions[i - 1]) * width : 0,
      y = height - ((v - min) / (max - min || 1)) * (height - 6) - 3;
    if (prev == null) d += `M${x.toFixed(1)} ${y.toFixed(1)}l0.1 0`;
    else
      d += `C${(x - 0.55 * dx).toFixed(1)} ${prev.toFixed(1)} ${(x - 0.45 * dx).toFixed(1)} ${y.toFixed(1)} ${x.toFixed(1)} ${y.toFixed(1)}`;
    prev = y;
  }
  return d;
}
export function draw(svg, samples, key, mini = false) {
  if (!svg || !series[key]) return;
  const { points, positions } = timeline(samples);
  const width = mini ? 360 : 900,
    height = mini ? 70 : 260;
  const lines = (key === 'net' ? ['rx', 'tx'] : [key]).map((k) => {
    const [label, , co, format] = series[k];
    return { label, format, color: 'var(' + co + ')', values: points.map((p) => p[k]) };
  });
  const all = lines.flatMap((l) => l.values).filter(Number.isFinite);
  const highest = all.length ? Math.max(...all) : 1,
    lowest = all.length ? Math.min(...all) : 0;
  const min =
    mini && ['ram', 'disk'].includes(key)
      ? Math.max(0, lowest - (highest - lowest) * 0.16 - highest * 0.001)
      : 0;
  const max = Math.max(min + 1, highest + (highest - min) * 0.12);
  const gaps = mini ? [] : points.flatMap((p, i) => (p.gap ? [i] : []));
  const note = svg.closest('.history-plot')?.parentElement.querySelector('.history-gap');
  if (note) note.hidden = !gaps.length;
  paint(
    svg,
    html`${gaps.map((i) => html`<rect class="history-pause" x="${width * positions[i - 1]}" width="${width * (positions[i + 1] - positions[i - 1])}" y="0" height="${height}" fill="var(--muted)" opacity=".09" />`)}
    ${!mini ? [0.25, 0.5, 0.75, 1].map((r) => html`<path d="M0 ${r * height}h${width}" stroke="var(--line)" stroke-dasharray="4 4" />`) : ''}
    ${lines.map(({ values, color }, i) => {
      const d = pathFor(values, positions, width, height, min, max);
      const gradient = `gradient-${key}-${mini ? 'mini' : 'chart'}-${i}`;
      return html`${
          values.length > 1 && values.every(Number.isFinite)
            ? html`<defs
                  ><linearGradient id="${gradient}" x1="0%" y1="0%" x2="0%" y2="100%"
                    ><stop stop-color="${color}" stop-opacity=".29" /><stop
                      offset="1"
                      stop-color="${color}"
                      stop-opacity=".015" /></linearGradient
                ></defs>
                <path d="${d} L${width} ${height} L0 ${height}Z" fill="url(#${gradient})" />`
            : ''
        }
        <path
          d="${d}"
          fill="none"
          stroke="${color}"
          stroke-width="${mini ? 1.8 : 2.2}"
          stroke-linecap="round"
          vector-effect="non-scaling-stroke"
        />`;
    })}`,
  );
  const liveCpu = !mini && key === 'cpu' && state.route === 'monitor';
  PlotProbe.attach(svg, {
    commit: liveCpu
      ? (i) => {
          const p = points[i],
            ts = p.gap ? Math.floor((p.from + p.to) / 2) : p.ts;
          pinned = { scope: chartScope(key), ts, point: p };
          const caption = svg
            .closest('.history-plot')
            ?.parentElement?.querySelector('[data-cursor]');
          if (caption) setText(caption, stamp(ts));
          svg.dispatchEvent(new CustomEvent('cpu-point', { bubbles: true, detail: p }));
        }
      : undefined,
    select: (i) => {
      const sample = points[i];
      const ts = sample.gap ? Math.floor((sample.from + sample.to) / 2) : sample.ts;
      selected = { scope: chartScope(key), ts };
      const caption = svg.closest('.history-plot')?.parentElement?.querySelector('[data-cursor]');
      if (caption) setText(caption, stamp(pinned?.scope === chartScope(key) ? pinned.ts : ts));
    },
    lines,
    mini,
    min,
    max,
    positions,
    stamp: (i) =>
      points[i].gap
        ? phrase('chart.no_measurements', {
            start: stamp(points[i].from, state.range > 3600),
            end: stamp(points[i].to, state.range > 3600),
          })
        : stamp(points[i].ts, state.range > 3600),
  });
}
export function restoreCpuPoint(points) {
  if (pinned?.scope !== chartScope('cpu')) return;
  const p = windowAt(points, pinned.ts, pinned.point, state.range);
  if (!p) {
    selected = pinned = undefined;
    const caption = document.querySelector('#detail [data-cursor]');
    if (caption) setText(caption, phrase('chart.time'));
  }
  return p;
}
export function renderCharts(points, root = document) {
  root
    .querySelectorAll('svg[data-plot]')
    .forEach((svg) => draw(svg, points, svg.dataset.plot, true));
  root.querySelectorAll('svg[data-detail]').forEach((svg) => draw(svg, points, svg.dataset.detail));
}
export function addPoint(points, p, signal, series = 'host') {
  const { range } = state;
  const previous = points.at(-1);
  appendSample(points, p, range);
  if (!signal || signal.aborted || !missingInterval(previous, points.at(-1))) return;
  const span = range <= 3600 ? Math.min(range, Math.max(60, p.ts - previous.ts + 60)) : range;
  call('history', { series, range: span }, signal)
    .then((history) => {
      if (signal.aborted) return;
      restoreSamples(points, previous.ts, p.ts, history, range);
    })
    .catch(() => {
      /* Keep the gap if no archived samples are available. */
    })
    .finally(() => {
      if (!signal.aborted) renderCharts(points);
    });
}
