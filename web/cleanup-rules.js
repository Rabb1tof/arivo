import { setText, phrase } from './language.js';
import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  on,
  onForm,
  onChange,
  button,
  submit,
  dialog,
  close,
  toast,
  bytes,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';

export const categories = [
  [
    'Архивы Arivo',
    'Только .log.gz и .log.old в /var/lib/arivo-executor/archives. Папка может быть пустой.',
  ],
  ['Образы Docker', 'Неиспользуемые образы Arivo без тегов. Образы других приложений сохранятся.'],
  ['Временные файлы Arivo', 'Незавершённые сборки и файлы .part и .tmp в кэше Arivo.'],
  ['Старые версии приложений', 'Сохраняются текущая, предыдущая и три последние версии.'],
  [
    'Системный журнал',
    'Все службы systemd, включая SSH и сеть. Сначала ротация, затем systemd удалит старые файлы журнала.',
    'journal',
    30,
  ],
  [
    'Журналы служб',
    'Старые файлы в /var/log и его папках, в том числе .log.1 и .gz. Текущие .log останутся.',
    'rotated',
    30,
  ],
  [
    'Кэш пакетов APT',
    'Скачанные .deb в /var/cache/apt/archives. Установленные программы останутся.',
    'apt',
    14,
  ],
  ['Папки приложений', 'Только выбранные папки на сервере.'],
];
const kinds = [
  ['rotated', 'Логи после ротации'],
  ['logs', 'Логи, включая .log'],
  ['temporary', 'Временные файлы'],
  ['cache', 'Файлы .cache'],
];
export const modes = {
  off: ['Вручную, без расписания', 'Удалить файлы можно только после просмотра и подтверждения.'],
  report: ['Только отчёт', 'Покажем, что можно освободить. Удаление выключено.'],
  auto: [
    'Автоочистка',
    'В указанное время сервер сам удалит подходящие файлы. Отменить удаление нельзя.',
  ],
};
export const days = [
  'Ежедневно',
  'Понедельник',
  'Вторник',
  'Среда',
  'Четверг',
  'Пятница',
  'Суббота',
  'Воскресенье',
];
export const timeOf = (p) => [p.hour, p.minute].map((n) => String(n).padStart(2, '0')).join(':');
export const ageOf = (p, i) =>
  i < 4 ? (p.selected[i] ? p.days[i] : null) : p.server?.[categories[i][2]];
export const fileScope = (file) =>
  file.kind === 4 ? 'Объём определит systemd' : bytes(file.bytes);
export const summaryBytes = (size, journal) =>
  journal
    ? size
      ? 'До ' + bytes(size) + ' и ротация журнала'
      : 'Объём определит systemd'
    : 'До ' + bytes(size);
export const extra = (report) => {
  const s = report.server;
  if (!s) return '';
  return html`<div class="col tight">
    ${report.journal ? html`<small>Журнал systemd${s.journal_usage != null ? ' занимает ' + bytes(s.journal_usage) : ''}. Сервер переключит активные файлы и сам выберет архивы по сроку хранения. Освободиться может и 0 Б.</small>` : ''}
    ${s.unrotated ? html`<small>Без ротации или текущих логов в /var/log · ${s.unrotated}. Они останутся на диске. Для регулярной ротации файлов службы проверьте её настройки или logrotate.</small>` : ''}
    ${s.active ? html`<small>Используются программами · ${s.active}. Пропущены.</small>` : ''}
    ${s.recent ? html`<small>Срок хранения ещё не истёк · ${s.recent}.</small>` : ''}
    ${s.skipped ? html`<small>Пропущено ссылок, точек монтирования и специальных файлов · ${s.skipped}.</small>` : ''}
  </div>`;
};

