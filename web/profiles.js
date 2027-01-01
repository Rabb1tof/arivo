import { dateTime, listText } from './format.js';
import {
  setText,
  displayFields,
  joinText,
  phrase,
  separateText,
  errorText,
  MessageError,
} from './language.js';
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
  toast,
  empty,
  confirmAction,
  stamp,
} from './components.js';
import { state, panel, go, refresh } from './client.js';
import { nodeName, unavailable } from './targets.js';
import {
  memberWorkflow,
  canProfile,
  canPreviewSchedule,
  workflowWrite,
} from './workflow-access.js';

export const hasWorkflows = () => state.nodes.some((n) => n.local && n.workflows === true);

const current = new WeakMap();
const profilesRoot = () => current.get($('#profiles-page'));
const picked = (f, key) => new FormData(f).getAll(key);
const labels = {
  change: phrase('profile.available'),
  matched: phrase('profile.matched'),
  manual: phrase('profile.manual'),
  excluded: phrase('profile.exception'),
};
const destinations = {
  'ssh-users': ['ssh-users', phrase('navigation.ssh')],
  proxy: ['proxy', phrase('profile.network')],
  project: ['projects', phrase('profile.instances')],
  alerts: ['alerts', phrase('navigation.alerts')],
  cleanup: ['cleanup', phrase('navigation.disks')],
  jobs: ['jobs', phrase('navigation.jobs')],
  backups: ['backups', phrase('navigation.backups')],
  system: ['components', phrase('release.components')],
  'metric-settings': ['metric-settings', phrase('navigation.retention')],
};
const proxies = [
  ['', phrase('profile.skip')],
  ['none', phrase('profile.no_proxy')],
  ['caddy', 'Caddy'],
  ['traefik', 'Traefik'],
];
function explain(settings) {
  const items = [];
  if (settings.minutes) items.push(phrase('profile.minutes', { count: settings.minutes }));
  if (settings.retention) items.push(phrase('profile.days', { count: settings.retention }));
  if (settings.packages?.length)
    items.push(phrase('profile.count', { count: settings.packages.length }));
  if (settings.thresholds) items.push(phrase('profile.thresholds'));
  if (settings.backup) items.push(phrase('jobs.backups'));
  if (settings.proxy) items.push(proxies.find(([k]) => k === settings.proxy)?.[1]);
  if (settings.managed_ssh) items.push(phrase('profile.ssh'));
  return separateText(items);
}

export async function profiles(nodes, signal) {
  const catalog = canProfile('list');
  const list = catalog ? await panel('profile-list', {}, signal) : { profiles: [], components: [] };
  const id = memberWorkflow() ? state.node : state.tab || state.node;
  const host = nodes.find((n) => n.id === id);
  const why = host ? unavailable(host) : phrase('profile.disconnected');
  const title = host ? nodeName(host) : id;
  const details = { ...list, node: id, title };
  return {
    view: html`<div id="profiles-page" class="col">
      ${card(
        phrase('profile.profiles'),
        html`<div class="col">
          <p>${phrase('profile.help')}</p>
          ${
            memberWorkflow()
              ? ''
              : select(
                  'profile-node',
                  phrase('profile.select'),
                  nodes.map((n) => [
                    n.id,
                    separateText([nodeName(n), unavailable(n)].filter(Boolean)),
                  ]),
                  id,
                  'profile-node',
                )
          }
          ${why ? html`<p class="warn" role="status">${phrase('profile.choose', { reason: why })}</p>` : ''}
          ${
            !catalog
              ? canProfile('review', null, id)
                ? form(
                    'profile-by-id',
                    html`<small>${phrase('profile.share')}</small
                      >${field('id', phrase('profile.code'), '', { required: true, maxLength: 36 })}`,
                    phrase('profile.compare'),
                  )
                : empty(phrase('profile.require_all'))
              : !list.profiles.length
                ? empty(phrase('profile.empty'))
                : list.profiles.map(
                    (p) =>
                      html`<article class="list-row">
                        <div class="grow break">
                          <b>${p.settings.name}</b><small>${explain(p.settings)}</small>
                        </div>
                        <div class="actions">
                          ${canProfile('save') ? button('profile-edit', phrase('action.edit'), { id: p.id, title: phrase('profile.edit_name', { name: p.settings.name }) }) : canProfile('delete') ? button('profile-delete', phrase('profile.delete'), { id: p.id, kind: 'danger' }) : ''}
                          ${canProfile('review', p.settings, id) ? button('profile-review', phrase('profile.compare'), { id: p.id, kind: 'primary', disabled: !!why, title: phrase('profile.compare_name', { name: p.settings.name, server: title }) }) : html`<small>${phrase('profile.denied')}</small>`}
                        </div>
                      </article>`,
                  )
          }
        </div>`,
        html`<div class="actions">
          ${memberWorkflow() ? '' : button('go', phrase('navigation.servers'), { id: 'nodes' })}${canProfile('save') ? primary('profile-edit', phrase('profile.new'), 'plus') : ''}
        </div>`,
      )}
      <div id="profile-comparison" aria-live="polite"></div>
    </div>`,
    mount() {
      current.set($('#profiles-page'), details);
    },
  };
}
on('profile-open', (node) => go('nodes', 'profiles', node || state.node));
onChange('profile-node', (node) => go('nodes', 'profiles', node));

