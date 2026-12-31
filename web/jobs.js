import {
  phrase,
  joinText,
  displayFields,
  setText,
  MessageError,
  errorText,
  eventCaption,
} from './language.js';
import { dateTime, listText, number } from './format.js';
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
  onChange,
  onForm,
  button,
  primary,
  card,
  stamp,
  heading,
  facts,
  empty,
  toast,
  confirmAction,
} from './components.js';
import { state, panel, refresh, go, backgroundRefresh } from './client.js';
import { nodeName } from './targets.js';
import { inspectBackup, sameBackupTarget } from './backups.js';
import { hasWorkflows } from './profiles.js';
import { rulesView, attachRules } from './triggers.js';
import { care, planButton } from './care.js';
import { probeHistory } from './availability.js';

const labels = {
  maintenance: phrase('jobs.care'),
  availability: phrase('jobs.availability'),
  backup: phrase('inbox.backup'),
  catalog: phrase('jobs.catalog'),
  updates: phrase('release.check'),
  disks: phrase('jobs.disks'),
  cleanup: phrase('jobs.cleanup'),
  inventory: phrase('jobs.inventory'),
  summary: phrase('jobs.summary'),
  panel: phrase('jobs.panel'),
};
const results = {
  done: phrase('release.done'),
  running: phrase('inbox.running'),
  failed: phrase('state.failed'),
  unknown: phrase('jobs.review'),
  skipped: phrase('operation.skipped'),
};
const name = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
function dates(items, zone) {
  const options = {
    timeZone: zone || 'Europe/Moscow',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  };
  return items.map((ts) => dateTime(ts, options));
}
const describe = (j) =>
  j.builtin === 'updates' ? phrase('jobs.daily') : joinText(j.cron, ' · ', j.zone);
const needsReview = (job) => job?.action === 'backup' && !job.backup?.lineage;
const resumeNotice = phrase('jobs.resume_help');
const following = (j) =>
  j.paused
    ? phrase('docker.paused')
    : needsReview(j)
      ? phrase('jobs.after')
      : j.next?.length
        ? dates(j.next, j.zone)[0]
        : '—';
const targetsLabel = (j) =>
  j.builtin === 'availability'
    ? [j.former_observer || name(j.targets[1]), j.former_target || name(j.targets[0])].join(' → ')
    : listText(j.targets.map(name));
const jobState = (j) =>
  needsReview(j)
    ? phrase('operation.unknown')
    : j.running
      ? j.action === 'backup'
        ? phrase('jobs.queued')
        : phrase('inbox.running')
      : results[j.last?.state] || phrase('jobs.none');
