import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  form,
  dialog,
  close,
  on,
  onForm,
  button,
  heading,
  card,
  stamp,
  empty,
  facts,
  toast,
  confirmAction,
} from './components.js';
import { state, call, mutate, refresh, go } from './client.js';

import { allowed, assignments, matches } from './member-access.js';
import { nodeName } from './targets.js';
import { openServiceLogs } from './logs.js';
const selectedServer = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
import { accessIssue, accessNote } from './server-access.js';

const settingsDrafts = new WeakMap();
const ownsDialog = (source, node, control) =>
  node === state.node &&
  source?.isConnected &&
  !source.closest('[inert]') &&
  control?.isConnected &&
  !!control.closest('dialog[open]');
const resetOptions = {
  identify: 'учётная запись',
  full_ip: 'полные IP',
  network: 'тип сети',
  user_agent: 'название клиента',
};
const clients = { panel: 'Панель', caddy: 'Caddy', traefik: 'Traefik' };
const split = (value) => value.split(/[,\s]+/).filter(Boolean);
const address = (host, port) =>
  host ? (host.includes(':') ? '[' + host + ']' : host) + (port ? ':' + port : '') : '—';
let policy,
  current = [],
  before,
  appliedFilters,
  revision = 0;
let returnFilters, pageCursor;
function clearReturn() {
  returnFilters = undefined;
}
window.addEventListener('server-changing', clearReturn);
window.addEventListener('signed-out', clearReturn);
const logPermission = (r) =>
  !state.member || state.access?.role === 'owner' || allowed('node.service-log-read', r.instance);
const servicesPermission = () =>
  !state.member || state.access?.role === 'owner' || allowed('node.services', '', true);
for (const name of ['project', 'domain', 'port'])
  on('incoming-' + name, (id) => go('requests', name, id));
const claimedClient = (event) =>
  [event.user_agent, event.agent_details?.version].filter(Boolean).join(' ');
const device = (event) =>
  [event.agent_details?.platform, event.agent_details?.device].filter(Boolean).join(' · ');
const pageName = (event) => (event.asset ? 'Файлы интерфейса Arivo' : event.path);

