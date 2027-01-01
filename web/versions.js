import { listText } from './format.js';
import { imageUpdateWarning } from './operation-center.js';
import { deploymentSummary } from './launch-text.js';
import { phrase, MessageError, errorText } from './language.js';
import {
  $,
  html,
  button,
  dialog,
  close,
  on,
  toast,
  confirmAction,
  help,
  facts,
} from './components.js';
import { state, call, mutate, go } from './client.js';
import { submitDeployment, submitTask, serviceRequest } from './deployments.js';
import { reviewTemplate } from './template-update.js';
import { blocked, launchImpact, readProtection, requirePlan } from './launch-impact.js';

import { dockerState } from './docker-state.js';
const reviews = new WeakMap();
const short = (sha) => sha?.replace(/^sha256:/, '').slice(0, 12) || '—';
const stateLabel = (row) =>
  row.available
    ? phrase('software.update')
    : {
        local: phrase('version.local'),
        fixed: phrase('version.pinned'),
        registry: phrase('release.latest'),
        unknown: phrase('version.unknown'),
      }[row.source] || phrase('state.no_data');
const revision = (current, latest) =>
  html`<div class="version-pair">
      <span>${phrase('release.installed')} <code>${short(current)}</code></span>
      <span>${phrase('audit.available')} <code>${short(latest)}</code></span>
    </div>
    ${
      [current, latest].some((id) => id?.length > 12)
        ? html`<details class="revision-detail">
            <summary>${phrase('version.ids')}</summary>
            <code class="break">${current || '—'}</code><br /><code class="break"
              >${latest || '—'}</code
            >
          </details>`
        : ''
    }`;
function versionDetails(result) {
  if (result.kind === 'git')
    return html`<b>${phrase('version.branch')} ${result.branch}</b>
      ${revision(result.current, result.latest)}
      <span class="${result.available ? 'gold' : 'good'}"
        >${result.available ? phrase('version.new') : phrase('version.current')}</span
      >`;
  return html`${result.items.map(
    (row) =>
      html`<section class="version-row">
        <div class="spread wrap">
          <b class="break">${row.name}</b>
          <small class="${row.available ? 'gold' : row.source === 'unknown' ? 'bad' : 'good'}"
            >${stateLabel(row)}</small
          >
        </div>
        <small class="break">${row.image}</small>
        ${row.source === 'unknown' ? html`<div class="row"><small>${phrase('version.keep_image')}</small>${help(phrase('version.access'), phrase('version.check_image'))}</div>` : revision(row.current, row.latest)}
      </section>`,
  )}`;
}

function settings(review, app, node, safety) {
  dialog(
    phrase('software.launch'),
    html`<div class="col" id="version-review">
      <b class="break">${app.id}</b>
      <p>
        ${review.kind === 'settings' ? phrase('version.config') : phrase('version.launch_failed')}
        ${phrase('version.stopped')}
      </p>
      ${review.launch_plan ? launchImpact(review, app, safety) : facts(deploymentSummary(review))}
      <small>${phrase('version.edit_help')}</small>
      <div class="actions end">
        ${button('close', phrase('action.close'))}
        ${button('review-settings', phrase('version.compare'), { kind: 'primary', symbol: 'settings' })}
      </div>
    </div>`,
  );
  reviews.set($('#version-review [data-action=review-settings]'), { node, id: app.id });
}
on('review-settings', (_, button) => {
  const review = reviews.get(button);
  if (!review || review.node !== state.node) throw new MessageError(phrase('disk.moved'));
  close();
  go('edit-project', review.id);
});