let current;
function jobRows(data) {
  return data.jobs.map((row) => {
    const hint = data.job_titles?.[row.id];
    const title = hint && eventCaption(hint);
    return title ? { ...row, sourceTitle: row.title, title } : row;
  });
}
function lines(list) {
  return html`<div class="component-grid">
    ${list.map(
      (j) =>
        html`<button
          type="button"
          class="component-entry"
          data-action="job-detail"
          data-id="${j.id}"
        >
          <span class="break"><b>${j.title}</b><small>${targetsLabel(j)}</small></span>
          <span>${following(j)}<small>${describe(j)}</small></span>
          <span
            class="${['failed', 'unknown', 'skipped'].includes(j.last?.state) ? 'warn' : 'soft'}"
            >${j.detached ? phrase('jobs.detached') : j.builtin ? phrase('jobs.elsewhere') : jobState(j)}</span
          >
        </button>`,
    )}
  </div>`;
}
export async function jobs(signal) {
  if (hasWorkflows() && state.id === 'care') return care(signal);
  const [data, rules] = await Promise.all([
    panel('jobs', {}, signal),
    hasWorkflows() ? panel('trigger-list', { node: state.node }, signal) : null,
  ]);
  data.jobs = jobRows(data);
  data.builtin = (data.builtin || []).map((row) => displayFields(row, 'title', 'cron'));
  if (!signal.aborted) current = { ...data, detached: rules?.detached ?? [] };
  const rows = [...data.jobs, ...data.builtin];
  let tick;
  return {
    view: html`<div class="col">
      ${card(
        phrase('navigation.jobs'),
        html`<div class="col">
          <small>${phrase('jobs.help')}</small>
          <div class="component-head">
            <span>${phrase('jobs.job_servers')}</span><span>${phrase('jobs.next')}</span
            ><span>${phrase('audit.result')}</span>
          </div>
          ${rows.length ? lines(rows) : empty(phrase('jobs.empty'))}
        </div>`,
        html`<div class="actions">
          ${state.accessVersion >= 3 ? button('go', phrase('jobs.backups'), { id: 'backups' }) : ''}${rules ? planButton() : ''}${primary('job-open', phrase('jobs.add'), 'plus', 'updates')}
        </div>`,
      )}
      ${rules ? rulesView(rules.items) : ''}
      ${
        rules?.detached?.length
          ? card(
              phrase('jobs.detached_rules'),
              html`<div class="col" data-detached-rules>
                <small>${phrase('jobs.detached_help')}</small>
                ${rules.detached.map(
                  (rule) =>
                    html`<div class="grant-row">
                      <div class="grow break">
                        <b>${rule.name} · ${rule.former_node}</b>
                        <small>${displayFields(rule, 'description').description}</small>
                      </div>
                      ${button('delete-retired-rule', phrase('jobs.delete_rule'), { id: rule.id, kind: 'danger' })}
                    </div>`,
                )}
              </div>`,
            )
          : ''
      }
      ${card(
        phrase('overview.recent'),
        data.events.length
          ? html`<div class="col">
              ${data.events.slice(0, 20).map(
                (e) =>
                  html`<div class="grant-row">
                    <small>${stamp(e.ts)} · ${e.login || e.actor || phrase('common.panel')}</small>
                    <div class="break">${eventCaption(e) || e.message}</div>
                  </div>`,
              )}
            </div>`
          : empty(phrase('jobs.history_help')),
      )}
    </div>`,
    mount() {
      if (rules) attachRules(rules.items);
      if (data.jobs.some((j) => j.running)) tick = setTimeout(backgroundRefresh, 3500);
    },
    dispose() {
      clearTimeout(tick);
    },
  };
}
on('delete-retired-rule', (id) => {
  const rule = current.detached.find((row) => row.id === id);
  if (!rule) throw new MessageError(phrase('jobs.rules_changed'));
  const selected = state.node;
  confirmAction(
    phrase('jobs.remove_rule'),
    html`${rule.name} · ${rule.former_node}${phrase('jobs.remove_rule_effect')}`,
    phrase('action.remove'),
    async () => {
      if (state.node !== selected) throw new MessageError(phrase('jobs.reload_rules'));
      await panel('trigger-delete', {
        node: rule.node,
        id: rule.id,
        generation: rule.generation,
        confirm: true,
      });
      refresh();
    },
  );
});
let detail;
function selectedJob(id) {
  const job = detail?.job;
  const currentJob = current.jobs.find((j) => j.id === id);
  if (
    !job ||
    job.id !== id ||
    !currentJob ||
    currentJob.revision !== job.revision ||
    detail.node !== state.node
  )
    throw new MessageError(phrase('jobs.changed'));
  return job;
}
on('job-detail', (id, b) => {
  const j = [...current.jobs, ...current.builtin].find((t) => t.id === id);
  if (!j) return;
  if (j.builtin === 'availability' && j.detached)
    return probeHistory(j.targets[0], j.id, b, j.targets[1]);
  detail = { node: state.node, job: j };
  dialog(
    j.title,
    html`<div class="col">
      ${facts([
        [phrase('common.action'), labels[j.action]],
        [phrase('navigation.servers'), targetsLabel(j)],
        [phrase('audit.schedule'), describe(j)],
        [phrase('jobs.next'), following(j)],
        ...(j.builtin
          ? []
          : [
              [phrase('audit.result'), jobState(j)],
              [phrase('operation.skipped'), number(j.skipped || 0, 0)],
            ]),
        ...(j.instance
          ? [
              [phrase('common.instance'), j.instance],
              [
                phrase('jobs.window'),
                phrase('jobs.window_offset', { minutes: j.window_minutes ?? 5 }),
              ],
              [phrase('operation.verify'), j.verify ? phrase('common.yes') : phrase('common.no')],
            ]
          : []),
        ...(j.last?.at
          ? [
              [phrase('common.time'), stamp(j.last.at)],
              [
                phrase('common.duration'),
                j.last.duration == null
                  ? '—'
                  : phrase('jobs.seconds', { seconds: j.last.duration }),
              ],
              [phrase('common.actor'), j.last.actor],
            ]
          : []),
      ])}
      ${j.last?.targets?.map((r) => html`<div class="grant-row"><b>${name(r.node)}</b><small class="${r.success ? '' : 'warn'}">${eventCaption(r) || r.message}</small></div>`)}
      ${j.last?.message ? html`<small>${eventCaption(j.last) || j.last.message}</small>` : ''}
      ${needsReview(j) ? html`<p class="gold">${phrase('jobs.reconfirm')} ${j.paused ? phrase('jobs.resume') : resumeNotice}</p>` : ''}
      <div class="actions">
        ${
          j.builtin
            ? button('job-origin', phrase('jobs.open'), { id: j.id })
            : html` ${button('job-run', phrase('jobs.run'), { id, disabled: !!j.running || needsReview(j), kind: 'primary' })}
              ${button('job-pause', j.paused ? phrase('action.resume') : phrase('action.pause'), { id, disabled: j.paused && needsReview(j) })}
              ${button('job-edit', phrase('action.edit'), { id, disabled: !!j.running })}
              ${button('job-delete', phrase('action.remove'), { id, kind: 'danger', disabled: !!j.running })}`
        }
      </div>
    </div>`,
  );
});
on('job-origin', (id) => {
  const j = current.builtin.find((j) => j.id === id);
  close();
  if (j.builtin === 'maintenance') return go('jobs', 'care');
  if (j.targets[0] === state.node) go(j.builtin);
  else
    window.dispatchEvent(
      new CustomEvent('task-open', { detail: { node: j.targets[0], route: j.builtin, id: '' } }),
    );
});
const stillOpen = (source, node) =>
  state.node === node && source?.isConnected && !!source.closest('dialog[open]');
