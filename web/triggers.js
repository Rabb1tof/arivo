import {
  $,
  html,
  paint,
  field,
  form,
  toggle,
  select,
  button,
  primary,
  card,
  dialog,
  close,
  on,
  onChange,
  onForm,
  confirmAction,
  toast,
  empty,
  stamp,
  facts,
} from './components.js';
import { panel, state, call, refresh } from './client.js';
import { nodeName } from './targets.js';

const signals = [
  ['service', 'Служба или контейнер остановлены'],
  ['disk', 'Диск заполнен выше порога'],
  ['updates', 'Доступны обновления'],
];
const actions = {
  notify: 'Отправить уведомление',
  restart: 'Перезапустить один раз',
  cleanup: 'Запросить очистку у владельца',
};
const statuses = {
  failed: 'Ошибка',
  unknown: 'Нужно проверить',
  test: 'Тест',
  done: 'Выполнено',
  pending: 'Ожидает решения',
  running: 'Выполняется',
  rejected: 'Отклонено',
  limited: 'Достигнут лимит',
  revoked: 'Права изменились',
  expired: 'Запрос отозван',
};
const contexts = new WeakMap();
const host = () => nodeName(state.nodes.find((n) => n.id === state.node));
const source = () => contexts.get($('#trigger-rules'));
const find = (id) => source().items.find((item) => item.id === id);
const ref = (r) => ({ id: r.id, node: r.node, generation: r.generation });

export function rulesView(items) {
  return card(
    'По событию · ' + host(),
    html`<div id="trigger-rules" class="col">
      ${
        items.length
          ? items.map(
              (r) =>
                html`<button
                  type="button"
                  class="component-entry workflow-rule"
                  data-action="trigger-detail"
                  data-id="${r.id}"
                >
                  <span class="break"><b>${r.name}</b><small>${r.description}</small></span>
                  <span class="break"
                    >${r.paused ? 'На паузе' : r.last?.status ? statuses[r.last.status] : 'Включено'}
                    <small>${r.reason}</small>
                  </span>
                </button>`,
            )
          : empty(
              'Нет правил. Можно сообщить об остановке службы, заполнении диска или новых версиях.',
            )
      }
      <small>Проверка раз в минуту. Пока причина не устранена, то же действие не повторится.</small>
    </div>`,
    button('trigger-new', 'Создать правило', { symbol: 'plus' }),
  );
}
export function attachRules(items) {
  const root = $('#trigger-rules');
  if (root) contexts.set(root, { node: state.node, items });
}

function showRule(r) {
  const last = r.last;
  dialog(
    r.name,
    html`<div class="col">
      <strong class="break">${host()}</strong>
      <p>${r.description}</p>
      ${facts([
        ['Создал', r.author],
        ['Состояние', r.paused ? 'На паузе' : 'Включено'],
        ['Проверено', r.last_sample ? stamp(r.last_sample) : 'Ещё нет'],
        ['Наблюдение', r.reason],
        ...(r.since ? [['Сигнал с', stamp(r.since)]] : []),
        ...(last
          ? [
              ['Последнее действие', stamp(last.at)],
              ['Причина', last.reason || r.reason],
              ['Результат', statuses[last.status] + ' · ' + last.message],
            ]
          : []),
      ])}
      ${r.pending ? html`<small>Откройте колокольчик, чтобы проверить запрос. Перед выполнением панель ещё раз сверит условие и права.</small>` : ''}
      <div class="actions">
        ${button('trigger-check', 'Проверить сейчас', { id: r.id, disabled: r.paused || !!r.pending, kind: 'primary' })}
        ${button('trigger-pause', r.paused ? 'Продолжить' : 'Пауза', { id: r.id })}
        ${button('trigger-edit', 'Изменить', { id: r.id, disabled: !!r.pending })}
        ${button('trigger-delete', 'Удалить', { id: r.id, kind: 'danger' })}
      </div>
    </div>`,
  );
}
on('trigger-detail', (id) => showRule(find(id)));
on('trigger-delete', (id) => {
  const r = find(id);
  confirmAction(
    'Удалить правило?',
    r.name + '. Запросы этого правила больше нельзя будет выполнить.',
    'Удалить',
    async () => {
      await panel('trigger-delete', { ...ref(r), confirm: true });
      refresh();
    },
  );
});
on('trigger-pause', async (id, b) => {
  const r = find(id);
  await panel('trigger-pause', { ...ref(r), paused: !r.paused });
  if (b.isConnected) {
    close();
    refresh();
  }
});
on('trigger-check', async (id) => {
  const r = find(id);
  const check = async () => {
    const next = await panel('trigger-check', ref(r));
    if (state.node !== r.node || state.route !== 'jobs') return;
    close();
    toast(next.last?.message || next.reason);
    refresh();
  };
  if (!r.rule.dry_run && r.rule.action !== 'notify')
    return confirmAction(
      'Запустить проверку сейчас?',
      r.description + '. Если условие выполняется и время ожидания истекло, правило сработает.',
      'Проверить',
      check,
      'primary',
    );
  await check();
});

