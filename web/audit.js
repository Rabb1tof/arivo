import { shortReference, reference } from './components.js';
import { phrase, eventCaption, joinText } from './language.js';
import { listText, number } from './format.js';
import { html, icon, shownStamp, empty, button, bytes, on } from './components.js';
import { state, go } from './client.js';
import { allowed } from './member-access.js';
import { hasBuildLog } from './legacy.js';
on('audit-logs', (value) => {
  const [target, hash, ts] = value.split('~');
  go('logs', target, hash + '~' + ts + '~events');
});

const labels = {
  security: 'Arivo',
  ssh: 'SSH',
  firewall: phrase('services.firewall'),
  service: phrase('services.units'),
  migration: phrase('audit.move'),
  infrastructure: phrase('navigation.infrastructure'),
  'ssh-access': phrase('audit.grant'),
  'linux-accounts': phrase('navigation.linux'),
  cleanup: phrase('grant.cleanup'),
  'disk-mount': phrase('audit.disk'),
  project: phrase('navigation.instances'),
  deploy: phrase('alerts.deploy'),
  integration: phrase('navigation.alerts'),
  agent: phrase('audit.agents'),
  update: phrase('inbox.update'),
  error: phrase('state.failed'),
  alert: phrase('navigation.alerts'),
  backup: phrase('inbox.backup'),
  schedule: phrase('inbox.job'),
  observation: phrase('audit.observation'),
  dependencies: phrase('audit.build'),
};
const verdicts = {
  done: phrase('inbox.done'),
  observed: phrase('audit.observed'),
  failed: phrase('state.failed'),
  accepted: phrase('audit.accepted'),
  denied: phrase('audit.denied'),
  blocked: phrase('audit.blocked'),
  packet: phrase('audit.packet'),
};
const names = {
  running: phrase('audit.running'),
  container: phrase('audit.container'),
  docker_event: phrase('audit.docker_time'),
  operation: phrase('audit.receipt'),
  state: phrase('audit.state'),
  release: phrase('audit.release'),
  commit: phrase('audit.commit'),
  version: phrase('audit.version'),
  image_tag: phrase('template_tag.label'),
  template: phrase('audit.template'),
  port: phrase('channel.port'),
  bind: phrase('audit.local_port'),
  publish: phrase('audit.publication'),
  public: phrase('audit.public'),
  ports: phrase('navigation.ports'),
  domains: phrase('navigation.domains'),
  redirect: phrase('audit.redirect'),
  cpu: 'CPU',
  memory: phrase('audit.memory'),
  monitor: phrase('audit.metrics'),
  manage: phrase('audit.management'),
  restart: phrase('audit.restart'),
  enabled: phrase('audit.enabled'),
  autostart: phrase('unit.startup'),
  sub: phrase('audit.sub'),
  cpu_percent: phrase('unit.cpu_percent'),
  tasks_max: phrase('unit.tasks_max'),
  memory_high: phrase('unit.memory_high'),
  memory_max: phrase('audit.memory_max'),
  kernel: phrase('audit.kernel'),
  packages: phrase('audit.packages'),
  available: phrase('audit.available'),
};
function show(value, key) {
  if (value == null || value === '') return '—';
  if (typeof value === 'boolean') return value ? phrase('common.yes') : phrase('common.no');
  if (key === 'autostart')
    return (
      {
        enabled: phrase('unit.enabled'),
        disabled: phrase('state.disabled'),
        'enabled-runtime': phrase('unit.until_boot'),
      }[value] || value
    );
  if (['memory_high', 'memory_max'].includes(key)) return bytes(value);
  if (Array.isArray(value))
    return value.length
      ? listText(
          value.map((v) =>
            typeof v === 'string'
              ? v
              : v.host
                ? joinText(
                    v.protocol,
                    ' ',
                    v.host,
                    ' → ',
                    v.target,
                    ' ',
                    v.public ? phrase('audit.external') : phrase('audit.local'),
                  )
                : v.id + ' ' + v.version,
          ),
        )
      : '—';
  if (
    typeof value === 'number' &&
    ['memory', 'tasks_max', 'packages', 'available', 'cpu', 'cpu_percent'].includes(key)
  )
    return number(value, 3);
  if (['release', 'commit', 'version'].includes(key)) return reference(value);
  return String(value);
}
function traceField(row, name) {
  if (name === 'reason' && row.reason_presentation)
    return eventCaption({ presentation: row.reason_presentation });
  const key = row.labels?.[name];
  return typeof key === 'string' && key.startsWith(name === 'reason' ? 'server.' : 'server.trace.')
    ? phrase(key)
    : null;
}

export function eventTerms(row) {
  return [
    eventCaption(row),
    traceField(row, 'method'),
    traceField(row, 'client'),
    traceField(row, 'reason'),
  ]
    .filter(Boolean)
    .join(' ');
}

