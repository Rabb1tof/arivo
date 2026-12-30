import { dateTime, listText } from './format.js';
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
  maintenance: 'План обслуживания',
  availability: 'Доступность приложения',
  backup: 'Резервная копия',
  catalog: 'Проверить каталог шаблонов',
  updates: 'Проверить обновления',
  disks: 'Измерить рост данных на дисках',
  cleanup: 'Отчёт об очистке',
  inventory: 'Собрать сведения о ПО',
  summary: 'Отправить сводку',
  panel: 'Проверить Arivo',
};
const results = {
  done: 'Готово',
  running: 'Выполняется',
  failed: 'Ошибка',
  unknown: 'Нужно проверить',
  skipped: 'Пропущено',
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
const describe = (j) => (j.builtin === 'updates' ? 'Раз в сутки' : j.cron + ' · ' + j.zone);
const needsReview = (job) => job?.action === 'backup' && !job.backup?.lineage;
const resumeNotice =
  'После сохранения расписание начнёт действовать. Если хотите отложить запуск, сначала поставьте задание на паузу.';
const following = (j) =>
  j.paused
    ? 'На паузе'
    : needsReview(j)
      ? 'После сверки'
      : j.next?.length
        ? dates(j.next, j.zone)[0]
        : '—';
const targetsLabel = (j) =>
  j.builtin === 'availability'
    ? [j.former_observer || name(j.targets[1]), j.former_target || name(j.targets[0])].join(' → ')
    : listText(j.targets.map(name));
const jobState = (j) =>
  needsReview(j)
    ? 'Нужна сверка'
    : j.running
      ? j.action === 'backup'
        ? 'В очереди или выполняется'
        : 'Выполняется'
      : results[j.last?.state] || 'Нет запусков';
let current;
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
            >${j.detached ? 'Сервер отключён · История' : j.builtin ? 'Настроено в разделе' : jobState(j)}</span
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
  if (!signal.aborted) current = { ...data, detached: rules?.detached ?? [] };
  const rows = [...data.jobs, ...data.builtin];
  let tick;
  return {
    view: html`<div class="col">
      ${card(
        'Задания',
        html`<div class="col">
          <small
            >Задания выполняются на панели, даже если закрыть браузер. Время следующего запуска
            указано в поясе задания.</small
          >
          <div class="component-head">
            <span>Задание и серверы</span><span>Следующий запуск</span><span>Результат</span>
          </div>
          ${rows.length ? lines(rows) : empty('Расписаний пока нет.')}
        </div>`,
        html`<div class="actions">
          ${state.accessVersion >= 3 ? button('go', 'Расписание копий', { id: 'backups' }) : ''}${rules ? planButton() : ''}${primary('job-open', 'Добавить задание', 'plus', 'updates')}
        </div>`,
      )}
      ${rules ? rulesView(rules.items) : ''}
      ${
        rules?.detached?.length
          ? card(
              'Правила отключённых серверов',
              html`<div class="col" data-detached-rules>
                <small
                  >Эти правила остановлены. Подключение одноимённого сервера их не
                  возобновит.</small
                >
                ${rules.detached.map(
                  (rule) =>
                    html`<div class="grant-row">
                      <div class="grow break">
                        <b>${rule.name} · ${rule.former_node}</b> <small>${rule.description}</small>
                      </div>
                      ${button('delete-retired-rule', 'Удалить правило', { id: rule.id, kind: 'danger' })}
                    </div>`,
                )}
              </div>`,
            )
          : ''
      }
      ${card(
        'Последние события',
        data.events.length
          ? html`<div class="col">
              ${data.events.slice(0, 20).map(
                (e) =>
                  html`<div class="grant-row">
                    <small>${stamp(e.ts)} · ${e.login || e.actor || 'Панель'}</small>
                    <div class="break">${e.message}</div>
                  </div>`,
              )}
            </div>`
          : empty('История появится после первого запуска.'),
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
  if (!rule) throw Error('Список правил изменился. Обновите страницу.');
  const selected = state.node;
  confirmAction(
    'Удалить остановленное правило?',
    html`${rule.name} · ${rule.former_node}. Правило будет удалено из панели. На сервер ничего не
    отправится.`,
    'Удалить',
    async () => {
      if (state.node !== selected) throw Error('Сервер изменился. Проверьте список правил заново.');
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
    throw Error('Задание или сервер изменились. Откройте актуальные настройки.');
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
        ['Действие', labels[j.action]],
        ['Серверы', targetsLabel(j)],
        ['Расписание', describe(j)],
        ['Следующий запуск', following(j)],
        ...(j.builtin
          ? []
          : [
              ['Результат', jobState(j)],
              ['Пропущено', j.skipped || 0],
            ]),
        ...(j.instance
          ? [
              ['Инстанс', j.instance],
              ['Окно запуска', (j.window_minutes ?? 5) + ' мин после назначенного времени'],
              ['Проверка восстановления', j.verify ? 'Да' : 'Нет'],
            ]
          : []),
        ...(j.last?.at
          ? [
              ['Время', stamp(j.last.at)],
              ['Продолжительность', j.last.duration + ' с'],
              ['Инициатор', j.last.actor],
            ]
          : []),
      ])}
      ${j.last?.targets?.map((r) => html`<div class="grant-row"><b>${name(r.node)}</b><small class="${r.success ? '' : 'warn'}">${r.message}</small></div>`)}
      ${j.last?.message ? html`<small>${j.last.message}</small>` : ''}
      ${needsReview(j) ? html`<p class="gold">В старом расписании нет подтверждения для этой установки приложения. До сверки копии по нему не создаются. Нажмите «Изменить», проверьте инстанс, хранилище и допустимый простой. ${j.paused ? 'После сохранения нажмите «Продолжить», когда будете готовы.' : resumeNotice}</p>` : ''}
      <div class="actions">
        ${
          j.builtin
            ? button('job-origin', 'Открыть настройки', { id: j.id })
            : html` ${button('job-run', 'Запустить сейчас', { id, disabled: !!j.running || needsReview(j), kind: 'primary' })}
              ${button('job-pause', j.paused ? 'Продолжить' : 'Пауза', { id, disabled: j.paused && needsReview(j) })}
              ${button('job-edit', 'Изменить', { id, disabled: !!j.running })}
              ${button('job-delete', 'Удалить', { id, kind: 'danger', disabled: !!j.running })}`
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
    if (selectedJob(id) !== job) throw Error('Проверьте актуальную версию расписания.');
    await panel('job-run', { id, revision: job.revision ?? 0 });
    if (!stillOpen(source, node)) return;
    close();
    toast('Задание запущено');
    refresh();
  };
  if (job.action !== 'backup') return run();
  const target = await inspectBackup(job.targets[0], job.instance);
  if (!stillOpen(opener, node) || selectedJob(id) !== job) return;
  if (!target || !sameBackupTarget(job.backup, target.approval))
    throw Error(
      'Инстанс, назначение или режим запуска изменились. Нажмите «Изменить» и подтвердите условия заново.',
    );
  confirmAction(
    'Запустить копирование сейчас?',
    html`
      <b class="break">${targetsLabel(job)} · ${job.instance}</b><br />
      <span class="break">Хранилище · ${target.location}</span><br />
      ${target.approval.running ? 'На время копирования приложение будет недоступно.' : 'Инстанс останется остановленным.'}
      На начало задания есть ${job.window_minutes ?? 5} мин с момента подтверждения. Если очередь не
      освободится, запуск будет пропущен. Начатое копирование завершится.
    `,
    'Запустить копирование',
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
    'Удалить расписание?',
    html`${job.title}. Установленные приложения сохранятся.`,
    'Удалить',
    async () => {
      const source = $('#modal [data-action=confirm]');
      if (!stillOpen(source, node)) return;
      if (selectedJob(id) !== job)
        throw Error('Задание изменилось. Откройте актуальные настройки.');
      await panel('job-delete', { id, revision: job.revision ?? 0 });
      if (stillOpen(source, node)) refresh();
    },
  );
});

function expression(f) {
  const el = f.elements;
  if (el.period.value === 'cron') return el.cron.value.trim();
  const [h, m] = el.at.value.split(':').map(Number);
  if (!Number.isInteger(m) || !Number.isInteger(h)) throw Error('Выберите время запуска.');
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
  node.textContent = 'Проверяем расписание…';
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
        html`<b>Три ближайших запуска</b
          >${dates(r.next, zone).map((value) => html`<span>${value}</span>`)}<small
            >${cron} · ${zone}</small
          >`,
      );
    } catch (e) {
      if (previews.get(f) === step) node.textContent = e.message;
    }
  }, 260);
}

const periods = [
  ['daily', 'Каждый день'],
  ['week', 'По будням'],
  ['weekly', 'Раз в неделю'],
  ['cron', 'Профи · cron'],
];
const days = ['Воскресенье', 'Понедельник', 'Вторник', 'Среда', 'Четверг', 'Пятница', 'Суббота'];
function backupNotice(target, changed) {
  return html`<span class="break">Хранилище · ${target.location}</span>
    <small>Релиз при проверке · ${target.approval.release.slice(0, 12)}</small>
    ${changed ? html`<p class="gold">Условия изменились или в старом расписании отсутствует подтверждение. Сохраните задание, чтобы использовать показанные условия.</p>` : ''}
    <p>
      ${target.approval.running ? 'На время создания копии приложение будет недоступно. Выберите период с небольшой нагрузкой.' : 'Копирование разрешено только для остановленного инстанса. Запускать его не будем.'}
    </p>`;
}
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
    !opener.isConnected
  )
    return;
  if (backup && !target)
    throw Error('Сначала подключите хранилище резервных копий на этом сервере.');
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
    job ? 'Изменить задание' : 'Новое задание',
    form(
      'scheduled-job',
      html`
        ${job?.paused ? html`<small class="warn">Задание останется на паузе. Чтобы запустить его по расписанию, отдельно нажмите «Продолжить» в карточке.</small>` : needsReview(job) ? html`<p class="gold">${resumeNotice}</p>` : ''}
        ${hasWorkflows() && !job && !backup ? html`<div class="spread wrap"><b>Запуск по расписанию</b>${button('trigger-new', 'По событию')}</div>` : ''}
        ${select(
          'job_action',
          'Действие',
          Object.entries(labels).filter(
            ([id]) =>
              !['panel', 'availability', 'maintenance'].includes(id) &&
              (backup ? id === 'backup' : id !== 'backup'),
          ),
          action,
        )}
        ${field('title', 'Название', job?.title || labels[action] + (backup ? ' · ' + instance : ''), { required: true, maxLength: 80 })}
        ${select(
          'source',
          'Какие версии проверять',
          [
            ['all', 'Все'],
            ['packages', 'Системные пакеты'],
            ['apps', 'Приложения и образы'],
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
                <small
                  >Обновление релиза сохраняет задание. При удалении инстанса, смене хранилища или
                  режима работы потребуется новая сверка.</small
                >
                ${field('window_minutes', 'Окно запуска, мин', job?.window_minutes ?? 5, { type: 'number', min: 1, max: 60, required: true })}
                <small
                  >Копии на одном сервере выполняются по очереди. Если от назначенного времени
                  пройдёт больше указанного срока, задание пропустит этот запуск. Уже начатое
                  копирование завершится.</small
                >
                ${toggle('verify', 'Проверять восстановление после копирования', job?.verify ?? true)}
                <small
                  >Ошибки копирования приходят в колокольчик и в подключённые каналы для срочных
                  уведомлений.</small
                >
              `
            : html` <fieldset>
                <legend>Серверы</legend>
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
        ${select('period', 'Как часто', periods, period)}
        <div class="grid2">
          ${select(
            'day',
            'День недели',
            days.map((v, i) => [i, v]),
            simple ? Number(simple[3]) % 7 || 0 : 0,
          )}
          ${field('at', 'Время', hhmm, { type: 'time' })}
        </div>
        <div data-pro-cron hidden>
          ${field('cron', 'Пять полей cron', cron, { placeholder: '15 9 * * 1-5' })}
          <small
            >Минуты, часы, день месяца, месяц, день недели. Например, 15 9 * * 1-5 — по будням в
            09:15.</small
          >
        </div>
        <label class="field"
          ><span>Часовой пояс</span>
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
        ${toggle('notify', 'Уведомлять по выбранным каналам', job?.notify ?? true)}
        <small
          >Получателей можно выбрать в «Интеграции → Оповещения». Проверка версий ничего не
          устанавливает. Отчёт не удаляет файлы.</small
        >
      `,
      'Сохранить задание',
      job?.id || '',
    ),
  );
  const f = $('[data-form=scheduled-job]');
  f.originalJob = job;
  f.backupTarget = target?.approval;
  f.originNode = state.node;
  // A saved or explicitly edited title is user data, even if it happens
  // to be identical to one of the action labels in this language.
  let suggested = !job;
  f.oninput = (e) => {
    if (e.target.name === 'title') suggested = false;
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
  if (state.node !== selected)
    throw Error('Сервер изменился. Откройте расписание на нужном сервере.');
  if (!b.isConnected) return;
  const found = data.jobs.find(
    (j) => j.action === 'backup' && j.targets.includes(state.node) && j.instance === instance,
  );
  await editJob('backup', found, instance, b);
});
on('job-open', async (kind, b) => {
  const selected = state.node;
  const data = await panel('jobs');
  if (state.node !== selected)
    throw Error('Сервер изменился. Откройте расписание на нужном сервере.');
  if (!b.isConnected) return;
  const found =
    state.route === 'jobs'
      ? null
      : data.jobs.find((j) => j.action === kind && j.targets.includes(state.node));
  await editJob(kind, found, undefined, b);
});
on('job-edit', (id, b) => {
  const job = selectedJob(id);
  return editJob(job.action, job, undefined, b);
});
onForm('scheduled-job', async (data, f, id) => {
  const targets = new FormData(f).getAll('targets');
  if (!targets.length) throw Error('Выберите сервер.');
  const action = data.job_action;
  const prior = f.originalJob;
  if (state.node !== f.originNode)
    throw Error('Сервер изменился. Проверьте адресатов задания заново.');
  if (action === 'backup') {
    const latest = await inspectBackup(targets[0], data.instance);
    if (!stillOpen(f, f.originNode)) return;
    if (!latest) throw Error('Проверьте хранилище резервных копий.');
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
    job: {
      id,
      title: data.title.trim(),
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
  toast('Расписание сохранено');
  go('jobs');
});