on('job-run', async (id, opener) => {
  const job = selectedJob(id);
  const node = state.node;
  const run = async () => {
    const source = job.action === 'backup' ? $('#modal [data-action=confirm]') : opener;
    if (!stillOpen(source, node)) return;
    if (selectedJob(id) !== job) throw new MessageError(phrase('jobs.check'));
    await panel('job-run', { id, revision: job.revision ?? 0 });
    if (!stillOpen(source, node)) return;
    close();
    toast(phrase('jobs.started'));
    refresh();
  };
  if (job.action !== 'backup') return run();
  const target = await inspectBackup(job.targets[0], job.instance);
  if (!stillOpen(opener, node) || selectedJob(id) !== job) return;
  if (!target || !sameBackupTarget(job.backup, target.approval))
    throw new MessageError(phrase('jobs.conditions_changed'));
  confirmAction(
    phrase('jobs.start_backup'),
    html`
      <b class="break">${targetsLabel(job)} · ${job.instance}</b><br />
      <span class="break">${phrase('jobs.storage', { location: target.location })}</span><br />
      ${target.approval.running ? phrase('jobs.downtime') : phrase('jobs.stay_stopped')}
      ${phrase('jobs.deadline', { minutes: job.window_minutes ?? 5 })}
    `,
    phrase('jobs.backup_now'),
    run,
    'primary',
  );
});
on('job-pause', async (id, opener) => {
  const job = selectedJob(id);
  const node = state.node;
  await panel('job-pause', { id, revision: job.revision ?? 0, paused: !job.paused });
  if (!stillOpen(opener, node)) return;
  close();
  refresh();
});
on('job-delete', (id) => {
  const job = selectedJob(id);
  const node = state.node;
  confirmAction(
    phrase('jobs.delete'),
    html`${job.title}${phrase('jobs.keep_apps')}`,
    phrase('action.remove'),
    async () => {
      const source = $('#modal [data-action=confirm]');
      if (!stillOpen(source, node)) return;
      if (selectedJob(id) !== job) throw new MessageError(phrase('jobs.stale'));
      await panel('job-delete', { id, revision: job.revision ?? 0 });
      if (stillOpen(source, node)) refresh();
    },
  );
});

