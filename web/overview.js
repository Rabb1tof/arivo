import {
  $,
  html,
  paint,
  button,
  primary,
  heading,
  icon,
  iconButton,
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
import { serverActions } from './server-nav.js';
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
import { setText } from './language.js';
import { PlotProbe } from './plot.js';
import { cpuShares } from './history.js';
import { nodeName } from './targets.js';
import { eventList, securityStrip } from './audit.js';
import { timeline } from './timeline.js';
import { showScene, appearanceSettings } from './appearance.js';

import { projectTable, projectNumbers } from './projects.js';
const overviewTabs = () =>
  tabs(
    'Обзор сервера',
    [
      ['overview', 'Сводка'],
      ['monitor', 'Мониторинг'],
      ...(state.accessVersion >= 5 ? [['availability', 'Доступность']] : []),
      ['events', 'События'],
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
        <b>${h.name}</b>${status(true, 'В сети')}<small>${duration(s.uptime)} · ${h.os}</small>
      </div>
      ${rangePicker()}
    </div>`;
  if (state.mode === 'overview')
    return html`<div class="overviewTop">
      <div class="row wrap">
        <h2>${h.name}</h2>
        ${status(true, 'В сети')}<small>${duration(s.uptime)}</small>
      </div>
      ${rangePicker()}
    </div>`;
  return html`<section class="hero">
    <canvas id="scene" aria-hidden="true"></canvas>
    <button class="editScene" data-action="choose-image" aria-label="Выбрать панораму">
      ${icon('scenic')}
    </button>
    <div class="row">
      <span class="pill"><i class="dot"></i>В сети</span
      ><span class="uptime">Аптайм ${duration(s.uptime)}</span>
    </div>
    <h2>${h.name}</h2>
    <div class="details">
      <span>${h.os}</span><i></i><span>${h.cores} vCPU</span><i></i
      ><span>${bytes(h.total, 1)} RAM</span><i></i
      ><span>${h.capacity ? bytes(h.capacity, 1) : 'Нет данных о диске'}</span>
    </div>
  </section>`;
}
function hostDetails(s) {
  return html`<div class="split">
    ${facts([
      ['Средняя нагрузка за 1 / 5 / 15 мин', s.load.map((v) => number(v, 2)).join(' / ')],
      ['Ожидание CPU на гипервизоре', s.steal == null ? '—' : number(s.steal, 2) + '%'],
      ['Swap', bytes(s.swap) + ' из ' + bytes(s.swap_total)],
      ['Свободно на разделе /', s.host.capacity ? bytes(s.free) : 'Нет данных'],
    ])}
    ${facts([
      ['Чтение / запись', s.rd == null ? '—' : bytes(s.rd) + '/с · ' + bytes(s.wr) + '/с'],
      ['Ожидание I/O', s.iowait == null ? '—' : number(s.iowait, 2) + '%'],
      ['Давление I/O за 10 с', s.psi == null ? 'Нет данных' : number(s.psi, 2) + '%'],
      ['Интерфейс', s.host.interface || '—'],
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
  if (!s.ts) throw Error('Сборщик ещё не получил показатели сервера.');
  state.snapshot = s;
  addPoint(points, s);
  const eventButton = button('go', 'Все события', { id: 'events' });
  const view = html`${overviewTabs()} ${monitor ? '' : hero(s)}
    ${
      !monitor && state.serverTools
        ? serverActions(
            state.nodes.find((n) => n.id === state.node),
            true,
          )
        : ''
    }
    <section>
      ${monitor || state.mode === 'panorama' ? heading('Ресурсы', rangePicker()) : ''}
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
                    <small
                      >Нажмите на график или выберите точку стрелками и нажмите Enter. В отчёте
                      используются только измерения выбранного интервала.</small
                    >
                    <div id="cpu-window" aria-live="polite"></div>
                    <div>${button('go', 'Нагрузка Arivo', { id: 'usage', symbol: 'monitor' })}</div>
                  </div>`
                : ''
            }
            ${state.metric === 'net' ? html`<div class="row mt"><span style="color:var(--graph3)">Входящий</span><span style="color:var(--graph4)">Исходящий</span></div>` : ''}
          </section>`
        : ''
    }
    ${monitor ? '' : securityStrip(accessSummary)}
    ${checks ? attention(projects, checks.items) : ''}
    <section id="home-projects">
      ${heading(monitor ? 'Сейчас · проекты' : 'Проекты', primary('go', 'Развернуть', 'plus', 'deploy'))}
      ${projectTable(projects)}
    </section>
    ${monitor ? card('Состояние системы', html`<div id="host-details">${hostDetails(s)}</div>`) : card('Последние события', eventList(events.slice(0, 4)), eventButton)} `;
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
    view: html`${card('Журнал событий', eventList(items), iconButton('retry', 'Обновить', 'rotate'))}`,
  };
}
export function appearance() {
  return {
    view: html`<div class="settings-single">
      ${card('Оформление', appearanceSettings(), '', 'Цвета и вид обзора запоминаются в этом браузере. Для каждого сервера можно выбрать свой фон.')}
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
          Нет измерений · ${stamp(p.from || p.ts)} — ${stamp(p.to || p.ts)} · ${zone}. Причину
          нагрузки установить нельзя.
        </p>`,
      );
      return;
    }
    const modern = state.snapshot?.logical_cpus > 0;
    if (p.unknownDuration || (!modern && p.step < 60)) {
      paint(
        box,
        html`<p>
          ${stamp(p.ts)} · ${zone} · ${number(p.cpu, 2)}% сервера. Длительность замера неизвестна.
          Обновите агент для сравнения с историей служб.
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
        >Среднее за ${number(duration, 2)} с · ${number(p.cpu, 2)}% сервера ·
        ${sample ? 'замер' : 'среднее с учётом длительности измерений'}</span
      >`;
    paint(box, html`<div class="col tight">${text}<small>Сверяем историю служб…</small></div>`);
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
        ${data?.seconds > 0 ? html`<small>Охват · ${number(data.seconds, 2)} с · ${data.cores} vCPU · ${sample ? 'измерений' : 'интервалов'} · ${data.samples}</small>` : ''}
        ${
          values.length
            ? html`<div>Сопоставимая история служб · ${data.recorded}</div>
                ${facts(values.map((row) => [row.id, row.host == null ? '—' : number(row.host, 2) + '% сервера']))}`
            : html`<span
                >${changed ? 'Измерение обновилось. Выберите точку заново.' : allowed ? 'Нет сопоставимой истории служб.' : 'Историю потребителей может открыть владелец.'}
                Текущие показания не объясняют прошлый пик.</span
              >`
        }
        <small
          >${data?.partial ? 'Неполная выборка. ' : ''}В показателях учтены только службы с историей
          за этот интервал. Доли не включают общую строку проекта. Включить историю на будущее можно
          в настройках сервиса.</small
        >
        <div>${button('go', 'Открыть сервисы', { id: 'services' })}</div>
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
  const percent = (v) => (Number.isFinite(v) ? number(v, 3) + '%' : '—');
  const memory = (v) => (v == null ? '—' : bytes(v, 2));
  const cost = Number.isFinite(cpu) && elapsed > 0 ? (cpu * elapsed) / 100 : null;
  const shares = cpuShares(cost, elapsed, s.logical_cpus);
  return html`<div class="col">
    ${facts([
      ['Сервер', nodeName(node)],
      [
        'Замер',
        elapsed > 0
          ? stamp(s.sampled || s.ts) + ' · ' + number(elapsed, 2) + ' с'
          : 'Период неизвестен',
      ],
      [
        local ? 'Процесс панели · доля одного ядра' : 'Процесс агента · доля одного ядра',
        percent(cpu),
      ],
      ['Доля сервера', percent(shares?.host)],
      [
        'Лимит CPU процесса при запуске',
        s.cpu_limit ? number(s.cpu_limit, 2) + ' ядра' : 'Ограничение не обнаружено или неизвестно',
      ],
      ['Текущая память RSS процесса', memory(s.rss)],
      ['Пиковая память процесса', memory(s.peak)],
      ['Исполнитель за тот же интервал', 'Нет данных'],
    ])}
    <details>
      <summary>Как считается</summary>
      <p>
        ${local ? 'Панель измеряется один раз. Отдельный агент на другом узле сюда не входит.' : 'Показан только процесс агента выбранного сервера. Панель измеряется на своём узле.'}
        Короткоживущий исполнитель, Docker и другие службы не включены в счётчик процесса.
      </p>
      ${shares ? html`<p>${number(cost, 4)} CPU·с / (${s.logical_cpus} vCPU × ${number(elapsed, 2)} с) = ${percent(shares.host)}. Доля рассчитана по всем логическим процессорам сервера, возможная квота процесса показана отдельно.</p>` : ''}
      <p>
        Пример без квот. За 60 с на четырёх vCPU доступно 240 CPU·с. Затраты 2 CPU·с дают 0,83%
        сервера или 3,33% одного ядра. Затраты 60 CPU·с дают 25% сервера.
      </p>
    </details>
  </div>`;
}
export async function usage(signal) {
  const info = await call('usage', {}, signal);
  return {
    view: html`<div class="split">
      ${card('Arivo ' + info.version, html`<div id="overhead">${overhead(info)}</div>`, iconButton('retry', 'Обновить', 'rotate'), 'Данные одного процесса на выбранном сервере. Память других служб в показания не входит.')}
      ${card(
        'Хранилище и подключения',
        facts([
          ['SQLite', bytes(info.db)],
          ['Журнал WAL', bytes(info.wal)],
          ['Файловые дескрипторы', info.fd],
          ['Активные подписки на момент открытия', info.subscribers],
          ['Исполнитель команд', info.broker ? 'Настроен' : 'Отключён'],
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
