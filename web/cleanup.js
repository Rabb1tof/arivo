import { dateTime } from './format.js';
import { phrase } from './language.js';
import {
  $,
  html,
  paint,
  on,
  onChange,
  button,
  icon,
  primary,
  card,
  confirmAction,
  dialog,
  toast,
  empty,
  bytes,
} from './components.js';
import { state, call, mutate, refresh, go, requestId, panel } from './client.js';
import { accessIssue, accessNote } from './server-access.js';
import { diskPanel, refreshDisks } from './disks.js';
import {
  categories,
  days,
  timeOf,
  modes,
  editRules,
  ageOf,
  extra,
  fileScope,
  summaryBytes,
} from './cleanup-rules.js';

let policy, report, supported, revision;
const moscow = {
  timeZone: 'Europe/Moscow',
  day: 'numeric',
  month: 'short',
  hour: '2-digit',
  minute: '2-digit',
};
const when = (ts) => (ts ? phrase('schedule.moscow_time', { time: dateTime(ts, moscow) }) : '—');
const statuses = {
  running: 'Идёт проверка',
  busy: 'Сервер занят',
  empty: 'Нечего очищать',
  done: 'Готово',
  failed: 'Ошибка',
  cancelled: 'Отменено',
  skipped: 'Пропущено',
  unknown: 'Требуется сверка',
  partial: 'Очистка прервана',
  incomplete: 'Просмотр неполный',
};

// The durable notification also includes the time, shown separately here.
const details = (message, label = false) =>
  message?.replace(/^(Автоочистка|Отчёт) · \d\d:\d\d МСК · /, label ? '$1 · ' : '');
function timing(info) {
  const p = info.policy;
  const last = info.schedule?.last;
  return html`<div class="col tight">
      <h3>${p.mode === 'off' ? 'Выключена · очистка вручную' : modes[p.mode][0]}</h3>
      ${
        p.mode !== 'off'
          ? html`<div>
                ${days[p.weekday]} · ${phrase('schedule.moscow_time', { time: timeOf(p) })} ·
                Europe/Moscow
              </div>
              ${info.schedule?.next ? html`<small>${phrase('schedule.next', { time: when(info.schedule.next) })}</small>` : ''}`
          : ''
      }
      <small class="${p.mode === 'auto' ? 'gold' : ''}">${modes[p.mode][1]}</small>
    </div>
    ${
      last
        ? html`<div class="clean-last col tight" data-state="${last.state}">
            <small
              >${last.mode === 'report' ? 'Отчёт' : 'Автоочистка'} ·
              ${when(last.at || last.slot)}</small
            >
            <b
              class="${['done', 'empty'].includes(last.state) ? 'good' : last.state === 'running' ? '' : 'gold'}"
              >${statuses[last.state] || 'Проверьте журнал'}</b
            >
            <span class="break">${details(last.message)}</span>
          </div>`
        : p.mode !== 'off' && info.schedule
          ? html`<small>Результат появится здесь после первого запуска.</small>`
          : ''
    }`;
}
const historyList = (list) =>
  html`${list?.length ? list.map((j) => html`<div class="list-row"><span class="break">${details(j.message, true)}</span><small>${when(j.ts)}</small></div>`) : html`<small>Здесь появятся отчёты, результаты очистки и изменения расписания.</small>`}`;
