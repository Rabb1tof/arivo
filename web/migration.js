// Migration drafts contain only identifiers. The source executor re-reads
// the approved configuration, and encrypted data never enters the browser.
import {
  $,
  html,
  paint,
  form,
  field,
  dialog,
  close,
  on,
  onForm,
  button,
  facts,
  bytes,
  stamp,
  card,
} from './components.js';
import { panel, state, go, call, signedIn } from './client.js';
import { nodeName, unavailable } from './targets.js';
import { installRestic } from './backups.js';

const forms = new WeakMap();
const label = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
export const withData = (app) => app.method === 'compose' && state.accessVersion >= 6;

function resetDialog() {
  const modal = $('#modal');
  modal.scrollTop = 0;
  modal.querySelector('[data-action=close]')?.focus({ preventScroll: true });
}
function contextOf(el) {
  const current = forms.get(el.closest('form'));
  if (!current || current.source !== state.node)
    throw Error('Выбран другой сервер. Откройте перенос заново.');
  return current;
}
function checkbox(name, label) {
  return html`<label class="migration-consent"
    ><input type="checkbox" name="${name}" required /><span>${label}</span></label
  >`;
}
function transferIssue(n) {
  const block = unavailable(n);
  if (block || n.local) return block;
  const version = /^(\d+)\.(\d+)\.(\d+)(?:[-+].+)?$/.exec(n.version || '');
  return version && (+version[1] > 0 || +version[2] >= 18) ? '' : 'Обновите агент до 0.18';
}
function destination({ candidates }, selected) {
  return html`<label class="field"
    >На какой сервер
    <select name="node" aria-label="На какой сервер" required>
      ${candidates.map((n) => html`<option value="${n.id}" ${n.id === selected ? 'selected' : ''} ${transferIssue(n) ? 'disabled' : ''}>${nodeName(n)}${transferIssue(n) ? ' · ' + transferIssue(n) : ''}</option>`)}
    </select>
  </label>`;
}
export function migrationForm(context, packageMessage = '') {
  const { app, source, candidates } = context;
  const draft = context.draft || {};
  const sourceIssue = transferIssue(state.nodes.find((n) => n.id === source));
  const selected = draft.node || candidates.find((n) => !transferIssue(n))?.id;
  const upgrade = sourceIssue || (!selected && candidates.some((n) => !unavailable(n)));
  const bind = app.port || ['mariadb', 'postgres', 'redis'].includes(app.template);
  dialog(
    'Перенос и копии',
    form(
      'migration-review',
      html`
        <div class="spread wrap">
          <b class="break">${app.id} · ${label(source)}</b>
          ${button('migration-settings', 'Только настройки')}
        </div>
        <p>
          Передадим настройки, переменные и именованные тома Docker. Временную копию шифруем. На
          обоих серверах нужны Arivo 0.18 или новее и restic от 0.16. До остановки проверим
          хранилища всех служб. Для анонимных томов сначала перенесите данные в именованные.
        </p>
        ${destination(context, selected)}
        ${packageMessage ? html`<p class="break" role="status">${packageMessage}</p>` : ''}
        <div data-restic-check role="status" class="col" hidden></div>
        ${
          upgrade
            ? html`<div class="col">
                <small class="gold"
                  >${sourceIssue ? label(source) + ' · ' + sourceIssue : 'Обновите агент на сервере назначения.'}
                  Без обновления доступен перенос только настроек.</small
                >
                <div>${button('arivo-versions', 'Панель и агенты', { symbol: 'rotate' })}</div>
              </div>`
            : selected
              ? ''
              : html`<small class="gold"
                  >Нет доступных серверов с правом управления. Проверьте подключения агентов.</small
                >`
        }
        <fieldset class="migration-mode">
          <legend>Что сделать с исходником</legend>
          <div class="placement-list">
            <label class="placement-option">
              <input
                type="radio"
                name="mode"
                value="move"
                ${draft.mode !== 'copy' ? 'checked' : ''}
              />
              <span
                ><b>Перенести с данными</b
                ><small
                  >После переноса исходник останется остановленным. Его файлы сохранятся.</small
                ></span
              >
            </label>
            <label class="placement-option">
              <input
                type="radio"
                name="mode"
                value="copy"
                ${draft.mode === 'copy' ? 'checked' : ''}
              />
              <span
                ><b>Создать независимую копию</b
                ><small
                  >Работающий исходник возобновит работу после снимка. Оба инстанса смогут
                  обращаться к внешним системам.</small
                ></span
              >
            </label>
          </div>
        </fieldset>
        <details class="also-deploy" ${draft.as_instance || draft.bind ? 'open' : ''}>
          <summary>Имя инстанса${bind ? ' и локальный порт' : ''}</summary>
          ${field('as_instance', 'Новое имя инстанса', draft.as_instance || '', { placeholder: app.instance, maxLength: 40, pattern: '[a-z][a-z0-9\\-]{0,39}' })}
          ${bind ? field('bind', 'Порт на localhost', draft.bind || '', { type: 'number', min: 1024, max: 65535, placeholder: 'Выбрать на сервере' }) : ''}
          <small
            >Пустые поля оставляют имя инстанса и автоматический выбор порта. Публичные адреса не
            переносятся.</small
          >
        </details>
        <small>Проверка не останавливает приложение и не передаёт содержимое томов.</small>
      `,
      selected && !sourceIssue ? 'Проверить перенос' : '',
      app.id,
    ),
  );
  const editor = $('[data-form=migration-review]');
  forms.set(editor, context);
  if (selected && !sourceIssue) {
    editor.elements.node.addEventListener('change', () => checkRestic(editor));
    checkRestic(editor);
  }
  resetDialog();
}

