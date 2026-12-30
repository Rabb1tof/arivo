import { setText, joinText } from './language.js';
import { instanceState } from './instance-state.js';
import { composeLinks, linkedCards } from './compose-link.js';
import { firstStep, installedDetails } from './first-step.js';
import { clientButton, refreshClientNode } from './client-access.js';
import { shortReference, reference } from './components.js';
import { bindingLabel } from './container-ports.js';
import { personalButton } from './personal.js';
import { dependencies } from './evidence.js';
import { checkProject } from './deploy-tools.js';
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
import { stopMessage } from './infrastructure.js';
import { nodeName, unavailable } from './targets.js';
import { accessIssue, accessNote, accessHelp } from './server-access.js';
import { projectJournal, logStorage } from './logs.js';
import { addresses, publication, serviceLink } from './publication.js';
import { serverProxy } from './proxy.js';
import { protection, readProtection } from './launch-impact.js';
import { deploying, pending, currentTask, taskBadge, submitTask } from './deployments.js';
import { pendingRemovals, removeButton } from './instance-removal.js';
import { checkPublication } from './firewall.js';
import { detailChart, draw, addPoint, rangePicker } from './charts.js';

export const methods = {
  docker: 'Docker',
  compose: 'Docker Compose',
  systemd: 'Без Docker · systemd',
};
const symbols = { docker: 'projects', compose: 'layers', systemd: 'terminal' };
const selectedVersion = (p) =>
  p.runtime?.recovery === 'replace' ? 'Версия не подтверждена' : p.version;
