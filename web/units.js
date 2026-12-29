import {
  $,
  html,
  field,
  form,
  on,
  onForm,
  button,
  card,
  stamp,
  bytes,
  facts,
  dialog,
  close,
  toast,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';

const labels = {
  enabled: 'Включён',
  disabled: 'Отключён',
  'enabled-runtime': 'До перезагрузки',
  static: 'Через зависимости',
  masked: 'Заблокирован',
  'masked-runtime': 'Временно заблокирован',
  indirect: 'Косвенный',
  generated: 'Сгенерирован',
  transient: 'Временная служба',
  alias: 'Псевдоним',
  linked: 'Связанный файл',
  'linked-runtime': 'Временная ссылка',
  active: 'Активна',
  inactive: 'Неактивна',
  activating: 'Запускается',
  deactivating: 'Останавливается',
  failed: 'Ошибка',
  reloading: 'Перечитывает настройки',
  running: 'Работает',
  dead: 'Остановлена',
  exited: 'Процесс завершён',
  success: 'Успешно',
  'exit-code': 'Ошибка завершения',
  'oom-kill': 'Остановлена из-за нехватки памяти',
  timeout: 'Истекло время ожидания',
  signal: 'Сигнал',
  resources: 'Недостаточно ресурсов',
};
const wording = (v) => labels[v] || v || 'Нет данных';
const list = (rows) => (rows?.length ? rows.join(', ') : 'Не указаны');
const tick = (time) =>
  Number.isFinite(time) && time > 0 && time < 9e18
    ? stamp(time > 1e14 ? time / 1e6 : time > 1e11 ? time / 1000 : time)
    : 'Нет данных';
const limit = (v, format) => (v != null ? format(v) : 'Не задан или недоступен');
const snapshots = new WeakMap();
export const startup = (s) => (s.autostart ? 'Автозапуск · ' + wording(s.autostart) : '');
function outcome(u) {
  if (!u.exit?.time) return 'Нет сведений о завершении';
  const code = u.exit.code === 1 ? 'код' : u.exit.code === 2 ? 'сигнал' : 'статус';
  return wording(u.result) + ' · ' + code + ' ' + (u.exit.status ?? '—') + ' · ' + u.exit.time;
}
export function unitPanel(s, info, canChange) {
  if (!info) return '';
  if (info.error) return card('Состояние systemd', html`<p>${info.error}</p>`);
  const allowed = canChange && s.manage && info.managed && !s.managed_by && !info.protected;
  const action = info.autostart === 'disabled' ? 'enable' : 'disable';
  const toggleable = ['enabled', 'enabled-runtime', 'disabled'].includes(info.autostart);
  const ports = info.ports?.map(
    (p) => p.protocol.toUpperCase() + ' · ' + p.address + ' · ' + p.port,
  );
  return card(
    'Состояние systemd',
    html`<div class="col" data-unit="${s.id}">
      ${facts([
        ['Сейчас', wording(info.state) + ' · ' + wording(info.sub)],
        ['Автозапуск', wording(info.autostart)],
        ['Последнее завершение', outcome(info)],
        ['Автоматических перезапусков', info.restarts ?? 'Нет данных'],
        ['Слушает', ports ? ports.join(', ') || 'Порты не найдены' : 'Список портов недоступен'],
      ])}
      <div class="actions">
        ${allowed && toggleable ? button('unit-preview', action === 'enable' ? 'Включить автозапуск' : 'Отключить автозапуск', { id: action }) : ''}
        ${allowed ? button('unit-limits', 'Изменить лимиты', { id: s.id }) : ''}
        ${button('event-target', 'История действий', { id: s.id, symbol: 'events' })}
      </div>
      ${
        info.protected
          ? html`<small
              >Служба защищена, управляется приложением или заблокирована в systemd. Изменения здесь
              недоступны.</small
            >`
          : !allowed
            ? html`<small
                >Для изменения автозапуска и лимитов владелец должен разрешить управление в
                настройках этой службы.</small
              >`
            : ''
      }
      ${!toggleable && info.autostart === 'static' ? html`<small>Эта служба запускается через зависимости, таймер или сокет. Независимый автозапуск не предусмотрен.</small>` : ''}
      <details>
        <summary>Ограничения ресурсов</summary>
        ${facts([
          ['Процессор', limit(info.cpu_percent, (v) => v + '%')],
          [
            'Память сейчас',
            info.memory_current == null ? 'Нет данных' : bytes(info.memory_current),
          ],
          ['Порог памяти', limit(info.memory_high, bytes)],
          ['Жёсткий предел', limit(info.memory_max, bytes)],
          ['Задачи сейчас', info.tasks_current ?? 'Нет данных'],
          ['Лимит задач', limit(info.tasks_max, String)],
        ])}
      </details>
      <details>
        <summary>Зависимости и запуск</summary>
        ${facts([
          ['Требуются', list(info.Requires)],
          ['Желательны', list(info.Wants)],
          ['После', list(info.After)],
          ['Перед', list(info.Before)],
          ['Источники запуска', list(info.TriggeredBy)],
        ])}
      </details>
      <details>
        <summary>Таймеры systemd · ${info.timers?.length ?? 'нет данных'}</summary>
        ${info.timers?.map((t) => html`<article class="grant-row"><b class="break">${t.unit}</b><small>Прошлый запуск · ${tick(t.last)} · следующий · ${tick(t.next)}</small></article>`)}
        <small
          >Здесь таймеры доступны для просмотра. Они выполняются отдельно от заданий Arivo.</small
        >
      </details>
    </div>`,
  );
}

export async function inspectUnit(s, signal) {
  if (s.kind !== 'systemd' || state.accessVersion < 6) return null;
  try {
    return await call('unit-info', { id: s.id }, signal);
  } catch (e) {
    if (signal.aborted) throw e;
    return { error: e.message };
  }
}
const limitFields = [
  ['cpu_percent', 'Процессор, %', 102400],
  ['memory_high_mib', 'Порог памяти, МиБ', 16777216],
  ['tasks_max', 'Число задач', 4000000],
];
on('unit-limits', (id) => {
  dialog(
    'Лимиты · ' + id.slice(8),
    form(
      'unit-limits',
      html`
        <p>
          Пустые поля сохраняют текущие значения. Укажите 0, чтобы снять соответствующее
          ограничение.
        </p>
        ${limitFields.map(([key, label, max]) => field(key, label, '', { type: 'number', min: 0, max, placeholder: 'Без изменений' }))}
        <small
          >100% CPU соответствуют одному ядру. Минимум 5%. Порог памяти от 32 МиБ ограничивает
          потребление без смены жёсткого предела. Лимит задач должен быть выше текущего числа
          задач.</small
        >
      `,
      'Проверить изменения',
      id,
    ),
  );
});
onForm('unit-limits', async (d, _, id) => {
  const limits = Object.fromEntries(
    limitFields.filter(([k]) => d[k] !== '').map(([k]) => [k, Number(d[k])]),
  );
  if (!Object.keys(limits).length) throw Error('Заполните хотя бы один лимит.');
  return preview({ id, limits, action: 'limits' });
});
on('unit-preview', (action, b) => preview({ action, id: b.closest('[data-unit]').dataset.unit }));
async function preview(request) {
  const node = state.node;
  const data = await mutate('unit-plan', request, node);
  if (node !== state.node) return;
  const before = data.before;
  const limits = request.action === 'limits';
  const previous = {
    cpu_percent: before.cpu_percent,
    memory_high_mib: before.memory_high == null ? null : before.memory_high / 1024 ** 2,
    tasks_max: before.tasks_max,
  };
  const fields = limits
    ? limitFields
        .filter(([k]) => k in data.limits)
        .map(([k, label]) => [
          label,
          (previous[k] ?? 'Не задан') + ' → ' + (data.limits[k] || 'Снять лимит'),
        ])
    : [
        [
          'Автозапуск',
          wording(before.autostart) +
            ' → ' +
            (request.action === 'enable' ? 'Включить' : 'Отключить'),
        ],
        ['Сейчас', wording(before.state)],
      ];
  dialog(
    'Проверка · ' + request.id.slice(8),
    form(
      'unit-apply',
      html`
        ${facts(fields)}
        <p>
          ${limits ? 'systemd применит ограничения сразу и сохранит их для следующей загрузки. Уменьшение лимитов может замедлить службу.' : 'Изменится запуск при загрузке системы. Текущее состояние процесса не изменится.'}
        </p>
      `,
      'Применить',
    ),
  );
  snapshots.set($('[data-form=unit-apply]'), { request, plan: data.plan, node });
}
onForm('unit-apply', async (_, f) => {
  const { node, request, plan } = snapshots.get(f);
  if (node !== state.node) throw Error('Выберите службу на исходном сервере.');
  await mutate('unit-apply', { ...request, plan, confirm: true }, node);
  close();
  refresh();
  toast('systemd подтвердил новые значения');
});
