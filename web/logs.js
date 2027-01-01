import { dateTime, searchKey, number } from './format.js';
import { $, on, html, paint, heading, button, icon, empty, dialog } from './components.js';
import { phrase, setText, joinText, errorText, MessageError } from './language.js';
import { state, call, stream, go, requestId } from './client.js';
import { downloadDialog } from './downloads.js';
import { dockerStorage } from './docker-logs.js';
import { allowed, assignments, matches, logAllowed } from './member-access.js';
import { accessNode, accessIssue, accessNote } from './server-access.js';
import { pickerHeader, periodPicker, selectedJournal } from './project-journal.js';

export function logStorage(sources, node = state.node) {
  if (node !== state.node || (state.member && state.access?.role !== 'owner')) return '';
  if (sources.some((id) => id.startsWith('systemd:'))) {
    if (state.nodes.find((n) => n.id === node)?.control === false) return '';
    return button('system-log-storage', phrase('rotation.storage'), { symbol: 'disk' });
  }
  return dockerStorage(sources);
}

on('system-log-storage', () => {
  dialog(
    phrase('log.retention'),
    html`<div class="col">
      <div class="col tight">
        <b>${phrase('log.systemd')}</b>
        <span>${phrase('log.systemd_help')}</span>
      </div>
      <div class="col tight">
        <b>${phrase('log.files')}</b>
        <span>${phrase('log.files_help')}</span>
      </div>
      <small>${phrase('log.report_first')}</small>
      <div>
        ${button('go', phrase('navigation.disks'), { id: 'cleanup', symbol: 'disk', kind: 'primary' })}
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
  canExport = sources.every((target) => logAllowed('export', '', target)),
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
  const view = html`${header || heading(name, button('go', phrase('services.list'), { id: 'services', symbol: 'services' }))}
    <section class="card pad col logCard">
      ${
        picker
          ? pickerHeader(picker)
          : html`<small class="break"
              >${sources.length === 1 ? sources[0] : name} ·
              ${at ? phrase('log.event_window', { time: dateTime(at, { dateStyle: 'short', timeStyle: 'medium' }) }) : phrase('log.latest')}
              ${phrase('log.read_only')}</small
            >`
      }
      <div class="spread wrap">
        <div class="row">
          <span id="live" class="good">${phrase('log.connecting')}</span
          ><small id="line-count"></small>
        </div>
        <div class="actions">
          ${!picker ? logStorage(sources, node) : ''}
          ${
            canExport
              ? html`<button type="button" class="btn" id="save-logs">
                  ${icon('download', 16)} ${phrase('services.download')}
                </button>`
              : ''
          }
          <button type="button" class="btn primary" id="pauseBtn">
            ${icon('pause', 16)} ${phrase('action.pause')}
          </button>
          <button type="button" class="btn" id="bottom">
            ${icon('list', 16)} ${phrase('log.bottom')}
          </button>
        </div>
      </div>
      <div class="logFilters">
        <input
          type="search"
          id="log-search"
          placeholder="${phrase('log.search')}"
          aria-label="${phrase('log.search')}"
        />
        <select id="log-level" aria-label="${phrase('log.level')}">
          <option value="">${phrase('log.all_levels')}</option>
          <option>ERROR</option>
          <option>WARN</option>
          <option>INFO</option>
          <option>DEBUG</option>
        </select>
        ${
          picker
            ? periodPicker(picker)
            : html`<select id="log-source" aria-label="${phrase('traffic.source')}">
                <option value="">${phrase('services.all_sources')}</option>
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
                  <span>${phrase('log.routine')} <span id="log-routine-count">0</span></span>
                </label>
                ${button('go', phrase('navigation.disks'), { id: 'cleanup', title: phrase('log.maintenance') })}
              </div>
              <small id="journal-filter-hint">${phrase('log.routine_help')}</small>`
          : ''
      }
      <div
        class="console"
        id="log-window"
        data-preserve-scroll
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
      setText($('#log-routine-count'), number(matches.filter((r) => r.routine).length, 0));
      setText(
        $('#journal-filter-hint'),
        joinText(
          searching
            ? joinText(phrase('log.includes_routine'), ' ')
            : showRoutine
              ? joinText(phrase('log.shown'), ' ')
              : joinText(phrase('log.hidden'), ' '),
          phrase('log.unchanged'),
        ),
      );
    }
    const shown =
      journal && !searching && !showRoutine ? matches.filter((r) => !r.routine) : matches;
    const last = shown.slice(-500);
    setText($('#line-count'), joinText(number(last.length, 0), ' / ', number(rows.length, 0)));
    const previous = box.scrollTop;
    paint(
      box,
      html`${!last.length && matches.length && journal ? html`<small>${phrase('log.only_routine')}</small>` : ''}${last.map((r) => html`<div class="line"><time>${r.time}</time><b class="level${r.level}">${r.level}</b><span>${sources.length > 1 ? html`<em>${r.source.split(':')[1]}</em>` : ''}${r.text}</span></div>`)}`,
    );
    box.scrollTop = follow ? box.scrollHeight : previous;
  }
  // Notices are generated by Arivo. Keep them out of the raw line parser.
  function notice(source, level, key) {
    rows.push({ source, level, text: phrase(key), routine: false, time: '' });
    if (rows.length > 1500) rows = rows.slice(-1500);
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
      setText(el, s);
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
      setStatus(phrase('action.pause'), 'gold');
      return;
    }
    const selected = $('#log-source').value;
    const targets = selected ? [selected] : sources;
    if (targets.length > 4) {
      setStatus(phrase('log.select_source'), 'gold');
      return;
    }
    if (!targets.length) {
      setStatus(phrase('log.none'), 'gold');
      return;
    }
    setStatus(phrase('log.live'));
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
                frame.error_key
                  ? phrase(frame.error_key)
                  : frame.error ||
                      (rows.length ? phrase('client.stream_stopped') : phrase('log.empty')),
                frame.error ? 'bad' : 'gold',
              );
              stop();
            } else notice(source, 'INFO', 'log.source_ended');
            show();
            return;
          }
          if (frame.gap) {
            notice(source, 'WARN', 'log.gap');
            partial.delete(source);
          }
          const lines = ((partial.get(source) || '') + (frame.text || '')).split('\n');
          let tail = lines.pop();
          if (tail.length > 8192) {
            record(source, tail.slice(0, 4095) + '…');
            tail = '';
          }
          partial.set(source, tail);
          for (const line of lines) record(source, line);
          if (rows.length > 1500) rows = rows.slice(-1500);
          if (!renderTimer) renderTimer = setTimeout(show, 200);
          setStatus(phrase('log.live'));
        },
        (error) => {
          if ([400, 401, 403, 404].includes(error.status)) {
            stop();
            rows = [];
            setStatus(error.status === 403 ? phrase('log.denied') : errorText(error), 'bad');
            show();
            return;
          }
          setStatus(errorText(error), 'bad');
          notice(source, 'WARN', 'log.lost');
          show();
        },
        node,
      ),
    );
  }
  function visibility() {
    if (document.hidden) {
      stop();
      setStatus(phrase('action.pause'), 'gold');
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
          html`${icon(paused ? 'play' : 'pause', 16)}
          ${paused ? phrase('action.resume') : phrase('action.pause')}`,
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
    projects: Object.fromEntries(items.map((s) => [s.id, s.managed_by])),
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
export async function logs(signal) {
  const id = state.id,
    node = state.node;
  if (id === 'compose') {
    const entry = serviceSelection;
    if (!entry || entry.node !== state.node || entry.key !== state.tab)
      return {
        view: empty(phrase('log.changed'), button('services-back', phrase('services.list'))),
      };
    return logView(
      entry.name,
      entry.sources,
      entry.scope?.header || heading(entry.name, button('services-back', phrase('services.list'))),
      entry.node,
      entry.containers,
      entry.scope
        ? logAllowed('export', entry.scope.project)
        : entry.sources.every((id) => logAllowed('export', entry.projects[id], id)),
      0,
      entry.scope,
    );
  }
  // A direct host journal link is not a service name. The API checks
  // node.log-export on the whole node for both streaming and downloading.
  const member = state.member && state.access?.role !== 'owner';
  if (member && (id === 'server:journal' || id === 'panel:arivo')) {
    const panel = id === 'panel:arivo';
    const local = node === 'local';
    const selected = accessNode(node);
    const title = phrase(panel ? 'navigation.arivo_log' : 'log.system');
    const header = heading(
      title,
      button('go', phrase('navigation.to_overview'), { id: 'overview' }),
    );
    if (panel && !local)
      return {
        view: html`${header}${empty(joinText(phrase('navigation.switch'), ' · ', phrase('fleet.local')))}`,
      };
    const issue = accessIssue('logs', {
      node: selected,
      control: !local,
      denied:
        !allowed('node.log-export', '', true) || (!local && typeof selected?.control !== 'boolean'),
    });
    if (issue) return { view: html`${header}${accessNote(issue, { open: true, refresh: false })}` };
    return logView(title, [id], header, node, {}, true);
  }
  const [hash, time, returnPage] = state.tab.split('~');
  const container = id.startsWith('docker:') && /^[a-f0-9]{64}$/.test(hash) ? hash : '';
  // A direct route (including reload) carries the service ID, not its owning
  // project. Resolve it from the caller's authorized inventory before export.
  let project = '';
  if (member && allowed('node.services', '', true)) {
    const view = await call('services', {}, signal, node);
    if (signal?.aborted || node !== state.node) return;
    const row = view.items.find((s) => s.id === id && (!container || s.docker?.id === container));
    if (!row || !logAllowed('stream', row.managed_by, id))
      return {
        view: empty(phrase('log.denied'), button('services-back', phrase('services.list'))),
      };
    project = row.managed_by || '';
  }
  const header = html`${heading(id.split(':')[1] || phrase('navigation.logs'), returnPage === 'events' ? button('logs-to-events', phrase('log.event'), { id: time }) : button('services-back', phrase('services.list'), { symbol: 'services' }))}${container ? html`<small>ID ${container.slice(0, 12)}</small>` : ''}`;
  return logView(
    id.split(':')[1] || phrase('navigation.logs'),
    [id],
    header,
    node,
    {
      [id]: container || undefined,
    },
    logAllowed('export', project, id),
    container && Number.isSafeInteger(Number(time)) ? Number(time) : 0,
  );
}
on('logs-to-events', (time) => go('events', state.id, time));
export async function panelLogs(signal) {
  const info = await call('usage', {}, signal, 'local');
  if (!info.broker) return { view: empty(phrase('log.after_install')) };
  const issue = accessIssue('logs', { node: accessNode('local') });
  if (issue)
    return {
      view: html`${heading(phrase('navigation.arivo_log'))}${accessNote(issue, { open: true, refresh: state.node === 'local' })}`,
    };
  return logView(
    phrase('navigation.arivo_log'),
    ['panel:arivo'],
    heading(
      phrase('release.panel'),
      button('go', phrase('log.login_settings'), { id: 'settings', symbol: 'lock' }),
      phrase('log.panel_help'),
    ),
    'local',
  );
}
export async function journal(signal) {
  const issue = accessIssue('logs');
  if (issue && issue.kind !== 'executor')
    return { view: html`${heading(phrase('log.system'))}${accessNote(issue, { open: true })}` };
  if (issue || !(await call('usage', {}, signal)).broker)
    return {
      view: empty(phrase('log.install_hint')),
    };
  return logView(
    phrase('log.system'),
    ['server:journal'],
    heading(
      phrase('log.system'),
      button('go', phrase('log.service_logs'), { id: 'services', symbol: 'services' }),
      phrase('log.system_help'),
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
    warning: inventory.sources?.docker?.complete === false ? phrase('log.incomplete') : '',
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
    !logAllowed('history', project.id) ||
    (project.method !== 'compose' &&
      !(targets.length > 1 && targets.every((id) => id.startsWith('docker:'))))
  )
    return logView(project.id, targets, header, node, {}, logAllowed('export', project.id));
  const resolve = async (signal, first = false) => {
    const owner = !state.member || state.access?.role === 'owner';
    const visible = new Map();
    let partial = false;
    if (
      owner ||
      assignments().some(
        (p) =>
          matches(p, 'node.services', '', true) && matches(p, 'node.services', project.id, true),
      )
    ) {
      const view = await call('services', {}, signal, node);
      if (!view.log_history) throw new MessageError(phrase('log.upgrade'));
      const items = view.items.filter((s) => s.managed_by === project.id && s.docker?.id);
      partial = view.sources?.docker?.complete === false;
      if (owner)
        return {
          items,
          free: view.free_logs,
          warning: partial ? phrase('log.partial') : '',
        };
      // A group can grant project log access while a service rule hides
      // some replicas. Keep visible metadata and look up only missing targets.
      for (const item of items) visible.set(item.id, { ...item, free: view.free_logs });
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
          if (visible.has(id)) return visible.get(id);
          const info = await call('service-log-read', { id }, signal, node).catch(() => null);
          return info?.docker?.id ? { ...info, id } : null;
        }),
      );
      items.push(...rows.filter(Boolean));
    }
    return {
      items,
      free: items[0]?.free,
      warning:
        items.length !== all.length
          ? phrase('log.missing_sources')
          : partial
            ? phrase('log.partial')
            : '',
    };
  };
  const initial = await resolve(signal, true);
  return logView(project.id, [], header, node, {}, logAllowed('export', project.id), 0, {
    name: project.id,
    project: project.id,
    ...initial,
    refresh: resolve,
  });
}