const operations = (signal) =>
  ['notify', ...(signal === 'service' ? ['restart'] : signal === 'disk' ? ['cleanup'] : [])].map(
    (k) => [k, actions[k]],
  );
function choices(f, signal, action, selected) {
  const { services, issue } = contexts.get(f);
  const where = f.querySelector('[data-rule-condition]');
  paint(
    where,
    html`
      ${
        signal === 'service'
          ? services.length
            ? select(
                'service',
                'Служба или контейнер',
                [
                  ['', 'Выберите службу'],
                  ...services.map((s) => [
                    s.id,
                    s.name + ' · ' + (s.running ? 'работает' : 'остановлен'),
                  ]),
                ],
                selected,
                'trigger-service',
              )
            : html`<small>${issue || 'Нет доступных служб на этом сервере.'}</small>`
          : signal === 'disk'
            ? field('threshold', 'Порог заполнения, %', selected ?? 90, {
                type: 'number',
                min: 1,
                max: 100,
                required: true,
              })
            : html`<small
                >Учитывается последняя проверка версий за двое суток. Отложенные и пропущенные
                обновления исключены. Установка автоматически не запускается.</small
              >`
      }
      ${select('action', 'Действие', operations(signal), action, 'trigger-action')}
      <div data-rule-help class="col"></div>
    `,
  );
  advice(f);
}
function advice(f) {
  const ctx = contexts.get(f);
  const what = f.elements.action.value;
  const service = ctx.services.find((s) => s.id === f.elements.service?.value);
  const disabled =
    !service || !service.manageable || service.managed_by || (!service.manage && !service.restart);
  paint(
    f.querySelector('[data-rule-help]'),
    what === 'restart'
      ? html`
          ${disabled ? html`<small class="warn">${!service ? 'Выберите службу с правом перезапуска.' : service.managed_by ? 'Служба принадлежит приложению. Измените настройки в его карточке.' : 'Владелец должен разрешить перезапуск в настройках этой службы.'}</small>` : ''}
          ${toggle('ask', 'Сначала запросить подтверждение', ctx.ask)}
          <small
            >Только одна попытка. При ошибке придёт уведомление. Новый запуск возможен после
            восстановления службы и окончания интервала.</small
          >
        `
      : what === 'cleanup'
        ? html`<small
            >Только запрос. Владелец проверит список файлов в колокольчике. Режим «Только отчёт» не
            допускает удаление.</small
          >`
        : html`<small
            >Уведомления поступают в колокольчик и подключённые каналы этого сервера.</small
          >`,
  );
}
async function edit(r, b) {
  const node = state.node;
  const initial = r?.rule || {};
  let services = [],
    issue = '';
  try {
    services = (await call('services')).items;
  } catch (e) {
    if (!b.isConnected) return;
    issue = 'Не удалось получить службы. ' + e.message;
  }
  if (!b.isConnected || node !== state.node) return;
  dialog(
    r ? 'Изменить правило' : 'Новое правило по событию',
    form(
      'trigger-save',
      html`
        <strong class="break">${host()}</strong>
        ${field('name', 'Название', initial.name || '', { required: true, maxLength: 80, placeholder: 'Например, остановка обработчика' })}
        ${select('signal', 'Событие', signals, initial.signal || 'service', 'trigger-signal')}
        <div class="col" data-rule-condition></div>
        <div class="grid2">
          ${field('delay', 'Ждать, мин', initial.delay ?? 2, { type: 'number', min: 0, max: 1440, required: true, hint: 'Действие выполняется, только если сигнал сохраняется всё это время. Ноль — при первой проверке.' })}
          ${field('cooldown', 'Интервал, мин', initial.cooldown ?? 60, { type: 'number', min: 1, max: 10080, required: true, hint: 'Минимальное время между срабатываниями после восстановления.' })}
        </div>
        ${toggle('dry_run', 'Тестовый режим', initial.dry_run ?? true, 'trigger-dry')}
        <small data-rule-mode></small>
        <div class="actions">
          ${button('trigger-test', 'Проверить без запуска', { symbol: 'monitor' })}
        </div>
        <div class="grant-review" role="status" data-rule-preview hidden></div>
      `,
      'Сохранить правило',
      r?.id || '',
    ),
  );
  const f = $('[data-form=trigger-save]');
  contexts.set(f, { r, node, services, issue, ask: initial.ask ?? true, ticket: 0 });
  choices(
    f,
    initial.signal || 'service',
    initial.action || 'notify',
    initial.signal === 'disk' ? initial.threshold : initial.service,
  );
  showMode(f);
  f.addEventListener('input', () => {
    const ctx = contexts.get(f);
    ctx.ticket++;
    if (f.elements.ask) ctx.ask = f.elements.ask.checked;
    f.querySelector('[data-rule-preview]').hidden = true;
  });
}
function showMode(f) {
  f.querySelector('[data-rule-mode]').textContent = f.elements.dry_run.checked
    ? 'Запишем результат в журнал. Ничего не изменится, уведомления не отправятся.'
    : 'При выполнении условия действие будет запущено с проверкой прав автора.';
}
onChange('trigger-dry', (_, el) => showMode(el.form));
onChange('trigger-signal', (value, el) => choices(el.form, value, 'notify'));
onChange('trigger-service', (_, el) => advice(el.form));
onChange('trigger-action', (_, el) => advice(el.form));
on('trigger-new', (_, b) => edit(null, b));
on('trigger-edit', (id, b) => edit(find(id), b));
function payload(f) {
  const ctx = contexts.get(f);
  const values = Object.fromEntries(new FormData(f));
  const rule = {
    name: values.name.trim(),
    signal: values.signal,
    action: values.action,
    delay: Number(values.delay),
    cooldown: Number(values.cooldown),
    ask: !!values.ask,
    dry_run: !!values.dry_run,
  };
  if (ctx.node !== state.node) throw Error('Сервер изменился. Откройте форму заново.');
  if (rule.signal === 'service') {
    if (!values.service) throw Error('Выберите службу.');
    rule.service = values.service;
  }
  if (rule.signal === 'disk') rule.threshold = Number(values.threshold);
  return { ...(ctx.r ? ref(ctx.r) : {}), node: ctx.node, rule };
}
on('trigger-test', async (_, b) => {
  const f = b.form;
  if (!f.reportValidity()) return;
  const ctx = contexts.get(f);
  const ticket = ++ctx.ticket;
  const msg = f.querySelector('[data-rule-preview]');
  msg.textContent = 'Проверяем состояние…';
  msg.hidden = false;
  const response = await panel('trigger-test', payload(f));
  if (!f.isConnected || ctx.ticket !== ticket) return;
  const title =
    response.active == null
      ? 'Нет данных'
      : response.active
        ? 'Условие выполняется'
        : 'Условие не выполняется';
  paint(
    msg,
    html`<b>${title}</b><span>${response.reason}</span><small>${response.description}</small>
      ${!response.allowed ? html`<small class="warn">Проверьте, разрешено ли управление выбранной целью.</small>` : ''} `,
  );
});
onForm('trigger-save', async (_, f) => {
  const body = payload(f);
  const save = async () => {
    await panel('trigger-save', { ...body, confirm: true });
    close();
    toast('Правило сохранено');
    refresh();
  };
  if (!body.rule.dry_run && body.rule.action !== 'notify') {
    const action =
      body.rule.action === 'restart'
        ? body.rule.ask
          ? 'Запросить перезапуск'
          : 'Перезапустить один раз'
        : 'Запросить очистку';
    const what = body.rule.service || 'Диск · ' + body.rule.threshold + '%';
    confirmAction(
      'Включить действие?',
      html`${host()} · ${what}. ${action} через ${body.rule.delay} мин, не чаще раза в
      ${body.rule.cooldown} мин.`,
      'Сохранить',
      save,
      'primary',
    );
  } else await save();
});
