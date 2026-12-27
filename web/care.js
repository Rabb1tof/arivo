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

export const planButton = () => button('care-open', 'Подготовить план', { symbol: 'list' });
on('care-open', () => go('jobs', 'care'));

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
      >Свободное место · минимум ${p.spec.min_free_mib} МиБ. Серверы будут обработаны по
      порядку.</small
    >
    ${p.message ? html`<p role="status" class="break ${p.state === 'paused' ? 'warn' : ''}">${p.message}</p>` : ''}
    ${p.blocked.map((s) => html`<p class="warn break" role="alert">${s}</p>`)}
    ${p.servers.map(
      (host, i) =>
        html`<section class="workflow-host">
          <h3 class="break">${i + 1}. ${host.name || title(host.node)}</h3>
          <small
            >Свободно при проверке · ${bytes(host.free)}. Отчёт ·
            ${host.channels.map((k) => names[k]).join(', ') || 'только в панели'}</small
          >
          ${host.services.length ? html`<small class="break">Проверить после каждого шага · ${host.services.join(', ')}</small>` : ''}
          ${p.steps.filter((v) => v.index === i).map(stage)}
          ${!review && p.steps.some((v) => v.index === i && v.reboot) ? button('care-os', 'Открыть системные пакеты', { id: host.node }) : ''}
        </section>`,
    )}
    ${p.risk ? html`<p>Пауза может понадобиться для записи копий, перезапуска служб и обновления приложений. Автоматический откат ОС или изменений схемы базы не гарантируется. Перезагрузка запрашивается отдельно.</p>` : html`<small>Проверки состояния не требуют простоя.</small>`}
  </div>`;
}
function summary(p) {
  const paused = p.state === 'paused';
  const expired = p.end <= Date.now() / 1000;
  return card(
    'План обслуживания · ' + p.author,
    html`<div class="col" data-current-plan>
      ${planView(p)}
      ${paused ? html`<small>${expired ? 'Время запуска истекло. Отмените оставшиеся шаги и подготовьте новый план.' : 'После устранения причины продолжите с текущего шага. Подтверждённые операции повторно не отправляются. Если версии изменились, отмените остаток и пересчитайте план.'}</small>` : ''}
      <div class="actions">
        ${button('go', 'Журнал', { id: 'events', symbol: 'events' })}
        ${['done', 'cancelled'].includes(p.state) ? button('care-open', 'Новый план', { kind: 'primary' }) : ''}
        ${paused && !expired ? primary('care-resume', 'Продолжить', 'rotate') : ''}
        ${['running', 'waiting', 'paused'].includes(p.state) ? button('care-stop', paused ? 'Отменить оставшиеся шаги' : 'Приостановить', { kind: paused ? 'danger' : '' }) : ''}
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
  const { plan } = await panel('care-status', {}, signal);
  let timer;
  const active = plan && !['done', 'cancelled'].includes(plan.state);
  const page = { plan, signal };
  return {
    view: html`<div id="care-flow" class="col">
      ${heading('Обслуживание по шагам', button('go', 'К заданиям', { id: 'jobs' }))}
      ${
        active || (plan && state.tab === 'result')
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
              <div id="care-choose">${pickServers(state.nodes)}</div>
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
      <span>Свободно ${bytes(options.free)}</span>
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
          ${field('minimum', 'Оставить свободными, МиБ', 512, { type: 'number', required: true, min: 1, max: 1000000000 })}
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
  const review = $('#care-review');
  paint(
    review,
    card(
      '3. Проверка и запуск',
      form(
        'care-confirm',
        html`
          ${planView(p, true)}
          ${!p.blocked.length && p.risk ? toggle('impact', 'Проверил влияние изменений, совместимость и возможность простоя', false) : ''}
          <div>${button('care-edit', 'Изменить план')}</div>
        `,
        p.blocked.length ? '' : p.start > Date.now() / 1000 ? 'Запланировать' : 'Запустить план',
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
  await panel('care-start', { ...p.spec, id: p.id, confirm: true, impact: !!d.impact });
  if (f.isConnected) {
    toast('План принят');
    go('jobs', 'care', 'result');
  }
});
on('care-os', (node) =>
  window.dispatchEvent(
    new CustomEvent('task-open', { detail: { node, route: 'updates', id: 'system' } }),
  ),
);
on('care-resume', () => {
  const p = ctx().plan;
  confirmAction(
    'Продолжить обслуживание?',
    html`${p.message}. Будут выполнены оставшиеся действия с повторной проверкой связи и прав.
    ${p.risk ? 'Возможен перезапуск служб и простой приложений.' : ''}`,
    'Продолжить',
    async () => {
      await panel('care-resume', { id: p.id, cycle: p.cycle, confirm: true, impact: p.risk });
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
      await panel('care-stop', { id: p.id, cycle: p.cycle, confirm: true });
      refresh();
    },
  );
});
