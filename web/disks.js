import {
  $,
  html,
  paint,
  button,
  card,
  stamp,
  bytes,
  number,
  facts,
  dialog,
  confirmAction,
  on,
  toast,
  empty,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';
import { confirmedMutation, review, writeWarning } from './packages.js';

const missing = 'Нет данных';
const fmt = (n) => (n == null ? missing : bytes(n));
const delta = (n) => (n == null ? missing : (n > 0 ? '+' : '') + bytes(n));
const latest = new Map();
import { accessIssue, accessNote } from './server-access.js';
const observed = () => state.nodes.find((n) => n.id === state.node)?.control === false;
const groups = [
  ['mount', 'Разделы'],
  ['volume', 'Тома Docker'],
  ['project', 'Файлы приложений'],
  ['logs', 'Журналы'],
];
const forecast = (item) => {
  const days = item.trend?.days_left;
  if (days == null) return '';
  if (!days) return 'Свободное место закончилось';
  return 'До заполнения примерно ' + days + ' дн.';
};
function details(row) {
  const lines = [];
  if (row.kind === 'mount') {
    lines.push([row.source, row.filesystem].filter(Boolean).join(' · '));
    lines.push('Свободно ' + fmt(row.free) + ' из ' + fmt(row.size));
    lines.push(
      'Свободно inode · ' +
        (row.inodes_free == null ? missing : number(row.inodes_free) + ' из ' + number(row.inodes)),
    );
  } else if (row.kind === 'volume') {
    lines.push(row.project ? 'Инстанс · ' + row.project : 'Связь с приложением не подтверждена');
  }
  if (row.change != null && row.previous)
    lines.push(delta(row.change) + ' с ' + stamp(row.previous.at));
  if (row.used == null && row.previous)
    lines.push('Последний результат · ' + fmt(row.previous.bytes) + ' · ' + stamp(row.previous.at));
  if (row.warning) lines.push(row.warning);
  return lines.filter(Boolean);
}
function rowView(row) {
  const title = forecast(row);
  return html`<div class="list-row disk-area">
    <div class="grow break">
      <b>${row.name}</b>
      ${details(row).map((value) => html`<small>${value}</small>`)}
      ${title ? html`<strong class="gold">${title}</strong>` : ''}
    </div>
    <div class="disk-amount">
      ${fmt(row.used)}${row.used == null ? '' : html`<small>занято</small>`}
    </div>
    <div class="actions">
      ${row.project ? button('project', 'К инстансу', { id: row.project, title: 'Открыть ' + row.project }) : ''}
      ${row.used != null || row.previous ? button('disk-details', 'История', { id: row.key, title: 'История · ' + row.name }) : ''}
    </div>
  </div>`;
}

export async function diskPanel(signal) {
  if (!state.accessVersion || state.accessVersion < 6) return '';
  const node = state.node;
  let report;
  try {
    report = await call('disk-overview', {}, signal, node);
  } catch (e) {
    if (signal.aborted) throw e;
    return card(
      'Что занимает место',
      html`<p>Замеры недоступны на этом сервере. Проверьте подключение и версию агента.</p>`,
    );
  }
  if (node !== state.node || signal.aborted) return '';
  return diskReport(report);
}

// Reading an existing measurement never starts a scan. Keep expanded groups
// and leave a newer dialog or focused control intact until the next poll.
export async function refreshDisks(signal, node) {
  const panel = $('[data-disk-panel]');
  if (!panel || $('#modal').open || panel.contains(document.activeElement)) return;
  const report = await call('disk-overview', {}, signal, node);
  if (
    !report?.checked ||
    String(report.checked) === panel.dataset.checked ||
    signal.aborted ||
    node !== state.node ||
    !panel.isConnected ||
    $('#modal').open ||
    panel.contains(document.activeElement) ||
    panel.querySelector('[data-pending]')
  )
    return;
  const groups = new Map(
    [...panel.querySelectorAll('details')].map((d) => [d.dataset.group, d.open]),
  );
  const box = panel.closest('#storage-report');
  if (!box) return;
  paint(box, diskReport(report));
  for (const el of box.querySelectorAll('details'))
    if (groups.has(el.dataset.group)) el.open = groups.get(el.dataset.group);
}
function diskReport(report) {
  latest.clear();
  for (const row of report.items || []) latest.set(row.key, row);
  const measured = !!report.checked;
  const key =
    state.id.startsWith('docker:') && /^[a-f0-9]{64}~[a-f0-9]{64}$/.test(state.tab)
      ? state.tab.split('~')[1]
      : '';
  const volume = key ? latest.get(key) : null;
  const scanned = report.items || [];
  const gain = scanned
    .filter((i) => i.kind !== 'mount' && i.change > 0)
    .sort((a, b) => b.change - a.change)[0];
  const visible = groups.map(([id, label]) => {
    const rows = scanned.filter((i) => i.kind === id);
    if (!rows.length) return '';
    if (id !== 'mount')
      rows.sort((a, b) => (b.change ?? 0) - (a.change ?? 0) || (b.used ?? 0) - (a.used ?? 0));
    return html`<details class="disk-group" data-group="${id}" ${id === 'mount' ? 'open' : ''}>
      <summary>${label} · ${rows.length}</summary>
      ${id === 'logs' ? html`<small>Общий размер системных журналов включает постоянный журнал systemd. Складывать их не нужно.</small>` : ''}
      ${id === 'project' ? html`<small>Размеры рабочих каталогов со всеми релизами. Тома показаны отдельно.</small>` : ''}
      ${rows.map(rowView)}
    </details>`;
  });
  return card(
    'Что занимает место',
    html`<div class="col" data-disk-panel data-checked="${report.checked || 0}">
      ${
        key
          ? html`<div class="col">
              <div class="spread wrap">
                <b>Том контейнера · ${state.id}</b
                >${button('docker-return', 'Вернуться к контейнеру')}
              </div>
              ${volume ? rowView(volume) : html`<small>Нет замера для этого тома. Запустите замер дисков и проверьте, что том не заменён.</small>`}
            </div>`
          : ''
      }
      ${
        measured
          ? html` <small
                >Замер ·
                ${stamp(report.checked)}${report.total ? ' · каталогов и томов за проход ' + report.visited + ' из ' + report.total : ''}</small
              >
              ${
                gain
                  ? html`<div class="spread wrap">
                      <div class="grow break">
                        <b>Самый заметный рост · ${delta(gain.change)}</b>
                        <p>
                          ${gain.project || gain.name}${gain.kind === 'volume' ? ' · том ' + gain.name : ''}
                          · с ${stamp(gain.previous.at)}
                        </p>
                      </div>
                      ${button('disk-details', 'Подробнее', { id: gain.key })}
                    </div>`
                  : ''
              }
              ${report.warnings.map((x) => html`<p class="gold">${x}</p>`)} ${visible}`
          : html`<p>
              Измерьте разделы, тома Docker, файлы приложений и журналы. Повторный замер покажет,
              где вырос объём данных.
            </p>`
      }
      <small
        >${
          observed()
            ? 'Узел работает только в режиме наблюдения. Доступны сохранённые замеры.'
            : 'Замер ничего не удаляет. За проход проверяем до 12 каталогов с низким приоритетом. Для прогноза нужны минимум четыре замера за сутки или дольше и устойчивый рост.'
        }</small
      >
      ${
        observed()
          ? ''
          : html`<div class="actions">
                ${button('disk-scan', measured ? 'Обновить замер' : 'Измерить', { symbol: 'rotate' })}
                ${button('job-open', 'Расписание замеров', { id: 'disks' })}
              </div>
              <details class="disk-group">
                <summary>Расширенные настройки</summary>
                <p>
                  Проверьте состояние накопителей по SMART. Если нужна утилита smartctl, панель
                  предложит её установить. Здесь же можно подключить раздел для чтения.
                </p>
                ${button('disk-devices', 'Накопители и SMART', { symbol: 'disk' })}
              </details>`
      }
    </div>`,
  );
}

async function measure(action, b) {
  const node = state.node;
  const label = Array.from(b.childNodes);
  b.disabled = true;
  b.textContent = action === 'disk-scan' ? 'Идёт замер…' : 'Проверяем…';
  try {
    const result = await mutate(action, {}, node);
    if (node === state.node && b.isConnected) return result;
  } finally {
    if (b.isConnected) {
      b.disabled = false;
      b.replaceChildren(...label);
    }
  }
}
on('disk-scan', async (_, b) => {
  if (await measure('disk-scan', b)) {
    refresh();
    toast('Замер сохранён');
  }
});
on('disk-details', async (key, b) => {
  const node = state.node;
  const item = latest.get(key);
  if (!item) return;
  const history = await call('disk-history', { key });
  if (node !== state.node || !b.isConnected) return;
  const points = history.points.slice().reverse();
  const rows = [
    ['Размер сейчас', fmt(item.used)],
    ['С предыдущего замера', delta(item.change)],
  ];
  if (item.project) rows.unshift(['Инстанс', item.project]);
  if (item.trend)
    rows.push(
      ['Изменение за сутки', delta(item.trend.per_day)],
      ['Период оценки', number(item.trend.span_days) + ' дн.'],
    );
  if (item.kind === 'mount')
    rows.push(['Прогноз', forecast(item) || 'Пока нет устойчивого роста или недостаточно данных']);
  dialog(
    'История · ' + item.name,
    html`<div class="col">
      ${facts(rows)}
      <small
        >Храним последнее измерение каждого часа, до 240 точек за 30 дней. Прогноз рассчитывается
        для раздела и не запускает очистку.</small
      >
      <div class="disk-points">
        ${points.map((p) => html`<div class="list-row"><span class="grow">${stamp(p.at)}</span><b>${fmt(p.bytes)}</b></div>`)}
      </div>
      <small>Рабочие тома и данные приложений защищены от очистки.</small>
      <div class="actions end">
        ${button('close', 'Закрыть')}${observed() ? '' : button('preview-clean', 'Предпросмотр очистки', { symbol: 'list' })}
      </div>
    </div>`,
  );
});
on('disk-devices', async (_, b) => {
  const report = await measure('disk-devices', b);
  if (report) devicesReport(report);
});
function devicesReport(report, note = '') {
  dialog(
    'Накопители',
    html`<div class="col">
      <h3>Состояние SMART</h3>
      ${note ? html`<p role="status">${note}</p>` : ''}
      ${!report.detected ? html`<p>Список накопителей недоступен. Проверьте lsblk на сервере.</p>` : ''}
      ${
        !report.supported
          ? html`<p>
                На сервере нет smartctl. Для чтения SMART потребуется пакет smartmontools. На
                виртуальных серверах гипервизор может скрывать диски и после установки.
              </p>
              ${observed() ? '' : report.smart_install === true ? button('smart-install', 'Установить smartmontools', { kind: 'primary' }) : html`<small>${report.smart_install === false ? 'Для установки из панели нужен сервер с APT или DNF.' : 'Обновите агент до 0.11.1, чтобы установить smartmontools из панели.'}</small>`}`
          : !report.detected
            ? ''
            : !report.devices.length
              ? empty(
                  'Доступные физические диски не обнаружены. Проверьте, открывает ли гипервизор или RAID-контроллер доступ к дискам.',
                )
              : report.devices.map(
                  (d) =>
                    html`<article class="grant-row">
                      <b>${d.name}</b>
                      ${facts([
                        [
                          'SMART',
                          d.smart?.passed == null
                            ? missing
                            : d.smart.passed
                              ? 'Проверка пройдена'
                              : 'Возможен отказ диска',
                        ],
                        [
                          'Температура',
                          d.smart?.celsius == null ? missing : d.smart.celsius + ' °C',
                        ],
                        [
                          'Время работы',
                          d.smart?.hours == null ? missing : number(d.smart.hours) + ' ч',
                        ],
                      ])}
                    </article>`,
                )
      }
      ${
        report.supported && report.devices.some((d) => d.smart?.passed == null)
          ? html`<small
              >smartctl установлен. Если статус недоступен, диск может спать или гипервизор и
              RAID-контроллер не передают данные SMART.</small
            >`
          : ''
      }
      <details ${report.prepared.length ? 'open' : ''}>
        <summary>Подключить раздел для чтения</summary>
        ${report.prepared.length ? accessNote(accessIssue('mount'), { refresh: false }) : ''}
        ${report.prepared.map(
          (row) =>
            html`<article class="grant-row">
              <b>${row.target}</b><small class="break">${row.fs} · UUID ${row.uuid}</small>
              ${button('disk-review', 'Проверить подключение', { id: row.target })}
            </article>`,
        )}
        ${report.prepared.length ? '' : empty(report.table ? 'Нет подготовленных точек подключения.' : 'Не удалось проверить /etc/fstab.')}
        <small
          >Доступны подготовленные администратором разделы ext4 по UUID с пустым каталогом в /mnt.
          Обязательные параметры в /etc/fstab — noauto,ro,nodev,noexec,nosuid,noload и 0 0. Панель
          не меняет разметку и не форматирует диски.</small
        >
      </details>
    </div>`,
  );
}

on('smart-install', () => {
  const node = state.node;
  const anchor = $('[data-action=disk-devices]');
  const valid = () => node === state.node && anchor?.isConnected && !observed();
  if (!valid()) throw Error('Проверьте выбранный сервер заново.');
  return review(
    'install',
    { component: 'smartmontools' },
    {
      node,
      valid,
      back: () => {
        if (valid()) anchor.click();
      },
      async apply(op, payload, current) {
        dialog(
          'Диагностика дисков',
          html`<p id="smart-progress" role="status">
            Сверяем план, устанавливаем smartmontools и проверяем версию…
          </p>`,
        );
        const progress = $('#smart-progress');
        const status = (message, error = false) => {
          if (!current()) return;
          if (!progress.closest('#modal[open]')) return toast(message);
          progress.setAttribute('role', error ? 'alert' : 'status');
          progress.textContent = message;
        };
        let installed;
        try {
          installed = await confirmedMutation(node, op, payload);
          if (!installed) return status('Запрос отправлен владельцу на подтверждение.');
          if (!current()) return;
          status(writeWarning(installed, 'Пакет установлен. Повторно проверяем SMART…'));
          const report = await mutate('disk-devices', {}, node);
          if (!current()) return;
          const message = report.supported
            ? 'smartmontools установлен. Проверка завершена.'
            : 'Пакет установлен, но smartctl не найден в /usr/sbin. Проверьте состав пакета.';
          const note = writeWarning(installed, message);
          if (progress.closest('#modal[open]')) devicesReport(report, note);
          else toast(note);
        } catch (error) {
          status(
            writeWarning(
              installed,
              (installed ? 'Пакет установлен. Не удалось повторить проверку. ' : '') +
                error.message,
            ),
            true,
          );
        }
      },
    },
  );
});
on('disk-review', async (target, b) => {
  const node = state.node;
  const plan = await mutate('disk-mount-plan', { target }, node);
  if (!b.isConnected || node !== state.node) return;
  const issue = accessIssue('mount');
  if (issue) {
    dialog(
      'Подключение раздела',
      html`<p class="break">Раздел ${plan.fs} · ${plan.uuid} · ${target}</p>
        ${accessNote(issue, { open: true })}`,
    );
    return;
  }
  confirmAction(
    'Подключить только для чтения?',
    html`Раздел ${plan.fs} с UUID ${plan.uuid} станет доступен по адресу ${target} до перезагрузки.
    Доступ к файлам зависит от системных прав.`,
    'Подключить',
    async () => {
      if (node !== state.node) throw Error('Сервер изменился. Откройте настройки заново.');
      await mutate('disk-mount', { target, plan: plan.plan, confirm: true }, node);
      toast('Подключено только для чтения. Обновите замер.');
      refresh();
    },
    'primary',
  );
});
