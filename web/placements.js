// The destination selection is local to this form. It must not move the
// sidebar's active server or expose stored environment values to the browser.
import {
  $,
  html,
  help,
  paint,
  form,
  on,
  onForm,
  button,
  icon,
  heading,
  card,
  facts,
  dialog,
  close,
  confirmAction,
  toast,
  empty,
  stamp,
} from './components.js';
import { state, panel, call, go, refresh } from './client.js';
import { nodeName, unavailable } from './targets.js';
import { observePlacement } from './deployments.js';
import { bindingLabel } from './container-ports.js';
import { withData, migrationForm, migrationResult, rememberConfiguration } from './migration.js';

const label = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const block = (n) =>
  unavailable(n) || (!n.local && /^0\.[01]\./.test(n.version) ? 'Обновите агент до 0.2.0' : '');
const multiple = (nodes) =>
  html`<div class="placement-list">
    ${nodes.map(
      (n) =>
        html`<label class="placement-option">
          <input type="checkbox" name="additional" value="${n.id}" ${block(n) ? 'disabled' : ''} />
          <span class="grow break">${nodeName(n)}</span>
          <small>${block(n) || n.snapshot?.host?.os || 'В сети'}</small>
        </label>`,
    )}
  </div>`;
export function destinations(nodes, current) {
  if (nodes.length < 2) return '';
  return html`<div class="col placement-choice">
    <label class="field"
      >Сервер для деплоя
      <select name="destination" aria-label="Сервер для деплоя" data-change="destination">
        ${unavailable(nodes.find((n) => n.id === current)) ? html`<option value="" selected disabled>Выберите доступный сервер</option>` : ''}
        ${nodes.map((n) => html`<option value="${n.id}" ${!unavailable(n) && current === n.id ? 'selected' : ''} ${unavailable(n) ? 'disabled' : ''}>${nodeName(n)}${unavailable(n) ? ' · ' + unavailable(n) : ''}</option>`)}
      </select>
    </label>
    <details class="also-deploy">
      <summary>
        <span>Добавить серверы</span>
        ${help('На каждом выбранном сервере будет создан отдельный инстанс с одинаковыми настройками и переменными. Существующие инстансы сохранятся.', 'Размещение на нескольких серверах')}
      </summary>
      ${multiple(nodes)}
    </details>
  </div>`;
}
export function selected(f) {
  const primary = f.elements.destination?.value ?? state.node;
  if (!primary) throw Error('Выберите доступный сервер для деплоя.');
  const values = [primary, ...new FormData(f).getAll('additional')];
  if (values.length > 16) throw Error('Выберите не более 16 серверов за раз.');
  return values;
}
export function syncDestinations(f) {
  if (!f.elements.destination) return;
  const main = f.elements.destination.value;
  f.targetNode = main;
  const selection = f.querySelector('.also-deploy');
  for (const input of selection.querySelectorAll('input')) {
    const same = input.value === main;
    input.closest('label').hidden = same;
    if (same) input.checked = false;
  }
  const count = selection.querySelectorAll(':checked').length;
  const submit = f.querySelector('button[type=submit]');
  if (!submit.disabled) {
    if (count) submit.textContent = 'Проверить серверы · ' + (count + 1);
    else if (submit.textContent.startsWith('Проверить серверы')) submit.textContent = 'Развернуть';
  }
  selection.querySelector('summary span').textContent = count
    ? 'Дополнительные серверы · ' + count
    : 'Добавить серверы';
}