on('profile-edit', (id) => {
  const ctx = profilesRoot();
  const entry = ctx.profiles.find((p) => p.id === id);
  const s = entry?.settings || {};
  const thresholds = s.thresholds || [85, 90, 90];
  dialog(
    entry ? phrase('profile.edit') : phrase('profile.new'),
    form(
      'profile-save',
      html`
        ${
          entry
            ? html`<details>
                <summary>${phrase('profile.share_code')}</summary>
                <code class="break">${entry.id}</code>
              </details>`
            : ''
        }
        <small>${phrase('profile.keep')}</small>
        ${field('name', phrase('common.name'), s.name || '', { required: true, maxLength: 80, placeholder: phrase('profile.example') })}
        <div class="grid2">
          ${select(
            'minutes',
            phrase('profile.metrics'),
            [
              ['', phrase('profile.unchanged')],
              [1, phrase('metrics.each_minute')],
              [5, phrase('profile.five')],
            ],
            s.minutes || '',
          )}
          ${field('retention', phrase('profile.retention'), s.retention || '', { type: 'number', min: 1, max: 3650, placeholder: phrase('profile.unchanged'), hint: phrase('profile.retention_help') })}
        </div>
        <details class="workflow-details">
          <summary>${phrase('profile.components')}</summary>
          <small>${phrase('profile.component_help')}</small>
          <div class="grant-choices">
            ${ctx.components.map(
              (n) =>
                html`<label>
                  <input
                    type="checkbox"
                    name="packages"
                    value="${n}"
                    ${s.packages?.includes(n) ? 'checked' : ''}
                  />
                  <span class="break">${n}</span></label
                >`,
            )}
          </div>
        </details>
        ${toggle('alerts', phrase('profile.set_thresholds'), !!s.thresholds, 'profile-toggle', 'profile-alerts')}
        <div id="profile-alerts" class="col" ${s.thresholds ? '' : 'hidden'}>
          <div class="workflow-fields">
            ${[phrase('unit.cpu_percent'), phrase('profile.memory'), phrase('profile.disk')].map((label, i) => field('threshold' + i, label, thresholds[i], { type: 'number', min: 1, max: 100, required: true }))}
          </div>
          <small>${phrase('profile.keep_routes')}</small>
        </div>
        ${toggle('backup', phrase('profile.schedule'), !!s.backup, 'profile-toggle', 'profile-backup')}
        <div id="profile-backup" class="col" ${s.backup ? '' : 'hidden'}>
          <small>${phrase('profile.instance_help')}</small>
          ${field('cron', phrase('jobs.expression'), s.backup?.cron || '0 5 * * *', { required: true, maxLength: 160, hint: phrase('profile.cron_help') })}
          ${field('zone', phrase('jobs.zone'), s.backup?.zone || Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC', { required: true, maxLength: 80 })}
          ${toggle('verify', phrase('profile.test_backup'), s.backup?.verify ?? true)}
          ${canPreviewSchedule() ? button('profile-schedule', phrase('profile.next')) : ''}
          <small id="profile-dates" role="status"></small>
        </div>
        <details class="workflow-details" ${s.managed_ssh || s.proxy ? 'open' : ''}>
          <summary>${phrase('profile.verify')}</summary>
          <div class="col">
            ${select('proxy', phrase('profile.proxy'), proxies, s.proxy || '')}
            ${toggle('managed_ssh', phrase('profile.ssh_access'), !!s.managed_ssh)}
            <small>${phrase('profile.separate')}</small>
          </div>
        </details>
        ${entry && canProfile('delete') ? html`<div>${button('profile-delete', phrase('profile.delete'), { kind: 'danger', id })}</div>` : ''}
      `,
      phrase('profile.save'),
      id,
    ),
  );
  const f = $('[data-form=profile-save]');
  current.set(f, { ctx, entry });
  for (const item of f.querySelectorAll('[data-change=profile-toggle]')) showSection(item);
  f.addEventListener('input', () => {
    f.querySelector('#profile-dates').textContent = '';
  });
});
function showSection(el) {
  const area = $('#' + el.dataset.id);
  area.hidden = !el.checked;
  for (const control of area.querySelectorAll('input,button')) control.disabled = !el.checked;
}
onChange('profile-toggle', (_, el) => showSection(el));
on('profile-schedule', async (_, b) => {
  const el = b.form.elements;
  const data = { cron: el.cron.value, zone: el.zone.value };
  const r = await panel('job-preview', data);
  if (!b.isConnected || data.cron !== el.cron.value || data.zone !== el.zone.value) return;
  const options = {
    timeZone: data.zone,
    dateStyle: 'short',
    timeStyle: 'short',
  };
  setText($('#profile-dates'), listText(r.next.map((t) => dateTime(t, options))));
});
onForm('profile-save', async (d, f, id) => {
  const { entry, ctx } = current.get(f);
  const request = {
    ...(entry ? { id, revision: entry.revision } : {}),
    settings: {
      name: d.name.trim(),
      packages: picked(f, 'packages'),
      ...(d.minutes ? { minutes: Number(d.minutes) } : {}),
      ...(d.retention ? { retention: Number(d.retention) } : {}),
      ...(d.proxy ? { proxy: d.proxy } : {}),
      managed_ssh: !!d.managed_ssh,
      ...(d.alerts ? { thresholds: [0, 1, 2].map((n) => Number(d['threshold' + n])) } : {}),
      ...(d.backup
        ? { backup: { cron: d.cron.trim(), zone: d.zone.trim(), verify: !!d.verify } }
        : {}),
    },
  };
  if (!(await workflowWrite('profile-save', request))) return;
  if (!f.isConnected || profilesRoot() !== ctx) return;
  close();
  toast(phrase('profile.saved'));
  refresh();
});
on('profile-delete', (id) => {
  const entry = profilesRoot().profiles.find((p) => p.id === id);
  confirmAction(
    phrase('profile.delete_title'),
    phrase('profile.delete_help', { name: entry.settings.name }),
    phrase('action.remove'),
    async () => {
      if (!(await workflowWrite('profile-delete', { id, revision: entry.revision, confirm: true })))
        return;
      refresh();
    },
  );
});

