import { dateTime, searchKey } from './format.js';
import { $, on, html, paint, heading, button, icon, empty, dialog } from './components.js';
import { phrase } from './language.js';
import { state, call, stream, go, requestId } from './client.js';
import { downloadDialog } from './downloads.js';
import { dockerStorage } from './docker-logs.js';
import { allowed } from './member-access.js';
import { accessNode, accessIssue, accessNote } from './server-access.js';
import { pickerHeader, periodPicker, selectedJournal } from './project-journal.js';

export const canExport = (project = '') =>
  !state.member ||
  state.access?.role === 'owner' ||
  allowed('node.service-log-export', project, !project);

export function logStorage(sources, node = state.node) {
  if (node !== state.node || (state.member && state.access?.role !== 'owner')) return '';
  if (sources.some((id) => id.startsWith('systemd:'))) {
    if (state.nodes.find((n) => n.id === node)?.control === false) return '';
    return button('system-log-storage', 'Хранение логов', { symbol: 'disk' });
  }
  return dockerStorage(sources);
}

on('system-log-storage', () => {
  dialog(
    'Хранение логов службы',
    html`<div class="col">
      <div class="col tight">
        <b>Вывод в журнал systemd</b>
        <span
          >В «Настроить очистку» выберите «Системный журнал». Срок хранения общий для всех служб
          сервера, включая SSH. Удалить из него записи только одной программы нельзя.</span
        >
      </div>
      <div class="col tight">
        <b>Приложение пишет в файл</b>
        <span
          >Для старых логов в /var/log выберите «Журналы служб». Если у программы своя папка, в
          разделе «Папки приложений» укажите её путь, например /srv/shop/logs. Открытые файлы
          пропускаются.</span
        >
      </div>
      <small>Начните с отчёта. Переход к настройкам ничего не удаляет.</small>
      <div>
        ${button('go', 'Диски и очистка', { id: 'cleanup', symbol: 'disk', kind: 'primary' })}
      </div>
    </div>`,
  );
});

// Exact short-iso messages from PID 1 only. A failed operation, a worker's
// own output, extra diagnostic text and similar unit names remain visible.
const routineBroker =
  /^(?:[\w.-]+\s+)?systemd\[1\]: (?:(?:Starting|Started) arivo-broker@\d+(?:-\d+-\d+)?\.service - Arivo single operation(?: \(PID \d+\/UID \d+\))?(?:\.\.\.|…|\.)|arivo-broker@\d+(?:-\d+-\d+)?\.service: Deactivated successfully\.)\r?$/;

