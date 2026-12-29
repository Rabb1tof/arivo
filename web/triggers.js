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
import { memberWorkflow, canRule, availableSignal, workflowWrite } from './workflow-access.js';

const signals = [
  ['service', 'Сервис остановлен'],
  ['disk', 'Диск заполнен до порога'],
  ['updates', 'Доступны обновления'],
];
const actions = {
  notify: 'Уведомить',
  restart: 'Перезапустить один раз',
  cleanup: 'Запросить очистку',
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
  const available = signals.filter(([id]) => availableSignal(id));
  const canCreate = available.some(([signal]) => canRule('save', { signal, action: 'notify' }));
  return card(
    memberWorkflow() ? 'Мои правила' : 'По событию · ' + host(),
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
              !canRule('list')
                ? 'Нет права на просмотр списка правил.'
                : memberWorkflow()
                  ? 'У вас пока нет правил на этом сервере.'
                  : 'Нет правил. Можно сообщить об остановке службы, заполнении диска или новых версиях.',
            )
      }
      ${available.length ? html`<small>Проверка раз в минуту. Пока причина не устранена, то же действие не повторится.</small>` : html`<small>Доступен только список. Для проверки и создания правил нужен доступ к событию и его источнику в одном назначении.</small>`}
    </div>`,
    available.length
      ? button('trigger-new', canCreate ? 'Создать правило' : 'Проверить условие', {
          symbol: canCreate ? 'plus' : 'monitor',
        })
      : '',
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
        ${canRule('check', r.rule) ? button('trigger-check', 'Проверить сейчас', { id: r.id, disabled: r.paused || !!r.pending, kind: 'primary' }) : ''}
        ${canRule('pause', r.rule) ? button('trigger-pause', r.paused ? 'Продолжить' : 'Пауза', { id: r.id }) : ''}
        ${canRule('save', r.rule) ? button('trigger-edit', 'Изменить', { id: r.id, disabled: !!r.pending }) : ''}
        ${canRule('delete', r.rule) ? button('trigger-delete', 'Удалить', { id: r.id, kind: 'danger' }) : ''}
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
      if (!(await workflowWrite('trigger-delete', { ...ref(r), confirm: true }))) return;
      refresh();
    },
  );
});
on('trigger-pause', async (id, b) => {
  const r = find(id);
  if (!(await workflowWrite('trigger-pause', { ...ref(r), paused: !r.paused }))) return;
  if (b.isConnected) {
    close();
    refresh();
  }
});
on('trigger-check', async (id) => {
  const r = find(id);
  const check = async () => {
    const next = await workflowWrite('trigger-check', ref(r));
    if (!next || state.node !== r.node || !['jobs', 'workflows'].includes(state.route)) return;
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
  ['notify', ...(signal === 'service' ? ['restart'] : signal === 'disk' ? ['cleanup'] : [])]
    .filter((action) => action === 'notify' || canRule('save', { signal, action, dry_run: false }))
    .map((k) => [k, actions[k]]);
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
                    s.name +
                      ' · ' +
                      (['unknown', 'not-loaded'].includes(s.state)
                        ? 'нет данных'
                        : s.running
                          ? 'работает'
                          : 'остановлен'),
                  ]),
                ],
                selected,
                'trigger-service',
              )
            : html`<small>${issue || 'Нет доступных служб на этом сервере.'}</small>`
          : signal === 'disk'
            ? field('threshold', 'Порог заполнения корня сервера (/), %', selected ?? 90, {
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
function missingFeatures(f) {
  const enabled = state.nodes.find((n) => n.id === contexts.get(f).node)?.snapshot?.privileges
    ?.enabled;
  const action = f.elements.action.value;
  const required =
    action === 'restart' ? ['services', 'auto-restart'] : action === 'cleanup' ? ['cleanup'] : [];
  return required.filter((key) => Array.isArray(enabled) && !enabled.includes(key));
}
function advice(f) {
  const ctx = contexts.get(f);
  const what = f.elements.action.value;
  const service = ctx.services.find((s) => s.id === f.elements.service?.value);
  const disabled =
    !service ||
    !service.manageable ||
    service.managed_by ||
    (!service.manage && (!service.restart || service.kind === 'docker'));
  paint(
    f.querySelector('[data-rule-help]'),
    what === 'restart'
      ? html`
          ${disabled ? html`<small class="warn">${!service ? 'Выберите службу с правом перезапуска.' : service.managed_by ? 'Служба принадлежит приложению. Измените настройки в его карточке.' : service.kind === 'docker' ? 'Для автоматического запуска нужно управление контейнером и отдельное разрешение на узле.' : 'Владелец должен разрешить перезапуск в настройках этой службы.'}</small>` : ''}
          ${toggle('ask', 'Сначала запросить подтверждение', ctx.ask)}
          <small
            >Исполнитель ещё раз проверит остановленную службу. При неполных данных придёт только
            уведомление. Повтор возможен после восстановления и окончания интервала.</small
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
  const missing = missingFeatures(f);
  if (missing.length)
    paint(
      f.querySelector('[data-rule-permissions]'),
      html`<small class="warn"
        >Доступны уведомления и тестовый режим. Чтобы включить действие, попросите администратора
        сервера выполнить
        <code class="break">sudo arivo settings --enable ${missing.join(',')}</code> и обновите
        страницу.</small
      >`,
    );
  else f.querySelector('[data-rule-permissions]').replaceChildren();
}
async function edit(r, b) {
  const node = state.node;
  const initial = r?.rule || {};
  const offered = signals.filter(([id]) => availableSignal(id));
  if (!offered.length) throw Error('Для проверки события нужны права на источник данных.');
  const signal = initial.signal || offered[0][0];
  const canSave = offered.some(([signal]) => canRule('save', { signal, action: 'notify' }));
  let services = [],
    issue = '';
  try {
    if (offered.some(([id]) => id === 'service')) services = (await call('services')).items;
  } catch (e) {
    if (!b.isConnected) return;
    issue = 'Не удалось получить службы. ' + e.message;
  }
  if (!b.isConnected || node !== state.node) return;
  dialog(
    r ? 'Изменить правило' : canSave ? 'Новое правило по событию' : 'Проверить условие',
    form(
      'trigger-save',
      html`
        <strong class="break">${host()}</strong>
        ${field('name', 'Название', initial.name || '', { required: true, maxLength: 80, placeholder: 'Например, остановка обработчика' })}
        ${select('signal', 'Событие', offered, signal, 'trigger-signal')}
        <div class="col" data-rule-condition></div>
        <div class="grid2">
          ${field('delay', 'Ждать, мин', initial.delay ?? 2, { type: 'number', min: 0, max: 1440, required: true, hint: 'Действие выполняется, только если сигнал сохраняется всё это время. Ноль — при первой проверке.' })}
          ${field('cooldown', 'Интервал, мин', initial.cooldown ?? 60, { type: 'number', min: 1, max: 10080, required: true, hint: 'Минимальное время между срабатываниями после восстановления.' })}
        </div>
        ${toggle('dry_run', 'Тестовый режим', initial.dry_run ?? true, 'trigger-dry')}
        <small data-rule-mode></small>
        <div data-rule-permissions role="status"></div>
        ${memberWorkflow() ? html`<small data-member-rule></small>` : ''}
        <div class="actions">
          ${button('trigger-test', 'Проверить без запуска', { symbol: 'monitor' })}
        </div>
        <div class="grant-review" role="status" data-rule-preview hidden></div>
      `,
      canSave ? (memberWorkflow() ? 'Отправить владельцу' : 'Сохранить правило') : '',
      r?.id || '',
    ),
  );
  const f = $('[data-form=trigger-save]');
  contexts.set(f, { r, node, services, issue, ask: initial.ask ?? true, ticket: 0 });
  choices(
    f,
    signal,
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
  if (memberWorkflow()) {
    const rule = {
      signal: f.elements.signal.value,
      action: f.elements.action.value,
      dry_run: f.elements.dry_run.checked,
    };
    const save = canRule('save', rule),
      submit = f.querySelector('[type=submit]');
    if (submit) submit.hidden = !save;
    f.querySelector('[data-action=trigger-test]').hidden = !canRule('test', rule);
    f.querySelector('[data-member-rule]').textContent = save
      ? 'Сохранение подтвердит владелец. Решение появится в уведомлениях.'
      : 'Доступна проверка без сохранения и запуска действия.';
  }
  const blocked = !f.elements.dry_run.checked && missingFeatures(f).length > 0;
  const submit = f.querySelector('[type=submit]');
  if (submit) submit.disabled = blocked;
  f.querySelector('[data-rule-mode]').textContent = f.elements.dry_run.checked
    ? 'Запишем результат в журнал. Тест не отправит уведомление и не изменит интервал рабочих срабатываний.'
    : blocked
      ? 'Выберите «Уведомить» или включите тестовый режим.'
      : 'При выполнении условия действие будет запущено с проверкой прав автора.';
}
onChange('trigger-dry', (_, el) => showMode(el.form));
onChange('trigger-signal', (value, el) => {
  choices(el.form, value, 'notify');
  showMode(el.form);
});
onChange('trigger-service', (_, el) => advice(el.form));
onChange('trigger-action', (_, el) => {
  advice(el.form);
  showMode(el.form);
});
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
  const request = payload(f);
  if (!canRule('test', request.rule)) throw Error('Недостаточно прав для этой проверки.');
  const response = await panel('trigger-test', request);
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
  if (!canRule('save', body.rule))
    throw Error('Для этого действия необходимы права на условие и результат в одном назначении.');
  const save = async () => {
    if (!(await workflowWrite('trigger-save', { ...body, confirm: true }))) return;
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