const checks = new WeakMap();
async function checkRestic(editor) {
  const context = forms.get(editor);
  const target = editor.elements.node.value;
  const slot = editor.querySelector('[data-restic-check]');
  if (!target) {
    slot.hidden = true;
    return;
  }
  const check = { target };
  checks.set(editor, check);
  slot.hidden = false;
  slot.textContent = 'Проверяем наличие restic на обоих серверах…';
  const results = await Promise.all(
    [context.source, target].map(async (node) => {
      try {
        const status = await call('backup-status', {}, AbortSignal.timeout(12000), node);
        if (status.installed) return '';
        if (status.executor)
          return html`<div class="spread wrap">
            <b class="break">${label(node)} · нет restic</b>
            ${button('migration-restic', 'Установить restic', { id: node, title: 'Установить restic · ' + label(node) })}
          </div>`;
      } catch {
        /* The actual migration review will independently probe versions. */
      }
      return html`<small
        >${label(node)} · Не удалось проверить restic. Выполните проверку переноса.</small
      >`;
    }),
  );
  if (!editor.isConnected || checks.get(editor) !== check || editor.elements.node.value !== target)
    return;
  const issues = results.filter(Boolean);
  slot.hidden = !issues.length;
  if (issues.length) paint(slot, html`${issues}`);
}
on('migration-restic', (node, b) => {
  const editor = b.form;
  const ctx = contextOf(editor);
  const draft = Object.fromEntries(new FormData(editor));
  if (![ctx.source, draft.node].includes(node) || checks.get(editor)?.target !== draft.node)
    throw Error('Выберите сервер заново.');
  const view = $('#view').firstElementChild;
  const valid = () => signedIn() && state.node === ctx.source && view?.isConnected;
  return installRestic(node, valid, (message) => {
    if (valid()) migrationForm({ ...ctx, draft }, message);
  });
});

on('migration-settings', (_, el) => contextOf(el).configuration());
on('migration-edit', (_, el) => migrationForm(contextOf(el)));
on('migration-data', (_, el) => migrationForm(contextOf(el)));
export function rememberConfiguration(context) {
  forms.set($('[data-form=transfer]'), context);
  resetDialog();
}

function checklist(plan) {
  const m = plan.migration;
  const ports = [
    ...plan.ports.map((p) => p.host + '/' + p.protocol),
    ...(plan.publish ? [plan.publish + '/HTTP'] : []),
  ];
  return html`<div class="col migration-list">
    <h3>Проверить вручную</h3>
    <div>
      <b>Адреса и DNS</b
      ><small class="break"
        >${plan.domains.length ? 'Назначьте домены и проверьте DNS · ' + plan.domains.join(', ') : 'Доменов нет. Публичный доступ по умолчанию закрыт.'}
        ${ports.length ? 'Проверьте исходные публикации · ' + ports.join(', ') : ''}</small
      >
    </div>
    <div>
      <b>Вебхуки и фоновые задачи</b
      ><small
        >Смените адреса у внешних сервисов. Проверьте автодеплой и задания на обоих серверах.</small
      >
    </div>
    <div>
      <b>Ключи и подключения</b>
      <small class="break"
        >${m.variables.length ? 'Скопированы значения переменных · ' + m.variables.join(', ') + '. Проверьте привязки к адресу и доступы к внешним базам.' : 'Проверьте внешние ключи и доступ к сторонним системам.'}
        ${m.git ? 'Запуск перенесён из сохранённого Compose. Для дальнейших обновлений настройте Git заново.' : ''}
        ${m.registries ? 'На новом сервере подключите нужные приватные реестры.' : ''}</small
      >
    </div>
  </div>`;
}

