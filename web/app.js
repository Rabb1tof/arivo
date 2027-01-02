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
  ReadError,
  readWithin,
} from './client.js';
import { showLogin } from './auth.js';
import {
  languageButton,
  languagePicker,
  restoreLanguage,
  startLanguages,
} from './language-picker.js';
import {
  currentLocale,
  availableLocales,
  resolveLocale,
  phrase,
  joinText,
  setText,
  errorText,
  MessageError,
} from './language.js';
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
import { dashboardPage } from './traefik-dashboard.js';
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
import { serverSelector, updateConnection, nextSection, quickActions } from './server-nav.js';
import { nodeName } from './targets.js';
import { resolvePermissions } from './server-access.js';
import { traffic } from './traffic.js';
import { updates } from './updates.js';
import { software } from './software.js';
import { jobs } from './jobs.js';
import { memberWorkflows } from './member-workflows.js';
import { backups } from './backups.js';
import { requests } from './requests.js';
const routes = {
  components: [phrase('release.components'), software],
  jobs: [phrase('navigation.jobs'), jobs],
  workflows: [phrase('navigation.automation'), memberWorkflows],
  backups: [phrase('navigation.backups'), backups],
  requests: [phrase('navigation.requests'), requests],
  updates: [phrase('navigation.updates'), updates],
  nodes: [phrase('navigation.servers'), nodes],
  infrastructure: [phrase('navigation.infrastructure'), infrastructure],
  'ssh-users': [phrase('navigation.ssh'), sshUsers],
  'linux-users': [phrase('navigation.linux'), linuxAccounts],
  integrations: [phrase('navigation.integrations'), integrations],
  alerts: [phrase('navigation.alerts'), alerts],
  deliveries: [phrase('navigation.delivery_log'), deliveries],
  cleanup: [phrase('navigation.maintenance'), cleanup],
  domains: [phrase('navigation.domains'), domains],
  projects: [phrase('navigation.projects'), projects],
  placement: [phrase('navigation.placement'), placements],
  project: [phrase('navigation.project'), project],
  'compose-link': [phrase('navigation.external_compose'), composeCard],
  deploy: [phrase('navigation.new_project'), editor],
  templates: [phrase('navigation.templates'), templates],
  'edit-project': [phrase('navigation.instance_settings'), editor],
  fork: [phrase('navigation.new_instance'), editor],
  branches: [phrase('navigation.instances'), project],
  'project-logs': [phrase('navigation.logs'), project],
  dependencies: [phrase('navigation.dependencies'), project],
  'project-metrics': [phrase('navigation.metrics'), project],
  services: [phrase('navigation.services'), services],
  workload: [phrase('navigation.service_status'), workload],
  security: [phrase('navigation.security'), security],
  logs: [phrase('navigation.logs'), logs],
  journal: [phrase('navigation.system_log'), journal],
  'panel-logs': [phrase('navigation.arivo_log'), panelLogs],
  overview: [phrase('navigation.overview'), overview],
  monitor: [phrase('overview.monitor'), overview],
  availability: [phrase('overview.availability'), overview],
  events: [phrase('log.title'), activity],
  traffic: [phrase('navigation.network'), traffic],
  ports: [phrase('navigation.ports'), ports],
  proxy: [phrase('navigation.proxy'), proxy],
  'traefik-dashboard': [phrase('dashboard.title'), dashboardPage],
  settings: [phrase('navigation.settings'), accountSettings],
  appearance: [phrase('navigation.appearance'), appearance],
  addresses: [phrase('navigation.addresses'), addresses],
  'metric-settings': [phrase('navigation.retention'), metricsSettings],
  usage: [phrase('navigation.usage'), usage],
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
  'traefik-dashboard': 'traffic',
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
    phrase('navigation.network'),
    [
      ['traffic', phrase('navigation.traffic')],
      ['domains', phrase('navigation.https')],
      ['ports', phrase('navigation.ports')],
      ['proxy', phrase('navigation.proxy')],
    ],
  ],
  [
    phrase('navigation.settings'),
    [
      ['settings', phrase('navigation.access')],
      ['addresses', phrase('navigation.addresses')],
      ['appearance', phrase('navigation.appearance')],
      ['metric-settings', phrase('navigation.metrics')],
      ['usage', phrase('navigation.load')],
    ],
  ],
  [
    phrase('navigation.projects'),
    [
      ['projects', phrase('navigation.projects')],
      ['placement', phrase('navigation.placement')],
    ],
  ],
  [
    phrase('log.title'),
    [
      ['events', phrase('overview.events')],
      ['requests', phrase('navigation.requests')],
      ['security', phrase('navigation.activity')],
      ['journal', phrase('navigation.system_log')],
      ['panel-logs', phrase('navigation.arivo_log')],
      ['deliveries', phrase('navigation.deliveries')],
    ],
  ],
  [
    phrase('navigation.maintenance'),
    [
      ['cleanup', phrase('navigation.disks')],
      ['updates', phrase('navigation.updates')],
      ['jobs', phrase('navigation.jobs')],
      ['backups', phrase('navigation.backups')],
    ],
  ],
  [
    phrase('inbox.title'),
    [
      ['alerts', phrase('navigation.alerts')],
      ['integrations', phrase('navigation.integrations')],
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
  interruptedRead = false,
  accessDenied = false,
  controller,
  stopStream,
  resumeStream,
  dispose;
const alive = () => signedIn() && !document.hidden;
const mark = () =>
  html`<button
    class="wordmark"
    data-action="go"
    data-id="overview"
    aria-label="${phrase('navigation.home')}"
  >
    <img src="/panel.svg" alt="" class="serverArt" /><span class="plainArivo">Arivo</span>
  </button>`;
function railButton() {
  return html`<button
    class="ghost railButton"
    aria-label="${theme.slim ? phrase('navigation.expand') : phrase('navigation.collapse')}"
    aria-controls="side"
    aria-expanded="${String(!theme.slim)}"
    data-action="rail"
    title="${theme.slim ? phrase('navigation.expand') : phrase('navigation.collapse')}"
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
        ${mark()}${railButton()}${iconButton('menu', phrase('navigation.close'), 'close', '', 'ghost ml mobnav')}
      </div>
      ${serverSelector()}
      ${(isRestricted() ? [['overview', 'settings']] : groups).map((keys) =>
        keys.some((k) => routes[k]) ? html`<div class="navgroup">${keys.map(item)}</div>` : '',
      )}
      <div class="navfoot">
        <button
          class="navitem"
          data-rail="${phrase('navigation.about')}"
          aria-label="${phrase('navigation.about')}"
          data-action="about"
        >
          ${icon('info', 19)}<span class="navCaption">${phrase('navigation.about')}</span>
        </button>
        ${languageButton()}
        <button class="profile" data-action="account" title="${phrase('language.profile')}">
          <div class="avatar">${state.owner.charAt(0).toUpperCase()}</div>
          <div class="trunc">${state.owner}<br /><small>${roleLabel()}</small></div>
        </button>
      </div>`,
  );
  const title =
    current === 'settings'
      ? phrase('navigation.settings')
      : ['overview', 'monitor', 'availability'].includes(state.route)
        ? phrase('navigation.overview')
        : routes[state.route][0];
  const host =
    state.nodes.find((n) => n.id === state.node)?.name || state.snapshot?.host?.name || 'Arivo';
  setText(document.querySelector('title'), joinText(title, ' · ', host, ' · Arivo'));
  const themeSwitch = () =>
    iconButton(
      'theme',
      phrase('navigation.theme'),
      theme.theme === 'dark' ? 'sun' : 'moon',
      '',
      'icon',
    );
  const nodeLink = html`<button
    class="miniNode"
    title="${host}"
    data-action="go"
    data-id="${isRestricted() ? 'overview' : 'nodes'}"
  >
    ${icon('server', 16)}<span class="trunc">${host}</span>
  </button>`;
  paint(
    '#head',
    html`<div class="mobilebar">
        <div class="row">
          ${iconButton('menu', phrase('navigation.menu'), 'list', '', 'ghost mobnav')}${mark()}
        </div>
        <div class="row">${nodeLink}${operationButton()}${bell()}${themeSwitch()}</div>
      </div>
      <div class="pagebar">
        <div class="row headleft">
          <h1>${title}</h1>
          ${bootstrapped && !accessDenied && state.route === 'overview' && !isRestricted() ? quickActions(state.nodes.find((n) => n.id === state.node)) : ''}
        </div>
        <div class="row headright">${nodeLink}${operationButton()}${bell()}${themeSwitch()}</div>
      </div>`,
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
  interruptedRead = false;
  accessDenied = false;
  controller?.abort();
  stopStream?.();
  stopStream = null;
  resumeStream = null;
  dispose?.();
  dispose = null;
  PlotProbe.hide();
  hideTip();
  document.body.classList.remove('open');
}
// Keep a slow read cancellable even when the previous page is inert or
// the server picker is still waiting for the new node's permissions.
function showWait(signal, action) {
  let notice;
  const timer = setTimeout(() => {
    notice = document.createElement('div');
    notice.classList.add('page-wait', 'card', 'spread', 'wrap');
    paint(
      notice,
      html`<span class="break" role="status">${phrase('connection.waiting')}</span>
        ${button(action, phrase('connection.retry'), { symbol: 'rotate' })}`,
    );
    $('#view').before(notice);
  }, 3000);
  const done = () => {
    clearTimeout(timer);
    notice?.remove();
    signal.removeEventListener('abort', done);
  };
  signal.addEventListener('abort', done, { once: true });
  return done;
}

function pageDeadline() {
  // Remote reads normally get 25 s each, sometimes in sequence. Package
  // queries get 220 s and SSH account checks can take 120 s on their own.
  if (
    state.route === 'ssh-users' ||
    (state.route === 'updates' && state.id === 'system') ||
    (state.route === 'components' && state.id === 'install')
  )
    return 240000;
  return 60000;
}

// Only these read-only links name a server explicitly. Retain the exact
// destination in memory through sign-in, never a free-form return URL.
const linkedNode = () =>
  /^#(?:traefik-dashboard|security)\/([a-zA-Z0-9_-]{1,64})$/.exec(location.hash)?.[1] ||
  /^#traefik-dashboard\/(local)\/[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.exec(
    location.hash,
  )?.[1];
let requestedLink = linkedNode() && location.hash;

function bindNodeTarget() {
  if (hasNodeTarget() && history.state?.arivoNode !== state.node)
    history.replaceState({ arivoNode: state.node }, '', location.hash);
}

async function render({ nodesChecked = false, refreshAccess = false } = {}) {
  // A tab can become visible before startup reads finish. Let start() render
  // the latest hash once, without invalidating the in-flight node request.
  if (!signedIn() || !bootstrapped) return;
  reset();
  if ($('#modal').open) close();
  // Going back can revisit an older history entry after a server change.
  const wanted = linkedNode();
  if (wanted && wanted !== state.node && state.nodes.some((n) => n.id === wanted))
    return openNode(wanted, location.hash);
  if (!wanted && history.state?.arivoNode && history.state.arivoNode !== state.node)
    history.replaceState(null, '', '#overview');
  bindNodeTarget();
  const here = generation;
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
      'proxy',
      'traefik-dashboard',
    ].includes(state.route)
  )
    state.route = 'overview';
  state.id = parts[1] || '';
  state.tab = parts[2] || '';
  applyAppearance();
  // Reload privileges before restoring shortcuts on a retry or after
  // selecting an offline server. A metric cannot establish permissions.
  const checkAccess =
    !nodesChecked &&
    (refreshAccess || state.nodes.some((n) => n.id === state.node && n.online === false));
  if (checkAccess) bootstrapped = false;
  navigation();
  const target = $('#view');
  target.setAttribute('aria-busy', 'true');
  // A finished task can reach the dock before its new project snapshot.
  // Keep the old page visible, but never let it accept another decision.
  // paint() replaces these children on both success and failure.
  for (const section of target.children) section.inert = true;
  if (checkAccess) return start(refreshAccess === 'permissions');
  controller = new AbortController();
  const { signal } = controller;
  const done = showWait(signal, 'retry');
  try {
    const read =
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
        'proxy',
        'traefik-dashboard',
      ].includes(state.route)
        ? memberPage
        : routes[state.route][1];
    const result = await readWithin(controller, pageDeadline(), read);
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
        setText(alert, phrase('connection.stale'));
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
    if (result.update) {
      resumeStream = () => {
        if (stopStream || !alive() || signal.aborted) return;
        watchAge(state.snapshot?.ts);
        const source = ['services', 'workload'].includes(state.route)
          ? 'stream?services=1'
          : 'stream';
        const stop = stream(source, update, (error) => {
          if (here === generation && error.status === 403) {
            // Permission loss is not a transient network failure. Discard
            // stale values and wait for an explicit fresh access check.
            accessDenied = true;
            stopStream?.();
            resumeStream = null;
            controller.abort();
            $('#head .quick-actions')?.remove();
            if (result.accessLost) result.accessLost();
            else
              paint(
                target,
                html`<div class="card page-error" role="alert">
                  ${empty(errorText(error), button('retry', phrase('services.recheck')))}
                </div>`,
              );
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
            setText(alert, phrase('connection.lost'));
            result.disconnected?.();
          }, 4200);
        });
        stopStream = () => {
          clearTimeout(expiry);
          clearTimeout(lost);
          lost = undefined;
          stop();
        };
      };
      resumeStream();
    }
  } catch (e) {
    if (here !== generation || !signedIn()) return;
    // Promise.all may have failed while sibling reads are still blocked.
    controller.abort();
    interruptedRead = e instanceof ReadError;
    accessDenied = e.status === 403;
    if (accessDenied) $('#head .quick-actions')?.remove();
    target.removeAttribute('aria-busy');
    paint(
      target,
      html`<div class="card page-error">
        ${empty(errorText(e), html`<div class="actions">${button('retry', phrase('action.retry'), { symbol: 'rotate' })}${!isRestricted() && state.route !== 'nodes' ? button('go', phrase('navigation.to_servers'), { id: 'nodes', symbol: 'server' }) : button('go', phrase('navigation.to_overview'), { id: 'overview' })}</div>`)}
      </div>`,
    );
  } finally {
    done();
  }
}
async function start(probePermissions = false) {
  bootstrapped = false;
  const here = generation;
  controller = new AbortController();
  const { signal } = controller;
  const done = showWait(signal, 'retry-start');
  let loading = true;
  try {
    const activePage = () => loading && !signal.aborted && here === generation && signedIn();
    const access = state.member ? await startupRead('panel/my-access', activePage, signal) : null;
    if (!activePage()) return;
    state.access = access;
    const [nodes, settings] = isRestricted()
      ? [access.nodes, {}]
      : await Promise.all([
          startupRead('panel/nodes', activePage, signal),
          startupRead('panel/settings', activePage, signal),
        ]);
    if (here !== generation || !signedIn()) return;
    state.nodes = nodes;
    state.settings = settings;
    const target = linkedNode();
    let active = nodes.find((n) => n.id === (target || state.node));
    if (!active) {
      // A stale task link must never open the same project on another server.
      if (!target) history.replaceState(null, '', '#overview');
      active = nodes.find((n) => n.local) || nodes[0];
      if (!active && isRestricted()) {
        // A refresh can remove the last assigned server from an open panel.
        $('#side').replaceChildren();
        $('#head').replaceChildren();
        setText($('title'), 'Arivo');
        $('#view').removeAttribute('aria-busy');
        paint(
          '#view',
          empty(
            phrase('account.no_servers'),
            html`<div class="col no-servers">
              ${languagePicker('standalone')}
              <div class="actions">
                ${profileButton()}${button('sign-out', phrase('account.sign_out'))}
              </div>
            </div>`,
          ),
        );
        return;
      }
      if (!active) throw new MessageError(phrase('connection.unavailable'));
    }
    await resolvePermissions(active, signal, probePermissions === true);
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
    // Discard any late reply from the other startup read, including a 401.
    controller.abort();
    interruptedRead = e instanceof ReadError;
    $('#view').removeAttribute('aria-busy');
    paint('#view', empty(errorText(e), button('retry-start', phrase('action.retry'))));
  } finally {
    loading = false;
    done();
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
  // Replace the previous picker, including its pending change handler.
  // A second choice must be able to cancel the first before its reply.
  bootstrapped = false;
  navigation();
  if (fromServers) history.pushState(null, '', hash);
  else history.replaceState(null, '', hash);
  // The fragment alone cannot identify a project across servers. Bind
  // the selection before any pending access check can be interrupted by
  // a reload. start() still checks membership before showing the target.
  bindNodeTarget();
  rememberNode();
  return start();
}

const dirtyView = () =>
  $(
    '#view form[data-edited]:not([data-pending]):not([data-form=request-filters]), #deploy-form[data-dirty]:not([data-pending])',
  );
function requestNode(id, hash, input) {
  const from = state.node;
  const target = state.nodes.find((n) => n.id === id);
  if (input) input.value = from;
  if (!target) {
    toast(phrase('connection.changed'));
    return;
  }
  const dirty = dirtyView();
  if (from !== id && dirty && !$('#modal').open) {
    confirmAction(
      phrase('navigation.switch_ask'),
      phrase('navigation.switch_discard', {
        target: nodeName(target),
        source: nodeName(state.nodes.find((n) => n.id === from)),
      }),
      phrase('navigation.switch'),
      () => {
        if (from !== state.node || !dirty.isConnected)
          throw new MessageError(phrase('navigation.outdated'));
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
function retryStart() {
  reset();
  paint('#view', html`<div class="muted" role="status">${phrase('startup.connecting')}</div>`);
  return start();
}
on('retry-start', retryStart);
window.addEventListener('online', () => {
  // Only resume a failed page read. Never resubmit a form, an authorization
  // failure or a command whose outcome may still be unknown.
  if (!interruptedRead || !alive() || $('#modal').open || dirtyView()) return;
  if (bootstrapped) reloadAccess();
  else retryStart();
});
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
// The loaded HTML identifies this panel even when an agent is selected or
// a newer build is waiting for a reload. Bilingual guides start at 0.19.0-rc.1.
const panelBuild = $('meta[name=arivo-release]')?.content || '';
const release = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-rc\.[1-9]\d*)?$/.exec(panelBuild);
const hasGuide = release && (Number(release[1]) > 0 || Number(release[2]) >= 19);
function updateGuide() {
  const link = $('#panel-guide');
  if (!link) return;
  const locales = availableLocales('panel');
  const fallback = resolveLocale('panel').tag;
  const guide =
    locales.find((l) => l.tag === currentLocale() && l.hasGuide === true) ||
    locales.find((l) => l.tag === fallback);
  if (!guide) return link.remove();
  const suffix = guide.tag === fallback ? '' : '.' + encodeURIComponent(guide.tag);
  link.href = `https://github.com/Rabb1tof/arivo/blob/v${panelBuild}/docs/README${suffix}.md`;
  link.hreflang = guide.tag;
  const language = link.querySelector('bdi');
  language.lang = guide.tag;
  language.textContent = guide.nativeName;
}
window.addEventListener('language-changed', updateGuide);
on('about', () => {
  dialog(
    'Arivo',
    html`<div class="col break panel-about">
      ${mark()}
      <p>${phrase('navigation.about_line')}</p>
      ${/^\d+\.\d+\.\d+[-+.\w]*$/.test(panelBuild) ? html`<b>${panelBuild} · ${panelBuild.split('+')[0].includes('-') ? phrase('release.prerelease') : phrase('release.stable')}</b>` : ''}
      ${
        hasGuide
          ? html`<a
              id="panel-guide"
              class="release-link"
              tabindex="0"
              target="_blank"
              rel="noopener noreferrer"
              ><span>${phrase('navigation.guide')} (<bdi></bdi>)</span> ${icon('external', 15)}</a
            >`
          : ''
      }
      ${
        isRestricted()
          ? ''
          : html`${button('arivo-versions', phrase('navigation.upgrade_all'), { symbol: 'rotate' })}
            ${button('go', phrase('navigation.usage'), { id: 'usage', symbol: 'monitor' })}`
      }
    </div>`,
  );
  updateGuide();
});
on('account-language', () => dialog(phrase('language.display'), languagePicker()));
on('account', () =>
  dialog(
    joinText(roleLabel(), ' · ', state.owner),
    html`<div class="col account-menu">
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
      throw new MessageError(phrase('account.session_changed'));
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
$('#initial-retry')?.remove();
initActions();
watchBuild();
initTasks(() => bootstrapped);
initChoices();
for (const e of ['pointerover', 'focusin']) $('#side').addEventListener(e, showTip);
for (const e of ['pointerout', 'focusout', 'scroll']) $('#side').addEventListener(e, hideTip);
window.addEventListener('resize', hideTip);
window.addEventListener('language-changed', hideTip);
window.addEventListener('hashchange', () => {
  if (!signedIn()) requestedLink = linkedNode() && location.hash;
  if (location.hash.startsWith('#ssh-offer/')) {
    location.reload();
    return;
  }
  scrollTo(0, 0);
  render();
});
window.addEventListener('refresh', render);
window.addEventListener('pageshow', (event) => {
  if (event.persisted && state.route === 'traefik-dashboard') refresh();
});
window.addEventListener('proxy-reconnecting', () =>
  paint('#view', html`<div class="card pad" role="status">${phrase('connection.panel')}</div>`),
);
window.addEventListener('signed-in', () => {
  if (requestedLink && location.hash === '#overview') history.replaceState(null, '', requestedLink);
  requestedLink = null;
  start();
});
window.addEventListener('signed-out', () => {
  requestedLink = null;
  bootstrapped = false;
  reset();
  state.node = 'local';
  showLogin();
});
// Coalesce background work for this view without dismissing a dialog.
function tryRefresh() {
  if (!signedIn() || accessDenied) return;
  refreshPending = document.hidden || $('#modal').open;
  if (!refreshPending && dirtyView()) {
    resumeStream?.();
    return;
  }
  if (!refreshPending) refresh();
}
window.addEventListener('background-refresh', tryRefresh);
$('#modal').addEventListener('close', () => {
  if (refreshPending) tryRefresh();
});
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape' || $('#modal').open) return;
  hideTip();
  if (document.body.classList.contains('open')) {
    document.body.classList.remove('open');
    $('.mobilebar [data-action=menu]')?.focus();
  }
});
document.addEventListener('visibilitychange', () => {
  if (!signedIn()) return;
  if (document.hidden) {
    stopStream?.();
    stopStream = null;
  } else if (
    refreshPending ||
    (!$('#view[aria-busy]') &&
      [
        'overview',
        'monitor',
        'usage',
        'workload',
        'traffic',
        'project',
        'project-metrics',
        'services',
      ].includes(state.route))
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
  if (!openSshOffer()) {
    await restoreLanguage();
    showLogin();
  }
}
on('retry-boot', boot);
boot();
