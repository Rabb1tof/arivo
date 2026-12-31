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
  heading,
  on,
  onChange,
  onForm,
  confirmAction,
  toast,
  empty,
  stamp,
  bytes,
} from './components.js';
import { panel, state, go, refresh, backgroundRefresh } from './client.js';
import { nodeName, unavailable } from './targets.js';
import { memberWorkflow, canCare, workflowWrite } from './workflow-access.js';
import { phrase } from './language.js';

const names = { telegram: 'Telegram', discord: 'Discord', mail: 'Почта', webhook: 'Вебхук' };
const states = {
  done: 'Готово',
  running: 'Выполняется',
  failed: 'Остановлено',
  waiting: 'В очереди',
  paused: 'Пауза',
  stopping: 'Завершается шаг',
  cancelled: 'Отменено',
};
const contexts = new WeakMap();
const title = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const block = () => $('#care-flow');
const ctx = () => contexts.get(block());

export const planButton = () => button('care-open', phrase('care.once'), { symbol: 'list' });
on('care-open', () => go(memberWorkflow() ? 'workflows' : 'jobs', 'care'));

function stage(step) {
  const p = step.planned;
  return html`<div class="grant-row">
    <div class="spread wrap">
      <b>${step.label}</b>
      <span class="${step.state === 'failed' ? 'warn' : step.state === 'done' ? 'good' : 'soft'}"
        >${states[step.state]}</span
      >
    </div>
    ${p?.update ? html`<div>${p.from || 'Текущий релиз'} → ${p.to || 'Проверенная версия'}</div>` : ''}
    ${
      p?.packages?.length
        ? html`<details class="workflow-details">
            <summary>Пакеты с зависимостями · ${p.packages.length}</summary>
            <div class="col">
              ${p.packages.map((pkg) => html`<div class="break">${pkg.id} · ${pkg.current || 'Установка'} → ${pkg.version}</div>`)}
              <small
                >Загрузить ${bytes(p.download)} · дополнительно на диске ${bytes(p.space)}</small
              >
              <small>Затронутые службы · ${p.services?.join(', ') || 'Прямых связей нет'}</small>
            </div>
          </details>`
        : ''
    }
    ${step.impact ? html`<small class="gold">${step.impact}</small>` : ''}
    ${step.message ? html`<div>${step.message}</div>` : ''}
    ${step.at ? html`<small>${stamp(step.at)}</small>` : ''}
  </div>`;
}
function planView(p, review = false) {
  return html`<div class="col">
    <div class="spread wrap">
      <b>${review ? 'Проверка плана' : states[p.state]}</b
      ><span>${stamp(p.start)} — ${stamp(p.end)}</span>
    </div>
    <small
      >Свободно на корневом разделе сервера (/) · минимум ${p.spec.min_free_mib} МиБ. Серверы будут
      обработаны по порядку.</small
    >
    ${p.message ? html`<p role="status" class="break ${p.state === 'paused' ? 'warn' : ''}">${p.message}</p>` : ''}
    ${p.blocked.map((s) => html`<p class="warn break" role="alert">${s}</p>`)}
    ${p.servers.map(
      (host, i) =>
        html`<section class="workflow-host">
          <h3 class="break">${i + 1}. ${host.name || title(host.node)}</h3>
          <small
            >Свободно на / при проверке · ${bytes(host.free)}. Отчёт ·
            ${host.channels.map((k) => names[k]).join(', ') || 'только в панели'}</small
          >
          ${host.services.length ? html`<small class="break">Проверить после каждого шага · ${host.services.join(', ')}</small>` : ''}
          ${p.steps.filter((v) => v.index === i).map(stage)}
          ${!review && p.steps.some((v) => v.index === i && v.reboot) ? (memberWorkflow() ? html`<small>Попросите владельца отдельно подтвердить перезагрузку.</small>` : button('care-os', 'Открыть системные пакеты', { id: host.node })) : ''}
        </section>`,
    )}
    ${p.risk ? html`<p>Пауза может понадобиться для записи копий, перезапуска служб и обновления приложений. Автоматический откат ОС или изменений схемы базы не гарантируется. Перезагрузка запрашивается отдельно.</p>` : html`<small>Проверки состояния не требуют простоя.</small>`}
  </div>`;
}
function recoveryHint(p) {
  const recovery = p.steps[p.next]?.recovery;
  if (recovery === 'unknown')
    return 'Результат не подтверждён. Arivo может запросить итог по прежнему номеру, не повторяя команду. Если итог неизвестен, проверьте состояние сервера, отмените остаток и подтвердите новый план.';
  if (recovery === 'not_started')
    return 'Команда не отправлялась исполнителю. Устраните причину и подтвердите продолжение. Arivo заново проверит состав шага перед запуском.';
  if (recovery === 'applied')
    return 'Действие уже выполнено. После продолжения повторится только проверка результата.';
  return 'После устранения причины продолжите с текущего шага. Если версии изменились, отмените остаток и пересчитайте план.';
}
function summary(p) {
  const paused = p.state === 'paused';
  const expired = p.end <= Date.now() / 1000;
  const uncertain = p.steps[p.next]?.recovery === 'unknown';
  return card(
    'План обслуживания · ' + p.author,
    html`<div class="col" data-current-plan>
      ${planView(p)} ${paused ? html`<small data-care-recovery>${recoveryHint(p)}</small>` : ''}
      ${paused && expired ? html`<small>Окно запуска закрылось. Проверьте состояние сервера и отмените оставшиеся шаги перед новым планом.</small>` : ''}
      <div class="actions">
        ${memberWorkflow() ? '' : button('go', 'Журнал', { id: 'events', symbol: 'events' })}
        ${['done', 'cancelled'].includes(p.state) && canCare('plan') ? button('care-open', 'Новый план', { kind: 'primary' }) : ''}
        ${paused && !expired && canCare('resume', p.spec.servers) ? primary('care-resume', uncertain ? 'Сверить и продолжить' : 'Продолжить', 'rotate') : ''}
        ${['running', 'waiting', 'paused'].includes(p.state) && canCare('stop', p.spec.servers) ? button('care-stop', paused ? 'Отменить оставшиеся шаги' : 'Приостановить', { kind: paused ? 'danger' : '' }) : ''}
      </div>
    </div>`,
  );
}
function pickServers(list) {
  return card(
    '1. Выберите серверы',
    form(
      'care-nodes',
      html`
        <p>
          Проверьте порядок. Если один из шагов не пройдёт проверку, следующие серверы останутся без
          изменений.
        </p>
        <div class="workflow-order">
          ${list.map(
            (n) =>
              html`<div class="list-row">
                <label class="row grow"
                  ><input
                    type="checkbox"
                    class="switch"
                    name="servers"
                    value="${n.id}"
                    ${n.id === state.node && !unavailable(n) ? 'checked' : ''}
                    ${unavailable(n) ? 'disabled' : ''}
                  />
                  <span class="break"
                    >${nodeName(n)}${unavailable(n) ? html`<small>${unavailable(n)}</small>` : ''}</span
                  >
                </label>
                ${
                  list.length > 1 && !unavailable(n)
                    ? html`<div class="actions">
                        ${button('care-move', 'Выше', { id: 'up', title: 'Выше · ' + nodeName(n) })}
                        ${button('care-move', 'Ниже', { id: 'down', title: 'Ниже · ' + nodeName(n) })}
                      </div>`
                    : ''
                }
              </div>`,
          )}
        </div>
        <small role="status" data-loading></small>
      `,
      'Выбрать действия',
    ),
  );
}