export function eventList(items) {
  if (!items.length) return empty(phrase('audit.empty'));
  return html`<div class="audit-events">
    ${items.map((row) => {
      const security = row.kind === 'security';
      const container =
        row.target?.startsWith('docker:') &&
        row.changes?.find?.((c) => c.field === 'container')?.after;
      const link =
        container &&
        /^[a-f0-9]{64}$/.test(container) &&
        (!state.member ||
          state.access?.role === 'owner' ||
          allowed('node.service-log-read', '', true));
      const external = ['firewall', 'ssh'].includes(row.kind);
      const denied = ['failed', 'denied', 'blocked'].includes(row.outcome);
      const login = row.login
        ? row.actor === 'attempt' || row.outcome === 'denied'
          ? phrase('audit.login', { login: row.login })
          : row.login
        : row.actor === 'git'
          ? 'Git'
          : row.actor === 'owner'
            ? phrase('auth.owner')
            : '';
      const origin = {
        observed: phrase('audit.unknown_actor'),
        scheduler: phrase('audit.scheduler'),
        batch: phrase('audit.queue'),
        backup: phrase('audit.executor'),
        check: phrase('inbox.check_event'),
        agent: phrase('release.agent'),
        observer: phrase('account.viewer'),
      };
      const local = ['127.0.0.1', '::1'].includes(row.ip);
      const peer = row.ip
        ? joinText(row.ip, local ? joinText(' ', phrase('audit.loopback')) : '')
        : '';
      const values = [
        login || origin[row.actor],
        peer,
        row.port ? phrase('audit.port', { port: String(row.port) }) : '',
        traceField(row, 'client') || row.client,
        traceField(row, 'method') || row.method,
      ].filter(Boolean);
      const label =
        security && row.target === 'login'
          ? denied
            ? phrase('audit.login_denied')
            : phrase('audit.login_ok')
          : verdicts[row.outcome] || labels[row.kind] || phrase('audit.event');
      const source = eventCaption(row);
      const [headline, ...details] = (external ? '' : row.message || '').split('\n');
      const translatedReason = traceField(row, 'reason');
      const why =
        translatedReason ||
        row.reason ||
        (row.actor === 'owner' && row.outcome === 'done'
          ? phrase('audit.owner_session')
          : row.actor === 'git'
            ? phrase('audit.rule')
            : row.kind === 'error' || row.outcome === 'failed'
              ? phrase('audit.no_reason')
              : '');
      return html`<article class="list-row audit-row">
        <span class="audit-icon ${denied ? 'bad' : row.outcome ? 'good' : 'muted'}"
          >${icon(security || external ? 'lock' : denied ? 'alerts' : 'events', 17)}</span
        >
        <div class="grow break">
          <b
            >${source || (external ? joinText(labels[row.kind], ' · ', label) : shortReference(headline))}</b
          >
          ${!source && !external ? html`<small>${phrase('language.original')}</small>` : ''}
          ${
            source
              ? html`<details class="audit-raw">
                  <summary>${phrase('language.original')}</summary>
                  <div lang="en" dir="auto">${row.message}</div>
                </details>`
              : details.length || shortReference(headline) !== headline
                ? html`<details class="audit-raw">
                    <summary>${phrase('action.details')}</summary>
                    ${shortReference(headline) !== headline ? html`<div>${headline}</div>` : ''}
                    ${details.map((s) => html`<div>${s}</div>`)}
                  </details>`
                : ''
          }
          ${
            row.changes?.length
              ? html`<details class="audit-raw">
                  <summary>${phrase('audit.changes', { count: row.changes.length })}</summary>
                  ${row.changes.map((c) => html`<div class="break"><b>${names[c.field] || c.field}</b> · ${show(c.before, c.field)} → ${show(c.after, c.field)}</div>`)}
                </details>`
              : ''
          }
          ${container ? html`<small>ID ${container.slice(0, 12)} · ${row.actor === 'observed' ? phrase('audit.unknown_initiator') : phrase('audit.action')}</small>` : ''}
          ${link ? button('audit-logs', phrase('audit.nearby_logs'), { id: [row.target, container, row.ts].join('~'), symbol: 'list' }) : ''}
          ${why ? html`<div class="audit-reason">${row.reason && !translatedReason ? html`<small>${phrase('language.original')} · </small><bdi dir="auto">${why}</bdi>` : why}</div>` : ''}
          ${hasBuildLog(row) && (!state.member || state.access?.role === 'owner' || allowed('node.log-export', row.target)) ? button('download-source', phrase('audit.latest_build'), { id: 'build:' + row.target, symbol: 'download' }) : ''}
          ${values.length ? html`<small class="audit-meta">${values.map((item, i) => html`${i ? ' · ' : ''}${item}`)}</small>` : security ? html`<small>${phrase('audit.no_source')}</small>` : ''}
          ${
            external
              ? html`<details class="audit-raw">
                  <summary>${phrase('audit.line')}</summary>
                  <code dir="auto">${row.message}</code>
                </details>`
              : ''
          }
        </div>
        <div class="audit-time">
          ${row.outcome && !external ? html`<span class="${denied ? 'bad' : 'good'}">${label}</span>` : ''}<small
            >${shownStamp(row.ts)}</small
          >
        </div>
      </article>`;
    })}
  </div>`;
}

export function securityStrip(info) {
  if (!info) return '';
  return html`<div class="card security-strip">
    <strong
      >${icon('lock', 17)} ${phrase('audit.panel_logins')}
      <small>${phrase('audit.period')}</small></strong
    >
    <div>${phrase('unit.success')} <span class="good">${number(info.accepted, 0)}</span></div>
    <div>
      ${phrase('inbox.rejected')}
      <span class="${info.denied ? 'bad' : 'muted'}">${number(info.denied, 0)}</span>
    </div>
    <div class="actions">
      ${button('go', phrase('navigation.security'), { id: 'security' })}
      ${button('go', phrase('navigation.system_log'), { id: 'journal', symbol: 'list' })}
    </div>
  </div>`;
}
