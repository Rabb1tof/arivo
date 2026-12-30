import { html, button, on, dialog, stamp } from './components.js';
import { state, call, go } from './client.js';
import { nodeName } from './targets.js';

const hash = (id) => typeof id === 'string' && /^[a-f0-9]{64}$/.test(id);
const supported = (info) => info?.backup_protocol === 2 && info.data_verification === true;
const incomplete = (info) =>
  !!(
    info?.archive_unavailable ||
    info?.partial_index ||
    info?.index_error ||
    info?.incomplete ||
    info?.unreadable_snapshot
  );
const installed = (app) => app?.runtime?.lineage;
const date = (ts) => (Number.isSafeInteger(ts) && ts > 0 ? stamp(ts) : 'Нет сведений');
const verified = (row) => {
  const v = row?.verification;
  return (
    !row?.recheck &&
    !row?.history_uncertain &&
    row?.created > 0 &&
    row?.checked >= row.created &&
    v?.archive >= row.created &&
    v.services >= v.archive &&
    v.data >= v.services &&
    v.data === row.checked
  );
};

export async function readProtection(app, node, signal) {
  if (
    app?.method !== 'compose' ||
    state.accessVersion < 7 ||
    (state.member && state.access?.role !== 'owner')
  )
    return null;
  return await call(
    'backup-status',
    { id: app.id, limit: 1, protection: true },
    signal,
    node,
  ).catch(() => ({ incomplete: true }));
}

function checks(row) {
  const v = row.verification || {};
  return html`<details>
    <summary>Что проверено</summary>
    <div class="col tight break">
      <small>Снимок · ${row.snapshot}</small>
      <small>Релиз · ${row.release}</small>
      <small>Архив · ${date(v.archive)}</small>
      <small>Запуск служб · ${date(v.services)}</small>
      <small
        >Содержимое данных · ${verified(row) ? date(v.data) : 'Проверка не подтверждена'}</small
      >
      <small>Тома · ${row.volumes?.join(', ') || 'Нет'}</small>
      <small>Дампы · ${row.exports?.join(', ') || 'Нет'}</small>
    </div>
  </details>`;
}

export function protection(app, info) {
  if (!info) return '';
  const p = info.protection;
  const matches =
    installed(app) &&
    p?.id === app.id &&
    p.lineage === installed(app) &&
    p.release === app.runtime.release &&
    p.destination === info.destination &&
    hash(info.destination);
  const valid = (row) => row?.id === app.id && row.lineage === installed(app) && hash(row.snapshot);
  const latest = matches && valid(p.latest) ? p.latest : null;
  const last = matches && valid(p.tested) && verified(p.tested) ? p.tested : null;
  const partial = incomplete(info) || p?.incomplete || !matches || !supported(info);
  const good =
    !partial &&
    info.installed === true &&
    verified(latest) &&
    latest.matches_release === true &&
    latest.release === app.runtime.release;
  const status = good
    ? 'Данные и запуск проверены для этого релиза'
    : verified(latest)
      ? 'Есть прежняя проверка. Совпадение с текущим состоянием не подтверждено.'
      : latest?.verification?.services
        ? 'Службы запускались. Данные не подтверждены.'
        : 'Восстановление данных не проверено';
  return html`<section class="protection col tight" data-protection>
    <b>Защита данных</b>
    ${
      latest
        ? html`
            <div>
              Последняя копия · ${date(latest.created)} ·
              <code>${latest.snapshot.slice(0, 12)}</code>
            </div>
            <small class="${good ? 'good' : 'gold'}">${status}</small>
            ${checks(latest)}
          `
        : html`<small
            >${info.installed === false ? 'Для проверки нужен restic на этом сервере.' : info.settings === null && !info.configured && !info.index_error ? 'Хранилище не подключено.' : partial ? 'Нет подтверждённых сведений о свежей копии.' : 'У текущей установки ещё нет копий.'}</small
          >`
    }
    ${
      last
        ? html`<div>Последняя успешная проверка · ${date(last.checked)}</div>
            <small
              >Копия от ${date(last.created)} ·
              <code>${last.snapshot.slice(0, 12)}</code
              >${last.release !== p.release ? ' · другой релиз' : last.matches_release !== true ? ' · прежний состав' : ''}</small
            >
            ${last.snapshot !== latest?.snapshot ? checks(last) : ''}`
        : html`<small>Нет подтверждённой проверки данных для этой установки.</small>`
    }
    ${info.archive_unavailable ? html`<small class="gold">Хранилище недоступно. Видны прежние отметки. Проверьте restic и путь к архиву.</small>` : ''}
    ${partial && !info.archive_unavailable ? html`<small class="gold">Сведения неполные. Сверьте индекс копий и доступность хранилища.</small>` : ''}
    ${
      latest &&
      supported(info) &&
      !info.index_error &&
      !info.archive_unavailable &&
      info.installed &&
      info.settings
        ? html`<div
            class="actions"
            data-backup-row
            data-destination="${p.destination}"
            data-instance="${app.id}"
            data-lineage="${latest.lineage}"
            data-release="${latest.release}"
          >
            ${button('backup-restore', good ? 'Повторить проверку' : 'Проверить свежую копию', { id: latest.snapshot })}
            ${button('backup-production-guide', 'Восстановление в работу', { id: latest.snapshot })}
          </div>`
        : html`<div>${button('protection-list', 'К резервным копиям', { id: app.id })}</div>`
    }
  </section>`;
}
on('protection-list', (id) => go('backups', id));
on('backup-production-guide', (snapshot, b) => {
  const id = b.closest('[data-backup-row]').dataset.instance;
  dialog(
    'Восстановление в работу',
    html`<div class="col break">
      <b>${id} · ${nodeName(state.nodes.find((n) => n.id === state.node))}</b>
      <code>${snapshot}</code>
      <p>
        Замена рабочих данных требует отдельного переноса и окна простоя. Изменения после даты копии
        можно потерять.
      </p>
      <ol>
        <li>Проверьте выбранный снимок на изолированном инстансе.</li>
        <li>
          Сохраните текущее состояние. Восстановите нужные файлы или дамп средствами restic в
          отдельную пустую папку с ограниченным доступом.
        </li>
        <li>
          Сверьте версию базы и содержимое. Согласуйте остановку записи, перенос и проверку перед
          возвратом в работу.
        </li>
      </ol>
      <small
        >Эта инструкция не меняет рабочую базу. Откат образа не отменяет миграцию данных.</small
      >
      ${button('close', 'Закрыть')}
    </div>`,
  );
});