const drafts = new WeakMap();
export async function reviewPlacement(input, f) {
  const before = JSON.stringify([...new FormData(f)]);
  const submit = f.querySelector('button[type=submit]');
  const original = submit.textContent;
  const disabled = submit.disabled;
  submit.textContent = 'Проверяем серверы…';
  submit.disabled = true;
  let result;
  try {
    result = await panel('placement-review', input);
  } finally {
    submit.textContent = original;
    submit.disabled = disabled;
  }
  if (!f.isConnected) return;
  if (before !== JSON.stringify([...new FormData(f)]))
    throw Error('Настройки изменились. Проверьте серверы ещё раз.');
  const old = input.source;
  const targets = result.targets;
  const data = html`<div class="col">
    <div>
      <div class="row">
        <h3 class="break">${result.instance}</h3>
        ${help(old ? 'Исходный инстанс останется на месте. После запуска проверьте данные, DNS и вебхуки автодеплоя.' : 'Запуски независимы. Если один не удастся, остальные продолжат работу.', 'Порядок запуска')}
      </div>
      <small
        >${old ? 'Исходный сервер · ' + label(old) : 'Новые инстансы'} · ${result.method}</small
      >
    </div>
    <div class="placement-list">
      ${targets.map(
        (t) =>
          html`<div class="placement-option">
            ${icon('check', 16)}<span class="grow break">${t.name}</span>
            <small>${t.changes ? 'Изменений Compose · ' + t.changes : 'Проверено'}</small>
          </div>`,
      )}
    </div>
    ${facts([
      ['Серверов', targets.length],
      ...(result.revision ? [['Коммит Git', result.revision.slice(0, 12)]] : []),
      ['Переменных', result.variables],
      ['HTTP по IP', result.publish || 'Закрыт'],
      ...(result.ports || []).map((p) => ['Прямой порт', bindingLabel(p)]),
      ['Домены', result.domains.join(', ') || '—'],
      ['Проверка', result.health || 'Состояние процессов'],
    ])}
  </div>`;
  const consent = result.parallel_required
    ? html`<label class="migration-consent"
        ><input type="checkbox" name="confirm_parallel" required /><span
          >Разрешаю параллельный запуск фонового процесса. Внешние задачи могут обработаться
          дважды.</span
        ></label
      >`
    : '';
  dialog(
    'Подтвердите размещение',
    form('start-placement', html`${data}${consent}`, 'Запустить · ' + targets.length, result.id),
  );
  if (input.config)
    drafts.set($('#modal [data-form=start-placement]'), { config: input.config, sourceForm: f });
}
onForm('start-placement', async (values, f, id) => {
  const submit = f.querySelector('button[type=submit]');
  const original = submit.textContent;
  submit.disabled = true;
  submit.textContent = 'Отправляем задания…';
  const draft = drafts.get(f);
  // The selected executors now own the one-time grants. Navigating away from
  // the editor must not invalidate an operation still waiting on another node.
  if (draft) draft.sourceForm.submittedAccess = true;
  let plan;
  try {
    plan = await panel('placement-start', {
      id,
      config: draft?.config,
      ...(values.confirm_parallel ? { confirm_parallel: true } : {}),
    });
  } finally {
    submit.disabled = false;
    submit.textContent = original;
  }
  if (!f.isConnected) return;
  close();
  observePlacement(plan);
  go('placement', plan.id);
});

