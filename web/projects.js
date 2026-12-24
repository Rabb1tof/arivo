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
  onForm,
  button,
  icon,
  iconButton,
  primary,
  heading,
  tabs,
  help,
  close,
  dialog,
  empty,
  status,
  badge,
  facts,
  bytes,
  number,
  stamp,
  card,
  confirmAction,
  toast,
} from './components.js';
import { state, call, mutate, go, refresh } from './client.js';
import { logView } from './logs.js';
import { deploying, pending, currentTask, taskBadge } from './deployments.js';
import { detailChart, draw, addPoint, rangePicker } from './charts.js';

export const methods = {
  docker: 'Docker',
  compose: 'Docker Compose',
  systemd: 'Без Docker · systemd',
};
const symbols = { docker: 'projects', compose: 'layers', systemd: 'terminal' };
const route = (p) => p.domains.join(', ') || p.runtime.endpoint || 'Без домена';
function usage(p, s) {
  const values = p.runtime.targets.map((id) => s?.services?.[id]).filter(Boolean);
  const sum = (k) =>
    values.length && values.every((v) => v[k] != null)
      ? values.reduce((n, v) => n + v[k], 0)
      : null;
  return { cpu: sum('cpu'), ram: sum('ram'), rd: sum('rd'), wr: sum('wr') };
}
function newDeployments(items) {
  return html`${pending()
    .filter((t) => !items.some((p) => p.id === t.target))
    .map(
      (t) =>
        html` <button class="card task-row" data-action="project" data-id="${t.target}">
          ${badge(symbols[t.method])}<b class="grow break">${t.target}</b>${taskBadge()}
        </button>`,
    )}`;
}
export function projectTable(items) {
  items = [...items].sort((a, b) => Number(b.runtime.running) - Number(a.runtime.running));
  if (!items.length && pending().length) return newDeployments(items);
  if (!items.length)
    return html`<div class="card">${empty('На этом сервере ещё нет проектов.')}</div>`;
  return html`${newDeployments(items)}
    <div class="table card">
      <table>
        <thead>
          <tr>
            <th style="width:27%">Проект</th>
            <th class="statcol">Статус</th>
            <th class="sm-hide">Тип запуска</th>
            <th class="desktop">CPU</th>
            <th class="desktop">ОЗУ</th>
            <th class="tablet-hide">Домен</th>
            <th style="width:58px" aria-label="Управление"></th>
          </tr>
        </thead>
        <tbody>
          ${items.map(
            (p) =>
              html`<tr data-action="project" data-id="${p.id}">
                <td>
                  <button class="projectlink">
                    ${badge(symbols[p.method])}<span class="grow"
                      ><b class="trunc">${p.project}</b
                      ><small class="trunc">${p.version} · ${p.instance}</small></span
                    >
                  </button>
                </td>
                <td class="statcol">
                  ${deploying(p.id) ? taskBadge() : status(p.runtime.running)}
                </td>
                <td class="sm-hide soft">${methods[p.method]}</td>
                <td class="desktop" data-usage="cpu">—</td>
                <td class="desktop" data-usage="ram">—</td>
                <td class="tablet-hide soft" title="${route(p)}">${p.domains[0] || '—'}</td>
                <td>${iconButton('project', 'Управление ' + p.project, 'more', p.id, 'ghost')}</td>
              </tr>`,
          )}
        </tbody>
      </table>
    </div>`;
}
export function projectNumbers(items, s) {
  const rows = document.querySelectorAll('tr[data-action=project]');
  const index = new Map(items.map((item) => [item.id, item]));
  for (const row of rows) {
    const current = index.get(row.dataset.id);
    if (!current) continue;
    const u = usage(current, s);
    row.querySelector('[data-usage=cpu]').textContent =
      u.cpu == null ? '—' : number(u.cpu, 2) + '%';
    row.querySelector('[data-usage=ram]').textContent = bytes(u.ram);
  }
}
function instanceRow(p) {
  return html`<div class="deployment">
    <button class="dName" data-action="project" data-id="${p.id}">
      <span class="row"
        >${icon('branch', 16)}<b class="break">${p.instance}</b
        >${p.branch ? html`<span class="tag">${p.branch}</span>` : ''}</span
      >
      <small class="break">${route(p)}</small>
    </button>
    <div>
      ${deploying(p.id) ? taskBadge() : status(p.runtime.running)}<small
        >${methods[p.method]} · ${p.version}</small
      >
    </div>
    <div class="actions">
      ${button('project-logs', 'Логи', { id: p.id, symbol: 'list' })}${iconButton('edit-project', 'Настройки', 'settings', p.id)}${iconButton('project', 'Открыть инстанс', 'more', p.id, 'ghost')}
    </div>
  </div>`;
}
export async function projects(signal) {
  const items = await call('projects', {}, signal);
  const names = [...new Set(items.map((i) => i.project))];
  const blocks = names.map((name) => {
    const list = items.filter((p) => p.project === name);
    const main = list.find((p) => p.instance === 'prod') || list[0];
    return html`<section class="card pad">
      <div class="spread wrap">
        <button class="row projectTitle" data-action="project" data-id="${main.id}">
          ${badge(symbols[main.method])}<b>${name}</b></button
        >${button('branches', 'Инстансы · ' + list.length, { id: main.id, symbol: 'branch' })}
      </div>
      ${list.map(instanceRow)}
    </section>`;
  });
  return {
    view: html`${heading('Запущено ' + items.filter((i) => i.runtime.running).length + ' из ' + items.length, primary('go', 'Развернуть', 'plus', 'deploy'))}
      <div class="col">
        ${newDeployments(items)}${items.length || pending().length ? blocks : empty('Создайте первый проект из Git, готового образа или файла.')}
      </div>`,
  };
}
export function header(p, all, tab) {
  const instances = all.filter((e) => e.project === p.project);
  return html`<section class="projectHeader">
    <div class="spread wrap">
      <div class="row wrap">
        <button class="row projectTitle" data-action="project" data-id="${p.id}">
          ${badge(symbols[p.method])}<b>${p.project}</b></button
        >${deploying(p.id) ? taskBadge() : status(p.runtime.running)}
      </div>
      <div class="actions">
        ${select(
          'instance',
          '',
          instances.map((v) => [v.id, v.instance + (v.branch ? ' · ' + v.branch : '')]),
          p.id,
          'switch-instance',
        )}${button('go', 'Все проекты', { id: 'projects', symbol: 'projects' })}
      </div>
    </div>
    <nav class="switchView projectTabs">
      ${[
        ['project', 'Сводка'],
        ['branches', 'Инстансы · ' + instances.length],
        ['project-logs', 'Все логи'],
        ['project-metrics', 'Метрики'],
        ['edit-project', 'Настройки'],
      ].map(
        ([key, title]) =>
          html`<button
            type="button"
            data-action="${key}"
            data-id="${p.id}"
            aria-pressed="${String(key === tab)}"
          >
            ${title}
          </button>`,
      )}
    </nav>
  </section>`;
}
on('release-history', async (id) => {
  const events = await call('events', { target: id });
  dialog(
    'История релизов и действий',
    events.length
      ? html`<div class="col" id="release-history">
          ${events.map(
            (event) =>
              html`<div class="list-row">
                ${badge(event.outcome === 'failed' ? 'alerts' : 'events', event.outcome === 'failed' ? 'gold' : 'blue')}
                <div class="grow break">
                  <b>${event.message}</b>
                  ${event.reason ? html`<small>${event.reason}</small>` : ''}
                  <small>${event.actor === 'git' ? 'Git' : 'Владелец'} · ${stamp(event.ts)}</small>
                </div>
                ${status(event.outcome === 'done', 'Готово', 'Ошибка')}
              </div>`,
          )}
        </div>`
      : empty('Операций пока нет.'),
  );
});

