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
        ${data.partial ? html`<small class="warn">За часть периода нет сохранённых событий. История ограничена 90 днями и последними 4096 записями.</small>` : ''}
        ${missing ? html`<small>За этот период нет сохранённых точек метрик. Текущие показания могут ещё не попасть в историю.</small>` : ''}
        ${series?.gaps.map(([from, to]) => html`<small class="warn">Нет измерений · ${stamp(from)} — ${stamp(to)}</small>`)}
        ${eventList(data.items)}
        <div class="actions">
          ${older ? button('timeline-page', 'К свежим записям') : ''}
          ${data.before ? button('timeline-page', 'Показать более ранние', { id: data.before }) : ''}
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
      throw Error('Проверьте начало и конец периода.');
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
      'Журнал событий',
      html`<div class="col">
        ${
          projects.some((p) => p.id === target)
            ? html`<div class="actions">
                ${button('project', 'Вернуться к инстансу · ' + target, { id: target, symbol: 'projects' })}
              </div>`
            : target.startsWith('systemd:') || target.startsWith('docker:')
              ? html`<div class="actions">
                  ${button('service-view', 'Вернуться к сервису', { id: target, symbol: 'monitor' })}
                </div>`
              : ''
        }
        ${at ? html`<div class="spread wrap"><b>Рядом с точкой графика · ${stamp(at)}</b>${button('go', 'За последние сутки', { id: 'events' })}</div>` : ''}
        ${form(
          'timeline-filter',
          html`<div class="component-filters">
              ${list.length > 1 ? select('node', 'Сервер', list, state.node, 'timeline-node') : ''}
              ${field('start', 'Начало', localTime(start), { required: true, type: 'datetime-local' })}
              ${field('end', 'Конец', localTime(end), { required: true, type: 'datetime-local' })}
              ${select(
                'outcome',
                'Результат',
                [
                  ['', 'Любой'],
                  ['done', 'Успешно'],
                  ['failed', 'Ошибка'],
                  ['observed', 'Изменение обнаружено'],
                  ['denied', 'Отказ'],
                ],
                '',
              )}
            </div>
            <details ${target ? 'open' : ''}>
              <summary>Проект, источник и исполнитель</summary>
              <div class="component-filters">
                ${select('project', 'Проект', [['', 'Все проекты'], ...names.map((n) => [n, n])], '', 'history-project')}
                ${field('target', 'Инстанс или служба', target, { maxLength: 150, placeholder: 'shop:prod' })}
                ${field('actor', 'Логин или источник', '', { maxLength: 100, placeholder: 'owner, API, MCP, scheduler' })}
                ${select(
                  'kind',
                  'Тип события',
                  [
                    ['', 'Все'],
                    ['deploy', 'Деплой'],
                    ['project', 'Инстанс'],
                    ['service', 'Служба'],
                    ['ssh-access', 'Временный доступ SSH'],
                    ['linux-accounts', 'Пользователи и группы Linux'],
                    ['infrastructure', 'Карта инфраструктуры'],
                    ['observation', 'Обнаруженное изменение'],
                    ['domain', 'Адреса'],
                    ['schedule', 'Расписание'],
                    ['security', 'Входы'],
                    ['update', 'Обновления'],
                    ['backup', 'Резервные копии'],
                    ['error', 'Ошибки'],
                    ['alert', 'Оповещения'],
                  ],
                  '',
                )}
              </div>
            </details>`,
          'Показать события',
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
