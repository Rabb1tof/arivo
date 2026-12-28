import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  on,
  onForm,
  button,
  primary,
  heading,
  card,
  empty,
  stamp,
  dialog,
  close,
  confirmAction,
  toast,
  reference,
  shortReference,
} from './components.js';
import { panel, refresh, go } from './client.js';

const labels = {
  waiting: 'Ожидает',
  running: 'Выполняется',
  preparing: 'Проверяем обновление',
  applying: 'Идёт установка',
  verifying: 'Проверяем запуск',
  unchanged: 'Изменений нет',
  done: 'Готово',
  unknown: 'Нужна сверка',
  failed: 'Ошибка',
  paused: 'На паузе',
  stopping: 'Останавливаем после текущего шага',
  cancelled: 'Отменено',
};
const drafts = new WeakMap();
function lines(plan) {
  return html`<div class="col">
    ${plan.steps.map(
      (s, i) =>
        html`<article class="grant-row">
          <div class="spread wrap">
            <b class="break">${i + 1}. ${s.server} · ${s.target.id}</b>
            <small
              class="${s.state === 'done' ? 'good' : ['failed', 'unknown'].includes(s.state) ? 'bad' : ''}"
              >${labels[s.state]}</small
            >
          </div>
          <div class="break">
            ${reference((s.from || 'Установлено') + (s.to ? ' → ' + s.to : ''))}
          </div>
          <small
            >${s.backup ? 'Проверена копия · ' + s.backup.slice(0, 12) : 'Нет управляемых томов'}</small
          >
          ${s.warning ? html`<small class="warn">${s.warning}</small>` : ''}
          ${s.message ? html`<p class="break">${s.message}</p>` : ''}
        </article>`,
    )}
  </div>`;
}
function result(plan) {
  if (!plan) return '';
  const active = ['waiting', 'running'].includes(plan.state);
  return card(
    'Очередь · ' + labels[plan.state],
    html`<div class="col" data-generation="${plan.generation}">
      <small>Окно запуска · ${stamp(plan.start)} — ${stamp(plan.end)}</small>
      ${lines(plan)}
      ${active ? html`<div>${button('wave-stop', 'Приостановить', { id: plan.id })}</div>` : ''}
      ${
        plan.state === 'paused'
          ? html` <small
                >Готовые шаги останутся без изменений. Если поменялась проверенная версия или состав
                данных, завершите очередь и подготовьте новую.</small
              >
              <div class="actions">
                ${
                  plan.steps.some((s) => s.unconfirmed || (s.state === 'unknown' && !s.after))
                    ? html`<small class="warn"
                        >Повторная установка заблокирована. Сверьте активный релиз в карточке
                        инстанса, затем завершите очередь и подготовьте новый план.</small
                      >`
                    : primary(
                        'wave-resume',
                        'Продолжить с шага ' +
                          (plan.steps.findIndex((s) => !['unchanged', 'done'].includes(s.state)) +
                            1),
                        'play',
                        plan.id,
                      )
                }
                ${button('wave-cancel', 'Завершить очередь', { id: plan.id, kind: 'danger' })}
              </div>`
          : ''
      }
    </div>`,
  );
}

function editor(servers) {
  const eligible = servers.flatMap((s) =>
    s.items.map((item) => ({
      node: s.node,
      id: item.id,
      label: s.name + ' · ' + item.id + ' · ' + (shortReference(item.version) || item.method),
    })),
  );
  return card(
    'Порядок установки',
    html`<div class="col">
      <small
        >Добавьте тестовую установку первой. Arivo работает с одним инстансом за раз и перейдёт к
        следующему только после проверки запущенной версии.</small
      >
      ${servers.filter((n) => n.error).map((n) => html`<small class="warn">${n.name} · ${n.error}</small>`)}
      ${
        eligible.length
          ? form(
              'wave-setup',
              html`
                ${select(
                  'next',
                  'Сервер и инстанс',
                  eligible.map((t, i) => [i, t.label]),
                  '0',
                )}
                <div>${button('wave-add', 'Добавить в очередь', { symbol: 'plus' })}</div>
                <div data-order class="col" aria-live="polite"></div>
                ${select(
                  'when',
                  'Когда начать',
                  [
                    ['now', 'После подтверждения'],
                    ['later', 'В окно обслуживания'],
                  ],
                  'now',
                  'os-window',
                )}
                <div data-window class="grid2" hidden>
                  ${field('at', 'Начало по времени браузера', '', { type: 'datetime-local' })}
                  ${select(
                    'minutes',
                    'Продолжительность',
                    [
                      [30, '30 минут'],
                      [60, '1 час'],
                      [120, '2 часа'],
                      [240, '4 часа'],
                    ],
                    60,
                  )}
                </div>
                <small
                  >Вне окна следующий шаг не начнётся. Для основных версий, миграций данных и
                  изменений состава служб сначала обновите инстанс отдельно.</small
                >
              `,
              'Проверить обновления и копии',
            )
          : empty('Нет запущенных инстансов с поддержкой обновления.')
      }
    </div>`,
  );
}

