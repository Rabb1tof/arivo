import { phrase, MessageError } from './language.js';
import { compareLabels } from './format.js';
import {
  $,
  html,
  paint,
  select,
  field,
  button,
  form,
  card,
  stamp,
  on,
  onForm,
  onChange,
} from './components.js';
import { state, go, call } from './client.js';
import { eventList } from './audit.js';
import { nodeName } from './targets.js';

const screens = new WeakMap();
const localTime = (seconds) => {
  const d = new Date(seconds * 1000);
  return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
};
export async function timeline(signal) {
  const target = state.id === 'host' ? '' : state.id;
  const selected = Number(state.tab);
  const at =
    Number.isSafeInteger(selected) && selected > 0 && selected <= Date.now() / 1000 + 3600
      ? selected
      : 0;
  const now = Math.floor(Date.now() / 1000);
  const start = Math.max(0, at ? at - 900 : now - 86400),
    end = at ? Math.min(now, at + 900) : now;
  const initial = await call('timeline', { from: start, to: end, target }, signal);
  const projects = await call('projects', {}, signal).catch(() => []);
  const names = [...new Set(projects.map((p) => p.project))].sort(compareLabels);
  const list = state.nodes.map((n) => [n.id, nodeName(n)]);
  let seq = 0;
  function draw(data, older) {
    const series = data.coverage;
    const missing = series && !series.count;
    paint(
      '#timeline-list',
      html`<div class="col">
        <small>${stamp(data.from)} — ${stamp(data.to)}</small>
        ${data.partial ? html`<small class="warn">${phrase('audit.partial')}</small>` : ''}
        ${missing ? html`<small>${phrase('audit.missing')}</small>` : ''}
        ${series?.gaps.map(([from, to]) => html`<small class="warn">${phrase('audit.no_samples', { from: stamp(from), to: stamp(to) })}</small>`)}
        ${eventList(data.items)}
        <div class="actions">
          ${older ? button('timeline-page', phrase('audit.recent')) : ''}
          ${data.before ? button('timeline-page', phrase('audit.earlier'), { id: data.before }) : ''}
        </div>
      </div>`,
    );
  }
  async function run(before = 0) {
    const ticket = ++seq;
    const f = $('[data-form=timeline-filter]');
    const d = Object.fromEntries(new FormData(f));
    const from = Math.floor(Date.parse(d.start) / 1000);
    const to = Math.floor(Date.parse(d.end) / 1000) + 59;
    if (!Number.isFinite(from) || !Number.isFinite(to) || from > to)
      throw new MessageError(phrase('audit.invalid'));
    const data = await call(
      'timeline',
      {
        from,
        to,
        project: d.project,
        actor: d.actor.trim(),
        target: d.target.trim(),
        outcome: d.outcome,
        kind: d.kind,
        ...(before ? { before } : {}),
      },
      signal,
    );
    if (ticket === seq && f.isConnected) draw(data, before);
  }
  return {
    view: card(
      phrase('navigation.event_log'),
      html`<div class="col">
        ${
          projects.some((p) => p.id === target)
            ? html`<div class="actions">
                ${button('project', phrase('audit.to_instance', { instance: target }), { id: target, symbol: 'projects' })}
              </div>`
            : target.startsWith('systemd:') || target.startsWith('docker:')
              ? html`<div class="actions">
                  ${button('service-view', phrase('audit.service_back'), { id: target, symbol: 'monitor' })}
                </div>`
              : ''
        }
        ${at ? html`<div class="spread wrap"><b>${phrase('audit.near', { time: stamp(at) })}</b>${button('go', phrase('audit.day'), { id: 'events' })}</div>` : ''}
        ${form(
          'timeline-filter',
          html`<div class="component-filters">
              ${list.length > 1 ? select('node', phrase('common.server'), list, state.node, 'timeline-node') : ''}
              ${field('start', phrase('audit.start'), localTime(start), { required: true, type: 'datetime-local' })}
              ${field('end', phrase('audit.end'), localTime(end), { required: true, type: 'datetime-local' })}
              ${select(
                'outcome',
                phrase('audit.result'),
                [
                  ['', phrase('audit.any')],
                  ['done', phrase('unit.success')],
                  ['failed', phrase('state.failed')],
                  ['observed', phrase('audit.change')],
                  ['denied', phrase('audit.denied')],
                ],
                '',
              )}
            </div>
            <details ${target ? 'open' : ''}>
              <summary>${phrase('audit.filters')}</summary>
              <div class="component-filters">
                ${select('project', phrase('navigation.project'), [['', phrase('audit.all_projects')], ...names.map((n) => [n, n])], '', 'history-project')}
                ${field('target', phrase('audit.workload'), target, { maxLength: 150, placeholder: 'shop:prod' })}
                ${field('actor', phrase('audit.actor'), '', { maxLength: 100, placeholder: 'owner, API, MCP, scheduler' })}
                ${select(
                  'kind',
                  phrase('audit.type'),
                  [
                    ['', phrase('inbox.all')],
                    ['deploy', phrase('alerts.deploy')],
                    ['project', phrase('common.instance')],
                    ['service', phrase('audit.service')],
                    ['ssh-access', phrase('audit.grant')],
                    ['linux-accounts', phrase('navigation.linux')],
                    ['infrastructure', phrase('navigation.infrastructure')],
                    ['observation', phrase('audit.observed_change')],
                    ['domain', phrase('navigation.addresses')],
                    ['schedule', phrase('audit.schedule')],
                    ['security', phrase('audit.logins')],
                    ['update', phrase('navigation.updates')],
                    ['backup', phrase('navigation.backups')],
                    ['error', phrase('audit.errors')],
                    ['alert', phrase('navigation.alerts')],
                  ],
                  '',
                )}
              </div>
            </details>`,
          phrase('audit.show'),
        )}
        <div id="timeline-list"></div>
      </div>`,
    ),
    mount() {
      draw(initial, false);
      screens.set($('#timeline-list'), run);
    },
  };
}
onForm('timeline-filter', () => screens.get($('#timeline-list'))());
on('timeline-page', (id) => screens.get($('#timeline-list'))(Number(id)));
on('event-target', (id) => go('events', id));
onChange('history-project', (_, field) => {
  field.form.elements.target.value = '';
});
onChange('timeline-node', (node) =>
  window.dispatchEvent(
    new CustomEvent('task-open', { detail: { node, route: 'events', id: 'host' } }),
  ),
);
