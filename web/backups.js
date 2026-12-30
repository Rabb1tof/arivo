import {
  $,
  html,
  on,
  onChange,
  onForm,
  field,
  select,
  toggle,
  form,
  button,
  primary,
  dialog,
  close,
  card,
  confirmAction,
  toast,
  empty,
  stamp,
  bytes,
  facts,
} from './components.js';
import { state, call, mutate, go, refresh, signedIn, backgroundRefresh } from './client.js';
import { confirmedMutation, review, writeWarning } from './packages.js';
import { nodeName } from './targets.js';
import { allowed } from './member-access.js';
import { accessIssue, accessNote, accessHelp } from './server-access.js';

const label = { local: 'На этом сервере', s3: 'S3', sftp: 'Другой сервер по SFTP' };
const copyDate = (time) => (time ? stamp(time) : 'Ещё нет');
const name = (id) => id.replace(':', ' / ');
const order = (a, b) => b.created - a.created;
const supported = (info) => info.backup_protocol === 2 && info.data_verification === true;
const partialIndex = (info) => info.partial_index || info.unreadable_snapshot;
const upgrade =
  'Обновите агент и исполнитель Arivo на сервере для защиты копий при восстановлении индекса. До обновления доступен просмотр прежних копий.';
const trimWarning = 'Очистка старых снимков не завершена. Повторите только очистку.';
const needsReview = (copy) => !!(copy?.uncertain || copy?.indexPending);
const indexWarning = (snapshot) =>
  'Снимок ' +
  snapshot +
  ' записан. Обновите список для сверки индекса. Повторно создавать копию не нужно.';

// Keep a confirmed copy independent of the dialog, but never start a second
// action under a different server selection or a new login in the same tab.
const copies = new Map();
const copyKey = (node, id) => node + '/' + id;
globalThis.addEventListener?.('session-ended', () => copies.clear());
globalThis.addEventListener?.('server-changing', () => {
  for (const copy of copies.values()) copy.switched = true;
});

function updateCopy(copy, message, busy = false) {
  if (copies.get(copy.key) !== copy) return;
  copy.busy = busy;
  copy.message = message;
  if (!message) copies.delete(copy.key);
  if (state.node !== copy.node || !signedIn()) return;
  const notice = $('#backup-progress');
  if (notice?.dataset.id === copy.id && notice.dataset.node === copy.node) {
    notice.hidden = !message;
    notice.textContent = message;
    notice.classList.toggle('gold', !busy);
    for (const action of document.querySelectorAll(
      '#view [data-action=backup-start], #view [data-action=backup-restore]',
    ))
      action.disabled = busy || (!!message && needsReview(copy));
  }
}

const unknownOutcome = (error) => error.unknownOutcome || !error.apiError || error.status >= 500;

function notifyCopy(copy, message) {
  if (copy.node !== state.node || !signedIn()) return;
  if (state.route === 'backups' && $('#backup-progress')?.dataset.id === copy.id)
    backgroundRefresh();
  if (!copy.switched && !$('#modal').open) toast(name(copy.id) + ' · ' + message);
}

function reviewUnknown(origin, copy) {
  dialog(
    origin.title('Сверьте результат'),
    html`<p class="break"><b>${name(copy.id)}</b></p>
      <p class="gold break" role="status">${copy.message}</p>
      ${button('backup-finish', 'К списку копий', { id: copy.id, kind: 'primary' })}`,
  );
  $('#modal [data-action=backup-finish]').focus();
}

function unconfirmed(origin, form, copy) {
  copy.uncertain = true;
  const warning =
    (copy.indexPending ? indexWarning(copy.snapshot) + ' ' : '') +
    (copy.snapshot
      ? 'Результат проверки неизвестен. Нажмите «Обновить список», сверьте отметку снимка и тестовые инстансы.'
      : 'Результат создания неизвестен. Нажмите «Обновить список», сверьте последний снимок и состояние приложения.');
  updateCopy(copy, warning);
  if (origin.current(form) && $('#modal').open) reviewUnknown(origin, copy);
  else notifyCopy(copy, warning);
}

// Keep the node and the actual source view, even when the opening button
// lives inside a template dialog which the backup form will replace.
const origins = new WeakMap();
function originOf(action) {
  const { node, owner, member, route, id } = state;
  const hash = location.hash;
  const view = $('#view').firstElementChild;
  const modal = $('#modal');
  const previous = modal.open ? modal.firstElementChild : null;
  const label = nodeName(state.nodes.find((entry) => entry.id === node) || { id: node });
  const current = (el) =>
    signedIn() &&
    view?.isConnected &&
    !view.closest('[inert]') &&
    el?.isConnected &&
    state.owner === owner &&
    state.member === member &&
    state.node === node &&
    state.route === route &&
    state.id === id &&
    location.hash === hash;
  return {
    node,
    current,
    title: (text) =>
      html`<span class="break"
        >${text} · ${label === node ? node : label + ' (' + node + ')'}</span
      >`,
    ready: () => current(action) && (modal.open ? previous === modal.firstElementChild : !previous),
  };
}
function openBackup(origin, title, content) {
  dialog(origin.title(title), content);
  origins.set($('#modal [data-form]'), origin);
}
function submitted(form) {
  const origin = origins.get(form);
  if (!origin?.current(form) || !$('#modal').open) {
    if (form.isConnected) close();
    throw Error('Страница или сервер изменились. Откройте форму заново.');
  }
  return origin;
}