function expression(f) {
  const el = f.elements;
  if (el.period.value === 'cron') return el.cron.value.trim();
  const [h, m] = el.at.value.split(':').map(Number);
  if (!Number.isInteger(m) || !Number.isInteger(h))
    throw new MessageError(phrase('jobs.choose_time'));
  return m + ' ' + h + ' * * ' + { daily: '*', week: '1-5', weekly: el.day.value }[el.period.value];
}
const previews = new WeakMap();
function preview(f) {
  const el = f.elements;
  el.at.closest('label').hidden = el.period.value === 'cron';
  el.day.closest('label').hidden = el.period.value !== 'weekly';
  f.querySelector('[data-pro-cron]').hidden = el.period.value !== 'cron';
  el.source.closest('label').hidden = el.job_action.value !== 'updates';
  const prev = previews.get(f);
  clearTimeout(prev?.timer);
  const node = f.querySelector('[data-next]');
  setText(node, phrase('jobs.checking'));
  const step = {};
  previews.set(f, step);
  step.timer = setTimeout(async () => {
    if (!f.isConnected) return;
    try {
      const zone = el.zone.value.trim(),
        cron = expression(f);
      const r = await panel('job-preview', { cron, zone });
      if (!f.isConnected || previews.get(f) !== step) return;
      paint(
        node,
        html`<b class="break">${labels[el.job_action.value]} · ${phrase('jobs.next_three')}</b
          >${dates(r.next, zone).map((value) => html`<span>${value}</span>`)}<small
            >${cron} · ${zone}</small
          >`,
      );
    } catch (e) {
      if (previews.get(f) === step) setText(node, errorText(e));
    }
  }, 260);
}