function scope(p) {
  const files = [4, 5, 6, 0, 1, 2, 3]
    .filter((i) => ageOf(p, i))
    .map((i) => [categories[i][0], categories[i][1], ageOf(p, i)]);
  for (const f of p.server?.folders || [])
    files.push([
      f.path,
      {
        rotated: 'После ротации',
        logs: 'Включая закрытые .log',
        temporary: 'Временные файлы',
        cache: 'Кэш',
      }[f.kind],
      f.days,
    ]);
  return html`<div>
    ${
      files.length
        ? files.map(
            ([name, about, age]) =>
              html`<div class="cleanRow">
                <div class="grow break"><b>${name}</b><small>${about}</small></div>
                <b class="cleanAmount">${age} дн.</b>
              </div>`,
          )
        : html`<small>Выберите источники и срок хранения в настройках очистки.</small>`
    }
    ${!p.server?.journal && !p.server?.rotated && supported ? html`<small class="clean-scope">Журнал systemd и файлы служб в /var/log не выбраны. Добавьте их в настройках очистки.</small>` : ''}
    <button
      type="button"
      class="protect"
      data-action="protection"
      data-help="Тома, базы данных, резервные копии и пользовательские теги сохраняются. Вместе со старой или незавершённой сборкой удаляются её собственные теги Arivo. Защищены активный, предыдущий и три последних релиза. Файлами логов Docker управляет сам Docker."
    >
      ${icon('lock', 16)} Что под защитой
    </button>
    <details class="disk-group">
      <summary>Как ограничить логи Docker</summary>
      <small
        >Найдите приложение по имени, нажмите на контейнер и выберите «Хранение логов». Новые лимиты
        применяются при следующем развёртывании. Если используется journald, выберите «Системный
        журнал».</small
      >
      ${button('clean-docker', 'К контейнерам Docker', { symbol: 'layers' })}
    </details>
  </div>`;
}