function setup(info) {
  if (!info.executor)
    return card(
      'Нужен исполнитель Arivo',
      html`<p>
        Для резервного копирования выберите сервер с установленным исполнителем и разрешите
        управление.
      </p>`,
    );
  if (!supported(info) && info.installed)
    return card(
      'Хранилище копий',
      html`<p class="break">${info.settings?.location || 'Нужна новая версия агента'}</p>`,
    );
  if (!info.installed)
    return card(
      'Установите restic на этом сервере',
      html`<div class="col">
        <p>
          Restic шифрует копии перед отправкой в хранилище. До установки вы увидите версию,
          зависимости и сервер. Хранилище можно будет выбрать после проверки.
        </p>
        <div class="actions">
          ${
            accessIssue('packages')
              ? html`<small
                    >Установите restic в терминале или разрешите установку пакетов через
                    панель.</small
                  >${accessNote(accessIssue('packages'))}`
              : primary('backup-install', 'Установить restic', 'plus')
          }
          ${button('backup-rescan', 'Проверить снова', { symbol: 'rotate' })}
        </div>
      </div>`,
    );
  if (!info.settings)
    return card(
      'Где хранить копии',
      html`<div class="col">
        <p>
          Выберите локальный диск, S3 или другой сервер. Для восстановления понадобится пароль,
          который вы сохраните вне сервера.
        </p>
        <div>${primary('backup-setup', 'Подключить хранилище', 'disk')}</div>
      </div>`,
    );
  const s = info.settings;
  return card(
    label[s.kind],
    html`<div class="col">
      <span class="break">${s.location}</span>
      <small>Зашифровано · лимит копий на инстанс — ${s.keep}.</small>
      ${modern(info) ? html`<small>Последнюю проверенную копию сохраняем даже сверх лимита. Для каждой новой установки лимит отдельный.</small>` : ''}
      <div class="actions">
        ${button('backup-read', 'Обновить список', { symbol: 'rotate' })}
        ${button('backup-setup', 'Настроить', { symbol: 'settings' })}
      </div>
    </div>`,
  );
}

function trialCards(info, readOnly) {
  if (!info.trials?.length) return '';
  return card(
    'Тестовые инстансы',
    html`<div class="col">
      ${info.trials.map(
        (t) =>
          html`<div class="spread wrap">
            <div class="col">
              <b>${name(t.id)} · ${stamp(t.created)}</b><code class="break">${t.key}</code>
              <small
                >${
                  t.cleanup_pending
                    ? 'Очистка не завершена. Проверьте Docker и повторите очистку. До этого удалить панель нельзя.'
                    : 'Внутренняя сеть Docker. После проверки удалите тестовый инстанс, чтобы освободить место.'
                }</small
              >
            </div>
            ${readOnly ? '' : button('backup-discard', t.cleanup_pending ? 'Повторить очистку' : 'Удалить тестовый инстанс', { id: t.key, kind: 'danger' })}
          </div>`,
      )}
    </div>`,
  );
}

const pageSize = 6;
const restricted = () => !!state.member && state.access?.role !== 'owner';
const modern = (info) => Array.isArray(info.instances) && !info.incomplete;

async function backupIndex(node, requested, offset, signal) {
  const request = requested ? { id: requested, offset, limit: pageSize } : { limit: pageSize };
  const info = await call('backup-status', request, signal, node);
  if (!Array.isArray(info.instances)) return info;
  let previous = 0;
  let next = info.next_instances_offset;
  while (next != null) {
    if (!Number.isSafeInteger(next) || next <= previous || next > 100000)
      throw Error('Список проектов изменился. Обновите страницу резервных копий.');
    const page = await call(
      'backup-status',
      { ...request, instances_offset: next, limit: 1 },
      signal,
      node,
    );
    info.instances.push(...page.instances);
    previous = next;
    next = page.next_instances_offset;
  }
  return info;
}

