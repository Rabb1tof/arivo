import {
  phrase,
  joinText,
  MessageError,
  displayFields,
  eventCaption,
  separateText,
} from './language.js';
import { legacyReportWarning } from './legacy.js';
import { relativeTime, calendarDate, number } from './format.js';
import {
  $,
  html,
  paint,
  field,
  button,
  primary,
  select,
  form,
  heading,
  card,
  stamp,
  empty,
  toggle,
  on,
  onChange,
  onForm,
  dialog,
  close,
  toast,
} from './components.js';
import { state, call, mutate, refresh, go } from './client.js';
import { nodeName } from './targets.js';
import { branchPicker } from './dependency-branch.js';
import { openDependencyUpdate, updateAction } from './dependency-update.js';

const labels = {
  attention: phrase('advisory.attention'),
  vendor: phrase('advisory.vendor_fix'),
  review: phrase('advisory.manual'),
  ended: phrase('advisory.ended'),
  unknown: phrase('state.no_data'),
  available: phrase('advisory.regular'),
  resolved: phrase('advisory.resolved'),
  supported: phrase('advisory.supported'),
  deferred: phrase('advisory.deferred'),
};
const trust = {
  vendor: phrase('advisory.vendor'),
  package: phrase('advisory.packages'),
  report: phrase('advisory.report'),
  conflict: phrase('advisory.conflict'),
  review: phrase('advisory.confirm'),
  unknown: phrase('operation.unconfirmed'),
};
const levels = {
  critical: phrase('advisory.critical'),
  high: phrase('advisory.high'),
  medium: phrase('advisory.medium'),
  low: phrase('advisory.low'),
};
const short = (v) => v?.replace(/^sha256:/, '').slice(0, 14) || phrase('advisory.no_id');
const hashes = new WeakMap();

function warnings(report) {
  return report.warnings.map((value, i) => {
    const label = report.warning_labels?.[i];
    if (label?.key === 'server.detail.original') {
      const original = label.args?.text;
      const old = legacyReportWarning(original);
      if (old !== original) return old;
    }
    return eventCaption({ presentation: label }) || legacyReportWarning(value);
  });
}