on('transfer', async (id, el) => {
  const source = state.node;
  const [nodes, items] = await Promise.all([panel('nodes'), call('projects')]);
  if (!el.isConnected || source !== state.node) return;
  const app = items.find((p) => p.id === id);
  if (!app) throw Error('Инстанс не найден');
  state.nodes = nodes;
  const from = nodes.find((n) => n.id === source);
  if (block(from)) throw Error(block(from));
  const candidates = nodes.filter((n) => n.id !== source);
  const context = {
    app,
    source,
    candidates,
    configuration: () => {
      dialog(
        'Перенос и копии',
        form(
          'transfer',
          html`
            <div class="spread wrap">
              <h3 class="break">${id} · ${label(source)}</h3>
              ${withData(app) ? button('migration-data', 'С данными') : ''}
            </div>
            <p>
              Настройки запуска и переменные передаются выбранным серверам. При выборе одного
              сервера исходник можно будет остановить отдельно.
            </p>
            ${multiple(candidates)}
            ${!app.repo && app.method !== 'docker' && !app.inline_compose && !app.template ? html`<small class="break">Заранее поместите файл ${app.source} в /srv/arivo/sources на каждом сервере.</small>` : ''}
            <div class="placement-warning">
              Тома, базы данных и локальные файлы не копируются. Проверьте подключения к базе и
              исключите двойную запись. Исходный инстанс продолжит работу.
              ${app.method !== 'compose' ? 'Автоматический перенос данных доступен для Compose с именованными томами.' : ''}
            </div>
            <label class="migration-consent"
              ><input type="checkbox" name="data_ready" required />
              <span
                >Данные готовы или не требуются. Разрешаю передать переменные и запустить ещё один
                экземпляр.</span
              ></label
            >
          `,
          'Проверить серверы',
          id,
        ),
      );
      rememberConfiguration(context);
    },
  };
  if (withData(app)) migrationForm(context);
  else context.configuration();
});
onForm('transfer', async (data, f, id) => {
  const targets = new FormData(f).getAll('additional');
  if (!targets.length) throw Error('Выберите хотя бы один сервер.');
  await reviewPlacement(
    {
      source: state.node,
      instance: id,
      mode: targets.length === 1 ? 'move' : 'copy',
      targets,
      data_ready: !!data.data_ready,
    },
    f,
  );
});

const phases = {
  review: 'Ожидает подтверждения',
  running: 'Запускается',
  done: 'Готово',
  partial: 'Частичный успех',
  failed: 'Ошибка запуска',
  unknown: 'Проверьте оба сервера',
  stopping: 'Останавливаем исходный инстанс',
  stopped: 'Перенос завершён',
};
const active = (plan) => ['running', 'stopping'].includes(plan.state);
const uncertain = (plan) => !plan.migration && plan.state === 'unknown';
const phase = (plan) => (uncertain(plan) ? 'Требуется сверка' : phases[plan.state]);
const titles = { deploy: 'Групповой деплой', move: 'Перенос', copy: 'Копирование' };