export async function care(signal) {
  const { plan, busy } = canCare('status')
    ? await panel('care-status', {}, signal)
    : { plan: null };
  const hosts = state.nodes.filter((n) => canCare('options', [{ node: n.id }]));
  if (busy)
    return {
      view: card(
        'План обслуживания',
        empty(
          'Другой автор уже запустил обслуживание. Состав и результаты доступны ему и владельцу.',
        ),
      ),
    };
  const choices = hosts.filter((n) => canCare('plan', [{ node: n.id }]));
  if (!plan && !choices.length && memberWorkflow()) {
    const current = hosts.find((n) => n.id === state.node);
    if (!current)
      return {
        view: card(
          'План обслуживания',
          empty('Нет активного плана. Выберите сервер с правом просмотра состояния.'),
        ),
      };
    const options = await panel('care-options', { node: current.id }, signal);
    return {
      view: card(
        'Готовность к обслуживанию',
        html`<div class="col">
          <b class="break">${title(current.id)} · свободно на / ${bytes(options.free)}</b>
          <span
            >Служб · ${options.services.length} · Инстансов · ${options.instances.length} · Пакетов
            · ${options.packages.length}</span
          >
          <small
            >Доступны сведения этого сервера. Для общего плана нужен доступ к обслуживанию всех
            серверов в одном назначении.</small
          >
        </div>`,
      ),
    };
  }
  let timer;
  const active = plan && !['done', 'cancelled'].includes(plan.state);
  const page = { plan, signal };
  return {
    view: html`<div id="care-flow" class="col">
      ${heading('Обслуживание по шагам', memberWorkflow() ? '' : button('go', 'К заданиям', { id: 'jobs' }))}
      ${
        active || (plan && (state.tab === 'result' || !choices.length))
          ? summary(plan)
          : html`
              ${
                plan
                  ? html`<details class="workflow-details">
                      <summary>Предыдущий план · ${states[plan.state]}</summary>
                      ${summary(plan)}
                    </details>`
                  : ''
              }
              <div id="care-choose">${pickServers(choices)}</div>
              <div id="care-config" hidden></div>
              <div id="care-review" hidden></div>
            `
      }
    </div>`,
    mount() {
      contexts.set(block(), page);
      if (active && plan.state !== 'paused') {
        const watch = () => {
          if (signal.aborted) return;
          if (
            !document.hidden &&
            !$('#modal').open &&
            !document.activeElement?.closest('#care-flow') &&
            !$('#care-flow details[open]')
          )
            backgroundRefresh();
          else timer = setTimeout(watch, 4000);
        };
        timer = setTimeout(watch, 4000);
      }
    },
    dispose() {
      clearTimeout(timer);
    },
  };
}

