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
  const [info, host] = await Promise.all([
    call('cleanup-policy', {}, signal),
    call('overview', {}, signal),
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
      </div>
    </section>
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
  report = { ...preview, node };
  $('#available-clean').textContent = 'Можно освободить до ' + bytes(report.bytes);
  const items = report.items.filter((i) => policy.selected[i.kind]);
  dialog(
    'Предпросмотр очистки',
    html`<div class="col">
      <div class="spread">
        <b>${items.length} объектов</b><span>До ${bytes(report.bytes)}</span>
      </div>
      ${report.remaining ? html`<small>Осталось ещё ${report.remaining}. После очистки откройте следующий предпросмотр.</small>` : ''}
      ${
        items.length
          ? html`<div>
              ${items.map(
                (i) =>
                  html`<div class="cleanFile">
                    <div class="grow break">
                      ${i.name}<small>${categories[i.kind][0]} · ${i.age} д.</small>
                    </div>
                    <span>${bytes(i.bytes)}</span>
                  </div>`,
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
on('remove-files', () =>
  confirmAction(
    'Подтвердите очистку',
    'Удаление ' + report.count + ' объектов необратимо. Список будет проверен повторно.',
    'Удалить',
    async () => {
      if (state.node !== report.node)
        throw Error('Сервер изменился. Откройте предпросмотр заново.');
      const result = await mutate('cleanup-run', { confirmed: report.confirmed }, report.node);
      toast('Удалено объектов: ' + result.count);
      refresh();
    },
  ),
);
