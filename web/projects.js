import { setText, phrase, MessageError, joinText, eventCaption } from './language.js';
import { percentage, listText } from './format.js';
import { instanceState } from './instance-state.js';
import { instanceImages, loadImageOffers } from './template-update.js';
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
  stamp,
  card,
  confirmAction,
  toast,
} from './components.js';
import { state, call, mutate, go, refresh } from './client.js';
import { stopMessage } from './infrastructure.js';
import { nodeName, unavailable } from './targets.js';
import { accessIssue, accessNote, accessHelp, accessNode } from './server-access.js';
import { projectJournal, logStorage } from './logs.js';
import { addresses, publication, serviceLink } from './publication.js';
import { serverProxy } from './proxy.js';
import { projectRouting } from './node-routes.js';
import { protection, readProtection } from './launch-impact.js';
import { deploying, pending, currentTask, taskBadge, submitTask } from './deployments.js';
import { busyProjectNotice, pendingRemovals, removeButton } from './instance-removal.js';
import { checkPublication } from './firewall.js';
import { detailChart, draw, addPoint, rangePicker } from './charts.js';

export const methods = {
  docker: 'Docker',
  compose: 'Docker Compose',
  systemd: phrase('project.native'),
};
const symbols = { docker: 'projects', compose: 'layers', systemd: 'terminal' };
const frozenRecipe = (p) =>
  !p.template_images &&
  p.template &&
  p.template !== 'plainstats' &&
  p.template_hash &&
  p.runtime?.release &&
  accessNode(state.node)?.template_image_tags === true;
const usesTemplateImages = (p) =>
  p.template_images?.enabled === true || typeof p.image_tag === 'string' || frozenRecipe(p);