on('care-move', (dir, b) => {
  const row = b.closest('.list-row');
  const after = dir === 'down';
  const sibling = after ? row.nextElementSibling : row.previousElementSibling;
  if (!sibling) return;
  if (after) sibling.after(row);
  else sibling.before(row);
  b.focus();
});
function checks(key, items, none) {
  return items.length
    ? html`<div class="col workflow-choices">
        ${items.map(
          (i) =>
            html`<label class="row">
              <input type="checkbox" name="${key}" value="${i.id}" ${i.checked ? 'checked' : ''} />
              <span class="grow break"
                >${i.name || i.id}${i.description ? html`<small>${i.description}</small>` : ''}</span
              >
            </label>`,
        )}
      </div>`
    : html`<small>${none}</small>`;
}
function machine(options, i) {
  const node = options.node;
  if (memberWorkflow()) {
    const allow = (key, id) => canCare('plan', [{ node, [key]: [id] }]);
    options = {
      ...options,
      services: options.services.filter((s) => allow('services', s.id)),
      packages: options.packages.filter((p) => allow('packages', p.id)),
      instances: options.instances.map((r) => ({
        ...r,
        backup: r.backup && allow('backups', r.id),
        update: r.update && allow('apps', r.id),
      })),
      channels: options.channels.filter((c) => allow('channels', c)),
    };
  }
  const monitored = options.services
    .filter((s) => s.monitor)
    .slice(0, 32)
    .map((s) => s.id);
  const updateList = options.packages.map((p) => ({
    id: p.id,
    description: p.current + ' → ' + p.version + (p.security ? ' · безопасность' : ''),
  }));
  return html`<section class="workflow-host" data-plan-node="${node}">
    <div class="spread wrap">
      <h3 class="break">${i + 1}. ${title(node)}</h3>
      <span>Свободно на / ${bytes(options.free)}</span>
    </div>
    ${options.reboot ? html`<small class="gold">Сервер уже ожидает перезагрузки. Её нужно согласовать отдельно.</small>` : ''}
    ${options.warnings.map((x) => html`<small>${x}</small>`)}
    <details class="workflow-details">
      <summary>Службы для проверки · ${options.services.length}</summary>
      <small
        >После каждого шага проверим выбранные службы. По умолчанию отмечены до 32 служб, за
        которыми наблюдает Arivo.</small
      >
      ${checks(
        'services' + i,
        options.services.map((r) => ({ ...r, checked: monitored.includes(r.id) })),
        'Нет работающих сторонних служб.',
      )}
    </details>
    <details class="workflow-details">
      <summary>Копирование и тест восстановления</summary>
      ${checks(
        'backups' + i,
        options.instances.filter((r) => r.backup),
        'Нет инстансов Compose.',
      )}
    </details>
    <details class="workflow-details">
      <summary>Системные пакеты · ${updateList.length}</summary>
      ${updateList.length ? html`<small>Выберите до 128 доступных пакетов. Удержанные пакеты исключены.</small>` : ''}
      ${checks('packages' + i, updateList, 'Подходящих обновлений пока нет.')}
    </details>
    <details class="workflow-details">
      <summary>Обновление приложений</summary>
      ${checks(
        'apps' + i,
        options.instances.filter((r) => r.update),
        'Нет работающих приложений с поддержкой проверки версий.',
      )}
    </details>
    <details class="workflow-details">
      <summary>Получатели отчёта</summary>
      ${checks(
        'channels' + i,
        options.channels.map((id) => ({ id, name: names[id] })),
        'Нет получателей сводки. Настройте их в разделе «Интеграции → Оповещения».',
      )}
      <small
        >В журнале панели останется общий результат. Каждый получатель увидит только свой
        сервер.</small
      >
    </details>
    <small class="break" role="status" data-plan-count></small>
  </section>`;
}
function counts(f) {
  f.querySelectorAll('[data-plan-node]').forEach((el, i) => {
    const choices = new FormData(f);
    el.querySelector('[data-plan-count]').textContent = [
      ['services', 'Службы'],
      ['backups', 'Копии'],
      ['packages', 'Пакеты'],
      ['apps', 'Приложения'],
      ['channels', 'Получатели'],
    ]
      .map(([key, label]) => label + ' · ' + choices.getAll(key + i).length)
      .join('   ');
  });
}
onForm('care-nodes', async (_, f) => {
  const page = ctx();
  const nodes = new FormData(f).getAll('servers');
  if (!nodes.length || nodes.length > 8) throw Error('Выберите от одного до восьми серверов.');
  const output = f.querySelector('[data-loading]');
  const options = [];
  try {
    for (const node of nodes) {
      output.textContent = 'Получаем настройки · ' + title(node);
      options.push(await panel('care-options', { node }, page.signal));
      if (!f.isConnected || ctx() !== page) return;
    }
  } finally {
    output.textContent = '';
  }
  if (nodes.join() !== new FormData(f).getAll('servers').join())
    throw Error('Изменился порядок серверов. Загрузите настройки заново.');
  const target = $('#care-config');
  paint(
    target,
    card(
      '2. Что сделать',
      form(
        'care-plan',
        html`
          <small
            >Место и связь проверяются всегда. Копии, обновления, службы и получателей выберите для
            каждого сервера.</small
          >
          ${options.map(machine)}
          ${field('minimum', 'Оставить свободными на разделе / сервера, МиБ', 512, { type: 'number', required: true, min: 1, max: 1000000000 })}
          <div class="grid2">
            ${field('start', 'Начало по времени браузера', '', { type: 'datetime-local', hint: 'Оставьте пустым для запуска сразу после подтверждения.' })}
            ${select(
              'duration',
              'Окно запуска',
              [
                [30, '30 минут'],
                [60, '1 час'],
                [120, '2 часа'],
                [240, '4 часа'],
              ],
              120,
            )}
          </div>
          <small
            >Пустая дата — сразу после подтверждения. По окончании окна новые операции не начнутся.
            Текущий шаг завершится штатно.</small
          >
          <div>${button('care-edit-nodes', 'Изменить серверы')}</div>
          <small role="status" data-checking></small>
        `,
        'Проверить план',
      ),
    ),
  );
  page.options = options;
  const formEl = target.querySelector('form');
  counts(formEl);
  formEl.addEventListener('change', () => counts(formEl));
  $('#care-choose').hidden = true;
  target.hidden = false;
  target.scrollIntoView({ block: 'start' });
});
on('care-edit-nodes', () => {
  $('#care-config').hidden = true;
  $('#care-choose').hidden = false;
  $('#care-choose').scrollIntoView({ block: 'start' });
});
on('care-edit', () => {
  $('#care-review').hidden = true;
  $('#care-config').hidden = false;
  $('#care-config').scrollIntoView({ block: 'start' });
});
onForm('care-plan', async (d, f) => {
  const page = ctx();
  const selection = new FormData(f);
  const servers = page.options.map(({ node }, i) => ({
    node,
    ...Object.fromEntries(
      ['services', 'backups', 'packages', 'apps', 'channels'].map((key) => [
        key,
        selection.getAll(key + i),
      ]),
    ),
  }));
  if (!canCare('plan', servers))
    throw Error(
      'Для этой комбинации серверов и действий нужно одно полное назначение. Проверьте выбор.',
    );
  const start = d.start ? Math.floor(Date.parse(d.start) / 1000) : Math.floor(Date.now() / 1000);
  if (!Number.isFinite(start)) throw Error('Выберите корректное время.');
  const marker = f.querySelector('[data-checking]');
  marker.textContent = 'Сверяем место, версии и права…';
  let p;
  try {
    p = await panel(
      'care-plan',
      { servers, min_free_mib: Number(d.minimum), start, end: start + Number(d.duration) * 60 },
      page.signal,
    );
  } finally {
    marker.textContent = '';
  }
  if (!f.isConnected || ctx() !== page || $('#care-config').hidden) return;
  if (new URLSearchParams(selection).toString() !== new URLSearchParams(new FormData(f)).toString())
    throw Error('Настройки изменились. Проверьте план ещё раз.');
  page.preview = p;
  const startAllowed = canCare('start', p.spec.servers);
  const review = $('#care-review');
  paint(
    review,
    card(
      '3. Проверка и запуск',
      form(
        'care-confirm',
        html`
          ${planView(p, true)}
          ${!startAllowed ? html`<small>Доступна проверка. Для запуска нужны права на все выбранные действия в одном назначении.</small>` : !p.blocked.length && p.risk ? toggle('impact', 'Проверил влияние изменений, совместимость и возможность простоя', false) : ''}
          <div>${button('care-edit', 'Изменить план')}</div>
        `,
        p.blocked.length || !startAllowed
          ? ''
          : memberWorkflow()
            ? 'Отправить владельцу'
            : p.start > Date.now() / 1000
              ? 'Запланировать'
              : 'Запустить план',
      ),
    ),
  );
  $('#care-config').hidden = true;
  review.hidden = false;
  review.scrollIntoView({ block: 'start' });
});
onForm('care-confirm', async (d, f) => {
  const p = ctx().preview;
  if (!p || p.blocked.length) throw Error('Сначала устраните замечания.');
  if (p.risk && !d.impact) throw Error('Подтвердите возможное влияние изменений.');
  if (!canCare('start', p.spec.servers)) throw Error('Проверьте права на запуск плана.');
  if (
    !(await workflowWrite('care-start', { ...p.spec, id: p.id, confirm: true, impact: !!d.impact }))
  )
    return;
  if (f.isConnected) {
    toast('План принят');
    go(memberWorkflow() ? 'workflows' : 'jobs', 'care', 'result');
  }
});
on('care-os', (node) =>
  window.dispatchEvent(
    new CustomEvent('task-open', { detail: { node, route: 'updates', id: 'system' } }),
  ),
);
on('care-resume', () => {
  const p = ctx().plan;
  const uncertain = p.steps[p.next]?.recovery === 'unknown';
  confirmAction(
    uncertain ? 'Сверить результат и продолжить?' : 'Продолжить обслуживание?',
    html`<div class="col">
      <p>${recoveryHint(p)}</p>
      <p>
        ${uncertain ? 'Следующие действия начнутся только после подтверждения результата на сервере.' : 'Сначала проверим связь и права.'}
        ${p.risk ? 'Возможен перезапуск служб и простой приложений.' : ''}
      </p>
    </div>`,
    memberWorkflow() ? 'Отправить владельцу' : uncertain ? 'Сверить и продолжить' : 'Продолжить',
    async () => {
      if (
        !(await workflowWrite('care-resume', {
          id: p.id,
          cycle: p.cycle,
          confirm: true,
          impact: p.risk,
        }))
      )
        return;
      refresh();
    },
    'primary',
  );
});
on('care-stop', () => {
  const p = ctx().plan;
  const cancel = p.state === 'paused';
  confirmAction(
    cancel ? 'Отменить оставшиеся шаги?' : 'Приостановить обслуживание?',
    cancel
      ? 'Выполненные изменения и созданные копии сохранятся.'
      : 'Уже начатая операция завершится штатно. Следующий шаг не начнётся.',
    cancel ? 'Отменить шаги' : 'Приостановить',
    async () => {
      if (!(await workflowWrite('care-stop', { id: p.id, cycle: p.cycle, confirm: true }))) return;
      refresh();
    },
  );
});