export async function backups(signal) {
  const node = state.node;
  const limited = restricted();
  const blocked = accessIssue('app-backups', { denied: limited });
  const extended = accessIssue('backups', { denied: limited });
  const readOnly = !!blocked;
  const requested = state.id;
  const page = Number(state.tab);
  const start = Number.isSafeInteger(page) && page > 0 ? page : 0;
  const listProjects = !limited || allowed('node.projects');
  const [info, apps] = await Promise.all([
    backupIndex(node, requested, start, signal),
    listProjects ? call('projects', {}, signal, node) : [],
  ]);
  const compose = apps.filter(
    (p) => p.method === 'compose' && (!limited || allowed('node.backup-status', p.id)),
  );
  const ids = [
    ...new Set([...compose.map((p) => p.id), ...(info.instances || info.items).map((r) => r.id)]),
  ];
  const id = ids.includes(requested) ? requested : ids[0];
  const current = compose.find((p) => p.id === id);
  const summary = info.instances?.find((r) => r.id === id);
  const configured = !!info.settings || info.configured;
  const offset = id === requested ? start : 0;
  // The initial page without an id is node-wide. Fetch the selected
  // instance explicitly, even when its newest copy is much older.
  const selected =
    id && requested !== id && summary?.count
      ? await call('backup-status', { id, offset, limit: pageSize }, signal, node)
      : info;
  const paged = Array.isArray(selected.instances);
  const all = selected.items.filter((r) => r.id === id).sort(order);
  const rows = paged ? all : all.slice(offset, offset + pageSize);
  const total = paged ? (requested === id || selected !== info ? selected.total : 0) : all.length;
  const next = paged
    ? selected.next_offset
    : offset + rows.length < total
      ? offset + rows.length
      : null;
  const checked = supported(info)
    ? summary?.checked || Math.max(0, ...all.map((r) => r.checked))
    : 0;
  const ready = supported(info) && info.installed && !info.archive_unavailable && !info.index_error;
  const history = current && total && current.runtime?.lineage !== summary?.lineage;
  const copy = copies.get(copyKey(node, id));
  const confirmed =
    copy?.snapshot &&
    !copy.busy &&
    !needsReview(copy) &&
    rows.some((r) => r.snapshot === copy.snapshot && r.checked);
  const sameDestination = copy?.destination === info.destination;
  const message = sameDestination
    ? (!confirmed && copy?.message) || ''
    : copy?.indexPending
      ? 'В прежнем хранилище записан снимок ' +
        copy.snapshot +
        '. Сверьте его индекс отдельно. Для работы с текущим хранилищем нажмите «Обновить список».'
      : copy?.uncertain
        ? 'Результат для прежнего хранилища неизвестен. Сверьте его снимки и журнал сервера. Для работы с текущим хранилищем нажмите «Обновить список».'
        : copy?.busy
          ? 'Дождитесь завершения операции в прежнем хранилище.'
          : '';
  const notice =
    id && !readOnly
      ? html`<small
          id="backup-progress"
          role="status"
          class="break ${copy?.busy ? '' : 'gold'}"
          data-id="${id}"
          data-node="${node}"
          ${message ? '' : 'hidden'}
          >${message || ''}</small
        >`
      : '';
  const controls =
    current && !readOnly && info.settings && info.installed && ready
      ? html`<div class="actions">
          ${button('backup-start', 'Создать копию', { kind: 'primary', symbol: 'plus', id, disabled: !!copy?.busy || needsReview(copy) })}<span
            class="row g6"
            >${button('backup-schedule', 'По расписанию', { id, disabled: !!extended })}${accessHelp(extended, 'Копия по расписанию')}</span
          >
        </div>`
      : '';
  const row = (r) =>
    html`<div
      class="spread wrap"
      data-backup-row
      data-destination="${selected.destination || ''}"
      data-instance="${id}"
      data-offset="${offset}"
    >
      <div class="col">
        <b>${stamp(r.created)} · ${bytes(r.bytes)}</b>
        <code class="break" title="${r.snapshot}">${r.snapshot.slice(0, 12)}</code>
        ${message && sameDestination && !copy.busy && copy.snapshot === r.snapshot ? html`<small class="gold">${copy.uncertain ? 'Сверьте результат проверки этого снимка' : 'Этот снимок нужно проверить'}</small>` : ''}
        <small
          >Тома · ${r.volumes.length} · Дампы · ${r.exports.length} ·
          ${info.index_error ? 'Индекс неполный · последняя отметка ' + copyDate(r.checked) : !supported(info) || r.recheck ? 'Повторно проверьте восстановление данных' : r.checked ? 'Данные проверены ' + stamp(r.checked) : r.verification?.services ? 'Службы запустились, данные не подтверждены' : r.verification?.archive ? 'Архив доступен, запуск не подтверждён' : 'Восстановление не проверено'}</small
        >
        ${!r.lineage ? html`<small>Прежняя копия без идентификатора установки. Автоматически не удаляется.</small>` : current && r.lineage !== current.runtime?.lineage ? html`<small>Другая установка с тем же именем. В текущий лимит не входит.</small>` : ''}
        ${r.protected ? html`<small>Сохранена сверх лимита до проверки более новой копии.</small>` : ''}
        ${r.retention_pending && !partialIndex(info) && current && r.lineage === current.runtime?.lineage ? html`<small class="gold" role="status">${trimWarning}</small>${!readOnly && !extended && ready ? button('backup-trim', 'Повторить очистку старых снимков', { id: r.snapshot }) : ''}` : ''}
      </div>
      ${readOnly || !ready ? '' : button('backup-restore', 'Восстановить для проверки', { id: r.snapshot, disabled: !!copy?.busy || needsReview(copy), title: 'Восстановить для проверки от ' + stamp(r.created) })}
    </div>`;
  const older = next != null && next > offset && next < total;
  const navigation =
    offset || older
      ? html`<div class="actions" data-backup-id="${id}">
          ${offset ? button('backup-page', 'Более новые', { id: String(Math.max(0, offset - pageSize)) }) : ''}
          ${older ? button('backup-page', 'Предыдущие копии', { id: String(next) }) : ''}
        </div>`
      : '';
  return {
    view: html`<div class="col">
      ${limited ? html`<small>Доступен просмотр резервных копий. Для проверки восстановления обратитесь к владельцу сервера.</small>` : ''}
      ${accessNote(blocked, { open: true })}
      ${!readOnly && extended && (info.trials?.length || rows.some((r) => r.retention_pending)) ? accessNote(extended) : ''}
      ${info.installed && !modern(info) ? html`<p class="gold">Обновите агент Arivo на сервере. Старая версия может показывать неполный список и удалять последнюю проверенную копию при достижении лимита.</p>` : ''}
      ${info.installed && !supported(info) ? html`<p class="gold">${upgrade}</p>` : ''}
      ${info.archive_unavailable ? html`<p class="gold">Хранилище недоступно. Показаны последние сведения из индекса. Проверьте наличие restic и доступность архива на сервере.</p>` : ''}
      ${info.index_error ? html`<p class="gold">Индекс копий требует сверки. ${readOnly ? 'Попросите владельца обновить список.' : 'Нажмите «Обновить список», чтобы свериться с хранилищем.'}</p>` : ''}
      ${!readOnly && info.partial_index ? html`<p class="gold">Проверен отдельный снимок. Нажмите «Обновить список», чтобы увидеть остальные копии в хранилище.</p>` : ''}
      ${!readOnly && info.unreadable_snapshot ? html`<p class="gold break" role="status">Не удалось прочитать описание снимка ${info.unreadable_snapshot}. Список неполный. Проверка доступных копий и создание новых продолжаются. Очистка всего хранилища приостановлена. Проверьте снимок и обновите список.</p>` : ''}
      <div class="${readOnly ? 'col' : 'split setup'}">
        ${!info.settings && !readOnly ? setup(info) : ''}
        ${card(
          'Приложение',
          !ids.length
            ? empty(
                readOnly
                  ? 'Нет доступных копий для просмотра.'
                  : 'Доступно для приложений из шаблона и Compose. Разверните инстанс в «Проекты».',
              )
            : html`<div class="col">
                ${select(
                  'instance',
                  'Проект и инстанс',
                  ids.map((k) => [k, name(k)]),
                  id,
                  'backup-select',
                )}
                ${facts([
                  [
                    history ? 'Последняя копия с этим именем' : 'Последняя копия',
                    copyDate(summary?.latest || all[0]?.created),
                  ],
                  [
                    history ? 'Проверка среди всех установок' : 'Успешное восстановление',
                    copyDate(checked),
                  ],
                ])}
                ${summary?.history_uncertain ? html`<small class="gold">История проверок неполная. Автоматическая очистка затронутых копий приостановлена. Проверьте восстановление более новой копии этой установки.</small>` : summary?.protected ? html`<small>Ранее проверенная копия занимает дополнительное место сверх лимита. Arivo сохранит её до успешной проверки более новой.</small>` : ''}
                ${notice}${controls}
                ${!current && !readOnly ? html`<small>Остались только копии. Для тестового запуска нужны исходные образы Docker на этом сервере.</small>` : ''}
              </div>`,
        )}
        ${info.settings && !readOnly ? setup(info) : ''}
      </div>
      ${trialCards(info, readOnly || !!extended)}
      ${
        configured && id && (!info.index_error || rows.length)
          ? card(
              'Копии · ' + name(id),
              rows.length
                ? html`<div class="col">
                    <small role="status" id="backup-page" tabindex="-1"
                      >${rows.length === 1 ? 'Копия ' + (offset + 1) : 'Копии ' + (offset + 1) + '–' + (offset + rows.length)}
                      из ${total}</small
                    >
                    ${rows.map(row)} ${navigation}
                  </div>`
                : offset
                  ? html`<div class="col">
                      Список копий изменился.
                      ${button('backup-select-page', 'К последним копиям', { id })}
                    </div>`
                  : empty(
                      !modern(info)
                        ? 'Копий нет в ответе агента. Обновите агент и проверьте снова.'
                        : readOnly
                          ? 'Для этого инстанса копий пока нет.'
                          : extended
                            ? 'Копий пока нет. Создайте первую вручную.'
                            : 'Копий пока нет. Создайте первую вручную или настройте расписание.',
                    ),
            )
          : ''
      }
      <details>
        <summary>Что сохраняет Arivo</summary>
        <p>
          Настройки приложения с секретами, исходный Compose, идентификаторы образов, именованные
          тома и обнаруженные базы. Для работающих PostgreSQL и MariaDB создаются SQL-дампы, для
          SQLite — отдельные файлы.
        </p>
        <p>
          Для запуска копии понадобятся закреплённые образы Docker. Файлы образов, внешние базы,
          ключи подключения к Git и данные за пределами томов сюда не входят.
        </p>
        <p>
          Аварийная копия самой панели создаётся отдельно при обновлении Arivo. Она не включает
          данные приложений.
        </p>
      </details>
    </div>`,
    mount() {
      if (!state.tab || id !== requested) return;
      const current = $('#backup-page');
      current?.focus({ preventScroll: true });
      current?.scrollIntoView({ block: 'center' });
    },
  };
}
on('backup-select-page', (id) => go('backups', id));
on('backup-page', (offset, action) => {
  const id = action.closest('[data-backup-id]').dataset.backupId;
  go('backups', id, offset);
});
onChange('backup-select', (id) => go('backups', id));
on('backup-rescan', refresh);
export function installRestic(node, valid, back) {
  const server = nodeName(state.nodes.find((n) => n.id === node) || { id: node });
  return review(
    'install',
    { component: 'restic' },
    {
      node,
      valid,
      back,
      async apply(operation, payload, current) {
        dialog(
          'Установка restic',
          html`<div role="status" id="restic-progress">
            ${server} · Устанавливаем пакет и проверяем версию…
          </div>`,
        );
        const progress = $('#restic-progress');
        let note, answer;
        try {
          answer = await confirmedMutation(node, operation, payload);
          if (!answer) note = 'Установка ожидает одобрения владельца.';
          else {
            if (!current()) return;
            const result = await call('backup-status', {}, undefined, node);
            note = result.installed
              ? 'restic установлен.'
              : 'Пакет установлен, но исполнитель не нашёл /usr/bin/restic.';
          }
        } catch (e) {
          note = (answer ? 'Пакет установлен. Не удалось повторить проверку. ' : '') + e.message;
        }
        if (!current()) return;
        const message = server + ' · ' + writeWarning(answer, note);
        if (progress.closest('#modal[open]')) back(message);
        else toast(message);
      },
    },
  );
}
on('backup-install', (_, b) => {
  const origin = originOf(b);
  return installRestic(
    origin.node,
    () => origin.current(b),
    (message) => {
      close();
      refresh();
      if (message) toast(message);
    },
  );
});
on('backup-read', async (_, action) => {
  const origin = originOf(action);
  const key = copyKey(origin.node, $('#backup-progress')?.dataset.id);
  const pending = copies.get(key);
  if (pending?.busy) return toast(pending.message);
  const review = needsReview(pending);
  let latest = await mutate('backup-refresh', {}, origin.node);
  if (!origin.ready() || copies.get(key) !== pending) return;
  if (latest?.index_error) throw Error('Не удалось сверить индекс хранилища.');
  if (pending?.indexPending && !pending.busy) {
    // Refresh returns the first page for the whole server. A successful
    // read of other snapshots says nothing about this particular receipt.
    const found = (reply) =>
      reply?.destination === pending.destination &&
      !reply.index_error &&
      reply.items?.some((row) => row.id === pending.id && row.snapshot === pending.snapshot);
    if (!found(latest) && latest?.destination === pending.destination) {
      latest = await call(
        'backup-status',
        { id: pending.id, snapshot: pending.snapshot, limit: 1 },
        undefined,
        origin.node,
      );
      if (!origin.ready() || copies.get(key) !== pending) return;
    }
    if (!found(latest)) {
      const reason =
        latest?.destination === pending.destination
          ? 'Снимок пока не найден в индексе.'
          : 'Настройки хранилища изменились. Проверьте прежнее хранилище.';
      let confirmation;
      confirmAction(
        origin.title('Сверьте сохранённый снимок'),
        html`<span class="break">${name(pending.id)} · ${pending.snapshot}</span> <br />${reason}
          Новая копия может повторно остановить приложение. Разрешить её создание в этой вкладке?
          Для запуска потребуется отдельное подтверждение.`,
        'Разрешить новую копию',
        () => {
          if (!origin.current(confirmation) || !$('#modal').open || copies.get(key) !== pending)
            return;
          updateCopy(pending, '');
          refresh();
        },
      );
      confirmation = $('#modal [data-action=confirm]');
      return;
    }
  }
  if (review && !pending.busy) copies.delete(key);
  toast(review ? 'Список обновлён. Сверьте снимки и журнал сервера.' : 'Список обновлён');
  refresh();
});