function details(plan) {
  const m = plan.migration;
  const s = m.source_profile,
    t = m.target_profile;
  const names = Object.entries(m.volumes);
  const versions = (x) =>
    x.arch + ' · Docker ' + x.docker + ' · Compose ' + x.compose + ' · restic ' + x.restic;
  return html`<details class="also-deploy">
    <summary>Тома и версии на серверах</summary>
    ${facts([
      ['Источник', versions(s)],
      ['Назначение', versions(t)],
      ['Доступно на источнике', bytes(m.source_free)],
      ['Образы для скачивания', t.missing],
      ...names.map(([name, size]) => ['Том · ' + name, bytes(size)]),
    ])}
    <small
      >Базы внутри томов переносятся с теми же версиями образов. Внешние базы и подключённые
      каталоги вне томов не копируются.</small
    >
  </details>`;
}
function summary(plan) {
  const m = plan.migration,
    t = m.target_profile;
  const mode = plan.mode === 'copy';
  const secs = m.sample_speed ? Math.ceil(m.volume_bytes / m.sample_speed) : null;
  const eta =
    secs == null
      ? 'Нет оценки'
      : secs < 60
        ? 'Менее минуты'
        : 'Около ' + Math.ceil(secs / 60) + ' мин';
  return html` ${facts([
      ['Откуда', m.from + ' · ' + m.source_instance],
      ['Куда', plan.targets[0].name + ' · ' + plan.instance],
      ['Томов · ' + Object.keys(m.volumes).length, bytes(m.volume_bytes)],
      ['На новом сервере', bytes(t.free) + ' свободно · нужно от ' + bytes(t.required)],
      ['Пробная скорость', m.sample_speed ? bytes(m.sample_speed) + '/с' : 'Нет данных'],
      ['Передача без подготовки', eta],
      ['Проверка', plan.health ? 'HTTP ' + plan.health : 'Состояние служб'],
      ['Локальный адрес', t.bind ? '127.0.0.1:' + t.bind : 'Без публикации портов'],
    ])}
    ${details(plan)}
    <div class="placement-warning">
      ${
        !m.source_running
          ? 'Исходник уже остановлен. Запустится только новый инстанс.'
          : mode
            ? 'На время снимка ненадолго остановим запись. У двух копий будут одинаковые ключи. Для бота или очереди безопаснее выбрать перенос.'
            : 'Простой включает остановку, снимок, передачу и проверку запуска. При подтверждённой ошибке возобновим работу исходника.'
      }
      DNS и вебхуки переключаются отдельно.
    </div>
    ${checkbox('confirm_data', 'Разрешаю передать данные и ключи приложения на сервер «' + plan.targets[0].name + '».')}
    ${m.source_running ? checkbox('confirm_pause', mode ? 'Согласен на остановку для снимка.' : 'Согласен на простой. После переноса оставлю исходник остановленным.') : ''}
    ${plan.parallel_required ? checkbox('confirm_parallel', 'Разрешаю одновременную работу двух экземпляров и возможную двойную обработку задач.') : ''}
    <div class="actions">${button('migration-edit', 'Изменить параметры')}</div>`;
}

onForm('migration-review', async (data, f, id) => {
  const context = contextOf(f);
  const request = {
    node: data.node,
    source: context.source,
    instance: id,
    bind: Number(data.bind || 0),
    as_instance: (data.as_instance || '').trim(),
    mode: data.mode,
  };
  if (!request.node || request.source === request.node)
    throw Error('Выберите другой доступный сервер.');
  const before = JSON.stringify([...new FormData(f)]);
  const submit = f.querySelector('[type=submit]');
  submit.disabled = true;
  submit.textContent = 'Проверяем оба сервера…';
  let review;
  try {
    review = await panel('migration-review', request);
  } finally {
    submit.disabled = false;
    submit.textContent = 'Проверить перенос';
  }
  if (!f.isConnected || state.node !== context.source) return;
  if (before !== JSON.stringify([...new FormData(f)]))
    throw Error('Параметры изменились. Повторите проверку.');
  const copy = review.mode === 'copy';
  dialog(
    copy ? 'Проверка копии' : 'Проверка переноса',
    form(
      'migration-start',
      summary(review),
      copy ? 'Создать копию' : 'Перенести с данными',
      review.id,
    ),
  );
  forms.set($('[data-form=migration-start]'), { ...context, draft: data, review });
  resetDialog();
});
onForm('migration-start', async (data, f, id) => {
  const { source, review } = contextOf(f);
  const button = f.querySelector('[type=submit]');
  const existing = button.textContent;
  button.disabled = true;
  button.textContent = 'Запускаем…';
  try {
    const plan = await panel('migration-start', {
      id,
      source,
      node: review.targets[0].node,
      confirm_data: !!data.confirm_data,
      confirm_pause: !!data.confirm_pause,
      confirm_stop: review.mode === 'move' && !!data.confirm_pause,
      confirm_parallel: !!data.confirm_parallel,
    });
    if (!f.isConnected || source !== state.node) return;
    close();
    go('placement', plan.id);
  } finally {
    button.disabled = false;
    button.textContent = existing;
  }
});
on('migration-instance', (node, el) => {
  window.dispatchEvent(
    new CustomEvent('task-open', {
      detail: {
        node,
        route: 'project',
        id: el.closest('[data-open-instance]').dataset.openInstance,
      },
    }),
  );
});
function open(node, id, title) {
  return html`<div data-open-instance="${id}">
    ${button('migration-instance', title, { id: node })}
  </div>`;
}