const route = (p) =>
  addresses(p)[0] ||
  (p.direct && p.local_port && !p.publish
    ? 'localhost:' + p.local_port + ' · на сервере'
    : p.port
      ? 'Без внешнего адреса'
      : 'Без HTTP-порта');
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
          ${badge(symbols[t.method] || 'projects')}<b class="grow break">${t.target}</b
          >${taskBadge(t)}
        </button>`,
    )}`;
}
export function projectTable(items) {
  items = [...items].sort(
    (a, b) => Number(instanceState(b) === 'running') - Number(instanceState(a) === 'running'),
  );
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
            <th class="tablet-hide app-address">Адрес</th>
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
                      ><small class="trunc" title="${selectedVersion(p)}"
                        >${shortReference(selectedVersion(p))} · ${p.instance}</small
                      ></span
                    >
                  </button>
                </td>
                <td class="statcol">${instanceStatus(p)}</td>
                <td class="sm-hide soft">${methods[p.method]}</td>
                <td class="desktop" data-usage="cpu">—</td>
                <td class="desktop" data-usage="ram">—</td>
                <td class="tablet-hide soft" title="${route(p)}">
                  <div class="row">
                    <span class="trunc">${addresses(p)[0]?.replace(/^https?:\/\//, '') || '—'}</span
                    >${serviceLink(p, true)}
                  </div>
                </td>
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
    setText(
      row.querySelector('[data-usage=cpu]'),
      u.cpu == null ? '—' : joinText(number(u.cpu, 2), '%'),
    );
    setText(row.querySelector('[data-usage=ram]'), bytes(u.ram));
  }
}
function instanceStatus(p) {
  const task = deploying(p.id);
  if (task) return taskBadge(task);
  const current = instanceState(p);
  if (current === 'unknown') return html`<span class="tag">Нет данных</span>`;
  if (current === 'recovery')
    return html`<span class="tag"
      >${p.runtime.recovery === 'stop' ? 'Остановка не подтверждена' : p.runtime.recovery === 'start' ? 'Запуск прерван' : p.runtime.recovery === 'replace' ? 'Смена релиза прервана' : 'Проверьте публикацию'}</span
    >`;
  return status(current === 'running');
}
function instanceRow(p, last) {
  return html`<div class="deployment">
    <button class="dName" data-action="project" data-id="${p.id}">
      <span class="row"
        >${icon('branch', 16)}<b class="break">${p.instance}</b
        >${p.branch ? html`<span class="tag">${p.branch}</span>` : ''}</span
      >
      <small class="break">${route(p)}</small>
    </button>
    <div>
      ${instanceStatus(p)}<small class="break" title="${selectedVersion(p)}"
        >${methods[p.method]} · ${shortReference(selectedVersion(p))}</small
      >
    </div>
    <div class="actions">
      ${serviceLink(p)}${button('project-logs', 'Логи', { id: p.id, symbol: 'list' })}${iconButton('edit-project', 'Настройки', 'settings', p.id)}${instanceState(p) === 'recovery' ? '' : removeButton(p.id, { compact: true, last })}${iconButton('project', 'Открыть инстанс', 'more', p.id, 'ghost')}
    </div>
  </div>`;
}
export async function projects(signal) {
  const [items, links] = await Promise.all([call('projects', {}, signal), composeLinks(signal)]);
  const interrupted = await pendingRemovals(signal);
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
      ${list.map((p) => instanceRow(p, list.length === 1))}
    </section>`;
  });
  return {
    view: html`${heading('Запущено ' + items.filter((i) => instanceState(i) === 'running').length + ' из ' + items.length, html`<div class="actions">${button('go', 'Шаблоны', { id: 'templates', symbol: 'overview' })}${primary('go', 'Развернуть', 'plus', 'deploy')}</div>`)}
      <div class="col">
        ${interrupted}${newDeployments(items)}${linkedCards(links)}${items.length || links?.length || pending().length || interrupted ? blocks : empty('Создайте первый проект из Git, готового образа или файла.')}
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
        >${instanceStatus(p)}
      </div>
      <div class="actions">
        ${state.accessVersion >= 7 && tab === 'project' && p.template && p.domains?.length && (!state.member || state.access?.role === 'owner') ? '' : serviceLink(p)}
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
  if (state.accessVersion >= 5) return go('events', id);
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

function control(p, last) {
  const reason = accessIssue('app-deploy');
  if (reason)
    return html`<div class="col">
      ${accessNote(reason)}${reason.kind === 'policy' && (p.repo || p.method !== 'systemd') ? html`<div>${button('check-project', 'Проверить обновления', { id: p.id, symbol: 'rotate' })}</div>` : ''}
    </div>`;
  const task = deploying(p.id);
  if (task)
    return html`<small
      >${task.operation === 'deploy' ? 'Обновляем инстанс. До проверки новой версии доступна предыдущая конфигурация.' : 'После завершения задания состояние обновится автоматически.'}</small
    >`;
  const id = p.id,
    current = instanceState(p),
    run = current === 'running';
  if (current === 'unknown' || current === 'recovery') {
    const node = state.nodes.find((s) => s.id === state.node);
    const version = /^v?(\d+)\.(\d+)\./.exec(node?.version || '');
    const supported = node?.local || (version && (+version[1] > 0 || +version[2] >= 18));
    const message =
      current === 'unknown'
        ? 'Сервер не подтвердил состояние приложения. Проверьте подключение к Docker или systemd и обновите данные.'
        : p.runtime.recovery === 'stop'
          ? 'Публикация снята, остановка не подтверждена. Сверьте инстанс, чтобы вернуть адреса работающему приложению, или повторите остановку.'
          : p.runtime.recovery === 'start'
            ? 'Первый запуск прерван. Часть контейнеров может работать. Сверьте инстанс или остановите оставшиеся контейнеры. Данные сохранятся.'
            : p.runtime.recovery === 'replace'
              ? 'Смена релиза прервана. Сверьте инстанс, чтобы проверить запущенный образ и вернуть адреса. Если образ не подтвердится, остановите контейнеры этого релиза и проверьте журнал.'
              : 'Публикация не подтверждена. Сверьте инстанс или остановите приложение.';
    return html`<div class="col" role="status">
      <small>${message}</small>
      ${current === 'recovery' && !supported ? html`<small>Для сверки обновите агент на этом сервере до версии 0.18 или новее.</small>` : ''}
      <div class="actions">
        ${
          current === 'unknown' || !supported
            ? button('reload-project', 'Проверить снова', { symbol: 'rotate' })
            : button('reconcile', 'Сверить инстанс', { id, symbol: 'rotate', kind: 'primary' })
        }
        ${button('stop', 'Остановить', { id, symbol: 'pause', kind: 'danger' })}
      </div>
    </div>`;
  }
  return html`<div class="actions">
    ${
      p.template && p.template !== 'plainstats' && state.accessVersion >= 3
        ? primary('recipe-review', 'Обновить', 'rotate', id)
        : html`
            ${p.repo || p.method !== 'systemd' ? primary('check-project', 'Проверить обновления', 'rotate', id) : ''}
            ${p.repo && !p.template ? button('update-git', 'Обновить из Git', { symbol: 'cloud', id }) : button('redeploy', 'Обновить', { id, symbol: 'cloud', kind: p.method === 'systemd' ? 'primary' : '' })}
          `
    }
    ${run ? button('restart', 'Перезапустить', { id, symbol: 'rotate' }) : ''}
    ${button(run ? 'stop' : 'start', run ? 'Остановить' : 'Запустить', { id, symbol: run ? 'pause' : 'play', kind: run ? 'danger' : '' })}
    ${p.runtime.previous ? button('rollback', 'Откатить релиз', { id, symbol: 'events' }) : ''}
    ${removeButton(id, { last })}
  </div>`;
}
export async function project(signal) {
  const all = await call('projects', {}, signal);
  const p = all.find((p) => p.id === state.id);
  if (!p) {
    const job = currentTask(state.id);
    if (!job) throw Error('Инстанс не найден');
    if (job.operation === 'remove-instance' && job.state === 'done') {
      go('projects');
      return { view: '' };
    }
    return {
      view: card(
        job.target,
        html`<div class="col" id="deploy-placeholder">
          ${job.state === 'running' ? taskBadge(job) : html`<b class="bad">${job.operation === 'deploy' ? 'Не удалось развернуть' : 'Задание не выполнено'}</b>`}
          <p>
            ${job.state === 'running' ? (job.operation === 'deploy' ? 'Готовим первый релиз. Можно перейти в другой раздел.' : 'Можно перейти в другой раздел.') : job.message}
          </p>
          <small>${methods[job.method]} · ${stamp(job.started)}</small>
          <div class="actions">
            ${job.state === 'failed' && ['docker', 'compose'].includes(job.method) ? button('download-source', 'Скачать лог сборки', { id: 'build:' + job.target, symbol: 'download' }) : ''}${button('go', 'Все проекты', { id: 'projects' })}
          </div>
        </div>`,
      ),
    };
  }
  const top = header(p, all, state.route);
  if (state.route === 'dependencies') return dependencies(top, p, signal);
  if (state.route === 'project-logs') return projectJournal(p, top, signal);
  if (state.route === 'branches') return branches(p, all, top, signal);
  if (state.route === 'project-metrics') return metrics(p, top, signal);
  const [gateway, safety, details] = await Promise.all([
    serverProxy(signal),
    readProtection(p, state.node, signal),
    installedDetails(p, signal),
    refreshClientNode(p, signal),
  ]);
  const copies = accessIssue('app-backups');
  const logAccess = accessIssue('app-logs', { control: false });
  const publishing = accessIssue('app-deploy') || accessIssue('network');
  const recovering = instanceState(p) === 'recovery';
  const nextStep = firstStep(p, details, deploying(p.id));
  const actions = control(p, all.filter((v) => v.project === p.project).length === 1);
  return {
    view: html`${top} ${nextStep}
      ${recovering ? html`<section class="card pad">${actions}</section>` : ''}
      <div class="split setup">
        ${card(
          methods[p.method],
          html`${facts([
            ['Инстанс', p.instance],
            ['Версия', reference(selectedVersion(p))],
            [
              'Источник',
              p.template
                ? 'Шаблон · ' + p.template
                : p.repo || (p.inline_compose ? 'Загруженный Compose' : p.source),
            ],
            ...(p.template === 'gitea'
              ? [
                  [
                    'Git',
                    button('add-server-git', 'Подключить к Arivo', {
                      id: p.domains[0] ? 'https://' + p.domains[0] + '/' : '',
                    }),
                  ],
                ]
              : []),
            ['Ветка', p.branch || '—'],
            ...(p.method === 'compose' && state.accessVersion >= 3
              ? [
                  [
                    'Копии',
                    html`<div class="actions">
                      <span class="row g6"
                        >${button('backup-start', 'Создать копию', { id: p.id, disabled: !!copies })}
                        ${accessHelp(copies, 'Создать копию')}</span
                      >
                      ${button('backup-select-page', 'Резервные копии', { id: p.id })}
                    </div>`,
                  ],
                ]
              : []),
            [
              'Обновление',
              html`<div class="actions">
                ${stamp(p.runtime.changed)}${button('project-versions', 'Версии', { id: p.id })}${state.accessVersion >= 5 ? button('dependency-open', 'Зависимости', { id: p.id }) : ''}${state.serverTools ? button('map-instance', 'Связи', { id: p.id }) : ''}${button('incoming-project', 'Обращения', { id: p.id })}
              </div>`,
            ],
            [p.method === 'systemd' ? 'Порт приложения' : 'Порт контейнера', p.port || 'Не задан'],
            ...(p.ports || []).map((port) => ['Прямой порт', bindingLabel(port)]),
            ...(p.paths || []).map((r) => [r.prefix, r.service + ':' + r.port]),

            [
              'Лимиты CPU / ОЗУ',
              (p.cpu ? p.cpu + ' vCPU' : 'Без лимита') +
                ' · ' +
                (p.memory ? p.memory + ' МиБ' : 'Без лимита'),
            ],
            [
              'Переменные',
              html`<div class="instance-vars">
                ${p.variables.length ? html`<span>${p.variables.join(', ')}</span>` : p.template ? 'Нет параметров' : ''}${!p.template || p.variables.length ? button('edit-variables', p.variables.length ? 'Изменить' : 'Добавить', { id: p.id }) : ''}
              </div>`,
            ],
          ])}${recovering ? '' : actions}
          ${protection(p, safety)} ${html`<div data-deploy-tools id="instance-tools" hidden></div>`}
          ${state.nodes.length > 1 && !recovering && instanceState(p) !== 'unknown' && !unavailable(state.nodes.find((n) => n.id === state.node)) ? (['adguard-home', 'headscale'].includes(p.template) ? html`<small class="break">Для другого сервера выберите этот шаблон в каталоге и заново настройте адрес и сеть.</small>` : html`<div class="actions mt">${button('transfer', 'Перенести или скопировать', { id: p.id, symbol: 'server' })}</div>`) : ''}`,
          iconButton(p.repo ? 'redeploy' : 'edit-project', 'Настройки запуска', 'settings', p.id),
        )}
        <div class="col">
          ${card(
            'Доступ к приложению',
            html`<div class="col">
              ${!deploying(p.id) && !(nextStep && ['headscale', 'outline'].includes(p.template)) ? clientButton(p) : ''}
              ${publication(p, gateway?.engine === 'none' && gateway.managed !== false, !deploying(p.id) && !publishing && !unavailable(state.nodes.find((n) => n.id === state.node)))}
              ${accessNote(publishing)}
              ${
                state.accessVersion >= 5
                  ? html`<div class="actions">
                      ${button('diagnose', 'Проверить', { id: p.id, symbol: 'monitor', title: 'Проверить, почему не работает' })}
                      ${p.domains.length || p.publish || p.ports?.some((port) => port.public && port.protocol === 'tcp') ? button('probe-new', 'Добавить проверку', { id: p.id }) : ''}
                    </div>`
                  : ''
              }
            </div>`,
          )}
          ${card(
            'Журнал',
            html`<div class="actions">
                ${button('project-logs', 'Открыть логи', { id: p.id, symbol: 'list', disabled: !!logAccess })}${!logAccess && (p.method === 'systemd' || instanceState(p) === 'running') ? logStorage(p.runtime.targets || []) : ''}${button('release-history', 'История релизов', { id: p.id, symbol: 'events' })}${p.method === 'compose' || (p.method === 'docker' && p.repo) ? button('download-source', 'Лог сборки', { id: 'build:' + p.id, symbol: 'download', disabled: !!logAccess }) : ''}
              </div>
              ${accessNote(logAccess)}`,
            '',
            'Для Compose сначала выберите сервисы. Пауза останавливает живые потоки.',
          )}
          ${card('Инстансы', html`<div class="actions">${button('branches', 'Управление', { id: p.id, symbol: 'branch' })}${p.repo && !p.template ? button('auto-git', 'Автодеплой', { id: p.id, symbol: 'rotate' }) : ''}${button('fork', 'Создать инстанс', { symbol: 'plus', id: p.id })}${personalButton(p)}</div>`)}
          ${card('Нагрузка', html`<div id="project-load"></div>`, iconButton('project-metrics', 'Метрики', 'monitor', p.id))}
        </div>
      </div>`,
    mount() {
      checkProject(p);
    },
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
      addPoint(points, { ...s.services[target], ts: s.ts }, signal, target);
      if ($('#project-chart .samplePlot:hover, #project-chart .samplePlot:focus')) return;
      paint('#project-chart', detailChart(key, points));
      draw($('#project-chart svg'), points, key);
    },
  };
}
const ruleForms = new WeakMap();
const savedRules = new Map();
let ruleSession = 0;
window.addEventListener('signed-out', () => {
  savedRules.clear();
  ruleSession++;
});
function hookInfo(node, id, secret) {
  return html`<div class="domainExample">
    <div class="row">
      <small>URL для push</small
      >${help('В настройках репозитория добавьте webhook для событий push. Сервер Git должен иметь доступ к этому адресу.', 'Как подключить Git')}
    </div>
    <code class="break">${location.origin}/hooks/${encodeURIComponent(node)}/${id}</code>
    ${secret ? html`<small>Секрет показывается один раз</small><code class="break">${secret}</code>` : ''}
  </div>`;
}
function hookDetails(node, id) {
  return id ? html`${hookInfo(node, id)}${toggle('rotate', 'Выпустить новый секрет', false)}` : '';
}
async function branches(p, items, top, signal) {
  const node = state.node;
  const key = JSON.stringify([node, p.project]);
  const all = items.filter((i) => i.project === p.project);
  const { id, rule: r } = await call('git-rule', { project: p.project }, signal, node);
  const recent = savedRules.get(key);
  const git = all.filter((v) => v.repo);
  const target = p.repo ? p : git[0];
  const advanced = r.mode === 'all' || r.mode === 'selected';
  const create = advanced && r.max > 0;
  const instances = html`<section class="card pad">
    ${heading('Инстансы проекта', primary('fork', 'Создать инстанс', 'plus', p.id))}${all.map((item) => instanceRow(item, all.length === 1))}
  </section>`;
  const automation = target
    ? card(
        'Автодеплой из Git',
        form(
          'rule',
          html`
            <p data-rule-result role="status" ${recent ? '' : 'hidden'}>${recent || ''}</p>
            ${select(
              'mode',
              'Действие при push',
              [
                ['off', 'Выключено'],
                ['existing', 'Обновлять только выбранные инстансы'],
                ['selected', 'Правило проекта · выбранные ветки'],
                ['all', 'Правило проекта · все ветки'],
              ],
              r.mode,
              'rule-mode',
              'Выбранные инстансы обновляются при изменении своей ветки. Чтобы создавать новые инстансы, выберите правило проекта и включите создание для новых веток.',
            )}
            <div class="col" id="rule-fields" ${r.mode === 'off' ? 'hidden' : ''}>
              <small
                >При изменении команд, Dockerfile, томов или публикации проверьте настройки запуска
                перед обновлением.</small
              >
              ${git.some((i) => i.repo.startsWith('ssh://')) ? html`<small>Для собственного Git нужен SSH-адрес в событии push. Проверьте адрес хоста, порт и путь в настройках репозитория.</small>` : ''}
              <div id="branch-list" ${r.mode === 'selected' ? '' : 'hidden'}>
                ${field('refs', 'Ветки через запятую', r.branches.join(', '))}
              </div>
              <div class="col">
                <h3>Обновлять при push</h3>
                ${git.map((i) =>
                  toggle(
                    'watch-' + i.instance,
                    i.instance + ' · ' + i.branch + (i.id === p.id ? ' · текущий' : ''),
                    r.mode === 'off' && !r.watch.length
                      ? i.id === target.id
                      : r.watch.includes(i.instance),
                  ),
                )}
              </div>
              <div class="col" id="rule-advanced" ${advanced ? '' : 'hidden'}>
                ${git.some((i) => i.automatic) ? html`<small>Правило проекта также обновляет ранее созданные автоматически инстансы подходящих веток.</small>` : ''}
                ${toggle('create', 'Создавать инстансы для новых веток', create, 'rule-create')}
                <fieldset class="grid2" id="creation-fields" ${create ? '' : 'hidden disabled'}>
                  ${field('max', 'Лимит новых инстансов', r.max || 1, { min: 1, max: 20, type: 'number' })}
                  ${field('pattern', 'Шаблон адреса', r.pattern, { placeholder: '{project}-{instance}.example.org' })}
                </fieldset>
              </div>
              <div data-hook-details>${hookDetails(node, id)}</div>
            </div>
          `,
          'Сохранить правило',
          p.project,
        ),
        '',
        'Правило общее для проекта на этом сервере. После сохранения появятся адрес и секрет для настройки webhook в Git. Остановленные инстансы остаются выключенными.',
      )
    : '';
  return {
    view: html`${top}${state.tab === 'git' ? [automation, instances] : [instances, automation]}`,
    mount() {
      const form = $('#view [data-form=rule]');
      if (form) ruleForms.set(form, { node, signal, key, session: ruleSession });
    },
  };
}
onChange('rule-mode', (v, el) => {
  $('#rule-fields').hidden = v === 'off';
  $('#branch-list').hidden = v !== 'selected';
  $('#rule-advanced').hidden = v === 'existing' || v === 'off';
  if (v === 'off' || v === 'existing') {
    el.form.elements.create.checked = false;
    $('#creation-fields').hidden = $('#creation-fields').disabled = true;
  }
});
onChange('rule-create', (_, el) => {
  $('#creation-fields').hidden = $('#creation-fields').disabled = !el.checked;
});
onForm('rule', async (data, f, project) => {
  const context = ruleForms.get(f);
  if (!context || context.signal.aborted || context.node !== state.node) return;
  const { node, signal, session, key } = context;
  const server = nodeName(state.nodes.find((s) => s.id === node) || { id: node });
  const create = !!data.create && ['selected', 'all'].includes(data.mode);
  const rule = {
    mode: data.mode,
    max: create ? Number(data.max) : 0,
    branches:
      data.mode === 'selected'
        ? data.refs
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean)
        : [],
    pattern: create ? data.pattern.trim() : '',
    watch:
      data.mode === 'off'
        ? []
        : Object.keys(data)
            .filter((x) => x.startsWith('watch-'))
            .map((k) => k.slice(6)),
  };
  if (rule.mode === 'existing' && !rule.watch.length) throw Error('Выберите хотя бы один инстанс.');
  if (create && !rule.max) throw Error('Укажите лимит новых инстансов от 1 до 20.');
  const r = await mutate('save-rule', { project, rule, rotate: !!data.rotate }, node);
  if (session !== ruleSession) return;
  const current = !signal.aborted && f.isConnected && state.node === node;
  const missed = r.secret && (!current || $('#modal').open);
  const message =
    'Правило Git сохранено · ' +
    server +
    ' · ' +
    project +
    (missed
      ? '. Секрет показывается только один раз. Чтобы получить другой, выберите «Выпустить новый секрет», сохраните правило и обновите webhook в Git.'
      : '');
  if (!current || missed) {
    savedRules.set(key, message);
    toast('Правило Git сохранено · ' + server + ' · ' + project);
  } else savedRules.delete(key);
  if (!current) return;
  paint(f.querySelector('[data-hook-details]'), hookDetails(node, r.id));
  const status = f.querySelector('[data-rule-result]');
  status.hidden = !missed;
  status.textContent = missed ? message : '';
  if (missed) return;
  if (r.secret) dialog('Настройка Git · ' + server, hookInfo(node, r.id, r.secret));
  else toast('Правило сохранено');
});
onChange('switch-instance', (id) => go(state.route === 'fork' ? 'project' : state.route, id));
onChange('metric-target', (id) => go('project-metrics', state.id, id));
on('app-metric', (id) => {
  state.metric = id;
  refresh();
});
for (const k of ['project', 'project-logs', 'project-metrics', 'branches', 'fork', 'edit-project'])
  on(k, (id) => go(k, id));