export async function dependencies(top, p, signal) {
  const initial = await call('dependencies', { id: p.id }, signal);
  if (initial.release !== p.runtime.release) throw new MessageError(phrase('advisory.changed'));
  const title = (row) =>
    joinText(
      displayFields(row, 'label').label,
      ' · ',
      short(row.artifact),
      ' · ',
      number(row.count, 0),
    );
  let current = initial;
  let generation = 0;
  function draw(data) {
    current = data;
    const picker = branchPicker(p, data, draw);
    paint(
      '#dependency-list',
      html`<div class="col">
        <small class="break">${data.artifact}</small>
        ${warnings(data).map((w) => html`<small class="warn">${w}</small>`)}
        ${
          data.reported
            ? html`
                <small
                  >${separateText(data.files.map((file, i) => eventCaption({ presentation: data.file_labels?.[i] }) || file))}
                  · ${stamp(data.checked)}</small
                >
                <div class="spread wrap">
                  <span role="status">${phrase('map.found', { count: data.total })}</span
                  >${picker.start}
                </div>
                ${picker.info}
                ${data.items.map(
                  (c, index) =>
                    html`<div class="grant-row">
                      ${picker.row(c, index)}
                      <small>${c.ecosystem} · ${displayFields(c, 'source').source}</small>
                      ${c.findings.map((f) => html`<small class="break ${f.state === 'resolved' ? '' : 'warn'}">${f.code} · ${labels[f.state]} · ${f.fixed ? phrase('advisory.fix', { version: f.fixed }) : phrase('advisory.no_fix')}</small>`)}
                    </div>`,
                )}
                ${pager('dependency-page', data)} ${picker.footer}
              `
            : empty(phrase('advisory.missing'))
        }
      </div>`,
    );
  }
  async function load(offset = 0) {
    const f = $('[data-form=dependency-filter]');
    const ticket = ++generation;
    const reply = await call(
      'dependencies',
      {
        id: p.id,
        artifact: f.elements.artifact.value,
        query: f.elements.query.value.trim(),
        offset,
      },
      signal,
    );
    if (f.isConnected && ticket === generation) {
      if (reply.release !== initial.release) return refresh();
      draw(reply);
    }
  }
  return {
    view: html`${top}
      <div id="dependency-view">
        ${card(
          phrase('advisory.dependencies', { id: p.id }),
          html`<div class="col">
            ${form(
              'dependency-filter',
              html`<div class="grid2">
                ${select(
                  'artifact',
                  phrase('advisory.build'),
                  initial.artifacts.map((row) => [row.artifact, title(row)]),
                  initial.artifact,
                  'dependency-filter',
                )}
                ${field('query', phrase('advisory.search'), '', { type: 'search', maxLength: 100, placeholder: phrase('advisory.library') })}
              </div>`,
              phrase('advisory.find'),
            )}
            <div class="actions">
              ${updateAction(p)}
              ${initial.artifact ? button('dependency-add', phrase('advisory.upload_report'), { symbol: 'plus' }) : ''}
              ${initial.has_git ? button('dependency-pr', phrase('advisory.changes'), { symbol: 'branch' }) : ''}
              ${button('insights-open', phrase('navigation.security'), { symbol: 'security' })}
            </div>
            <div id="dependency-links"></div>
            <div id="dependency-list"></div>
          </div>`,
        )}
      </div>`,
    mount() {
      draw(initial);
      hashes.set($('#dependency-view'), { load, p, current: () => current });
    },
  };
}
function pager(key, data) {
  if (data.total <= 100) return '';
  return html`<div class="actions">
    ${button(key, phrase('action.back'), { id: Math.max(0, data.offset - 100), disabled: !data.offset })}
    <small
      >${phrase('clients.range', { first: data.offset + 1, last: Math.min(data.total, data.offset + 100), total: data.total })}</small
    >
    ${button(key, phrase('clients.next'), { id: data.offset + 100, disabled: data.offset + 100 >= data.total })}
  </div>`;
}
const deps = () => hashes.get($('#dependency-view'));
onForm('dependency-filter', () => deps().load());
onChange('dependency-filter', () => deps().load());
on('dependency-page', (i) => deps().load(Number(i)));
on('dependency-open', (id) => go('dependencies', id));
on('dependency-update', (commit) => {
  const page = deps();
  if (!page || (commit && (!page.p.repo || !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(commit))))
    throw new MessageError(phrase('advisory.update_hint'));
  openDependencyUpdate(page.p, commit || '');
});
on('dependency-add', () => {
  const data = deps().current();
  dialog(
    phrase('advisory.inventory'),
    form(
      'attach-components',
      html` <small>${phrase('advisory.build_target', { id: data.id })}</small
        ><code class="break">${data.artifact}</code>
        <p>${phrase('advisory.formats')}</p>
        <label class="field"
          >${phrase('advisory.ci_report')}<input
            required
            name="file"
            type="file"
            accept=".json,application/json"
        /></label>
        ${toggle('confirm', phrase('advisory.verified'), false)}
        <small>${phrase('advisory.replaces')}</small>`,
      phrase('advisory.upload'),
    ),
  );
  hashes.set($('[data-form=attach-components]'), data);
});
onForm('attach-components', async (d, f) => {
  const data = hashes.get(f);
  if (!d.confirm) throw new MessageError(phrase('advisory.verify'));
  if (!d.file || d.file.size > 640 * 1024) throw new MessageError(phrase('advisory.max_size'));
  let report;
  try {
    report = JSON.parse(await d.file.text());
  } catch {
    throw new MessageError(phrase('advisory.invalid'));
  }
  if (!f.isConnected) return;
  const result = await mutate('dependency-attach', {
    id: data.id,
    artifact: data.artifact,
    release: data.release,
    document: report,
    confirm: true,
  });
  if (f.isConnected) {
    close();
    await deps().load();
  }
  toast(phrase('advisory.components', { count: result.count }));
});
on('dependency-pr', async (_, b) => {
  const { p } = deps();
  const data = await mutate('dependency-requests', { id: p.id });
  if (!b.isConnected) return;
  const valid = data.items.filter((r) => {
    try {
      const u = new URL(r.link);
      return (
        u.origin === new URL(p.repo).origin &&
        u.protocol === 'https:' &&
        !u.username &&
        !u.password &&
        !u.search &&
        !u.hash
      );
    } catch {
      return false;
    }
  });
  paint(
    '#dependency-links',
    html`<div class="col">
      <b>${phrase('advisory.open')}</b>
      ${valid.length ? valid.map((r) => html`<a class="break" href="${r.link}" target="_blank" rel="noopener noreferrer">${r.author} #${r.number} · ${r.branch || phrase('advisory.open_change')}</a>`) : html`<small>${phrase('advisory.no_change')}</small>`}
      ${data.limited ? html`<small>${phrase('advisory.first')}</small>` : ''}
    </div>`,
  );
});

function line(row) {
  const r = displayFields(row, 'name', 'code', 'source');
  const needs = ['vendor', 'review', 'ended'].includes(r.status);
  return html`<article class="grant-row">
    <div class="spread wrap">
      <b class="break">${r.name} · ${r.version || short(r.artifact)}</b>
      <span class="${needs ? 'warn' : ''}">${labels[r.status]}</span>
    </div>
    <small class="break"
      >${r.code} · ${r.source} · ${trust[r.confidence] || phrase('operation.unconfirmed')}</small
    >
    ${r.fixed ? html`<span class="break">${r.status === 'available' ? phrase('advisory.proposed') : phrase('advisory.fixed')} · ${r.fixed}${r.held ? joinText(' ', phrase('advisory.held')) : ''}</span>` : ''}
    ${r.until ? html`<span>${phrase('advisory.support', { date: calendarDate(r.until) })}</span><small>${phrase('advisory.subscriptions')}</small>` : ''}
    ${levels[r.severity] ? html`<small>${phrase('advisory.importance', { level: levels[r.severity] })}</small>` : ''}
    ${r.deferred ? html`<small class="break">${phrase('advisory.deferred_until', { time: stamp(r.deferred.until) })} · ${r.deferred.reason}</small>` : ''}
    <div class="actions">
      ${r.instances.map((id) => button('dependency-open', id, { id }))}
      ${r.deferred ? button('advisory-resume', phrase('advisory.resume'), { id: r.key }) : needs ? button('advisory-mute', phrase('advisory.defer'), { id: r.key }) : ''}
    </div>
  </article>`;
}
const securityScans = new Set();
function sourceState(report) {
  const checks = report.instance_checks || [];
  const stopped = checks.filter((c) => c.stopped),
    unavailable = checks.filter((c) => !c.stopped && c.unavailable);
  const server = report.vendor || phrase('advisory.provider');
  const local = report.vendor_state === 'local';
  const message =
    report.vendor_state === 'checked'
      ? phrase('advisory.received', {
          vendor: server,
          series: report.series || phrase('advisory.this_system'),
          count: report.notices,
        })
      : report.vendor_state === 'unsupported'
        ? phrase('advisory.unsupported')
        : local
          ? phrase('advisory.local')
          : '';
  return html`<div class="col" data-security-sources>
    ${message ? html`<small>${message}</small>` : ''}
    ${report.vendor_error ? html`<div class="warn" role="status">${displayFields(report, 'vendor_error').vendor_error}</div>` : ''}
    ${warnings(report).map((w) => html`<small class="warn">${w}</small>`)}
    ${
      unavailable.length
        ? html`<div class="col">
            <b class="warn">${phrase('advisory.unreadable', { count: unavailable.length })}</b>
            <small>${phrase('advisory.not_availability')}</small>
            <div class="actions">
              ${unavailable.map((row) => button('project', row.id, { id: row.id }))}
            </div>
          </div>`
        : ''
    }
    ${
      stopped.length
        ? html`<div class="spread wrap">
            <div>
              <b>${phrase('advisory.stopped', { count: stopped.length })}</b>
              <p>${phrase('advisory.stored')}</p>
            </div>
            <div class="actions">
              ${stopped.map((row) => button('project', joinText(row.id, row.unavailable ? joinText(' ', phrase('advisory.no_inventory')) : ''), { id: row.id }))}
            </div>
          </div>`
        : ''
    }
  </div>`;
}
const currentScan = () => securityScans.has(state.node);
function scanActivity() {
  const el = $('#advisory-activity');
  const button = $('[data-action=advisory-scan]');
  if (!el || !button) return;
  button.disabled = currentScan();
  el.hidden = !currentScan();
}
export async function advisories(signal) {
  const data = await call('advisories', {}, signal);
  let ticket = 0;
  function draw(r) {
    paint(
      '#advisory-list',
      html`<div class="col">
        <small role="status"
          >${phrase('advisory.totals', { count: r.total, attention: (r.totals.vendor || 0) + (r.totals.review || 0) + (r.totals.ended || 0), deferred: r.totals.deferred || 0 })}</small
        >
        ${r.items.length ? r.items.map(line) : empty(r.checked ? phrase('advisory.empty') : phrase('advisory.initial'))}
        ${pager('advisory-page', r)}
      </div>`,
    );
  }
  async function load(offset = 0) {
    const f = $('[data-form=advisory-filter]');
    const id = ++ticket;
    const reply = await call(
      'advisories',
      { ...Object.fromEntries(new FormData(f)), offset },
      signal,
    );
    if (id === ticket && f.isConnected) draw(reply);
  }
  return {
    view: html`<div id="advisory-view" class="col">
      ${heading(phrase('advisory.security', { server: nodeName(state.nodes.find((n) => n.id === state.node) || { id: state.node }) }), button('go', phrase('inbox.updates'), { id: 'updates' }))}
      ${card(
        phrase('advisory.heading'),
        html`<div class="col">
          <p>
            ${data.checked ? joinText(joinText(phrase('trigger.checked'), ' '), stamp(data.checked)) : phrase('advisory.stale')}
          </p>
          <div class="actions">
            ${primary('advisory-scan', phrase('action.check'), 'rotate')}${button('os-updates', phrase('jobs.packages'))}
          </div>
          <small>${phrase('advisory.help')}</small>
          <div id="advisory-activity" class="row" role="status" hidden>
            <i class="task-ring" aria-hidden="true"></i>${phrase('advisory.checking')}
          </div>
          ${sourceState(data)}
          ${form(
            'advisory-filter',
            html`<div class="grid2">
              ${select('status', phrase('advisory.show'), [['', phrase('advisory.all')], ...Object.entries(labels)], '', 'advisory-filter')}
              ${field('query', phrase('software.search'), '', { type: 'search', maxLength: 100, placeholder: phrase('advisory.query') })}
            </div>`,
            phrase('advisory.find'),
          )}
          <div id="advisory-list"></div>
        </div>`,
      )}
    </div>`,
    mount() {
      draw(data);
      hashes.set($('#advisory-view'), load);
      scanActivity();
    },
  };
}
const reload = (offset = 0) => hashes.get($('#advisory-view'))(offset);
on('insights-open', () => go('updates', 'security'));
on('advisory-page', (i) => reload(Number(i)));
onForm('advisory-filter', () => reload());
onChange('advisory-filter', () => reload());
on('advisory-scan', () =>
  dialog(
    phrase('advisory.review'),
    form(
      'advisory-check',
      html`<p>${phrase('advisory.compare')}</p>
        ${toggle('vendor', phrase('advisory.remote'), false)}
        <small>${phrase('advisory.fallback')}</small><span role="status"></span>`,
      phrase('advisory.start'),
    ),
  ),
);
onForm('advisory-check', async (d, f) => {
  const node = state.node;
  if (securityScans.has(node)) return;
  securityScans.add(node);
  scanActivity();
  const status = f.querySelector('[role=status]'),
    submit = f.querySelector('[type=submit]');
  submit.disabled = true;
  paint(
    status,
    html`<span class="row"
      ><i class="task-ring" aria-hidden="true"></i
      >${d.vendor ? phrase('advisory.reading') : phrase('advisory.inventory_check')}</span
    >`,
  );
  let response;
  try {
    response = await mutate('advisory-check', { vendor: !!d.vendor }, node);
  } finally {
    securityScans.delete(node);
    if (submit.isConnected) {
      submit.disabled = false;
      status.textContent = '';
    }
    if (state.node === node) scanActivity();
  }
  if (f.isConnected) close();
  if (state.node === node && state.route === 'updates' && state.id === 'security') {
    if (!$('#modal').open) refresh();
    toast(
      response.vendor_state === 'unavailable'
        ? phrase('advisory.unavailable')
        : phrase('advisory.completed', { count: response.count }),
    );
  }
});
on('advisory-mute', (key) =>
  dialog(
    phrase('advisory.defer_title'),
    form(
      'advisory-delay',
      html` ${select(
          'days',
          phrase('advisory.when'),
          [
            [1, phrase('advisory.tomorrow')],
            [7, phrase('advisory.week')],
            [30, relativeTime(30, 'day')],
          ],
          7,
        )}
        ${field('reason', phrase('common.reason'), '', { required: true, maxLength: 220, placeholder: phrase('advisory.example') })}
        <small>${phrase('advisory.privacy')}</small>`,
      phrase('advisory.defer'),
      key,
    ),
  ),
);
onForm('advisory-delay', async (d, _, key) => {
  await mutate('advisory-defer', {
    key,
    reason: d.reason,
    until: Math.floor(Date.now() / 1000) + Number(d.days) * 86400,
  });
  close();
  await reload();
});
on('advisory-resume', async (key) => {
  await mutate('advisory-defer', { key, resume: true });
  await reload();
});