export function migrationResult(plan) {
  const m = plan.migration,
    t = m.target_profile;
  const target = plan.targets[0],
    done = plan.state === 'done',
    pending = plan.state === 'running';
  const sent = m.sent || 0,
    total = m.total || 0;
  const source =
    m.source_running == null || (!done && m.source_checked !== true)
      ? 'Проверьте состояние'
      : m.source_running
        ? 'Работает'
        : 'Остановлен, данные сохранены';
  return card(
    plan.mode === 'copy' ? 'Копирование с данными' : 'Перенос с данными',
    html`<div class="col">
      <div class="break">
        <b>${m.from} · ${m.source_instance} → ${target.name} · ${plan.instance}</b
        ><small> · ${stamp(plan.created)}</small>
      </div>
      <div role="status" class="break ${done ? 'good' : pending ? '' : 'gold'}">
        ${target.message}
      </div>
      ${
        total
          ? html`<div class="col">
              ${pending && m.phase === 'copy' ? html`<progress class="migration-progress" value="${sent}" max="${total}" aria-label="Передано данных"></progress>` : ''}
              <small
                >Передано · ${bytes(sent)} из
                ${bytes(total)}${m.speed ? ' · ' + bytes(m.speed) + '/с' : ''}</small
              >
            </div>`
          : ''
      }
      ${
        pending
          ? html`<small
              >Операция продолжится, если закрыть вкладку. Результат останется в «Проекты →
              Размещения».</small
            >`
          : html`${facts([
                ['Источник', source],
                [
                  'Новая установка',
                  done
                    ? t.bind
                      ? 'Локально · 127.0.0.1:' + t.bind
                      : 'Без внешних адресов'
                    : 'См. состояние операции',
                ],
                ...(done
                  ? [
                      ['Проверено томов', m.checks?.volumes],
                      ['Ответили базы', m.checks?.databases],
                      ['HTTP', plan.health ? 'Проверено · ' + plan.health : 'Проверка не задана'],
                    ]
                  : []),
              ])}
              <div class="actions">
                ${done || plan.state === 'unknown' ? open(target.node, plan.instance, 'Новый инстанс') : ''}
                ${open(plan.source, m.source_instance, 'Исходный инстанс')}
              </div>
              ${
                plan.state === 'unknown'
                  ? html`<div class="col" role="note">
                      <b>Сначала сверьте данные на обоих серверах</b>
                      <span
                        >${plan.mode === 'copy' ? 'Проверьте, где работает каждый обработчик.' : 'Оставьте источник остановленным.'}
                        Проверьте контейнеры, фоновые задачи и последние записи на новом сервере.
                        Сохраните обе копии перед выбором рабочего экземпляра.</span
                      >
                      ${
                        /^arivo-[0-9a-f]{16}$/.test(m.target_key)
                          ? html`<small
                                >Если запуск начался, проверьте на новом сервере квитанцию</small
                              >
                              <code class="break"
                                >/var/lib/arivo-executor/instances/${m.target_key}/migration-pending.json</code
                              >
                              <small
                                >Она блокирует повторную установку. Только после сверки перенесите
                                квитанцию в защищённый архив за пределами каталога Arivo.</small
                              >`
                          : ''
                      }
                    </div>`
                  : ''
              }
              ${done ? checklist(plan) : ''}`
      }
      ${details(plan)}
    </div>`,
  );
}