export function logView(
  name,
  sources,
  header = '',
  node = state.node,
  containers = {},
  project = '',
  at = 0,
  picker = null,
) {
  const journal = sources.length === 1 && sources[0] === 'server:journal';
  let paused = false,
    showRoutine = false,
    stops = [],
    rows = [],
    follow = true,
    renderTimer;
  const partial = new Map();
  const view = html`${header || heading(name, button('go', 'Все сервисы', { id: 'services', symbol: 'services' }))}
    <section class="card pad col logCard">
      ${
        picker
          ? pickerHeader(picker)
          : html`<small class="break"
              >${sources.length === 1 ? sources[0] : name} ·
              ${at ? phrase('log.event_window', { time: dateTime(at, { dateStyle: 'short', timeStyle: 'medium' }) }) : 'последние записи и новые строки'}
              · только чтение</small
            >`
      }
      <div class="spread wrap">
        <div class="row">
          <span id="live" class="good">Подключение…</span><small id="line-count"></small>
        </div>
        <div class="actions">
          ${!picker ? logStorage(sources, node) : ''}
          ${
            canExport(project)
              ? html`<button type="button" class="btn" id="save-logs">
                  ${icon('download', 16)} Скачать логи
                </button>`
              : ''
          }
          <button type="button" class="btn primary" id="pauseBtn">
            ${icon('pause', 16)} Пауза
          </button>
          <button type="button" class="btn" id="bottom">${icon('list', 16)} К последним</button>
        </div>
      </div>
      <div class="logFilters">
        <input
          type="search"
          id="log-search"
          placeholder="Поиск по логам"
          aria-label="Поиск по логам"
        />
        <select id="log-level" aria-label="Уровень">
          <option value="">Все уровни</option>
          <option>ERROR</option>
          <option>WARN</option>
          <option>INFO</option>
          <option>DEBUG</option>
        </select>
        ${
          picker
            ? periodPicker(picker)
            : html`<select id="log-source" aria-label="Источник">
                <option value="">Все источники</option>
                ${sources.map((s) => html`<option value="${s}">${s.split(':')[1]}</option>`)}
              </select>`
        }
      </div>
      ${
        journal
          ? html`<div class="spread wrap">
                <label class="row"
                  ><input
                    class="switch"
                    type="checkbox"
                    id="log-routine"
                    aria-controls="log-window"
                    aria-describedby="journal-filter-hint"
                  />
                  <span>Показать служебные · <span id="log-routine-count">0</span></span>
                </label>
                ${button('go', 'Диски и очистка', { id: 'cleanup', title: 'Обслуживание → Диски и очистка' })}
              </div>
              <small id="journal-filter-hint"
                >Скрыты штатные сообщения systemd о работе исполнителя Arivo. Поиск и скачивание
                включают их. Фильтр не меняет хранение журнала.</small
              >`
          : ''
      }
      <div
        class="console"
        id="log-window"
        role="log"
        tabindex="0"
        aria-label="${phrase('log.title')}"
        data-empty="${phrase('log.no_lines')}"
      ></div>
    </section>`;
  if (picker) return selectedJournal(view, picker, sources, node);
  function show() {
    renderTimer = null;
    const box = $('#log-window');
    if (!box) return;
    const q = searchKey($('#log-search').value),
      level = $('#log-level').value,
      source = $('#log-source').value;
    const matches = rows.filter(
      (r) =>
        (!source || r.source === source) &&
        (!level || level === r.level) &&
        (!q || searchKey(r.text).includes(q)),
    );
    const searching = !!q;
    if (journal) {
      const toggle = $('#log-routine');
      toggle.disabled = searching;
      toggle.checked = searching || showRoutine;
      $('#log-routine-count').textContent = String(matches.filter((r) => r.routine).length);
      $('#journal-filter-hint').textContent =
        (searching
          ? 'Поиск включает служебные строки. '
          : showRoutine
            ? 'Показаны служебные строки исполнителя Arivo. '
            : 'Скрыты штатные сообщения systemd о работе исполнителя Arivo. ') +
        'Фильтр не меняет хранение журнала и содержимое выгрузки.';
    }
    const shown =
      journal && !searching && !showRoutine ? matches.filter((r) => !r.routine) : matches;
    const last = shown.slice(-500);
    $('#line-count').textContent = last.length + ' / ' + rows.length;
    const previous = box.scrollTop;
    paint(
      box,
      html`${!last.length && matches.length && journal ? html`<small>Только служебные сообщения. Включите «Показать служебные» для просмотра.</small>` : ''}${last.map((r) => html`<div class="line"><time>${r.time}</time><b class="level${r.level}">${r.level}</b><span>${sources.length > 1 ? html`<em>${r.source.split(':')[1]}</em>` : ''}${r.text}</span></div>`)}`,
    );
    box.scrollTop = follow ? box.scrollHeight : previous;
  }
  function record(source, line) {
    const time = line.match(/^\d{4}-\d\d-\d\dT(\d\d:\d\d:\d\d)\S*\s*/);
    const level = line.match(/\b(error|fatal|warn(?:ing)?|debug|info)\b/i)?.[1].toUpperCase() || '';
    rows.push({
      source,
      routine: journal && !level && routineBroker.test(line.slice(time?.[0].length || 0)),
      time: time?.[1] || '',
      level: level === 'FATAL' ? 'ERROR' : level === 'WARNING' ? 'WARN' : level,
      text: line
        .slice(time?.[0].length || 0, 4096)
        .replace(/^(?:error|fatal|warn(?:ing)?|debug|info)\s+/i, ''),
    });
  }
  function setStatus(s, cls = 'good') {
    const el = $('#live');
    if (el) {
      el.textContent = s;
      el.className = cls;
    }
  }
  function stop() {
    stops.forEach((fn) => fn());
    stops = [];
    partial.clear();
    clearTimeout(renderTimer);
    renderTimer = null;
  }
  function start() {
    stop();
    if (paused || document.hidden) {
      setStatus('Пауза', 'gold');
      return;
    }
    const selected = $('#log-source').value;
    const targets = selected ? [selected] : sources;
    if (targets.length > 4) {
      setStatus('Выберите источник для просмотра', 'gold');
      return;
    }
    if (!targets.length) {
      setStatus('Нет доступных источников', 'gold');
      return;
    }
    setStatus('В эфире');
    rows = [];
    show();
    let remaining = targets.length;
    stops = targets.map((source, index) =>
      stream(
        'logs/' +
          encodeURIComponent(source) +
          (containers[source]
            ? '?container=' + encodeURIComponent(containers[source]) + (at ? '&at=' + at : '')
            : ''),
        (frame) => {
          if (frame.end) {
            // A short-lived worker can exit while the main service is still streaming.
            const last = partial.get(source);
            if (last) record(source, last);
            partial.delete(source);
            stops[index]?.();
            remaining--;
            if (remaining === 0) {
              setStatus(
                frame.error ||
                  (rows.length ? 'Поток остановлен' : 'Журнал пуст. Новых записей нет'),
                frame.error ? 'bad' : 'gold',
              );
              stop();
            } else record(source, 'INFO Источник завершил работу.');
            show();
            return;
          }
          if (frame.gap) {
            record(source, 'WARN Часть строк пропущена из-за перегрузки.');
            partial.delete(source);
          }
          const lines = ((partial.get(source) || '') + frame.text).split('\n');
          let tail = lines.pop();
          if (tail.length > 8192) {
            record(source, tail.slice(0, 4095) + '…');
            tail = '';
          }
          partial.set(source, tail);
          for (const line of lines) record(source, line);
          if (rows.length > 1500) rows = rows.slice(-1500);
          if (!renderTimer) renderTimer = setTimeout(show, 200);
          setStatus('В эфире');
        },
        (error) => {
          if ([400, 401, 403, 404].includes(error.status)) {
            stop();
            rows = [];
            setStatus(error.status === 403 ? 'Нет доступа к журналу' : error.message, 'bad');
            show();
            return;
          }
          setStatus(error.message, 'bad');
          record(source, 'WARN Соединение прервано. Возможен пропуск строк.');
          show();
        },
        node,
      ),
    );
  }
  function visibility() {
    if (document.hidden) {
      stop();
      setStatus('Пауза', 'gold');
    } else start();
  }
  return {
    view,
    mount() {
      const box = $('#log-window');
      box.onscroll = () => {
        follow = box.scrollHeight - box.scrollTop - box.clientHeight < 30;
      };
      if ($('#save-logs'))
        $('#save-logs').onclick = () =>
          downloadDialog(sources, $('#log-source').value, node, containers);
      $('#pauseBtn').onclick = (e) => {
        paused = !paused;
        // A paused selection belongs to the existing text nodes.
        start();
        paint(
          e.currentTarget,
          html`${icon(paused ? 'play' : 'pause', 16)} ${paused ? 'Продолжить' : 'Пауза'}`,
        );
      };
      $('#bottom').onclick = () => {
        follow = true;
        box.scrollTop = box.scrollHeight;
      };
      $('#log-search').oninput = show;
      if (journal)
        $('#log-routine').onchange = (e) => {
          showRoutine = e.currentTarget.checked;
          show();
        };
      $('#log-level').onchange = show;
      $('#log-source').onchange = start;
      document.addEventListener('visibilitychange', visibility);
      start();
    },
    dispose() {
      stop();
      document.removeEventListener('visibilitychange', visibility);
    },
  };
}
let serviceSelection;
export function openServiceLogs(name, items, scope = null) {
  const key = requestId(),
    node = state.node;
  serviceSelection = {
    key,
    node,
    name,
    scope,
    sources: items.map((s) => s.id),
    containers: Object.fromEntries(items.map((s) => [s.id, s.docker?.id])),
  };
  go('logs', 'compose', key);
}
function clearSelection() {
  serviceSelection = undefined;
}
window.addEventListener('signed-out', clearSelection);
window.addEventListener('server-changing', clearSelection);
export async function logs() {
  const id = state.id;
  if (id === 'compose') {
    const entry = serviceSelection;
    if (!entry || entry.node !== state.node || entry.key !== state.tab)
      return {
        view: empty(
          'Состав изменился. Выберите сервис снова.',
          button('services-back', 'Все сервисы'),
        ),
      };
    return logView(
      entry.name,
      entry.sources,
      entry.scope?.header || heading(entry.name, button('services-back', 'Все сервисы')),
      entry.node,
      entry.containers,
      entry.scope?.project || '',
      0,
      entry.scope,
    );
  }
  const [hash, time, returnPage] = state.tab.split('~');
  const container = id.startsWith('docker:') && /^[a-f0-9]{64}$/.test(hash) ? hash : '';
  const header = html`${heading(id.split(':')[1] || 'Логи', returnPage === 'events' ? button('logs-to-events', 'К событию', { id: time }) : button('services-back', 'Все сервисы', { symbol: 'services' }))}${container ? html`<small>ID ${container.slice(0, 12)}</small>` : ''}`;
  return logView(
    id.split(':')[1] || 'Логи',
    [id],
    header,
    state.node,
    {
      [id]: container || undefined,
    },
    '',
    container && Number.isSafeInteger(Number(time)) ? Number(time) : 0,
  );
}
on('logs-to-events', (time) => go('events', state.id, time));
export async function panelLogs(signal) {
  const info = await call('usage', {}, signal, 'local');
  if (!info.broker) return { view: empty('Журнал панели доступен после установки Arivo.') };
  const issue = accessIssue('logs', { node: accessNode('local') });
  if (issue)
    return {
      view: html`${heading('Логи Arivo')}${accessNote(issue, { open: true, refresh: state.node === 'local' })}`,
    };
  return logView(
    'Логи Arivo',
    ['panel:arivo'],
    heading(
      'Панель Arivo',
      button('go', 'Настройки входа', { id: 'settings', symbol: 'lock' }),
      'Вывод панели и службы сертификатов на основном сервере. В Docker вывод контейнера также поступает в системный журнал.',
    ),
    'local',
  );
}
export async function journal(signal) {
  const issue = accessIssue('logs');
  if (issue && issue.kind !== 'executor')
    return { view: html`${heading('Системный журнал')}${accessNote(issue, { open: true })}` };
  if (issue || !(await call('usage', {}, signal)).broker)
    return {
      view: empty(
        'Системный журнал доступен после установки Arivo как службы systemd. Проверьте локальный исполнитель на сервере.',
      ),
    };
  return logView(
    'Системный журнал',
    ['server:journal'],
    heading(
      'Системный журнал',
      button('go', 'Логи служб и контейнеров', { id: 'services', symbol: 'services' }),
      'Последние строки systemd за текущую загрузку и новые события. Чтение останавливается при паузе или скрытии вкладки.',
    ),
  );
}