function selector(p, i, disabled = false) {
  const [name, about, , initial] = categories[i];
  const age = ageOf(p, i);
  return html`<div class="cleanRow cleanChoice">
    <div class="grow">
      ${toggle('pick' + i, name, !!age, 'clean-pick', String(i), disabled && !age)}
      <small class="break">${about}</small>
    </div>
    <div class="keep-days" ${!age ? 'hidden' : ''}>
      ${field('days' + i, 'Дней', i < 4 ? p.days[i] : age || initial, { type: 'number', min: 1, max: 3650, required: true })}
    </div>
  </div>`;
}
const ageInput = (i) =>
  field('keep' + i, 'Дней', 14, { type: 'number', min: 1, max: 3650, required: true });
function addFolder(form, folder) {
  const index = Number(form.dataset.index || 0);
  const target = form.querySelector('[data-folders]');
  if (target.children.length >= 12) throw Error('Можно выбрать до 12 папок.');
  form.dataset.index = String(index + 1);
  const box = document.createElement('div');
  box.dataset.folder = String(index);
  box.className = 'clean-folder col tight';
  paint(
    box,
    html`<div class="clean-folder-top">
        ${select('kind' + index, 'Какие файлы', kinds, folder?.kind || 'rotated', 'folder-kind')}
        ${ageInput(index)}
      </div>
      ${field('folder' + index, 'Полный путь на сервере', folder?.path || '', { required: true, maxLength: 241 })}
      <div class="spread wrap">
        <small class="break" data-example></small>${button('clean-folder-remove', 'Убрать папку')}
      </div>`,
  );
  target.append(box);
  if (folder) form.elements['keep' + index].value = folder.days;
  example(box.querySelector('select'));
  if (!folder) box.querySelector('select').focus();
}
function example(el) {
  const suffix = { cache: 'cache', temporary: 'tmp', rotated: 'logs', logs: 'logs' }[el.value];
  const row = el.closest('[data-folder]');
  const path = '/srv/myapp/' + suffix;
  row.querySelector('[name^=folder]').placeholder = path;
  row.querySelector('[data-example]').textContent =
    'Например, ' +
    path +
    (el.value === 'logs' ? '. Проверьте, что служба сможет создать файл заново.' : '');
}
onChange('folder-kind', (_, el) => example(el));
on('clean-folder-add', (_, el) => {
  addFolder(el.form);
  invalidate(el.form);
});
on('clean-folder-remove', (_, el) => {
  const form = el.form;
  el.closest('[data-folder]').remove();
  invalidate(form);
});
const editors = new WeakMap();
const live = (f) =>
  f.isConnected && f.closest('dialog')?.open && editors.get(f)?.node === state.node;
const picks = (f) =>
  [4, 5, 6].some((i) => f.elements['pick' + i]?.checked) || !!f.querySelector('[data-folder]');
// WebKit can cancel a pending click if a field commits on blur and
// replaces the text node under the pointer. Change it only on a new step.
function saveLabel(f, key) {
  const ctx = editors.get(f);
  if (ctx.saveStep === key) return;
  ctx.saveStep = key;
  setText(f.querySelector('[type=submit]'), phrase(key));
}
function invalidate(f) {
  const ctx = editors.get(f);
  ctx.version++;
  ctx.preview = '';
  paint(f.querySelector('[data-draft]'), html``);
  const mode = f.elements.mode.value;
  const auto = mode === 'auto';
  const warning = f.querySelector('#schedule-warning');
  const required = [
    ...(auto ? ['cleanup', 'auto-cleanup'] : []),
    ...(picks(f) ? ['host-cleanup'] : []),
  ];
  const missing = required.filter((k) => ctx.enabled && !ctx.enabled.includes(k));
  f.querySelector('#schedule-fields').hidden = mode === 'off';
  f.elements.at.disabled = mode === 'off';
  f.elements.weekday.disabled = mode === 'off';
  const clock = f.elements.at.value;
  f.querySelector('#mode-help').textContent =
    (mode !== 'off' && clock
      ? days[Number(f.elements.weekday.value)] + ' · ' + clock + ' МСК. '
      : '') + modes[mode][1];
  warning.hidden = !missing.length;
  if (missing.length)
    paint(
      warning,
      html`Нужно разрешение на выбранном сервере. Администратор может выполнить
        <code class="break">sudo arivo settings --enable ${missing.join(',')}</code>. Затем обновите
        страницу.`,
    );
  const save = f.querySelector('[type=submit]');
  save.disabled = missing.length > 0 && mode !== 'off';
  saveLabel(f, auto && ctx.server ? 'schedule.preview_auto' : 'action.save');
  const draft = f.querySelector('[data-action=clean-draft]');
  if (draft) draft.hidden = auto;
}
onChange('clean-pick', (_, el) => {
  el.closest('.cleanChoice').querySelector('.keep-days').hidden = !el.checked;
  updateAge(el);
});
function updateAge(el) {
  el.form.elements['days' + el.dataset.id].disabled = !el.checked;
}

