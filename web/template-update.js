import {
  $,
  html,
  dialog,
  button,
  on,
  onForm,
  field,
  toggle,
  form,
  facts,
  close,
  stamp,
  bytes,
  toast,
} from './components.js';
import { state, call, mutate, go } from './client.js';

const titles = {
  added: 'Новая служба',
  removed: 'Удаление службы',
  source: 'Другой источник',
  tag: 'Новая версия',
  digest: 'Изменился digest образа',
  configuration: 'Изменились настройки',
  same: 'Без изменений',
};
const plans = new WeakMap();
const label = (v) => (!v?.length ? 'Нет' : v.join(', '));
const short = (v) => v?.replace(/^sha256:/, '').slice(0, 12) || 'Не сохранена';
function component(row) {
  return html`<section class="version-row">
    <div class="spread wrap">
      <b>${row.service}</b>
      <small class="${row.major ? 'warn' : ''}"
        >${row.major ? 'Новая основная версия' : titles[row.change]}</small
      >
    </div>
    ${row.from ? html`<small class="break">${row.from}</small>` : ''}
    ${row.to && row.from !== row.to ? html`<strong class="break">→ ${row.to}</strong>` : ''}
    ${row.next_digest && row.current_digest !== row.next_digest ? html`<small>Содержимое образа · ${short(row.current_digest)} → ${short(row.next_digest)}</small>` : ''}
    ${row.variables.length ? html`<small class="break">Изменились переменные · ${label(row.variables)}</small>` : ''}
    ${row.mounts_before?.length || row.mounts_after?.length ? html`<small class="break">Тома · ${label(row.mounts_before)}${label(row.mounts_before) !== label(row.mounts_after) ? ' → ' + label(row.mounts_after) : ''}</small>` : ''}
    ${row.was.length || row.needs.length ? html`<small class="break">Права · ${label(row.was)} → ${label(row.needs)}</small>` : ''}
  </section>`;
}
const ports = (items) =>
  items
    ?.map(
      (p) =>
        p.host +
        '/' +
        p.protocol.toUpperCase() +
        ' → ' +
        p.target +
        (p.public ? ' (снаружи)' : ' (локально)'),
    )
    .join(', ') || 'Нет';
