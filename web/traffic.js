import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  on,
  onChange,
  button,
  icon,
  iconButton,
  primary,
  heading,
  card,
  badge,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  bytes,
  number,
  stamp,
  status,
  facts,
  help,
  segmented,
} from './components.js';
import { state, panel, call, mutate, refresh, go } from './client.js';
import { PlotProbe } from './plot.js';

const periods = [
  ['hour', '1 ч'],
  ['day', '24 ч'],
  ['week', '7 д'],
  ['month', 'Месяц'],
];
function coverage(ratio) {
  if (ratio == null) return 'Расчёт по календарному времени';
  const percent = Math.floor(ratio * 1000) / 10;
  return (
    'Время наблюдения · ' + (percent === 0 && ratio > 0 ? '<0,1' : number(percent)) + '% периода'
  );
}
function trafficPlot(points, span) {
  const svg = $('#traffic-bars');
  if (!svg || !points.length) return;
  const lines = ['rx', 'tx'].map((k, i) => ({
    label: i ? 'Исходящий' : 'Входящий',
    color: i ? 'var(--graph4)' : 'var(--graph3)',
    values: points.map((p) => p[k] / 125000 / p.seconds),
    format: (v) => number(v, 3) + ' Мбит/с',
  }));
  const max = Math.max(0.001, ...lines.flatMap((l) => l.values)) * 1.12;
  const n = points.length;
  const w = 900 / n;
  paint(
    svg,
    html`${[0.25, 0.5, 0.75, 1].map((r) => html`<path d="M0 ${r * 220}h900" stroke="var(--line)" stroke-dasharray="4 4" />`)}
    ${lines.map((l, i) =>
      l.values.map((v, j) => {
        const h = (220 * v) / max;
        return html`<rect
          fill="${l.color}"
          x="${w * (j + 0.16 + i * 0.36)}"
          y="${220 - h}"
          width="${w * 0.32}"
          height="${Math.max(h, v ? 1 : 0)}"
          rx="3"
        />`;
      }),
    )}`,
  );
  PlotProbe.attach(svg, {
    lines,
    max,
    bars: true,
    stamp: (i) => {
      const a = points[i].ts,
        b = Math.min(a + span, Math.floor(Date.now() / 1000));
      return (
        stamp(a, true) + ' — ' + stamp(b, span >= 86400) + ' · ' + coverage(points[i].coverage)
      );
    },
  });
}
export async function traffic(signal) {
  const period = periods.some(([k]) => k === state.tab) ? state.tab : 'day';
  const [r, services, channels] = await Promise.all([
    call('traffic', { iface: state.id, period }, signal),
    call('services', {}, signal),
    panel('channels', { node: state.node }, signal),
  ]);
  const sum = (k) => r.points.reduce((n, p) => n + p[k], 0);
  const used = (r.month_rx + r.month_tx) / 1e9;
  const cap = channels.rules.traffic_gb;
  const rows = services.items.filter((s) => s.monitor);
  return {
    view: html`<section class="card pad col">
        <div class="spread wrap">
          <div class="row">
            <h2>Внешний трафик</h2>
            ${help('Суммы с момента запуска Arivo на основе счётчиков интерфейса. Границы суток по UTC. Входящий и исходящий трафик учитываются вместе.')}
          </div>
          ${segmented('Период', 'traffic-period', periods, period)}
        </div>
        <div class="actions">
          ${r.interfaces.map((n) => button('iface', n, { id: n, kind: n === r.iface ? 'selected' : '' }))}
        </div>
        <div class="readings">
          <div>Всего<b>${bytes(sum('rx') + sum('tx'))}</b></div>
          <div><span style="color:var(--graph3)">Входящий</span><b>${bytes(sum('rx'))}</b></div>
          <div><span style="color:var(--graph4)">Исходящий</span><b>${bytes(sum('tx'))}</b></div>
          <div>
            Средняя скорость<b
              >${r.points.length ? number(r.speed / 125000, 3) + ' Мбит/с' : '—'}</b
            >
          </div>
        </div>
        ${r.points.length ? html`<small class="subtle">${coverage(r.coverage)}</small>` : ''}
        ${heading('Средняя скорость по интервалам', iconButton('retry', 'Обновить', 'rotate'))}
        ${
          r.points.length
            ? html`<div class="history-plot">
                  <svg
                    id="traffic-bars"
                    role="img"
                    aria-label="Передано и получено"
                    viewBox="0 0 900 220"
                    preserveAspectRatio="none"
                  ></svg>
                </div>
                <div class="history-axis">
                  <span>${stamp(r.points[0].ts)}</span><span>${stamp(r.points.at(-1).ts)}</span>
                </div>`
            : empty('Первый итог появится после записи метрик.')
        }
        <div class="spread wrap">
          <span>С начала месяца</span><b>${number(used, 3)} ${cap ? 'из ' + cap : ''} ГБ</b>
        </div>
        ${cap ? html`<div class="spaceBar"><i style="width:${Math.min(100, (used * 100) / cap)}%"></i></div>` : ''}
      </section>
      <section>
        ${heading('По приложениям', button('go', 'Оповещения', { id: 'alerts', symbol: 'alerts' }), 'Показываем трафик приложений только при наличии отдельных сетевых счётчиков. Внутренние подключения могут учитываться несколько раз.')}
        <div class="card flowtable">
          <div class="flowrow flowhead">
            <span>Источник</span><span>Входящий</span><span>Исходящий</span>
          </div>
          ${
            rows.length
              ? rows.map(
                  (s) =>
                    html`<button class="flowrow" data-action="service-view" data-id="${s.id}">
                      <span class="row"
                        >${badge(s.kind === 'docker' ? 'layers' : 'terminal')}<span class="grow">
                          <b class="trunc">${s.name}</b
                          ><small class="trunc"
                            >${r.by_app[s.id] ? 'По процессам' : 'Нет отдельного счётчика'}</small
                          ></span
                        ></span
                      ><span>${bytes(r.by_app[s.id]?.rx)}</span
                      ><span>${bytes(r.by_app[s.id]?.tx)}</span>
                    </button>`,
                )
              : empty(
                  'Выберите сервисы для наблюдения.',
                  button('go', 'К сервисам', { id: 'services' }),
                )
          }
        </div>
      </section>
      <div class="spread wrap">
        <h3>Входящие обращения и входы</h3>
        ${button('go', 'Безопасность', { id: 'security', symbol: 'security' })}
      </div>`,
    mount() {
      trafficPlot(r.points, r.window);
    },
  };
}
on('traffic-period', (id) => go('traffic', state.id || state.snapshot.host.interface, id));
on('iface', (id) => go('traffic', id, state.tab || 'day'));