function updateDestination(value) {
  const f = $('[data-form=backup-storage]');
  if (!f) return;
  for (const section of f.querySelectorAll('[data-destination]')) {
    const hidden = section.dataset.destination !== value;
    section.hidden = hidden;
    for (const input of section.querySelectorAll('input')) input.disabled = hidden;
  }
}
on('backup-setup', async (_, action) => {
  const origin = originOf(action);
  const info = await call('backup-status', { limit: 1 }, undefined, origin.node);
  if (!origin.ready()) return;
  const current = info.settings || {};
  const type = current.kind || 'local';
  const required = { required: true };
  const pass = { required: true, type: 'password', maxLength: 256, autocomplete: 'new-password' };
  openBackup(
    origin,
    'Хранилище приложений',
    form(
      'backup-storage',
      html`
        ${current.kind ? html`<p>Для смены места хранения или срока укажите пароль заново. Предыдущие копии останутся в прежнем хранилище. Для доступа к ним подключите его повторно.</p>` : ''}
        ${select('kind', 'Где хранить', Object.entries(label), type, 'backup-destination')}
        <div data-destination="local">
          <small
            >Папка ${info.local}. Для защиты от потери сервера выберите удалённое хранилище.</small
          >
        </div>
        <div data-destination="s3" class="col">
          ${field('s3_endpoint', 'Адрес S3', type === 's3' ? current.endpoint : '', { ...required, placeholder: 'https://s3.eu-central-1.amazonaws.com', type: 'url' })}
          <div class="grid2">
            ${field('bucket', 'Бакет', current.bucket, required)}${field('region', 'Регион', current.region, { placeholder: 'eu-central-1' })}
          </div>
          ${field('access_key', 'Ключ доступа', '', pass)}
          ${field('secret_key', 'Секретный ключ', '', pass)}
          <small>Нужны чтение, запись и очистка выделенного префикса arivo в бакете.</small>
        </div>
        <div data-destination="sftp" class="col">
          ${field('sftp_host', 'Имя сервера', type === 'sftp' ? current.endpoint : '', { ...required, placeholder: 'backup.example.org' })}
          ${field('login', 'Пользователь SFTP', current.login, required)}
          <small
            >Для SFTP, в том числе на другом сервере Arivo, заранее сохраните на этом узле ключ
            /etc/arivo/backup_ed25519 и проверенный ключ сервера в /etc/arivo/backup_known_hosts.
            Используется порт 22 и папка arivo в домашней папке пользователя.</small
          >
        </div>
        <div class="grid2">
          ${field('namespace', 'Папка этого сервера', current.namespace || 'server-' + crypto.getRandomValues(new Uint16Array(1))[0], { ...required, maxLength: 40, placeholder: 'my-server' })}
          ${field('keep', 'Копий на инстанс', current.keep || 7, { ...required, type: 'number', min: 1, max: 90 })}
        </div>
        <small
          >У каждого сервера должна быть своя папка.
          ${modern(info) ? 'Последняя проверенная копия хранится сверх лимита до успешной проверки более новой. Оставьте для неё место.' : 'Старая версия агента удаляет копии сверх лимита сразу после записи.'}</small
        >
        ${toggle('initialize', 'Создать новое пустое хранилище', !current.kind)}
        <small
          >Для доступа к прежним копиям отключите создание и укажите прежние папку и пароль.</small
        >
        ${field('password', 'Пароль шифрования · от 16 символов', '', pass)}
        ${field('repeat', 'Повторите пароль', '', pass)}
        ${toggle('stored', 'Пароль сохранён вне этого сервера', false)}
        <small>При потере сервера без пароля восстановить данные будет невозможно.</small>
      `,
      'Проверить и подключить',
    ),
  );
  updateDestination(type);
});
onChange('backup-destination', updateDestination);
onForm('backup-storage', async (d, f) => {
  const origin = submitted(f);
  if (d.password.length < 16 || d.password.trim() !== d.password)
    throw Error('Нужно не менее 16 символов без пробелов по краям.');
  if (d.password !== d.repeat) throw Error('Пароли не совпадают.');
  if (!d.stored) throw Error('Сохраните пароль в менеджере паролей вне этого сервера.');
  const settings = {
    kind: d.kind,
    namespace: d.namespace.trim(),
    keep: Number(d.keep),
    password: d.password,
  };
  if (d.kind === 's3')
    Object.assign(settings, {
      endpoint: d.s3_endpoint.trim(),
      region: d.region.trim(),
      bucket: d.bucket.trim(),
      access_key: d.access_key,
      secret_key: d.secret_key,
    });
  if (d.kind === 'sftp')
    Object.assign(settings, { endpoint: d.sftp_host.trim(), login: d.login.trim() });
  await mutate('backup-save', { settings, stored: true, initialize: !!d.initialize }, origin.node);
  if (!origin.current(f)) return;
  close();
  refresh();
  toast('Хранилище подключено');
});