function selectedVersion(p, format) {
  if (p.runtime?.recovery === 'replace') return phrase('project.version_unknown');
  if (usesTemplateImages(p)) {
    const version = p.template_images?.app_version;
    return typeof version === 'string' &&
      version.length <= 90 &&
      !/\p{Cc}/u.test(version) &&
      version.trim()
      ? version.trim()
      : phrase('fleet.unknown');
  }
  return format ? format(p.version) : p.version;
}
const route = (p) =>
  addresses(p)[0] ||
  (p.direct && p.local_port && !p.publish
    ? phrase('project.local', { port: String(p.local_port) })
    : p.port
      ? phrase('project.no_address')
      : phrase('project.no_http'));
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
  if (!items.length) return html`<div class="card">${empty(phrase('project.empty'))}</div>`;
  return html`${newDeployments(items)}
    <div class="table card">
      <table>
        <thead>
          <tr>
            <th style="width:27%">${phrase('navigation.project')}</th>
            <th class="statcol">${phrase('software.status')}</th>
            <th class="sm-hide">${phrase('project.type')}</th>
            <th class="desktop">CPU</th>
            <th class="desktop">${phrase('common.ram')}</th>
            <th class="tablet-hide app-address">${phrase('jail.address')}</th>
            <th style="width:58px" aria-label="${phrase('fleet.managed')}"></th>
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
                        >${selectedVersion(p, shortReference)} · ${p.instance}</small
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
                <td>
                  ${iconButton('project', phrase('project.manage', { name: p.project }), 'more', p.id, 'ghost')}
                </td>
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
    setText(row.querySelector('[data-usage=cpu]'), percentage(u.cpu, 2));
    setText(row.querySelector('[data-usage=ram]'), bytes(u.ram));
  }
}
function instanceStatus(p) {
  const task = deploying(p.id);
  if (task) return taskBadge(task);
  if (p.runtime?.busy === true) return html`<small class="break">${phrase('first.wait')}</small>`;
  const current = instanceState(p);
  if (current === 'unknown') return html`<span class="tag">${phrase('state.no_data')}</span>`;
  if (current === 'recovery')
    return html`<span class="tag"
      >${p.runtime.recovery === 'stop' ? phrase('project.stop_unknown') : p.runtime.recovery === 'start' ? phrase('project.start_interrupted') : p.runtime.recovery === 'replace' ? phrase('project.release_interrupted') : phrase('project.check_publication')}</span
    >`;
  return status(current === 'running');
}
function instanceRow(p, last) {
  const removable = p.runtime?.busy !== true && instanceState(p) !== 'recovery';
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
        >${methods[p.method]} · ${selectedVersion(p, shortReference)}</small
      >
    </div>
    <div class="actions">
      ${serviceLink(p)}${button('project-logs', phrase('navigation.logs'), { id: p.id, symbol: 'list' })}${iconButton('edit-project', phrase('navigation.settings'), 'settings', p.id)}${removable ? removeButton(p.id, { compact: true, last }) : ''}${iconButton('project', phrase('docker.open_instance'), 'more', p.id, 'ghost')}
    </div>
  </div>`;
}
export async function projects(signal) {
  const [items, links] = await Promise.all([call('projects', {}, signal), composeLinks(signal)]);
  const interrupted = await pendingRemovals(signal);
  const busy = items.some((p) => p.runtime?.busy === true);
  const names = [...new Set(items.map((i) => i.project))];
  const blocks = names.map((name) => {
    const list = items.filter((p) => p.project === name);
    const main = list.find((p) => p.instance === 'prod') || list[0];
    return html`<section class="card pad">
      <div class="spread wrap">
        <button class="row projectTitle" data-action="project" data-id="${main.id}">
          ${badge(symbols[main.method])}<b>${name}</b></button
        >${button('branches', phrase('project.count', { count: list.length }), { id: main.id, symbol: 'branch' })}
      </div>
      ${list.map((p) => instanceRow(p, list.length === 1))}
    </section>`;
  });
  return {
    view: html`${heading(busy ? phrase('navigation.instances') : phrase('project.running', { count: items.filter((i) => instanceState(i) === 'running').length, total: items.length }), html`<div class="actions">${button('go', phrase('software.templates'), { id: 'templates', symbol: 'overview' })}${primary('go', phrase('action.deploy'), 'plus', 'deploy')}</div>`)}
      <div class="col">
        ${busy ? busyProjectNotice() : ''}
        ${interrupted}${newDeployments(items)}${linkedCards(links)}${items.length || links?.length || pending().length || interrupted ? blocks : empty(phrase('project.create'))}
      </div>`,
  };
}
export function header(p, all, tab) {
  const instances = all.filter((e) => e.project === p.project);
  return html`<section class="projectHeader">
    <div class="project-toolbar">
      <div class="project-identity row wrap">
        <button class="row projectTitle" data-action="project" data-id="${p.id}">
          ${badge(symbols[p.method])}<b>${p.project}</b></button
        >${instanceStatus(p)}
      </div>
      ${select(
        'instance',
        phrase('common.instance'),
        instances.map((v) => [v.id, v.instance + (v.branch ? ' · ' + v.branch : '')]),
        p.id,
        'switch-instance',
      )}
      <div class="actions">
        ${state.accessVersion >= 7 && tab === 'project' && p.template && p.domains?.length && (!state.member || state.access?.role === 'owner') ? '' : serviceLink(p)}
        ${button('go', phrase('audit.all_projects'), { id: 'projects', symbol: 'projects' })}
      </div>
    </div>
    <nav class="switchView projectTabs">
      ${[
        ['project', phrase('overview.summary')],
        ['branches', phrase('project.count', { count: instances.length })],
        ['project-logs', phrase('services.all_logs')],
        ['project-metrics', phrase('navigation.metrics')],
        ['edit-project', phrase('navigation.settings')],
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
    phrase('project.history'),
    events.length
      ? html`<div class="col" id="release-history">
          ${events.map(
            (event) =>
              html`<div class="list-row">
                ${badge(event.outcome === 'failed' ? 'alerts' : 'events', event.outcome === 'failed' ? 'gold' : 'blue')}
                <div class="grow break">
                  <b>${eventCaption(event) || event.message}</b>
                  ${event.reason ? html`<small>${event.reason}</small>` : ''}
                  <small
                    >${event.actor === 'git' ? 'Git' : phrase('auth.owner')} ·
                    ${stamp(event.ts)}</small
                  >
                </div>
                ${status(event.outcome === 'done', phrase('release.done'), phrase('state.failed'))}
              </div>`,
          )}
        </div>`
      : empty(phrase('ssh_users.no_activity')),
  );
});

function control(p, last) {
  if (p.runtime?.busy === true) return busyProjectNotice();
  const reason = accessIssue('app-deploy');
  if (reason)
    return html`<div class="col">
      ${accessNote(reason)}${reason.kind === 'policy' && (p.repo || p.method !== 'systemd') ? html`<div>${button('check-project', phrase('release.check'), { id: p.id, symbol: 'rotate' })}</div>` : ''}
    </div>`;
  const task = deploying(p.id);
  if (task)
    return html`<small
      >${task.operation === 'deploy' ? phrase('project.updating') : phrase('project.automatic')}</small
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
        ? phrase('project.unknown')
        : p.runtime.recovery === 'stop'
          ? phrase('project.verify_stop')
          : p.runtime.recovery === 'start'
            ? phrase('project.verify_start')
            : p.runtime.recovery === 'replace'
              ? phrase('project.verify_switch')
              : phrase('project.publication');
    return html`<div class="col" role="status">
      <small>${message}</small>
      ${current === 'recovery' && !supported ? html`<small>${phrase('project.upgrade')}</small>` : ''}
      <div class="actions">
        ${
          current === 'unknown' || !supported
            ? button('reload-project', phrase('ssh_key.again'), { symbol: 'rotate' })
            : button('reconcile', phrase('project.reconcile'), {
                id,
                symbol: 'rotate',
                kind: 'primary',
              })
        }
        ${button('stop', phrase('action.stop'), { id, symbol: 'pause', kind: 'danger' })}
      </div>
    </div>`;
  }
  return html`<div class="actions">
    ${
      p.template && p.template !== 'plainstats' && state.accessVersion >= 3
        ? primary(
            'recipe-review',
            phrase(usesTemplateImages(p) ? 'release.check' : 'action.update'),
            'rotate',
            id,
          )
        : html`
            ${p.repo || p.method !== 'systemd' ? primary('check-project', phrase('release.check'), 'rotate', id) : ''}
            ${p.repo && !p.template ? button('update-git', phrase('version.git'), { symbol: 'cloud', id }) : button('redeploy', phrase('action.update'), { id, symbol: 'cloud', kind: p.method === 'systemd' ? 'primary' : '' })}
          `
    }
    ${run ? button('restart', phrase('action.restart'), { id, symbol: 'rotate' }) : ''}
    ${button(run ? 'stop' : 'start', run ? phrase('action.stop') : phrase('action.start'), { id, symbol: run ? 'pause' : 'play', kind: run ? 'danger' : '' })}
    ${p.runtime.previous ? button('rollback', phrase('project.rollback'), { id, symbol: 'events' }) : ''}
    ${removeButton(id, { last })}
  </div>`;
}
// A newer bundled recipe cannot describe an old release. Read the stored
// recipe independently so a slow or unavailable agent never hides controls.
async function frozenDetails(p, node, signal) {
  const slot = $('[data-frozen-images]');
  if (!slot) return;
  const view = await call('installed-recipe', { id: p.id }, signal, node).catch(() => null);
  if (
    signal.aborted ||
    !slot.isConnected ||
    state.node !== node ||
    state.id !== p.id ||
    accessNode(node)?.template_image_tags !== true
  )
    return;
  const confirmed =
    view?.id === p.template &&
    view.hash === p.template_hash &&
    view.release === p.runtime.release &&
    (!p.image_tag || view.template_images?.selected_tag === p.image_tag);
  const busy = deploying(p.id);
  if (confirmed && view.template_images) {
    p.template_images = view.template_images;
    paint(slot, instanceImages(p, !accessIssue('app-deploy') && !busy));
    paint('[data-frozen-version]', html`${selectedVersion(p, reference)}`);
    void loadImageOffers(p, signal);
  }
  paint('[data-frozen-step]', html`${firstStep(p, confirmed ? view : null, busy)}`);
}