function draw(f) {
  const { options, queue } = drafts.get(f);
  paint(
    f.querySelector('[data-order]'),
    queue.length
      ? html`${queue.map(
          (v, i) =>
            html`<div class="grant-row">
              <b class="break">${i + 1}. ${options[v].label}</b>
              <div class="actions">
                ${button('wave-up', 'Выше', { id: i, disabled: !i })}
                ${button('wave-down', 'Ниже', { id: i, disabled: i === queue.length - 1 })}
                ${button('wave-remove', 'Убрать', { id: i })}
              </div>
            </div>`,
        )}`
      : html`<small>Выберите первую установку.</small>`,
  );
  const next = f.elements.next;
  for (const opt of next.options) opt.disabled = queue.includes(Number(opt.value));
  if (next.selectedIndex === -1 || next.selectedOptions[0]?.disabled)
    next.selectedIndex = [...next.options].findIndex((x) => !x.disabled);
  f.querySelector('[data-action=wave-add]').disabled =
    next.selectedIndex === -1 || queue.length >= 16;
}
on('wave-add', (_, b) => {
  const f = b.form;
  const { queue } = drafts.get(f);
  const value = Number(f.elements.next.value);
  if (queue.includes(value) || queue.length >= 16) return;
  queue.push(value);
  draw(f);
});
for (const action of ['wave-up', 'wave-down', 'wave-remove']) {
  on(action, (id, b) => {
    const f = b.form;
    const { queue } = drafts.get(f);
    const from = Number(id),
      to = from + (action === 'wave-up' ? -1 : 1);
    if (action === 'wave-remove') queue.splice(from, 1);
    else if (to >= 0 && to < queue.length) [queue[from], queue[to]] = [queue[to], queue[from]];
    draw(f);
  });
}
onForm('wave-setup', async (data, f) => {
  const { queue, options } = drafts.get(f);
  if (!queue.length) throw Error('Добавьте хотя бы один инстанс.');
  const targets = queue.map((i) => ({ node: options[i].node, id: options[i].id }));
  const request = { targets };
  if (data.when === 'later') {
    const time = Math.floor(Date.parse(data.at) / 1000);
    if (!Number.isFinite(time) || time <= Math.floor(Date.now() / 1000) + 60)
      throw Error('Укажите будущее время начала.');
    request.start = time;
    request.end = time + Number(data.minutes) * 60;
  }
  const r = await panel('app-update-plan', request);
  if (!f.isConnected) return;
  const changes = r.steps.filter((s) => s.state === 'waiting').length;
  const warning = r.steps.some((s) => s.warning);
  dialog(
    'Проверено инстансов · ' + r.steps.length,
    html`<div class="col">
      <small>Окно запуска · ${stamp(r.start)} — ${stamp(r.end)}</small>${lines(r)}
      ${
        changes
          ? form(
              'wave-confirm',
              html`<p>
                  Приложения перезапустятся по очереди. При ошибке остальные инстансы продолжат
                  работать на своих версиях.
                </p>
                ${warning ? toggle('reviewed', 'Проверил совместимость и отсутствие миграций данных', false) : ''}`,
              request.start ? 'Запланировать обновление' : 'Начать обновление',
            )
          : empty('Обновлений для выбранных приложений нет.')
      }
      <div>${button('close', 'Назад к списку')}</div>
    </div>`,
  );
  if (changes) drafts.set($('[data-form=wave-confirm]'), { targets, r, warning });
});
onForm('wave-confirm', async (data, f) => {
  const { targets, r, warning } = drafts.get(f);
  if (warning && !data.reviewed) throw Error('Сначала проверьте совместимость изменений.');
  await panel('app-update-start', {
    targets,
    id: r.id,
    created: r.created,
    start: r.start,
    end: r.end,
    confirm: true,
    reviewed: !!data.reviewed,
  });
  close();
  refresh();
  toast('Очередь сохранена');
});
for (const [action, title, copy] of [
  [
    'wave-stop',
    'Приостановить очередь',
    'Текущий шаг завершится. Следующий инстанс будет ждать вашего решения.',
  ],
  [
    'wave-cancel',
    'Завершить очередь',
    'Оставшиеся шаги отменятся. Уже установленные версии сохранятся.',
  ],
  [
    'wave-resume',
    'Продолжить обновление',
    'Откроется новое окно на один час. Успешные шаги пропускаются. Сначала повторим проверку версии и копии.',
  ],
]) {
  on(action, (id, b) => {
    const generation = Number(b.closest('[data-generation]')?.dataset.generation);
    if (!Number.isSafeInteger(generation)) throw Error('Обновите страницу для проверки очереди.');
    return confirmAction(
      title + '?',
      copy,
      title,
      async () => {
        await panel(action === 'wave-resume' ? 'app-update-resume' : 'app-update-stop', {
          id,
          generation,
          ...(action === 'wave-resume'
            ? {}
            : { intent: action === 'wave-stop' ? 'pause' : 'cancel' }),
          confirm: true,
        });
        refresh();
      },
      action === 'wave-cancel' ? 'danger' : 'primary',
    );
  });
}
on('wave-open', () => go('updates', 'apps'));
export async function batches(signal) {
  const { plan } = await panel('app-update-status', {}, signal);
  const editable = !plan || ['done', 'cancelled'].includes(plan.state);
  const servers = editable ? (await panel('app-update-options', {}, signal)).servers : [];
  let timer;
  return {
    view: html`<div class="col">
      ${heading('Обновление приложений по очереди', button('go', 'К обновлениям', { id: 'updates' }))}
      ${result(plan)} ${editable ? editor(servers) : ''}
    </div>`,
    mount() {
      const f = $('[data-form=wave-setup]');
      if (f) {
        const options = servers.flatMap((s) =>
          s.items.map((item) => ({ node: s.node, id: item.id, label: s.name + ' · ' + item.id })),
        );
        drafts.set(f, { options, queue: [] });
        draw(f);
      }
      if (['waiting', 'running', 'stopping'].includes(plan?.state)) {
        timer = setInterval(() => {
          if (!$('#modal').open && !document.hidden) refresh();
        }, 4000);
      }
    },
    dispose() {
      clearInterval(timer);
    },
  };
}