export async function inspectBackup(node, id) {
  const [info, apps] = await Promise.all([
    call('backup-status', { id, limit: 1 }, undefined, node),
    call('projects', {}, undefined, node),
  ]);
  if (!info.settings || !info.installed) return null;
  if (!supported(info) || !/^[0-9a-f]{64}$/.test(info.destination || '')) throw Error(upgrade);
  if (info.index_error)
    throw Error('Обновите список в резервных копиях, чтобы восстановить индекс.');
  const app = apps.find((p) => p.id === id && p.method === 'compose');
  if (
    !app ||
    app.runtime?.unknown ||
    typeof app.runtime?.running !== 'boolean' ||
    !app.runtime?.release ||
    !/^[0-9a-f]{32}$/.test(app.runtime.lineage || '')
  )
    throw Error('Не удалось подтвердить состояние инстанса. Проверьте проект и обновите список.');
  const { release, running, lineage } = app.runtime;
  return {
    location: info.settings.location,
    approval: { destination: info.destination, release, running, lineage },
  };
}

export const sameBackupTarget = (reviewed, current) =>
  reviewed &&
  current &&
  reviewed.lineage === current.lineage &&
  reviewed.destination === current.destination &&
  reviewed.running === current.running;

function prepareCopy(origin, id, target, changed = false) {
  if (!target) {
    close();
    go('backups', id);
    toast('Сначала подключите хранилище для этого сервера.');
    return;
  }
  const { approval, location } = target;
  origin.backup = approval;
  openBackup(
    origin,
    'Копия · ' + name(id),
    form(
      'backup-create',
      html` ${changed ? html`<p class="gold" role="status">Назначение или состояние приложения изменилось. Ничего не скопировано. Проверьте новые условия.</p>` : ''}
        <p class="break">Хранилище · ${location}</p>
        <small>Релиз · ${approval.release.slice(0, 12)}</small>
        <p>
          ${approval.running ? 'На время создания дампов и снимка томов приложение будет недоступно. После копирования файлов Arivo возобновит работу и отправит данные в хранилище.' : 'Инстанс останется остановленным. Сохраним тома и настройки без запуска серверов баз данных.'}
        </p>
        ${toggle('verify', 'Сразу проверить восстановление', true)}
        <small
          >Для проверки понадобится место под временную копию. После теста Arivo удалит её. После
          начала копирования окно можно закрыть. Чтобы проверка запустилась, оставайтесь в этой
          вкладке на выбранном сервере.</small
        >
        <span role="status" data-progress></span>`,
      changed ? 'Подтвердить новые условия и создать' : 'Создать копию',
      id,
    ),
  );
}
on('backup-start', async (id, action) => {
  const origin = originOf(action);
  const pending = copies.get(copyKey(origin.node, id));
  if (pending?.busy) return toast(pending.message);
  if (needsReview(pending)) return reviewUnknown(origin, pending);
  const target = await inspectBackup(origin.node, id);
  if (origin.ready()) prepareCopy(origin, id, target);
});

