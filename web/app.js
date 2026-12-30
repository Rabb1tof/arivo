import {
  $,
  html,
  paint,
  form,
  field,
  on,
  onChange,
  button,
  icon,
  iconButton,
  help,
  toast,
  close,
  segmented,
  tabs,
  initActions,
  dialog,
  confirmAction,
  empty,
} from './components.js';
import {
  state,
  auth,
  clearSession,
  signedIn,
  hasNodeTarget,
  go,
  stream,
  refresh,
  rememberNode,
  startupRead,
} from './client.js';
import { showLogin } from './auth.js';
import { languagePicker, startLanguages } from './language-picker.js';
import { currentLocale, availableLocales, phrase, joinText, translated } from './language.js';
import {
  bell,
  refreshBell,
  memberPage,
  isRestricted,
  roleLabel,
  updateBadges,
} from './delegation.js';
import { watchBuild } from './reload.js';
import { ports } from './ports.js';
import { proxy } from './proxy.js';
import { initTasks, watchTasks } from './deployments.js';
import { operationButton } from './operation-center.js';
import { initChoices } from './choices.js';
import { applyAppearance, saveAppearance, theme } from './appearance.js';
import { PlotProbe } from './plot.js';
import { overview, activity, appearance, usage } from './overview.js';
import { accountSettings } from './account.js';
import { addresses, metricsSettings } from './preferences.js';