async function check(id, external, project = false, trigger) {
  const subject = trigger?.closest('[data-container]')?.dataset;
  const expected = subject?.container ? { container: subject.container, phase: subject.phase } : {};
  const node = state.node;
  const title = project ? phrase('version.compose') : phrase('release.checks');
  dialog(
    title,
    html`<div id="checking-version" class="row">
      <i class="task-ring"></i>${phrase('version.checking')}
    </div>`,
  );
  const marker = $('#checking-version');
  try {
    const app = external
      ? null
      : (await call('projects', {}, undefined, node)).find((p) => p.id === id);
    if (!marker.isConnected || !$('#modal').open || state.node !== node) return;
    if (!external && !app) throw new MessageError(phrase('version.gone'));
    if (app?.template && state.accessVersion >= 3 && app.template !== 'plainstats')
      return reviewTemplate(id);
    const result = external
      ? await serviceRequest(
          'service-control',
          { id, action: 'check', project, ...expected },
          node,
          marker,
        )
      : await mutate('project-version', { id, review_targets: true }, node);
    if (!result) return;
    const safety = app && result.launch_plan ? await readProtection(app, node) : null;
    if (!marker.isConnected || !$('#modal').open || state.node !== node) return;
    if (!external && result.available) requirePlan(result, id);
    if (!external && (result.kind === 'settings' || blocked(result)))
      return settings(result, app, node, safety);
    const label =
      result.kind === 'git'
        ? phrase('version.to', { version: short(result.latest) })
        : project
          ? phrase('version.project')
          : phrase('version.install');
    dialog(
      title,
      html`<div class="col" id="version-review">
        ${versionDetails(result)} ${launchImpact(result, app, safety)}
        ${result.available ? html`<small>${external ? phrase('version.containers') : phrase('version.single', { instance: id })}</small>` : ''}
        <div class="actions end">
          ${button('close', result.available ? phrase('action.cancel') : phrase('action.close'))}
          ${result.available ? button('apply-version', label, { kind: 'primary', symbol: 'cloud' }) : ''}
        </div>
      </div>`,
    );
    const apply = $('#version-review [data-action=apply-version]');
    if (apply)
      reviews.set(apply, {
        node,
        id,
        app,
        project,
        check: result.check,
        expected,
        guard: result.launch_guard,
      });
  } catch (error) {
    if (marker.isConnected && $('#modal').open)
      dialog(
        title,
        html`<div class="col">
          <p class="bad">${errorText(error)}</p>
          <div class="actions end">${button('close', phrase('action.close'))}</div>
        </div>`,
      );
  }
}
on('update-git', async (id, el) => {
  const node = state.node;
  const p = (await call('projects')).find((v) => v.id === id);
  if (!el.isConnected || node !== state.node || !p?.repo) return;
  const version = await mutate('project-version', { id, review_targets: true }, node);
  const safety = version.launch_plan ? await readProtection(p, node) : null;
  if (!el.isConnected || node !== state.node || $('#modal').open) return;
  if (version.kind !== 'settings') requirePlan(version, id);
  if (version.kind === 'settings' || blocked(version)) return settings(version, p, node, safety);
  if (version.kind !== 'git' || !version.check || !version.latest)
    throw new MessageError(phrase('version.unknown_commit'));
  confirmAction(
    phrase('version.confirm', { instance: id }),
    html`<p>
        ${phrase('version.confirm_effect', { commit: short(version.latest), branch: version.branch })}
      </p>
      ${launchImpact(version, p, safety)}`,
    phrase('version.git'),
    async () => {
      if (node !== state.node) throw new MessageError(phrase('version.changed'));
      close();
      await submitDeployment(
        { update_id: id, check: version.check, launch_guard: version.launch_guard },
        p,
        node,
      );
    },
    'primary',
  );
});
on('check-project', (id) => check(id, false));
on('check-container', (id, b) => check(id, true, false, b));
on('check-stack', (id, b) => check(id, true, true, b));
on('apply-version', async (_, b) => {
  const review = reviews.get(b);
  if (!review || review.node !== state.node)
    throw new MessageError(phrase('version.changed_versions'));
  reviews.delete(b);
  const { id, app, project, check: token, node } = review;
  close();
  if (app) {
    await submitDeployment({ update_id: id, check: token, launch_guard: review.guard }, app, node);
  } else {
    const result = await submitTask(
      'service-control',
      { id, project, action: 'update', check: token, ...review.expected },
      { id, method: 'docker' },
      node,
    );
    if (!result || node !== state.node) return;
    toast(
      Array.isArray(result.retained) && result.retained.length
        ? phrase('version.retained', { items: listText(result.retained) })
        : imageUpdateWarning(result) || phrase('task.containers', { count: result.updated }),
    );
  }
});

export const unknownService = (s) =>
  !s ||
  s.stale ||
  typeof s.running !== 'boolean' ||
  (s.kind === 'docker' ? !dockerState(s).action : ['unknown', 'not-loaded'].includes(s.state));
export function controlButtons(s, install = true, stack = true) {
  if (s.managed_by) return '';
  if ((s.manage || s.restart) && unknownService(s))
    return html`<small
        >${s.kind === 'docker' ? phrase('version.diagnostic') : phrase('version.unknown_state')}</small
      >
      ${button('recheck-service', phrase('services.refresh'), { id: s.id, symbol: 'rotate' })}`;
  if (!s.manage)
    return s.restart && (s.kind !== 'docker' || s.running)
      ? button('restart-service', phrase('action.restart'), { id: s.id, symbol: 'rotate' })
      : '';
  return html`<div class="actions" data-container="${s.docker?.id || ''}" data-phase="${s.state}">
    ${button('service-power', s.running ? phrase('action.stop') : phrase('action.start'), { id: s.id, kind: s.running ? 'danger' : '', symbol: s.running ? 'pause' : 'play' })}
    ${s.running ? button('restart-service', phrase('action.restart'), { id: s.id, symbol: 'rotate' }) : ''}
    ${s.kind === 'docker' && install ? button('check-container', phrase('release.check'), { id: s.id, symbol: 'cloud' }) : ''}
    ${s.kind === 'docker' && s.stack && stack && install ? button('check-stack', phrase('version.check_project'), { id: s.id, symbol: 'layers' }) : ''}
  </div>`;
}