export function editRules(policy, supported, revision) {
  const node = state.node;
  const target = state.nodes.find((n) => n.id === node);
  const rights = target?.snapshot?.privileges?.enabled;
  const enabled = Array.isArray(rights) ? rights : null;
  const missing = enabled && !enabled.includes('host-cleanup');
  dialog(
    'Настройки очистки',
    html`<form class="col" data-form="clean">
      <div class="clean-settings-body col">
        <b class="break">${target?.name || target?.snapshot?.host?.name || node}</b>
        <div class="col tight">
          ${select(
            'mode',
            'Как выполнять',
            Object.entries(modes).map(([id, [label]]) => [id, label]),
            policy.mode,
          )}
          <small id="mode-help" role="status"></small>
          <div id="schedule-fields" class="grid2">
            ${select(
              'weekday',
              'Повтор',
              days.map((label, i) => [i, label]),
              policy.weekday,
            )}
            ${field('at', 'Время · МСК (UTC+3)', timeOf(policy), { type: 'time', required: true })}
          </div>
        </div>
        <small
          >Хранение указано в днях. Например, при 7 днях файлы за последнюю неделю
          сохранятся.</small
        >
        <div class="clean-sources">
          <section>
            <h3>Файлы сервера</h3>
            ${
              supported
                ? html` ${missing ? html`<small class="gold">На сервере выключена работа с системными файлами. Разрешить её можно только локально командой <code class="break">sudo arivo settings --enable host-cleanup</code>.</small>` : ''}
                    ${[4, 5, 6].map((i) => selector(policy, i, missing))}
                    <div class="col tight clean-folders">
                      <b>Папки приложений</b>
                      <small
                        >Выберите существующую папку внутри /srv или /opt, например /srv/shop/logs.
                        Вложенные папки, ссылки и занятые файлы пропускаются.</small
                      >
                      <div data-folders class="col"></div>
                      <div>
                        ${button('clean-folder-add', 'Добавить папку', { symbol: 'plus', disabled: !!missing })}
                      </div>
                    </div>`
                : html`<small
                    >Обновите агент, чтобы включить системный журнал и папки приложений.</small
                  >`
            }
          </section>
          <section>
            <h3>Данные Arivo</h3>
            ${[0, 1, 2, 3].map((i) => selector(policy, i))}
          </section>
        </div>
        <small class="gold" role="status" id="schedule-warning"></small>
        <div data-draft class="col tight" role="status"></div>
        <div role="alert" class="error"></div>
      </div>
      <div class="actions end clean-controls">
        ${supported ? button('clean-draft', 'Проверить без сохранения') : ''}
        ${submit(phrase('action.save'))}
      </div>
    </form>`,
  );
  const f = $('#modal [data-form=clean]');
  editors.set(f, { node, enabled, server: supported, policy, revision, version: 0 });
  for (const item of policy.server?.folders || []) addFolder(f, item);
  for (const el of f.querySelectorAll('[data-change=clean-pick]')) updateAge(el);
  f.oninput = () => invalidate(f);
  f.onchange = () => invalidate(f);
  invalidate(f);
}