import { services, workload, security } from './services.js';
import { logs, journal, panelLogs } from './logs.js';
import { projects, project } from './projects.js';
import { composeCard } from './compose-link.js';
import { editor } from './editor.js';
import { templates } from './templates.js';
import { domains } from './domains.js';
import { cleanup } from './cleanup.js';
import { placements } from './placements.js';
import { integrations, alerts, deliveries } from './notifications.js';
import { nodes } from './fleet.js';
import { infrastructure } from './infrastructure.js';
import { sshUsers } from './ssh-users.js';
import { profileButton, openSshOffer } from './ssh-identity.js';
import { linuxAccounts } from './linux-accounts.js';
import { serverSelector, updateConnection, nextSection } from './server-nav.js';
import { nodeName } from './targets.js';
import { accessHelp, accessIssue, resolvePermissions } from './server-access.js';
import { traffic } from './traffic.js';
import { updates } from './updates.js';
import { software } from './software.js';
import { jobs } from './jobs.js';
import { memberWorkflows } from './member-workflows.js';
import { backups } from './backups.js';
import { requests } from './requests.js';
const routes = {
  components: ['Компоненты', software],
  jobs: ['Задания', jobs],
  workflows: ['Автоматизация', memberWorkflows],
  backups: ['Резервные копии', backups],
  requests: ['Обращения', requests],
  updates: ['Обновления', updates],
  nodes: ['Серверы', nodes],
  infrastructure: ['Карта инфраструктуры', infrastructure],
  'ssh-users': ['Доступ SSH', sshUsers],
  'linux-users': ['Пользователи и группы Linux', linuxAccounts],
  integrations: ['Интеграции', integrations],
  alerts: ['Оповещения', alerts],
  deliveries: ['Журнал доставки', deliveries],
  cleanup: ['Обслуживание', cleanup],
  domains: ['Домены', domains],
  projects: ['Проекты', projects],
  placement: ['Размещения', placements],
  project: ['Проект', project],
  'compose-link': ['Внешний Compose', composeCard],
  deploy: ['Новый проект', editor],
  templates: ['Шаблоны приложений', templates],
  'edit-project': ['Настройки инстанса', editor],
  fork: ['Новый инстанс', editor],
  branches: ['Инстансы', project],
  'project-logs': ['Логи', project],
  dependencies: ['Зависимости', project],
  'project-metrics': ['Метрики', project],
  services: ['Сервисы', services],
  workload: ['Состояние и метрики сервиса', workload],
  security: ['Безопасность', security],
  logs: ['Логи', logs],
  journal: ['Логи сервера', journal],
  'panel-logs': ['Логи Arivo', panelLogs],
  overview: ['Обзор', overview],
  monitor: ['Мониторинг', overview],
  availability: ['Доступность', overview],
  events: ['Журнал', activity],
  traffic: ['Сеть', traffic],
  ports: ['Порты', ports],
  proxy: ['Прокси', proxy],
  settings: ['Настройки', accountSettings],
  appearance: ['Оформление', appearance],
  addresses: ['Адреса', addresses],
  'metric-settings': ['Хранение метрик', metricsSettings],
  usage: ['Нагрузка панели', usage],
};
const groups = [
  ['overview', 'nodes', 'projects', 'services'],
  ['traffic', 'cleanup', 'events'],
  ['integrations', 'settings'],
];
const parents = {
  components: 'services',
  jobs: 'cleanup',
  workflows: 'overview',
  backups: 'cleanup',
  requests: 'events',
  infrastructure: 'nodes',
  'ssh-users': 'nodes',
  'linux-users': 'nodes',
  domains: 'traffic',
  security: 'events',
  alerts: 'integrations',
  ports: 'traffic',
  proxy: 'traffic',
  'edit-project': 'projects',
  'project-logs': 'projects',
  dependencies: 'projects',
  'project-metrics': 'projects',
  monitor: 'overview',
  availability: 'overview',
  journal: 'events',
  usage: 'settings',
  appearance: 'settings',
  addresses: 'settings',
  'metric-settings': 'settings',
  'panel-logs': 'events',
  updates: 'cleanup',
  deliveries: 'events',
  project: 'projects',
  'compose-link': 'projects',
  placement: 'projects',
  deploy: 'projects',
  templates: 'projects',
  branches: 'projects',
  config: 'projects',
  fork: 'projects',
  logs: 'services',
  workload: 'services',
};
const sections = [
  [
    'Сеть',
    [
      ['traffic', 'Трафик'],
      ['domains', 'Домены и HTTPS'],
      ['ports', 'Порты'],
      ['proxy', 'Прокси'],
    ],
  ],
  [
    'Настройки',
    [
      ['settings', 'Доступ'],
      ['addresses', 'Адреса'],
      ['appearance', 'Оформление'],
      ['metric-settings', 'Метрики'],
      ['usage', 'Нагрузка'],
    ],
  ],
  [
    'Проекты',
    [
      ['projects', 'Проекты'],
      ['placement', 'Размещения'],
    ],
  ],
  [
    'Журнал',
    [
      ['events', 'События'],
      ['requests', 'Обращения'],
      ['security', 'Входы и действия'],
      ['journal', 'Логи сервера'],
      ['panel-logs', 'Логи Arivo'],
      ['deliveries', 'Доставка'],
    ],
  ],
  [
    'Обслуживание',
    [
      ['cleanup', 'Диски и очистка'],
      ['updates', 'Обновления'],
      ['jobs', 'Задания'],
      ['backups', 'Резервные копии'],
    ],
  ],
  [
    'Уведомления',
    [
      ['alerts', 'Оповещения'],
      ['integrations', 'Интеграции'],
    ],
  ],
];
function sectionLinks() {
  if (isRestricted()) return '';
  const group = sections.find(([, items]) => items.some(([route]) => route === state.route));
  if (!group) return '';
  return html`<div class="section-links">${tabs(group[0], group[1], state.route)}</div>`;
}
let generation = 0,
  bootstrapped = false,
  refreshPending = false,
  controller,
  stopStream,
  dispose;
const alive = () => signedIn() && !document.hidden;
const mark = () =>
  html`<button class="wordmark" data-action="go" data-id="overview" aria-label="Arivo · Обзор">
    <img src="/panel.svg" alt="" class="serverArt" /><span class="plainArivo">Arivo</span>
  </button>`;