function retryCheck(origin, id, saved, reason) {
  origin.destination = origin.backup.destination;
  openBackup(
    origin,
    'Копия сохранена',
    form(
      'backup-recover',
      html`<p class="break">${name(id)} · ${stamp(saved.created)}</p>
        ${saved.index_pending ? html`<p class="gold break">${indexWarning(saved.snapshot)}</p>` : ''}
        ${reason ? html`<p class="gold break">Восстановление не подтверждено. ${reason}</p>` : ''}
        <small>Проверим тот же снимок в отдельной сети. Рабочее приложение продолжит работу.</small>
        ${saved.retention_pending ? html`<small class="gold">${trimWarning}</small>` : ''}
        <input type="hidden" name="instance" value="${id}" />
        <span role="status"></span>
        ${button('backup-finish', 'К списку копий', { id })}`,
      saved.index_pending ? 'Сверить и проверить снимок' : 'Повторить проверку',
      saved.snapshot,
    ),
  );
  $('#modal [type=submit]').focus();
}

onForm('backup-create', async (d, f, id) => {
  const origin = submitted(f);
  const { node, backup: expected } = origin;
  const key = copyKey(node, id);
  const visible = () => origin.current(f) && $('#modal').open;
  const progress = f.querySelector('[data-progress]');
  progress.textContent = 'Сверяем хранилище и запущенный релиз…';
  let current;
  try {
    current = await inspectBackup(node, id);
  } catch (error) {
    if (visible()) throw error;
    return;
  } finally {
    progress.textContent = '';
  }
  if (!visible()) return;
  if (
    !sameBackupTarget(expected, current?.approval) ||
    expected.release !== current.approval.release
  )
    return prepareCopy(origin, id, current, true);
  if (copies.get(key)?.busy) throw Error('Копирование уже выполняется.');
  if (needsReview(copies.get(key))) return reviewUnknown(origin, copies.get(key));
  const copy = { node, id, key, destination: expected.destination };
  copies.set(key, copy);
  const active = () => copies.get(key) === copy && signedIn();
  const report = (message) => {
    updateCopy(copy, message, true);
    if (visible()) progress.textContent = message;
  };
  const notify = (message) => notifyCopy(copy, message);
  report('Создаём копию. Дождитесь завершения…');
  let saved;
  try {
    saved = await mutate('backup-create', { id, ...expected, confirm: true }, node);
    if (!active()) return;
    if (saved?.id !== id || !/^[0-9a-f]{64}$/.test(saved?.snapshot || ''))
      throw Error('Нет номера снимка.');
    copy.snapshot = saved.snapshot;
    copy.indexPending = saved.index_pending === true;
    if (copy.indexPending && !d.verify) {
      const warning = indexWarning(saved.snapshot);
      updateCopy(copy, warning);
      if (visible()) retryCheck(origin, id, saved);
      else notify(warning);
      return;
    }
    if (d.verify) {
      if (copy.switched || node !== state.node || restricted()) {
        const warning =
          (copy.indexPending ? indexWarning(saved.snapshot) + ' ' : '') +
          'Проверка не запущена после смены сервера или доступа. Выберите «Восстановить для проверки» у копии от ' +
          stamp(saved.created) +
          '.';
        updateCopy(copy, warning);
        notify(warning);
        return;
      }
      report('Копия сохранена. Проверяем восстановление данных…');
      if (visible()) {
        const submit = f.querySelector('[type=submit]');
        submit.disabled = true;
        submit.textContent = 'Проверяем восстановление…';
      }
      const verified = await mutate(
        'backup-verify',
        { id, snapshot: saved.snapshot, destination: expected.destination, confirm: true },
        node,
      );
      if (!active()) return;
      if (
        verified.result?.data_verified !== true ||
        verified.item?.id !== id ||
        verified.item.snapshot !== saved.snapshot ||
        !Number.isSafeInteger(verified.item.checked) ||
        verified.item.checked <= 0
      )
        throw Error('Сервер не подтвердил восстановление данных.');
      if (verified.item) saved = verified.item;
    }
  } catch (e) {
    if (!active()) return;
    if (unknownOutcome(e)) return unconfirmed(origin, f, copy);
    if (copy.snapshot) {
      const warning = copy.indexPending
        ? indexWarning(saved.snapshot)
        : 'Копия сохранена. Повторите проверку снимка от ' + stamp(saved.created) + '.';
      updateCopy(copy, warning);
      if (visible()) retryCheck(origin, id, saved, e.message);
      else notify(warning);
      return;
    }
    updateCopy(copy, '');
    if (!visible()) return notify('Не удалось создать копию. Проверьте журнал.');
    if (e.message.includes('Заново проверьте назначение')) {
      const latest = await inspectBackup(node, id);
      if (visible()) prepareCopy(origin, id, latest, true);
      return;
    }
    throw e;
  } finally {
    progress.textContent = '';
  }
  updateCopy(copy, '');
  const message =
    (d.verify ? 'Копия создана и проверена' : 'Копия создана') +
    (saved.retention_pending ? '. ' + trimWarning : '');
  if (!visible()) return notify(message);
  close();
  go('backups', id);
  toast(message);
});