function item(row) {
  const enabled = row.state === 'change';
  const path = destinations[row.link];
  const link = row.state === 'manual' && path && (!memberWorkflow() || row.link === 'ssh-users');
  return html`<article class="workflow-change">
    <div class="grow break">
      <strong>${row.label}</strong>
      <div>${row.before} ${row.state === 'matched' ? '' : joinText(' → ', row.desired)}</div>
      ${row.reason ? html`<small>${row.reason}</small>` : ''}
    </div>
    ${
      enabled
        ? html`<label class="row"
            ><input
              type="checkbox"
              name="only"
              value="${row.key}"
              aria-label="${phrase('profile.apply_to', { label: row.label })}"
            />${phrase('action.apply')}</label
          >`
        : link
          ? button('profile-open-check', path[1], { id: row.link })
          : html`<small>${labels[row.state]}</small>`
    }
  </article>`;
}
async function compare(ctx, id, instance = '') {
  const section = $('#profile-comparison');
  if (!section || profilesRoot() !== ctx) return;
  const key = {};
  ctx.ticket = key;
  paint(section, html`<p role="status">${phrase('profile.comparing', { server: ctx.title })}</p>`);
  let response;
  try {
    response = await panel('profile-review', { node: ctx.node, id, instance });
  } catch (e) {
    if (key === ctx.ticket && section.isConnected) {
      paint(section, html`<p role="alert" class="warn">${errorText(e)}</p>`);
    }
    return;
  }
  if (key !== ctx.ticket || !section.isConnected || profilesRoot() !== ctx) return;
  response = {
    ...response,
    rows: response.rows.map((row) => displayFields(row, 'label', 'before', 'desired', 'reason')),
  };
  const settings = response.profile.settings;
  const rows = response.rows.map((r) =>
    r.state === 'change' && !canProfile('apply', settings, ctx.node, [r.key], instance)
      ? {
          ...r,
          state: 'manual',
          link: '',
          reason: phrase('profile.read_only'),
        }
      : r,
  );
  const available = rows.filter((r) => r.state === 'change');
  const warnings = rows.filter((r) => r.state === 'manual');
  const done = rows.filter((r) => ['matched', 'excluded'].includes(r.state));
  const context = {
    ctx,
    id,
    instance,
    response,
    request: { node: ctx.node, id, instance, created: response.created, plan: response.plan },
  };
  paint(
    section,
    card(
      response.profile.settings.name + ' · ' + ctx.title,
      html`
        <small
          >${phrase('profile.compared', { time: stamp(response.created) })}
          ${available.length ? phrase('profile.changes', { count: available.length }) : phrase('profile.no_changes')}</small
        >
        ${response.profile.settings.backup && response.instances.length ? select('instance', phrase('profile.instance_backup'), [['', phrase('profile.pick')], ...response.instances.map((i) => [i, i])], instance, 'profile-instance') : ''}
        ${form(
          'apply-profile',
          html`
            ${available.map(item)}
            ${
              warnings.length
                ? html`<h3>${phrase('profile.review')}</h3>
                    ${warnings.map(item)}`
                : ''
            }
            ${
              done.length
                ? html`<details class="workflow-details">
                    <summary>${phrase('profile.results', { count: done.length })}</summary>
                    ${done.map(item)}
                  </details>`
                : ''
            }
            <div class="actions">
              ${canProfile('exceptions', settings, ctx.node, [], instance) ? button('profile-exceptions', phrase('profile.exceptions')) : ''}${button('profile-refresh', phrase('profile.refresh'), { symbol: 'rotate' })}
            </div>
          `,
          available.length ? phrase('profile.check') : '',
        )}
      `,
    ),
  );
  current.set(section, context);
  section.scrollIntoView({ block: 'start' });
}
onForm('profile-by-id', (d) => compare(profilesRoot(), d.id.trim()));
on('profile-review', (id) => compare(profilesRoot(), id));
const compared = () => current.get($('#profile-comparison'));
on('profile-refresh', () => {
  const { ctx, id, instance } = compared();
  return compare(ctx, id, instance);
});
onChange('profile-instance', (id) => compare(compared().ctx, compared().id, id));
on('profile-open-check', (key) => {
  const { ctx } = compared();
  const path = destinations[key];
  if (!path) return;
  window.dispatchEvent(
    new CustomEvent('task-open', { detail: { node: ctx.node, route: path[0], id: '' } }),
  );
});
on('profile-exceptions', () => {
  const p = compared();
  dialog(
    phrase('profile.exceptions'),
    form(
      'profile-skip',
      html`<p>${phrase('profile.skip_help', { server: p.ctx.title })}</p>
        <div class="grant-choices">
          ${p.response.rows.map(
            (r) =>
              html`<label>
                <input
                  type="checkbox"
                  name="skip"
                  value="${r.key}"
                  ${p.response.exceptions.includes(r.key) ? 'checked' : ''}
                /><span class="break">${r.label}</span>
              </label>`,
          )}
        </div>`,
      phrase('profile.save_exceptions'),
    ),
  );
  current.set($('[data-form=profile-skip]'), p);
});
onForm('profile-skip', async (_, f) => {
  const p = current.get(f);
  if (p !== compared()) throw new MessageError(phrase('profile.changed'));
  if (!(await workflowWrite('profile-exceptions', { ...p.request, exceptions: picked(f, 'skip') })))
    return;
  if (!f.isConnected) return;
  close();
  await compare(p.ctx, p.id, p.instance);
});
onForm('apply-profile', (_, f) => {
  const p = compared();
  const only = picked(f, 'only');
  if (!only.length) throw new MessageError(phrase('profile.select_change'));
  if (!canProfile('apply', p.response.profile.settings, p.ctx.node, only, p.instance))
    throw new MessageError(phrase('profile.single_assignment'));
  const selected = p.response.rows.filter((r) => only.includes(r.key));
  dialog(
    phrase('profile.apply_title', { server: p.ctx.title }),
    form(
      'profile-confirm',
      html`
        ${selected.map((r) => html`<div class="grant-row break"><b>${r.label}</b><span>${r.before} → ${r.desired}</span>${r.reason ? html`<small>${r.reason}</small>` : ''}</div>`)}
        <small>${phrase('profile.verified_steps')}</small>
        ${selected.some((r) => r.impact) ? toggle('impact', phrase('profile.accept'), false) : ''}
      `,
      memberWorkflow() ? phrase('clients.send') : phrase('profile.apply'),
    ),
  );
  current.set($('[data-form=profile-confirm]'), { p, only });
});
onForm('profile-confirm', async (d, f) => {
  const { p, only } = current.get(f);
  if (p !== compared() || p.ctx !== profilesRoot()) throw new MessageError(phrase('profile.stale'));
  const result = await workflowWrite('profile-apply', {
    ...p.request,
    only,
    impact: !!d.impact,
    confirm: true,
  });
  if (!result || !f.isConnected) return;
  close();
  toast(phrase('profile.applied', { count: result.applied }));
  await compare(p.ctx, p.id, p.instance);
});