function resultCard(plan) {
  if (plan.migration) return migrationResult(plan);
  return card(
    plan.instance,
    html`<div class="col">
      <small>${titles[plan.mode]} · ${stamp(plan.created)} · ${plan.method}</small>
      ${plan.source ? html`<div class="row"><span class="soft">Исходный сервер</span><strong class="break">${label(plan.source)}</strong></div>` : ''}
      <div class="placement-list">
        ${plan.targets.map(
          (t) =>
            html`<div class="placement-result" data-target="${t.node}" data-state="${t.state}">
              <div class="row">
                ${t.state === 'running' ? html`<i class="task-ring"></i>` : icon(t.state === 'done' ? 'check' : 'alerts', 17)}
                <strong class="break">${t.name}</strong>
              </div>
              <span class="break">${t.message || phases[t.state]}</span>
              ${t.state === 'done' ? button('open-placement', 'Открыть инстанс', { id: t.node }) : ''}
            </div>`,
        )}
      </div>
      ${plan.domains.length ? html`<div class="row"><small class="break">DNS · ${plan.domains.join(', ')}</small>${help('Проверьте записи для этих доменов. Arivo не переключает DNS автоматически.', 'Настройки DNS')}</div>` : ''}
      ${
        uncertain(plan)
          ? html`<div class="col" role="status">
              <p>
                Панель не получила подтверждение. После подключения агента сверим квитанцию и работу
                нужной версии. Повторного запуска не будет.
              </p>
              ${plan.mode === 'move' ? html`<small>Остановить исходный инстанс можно только после успешной сверки.</small>` : ''}
              <div>
                ${button('placement-detail', 'Сверить результат', { id: plan.id, symbol: 'rotate' })}
              </div>
            </div>`
          : ''
      }
      ${
        plan.mode === 'move' && plan.state === 'done'
          ? html`<div class="placement-warning">
                Проверка запуска завершена. Отдельно проверьте доступ к приложению, данные и
                переключение трафика. Исходный инстанс можно оставить работать.
              </div>
              <div class="actions">
                ${button('stop-source', 'Остановить исходный инстанс', { id: plan.id, kind: 'danger' })}
              </div>`
          : ''
      }
      ${plan.mode === 'move' && plan.state === 'stopped' ? html`<p>Исходный инстанс остановлен. Его конфигурация и данные сохранены.</p>` : ''}
    </div>`,
    html`<span class="soft">${phase(plan)}</span>`,
  );
}
on('open-placement', (node, button) => {
  window.dispatchEvent(
    new CustomEvent('task-open', {
      detail: { node, route: 'project', id: button.closest('[data-instance]').dataset.instance },
    }),
  );
});
on('stop-source', async (id) => {
  const plan = await panel('placements', { id });
  if (state.route !== 'placement' || state.id !== id) return;
  if (plan.state !== 'done' || plan.migration) {
    refresh();
    return;
  }
  confirmAction(
    'Остановить исходный инстанс?',
    plan.instance +
      ' на сервере ' +
      label(plan.source) +
      '. Arivo повторно проверит релиз, работу приложения и его публикацию на ' +
      plan.targets[0].name +
      '. Если проверка не пройдёт, источник продолжит работать. Его данные сохранятся.',
    'Проверить и остановить',
    async () => {
      await panel('placement-stop', { id, confirm_stop: true });
      toast('Исходный инстанс остановлен');
      refresh();
    },
  );
});
on('placement-detail', (id) => go('placement', id));
export async function placements(signal) {
  const id = state.id;
  const result = await panel('placements', id ? { id } : {}, signal);
  const title = id ? titles[result.mode] : 'Последние размещения';
  const render = (plan) => html`<div data-instance="${plan.instance}">${resultCard(plan)}</div>`;
  let timer,
    attempts = 0;
  async function poll() {
    if (signal.aborted) return;
    if (document.hidden) {
      timer = setTimeout(poll, 2500);
      return;
    }
    try {
      const plan = await panel('placements', { id }, signal);
      if (signal.aborted) return;
      if (!plan.migration) observePlacement(plan);
      paint('#placement-state', render(plan));
      if (uncertain(plan)) {
        if (++attempts < 12) timer = setTimeout(poll, 5000);
        return;
      }
      if (!active(plan)) return;
    } catch (error) {
      if (signal.aborted) return;
      if (!(error instanceof TypeError)) {
        paint(
          '#placement-state',
          empty(error.message, button('go', 'Проверить проекты', { id: 'projects' })),
        );
        return;
      }
    }
    timer = setTimeout(poll, 2000);
  }
  return {
    view: html`${heading(title, html`<div class="actions">${id ? button('go', 'Все размещения', { id: 'placement' }) : ''}${button('go', 'Проекты', { id: 'projects' })}</div>`)}
      <div id="placement-state" class="col">
        ${
          id
            ? render(result)
            : result.length
              ? result.map(
                  (plan) =>
                    html`<div class="card pad spread wrap">
                      <div>
                        <b class="break">${plan.instance}</b>
                        <div class="soft">
                          ${titles[plan.mode]}${plan.migration ? ' с данными' : ''} ·
                          ${stamp(plan.created)} · Серверов ${plan.targets.length}
                        </div>
                      </div>
                      <div class="actions">
                        <span>${phase(plan)}</span
                        >${button('placement-detail', 'Подробнее', { id: plan.id })}
                      </div>
                    </div>`,
                )
              : empty('Здесь появятся групповые деплои и переносы.')
        }
      </div>`,
    mount() {
      if (id && !result.migration) observePlacement(result);
      if (id && (active(result) || uncertain(result))) timer = setTimeout(poll, 1500);
    },
    dispose() {
      clearTimeout(timer);
    },
  };
}