// Group this page only. Keep the unmodified rows and their indices so
// opening one entry never substitutes the first or the most recent request.
function list(rows) {
  const groups = new Map();
  rows.forEach((entry, index) => {
    const key = JSON.stringify([
      entry.origin,
      entry.peer,
      entry.client,
      entry.actor,
      entry.network,
      entry.trusted_proxy,
      entry.host,
      entry.address,
      entry.port,
      entry.instance,
      entry.backend,
      entry.log_container,
      entry.log_target,
      entry.backend_observed,
      entry.protocol,
      entry.method,
      pageName(entry),
      entry.status,
      entry.upstream,
      entry.reason,
      entry.stage,
      entry.user_agent,
      entry.agent_details,
    ]);
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(index);
  });
  const result = Array.from(groups.values());
  return html`<div class="component-grid request-groups">
    ${result.length < rows.length ? html`<small>Записей на этой странице · ${rows.length}. Похожие обращения можно раскрыть. Скрытые пути и частичные IP могут совпадать у разных клиентов.</small>` : ''}
    ${result.map((indexes) => {
      const entry = rows[indexes[0]];
      const many = indexes.length > 1;
      const client = claimedClient(entry);
      const info = html` <span class="break">
          <b>${entry.actor || entry.client || 'Адрес неизвестен'}</b>
          <small
            >${entry.actor && entry.client ? entry.client + ' · ' : ''}${client || entry.network || 'Клиент не определён'}${device(entry) ? ' · ' + device(entry) : ''}</small
          >
          <small>${stamp(entry.ts)}</small>
        </span>
        <span class="break">
          <b>${address(entry.host || entry.address, entry.port)}</b>
          <small>${entry.method} ${many ? pageName(entry) : entry.asset || entry.path}</small>
          <small
            >${[clients[entry.origin] || entry.origin, entry.instance === '@panel' ? '' : entry.instance === '@unknown' ? 'Проект неизвестен' : entry.instance].filter(Boolean).join(' · ')}</small
          >
        </span>
        <span class="break">
          <b class="${entry.status >= 400 ? 'warn' : 'good'}">HTTP ${entry.status}</b>
          ${many ? html`<span class="request-count">Похожих · ${indexes.length}</span>` : ' · ' + entry.duration_ms + ' мс'}
          ${entry.reason ? html`<small>${entry.stage ? entry.stage + ' · ' : ''}${entry.reason}</small>` : ''}
        </span>`;
      if (!many)
        return html`<button
          type="button"
          class="component-entry"
          data-action="request-detail"
          data-id="${indexes[0]}"
        >
          ${info}
        </button>`;
      return html`<details class="request-group">
        <summary class="component-entry">${info}</summary>
        <div class="request-events">
          ${indexes.map((index, pos) => {
            const row = rows[index];
            return html`<button
              type="button"
              class="request-event"
              data-action="request-detail"
              data-id="${index}"
            >
              <span>${pos + 1}. ${stamp(row.ts)}</span>
              <span class="break">${row.asset || address(row.peer, row.peer_port)}</span>
              <span>${row.duration_ms} мс · Открыть</span>
            </button>`;
          })}
        </div>
      </details>`;
    })}
  </div>`;
}
async function load(f, older = false) {
  const values = Object.fromEntries(new FormData(f));
  const options = {
    address: values.address,
    host: values.host.trim().toLowerCase(),
    instance: values.instance.trim(),
    origin: values.origin,
    agent: values.agent?.trim() || '',
    denied: !!values.denied,
  };
  if (policy.user_agent_raw && (!state.member || state.access?.role === 'owner'))
    options.include_user_agent_raw = true;
  for (const key of ['port', 'status']) if (values[key]) options[key] = Number(values[key]);
  for (const key of ['from', 'to'])
    if (values[key]) options[key] = Math.floor(new Date(values[key]).getTime() / 1000);
  // A cursor belongs to one node, visibility mode and normalized filter.
  const filters = JSON.stringify([state.node, !!values.full, options]);
  const changed = older && filters !== appliedFilters;
  const paging = older && !changed && !!before;
  if (paging) options.before = before;
  const cursor = options.before;
  const stamp = ++revision;
  const r = await call(values.full ? 'access-log-full' : 'access-log', options);
  if (!f.isConnected || stamp !== revision) return;
  appliedFilters = filters;
  pageCursor = cursor;
  current = r.items;
  before = r.before;
  paint(
    '#request-entries',
    html`${changed ? html`<small role="status">Фильтры изменились. Показываем свежие записи.</small>` : ''}
      ${current.length ? list(current) : empty(policy.enabled ? 'Пока нет обращений по выбранным условиям.' : 'Сбор обращений отключён. Включите его в настройках журнала.')}
      ${before ? html`<small>Показано записей · ${current.length}. Есть более ранние обращения.</small>` : ''}
      <div class="actions end">
        ${paging ? button('request-newest', 'К свежим записям') : ''}${before ? button('request-older', 'Более ранние') : ''}
      </div>`,
  );
}