export async function cleanup(signal) {
  const node = state.node;
  const [info, host, disks] = await Promise.all([
    call('cleanup-policy', {}, signal),
    call('overview', {}, signal),
    diskPanel(signal),
  ]);
  if (signal.aborted || node !== state.node) return;
  policy = info.policy;
  supported = !!info.server_sources;
  revision = info.revision;
  report = null;
  const config = button('cleanup-config', 'Настроить очистку', { symbol: 'settings' });
  const view = html`<section class="card pad col spaceHead">
      <div class="spread wrap">
        <div>
          <div class="small">Свободно на корневом разделе сервера (/)</div>
          <div class="largeAmount">${host.host.capacity ? bytes(host.free, 2) : 'Нет данных'}</div>
        </div>
        <div class="actions">
          ${disks && state.nodes.find((n) => n.id === node)?.control !== false ? button('clean-measure', 'Измерить', { symbol: 'disk' }) : ''}
          ${primary('preview-clean', 'Освободить место', 'list')}
          ${button('growth-limits', 'Ограничить рост', { symbol: 'settings' })}${config}
        </div>
      </div>
      <div class="spaceBar">
        <i style="width:${Math.min(100, (host.disk * 100) / (host.host.capacity || 1))}%"></i>
      </div>
      <div class="spread wrap diskLegend">
        <span
          >${host.host.capacity ? 'Занято ' + bytes(host.disk) + ' из ' + bytes(host.host.capacity) : 'Проверьте подключение к серверу.'}</span
        >
        <span id="available-clean" role="status">Предпросмотр ничего не удаляет</span>
      </div>
      ${accessNote(accessIssue('cleanup'))}
      ${
        host.filesystems
          ? html`<details>
              <summary>Данные Arivo и Docker</summary>
              ${[
                ['data', 'Данные Arivo'],
                ['docker', 'Данные Docker'],
              ].map(([key, title]) => {
                const fs = host.filesystems[key];
                return html`<div class="grant-row">
                  <b>${title}</b
                  ><span
                    >${fs ? fs.path + ' · свободно ' + bytes(fs.free) + ' из ' + bytes(fs.capacity) : 'Нет данных'}</span
                  >
                </div>`;
              })}
              <small
                >Каталоги могут находиться на одном разделе. Свободное место не суммируется.</small
              >
            </details>`
          : ''
      }
    </section>
    <small
      >Замер сохраняет показания. «Освободить место» открывает предпросмотр. Для удаления нужно
      отдельное подтверждение.</small
    >
    <div class="careGrid">
      ${card('Источники и сроки хранения', html`<div id="clean-scope">${scope(policy)}</div>`)}
      ${card(
        'Расписание очистки',
        html`<div role="status" id="clean-schedule" class="col">${timing(info)}</div>
          <div class="actions">
            ${button('cleanup-config', 'Изменить расписание', { symbol: 'settings' })}${button('retry', 'Обновить', { symbol: 'rotate' })}
          </div>
          ${
            disks
              ? html`<div id="measure-jobs"></div>
                  ${button('read-measure-jobs', 'Показать расписание замеров', { symbol: 'monitor' })}`
              : ''
          }
          <small id="clean-stale" class="gold" role="status"></small>`,
      )}
    </div>
    ${disks ? html`<div id="storage-report">${disks}</div>` : ''}
    ${card('История очистки', html`<div id="clean-events">${historyList(info.events)}</div>`)}`;
  let polling,
    previous = JSON.stringify([info.schedule?.last, info.schedule?.next, info.events]);
  const check = async () => {
    if (document.hidden || polling || node !== state.node || signal.aborted) return;
    polling = true;
    try {
      const data = await call('cleanup-policy', {}, signal, node);
      if (node !== state.node || signal.aborted) return;
      if (data.revision !== revision || JSON.stringify(data.policy) !== JSON.stringify(policy)) {
        if ($('#modal').open) {
          $('#clean-stale').textContent =
            'Правила изменились. Сверьте настройки после закрытия окна.';
          return;
        }
        refresh();
        return;
      }
      const signature = JSON.stringify([data.schedule?.last, data.schedule?.next, data.events]);
      if (signature !== previous) {
        paint('#clean-schedule', timing(data));
        paint('#clean-events', historyList(data.events));
        previous = signature;
      }
      $('#clean-stale').textContent = '';
      await refreshDisks(signal, node).catch(() => {});
    } catch {
      if (!signal.aborted && node === state.node)
        $('#clean-stale').textContent =
          'Не удалось обновить результат. Показываем последние полученные данные.';
    } finally {
      polling = false;
    }
  };
  let timer;
  return {
    view,
    mount() {
      if (!info.schedule) return;
      timer = setInterval(check, 12000);
      document.addEventListener('visibilitychange', check);
    },
    dispose() {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', check);
    },
  };
}
on('clean-measure', () => {
  const btn = $('[data-action=disk-scan]');
  if (!btn) throw Error('Замер недоступен. Проверьте права на сервере.');
  btn.scrollIntoView({ block: 'center' });
  btn.click();
});
on('growth-limits', () =>
  dialog(
    'Ограничить рост',
    html`<div class="col">
      <b>Docker</b
      ><span
        >Проверьте драйвер в карточке контейнера. Ротацию внешнего проекта настраивает владелец
        исходного Compose. Может потребоваться отдельное пересоздание.</span
      >
      ${button('clean-docker', 'Проверить контейнеры', { symbol: 'layers' })}
      <b>Журнал systemd</b
      ><span>Общие архивы всех служб, включая SSH. Текущий журнал ротирует systemd.</span>
      <b>Файлы приложений</b
      ><span
        >Открытые файлы, ссылки и нераспознанные типы защищены. Если старых архивов нет, проверьте
        настройки приложения и logrotate.</span
      >
      ${button('cleanup-config', 'Источники и сроки хранения', { symbol: 'settings' })}
    </div>`,
  ),
);
on('read-measure-jobs', async (_, b) => {
  const node = state.node;
  const { jobs } = await panel('jobs');
  if (!b.isConnected || node !== state.node) return;
  const selected = jobs.filter((j) => j.action === 'disks' && j.targets.includes(node));
  paint(
    '#measure-jobs',
    html`${
      selected.length
        ? selected.map((j) => {
            const time = (t) =>
              t
                ? dateTime(t, {
                    dateStyle: 'short',
                    timeStyle: 'medium',
                    timeZone: j.zone || 'Europe/Moscow',
                  })
                : '—';
            return html`<div class="col tight break">
              <b>Только замер · ${j.title}</b
              ><span
                >${j.zone || 'Europe/Moscow'} ·
                ${j.paused ? 'На паузе' : phrase('schedule.next', { time: time(j.next?.[0]) })}</span
              >
              <small
                >Последний запуск · ${time(j.last?.at)} ·
                ${statuses[j.last?.state] || 'Нет результата'} ${j.last?.message || ''}</small
              >
              ${j.last?.targets?.filter((t) => t.node === node).map((t) => html`<small>${t.message}</small>`)}
              ${j.skipped ? html`<small>Пропущено запусков · ${j.skipped}</small>` : ''}
            </div>`;
          })
        : empty('Замеры по расписанию не настроены.')
    }`,
  );
});
on('clean-docker', () => go('services', 'docker'));
on('cleanup-config', () => editRules(policy, supported, revision));
on('preview-clean', (_, b) => showPreview(b));
on('next-clean', (_, b) => {
  if (!report?.next_cursor || report.node !== state.node)
    throw Error('Обновите список на выбранном сервере.');
  return showPreview(b, report.next_cursor);
});
async function showPreview(buttonEl, cursor) {
  const node = state.node;
  const before = $('#modal').firstElementChild;
  let preview;
  const original = Array.from(buttonEl.childNodes);
  buttonEl.disabled = true;
  buttonEl.textContent = 'Проверяем файлы…';
  $('#available-clean').textContent = 'Ищем файлы, срок хранения которых истёк…';
  try {
    preview = await call('cleanup-preview', cursor ? { cursor } : {}, undefined, node);
  } catch (error) {
    if (!buttonEl.isConnected || node !== state.node) return;
    $('#available-clean').textContent = 'Проверка не завершена. ' + error.message;
    throw error;
  } finally {
    if (buttonEl.isConnected) {
      buttonEl.replaceChildren(...original);
      buttonEl.disabled = false;
    }
  }
  if (
    !buttonEl.isConnected ||
    node !== state.node ||
    ($('#modal').open && $('#modal').firstElementChild !== before)
  )
    return;
  // A legacy agent may include non-selected categories in its list.
  // Never offer to delete a different number of objects than shown.
  const items = preview.items.filter((i) =>
    i.kind === 7 ? policy.server?.folders?.length : !!ageOf(policy, i.kind),
  );
  if (
    items.length !== preview.count ||
    items.reduce((sum, row) => sum + row.bytes, 0) !== preview.bytes
  ) {
    throw Error('Состав или правила изменились. Обновите страницу и проверьте список ещё раз.');
  }
  report = { ...preview, items, node, cursor, selection: 0 };
  $('#available-clean').textContent = items.length
    ? summaryBytes(report.bytes, report.journal)
    : report.incomplete || cursor
      ? 'В этой части подходящих файлов нет'
      : 'Подходящих файлов нет';
  const denied = accessIssue('cleanup');
  const selectItems = !denied && report.selectable && policy.mode !== 'report' && items.length > 0;
  dialog(
    'Предпросмотр очистки',
    html`<div class="col" data-clean-preview>
      ${
        report.protected?.length
          ? html`<details>
              <summary>Незавершённые переносы защищены от очистки</summary>
              <p>
                Проверьте результат переноса и данные на целевом сервере. Передайте администратору
                пути к записям для сверки.
              </p>
              ${report.protected.map((file) => html`<code class="break">${file}</code>`)}
            </details>`
          : ''
      }
      <div class="spread wrap" aria-live="polite">
        <b id="clean-count">Действий · ${items.length}</b
        ><span id="clean-sum">${summaryBytes(report.bytes, report.journal)}</span>
      </div>
      ${report.protected_work ? html`<small>Рабочие каталоги systemd с возможными данными · ${report.protected_work}. Они исключены из очистки.</small>` : ''}
      ${extra(report)}
      ${report.incomplete || cursor ? html`<p class="gold">Показана часть списка. Выбор и удаление относятся только к этой странице.</p>` : ''}
      ${report.remaining ? html`<small>В этой части осталось ещё ${report.remaining}. После удаления начните просмотр заново.</small>` : ''}
      ${items.length && policy.mode === 'report' ? html`<small>В режиме отчёта удаление отключено.</small>` : ''}
      ${items.length && policy.mode !== 'report' ? accessNote(denied, { open: true }) : ''}
      ${selectItems ? html`<label class="cleanFile"><input type="checkbox" data-change="clean-all" checked />Выбрать всё</label>` : ''}
      ${
        items.length
          ? html`<div class="disk-points">
              ${items.map(
                (i) =>
                  html`<label class="cleanFile">
                    ${selectItems ? html`<input type="checkbox" data-change="clean-one" value="${i.id}" checked />` : ''}
                    <span class="grow break"
                      >${i.name}<small
                        >${categories[i.kind][0]}${i.kind === 4 ? ' · все службы, включая SSH' : ' · ' + i.age + ' дн.'}</small
                      ></span
                    ><span>${fileScope(i)}</span>
                  </label>`,
              )}
            </div>`
          : report.incomplete || cursor
            ? html`<small>В этой части подходящих файлов нет.</small>`
            : empty(
                'Подходящих файлов нет. Активные журналы, пользовательские тома, резервные копии и неизвестные типы файлов остаются на диске. Проверьте срок хранения и ротацию.',
                button('cleanup-config', 'Настроить очистку', { symbol: 'settings' }),
              )
      }
      <div class="actions end">
        ${report.next_cursor ? button('next-clean', 'Продолжить просмотр') : ''}
        ${button('close', 'Закрыть')}${items.length && !denied && policy.mode !== 'report' ? button('remove-files', 'Очистить…', { kind: 'danger' }) : ''}
      </div>
    </div>`,
  );
}
const boxes = () => Array.from(document.querySelectorAll('#modal [data-change=clean-one]'));
function recalculate() {
  report.selection++;
  const list = boxes();
  const checked = list.filter((el) => el.checked);
  const size = report.items.reduce((sum, row, i) => sum + (list[i]?.checked ? row.bytes : 0), 0);
  const all = $('#modal [data-change=clean-all]');
  all.checked = checked.length === list.length;
  all.indeterminate = checked.length > 0 && !all.checked;
  $('#clean-count').textContent = 'Выбрано · ' + checked.length + ' из ' + list.length;
  $('#clean-sum').textContent = summaryBytes(
    size,
    report.items.some((row, i) => row.kind === 4 && list[i]?.checked),
  );
  $('#modal [data-action=remove-files]').disabled = !checked.length;
}
onChange('clean-all', (_, el) => {
  for (const box of boxes()) box.checked = el.checked;
  recalculate();
});
onChange('clean-one', recalculate);
on('remove-files', async (_, b) => {
  const snapshot = report;
  const selection = snapshot.selection;
  if (state.node !== snapshot.node) throw Error('Сервер изменился. Откройте предпросмотр заново.');
  const ids = boxes()
    .filter((el) => el.checked)
    .map((el) => el.value);
  if (snapshot.selectable && !ids.length) throw Error('Выберите хотя бы один объект.');
  const subset = snapshot.selectable && ids.length !== snapshot.items.length;
  const pick = {
    ...(subset ? { only: ids } : {}),
    ...(snapshot.cursor ? { cursor: snapshot.cursor } : {}),
  };
  const chosen = subset ? await call('cleanup-preview', pick, undefined, snapshot.node) : snapshot;
  if (state.node !== snapshot.node) throw Error('Сервер изменился. Откройте предпросмотр заново.');
  if (!b.isConnected || !$('#modal').open || snapshot !== report) return;
  if (selection !== snapshot.selection)
    throw Error('Выбор изменился. Проверьте отмеченные объекты и нажмите «Очистить» ещё раз.');
  if (
    subset &&
    (chosen.snapshot !== snapshot.confirmed ||
      chosen.count !== ids.length ||
      chosen.items.length !== ids.length ||
      chosen.items.some((i, index) => i.id !== ids[index]))
  ) {
    throw Error('Состав или правила изменились. Откройте предпросмотр заново.');
  }
  const node = state.nodes.find((n) => n.id === snapshot.node);
  const description = html`Сервер · ${node?.name || node?.snapshot?.host?.name || snapshot.node}.
  Область ·
  ${subset ? 'только отмеченные объекты' : snapshot.incomplete || snapshot.cursor ? 'текущая страница' : 'все подходящие объекты включённых источников'}.
  Выбрано действий · ${chosen.count}. ${summaryBytes(chosen.bytes, chosen.journal)}.
  ${snapshot.incomplete || snapshot.cursor ? 'Подтверждается только эта часть списка.' : ''}
  ${chosen.journal ? 'В системном журнале это затронет историю всех служб, включая SSH. Удаляются целые архивные файлы по сроку хранения.' : ''}
  Перед удалением состав будет проверен ещё раз. Отменить удаление нельзя.`;
  const attempt = requestId();
  confirmAction('Подтвердите очистку', description, 'Удалить', async () => {
    if (state.node !== snapshot.node)
      throw Error('Сервер изменился. Откройте предпросмотр заново.');
    if (snapshot !== report || snapshot.selection !== selection)
      throw Error('Выбор изменился. Откройте предпросмотр и сверьте список объектов.');
    if (!files.isConnected || !$('#modal').open) return;
    let result;
    try {
      result = await mutate(
        'cleanup-run',
        { confirmed: chosen.confirmed, ...pick },
        snapshot.node,
        { requestId: attempt },
      );
      if (result?.state === 'unknown') throw Error('Нет подтверждения результата');
    } catch (error) {
      if (
        !files.isConnected ||
        !$('#modal').open ||
        snapshot !== report ||
        state.node !== snapshot.node
      )
        return;
      const uncertain = error.unknownOutcome || !error.apiError || error.status >= 500;
      dialog(
        uncertain ? 'Проверьте результат очистки' : 'Очистка не завершена',
        html`<div class="col" role="alert">
          <p>
            ${uncertain ? 'Нет подтверждения результата. Часть действий могла выполниться.' : error.message}
          </p>
          <p>
            Проверьте историю очистки и состояние сервера. Для нового удаления потребуется новый
            предпросмотр.
          </p>
          <div class="actions end">${button('cleanup-verify', 'Обновить состояние')}</div>
        </div>`,
      );
      return;
    }
    if (
      state.node !== snapshot.node ||
      snapshot !== report ||
      !files.isConnected ||
      !$('#modal').open
    )
      return;
    toast(
      'Выполнено действий · ' +
        result.count +
        (result.free_change == null
          ? ' · изменение свободного места неизвестно'
          : ' · свободное место ' +
            (result.free_change < 0 ? '−' : '+') +
            bytes(Math.abs(result.free_change))) +
        (result.server?.skipped ? ' · пропущено ' + result.server.skipped : '') +
        (result.journal_done
          ? ' · Обслуживание журнала завершено' +
            (result.journal_freed != null ? ' · освобождено ' + bytes(result.journal_freed) : '')
          : ''),
    );
    refresh();
  });
  const files = document.createElement('details');
  files.open = chosen.items.length <= 6;
  paint(
    files,
    html`<summary>Выбранные действия · ${chosen.items.length}</summary>
      <ul class="break clean-confirm">
        ${chosen.items.map((row) => html`<li>${row.name} · ${fileScope(row)}</li>`)}
      </ul>`,
  );
  $('#modal [data-action=confirm]').closest('.actions').before(files);
});
on('cleanup-verify', () => {
  close();
  refresh();
});