export function requirePlan(result, id) {
  if (state.accessVersion >= 7 && result.launch_plan?.instance !== id)
    throw Error(
      'Нет плана для этого инстанса. Обновите Arivo на выбранном сервере и проверьте настройки заново.',
    );
}
export function blocked(result) {
  return !!result.launch_plan && (result.launch_plan.blocked || !result.launch_guard);
}
export function launchImpact(result, app, info) {
  const p = result.launch_plan;
  if (!p) return '';
  const flags = {
    storage: 'Требуется сверка данных',
    command: 'Изменятся условия запуска',
    address: 'Проверьте маршруты и доступность',
    image: 'Будет заменён образ',
    variable: 'Значение скрыто',
    configuration: 'Изменится настройка',
  };
  const change = { added: 'Добавлена', removed: 'Удалена', changed: 'Изменена' };
  const rows = [...(p.items || [])].sort(
    (a, b) => Number(b.effect === 'storage') - Number(a.effect === 'storage'),
  );
  return html`<section class="launch-impact col" data-launch-impact>
    <b class="break">${p.instance} · что изменится</b>
    ${p.downtime ? html`<b class="gold">Возможен простой во время замены и проверки запуска.</b>` : ''}
    ${p.targets?.length ? html`<small class="break">Затронутые службы · ${p.targets.join(', ')}</small>` : ''}
    ${p.current ? html`<small class="break">Сейчас · коммит ${p.current}</small>` : ''}
    ${result.revision || result.latest ? html`<small class="break">После · коммит ${result.revision || result.latest}</small>` : ''}
    ${blocked(result) ? html`<p class="bad" role="alert">${p.storage === 'changed' ? 'Меняется точка хранения. Деплой не переносит данные. Проверьте прежний и новый том отдельно.' : 'Не удалось сверить состав и состояние. Обновите список и получите новый план.'} Запуск заблокирован.</p>` : ''}
    ${
      rows.length
        ? rows.map((r) => {
            const variable = r.field_id === 'variable' || r.effect === 'variable';
            const before = variable ? (r.before == null ? '—' : 'Задана') : r.before || '—';
            const after = variable ? change[r.change] || 'Скрыто' : r.after || '—';
            return html`<div class="launch-row col tight break">
              <b>${r.field}</b
              ><small>${variable ? flags.variable : flags[r.effect] || flags.configuration}</small>
              <div class="launch-pair">
                <div><small>Сейчас</small> ${before}</div>
                <div>
                  <small>После</small>
                  ${after}
                </div>
              </div>
            </div>`;
          })
        : result.kind !== 'images' && p.storage === 'same'
          ? html`<small>Условия запуска без изменений.</small>`
          : ''
    }
    ${protection(app, info)}
    ${app?.method === 'compose' ? html`<small>Возврат образа не отменяет изменения базы данных.</small>` : ''}
  </section>`;
}