on('reload-project', () => refresh());
on('redeploy', (id) => go('edit-project', id));
on('edit-variables', (id) => go('edit-project', id, 'variables'));
on('auto-git', (id) => go('branches', id, 'git'));
for (const [action, label, warning] of [
  ['restart', 'Перезапустить', 'Текущие подключения могут прерваться.'],
  ['stop', 'Остановить', 'Приложение станет недоступно. Данные и настройки сохранятся.'],
  [
    'rollback',
    'Откатить',
    'Будет запущена предыдущая версия. Текущие домены и публикация по IP сохранятся. Откат не отменяет изменения базы данных и томов.',
  ],
  ['start', 'Запустить', 'Будет запущен последний сохранённый релиз.'],
  [
    'reconcile',
    'Сверить',
    'Arivo проверит владельца, релиз и готовность приложения. Если всё в порядке, сохранённые адреса снова станут доступны. Остановленный инстанс останется выключенным. При неполных данных публикация останется под запретом.',
  ],
])
  on(action, async (id, button) => {
    const node = state.node;
    const server = nodeName(state.nodes.find((n) => n.id === node) || { id: node });
    const message =
      action === 'stop' ? await stopMessage(warning, 'instance', id, button) : warning;
    if (!button.isConnected || state.node !== node) return;
    confirmAction(label + ' ' + id + ' · ' + server + '?', message, label, async () => {
      if (!button.isConnected || state.node !== node)
        throw Error('Сервер изменился. Откройте инстанс заново.');
      const hash = location.hash;
      close();
      const updated = await submitTask('lifecycle', { id, action }, { id }, node);
      if (state.node !== node || hash !== location.hash || $('#modal').open) return;
      if (
        action === 'start' ||
        action === 'rollback' ||
        (action === 'reconcile' && instanceState(updated) === 'running')
      )
        await checkPublication(updated, node);
    });
  });
