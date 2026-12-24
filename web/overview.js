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
import { state, call, auth, go, refresh } from './client.js';
import { metricCards, detailChart, renderCharts, series, addPoint, rangePicker } from './charts.js';
import { PlotProbe } from './plot.js';
import { showScene, appearanceSettings } from './appearance.js';

import { projectTable, projectNumbers } from './projects.js';
const overviewTabs = () =>
  tabs(
    'Обзор сервера',
    [
      ['overview', 'Сводка'],
      ['monitor', 'Мониторинг'],
      ['events', 'События'],
    ],
    state.route,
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
      ><span>${bytes(h.total, 1)} RAM</span><i></i><span>${bytes(h.capacity, 1)}</span>
    </div>
  </section>`;
}
export function eventList(items) {
  if (!items.length) return empty('Событий пока нет');
  return html`<div>
    ${items.map((item) => html`<div class="list-row"><span class="muted">${icon(item.kind === 'security' ? 'lock' : item.kind === 'error' ? 'alerts' : 'events', 17)}</span><span class="grow">${item.message}</span><small>${stamp(item.ts)}</small></div>`)}
  </div>`;
}
function hostDetails(s) {
  return html`<div class="split">
    ${facts([
      ['Средняя нагрузка за 1 / 5 / 15 мин', s.load.map((v) => number(v, 2)).join(' / ')],
      ['Ожидание CPU на гипервизоре', s.steal == null ? '—' : number(s.steal, 2) + '%'],
      ['Swap', bytes(s.swap) + ' из ' + bytes(s.swap_total)],
      ['Свободно на диске', bytes(s.free)],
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
  const monitor = state.route === 'monitor';
  const [s, points, events, projects] = await Promise.all([
    call('overview', {}, signal),
    call('history', { range: state.range }, signal),
    call('events', {}, signal),
    call('projects', {}, signal),
  ]);
  if (!s.ts) throw Error('Сборщик ещё не получил показатели сервера.');
  state.snapshot = s;
  addPoint(points, s);
  const eventButton = button('go', 'Все события', { id: 'events' });
  const view = html`${overviewTabs()} ${monitor ? '' : hero(s)}
    <section>
      ${monitor || state.mode === 'panorama' ? heading('Ресурсы', rangePicker()) : ''}
      <div id="metric-grid">${metricCards(s)}</div>
    </section>
    ${
      monitor
        ? html`<section class="card pad">
            ${heading(series[state.metric][0], html`<small id="sample-time">${stamp(s.ts)}</small>`)}
            <div id="detail">${detailChart(state.metric, points)}</div>
            ${state.metric === 'net' ? html`<div class="row mt"><span style="color:var(--graph3)">Входящий</span><span style="color:var(--graph4)">Исходящий</span></div>` : ''}
          </section>`
        : ''
    }
    <section id="home-projects">
      ${heading('Проекты', primary('go', 'Развернуть', 'plus', 'deploy'))} ${projectTable(projects)}
    </section>
    ${monitor ? card('Состояние системы', html`<div id="host-details">${hostDetails(s)}</div>`) : card('Последние события', eventList(events.slice(0, 4)), eventButton)} `;
  return {
    view,
    mount() {
      showScene();
      projectNumbers(projects, s);
      renderCharts(points);
    },
    update(next) {
      addPoint(points, next);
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
        $('#sample-time').textContent = stamp(next.ts);
      }
      renderCharts(points);
    },
  };
}
export async function activity(signal) {
  const items = await call('events', {}, signal);
  return {
    view: html`${overviewTabs()}${card('Журнал событий', eventList(items), iconButton('retry', 'Обновить', 'rotate'))}`,
  };
}
import { serverSettings } from './preferences.js';
export async function settings(signal) {
  const [access, options] = await Promise.all([auth('status'), serverSettings(signal)]);
  return {
    view: html`${heading('Общие настройки', html`<div class="actions">${button('go', 'Очистка диска', { id: 'cleanup', symbol: 'cleanup' })}${button('go', 'Обновления', { id: 'updates', symbol: 'rotate' })}${button('go', 'Нагрузка панели', { id: 'usage', symbol: 'monitor' })}</div>`)}
      <div class="split setup">
        ${card('Оформление', appearanceSettings(), '', 'Цвета и вид обзора запоминаются в этом браузере. Для каждого сервера можно выбрать свой фон.')}
        ${card(
          'Доступ',
          html`${facts([
              ['Владелец', state.owner],
              ['Адрес панели', location.origin],
              ['Ключ доступа', access.has_key ? 'Настроен' : 'Не добавлен'],
              ['Второй фактор', access.password ? 'Настроен' : 'Вход по ключу'],
            ])}
            <div class="actions">
              ${access.passkey ? button('add-key', 'Добавить ключ', { symbol: 'lock' }) : ''}${button('sign-out', 'Выйти на всех устройствах', { id: 'all' })}
            </div>`,
        )}
      </div>
      ${options} `,
  };
}
function overhead(s) {
  return facts([
    ['Текущая память RSS', bytes(s.rss, 2)],
    ['Пиковая память процесса', bytes(s.peak, 2)],
    ['Загрузка одного ядра', s.overhead == null ? '—' : number(s.overhead, 3) + '%'],
  ]);
}
export async function usage(signal) {
  const info = await call('usage', {}, signal);
  return {
    view: html`<div class="split">
      ${card('Arivo ' + info.version, html`<div id="overhead">${overhead(info)}</div>`, iconButton('retry', 'Обновить', 'rotate'), 'Измерения процесса панели. Программы, запущенные в отдельных процессах, учитываются отдельно.')}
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
      paint('#overhead', overhead(s));
    },
  };
}