export async function project(signal) {
  const node = state.node;
  const all = await call('projects', {}, signal);
  const p = all.find((p) => p.id === state.id);
  if (!p) {
    const job = currentTask(state.id);
    if (!job) throw new MessageError(phrase('version.gone'));
    if (job.operation === 'remove-instance' && job.state === 'done') {
      go('projects');
      return { view: '' };
    }
    return {
      view: card(
        job.target,
        html`<div class="col" id="deploy-placeholder">
          ${job.state === 'running' ? taskBadge(job) : html`<b class="bad">${job.operation === 'deploy' ? phrase('project.failed') : phrase('project.task_failed')}</b>`}
          <p>
            ${job.state === 'running' ? (job.operation === 'deploy' ? phrase('project.preparing') : phrase('project.leave')) : job.message}
          </p>
          <small>${methods[job.method]} · ${stamp(job.started)}</small>
          <div class="actions">
            ${job.state === 'failed' && ['docker', 'compose'].includes(job.method) ? button('download-source', phrase('project.download'), { id: 'build:' + job.target, symbol: 'download' }) : ''}${button('go', phrase('audit.all_projects'), { id: 'projects' })}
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
  const recovering = instanceState(p) === 'recovery';
  const showImages = !recovering && instanceState(p) !== 'unknown';
  const frozen = showImages && frozenRecipe(p);
  const [gateway, safety, details] = await Promise.all([
    serverProxy(signal),
    readProtection(p, state.node, signal),
    frozen ? null : installedDetails(p, signal),
    refreshClientNode(p, signal),
  ]);
  const copies = accessIssue('app-backups');
  const logAccess = accessIssue('app-logs', { control: false });
  const publishing = accessIssue('app-deploy') || accessIssue('network');
  const nextStep = p.runtime?.busy === true ? '' : firstStep(p, details, deploying(p.id));
  const actions = control(p, all.filter((v) => v.project === p.project).length === 1);
  return {
    view: html`${top} ${frozen ? html`<div data-frozen-step></div>` : nextStep}
      ${recovering ? html`<section class="card pad">${actions}</section>` : ''}
      <div class="split setup">
        ${card(
          methods[p.method],
          html`${facts([
            [phrase('common.instance'), p.instance],
            [
              phrase('audit.version'),
              frozen
                ? html`<span data-frozen-version>${phrase('fleet.unknown')}</span>`
                : selectedVersion(p, reference),
            ],
            ...(showImages && usesTemplateImages(p) && p.version
              ? [[phrase('template_tag.recipe'), p.version]]
              : []),
            [
              phrase('traffic.source'),
              p.template
                ? phrase('project.template', { name: p.template })
                : p.repo || (p.inline_compose ? phrase('project.uploaded') : p.source),
            ],
            ...(p.template === 'gitea'
              ? [
                  [
                    'Git',
                    button('add-server-git', phrase('project.connect'), {
                      id: p.domains[0] ? 'https://' + p.domains[0] + '/' : '',
                    }),
                  ],
                ]
              : []),
            [phrase('version.branch'), p.branch || '—'],
            ...(p.method === 'compose' && state.accessVersion >= 3
              ? [
                  [
                    phrase('care.backups'),
                    html`<div class="actions">
                      <span class="row g6"
                        >${button('backup-start', phrase('project.backup'), { id: p.id, disabled: !!copies })}
                        ${accessHelp(copies, phrase('project.backup'))}</span
                      >
                      ${button('backup-select-page', phrase('navigation.backups'), { id: p.id })}
                    </div>`,
                  ],
                ]
              : []),
            [
              phrase('inbox.update'),
              html`<div class="actions">
                ${stamp(p.runtime.changed)}${button('project-versions', phrase('project.versions'), { id: p.id })}${state.accessVersion >= 5 ? button('dependency-open', phrase('navigation.dependencies'), { id: p.id }) : ''}${state.serverTools ? button('map-instance', phrase('services.relations'), { id: p.id }) : ''}${button('incoming-project', phrase('navigation.requests'), { id: p.id })}
              </div>`,
            ],
            [
              p.method === 'systemd' ? phrase('deploy.port') : phrase('deploy.container'),
              p.port || phrase('unit.missing'),
            ],
            ...(p.ports || []).map((port) => [phrase('project.port'), bindingLabel(port)]),
            ...(p.paths || []).map((r) => [r.prefix, r.service + ':' + r.port]),

            [
              phrase('project.limits'),
              joinText(
                p.cpu ? phrase('project.quota', { cpu: p.cpu }) : phrase('project.unlimited'),
                ' · ',
                p.memory
                  ? phrase('project.memory', { size: p.memory })
                  : phrase('project.unlimited'),
              ),
            ],
            [
              phrase('project.variables'),
              html`<div class="instance-vars">
                ${p.variables.length ? html`<span>${listText(p.variables)}</span>` : p.template ? phrase('project.no_variables') : ''}${!p.template || p.variables.length ? button('edit-variables', p.variables.length ? phrase('action.edit') : phrase('action.add'), { id: p.id }) : ''}
              </div>`,
            ],
          ])}
          ${frozen ? html`<div data-frozen-images>${instanceImages(p, false)}</div>` : showImages ? instanceImages(p, !accessIssue('app-deploy') && !deploying(p.id)) : ''}
          ${recovering ? '' : actions} ${protection(p, safety)}
          ${html`<div data-deploy-tools id="instance-tools" hidden></div>`}
          ${state.nodes.length > 1 && !recovering && instanceState(p) !== 'unknown' && !unavailable(state.nodes.find((n) => n.id === state.node)) ? (['adguard-home', 'headscale'].includes(p.template) ? html`<small class="break">${phrase('project.network')}</small>` : html`<div class="actions mt">${button('transfer', phrase('project.transfer'), { id: p.id, symbol: 'server' })}</div>`) : ''}`,
          iconButton(
            p.repo ? 'redeploy' : 'edit-project',
            phrase('dependency.launch'),
            'settings',
            p.id,
          ),
        )}
        <div class="col">
          ${card(
            phrase('project.access'),
            html`<div class="col">
              ${!deploying(p.id) && !(nextStep && ['headscale', 'outline'].includes(p.template)) ? clientButton(p) : ''}
              ${publication(p, gateway?.engine === 'none' && gateway.managed !== false, !deploying(p.id) && !publishing && !unavailable(state.nodes.find((n) => n.id === state.node)))}
              ${showImages && !deploying(p.id) ? projectRouting(p, gateway) : ''}
              ${accessNote(publishing)}
              ${
                state.accessVersion >= 5
                  ? html`<div class="actions">
                      ${button('diagnose', phrase('action.check'), { id: p.id, symbol: 'monitor', title: phrase('project.diagnose') })}
                      ${p.domains.length || p.publish || p.ports?.some((port) => port.public && port.protocol === 'tcp') ? button('probe-new', phrase('probe.add'), { id: p.id }) : ''}
                    </div>`
                  : ''
              }
            </div>`,
          )}
          ${card(
            phrase('log.title'),
            html`<div class="actions">
                ${button('project-logs', phrase('project.logs'), { id: p.id, symbol: 'list', disabled: !!logAccess })}${!logAccess && (p.method === 'systemd' || instanceState(p) === 'running') ? logStorage(p.runtime.targets || []) : ''}${button('release-history', phrase('project.releases'), { id: p.id, symbol: 'events' })}${p.method === 'compose' || (p.method === 'docker' && p.repo) ? button('download-source', phrase('project.build_log'), { id: 'build:' + p.id, symbol: 'download', disabled: !!logAccess }) : ''}
              </div>
              ${accessNote(logAccess)}`,
            '',
            phrase('project.compose_logs'),
          )}
          ${card(phrase('navigation.instances'), html`<div class="actions">${button('branches', phrase('fleet.managed'), { id: p.id, symbol: 'branch' })}${p.repo && !p.template ? button('auto-git', phrase('grant.auto_deploy'), { id: p.id, symbol: 'rotate' }) : ''}${button('fork', phrase('project.create_instance'), { symbol: 'plus', id: p.id })}${personalButton(p)}</div>`)}
          ${card(phrase('navigation.load'), html`<div id="project-load"></div>`, iconButton('project-metrics', phrase('navigation.metrics'), 'monitor', p.id))}
        </div>
      </div>`,
    mount() {
      checkProject(p);
      if (frozen) void frozenDetails(p, node, signal);
      else void loadImageOffers(p, signal);
    },
    update(s) {
      const u = usage(p, s);
      paint(
        '#project-load',
        facts([
          ['CPU', percentage(u.cpu, 2)],
          [phrase('common.ram'), bytes(u.ram)],
          [
            phrase('chart.read'),
            u.rd == null ? '—' : phrase('unit.per_second', { value: bytes(u.rd) }),
          ],
          [
            phrase('chart.write'),
            u.wr == null ? '—' : phrase('unit.per_second', { value: bytes(u.wr) }),
          ],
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
        ${heading(phrase('project.load'), rangePicker())}
        <div class="spread wrap">
          ${tabs(
            phrase('project.metric'),
            [
              ['cpu', 'CPU'],
              ['ram', phrase('chart.ram')],
              ['rd', phrase('chart.read')],
              ['wr', phrase('chart.write')],
            ],
            key,
            'app-metric',
          )}
          ${select(
            'source',
            phrase('traffic.source'),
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
window.addEventListener('session-ended', () => {
  savedRules.clear();
  ruleSession++;
});
function hookInfo(node, id, secret) {
  return html`<div class="domainExample">
    <div class="row">
      <small>${phrase('project.url')}</small
      >${help(phrase('project.hook'), phrase('project.connect_git'))}
    </div>
    <code class="break">${location.origin}/hooks/${encodeURIComponent(node)}/${id}</code>
    ${secret ? html`<small>${phrase('project.one_time')}</small><code class="break">${secret}</code>` : ''}
  </div>`;
}
function hookDetails(node, id) {
  return id ? html`${hookInfo(node, id)}${toggle('rotate', phrase('project.rotate'), false)}` : '';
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
    ${heading(phrase('project.instances'), primary('fork', phrase('project.create_instance'), 'plus', p.id))}${all.some((item) => item.runtime?.busy === true) ? busyProjectNotice() : ''}${all.map((item) => instanceRow(item, all.length === 1))}
  </section>`;
  const automation = target
    ? card(
        phrase('project.git'),
        form(
          'rule',
          html`
            <p data-rule-result role="status" ${recent ? '' : 'hidden'}>${recent || ''}</p>
            ${select(
              'mode',
              phrase('project.push'),
              [
                ['off', phrase('sshd.disabled')],
                ['existing', phrase('project.selected')],
                ['selected', phrase('project.some')],
                ['all', phrase('project.all')],
              ],
              r.mode,
              'rule-mode',
              phrase('project.update_help'),
            )}
            <div class="col" id="rule-fields" ${r.mode === 'off' ? 'hidden' : ''}>
              <small>${phrase('project.review')}</small>
              ${git.some((i) => i.repo.startsWith('ssh://')) ? html`<small>${phrase('project.ssh')}</small>` : ''}
              <div id="branch-list" ${r.mode === 'selected' ? '' : 'hidden'}>
                ${field('refs', phrase('project.refs'), r.branches.join(', '))}
              </div>
              <div class="col">
                <h3>${phrase('project.watch')}</h3>
                ${git.map((i) =>
                  toggle(
                    'watch-' + i.instance,
                    i.id === p.id
                      ? phrase('project.current', { instance: i.instance, branch: i.branch })
                      : i.instance + ' · ' + i.branch,
                    r.mode === 'off' && !r.watch.length
                      ? i.id === target.id
                      : r.watch.includes(i.instance),
                  ),
                )}
              </div>
              <div class="col" id="rule-advanced" ${advanced ? '' : 'hidden'}>
                ${git.some((i) => i.automatic) ? html`<small>${phrase('project.automatic_existing')}</small>` : ''}
                ${toggle('create', phrase('project.auto_create'), create, 'rule-create')}
                <fieldset class="grid2" id="creation-fields" ${create ? '' : 'hidden disabled'}>
                  ${field('max', phrase('project.max'), r.max || 1, { min: 1, max: 20, type: 'number' })}
                  ${field('pattern', phrase('project.pattern'), r.pattern, { placeholder: '{project}-{instance}.example.org' })}
                </fieldset>
              </div>
              <div data-hook-details>${hookDetails(node, id)}</div>
            </div>
          `,
          phrase('trigger.save'),
          p.project,
        ),
        '',
        phrase('project.rule_help'),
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
  if (rule.mode === 'existing' && !rule.watch.length)
    throw new MessageError(phrase('project.choose'));
  if (create && !rule.max) throw new MessageError(phrase('project.limit_error'));
  const r = await mutate('save-rule', { project, rule, rotate: !!data.rotate }, node);
  if (session !== ruleSession) return;
  const current = !signal.aborted && f.isConnected && state.node === node;
  const missed = r.secret && (!current || $('#modal').open);
  const saved = phrase('project.saved', { server, name: project });
  const message = missed
    ? joinText(saved, '. ', phrase('project.replace_secret', { action: phrase('project.rotate') }))
    : saved;
  if (!current || missed) {
    savedRules.set(key, message);
    toast(saved);
  } else savedRules.delete(key);
  if (!current) return;
  paint(f.querySelector('[data-hook-details]'), hookDetails(node, r.id));
  const status = f.querySelector('[data-rule-result]');
  status.hidden = !missed;
  setText(status, missed ? message : '');
  if (missed) return;
  if (r.secret) dialog(phrase('project.setup_git', { server }), hookInfo(node, r.id, r.secret));
  else toast(phrase('trigger.saved'));
});
onChange('switch-instance', (id) => go(state.route === 'fork' ? 'project' : state.route, id));
onChange('metric-target', (id) => go('project-metrics', state.id, id));
on('app-metric', (id) => {
  state.metric = id;
  refresh();
});
for (const k of ['project', 'project-logs', 'project-metrics', 'branches', 'fork', 'edit-project'])
  on(k, (id) => go(k, id));
on('reload-project', (_, source) => {
  if (source.closest('#modal')) close();
  refresh();
});
on('redeploy', (id) => go('edit-project', id));
on('edit-variables', (id) => go('edit-project', id, 'variables'));
on('auto-git', (id) => go('branches', id, 'git'));
for (const [action, label, warning] of [
  ['restart', phrase('action.restart'), phrase('project.restart_risk')],
  ['stop', phrase('action.stop'), phrase('project.stop_risk')],
  ['rollback', phrase('project.revert'), phrase('project.rollback_risk')],
  ['start', phrase('action.start'), phrase('project.start_risk')],
  ['reconcile', phrase('project.check'), phrase('project.reconcile_help')],
])
  on(action, async (id, button) => {
    const node = state.node;
    const server = nodeName(state.nodes.find((n) => n.id === node) || { id: node });
    const message =
      action === 'stop' ? await stopMessage(warning, 'instance', id, button) : warning;
    if (!button.isConnected || state.node !== node) return;
    confirmAction(
      phrase('project.confirm', { action: label, instance: id, server }),
      message,
      label,
      async () => {
        if (!button.isConnected || state.node !== node)
          throw new MessageError(phrase('version.changed'));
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
      },
    );
  });
