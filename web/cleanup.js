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
  onChange,
  button,
  icon,
  primary,
  heading,
  card,
  badge,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  bytes,
  stamp,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';
import { diskPanel } from './disks.js';
import { hasWorkflows } from './profiles.js';
import { planButton } from './care.js';

const categories = [
  ['Архивы логов', 'events', 'blue'],
  ['Образы Docker', 'layers', 'violet'],
  ['Временные файлы', 'disk', 'gold'],
  ['Старые релизы', 'projects', 'green'],
];
const modes = [
  ['off', 'Выключена'],
  ['report', 'Только отчёт'],
  ['auto', 'Автоочистка'],
];
const days = [
  'Ежедневно',
  'Понедельник',
  'Вторник',
  'Среда',
  'Четверг',
  'Пятница',
  'Суббота',
  'Воскресенье',
];
const pad = (x) => String(x).padStart(2, '0');
let policy, report;

export async function cleanup(signal) {
  const [info, host, disks] = await Promise.all([
    call('cleanup-policy', {}, signal),
    call('overview', {}, signal),
    diskPanel(signal),
  ]);
  policy = info.policy;
  const p = policy;
  const view = html`<section class="card pad col spaceHead">
      <div class="spread wrap">
        <div>
          <div class="small">Свободно на диске</div>
          <div class="largeAmount">${bytes(host.free, 2)}</div>
        </div>
        <div class="actions">
          ${button('inspect', 'К диску', { id: 'disk', symbol: 'disk' })}${primary('preview-clean', 'Предпросмотр очистки', 'list')}
        </div>
      </div>
      <div class="spaceBar">
        <i style="width:${Math.min(100, (host.disk * 100) / (host.host.capacity || 1))}%"></i>
      </div>
      <div class="spread wrap diskLegend">
        <span>Занято ${bytes(host.disk)} из ${bytes(host.host.capacity)}</span
        ><span id="available-clean"></span>
        ${hasWorkflows() ? planButton() : ''}
      </div>
    </section>
    ${disks}
    <div class="careGrid">
      ${card(
        'Что очищать',
        html`<div>
          ${categories.map(
            ([name, symbol, color], i) =>
              html`<div class="cleanRow">
                ${badge(symbol, color)}
                <div class="grow"><b>${name}</b></div>
                <div class="cleanAmount">
                  ${p.days[i]} д.<small>${p.selected[i] ? 'Выбрано' : 'Пропуск'}</small>
                </div>
              </div>`,
          )}
          <button
            type="button"
            class="protect"
            data-action="protection"
            data-help="Тома, базы данных, резервные копии и пользовательские теги сохраняются. Вместе со старой или незавершённой сборкой удаляются её собственные теги Arivo. Защищены активный, предыдущий и три последних релиза."
          >
            ${icon('lock', 16)} Что под защитой
          </button>
        </div>`,
      )}
      ${card(
        'Автоочистка',
        html`<div class="col">
          <h3>${modes.find(([id]) => id === p.mode)[1]}</h3>
          ${p.mode !== 'off' ? html`<p>${days[p.weekday]} · ${pad(p.hour)}:${pad(p.minute)} МСК</p>` : ''}
          <div>${button('cleanup-config', 'Настроить', { symbol: 'settings' })}</div>
        </div>`,
      )}
    </div>
    ${card('Журнал', info.events.length ? html`<div>${info.events.map((j) => html`<div class="list-row"><span>${j.message}</span><small>${stamp(j.ts)}</small></div>`)}</div>` : empty('История операций появится здесь.'))}`;
  return { view };
}
on('cleanup-config', () => {
  const p = policy;
  dialog(
    'Настройки очистки',
    form(
      'clean',
      html`
        ${select('mode', 'Режим', modes, p.mode, 'clean-mode')}
        <div class="grid2" id="schedule-fields" ${p.mode === 'off' ? 'hidden' : ''}>
          ${select(
            'weekday',
            'Повтор',
            days.map((d, i) => [i, d]),
            p.weekday,
          )}${field('at', 'Время · МСК', pad(p.hour) + ':' + pad(p.minute), { type: 'time', required: true })}
        </div>
        <div>
          ${categories.map(
            ([label], i) =>
              html`<div class="spread cleanRow">
                <div class="grow">${toggle('pick' + i, label, p.selected[i])}</div>
                <div class="keep-days">
                  ${field('days' + i, 'Дней', p.days[i], { type: 'number', min: 1, max: 3650, required: true })}
                </div>
              </div>`,
          )}
        </div>
        <small class="gold" id="schedule-warning" ${p.mode === 'auto' ? '' : 'hidden'}
          >В выбранных категориях старые данные будут удаляться автоматически.</small
        >
      `,
    ),
  );
});
onChange('clean-mode', (value) => {
  $('#schedule-fields').hidden = value === 'off';
  $('#schedule-warning').hidden = value !== 'auto';
});
onForm('clean', async (data) => {
  const [hour, minute] = data.at.split(':').map(Number);
  const policy = {
    mode: data.mode,
    weekday: Number(data.weekday),
    hour,
    minute,
    selected: categories.map((_, i) => !!data['pick' + i]),
    days: categories.map((_, i) => Number(data['days' + i])),
  };
  await mutate('save-cleanup', { policy });
  close();
  refresh();
});
on('preview-clean', async (_, buttonEl) => {
  const node = state.node;
  const preview = await call('cleanup-preview');
  if (!buttonEl.isConnected || node !== state.node) return;
  // A legacy agent may include non-selected categories in its list.
  // Never offer to delete a different number of objects than shown.
  const items = preview.items.filter((i) => policy.selected[i.kind]);
  if (
    items.length !== preview.count ||
    items.reduce((sum, row) => sum + row.bytes, 0) !== preview.bytes
  ) {
    throw Error('Состав или правила изменились. Обновите страницу и проверьте список ещё раз.');
  }
  report = { ...preview, items, node };
  $('#available-clean').textContent = 'Можно освободить до ' + bytes(report.bytes);
  const selectItems = report.selectable && policy.mode !== 'report' && items.length > 0;
  dialog(
    'Предпросмотр очистки',
    html`<div class="col" data-clean-preview>
      <div class="spread wrap" aria-live="polite">
        <b id="clean-count">${items.length} объектов</b
        ><span id="clean-sum">До ${bytes(report.bytes)}</span>
      </div>
      ${report.remaining ? html`<small>Осталось ещё ${report.remaining}. После очистки откройте следующий предпросмотр.</small>` : ''}
      ${items.length && policy.mode === 'report' ? html`<small>В режиме отчёта удаление отключено.</small>` : ''}
      ${selectItems ? html`<label class="cleanFile"><input type="checkbox" data-change="clean-all" checked />Выбрать всё</label>` : ''}
      ${
        items.length
          ? html`<div class="disk-points">
              ${items.map(
                (i) =>
                  html`<label class="cleanFile">
                    ${selectItems ? html`<input type="checkbox" data-change="clean-one" value="${i.id}" checked />` : ''}
                    <span class="grow break"
                      >${i.name}<small>${categories[i.kind][0]} · ${i.age} д.</small></span
                    ><span>${bytes(i.bytes)}</span>
                  </label>`,
              )}
            </div>`
          : empty('В выбранных категориях нет устаревших объектов.')
      }
      <div class="actions end">
        ${button('close', 'Закрыть')}${items.length && policy.mode !== 'report' ? button('remove-files', 'Очистить…', { kind: 'danger' }) : ''}
      </div>
    </div>`,
  );
});
const boxes = () => Array.from(document.querySelectorAll('#modal [data-change=clean-one]'));
function recalculate() {
  const list = boxes();
  const checked = list.filter((el) => el.checked);
  const size = report.items.reduce((sum, row, i) => sum + (list[i]?.checked ? row.bytes : 0), 0);
  const all = $('#modal [data-change=clean-all]');
  all.checked = checked.length === list.length;
  all.indeterminate = checked.length > 0 && !all.checked;
  $('#clean-count').textContent = 'Выбрано · ' + checked.length + ' из ' + list.length;
  $('#clean-sum').textContent = 'До ' + bytes(size);
  $('#modal [data-action=remove-files]').disabled = !checked.length;
}
onChange('clean-all', (_, el) => {
  for (const box of boxes()) box.checked = el.checked;
  recalculate();
});
onChange('clean-one', recalculate);
on('remove-files', async (_, b) => {
  const snapshot = report;
  if (state.node !== snapshot.node) throw Error('Сервер изменился. Откройте предпросмотр заново.');
  const ids = boxes()
    .filter((el) => el.checked)
    .map((el) => el.value);
  if (snapshot.selectable && !ids.length) throw Error('Выберите хотя бы один объект.');
  const subset = snapshot.selectable && ids.length !== snapshot.items.length;
  const pick = subset ? { only: ids } : {};
  const chosen = subset ? await call('cleanup-preview', pick, undefined, snapshot.node) : snapshot;
  if (!b.isConnected || state.node !== snapshot.node || snapshot !== report) return;
  if (
    subset &&
    (chosen.snapshot !== snapshot.confirmed ||
      chosen.count !== ids.length ||
      chosen.items.some((i, index) => i.id !== ids[index]))
  ) {
    throw Error('Состав или правила изменились. Откройте предпросмотр заново.');
  }
  const description = html`Будет удалено объектов · ${chosen.count}. Можно освободить до
  ${bytes(chosen.bytes)}. Перед удалением состав будет проверен ещё раз. Отменить удаление нельзя.
  ${chosen.items.length <= 6 ? html`<span class="clean-confirm break">${chosen.items.map((i) => i.name).join(' · ')}</span>` : ''}`;
  confirmAction('Подтвердите очистку', description, 'Удалить', async () => {
    if (state.node !== snapshot.node)
      throw Error('Сервер изменился. Откройте предпросмотр заново.');
    const result = await mutate(
      'cleanup-run',
      { confirmed: chosen.confirmed, ...pick },
      snapshot.node,
    );
    toast('Удалено объектов · ' + result.count);
    refresh();
  });
});