on('backup-trim', async (snapshot, action) => {
  const origin = originOf(action);
  const { instance, offset, destination } = action.closest('[data-backup-row]').dataset;
  const info = await call(
    'backup-status',
    { id: instance, offset: Number(offset), limit: pageSize },
    undefined,
    origin.node,
  );
  if (!origin.ready()) return;
  const row = info.items.find((r) => r.id === instance && r.snapshot === snapshot);
  if (
    restricted() ||
    !supported(info) ||
    partialIndex(info) ||
    !info.destination ||
    info.destination !== destination ||
    !info.settings ||
    !row?.retention_pending
  )
    throw Error('Список копий изменился. Обновите страницу для сверки.');
  let confirmation;
  confirmAction(
    origin.title('Повторить очистку старых снимков?'),
    html`<b class="break">${name(instance)} · ${info.settings.location}</b>
      <p>
        Удалим только старые снимки этой установки сверх лимита ${info.settings.keep}. Последняя
        проверенная копия сохранится. Создание копии и проверка восстановления не повторятся.
      </p>`,
    'Очистить старые снимки',
    async () => {
      if (!origin.current(confirmation) || !action.isConnected || !$('#modal').open) return;
      const reply = await mutate(
        'backup-trim',
        { id: instance, snapshot, destination: info.destination, confirm: true },
        origin.node,
      );
      if (!origin.current(confirmation)) return;
      if (!reply.trimmed) throw Error('Результат очистки не подтверждён. Обновите список.');
      toast('Старые снимки проверены, очистка завершена');
      refresh();
    },
  );
  confirmation = $('#modal [data-action=confirm]');
});