function railButton() {
  return html`<button
    class="ghost railButton"
    aria-label="${theme.slim ? 'Развернуть меню' : 'Свернуть меню'}"
    aria-controls="side"
    aria-expanded="${String(!theme.slim)}"
    data-action="rail"
    title="${theme.slim ? 'Развернуть меню' : 'Свернуть меню'}"
  >
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.75"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      <rect x="3" y="4" width="18" height="16" rx="3" />
      <path d="M9 4V20" />
      <path class="railArrow" d="M14 9L17 12L14 15" />
    </svg>
  </button>`;
}
function navigation() {
  const group = parents[state.route] || state.route;
  const current = isRestricted() && group === 'nodes' ? 'overview' : group;
  const item = (k) => {
    if (!routes[k]) return '';
    const name = routes[k][0];
    return html`<button
      aria-label="${name}"
      data-rail="${name}"
      class="navitem ${current === k ? 'active' : ''}"
      ${current === k ? html`aria-current="page"` : ''}
      data-action="go"
      data-id="${k}"
    >
      ${icon(k, 19)}<span class="navCaption">${name}</span>
    </button>`;
  };
  paint(
    '#side',
    html`<div class="brand">
        ${mark()}${railButton()}${iconButton('menu', 'Закрыть меню', 'close', '', 'ghost ml mobnav')}
      </div>
      ${serverSelector()}
      ${(isRestricted() ? [['overview', 'settings']] : groups).map((keys) =>
        keys.some((k) => routes[k]) ? html`<div class="navgroup">${keys.map(item)}</div>` : '',
      )}
      <div class="navfoot">
        <button class="navitem" data-rail="О панели" aria-label="О панели" data-action="about">
          ${icon('info', 19)}<span class="navCaption">О панели</span>
        </button>
        <button
          class="navitem"
          data-rail="${phrase('language.display')}"
          aria-label="${phrase('language.display')}"
          data-action="account-language"
        >
          ${icon('language', 19)}<span
            class="navCaption"
            lang="${currentLocale()}"
            data-current-language
            >${availableLocales('panel').find((l) => l.tag === currentLocale())?.nativeName}</span
          >
        </button>
        <button class="profile" data-action="account" title="${phrase('language.profile')}">
          <div class="avatar">${state.owner.charAt(0).toUpperCase()}</div>
          <div class="trunc">${state.owner}<br /><small>${roleLabel()}</small></div>
        </button>
      </div>`,
  );
  const title =
    current === 'settings'
      ? 'Настройки'
      : ['overview', 'monitor', 'availability'].includes(state.route)
        ? 'Обзор'
        : routes[state.route][0];
  const host =
    state.nodes.find((n) => n.id === state.node)?.name || state.snapshot?.host?.name || 'Arivo';
  document.title = title + ' · ' + host + ' · Arivo';
  const themeSwitch = () =>
    iconButton('theme', 'Сменить тему', theme.theme === 'dark' ? 'sun' : 'moon', '', 'icon');
  const mode = segmented(
    'Вид обзора',
    'mode',
    [
      ['overview', 'Графики', 'overview'],
      ['panorama', 'Панорама', 'scenic'],
      ['compact', 'Таблица', 'table'],
    ],
    state.mode,
    'mode',
  );
  const nodeLink = html`<button
    class="miniNode"
    title="${host}"
    data-action="go"
    data-id="${isRestricted() ? 'overview' : 'nodes'}"
  >
    ${icon('server', 16)}<span class="trunc">${host}</span>
  </button>`;
  const selectedNode = state.nodes.find((n) => n.id === state.node);
  const permissions = selectedNode?.snapshot?.privileges?.enabled;
  const sshIssue = accessIssue(permissions?.includes('ssh') ? 'ssh' : 'ssh-admin');
  const gitIssue = accessIssue('connections');
  const quick =
    state.route === 'overview' && !isRestricted()
      ? html`<div class="starter-actions actions" aria-label="Быстрые действия">
          ${button('arivo-versions', 'Обновить Arivo', { symbol: 'rotate' })}
          ${state.serverTools ? html`<span class="row g6">${button('find-linux-key', 'SSH-ключ пользователя Linux', { symbol: 'terminal', disabled: !!sshIssue })}${accessHelp(sshIssue, 'Ключ пользователя Linux')}</span>` : ''}
          <span class="row g6"
            >${button('deploy-key', 'Ключ репозитория Git', { symbol: 'branch', disabled: !!gitIssue })}${accessHelp(gitIssue, 'Подключение Git')}</span
          >
          ${!state.member ? button('manage-api', 'Ключи API и MCP', { symbol: 'lock' }) : ''}
          ${!state.serverTools ? html`<small class="break">${host} · Для настроек SSH обновите панель и агент.</small>` : ''}
        </div>`
      : '';
  paint(
    '#head',
    html`<div class="mobilebar">
        <div class="row">${iconButton('menu', 'Меню', 'list', '', 'ghost mobnav')}${mark()}</div>
        <div class="row">${nodeLink}${operationButton()}${bell()}${themeSwitch()}</div>
      </div>
      <div class="pagebar">
        <div class="row headleft">
          <h1>${title}</h1>
        </div>
        <div class="row headright">
          ${state.route === 'overview' && !isRestricted() ? mode : ''}${nodeLink}${operationButton()}${bell()}${themeSwitch()}
        </div>
      </div>
      ${quick}`,
  );
  updateBadges();
}
let tip;
function hideTip() {
  if (tip) tip.hidden = true;
}
function showTip(event) {
  const button = event.target.closest?.('[data-rail]');
  if (
    !button ||
    !theme.slim ||
    !matchMedia('(min-width:981px)').matches ||
    event.pointerType === 'touch'
  )
    return;
  if (!tip) {
    tip = document.createElement('div');
    tip.className = 'railTip';
    document.body.append(tip);
  }
  const b = button.getBoundingClientRect();
  tip.textContent = button.dataset.rail;
  tip.style.top = b.top + b.height / 2 + 'px';
  tip.hidden = false;
}
function reset() {
  generation++;
  refreshPending = false;
  controller?.abort();
  stopStream?.();
  stopStream = null;
  dispose?.();
  dispose = null;
  PlotProbe.hide();
  hideTip();
  document.body.classList.remove('open');
}
async function render({ nodesChecked = false, refreshAccess = false } = {}) {
  // A tab can become visible before startup reads finish. Let start() render
  // the latest hash once, without invalidating the in-flight node request.
  if (!signedIn() || !bootstrapped) return;
  reset();
  if ($('#modal').open) close();
  // Going back can revisit an older history entry after a server change.
  if (history.state?.arivoNode && history.state.arivoNode !== state.node)
    history.replaceState(null, '', '#overview');
  if (hasNodeTarget()) history.replaceState({ arivoNode: state.node }, '', location.hash);
  const here = generation;
  controller = new AbortController();
  const { signal } = controller;
  const parts = location.hash
    .slice(1)
    .split('/')
    .map((p) => {
      try {
        return decodeURIComponent(p);
      } catch {
        return '';
      }
    });
  if (parts[0] === 'ssh-users' && parts[1] === '@linux') parts.splice(0, 2, 'linux-users');
  const route = parts[0] || 'overview';
  if (['panorama', 'compact'].includes(route)) state.mode = route;
  state.route = Object.hasOwn(routes, route) ? route : 'overview';
  if (
    isRestricted() &&
    ![
      'overview',
      'settings',
      'project-metrics',
      'project-logs',
      'services',
      'workload',
      'logs',
      'requests',
      'infrastructure',
      'ssh-users',
      'linux-users',
      'workflows',
      'backups',
    ].includes(state.route)
  )
    state.route = 'overview';
  state.id = parts[1] || '';
  state.tab = parts[2] || '';
  applyAppearance();
  navigation();
  const target = $('#view');
  target.setAttribute('aria-busy', 'true');
  // A finished task can reach the dock before its new project snapshot.
  // Keep the old page visible, but never let it accept another decision.
  // paint() replaces these children on both success and failure.
  for (const section of target.children) section.inert = true;
  // Refresh owner privileges from nodes and member grants from my-access
  // on an explicit retry, never from a late metric.
  if (
    !nodesChecked &&
    (refreshAccess || state.nodes.some((n) => n.id === state.node && n.online === false))
  )
    return start(refreshAccess === 'permissions');
  try {
    const result = await (
      isRestricted() &&
        ![
          'settings',
          'services',
          'workload',
          'logs',
          'requests',
          'infrastructure',
          'ssh-users',
          'linux-users',
          'workflows',
          'backups',
        ].includes(state.route)
        ? memberPage
        : routes[state.route][1]
    )(signal);
    if (here !== generation || !signedIn()) return;
    paint(
      target,
      html`<div class="offline" role="status" id="connection" hidden></div>
        ${sectionLinks()}${result.view}`,
    );
    dispose = result.dispose;
    target.removeAttribute('aria-busy');
    result.mount?.();
    let lost, expiry;
    const watchAge = (ts) => {
      clearTimeout(expiry);
      const alert = $('#connection');
      const stale = () => {
        if (here !== generation || !alive()) return;
        state.online = false;
        updateConnection(false);
        alert.hidden = false;
        alert.textContent = 'Данные устарели. Проверяем подключение…';
        result.disconnected?.();
      };
      // SSE keep-alive comments can continue while the collector is stuck.
      const age = ts ? Math.max(0, Date.now() - ts * 1000) : 0;
      if (age >= 35000) return stale();
      state.online = true;
      updateConnection(true);
      alert.hidden = true;
      expiry = setTimeout(stale, 35000 - age);
    };
    const update = (s) => {
      if (here !== generation || !s?.ts) return;
      clearTimeout(lost);
      lost = undefined;
      state.snapshot = s;
      watchAge(s.ts);
      result.update?.(s);
    };
    if (result.update && alive()) {
      watchAge(state.snapshot?.ts);
      const source = ['services', 'workload'].includes(state.route)
        ? 'stream?services=1'
        : 'stream';
      const stop = stream(source, update, (error) => {
        if (here === generation && error.status === 403 && result.accessLost) {
          stopStream?.();
          result.accessLost();
          return;
        }
        // A reload closes the old stream before the document goes away.
        // Allow one reconnect. Repeated failures must not postpone the warning.
        if (lost || here !== generation || document.hidden) return;
        lost = setTimeout(() => {
          if (here !== generation || signal.aborted || document.hidden) return;
          clearTimeout(expiry);
          state.online = false;
          updateConnection(false);
          const alert = $('#connection');
          alert.hidden = false;
          alert.textContent = 'Связь с сервером потеряна. Переподключение…';
          result.disconnected?.();
        }, 4200);
      });
      stopStream = () => {
        clearTimeout(expiry);
        clearTimeout(lost);
        stop();
      };
    }
  } catch (e) {
    if (signal.aborted || !signedIn()) return;
    target.removeAttribute('aria-busy');
    paint(
      target,
      html`<div class="card page-error">
        ${empty(e.message, html`<div class="actions">${button('retry', 'Повторить', { symbol: 'rotate' })}${!isRestricted() && state.route !== 'nodes' ? button('go', 'К серверам', { id: 'nodes', symbol: 'server' }) : button('go', 'К обзору', { id: 'overview' })}</div>`)}
      </div>`,
    );
  }
}
async function start(probePermissions = false) {
  bootstrapped = false;
  const here = generation;
  let loading = true;
  try {
    const activePage = () => loading && here === generation && signedIn();
    const access = state.member ? await startupRead('panel/my-access', activePage) : null;
    if (!activePage()) return;
    state.access = access;
    const [nodes, settings] = isRestricted()
      ? [access.nodes, {}]
      : await Promise.all([
          startupRead('panel/nodes', activePage),
          startupRead('panel/settings', activePage),
        ]);
    if (here !== generation || !signedIn()) return;
    state.nodes = nodes;
    state.settings = settings;
    let active = nodes.find((n) => n.id === state.node);
    if (!active) {
      // A stale task link must never open the same project on another server.
      history.replaceState(null, '', '#overview');
      active = nodes.find((n) => n.local) || nodes[0];
      if (!active && isRestricted()) {
        $('#view').removeAttribute('aria-busy');
        paint(
          '#view',
          empty(
            phrase('account.no_servers'),
            html`<div class="col">
              ${languagePicker()}
              <div class="actions">
                ${profileButton()}${button('sign-out', phrase('account.sign_out'))}
              </div>
            </div>`,
          ),
        );
        return;
      }
      if (!active) throw Error('Сервер недоступен');
    }
    await resolvePermissions(active, controller?.signal, probePermissions === true);
    if (!activePage()) return;
    state.node = active.id;
    rememberNode();
    state.snapshot = active.snapshot;
    if (!isRestricted()) await watchTasks();
    if (here !== generation || !signedIn()) return;
    bootstrapped = true;
    refreshBell();
    await render({ nodesChecked: true });
  } catch (e) {
    if (here !== generation || !signedIn()) return;
    $('#view').removeAttribute('aria-busy');
    paint('#view', empty(e.message, button('retry-start', 'Повторить')));
  } finally {
    loading = false;
  }
}
function openNode(id, hash = '#overview') {
  if (state.node !== id) window.dispatchEvent(new Event('server-changing'));
  const fromServers = state.route === 'nodes' && hash !== '#nodes';
  reset();
  if ($('#modal').open) close();
  const view = $('#view');
  view.replaceChildren();
  view.setAttribute('aria-busy', 'true');
  state.node = id;
  state.snapshot = null;
  if (fromServers) history.pushState(null, '', hash);
  else history.replaceState(null, '', hash);
  return start();
}