const periods = [
  ['daily', phrase('jobs.every_day')],
  ['week', phrase('jobs.weekdays')],
  ['weekly', phrase('jobs.weekly')],
  ['cron', phrase('jobs.cron')],
];
const days = [
  phrase('day.sunday'),
  phrase('day.monday'),
  phrase('day.tuesday'),
  phrase('day.wednesday'),
  phrase('day.thursday'),
  phrase('day.friday'),
  phrase('day.saturday'),
];
function backupNotice(target, changed) {
  return html`<span class="break">${phrase('jobs.storage', { location: target.location })}</span>
    <small
      >${phrase('jobs.review_release', { release: target.approval.release.slice(0, 12) })}</small
    >
    ${changed ? html`<p class="gold">${phrase('jobs.confirm_new')}</p>` : ''}
    <p>${target.approval.running ? phrase('jobs.pick_window') : phrase('jobs.stopped_only')}</p>`;
}
window.addEventListener('language-changed', () => {
  const f = $('[data-form=scheduled-job]');
  if (f?.originalJob?.sourceTitle && !f.titleEdited)
    f.elements.title.value = String(f.originalJob.title);
});
async function editJob(action, job, instance = job?.instance || '', opener) {
  const backup = action === 'backup';
  const targets = job?.targets || [state.node];
  const selected = state.node,
    owner = state.owner,
    route = location.hash;
  const target = backup ? await inspectBackup(targets[0], instance) : null;
  if (
    state.node !== selected ||
    state.owner !== owner ||
    location.hash !== route ||
    !opener.isConnected ||
    opener.closest('dialog:not([open])')
  )
    return;
  if (backup && !target) throw new MessageError(phrase('jobs.storage_first'));
  const cron = job?.cron || '0 9 * * *';
  const simple = /^(\d+) (\d+) \* \* (\*|1-5|[0-7])$/.exec(cron);
  const hhmm = simple ? [simple[2], simple[1]].map((v) => v.padStart(2, '0')).join(':') : '09:00';
  const period = !simple
    ? 'cron'
    : simple[3] === '*'
      ? 'daily'
      : simple[3] === '1-5'
        ? 'week'
        : 'weekly';
  dialog(
    job ? phrase('jobs.edit') : phrase('jobs.new'),
    form(
      'scheduled-job',
      html`
        ${job?.paused ? html`<small class="warn">${phrase('jobs.paused_help')}</small>` : needsReview(job) ? html`<p class="gold">${resumeNotice}</p>` : ''}
        ${hasWorkflows() && !job && !backup ? html`<div class="spread wrap"><b>${phrase('jobs.scheduled')}</b>${button('trigger-new', phrase('jobs.event'))}</div>` : ''}
        ${select(
          'job_action',
          phrase('common.action'),
          Object.entries(labels).filter(
            ([id]) =>
              !['panel', 'availability', 'maintenance'].includes(id) &&
              (backup ? id === 'backup' : id !== 'backup'),
          ),
          action,
        )}
        ${field('title', phrase('common.name'), job ? String(job.title) : String(labels[action]) + (backup ? ' · ' + instance : ''), { required: true, maxLength: 80 })}
        ${select(
          'source',
          phrase('jobs.versions'),
          [
            ['all', phrase('inbox.all')],
            ['packages', phrase('jobs.packages')],
            ['apps', phrase('jobs.apps')],
          ],
          job?.source || 'all',
        )}
        ${
          backup
            ? html`
                <input type="hidden" name="targets" value="${targets[0]}" />
                <input type="hidden" name="instance" value="${instance}" />
                <b class="break">${name(targets[0])} · ${instance}</b>
                <div data-backup-terms role="status" class="col">
                  ${backupNotice(target, job && !sameBackupTarget(job.backup, target.approval))}
                </div>
                <small>${phrase('jobs.persistent')}</small>
                ${field('window_minutes', phrase('jobs.minutes'), job?.window_minutes ?? 5, { type: 'number', min: 1, max: 60, required: true })}
                <small>${phrase('jobs.window_help')}</small>
                ${toggle('verify', phrase('jobs.test_restore'), job?.verify ?? true)}
                <small>${phrase('jobs.notify_help')}</small>
              `
            : html` <fieldset>
                <legend>${phrase('navigation.servers')}</legend>
                <div class="grant-choices">
                  ${state.nodes.map(
                    (n) =>
                      html`<label>
                        <input
                          type="checkbox"
                          name="targets"
                          value="${n.id}"
                          ${targets.includes(n.id) ? 'checked' : ''}
                        />
                        <span class="break">${nodeName(n)}</span>
                      </label>`,
                  )}
                </div>
              </fieldset>`
        }
        ${select('period', phrase('jobs.frequency'), periods, period)}
        <div class="grid2">
          ${select(
            'day',
            phrase('jobs.weekday'),
            days.map((v, i) => [i, v]),
            simple ? Number(simple[3]) % 7 || 0 : 0,
          )}
          ${field('at', phrase('common.time'), hhmm, { type: 'time' })}
        </div>
        <div data-pro-cron hidden>
          ${field('cron', phrase('jobs.expression'), cron, { placeholder: '15 9 * * 1-5' })}
          <small>${phrase('jobs.cron_help')}</small>
        </div>
        <label class="field"
          ><span>${phrase('jobs.zone')}</span>
          <input
            name="zone"
            required
            value="${job?.zone || Intl.DateTimeFormat().resolvedOptions().timeZone || 'Europe/Moscow'}"
            list="job-zones"
          />
        </label>
        <datalist id="job-zones">
          ${['UTC', ...(Intl.supportedValuesOf?.('timeZone') || ['Europe/Moscow'])].map((z) => html`<option value="${z}"></option>`)}
        </datalist>
        <div data-next class="grant-review" role="status"></div>
        ${toggle('notify', phrase('jobs.notify'), job?.notify ?? true)}
        <small>${phrase('jobs.channels')}</small>
      `,
      phrase('jobs.save'),
      job?.id || '',
    ),
  );
  const f = $('[data-form=scheduled-job]');
  f.originalJob = job;
  f.backupTarget = target?.approval;
  f.originNode = state.node;
  // A profile title stays translatable until the first manual edit.
  // Never infer its origin by comparing names in the current language.
  let suggested = !job;
  f.oninput = (e) => {
    if (e.target.name === 'title') {
      suggested = false;
      f.titleEdited = true;
    }
    if (e.target.name === 'job_action' && suggested)
      f.elements.title.value = String(labels[e.target.value]);
    if (e.target.name === 'period' && e.target.value === 'cron' && f.dataset.expression)
      f.elements.cron.value = f.dataset.expression;
    if (f.elements.period.value !== 'cron' && f.elements.at.value)
      f.dataset.expression = expression(f);
    if (['period', 'day', 'at', 'cron', 'zone', 'job_action'].includes(e.target.name)) preview(f);
  };
  f.dataset.expression = cron;
  preview(f);
}
on('backup-schedule', async (instance, b) => {
  const selected = state.node;
  const data = await panel('jobs');
  if (state.node !== selected) throw new MessageError(phrase('jobs.moved'));
  if (!b.isConnected) return;
  const found = jobRows(data).find(
    (j) => j.action === 'backup' && j.targets.includes(state.node) && j.instance === instance,
  );
  await editJob('backup', found, instance, b);
});
on('job-open', async (kind, b) => {
  const selected = state.node;
  const data = await panel('jobs');
  if (state.node !== selected) throw new MessageError(phrase('jobs.moved'));
  if (!b.isConnected) return;
  const found =
    state.route === 'jobs'
      ? null
      : jobRows(data).find((j) => j.action === kind && j.targets.includes(state.node));
  await editJob(kind, found, undefined, b);
});
on('job-edit', (id, b) => {
  const job = selectedJob(id);
  return editJob(job.action, job, undefined, b);
});
onForm('scheduled-job', async (data, f, id) => {
  const targets = new FormData(f).getAll('targets');
  if (!targets.length) throw new MessageError(phrase('jobs.select_server'));
  const action = data.job_action;
  const prior = f.originalJob;
  if (state.node !== f.originNode) throw new MessageError(phrase('jobs.targets_changed'));
  if (action === 'backup') {
    const latest = await inspectBackup(targets[0], data.instance);
    if (!stillOpen(f, f.originNode)) return;
    if (!latest) throw new MessageError(phrase('jobs.check_storage'));
    if (
      !sameBackupTarget(f.backupTarget, latest.approval) ||
      f.backupTarget.release !== latest.approval.release
    ) {
      const terms = f.querySelector('[data-backup-terms]');
      f.backupTarget = latest.approval;
      paint(terms, backupNotice(latest, true));
      terms.scrollIntoView({ block: 'center' });
      return;
    }
  }
  await panel('job-save', {
    ...(prior?.sourceTitle && f.titleEdited ? { title_edited: true } : {}),
    job: {
      id,
      title: prior?.sourceTitle && !f.titleEdited ? prior.sourceTitle : data.title.trim(),
      action,
      targets,
      cron: expression(f),
      zone: data.zone.trim(),
      source: action === 'updates' ? data.source : '',
      ...(action === 'backup'
        ? {
            instance: data.instance,
            backup: f.backupTarget,
            verify: !!data.verify,
            window_minutes: Number(data.window_minutes),
          }
        : {}),
      ...(prior ? { revision: prior.revision ?? 0 } : {}),
      notify: !!data.notify,
    },
  });
  if (!stillOpen(f, f.originNode)) return;
  close();
  toast(phrase('jobs.saved'));
  go('jobs');
});