on('backup-restore', async (snapshot, action) => {
  const origin = originOf(action);
  const row = action.closest('[data-backup-row]').dataset;
  const creating = copies.get(copyKey(origin.node, row.instance));
  if (creating?.busy) return toast(creating.message);
  if (needsReview(creating)) return reviewUnknown(origin, creating);
  const info = await call(
    'backup-status',
    { id: row.instance, snapshot, limit: 1 },
    undefined,
    origin.node,
  );
  if (!origin.ready()) return;
  if (
    !supported(info) ||
    info.index_error ||
    !info.destination ||
    info.destination !== row.destination
  )
    throw Error('Обновите агент и проверьте список копий.');
  origin.destination = info.destination;
  const r = info.items.find((item) => item.id === row.instance && item.snapshot === snapshot);
  if (
    !r ||
    (row.lineage && row.lineage !== r.lineage) ||
    (row.release && row.release !== r.release)
  )
    throw Error('Список копий изменился. Обновите страницу и выберите нужную дату заново.');
  openBackup(
    origin,
    'Проверить восстановление',
    form(
      'backup-recover',
      html` ${facts([
          ['Инстанс', name(r.id)],
          ['Снимок', r.snapshot],
          ['Дата', stamp(r.created)],
          ['Размер', bytes(r.bytes)],
          ['Тома', r.volumes.join(', ') || 'Нет'],
          ['Дампы', r.exports.join(', ') || 'Нет'],
        ])}
        <p>
          Запустим отдельный тестовый инстанс без открытых портов и доступа в интернет. Проверим
          содержимое, запуск и доступность. Работающий инстанс не изменится.
        </p>
        ${
          r.keep_allowed === true && !accessIssue('backups')
            ? html`${toggle('keep', 'Оставить тестовый инстанс для ручной проверки', false)}
                <small
                  >Пока он работает, ему нужны память и место на диске. Удалить его можно здесь
                  же.</small
                >`
            : html`<small
                >${
                  r.keep_allowed === false
                    ? 'Для сетевого шаблона временный инстанс будет удалён сразу после проверки.'
                    : 'Сервер не подтвердил возможность оставить инстанс. После проверки он будет удалён.'
                }
                Копия в хранилище сохранится.</small
              >`
        }
        <input type="hidden" name="instance" value="${r.id}" />
        <span role="status"></span>`,
      'Восстановить для проверки',
      snapshot,
    ),
  );
});
onForm('backup-recover', async (d, f, snapshot) => {
  const origin = submitted(f);
  const key = copyKey(origin.node, d.instance);
  const previous = copies.get(key);
  if (previous?.busy) return toast(previous.message);
  if (
    previous?.uncertain ||
    (previous?.indexPending &&
      (previous.snapshot !== snapshot || previous.destination !== origin.destination))
  )
    return reviewUnknown(origin, previous);
  const copy = {
    key,
    node: origin.node,
    id: d.instance,
    snapshot,
    indexPending: previous?.indexPending && previous.snapshot === snapshot,
    destination: origin.destination,
  };
  copies.set(key, copy);
  const progress = f.querySelector('[role=status]');
  progress.textContent = 'Восстанавливаем в отдельной сети. Дождитесь результата…';
  updateCopy(copy, progress.textContent, true);
  let result, item;
  try {
    ({ result, item } = await mutate(
      'backup-verify',
      {
        snapshot,
        id: d.instance,
        destination: origin.destination,
        confirm: true,
        keep: !!d.keep,
      },
      origin.node,
    ));
    if (
      result?.data_verified !== true ||
      item?.id !== d.instance ||
      item.snapshot !== snapshot ||
      !Number.isSafeInteger(item.checked) ||
      item.checked <= 0
    )
      throw Error('Сервер не подтвердил восстановление данных.');
  } catch (error) {
    if (copies.get(key) !== copy || !signedIn()) return;
    if (unknownOutcome(error)) return unconfirmed(origin, f, copy);
    updateCopy(copy, copy.indexPending ? indexWarning(snapshot) : '');
    if (origin.current(f) && $('#modal').open) throw error;
    return notifyCopy(copy, 'Не удалось проверить восстановление. Сверьте журнал сервера.');
  } finally {
    progress.textContent = '';
  }
  if (copies.get(key) !== copy || !signedIn()) return;
  updateCopy(copy, '');
  if (!origin.current(f) || !$('#modal').open) return notifyCopy(copy, 'Восстановление проверено');
  dialog(
    origin.title('Восстановление проверено'),
    html`<div class="col">
      ${facts([
        ['Запущено служб', result.services],
        ['Восстановлено томов', result.volumes],
        ['Базы ответили на запрос', result.databases],
        ['Порт приложения', result.port || 'Не требуется'],
      ])}
      ${item?.retention_pending ? html`<p class="gold" role="status">${trimWarning}</p>` : ''}
      ${
        result.trial
          ? html`<p>
                Тестовый проект Docker Compose оставлен для проверки на сервере. Его можно найти в
                «Сервисы» по имени проекта.
              </p>
              <code class="break">${result.trial.key}</code>`
          : html`<p>Временный инстанс удалён. Рабочие данные не менялись.</p>`
      }
      ${button('backup-finish', 'К списку копий', { id: d.instance, kind: 'primary' })}
    </div>`,
  );
});
on('backup-finish', (id) => {
  close();
  go('backups', id);
});
on('backup-discard', async (key, action) => {
  const origin = originOf(action);
  const info = await call('backup-status', { limit: 1 }, undefined, origin.node);
  if (!origin.ready()) return;
  const t = info.trials.find((v) => v.key === key);
  if (!t) throw Error('Тестовый инстанс не найден.');
  let confirmation;
  confirmAction(
    origin.title('Удалить тестовый инстанс?'),
    'Будут удалены временные контейнеры и тома ' +
      key +
      '. Копия в хранилище и рабочий инстанс сохранятся.',
    'Удалить',
    async () => {
      if (!origin.current(confirmation) || !action.isConnected || !$('#modal').open) {
        toast('Страница или сервер изменились. Снова выберите тестовый инстанс.');
        return;
      }
      await mutate('backup-discard', { key, id: t.id, confirm: true }, origin.node);
      if (!origin.current(confirmation)) return;
      toast('Тестовый инстанс удалён');
      refresh();
    },
  );
  confirmation = $('#modal [data-action=confirm]');
});