export async function reviewTemplate(id, values = {}) {
  const node = state.node;
  dialog(
    'Сравнение с каталогом',
    html`<div id="checking-recipe" class="row">
      <i class="task-ring"></i>Сверяем образы, настройки и резервные копии…
    </div>`,
  );
  const marker = $('#checking-recipe');
  let r;
  try {
    r = await call('template-plan', { id, values });
  } catch (e) {
    if (marker.isConnected)
      dialog('Не удалось проверить шаблон', html`<p role="alert">${e.message}</p>`);
    return;
  }
  if (node !== state.node || !marker.isConnected || !$('#modal').open) return;
  const ready = r.changed && !r.blocked.length;
  dialog(
    'Обновить · ' + id,
    html`<div class="col" id="recipe-review">
      <b>${r.template} · ${r.current}${r.current !== r.next ? ' → ' + r.next : ''}</b>
      <small>Редакция ${short(r.installed)} → ${short(r.revision)} · ${r.arch}</small>
      ${!r.changed && !r.blocked.length ? html`<p role="status">Изменений в каталоге и образах не найдено.</p>` : ''}
      ${r.services.map(component)}
      <details>
        <summary>Настройки, порты и место</summary>
        ${facts([
          ['Останутся домены', label(r.domains)],
          ['Порт приложения', r.port || 'Нет'],
          ['Локальный порт', r.bind || 'Не задан'],
          ['Публичный порт', r.publish || 'Не задан'],
          ['Порты инстанса', ports(r.ports)],
          ['В новом шаблоне', ports(r.defaults)],
          ['Тома', label(r.volumes_before) + ' → ' + label(r.volumes_after)],
          ['Сохранятся значения', label(r.retained)],
          ['Новые секреты', label(r.generated)],
          ['Место', bytes(r.free) + ' свободно · требуется ' + r.disk + ' ГиБ'],
          [
            'Копия',
            r.backup ? short(r.backup) : r.needs_backup ? 'Требуется проверка' : 'Нет томов',
          ],
        ])}
      </details>
      ${r.generated.length ? html`<p>Для новых секретов Arivo сгенерирует значения. Ваши ключи сохранятся.</p>` : ''}
      ${r.legacy ? html`<p class="warn">У прежней установки нет сохранённой редакции. Сверьте службы, тома, порты и настройки.</p>` : ''}
      ${r.blocked.map((s) => html`<p class="warn break">${s}</p>`)}
      ${r.needs_backup ? html`<div class="actions">${button('backup-start', 'Создать и проверить копию', { id })}${button('recipe-backups', 'К списку копий', { id })}</div>` : ''}
      ${
        r.added.length
          ? form(
              'recipe-values',
              html` <small
                  >Новые параметры. Если поле необязательное, оставьте его пустым для значения из
                  шаблона.</small
                >
                ${r.added.map((f) => field(f.key, f.key, values[f.key] || '', { required: f.required }))}`,
              'Пересчитать план',
              id,
            )
          : ''
      }
      ${
        ready
          ? form(
              'recipe-approve',
              html` <p>
                  Приложение перезапустится. Проверим запуск и при ошибке попробуем вернуть прежнюю
                  версию. Откат образа не отменяет миграцию данных.
                </p>
                <small
                  >План действует до ${stamp(r.expires)}. Изменения требуют повторной
                  проверки.</small
                >
                ${r.legacy ? toggle('legacy', 'Сверил состав с прежней установкой', false) : ''}
                ${r.major ? toggle('major', 'Подтверждаю переход на новую основную версию', false) : ''}
                <span role="status"></span>`,
              'Обновить и проверить',
              id,
            )
          : ''
      }
      <div class="actions">
        ${button('close', 'Закрыть')}${button('recipe-review', 'Сравнить заново', { id, symbol: 'rotate' })}
      </div>
    </div>`,
  );
  plans.set($('#recipe-review'), { node, r, values });
  const approve = $('[data-form=recipe-approve]');
  if (approve)
    approve.onchange = () => {
      const notice = approve.querySelector('[role=alert]');
      if (notice) notice.textContent = '';
    };
}
on('recipe-review', (id) => reviewTemplate(id));
on('recipe-backups', (id) => {
  close();
  go('backups', id);
});
onForm('recipe-values', (d, _, id) =>
  reviewTemplate(id, Object.fromEntries(Object.entries(d).filter(([, v]) => v))),
);
onForm('recipe-approve', async (d, f, id) => {
  const prior = plans.get($('#recipe-review'));
  if (!prior || prior.node !== state.node || prior.r.id !== id)
    throw Error('Повторите сравнение на выбранном сервере.');
  const { r, values } = prior;
  if (r.major && !d.major) throw Error('Подтвердите смену основной версии.');
  if (r.legacy && !d.legacy) throw Error('Подтвердите сверку установки.');
  const editable = $('[data-form=recipe-values]');
  if (editable && r.added.some((k) => editable.elements[k.key].value !== (values[k.key] || '')))
    throw Error('Изменились параметры. Сначала пересчитайте план.');
  f.querySelector('[role=status]').textContent = 'Готовим образы и проверяем запуск…';
  let response;
  try {
    response = await mutate(
      'template-apply',
      {
        id,
        values,
        approval: {
          plan: r.plan,
          expires: r.expires,
          confirm: true,
          major: !!d.major,
          reviewed_legacy: !!d.legacy,
        },
      },
      prior.node,
    );
  } finally {
    f.querySelector('[role=status]').textContent = '';
  }
  if (f.isConnected) {
    close();
    go('project', id);
  }
  toast(
    'Версия ' +
      response.version +
      ' · ' +
      (response.http ? 'запуск и HTTP проверены' : 'запуск проверен'),
  );
});