function requestNode(id, hash, input) {
  const from = state.node;
  const target = state.nodes.find((n) => n.id === id);
  if (input) input.value = from;
  if (!target) {
    toast('Список серверов изменился. Обновите страницу.');
    return;
  }
  const dirty = $(
    '#view form[data-edited]:not([data-pending]):not([data-form=request-filters]), #deploy-form[data-dirty]:not([data-pending])',
  );
  if (from !== id && dirty && !$('#modal').open) {
    confirmAction(
      'Сменить сервер?',
      html`Открыть ${nodeName(target)}? Несохранённые изменения на сервере
      ${nodeName(state.nodes.find((n) => n.id === from))} будут потеряны. Отмените переход, чтобы
      вернуться к форме.`,
      'Сменить сервер',
      () => {
        if (from !== state.node || !dirty.isConnected)
          throw Error('Страница изменилась. Выберите сервер заново.');
        return openNode(id, hash);
      },
    );
    return;
  }
  return openNode(id, hash);
}

window.addEventListener('task-open', ({ detail }) =>
  requestNode(
    detail.node,
    '#' +
      detail.route +
      (detail.id ? '/' + encodeURIComponent(detail.id) : '') +
      (detail.tab ? '/' + encodeURIComponent(detail.tab) : ''),
  ),
);
window.addEventListener('server-list-changed', () => {
  if (signedIn() && state.route === 'nodes') navigation();
});
const reloadAccess = () => render({ refreshAccess: true });
on('retry', reloadAccess);
on('refresh-limits', () => render({ refreshAccess: 'permissions' }));
on('ssh-reload', reloadAccess);
on('retry-start', start);
on('go', (page) => go(page));
on('menu', () => document.body.classList.toggle('open'));
on('mode', (mode) => {
  state.mode = theme.mode = mode;
  saveAppearance();
  history.replaceState(null, '', '#' + mode);
  refresh();
});
on('rail', () => {
  theme.slim = !theme.slim;
  hideTip();
  saveAppearance();
  navigation();
  window.dispatchEvent(new Event('resize'));
});
on('about', () => {
  const version =
    state.nodes.find((n) => n.local)?.version ||
    document.querySelector('meta[name=arivo-release]')?.content;
  dialog(
    'Arivo',
    html`<div class="col">
      ${mark()}
      <p>Less overhead. More control.</p>
      ${/^\d+\.\d+\.\d+/.test(version) ? html`<b>${version} · ${version.split('+')[0].includes('-') ? 'Предрелиз' : 'Стабильный выпуск'}</b>` : ''}
      ${
        isRestricted()
          ? ''
          : html`${button('arivo-versions', 'Обновить Arivo · панель и агенты', { symbol: 'rotate' })}
            ${button('go', 'Нагрузка панели', { id: 'usage', symbol: 'monitor' })}`
      }
    </div>`,
  );
});
on('account-language', () => dialog(phrase('language.profile'), languagePicker()));
on('account', () =>
  dialog(
    joinText(roleLabel(), ' · ', state.owner),
    html`<div class="col">
      ${languagePicker()}
      ${button('go', phrase('account.access'), { id: 'settings', symbol: 'lock' })}
      ${profileButton()}
      ${button('sign-out', phrase('account.sign_out'))}${button('sign-out', state.member ? phrase('account.sign_out_all') : phrase('account.end_sessions'), { id: 'all', kind: 'danger' })}
    </div>`,
  ),
);
on('sign-out', async (what) => {
  const account = state.owner,
    member = state.member;
  const exit = async () => {
    if (!signedIn() || account !== state.owner || member !== state.member)
      throw Error(translated('account.session_changed'));
    await auth('logout', { all: what === 'all' });
    clearSession();
  };
  if (what !== 'all') return exit();
  confirmAction(
    member ? phrase('account.end_everywhere_prompt') : phrase('account.end_panel_prompt'),
    html`${member ? phrase('account.end_everywhere_effect', { account }) : phrase('account.end_panel_effect')}
    ${phrase('account.end_warning')}`,
    member ? phrase('account.end_everywhere') : phrase('account.end_all'),
    exit,
  );
});
on('switch-node', (id) => requestNode(id, '#overview'));
onChange('node', (id, el) =>
  requestNode(
    id,
    nextSection(
      state.nodes.find((n) => n.id === id),
      isRestricted(),
    ),
    el,
  ),
);
initActions();
watchBuild();
initTasks(() => bootstrapped);
initChoices();
for (const e of ['pointerover', 'focusin']) $('#side').addEventListener(e, showTip);
for (const e of ['pointerout', 'focusout', 'scroll']) $('#side').addEventListener(e, hideTip);
window.addEventListener('resize', hideTip);
window.addEventListener('hashchange', () => {
  if (location.hash.startsWith('#ssh-offer/')) {
    location.reload();
    return;
  }
  scrollTo(0, 0);
  render();
});
window.addEventListener('refresh', render);
window.addEventListener('proxy-reconnecting', () =>
  paint('#view', html`<div class="card pad" role="status">Восстанавливаем связь с панелью…</div>`),
);
window.addEventListener('signed-in', start);
window.addEventListener('signed-out', () => {
  reset();
  state.node = 'local';
  showLogin();
});
// Coalesce background work for this view without dismissing a dialog.
function tryRefresh() {
  if (!signedIn()) return;
  refreshPending = document.hidden || $('#modal').open;
  if (!refreshPending) refresh();
}
window.addEventListener('background-refresh', tryRefresh);
$('#modal').addEventListener('close', () => {
  if (refreshPending) tryRefresh();
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    hideTip();
    document.body.classList.remove('open');
  }
});
document.addEventListener('visibilitychange', () => {
  if (!signedIn()) return;
  if (document.hidden) {
    stopStream?.();
    stopStream = null;
  } else if (
    refreshPending ||
    [
      'overview',
      'monitor',
      'usage',
      'workload',
      'traffic',
      'project',
      'project-metrics',
      'services',
    ].includes(state.route)
  )
    tryRefresh();
});
applyAppearance();
async function boot() {
  try {
    await startLanguages();
  } catch {
    paint(
      '#view',
      empty(
        'Could not load the interface. Check your connection and try again.',
        button('retry-boot', 'Try again', { symbol: 'rotate' }),
      ),
    );
    return;
  }
  if (!openSshOffer()) showLogin();
}
on('retry-boot', boot);
boot();