export function composeScope(s, view, logical = false) {
  const node = state.node,
    engine = s.docker.engine,
    stack = s.stack;
  const resolve = (inventory) => ({
    items: inventory.items.filter(
      (v) =>
        v.docker?.engine === engine &&
        v.stack === stack &&
        v.docker.id &&
        v.managed_by === s.managed_by,
    ),
    free: inventory.free_logs,
    warning:
      inventory.sources?.docker?.complete === false
        ? 'Список Docker неполный. Сверьте состав.'
        : '',
  });
  return {
    name: stack,
    logical,
    project: s.managed_by || '',
    ...resolve(view),
    refresh: async (signal) => resolve(await call('services', {}, signal, node)),
  };
}

export async function projectJournal(project, header, signal) {
  const issue = accessIssue('app-logs', { control: false });
  if (issue) return { view: html`${header}${accessNote(issue, { open: true })}` };
  const node = state.node;
  const targets = project.runtime.targets || [];
  if (
    project.method !== 'compose' &&
    !(targets.length > 1 && targets.every((id) => id.startsWith('docker:')))
  )
    return logView(project.id, targets, header, node, {}, project.id);
  const resolve = async (signal, first = false) => {
    if (!state.member || state.access?.role === 'owner' || allowed('node.services', '', true)) {
      const view = await call('services', {}, signal, node);
      if (!view.log_history)
        throw Error('Для выбора источников и чтения истории Compose обновите агент.');
      return {
        items: view.items.filter((s) => s.managed_by === project.id && s.docker?.id),
        free: view.free_logs,
        warning:
          view.sources?.docker?.complete === false ? 'Состав неполный. Сверьте источники.' : '',
      };
    }
    const p = first
      ? project
      : (await call('projects', {}, signal, node)).find((p) => p.id === project.id);
    const all = p?.runtime?.targets || [];
    const items = [];
    // A project-scoped reader cannot request a server-wide inventory.
    for (let i = 0; i < all.length; i += 3) {
      const rows = await Promise.all(
        all.slice(i, i + 3).map(async (id) => {
          const info = await call('service-log-read', { id }, signal, node).catch(() => null);
          return info?.docker?.id ? { ...info, id } : null;
        }),
      );
      items.push(...rows.filter(Boolean));
    }
    return {
      items,
      free: items[0]?.free,
      warning: items.length === all.length ? '' : 'Некоторые источники недоступны.',
    };
  };
  const initial = await resolve(signal, true);
  return logView(project.id, [], header, node, {}, project.id, 0, {
    name: project.id,
    ...initial,
    refresh: resolve,
  });
}