function collect(f) {
  const { policy } = editors.get(f);
  const data = Object.fromEntries(new FormData(f));
  const [hour, minute] =
    data.mode === 'off' ? [policy.hour, policy.minute] : data.at.split(':').map(Number);
  const draft = {
    mode: data.mode,
    weekday: data.mode === 'off' ? policy.weekday : Number(data.weekday),
    hour,
    minute,
    selected: policy.selected.map((_, i) => !!data['pick' + i]),
    days: policy.days.map((d, i) => Number(data['days' + i] ?? d)),
  };
  if (picks(f)) {
    const folders = [...f.querySelectorAll('[data-folder]')].map((e) => {
      const i = e.dataset.folder;
      return {
        path: data['folder' + i].trim(),
        kind: data['kind' + i],
        days: Number(data['keep' + i]),
      };
    });
    draft.server = { folders };
    for (const i of [4, 5, 6])
      if (data['pick' + i]) draft.server[categories[i][2]] = Number(data['days' + i]);
  }
  if (!draft.server && !draft.selected.some(Boolean) && draft.mode !== 'off')
    throw Error('Выберите хотя бы один источник.');
  return draft;
}

async function previewDraft(f, draft) {
  const ctx = editors.get(f);
  const version = ctx.version;
  const box = f.querySelector('[data-draft]');
  box.textContent = 'Проверяем файлы на сервере…';
  let plan;
  try {
    plan = await call('cleanup-preview', { policy: draft }, undefined, ctx.node);
  } catch (error) {
    if (!live(f) || version !== ctx.version) return;
    box.textContent = '';
    throw error;
  }
  if (!live(f) || ctx.version !== version) return;
  if (!plan.draft) {
    box.textContent = '';
    throw Error('Обновите агент на сервере и проверьте состав ещё раз.');
  }
  ctx.preview = JSON.stringify(draft);
  const auto = draft.mode === 'auto';
  paint(
    box,
    html`<b>Запланировано действий · ${plan.count}</b>
      <small>${summaryBytes(plan.bytes, plan.journal)}. Файлы пока не удалены.</small>
      ${plan.incomplete ? html`<p class="gold">Показана только часть файлов. После сохранения правил продолжите проверку в предпросмотре.</p>` : ''}
      ${extra(plan)}
      ${
        plan.count
          ? html`<details>
              <summary>Посмотреть список</summary>
              <ul class="clean-confirm disk-points">
                ${plan.items.map((r) => html`<li>${r.name} · ${fileScope(r)}</li>`)}
              </ul>
            </details>`
          : ''
      }
      ${auto ? html`<p class="gold">${days[draft.weekday]} · ${timeOf(draft)} МСК. Каждый раз будут удалены подходящие файлы из проверенной части списка на момент запуска. Дополнительного подтверждения не будет.</p>` : ''}`,
  );
  if (auto) saveLabel(f, 'schedule.save_auto');
  box.scrollIntoView({ block: 'start' });
}
on('clean-draft', async (_, b) => {
  const f = b.form;
  if (!live(f) || !f.reportValidity()) return;
  f.querySelector('[role=alert]').textContent = '';
  return previewDraft(f, collect(f));
});
onForm('clean', async (_, f) => {
  if (!live(f)) return;
  const ctx = editors.get(f);
  const draft = collect(f);
  if (ctx.server && draft.mode === 'auto' && ctx.preview !== JSON.stringify(draft))
    return previewDraft(f, draft);
  const version = ctx.version;
  await mutate(
    'save-cleanup',
    {
      policy: draft,
      ...(ctx.server ? { expected: ctx.policy, expected_revision: ctx.revision } : {}),
    },
    ctx.node,
  );
  if (!live(f)) return;
  if (version !== ctx.version)
    throw Error('Сохранена предыдущая версия. Обновите страницу и сверьте изменения.');
  close();
  toast(
    draft.mode === 'off'
      ? 'Расписание выключено. Настройки сохранены.'
      : 'Сохранено · ' + days[draft.weekday] + ' в ' + timeOf(draft) + ' МСК',
  );
  refresh();
});