function control(p) {
  if (deploying(p.id))
    return html`<small
      >Обновляем инстанс. До проверки новой версии доступна предыдущая конфигурация.</small
    >`;
  const id = p.id,
    run = p.runtime.running;
  return html`<div class="actions">
    ${primary('redeploy', 'Обновить', 'cloud', id)}
    ${run ? button('restart', 'Перезапустить', { id, symbol: 'rotate' }) : ''}
    ${button(run ? 'stop' : 'start', run ? 'Остановить' : 'Запустить', { id, symbol: run ? 'pause' : 'play', kind: run ? 'danger' : '' })}
    ${p.runtime.previous ? button('rollback', 'Откатить релиз', { id, symbol: 'events' }) : ''}
    ${!run && p.instance !== 'prod' ? button('remove', 'Удалить инстанс', { id, kind: 'danger' }) : ''}
  </div>`;
}
export async function project(signal) {
  const all = await call('projects', {}, signal);
  const p = all.find((p) => p.id === state.id);
  if (!p) {
    const job = currentTask(state.id);
    if (!job) throw Error('Инстанс не найден');
    return {
      view: card(
        job.target,
        html`<div class="col" id="deploy-placeholder">
          ${job.state === 'running' ? taskBadge() : html`<b class="bad">Не удалось развернуть</b>`}
          <p>
            ${job.state === 'running' ? 'Готовим первый релиз. Можно перейти в другой раздел.' : job.message}
          </p>
          <small>${methods[job.method]} · ${stamp(job.started)}</small>
          <div>${button('go', 'Все проекты', { id: 'projects' })}</div>
        </div>`,
      ),
    };
  }
  const top = header(p, all, state.route);
  if (state.route === 'project-logs') return logView(p.project, p.runtime.targets, top);
  if (state.route === 'branches') return branches(p, all, top, signal);
  if (state.route === 'project-metrics') return metrics(p, top, signal);
  return {
    view: html`${top}
      <div class="split setup">
        ${card(
          methods[p.method],
          html`${facts([
            ['Инстанс', p.instance],
            ['Версия', p.version],
            ['Источник', p.repo || p.source],
            ['Ветка', p.branch || '—'],
            ['Обновление', stamp(p.runtime.changed)],
            ['Маршрут', p.runtime.endpoint || 'Без порта'],
            ...(p.paths || []).map((r) => [r.prefix, r.service + ':' + r.port]),
            ['Домены', p.domains.join(', ') || '—'],
            [
              'Лимиты CPU / ОЗУ',
              (p.cpu ? p.cpu + ' vCPU' : 'Без лимита') +
                ' · ' +
                (p.memory ? p.memory + ' МиБ' : 'Без лимита'),
            ],
            ['Переменные', p.variables.join(', ') || '—'],
          ])}${control(p)}`,
          iconButton('edit-project', 'Настройки запуска', 'settings', p.id),
        )}
        <div class="col">
          ${card('Журнал', html`<div class="actions">${button('project-logs', 'Открыть логи', { id: p.id, symbol: 'list' })}${button('release-history', 'История релизов', { id: p.id, symbol: 'events' })}</div>`, '', 'Чтение начинается при открытии и отключается при паузе или скрытии вкладки.')}
          ${card('Инстансы', html`<div class="actions">${button('branches', 'Управление', { id: p.id, symbol: 'branch' })}${primary('fork', 'Создать инстанс', 'plus', p.id)}</div>`)}
          ${card('Нагрузка', html`<div id="project-load"></div>`, iconButton('project-metrics', 'Метрики', 'monitor', p.id))}
        </div>
      </div>`,
    update(s) {
      const u = usage(p, s);
      paint(
        '#project-load',
        facts([
          ['CPU', u.cpu == null ? '—' : number(u.cpu, 2) + '%'],
          ['ОЗУ', bytes(u.ram)],
          ['Чтение', u.rd == null ? '—' : bytes(u.rd) + '/с'],
          ['Запись', u.wr == null ? '—' : bytes(u.wr) + '/с'],
        ]),
      );
    },
  };
}
async function metrics(p, top, signal) {
  const target = p.runtime.targets.includes(state.tab) ? state.tab : p.runtime.targets[0];
  const points = target
    ? await call('history', { series: target, range: state.range }, signal)
    : [];
  const key = ['cpu', 'ram', 'rd', 'wr'].includes(state.metric) ? state.metric : 'cpu';
  return {
    view: html`${top}
      <section class="card pad col">
        ${heading('Нагрузка инстанса', rangePicker())}
        <div class="spread wrap">
          ${tabs(
            'Показатель',
            [
              ['cpu', 'CPU'],
              ['ram', 'Память'],
              ['rd', 'Чтение'],
              ['wr', 'Запись'],
            ],
            key,
            'app-metric',
          )}
          ${select(
            'source',
            '',
            p.runtime.targets.map((t) => [t, t.split(':')[1]]),
            target,
            'metric-target',
          )}
        </div>
        <div id="project-chart">${detailChart(key, points)}</div>
      </section>`,
    mount() {
      draw($('#project-chart svg'), points, key);
    },
    update(s) {
      if (!s.services[target]) return;
      addPoint(points, { ...s.services[target], ts: s.ts });
      if ($('#project-chart .samplePlot:hover, #project-chart .samplePlot:focus')) return;
      paint('#project-chart', detailChart(key, points));
      draw($('#project-chart svg'), points, key);
    },
  };
}
function hookInfo(id, secret) {
  return html`<div class="domainExample">
    <small>Webhook для push</small
    ><code class="break">${location.origin}/hooks/${state.node}/${id}</code>
    ${secret ? html`<small>Секрет показывается один раз</small><code class="break">${secret}</code>` : ''}
  </div>`;
}
async function branches(p, items, top, signal) {
  const all = items.filter((i) => i.project === p.project);
  const { id, rule: r } = await call('git-rule', { project: p.project }, signal);
  return {
    view: html`${top}
      <section class="card pad">
        ${heading('Инстансы проекта', primary('fork', 'Создать инстанс', 'plus', p.id))}${all.map(instanceRow)}
      </section>
      ${
        all.some((v) => v.repo)
          ? card(
              'Автодеплой из Git',
              form(
                'rule',
                html`
                  ${select(
                    'mode',
                    'Действие при push',
                    [
                      ['off', 'Выключено'],
                      ['selected', 'Выбранные ветки'],
                      ['all', 'Все ветки'],
                    ],
                    r.mode,
                    'rule-mode',
                  )}
                  <div class="col" id="rule-fields" ${r.mode === 'off' ? 'hidden' : ''}>
                    <div id="branch-list" ${r.mode === 'selected' ? '' : 'hidden'}>
                      ${field('refs', 'Ветки через запятую', r.branches.join(', '))}
                    </div>
                    <h3>Обновлять эти инстансы</h3>
                    ${all.filter((v) => v.repo).map((i) => toggle('watch-' + i.instance, i.instance + ' · ' + i.branch, r.watch.includes(i.instance)))}
                    <div class="grid2">
                      ${field('max', 'Лимит новых инстансов', r.max, { min: 0, max: 20, type: 'number' })}${field('pattern', 'Шаблон адреса', r.pattern, { placeholder: '{project}-{instance}.example.org' })}
                    </div>
                    ${id ? html`${hookInfo(id)}${toggle('rotate', 'Выпустить новый секрет', false)}` : ''}
                  </div>
                `,
                'Сохранить правило',
                p.project,
              ),
              '',
              '0 запрещает создавать новые инстансы. Остановленные инстансы остаются выключенными.',
            )
          : ''
      }`,
  };
}
onChange('rule-mode', (v) => {
  $('#rule-fields').hidden = v === 'off';
  $('#branch-list').hidden = v !== 'selected';
});
onForm('rule', async (data, f, project) => {
  const rule = {
    mode: data.mode,
    max: Number(data.max),
    branches: data.refs
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean),
    pattern: data.pattern,
    watch: Object.keys(data)
      .filter((x) => x.startsWith('watch-'))
      .map((k) => k.slice(6)),
  };
  const r = await mutate('save-rule', { project, rule, rotate: !!data.rotate });
  if (r.secret) {
    dialog('Настройка Git', hookInfo(r.id, r.secret));
    $('#modal').addEventListener('close', refresh, { once: true });
  } else {
    toast('Правило сохранено');
    refresh();
  }
});
onChange('switch-instance', (id) => go(state.route === 'fork' ? 'project' : state.route, id));
onChange('metric-target', (id) => go('project-metrics', state.id, id));
on('app-metric', (id) => {
  state.metric = id;
  refresh();
});
for (const k of ['project', 'project-logs', 'project-metrics', 'branches', 'fork', 'edit-project'])
  on(k, (id) => go(k, id));
on('redeploy', (id) => go('edit-project', id));
for (const [action, label, warning] of [
  ['restart', 'Перезапустить', 'Текущие подключения могут прерваться.'],
  ['stop', 'Остановить', 'Приложение станет недоступно. Данные и настройки сохранятся.'],
  [
    'rollback',
    'Откатить',
    'Будет запущена предыдущая версия. Содержимое базы данных и томов сохранится.',
  ],
  [
    'remove',
    'Удалить',
    'Настройки остановленного инстанса и его маршруты будут удалены. Тома сохранятся.',
  ],
  ['start', 'Запустить', 'Будет запущен последний сохранённый релиз.'],
])
  on(action, (id) =>
    confirmAction(label + ' ' + id + '?', warning, label, async () => {
      await mutate('lifecycle', { id, action });
      toast('Операция выполнена');
      if (action === 'remove') go('projects');
      else refresh();
    }),
  );