export async function requests(signal) {
  const limited = state.member && state.access?.role !== 'owner';
  if (limited && !allowed('node.access-log'))
    throw Error('Для просмотра обращений обратитесь к владельцу.');
  const result = limited
    ? {
        settings: {
          enabled: true,
          full_ip: assignments().some(
            (p) => matches(p, 'node.access-log-full', '', true) && matches(p, 'node.access-log'),
          ),
        },
      }
    : await call('access-log-settings', {}, signal);
  if (signal.aborted) return;
  policy = result.settings;
  const diagnostic = state.id === 'diagnosis' ? state.tab.split('@') : [];
  const { domain, port, project = diagnostic[0] } = { [state.id]: state.tab };
  const time = (delta) => {
    const date = new Date((Number(diagnostic[1]) + delta) * 1000);
    return Number.isFinite(date.getTime())
      ? new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16)
      : '';
  };
  return {
    view: html`<div class="col">
      ${heading(
        'Входящие обращения',
        limited
          ? button('go', 'К моим проектам', { id: 'overview' })
          : html`<div class="actions">
              ${button('request-settings', policy.enabled ? 'Настроить сбор' : 'Включить сбор', { symbol: 'settings', kind: policy.enabled ? '' : 'primary', disabled: !policy.enabled && !!accessIssue('requests') })}
              ${button('request-clear', 'Очистить историю')}
            </div>`,
      )}
      ${limited ? '' : accessNote(accessIssue('requests'))}
      <div class="card pad col">
        <small
          >${limited ? 'Только доступные вам источники на выбранном сервере.' : policy.enabled ? 'Источники · ' + [policy.panel ? 'Arivo' : '', policy.proxy ? 'Управляемый прокси' : ''].filter(Boolean).join(', ') + ' · до ' + policy.days + ' дн. или ' + policy.mib + ' МиБ' : 'Сбор выключен. История входов в Arivo ведётся отдельно.'}</small
        >
        ${result.warning ? html`<small class="warn">${result.warning}</small>` : ''}
        ${result.missing ? html`<small class="warn">Есть пропуски по серверу · ${result.missing}</small>` : ''}
        <form class="col" data-form="request-filters">
          <div class="component-filters">
            ${field('host', 'Домен', domain || '', { placeholder: 'api.example.org' })}
            ${field('address', 'Адрес клиента', '', { placeholder: '192.0.2.' })}
            ${field('port', 'Порт', port || '', { type: 'number', min: 1, max: 65535 })}
            ${field('status', 'Код ответа', '', { type: 'number', min: 100, max: 599 })}
          </div>
          <details ${project ? 'open' : ''}>
            <summary>Время, инстанс и источник</summary>
            <div class="component-filters">
              ${field('from', 'С', time(-3600), { type: 'datetime-local' })}
              ${field('to', 'По', time(60), { type: 'datetime-local' })}
              ${field('instance', 'Инстанс', project || '', { placeholder: 'shop:prod' })}
              ${select('origin', 'Источник', [['', 'Все'], ...Object.entries(clients)], '')}
              ${policy.user_agent || limited ? field('agent', 'Программа или бот', '', { placeholder: 'Googlebot, TelegramBot, curl' }) : ''}
            </div>
          </details>
          <div class="actions">
            ${toggle('denied', 'Только отказы · 401, 403, 429', false)}
            ${policy.full_ip ? toggle('full', 'Показать полные IP в этой выборке', false) : ''}
          </div>
          ${!limited && policy.enabled && policy.user_agent === false ? html`<small>Имена ботов и программ выключены. Включите «Распознавать User-Agent» в настройках сбора.</small>` : ''}
          <div class="actions">
            ${button('request-reset', 'Сбросить')}<button class="btn primary" type="submit">
              Показать
            </button>
          </div>
          <div class="error" role="alert"></div>
        </form>
        <div id="request-entries" class="col"><small>Получаем записи…</small></div>
      </div>
    </div>`,
    dispose() {
      ++revision;
      current = [];
      before = null;
      appliedFilters = null;
    },
    mount() {
      const f = $('[data-form=request-filters]');
      const saved = returnFilters;
      clearReturn();
      if (saved && saved.node === state.node && saved.route === location.hash) {
        for (const [key, value] of saved.values) {
          const el = f.elements.namedItem(key);
          if (!el) continue;
          if (el.type === 'checkbox') el.checked = true;
          else el.value = value;
        }
        f.querySelector('details').open = saved.expanded;
        before = saved.cursor;
        appliedFilters = saved.applied;
      }
      load(f, !!before)
        .then(() => {
          if (!saved || !f.isConnected) return;
          const index = current.findIndex(
            (e) =>
              e.ts === saved.ts &&
              e.origin === saved.origin &&
              e.host === saved.host &&
              e.status === saved.status,
          );
          const anchor = $(`[data-action=request-detail][data-id="${index}"]`);
          const group = anchor?.closest('details');
          if (group) group.open = true;
          anchor?.focus({ preventScroll: true });
          window.scrollTo(0, saved.scroll);
        })
        .catch((e) => {
          if (f.isConnected) f.querySelector('[role=alert]').textContent = e.message;
        });
    },
  };
}
onForm('request-filters', (_, f) => load(f));
on('request-older', () => load($('[data-form=request-filters]'), true));
on('request-newest', () => load($('[data-form=request-filters]')));
on('request-reset', () => go('requests'));
on('request-detail', (idx) => {
  const r = current[idx];
  dialog(
    'Обращение · ' + stamp(r.ts),
    html`<div class="col">
      <div class="spread wrap">
        <b>HTTP ${r.status} · ${r.duration_ms} мс</b><span>${clients[r.origin] || r.origin}</span>
      </div>
      ${
        r.status >= 400
          ? html`<div class="grant-review">
              <b>${r.stage || 'Источника отказа нет в журнале'}</b>
              <span class="break"
                >${r.reason || 'Известен только код ответа. Проверьте логи приложения или прокси.'}</span
              >
            </div>`
          : ''
      }
      ${
        r.status >= 400 && ['caddy', 'traefik'].includes(r.origin)
          ? html`<div class="col tight">
              <b class="break"
                >${r.host} → ${clients[r.origin]} → ${r.log_target || 'реплика не установлена'}</b
              >
              ${logPermission(r) ? button('request-logs', 'Логи рядом', { id: idx, symbol: 'list' }) : html`<small>Нет доступа к журналам приложений</small>`}
            </div>`
          : ''
      }
      <h3>Откуда</h3>
      ${facts([
        ['Клиент', r.client || 'Не определено'],
        [
          'Представился как',
          claimedClient(r) ||
            (policy.user_agent === false ? 'Сбор User-Agent выключен' : 'Нет данных'),
        ],
        ...(r.agent_details?.kind ? [['Тип клиента', r.agent_details.kind]] : []),
        ...(device(r) ? [['Платформа и устройство', device(r)]] : []),
        ['Учётная запись Arivo', r.actor || 'Не определено'],
        ['Соединение', address(r.peer, r.peer_port)],
        [
          'Передал прокси',
          r.trusted_proxy ? 'Доверенный прокси Arivo' : 'Нет подтверждённых данных',
        ],
        ['Сеть', r.network || '—'],
      ])}
      ${
        r.user_agent_raw
          ? html`<details class="request-agent">
              <summary>Заголовок User-Agent</summary>
              <code class="break">${r.user_agent_raw}</code>
            </details>`
          : r.user_agent_hidden
            ? html`<small
                >Строка User-Agent не сохранена. Длинные или нестандартные заголовки могут содержать
                личные данные.</small
              >`
            : ''
      }
      <h3>Куда</h3>
      ${facts([
        ['Адрес запроса', address(r.host || r.address, r.port)],
        [
          'Приложение',
          r.instance === '@panel'
            ? 'Панель Arivo'
            : r.instance === '@unknown'
              ? 'Проект неизвестен'
              : r.instance || '—',
        ],
        ['Запрос', r.protocol + ' · ' + r.method + ' ' + (r.asset ? '/' + r.asset : r.path)],
        ...(r.asset ? [['Тип запроса', 'Файл интерфейса Arivo']] : []),
        [
          'Адрес приёма',
          r.address && r.address !== '0.0.0.0' && r.address !== '::' ? r.address : 'Нет данных',
        ],
        ['Сервис', r.backend || 'Нет данных'],
        ['Ответ приложения', r.upstream ? 'HTTP ' + r.upstream : 'Нет данных'],
      ])}
      ${r.user_agent ? html`<small>Данные из User-Agent указал сам клиент. Название, версия и устройство могут быть подменены.</small>` : ''}
      ${!r.asset && r.path?.includes('…') ? html`<small>Часть пути скрыта, чтобы не сохранять токены и личные данные.</small>` : ''}
      <small
        >IP может принадлежать NAT, VPN или прокси. Определённый адрес сам по себе не подтверждает
        личность.</small
      >
    </div>`,
  );
});
on('request-back', () => go('requests', returnFilters?.id || '', returnFilters?.tab || ''));
on('request-logs', async (index, anchor) => {
  const event = current[index],
    node = state.node;
  if (!event || !logPermission(event)) throw Error('Нет доступа к журналу');
  const { ts, host, origin, status, log_target: target, log_container: hash, instance } = event;
  const resolve = async (signal) => {
    if (!servicesPermission()) {
      if (!target) return { items: [] };
      const meta = await call('service-log-read', { id: target }, signal, node);
      return { items: meta.docker?.id ? [{ ...meta, id: target }] : [], free: meta.free };
    }
    const view = await call('services', {}, signal, node);
    const all = view.items.filter((s) => s.docker?.id);
    const exact = all.find((s) => s.id === target && s.docker.id === hash);
    const live = all.filter((s) => s.docker.domains?.includes(host));
    const known = exact || all.find((s) => s.managed_by === instance) || live[0];
    const items = known
      ? all.filter(
          (s) =>
            s.id === known.id ||
            (known.managed_by
              ? s.managed_by === known.managed_by
              : known.stack && s.stack === known.stack && s.docker.engine === known.docker.engine),
        )
      : [];
    return { items, free: view.free_logs, live };
  };
  const data = await resolve();
  if (node !== state.node || !anchor.isConnected || !anchor.closest('dialog[open]')) return;
  const f = $('[data-form=request-filters]');
  returnFilters = {
    node,
    ts,
    host,
    origin,
    status,
    values: [...new FormData(f)],
    route: location.hash,
    id: state.id,
    tab: state.tab,
    scroll: window.scrollY,
    expanded: f.querySelector('details').open,
    cursor: pageCursor,
    applied: appliedFilters,
  };
  const source = data.items.find((s) => s.id === target && s.docker.id === hash);
  const title = 'HTTP ' + status + ' · ' + stamp(ts);
  const header = html`${heading(title, button('request-back', 'К обращениям'))}
    <div class="col tight break">
      <b>${host} → ${clients[origin]}</b>
      <span
        >На момент запроса ·
        ${target && hash ? target + ' · ' + hash.slice(0, 12) : 'точная цель не установлена'}</span
      >
      <span
        >Текущий маршрут ·
        ${data.live?.map((s) => s.name).join(', ') || 'нет подтверждённых данных'}</span
      >
      ${!source ? html`<small class="warn">Исторический ID не подтверждён в текущем составе. Выберите источник вручную. Совпадение по времени не устанавливает причину.</small>` : ''}
    </div>`;
  close();
  openServiceLogs(title, source ? [source] : [], {
    ...data,
    name: 'Журнал вокруг обращения',
    header,
    at: ts,
    refresh: resolve,
    project: source?.managed_by,
  });
});
on('request-settings', async (_, source) => {
  const node = state.node;
  // An earlier save may have completed after its dialog closed. Always
  // review the server's current policy and revision together when reopening.
  dialog('Журнал обращений', html`<p data-request-loading role="status">Получаем настройки…</p>`);
  const marker = $('#modal [data-request-loading]');
  let latest;
  try {
    latest = await call('access-log-settings', {}, undefined, node);
  } catch (error) {
    if (ownsDialog(source, node, marker)) marker.textContent = error.message;
    return;
  }
  if (!ownsDialog(source, node, marker)) return;
  const policy = latest.settings;
  dialog(
    'Журнал обращений',
    form(
      'request-settings',
      html`
        <b class="break">${selectedServer(node)}</b>
        ${accessNote(accessIssue('requests'), { refresh: false })}
        ${toggle('enabled', 'Собирать обращения на выбранном сервере', policy.enabled, '', '', !policy.enabled && !!accessIssue('requests'))}
        ${toggle('panel', 'Запросы к панели Arivo', policy.panel)}
        ${toggle('proxy', 'Запросы к приложениям за Caddy или Traefik', policy.proxy)}
        <small
          >При смене режима сбора Traefik перезапустится, соединения могут прерваться. Для TLS без
          расшифровки и прямых портов HTTP-статус недоступен.</small
        >
        <details ${policy.domains.length || policy.projects.length ? 'open' : ''}>
          <summary>Ограничить приложения</summary>
          ${field('projects', 'Проекты через запятую', policy.projects.join(', '), { placeholder: 'Все проекты' })}
          ${field('domains', 'Домены через запятую', policy.domains.join(', '), { placeholder: 'Все домены' })}
        </details>
        ${toggle('identify', 'Определять пользователя Arivo или ключ API', policy.identify)}
        ${
          Object.hasOwn(policy, 'user_agent')
            ? html`${toggle('user_agent', 'Распознавать User-Agent', policy.user_agent)}
                <small
                  >Клиент сам сообщает название программы, версию и устройство. Traefik временно
                  пишет заголовок в закрытый журнал прокси.</small
                >`
            : ''
        }
        ${
          latest.supports_user_agent_raw && latest.revision
            ? html` <div
                  class="col"
                  data-agent-settings
                  ${policy.enabled && policy.user_agent ? '' : 'hidden'}
                >
                  ${toggle('user_agent_raw', 'Хранить строку User-Agent', !!policy.user_agent_raw)}
                  <small
                    >В карточке обращения владелец увидит строку заголовка, полученную сервером. В
                    ней могут быть сведения об устройстве. Сохраняем только стандартные строки до
                    512 символов. При отключении удалим сохранённые строки после
                    подтверждения.</small
                  >
                </div>
                <div class="warn col" hidden data-agent-reset>
                  <b>Удалить строки User-Agent для всех приложений на ${selectedServer(node)}?</b>
                  <span>Записи обращений и краткая расшифровка сохранятся.</span>
                  <label class="row"
                    ><input type="checkbox" name="clear_agent_headers" disabled />Удалить
                    сохранённые строки без возможности восстановления</label
                  >
                </div>`
            : ''
        }
        ${toggle('network', 'Показывать тип сети без сторонних сервисов', policy.network)}
        ${toggle('full_ip', 'Хранить полные IP', policy.full_ip)}
        <small
          >По умолчанию IP скрыты частично. Параметры URL, cookie и содержимое запросов исключены.
          При отключении полных IP или сведений об источнике старая история очищается.</small
        >
        <div class="grid2">
          ${field('days', 'Хранение, дней', policy.days, { type: 'number', min: 1, max: 90, required: true })}
          ${field('mib', 'Лимит, МиБ', policy.mib, { type: 'number', min: 1, max: 1024, required: true })}
        </div>
        <div class="warn col" hidden data-clear-note>
          <b>При сохранении удалится вся история обращений на ${selectedServer(node)}</b>
          <span data-clear-options></span>
          <label class="row"
            ><input type="checkbox" name="clear_history" disabled />Удалить историю всех приложений
            на этом сервере без возможности восстановления</label
          >
        </div>
      `,
      'Сохранить',
    ),
  );
  const el = $('[data-form=request-settings]');
  const note = el.querySelector('[data-clear-note]');
  const check = el.elements.clear_history;
  const previous = policy;
  let saveAction = 'save';
  settingsDrafts.set(el, { node, source, previous, revision: latest.revision });
  el.addEventListener('change', (e) => {
    const removeHeaders = el.elements.clear_agent_headers;
    if (e.target === check || e.target === removeHeaders) return;
    const lost = Object.keys(resetOptions).filter((k) => previous[k] && !el.elements[k]?.checked);
    if (removeHeaders) {
      const field = el.elements.user_agent_raw;
      const available = el.elements.enabled.checked && el.elements.user_agent.checked;
      el.querySelector('[data-agent-settings]').hidden = !available;
      if (!available) field.checked = false;
      const scrub = !lost.length && previous.user_agent_raw && !field.checked;
      removeHeaders.checked = false;
      removeHeaders.disabled = !scrub;
      removeHeaders.required = !!scrub;
      el.querySelector('[data-agent-reset]').hidden = !scrub;
    }
    check.checked = false;
    note.hidden = !lost.length;
    check.disabled = !lost.length;
    check.required = !!lost.length;
    note.querySelector('[data-clear-options]').textContent =
      'Перестанем сохранять эти сведения · ' + lost.map((k) => resetOptions[k]).join(', ');
    // A numeric field can commit on blur between pointerdown and click.
    // Replacing an unchanged button label at that point cancels a WebKit click.
    const action = lost.length ? 'clear' : removeHeaders?.required ? 'scrub' : 'save';
    if (action !== saveAction) {
      saveAction = action;
      el.querySelector('[type=submit]').textContent =
        action === 'clear'
          ? 'Сохранить и очистить историю'
          : action === 'scrub'
            ? 'Сохранить и удалить строки'
            : 'Сохранить';
    }
  });
});
onForm('request-settings', async (d, el) => {
  const draft = settingsDrafts.get(el);
  if (!draft || !ownsDialog(draft.source, draft.node, el))
    throw Error('Сервер или настройки изменились. Откройте форму заново.');
  const settings = {
    days: Number(d.days),
    mib: Number(d.mib),
    projects: split(d.projects),
    domains: split(d.domains.toLowerCase()),
  };
  for (const k of ['enabled', 'panel', 'proxy', 'identify', 'full_ip', 'network'])
    settings[k] = !!d[k];
  if (Object.hasOwn(draft.previous, 'user_agent')) settings.user_agent = !!d.user_agent;
  if (el.elements.user_agent_raw && settings.enabled && settings.user_agent && d.user_agent_raw)
    settings.user_agent_raw = true;
  const reset = Object.keys(resetOptions).some((k) => draft.previous[k] && !settings[k]);
  if (reset && !d.clear_history) throw Error('Подтвердите удаление истории обращений.');
  const scrub = !reset && draft.previous.user_agent_raw && !settings.user_agent_raw;
  if (scrub && !d.clear_agent_headers) throw Error('Подтвердите удаление строк User-Agent.');
  await mutate(
    'access-log-save',
    {
      settings,
      confirm: true,
      ...(scrub ? { clear_agent_headers: true } : {}),
      ...(draft.revision ? { revision: draft.revision, clear_history: reset } : {}),
    },
    draft.node,
  );
  if (!ownsDialog(draft.source, draft.node, el)) return;
  close();
  toast('Настройки журнала сохранены');
  refresh();
});
on('request-clear', (_, source) => {
  const node = state.node;
  return confirmAction(
    'Очистить все обращения на ' + selectedServer(node) + '?',
    html`<p>
      История всех приложений на этом сервере будет удалена без возможности восстановления. Текущие
      фильтры не ограничивают удаление. События безопасности сохранятся.
    </p>`,
    'Удалить всю историю',
    async () => {
      const approval = $('#modal [data-action=confirm]');
      if (!ownsDialog(source, node, approval))
        throw Error('Сервер изменился. Откройте журнал заново.');
      await mutate('access-log-clear', { confirm: true }, node);
      if (ownsDialog(source, node, approval)) refresh();
    },
  );
});
