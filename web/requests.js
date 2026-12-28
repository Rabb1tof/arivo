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
const selectedServer = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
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
  revision = 0;
for (const name of ['project', 'domain', 'port'])
  on('incoming-' + name, (id) => go('requests', name, id));
function list(rows) {
  return html`<div class="component-grid">
    ${rows.map(
      (entry, i) =>
        html`<button
          type="button"
          class="component-entry"
          data-action="request-detail"
          data-id="${i}"
        >
          <span class="break">
            <b>${entry.actor || entry.client || 'Адрес неизвестен'}</b>
            <small
              >${entry.actor && entry.client ? entry.client + ' · ' : ''}${entry.user_agent ? 'Представился как ' + entry.user_agent : entry.network || 'Клиент не определён'}</small
            >
            <small>${stamp(entry.ts)}</small>
          </span>
          <span class="break">
            <b>${address(entry.host || entry.address, entry.port)}</b>
            <small
              >${entry.method} ${entry.path} ·
              ${entry.instance === '@panel' ? 'Arivo' : entry.instance || clients[entry.origin] || entry.origin}</small
            >
          </span>
          <span class="break ${entry.status >= 400 ? 'warn' : 'good'}">
            HTTP ${entry.status} · ${entry.duration_ms} мс
            ${entry.reason ? html`<small>${entry.stage ? entry.stage + ' · ' : ''}${entry.reason}</small>` : ''}
          </span>
        </button>`,
    )}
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
  for (const key of ['port', 'status']) if (values[key]) options[key] = Number(values[key]);
  for (const key of ['from', 'to'])
    if (values[key]) options[key] = Math.floor(new Date(values[key]).getTime() / 1000);
  if (older) options.before = before;
  const stamp = ++revision;
  const r = await call(values.full ? 'access-log-full' : 'access-log', options);
  if (!f.isConnected || stamp !== revision) return;
  current = r.items;
  before = r.before;
  paint(
    '#request-entries',
    html`${current.length ? list(current) : empty(policy.enabled ? 'Пока нет обращений по выбранным условиям.' : 'Сбор обращений отключён. Включите его в настройках журнала.')}
      <div class="actions end">
        ${older ? button('request-newest', 'К свежим записям') : ''}${before ? button('request-older', 'Более ранние') : ''}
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
              ${button('request-settings', policy.enabled ? 'Настроить сбор' : 'Включить сбор', { symbol: 'settings', kind: policy.enabled ? '' : 'primary' })}
              ${button('request-clear', 'Очистить историю')}
            </div>`,
      )}
      <div class="card pad col">
        <small
          >${limited ? 'Только доступные вам источники на выбранном сервере.' : policy.enabled ? 'Источники · ' + [policy.panel ? 'Arivo' : '', policy.proxy ? 'Управляемый прокси' : ''].filter(Boolean).join(', ') + ' · до ' + policy.days + ' дн. или ' + policy.mib + ' МиБ' : 'Сбор выключен. История входов в Arivo ведётся отдельно.'}</small
        >
        ${result.warning ? html`<small class="warn">${result.warning}</small>` : ''}
        ${result.missing ? html`<small class="warn">Есть пропуски · ${result.missing}</small>` : ''}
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
    mount() {
      const f = $('[data-form=request-filters]');
      load(f).catch((e) => {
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
      <h3>Откуда</h3>
      ${facts([
        ['Клиент', r.client || 'Не определено'],
        [
          'Представился как',
          r.user_agent || (policy.user_agent === false ? 'Сбор User-Agent выключен' : 'Нет данных'),
        ],
        ['Учётная запись Arivo', r.actor || 'Не определено'],
        ['Соединение', address(r.peer, r.peer_port)],
        [
          'Передал прокси',
          r.trusted_proxy ? 'Доверенный прокси Arivo' : 'Нет подтверждённых данных',
        ],
        ['Сеть', r.network || '—'],
      ])}
      <h3>Куда</h3>
      ${facts([
        ['Адрес запроса', address(r.host || r.address, r.port)],
        ['Приложение', r.instance === '@panel' ? 'Панель Arivo' : r.instance || '—'],
        ['Запрос', r.protocol + ' · ' + r.method + ' ' + r.path],
        [
          'Адрес приёма',
          r.address && r.address !== '0.0.0.0' && r.address !== '::' ? r.address : 'Нет данных',
        ],
        ['Сервис', r.backend || 'Нет данных'],
        ['Ответ приложения', r.upstream ? 'HTTP ' + r.upstream : 'Нет данных'],
      ])}
      ${r.user_agent ? html`<small>Имя получено из User-Agent. Клиент может указать чужое имя.</small>` : ''}
      ${r.path?.includes('…') ? html`<small>Часть пути скрыта, чтобы не сохранять токены и личные данные.</small>` : ''}
      <small
        >IP может принадлежать NAT, VPN или прокси. Определённый адрес сам по себе не подтверждает
        личность.</small
      >
    </div>`,
  );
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
        ${toggle('enabled', 'Собирать обращения на выбранном сервере', policy.enabled)}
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
                  >Сохраняем название программы или бота, которым представился клиент. В режиме
                  Traefik заголовок временно попадает в закрытый журнал прокси. В историю Arivo
                  попадает только распознанное имя.</small
                >`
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
  settingsDrafts.set(el, { node, source, previous, revision: latest.revision });
  el.addEventListener('change', (e) => {
    if (e.target === check) return;
    const lost = Object.keys(resetOptions).filter((k) => previous[k] && !el.elements[k]?.checked);
    check.checked = false;
    note.hidden = !lost.length;
    check.disabled = !lost.length;
    check.required = !!lost.length;
    note.querySelector('[data-clear-options]').textContent =
      'Перестанем сохранять эти сведения · ' + lost.map((k) => resetOptions[k]).join(', ');
    el.querySelector('[type=submit]').textContent = lost.length
      ? 'Сохранить и очистить историю'
      : 'Сохранить';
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
  const reset = Object.keys(resetOptions).some((k) => draft.previous[k] && !settings[k]);
  if (reset && !d.clear_history) throw Error('Подтвердите удаление истории обращений.');
  await mutate(
    'access-log-save',
    {
      settings,
      confirm: true,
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
