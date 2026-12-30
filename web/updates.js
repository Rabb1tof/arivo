import {
  $,
  html,
  help,
  toggle,
  select,
  on,
  onChange,
  button,
  icon,
  primary,
  card,
  confirmAction,
  toast,
  stamp,
} from './components.js';
import { panel, state, refresh, backgroundRefresh } from './client.js';
import { systemPackages } from './packages.js';
import { batches } from './batches.js';
import { advisories } from './evidence.js';
import { accessIssue, accessNote } from './server-access.js';
import { versionCenter } from './software.js';

let data;
const previewVersion = (v) => /^\d+\.\d+\.\d+-/.test(v || '');
const labelFor = (v) => (previewVersion(v) ? 'Предрелиз' : 'Стабильный выпуск');
function tracks(r, pending) {
  if (!r.configured || !r.track) return '';
  const options = [
    [
      'installed',
      r.pinned ? 'Закреплённая версия' : r.official ? 'Стабильные выпуски' : 'Канал установки',
    ],
  ];
  if (r.official && r.pinned) options.push(['stable', 'Стабильные выпуски']);
  if (r.prerelease_supported) options.push(['prerelease', 'Предрелизы']);
  if (!options.some(([k]) => k === r.track))
    options.push([r.track, r.track === 'stable' ? 'Стабильные выпуски' : 'Канал недоступен']);
  const note =
    r.track === 'prerelease'
      ? 'Предрелизы могут содержать ошибки. Установка только после подтверждения.'
      : r.track === 'installed' && r.pinned
        ? 'Закреплённая версия действует на самой панели. У каждого агента свой источник. Для новых тестовых версий выберите «Предрелизы».'
        : previewVersion(r.current) && r.official
          ? 'Установлен предрелиз. Переход на стабильный выпуск станет доступен, когда он будет новее.'
          : !r.official
            ? 'Источник указан при установке на сервере.'
            : 'Доступны только опубликованные стабильные версии.';
  return html`<div class="release-track">
    ${options.length > 1 && !pending ? select('track', 'Канал обновлений', options, r.track, 'release-track') : html`<b>${options.find(([k]) => k === r.track)?.[1]}</b>`}
    <small class="break" role="status">${note}</small>
  </div>`;
}
onChange('release-track', async (track, el) => {
  const before = data.release.track;
  if (track === before) return;
  const root = el.closest('.release-hero');
  const install = $('[data-action=plan-release]');
  if (install) install.disabled = true;
  el.disabled = true;
  let changed = false;
  try {
    await panel('release-track', { track });
    changed = true;
    if (root?.isConnected) {
      toast('Канал сохранён. Проверяем выпуски…');
      await panel('check-release');
    }
  } finally {
    if (!changed) {
      el.value = before;
      el.disabled = false;
      selection();
    } else if (root?.isConnected) refresh();
  }
});
function changeList(notes) {
  return html`<ul class="release-changes">
    ${notes.changes.map((line) => html`<li>${line}</li>`)}
  </ul>`;
}
function history(release) {
  const entries = release.history || [];
  const target = release.available || release.current;
  const notes =
    release.notes?.version === target ? release.notes : entries.find((s) => s.version === target);
  const rest = entries.filter((s) => s.version !== target);
  return html`<section class="card pad col release-history">
    <div class="spread wrap">
      <h2>Что нового</h2>
      <span class="tag">${labelFor(target)} · v${target}</span>
    </div>
    ${notes ? changeList(notes) : html`<small>Описания этой версии пока нет в канале обновлений.</small>`}
    ${
      rest.length
        ? html`<details>
            <summary>История версий · ${rest.length}</summary>
            ${rest.map(
              (item) =>
                html`<h3>
                    Arivo ${item.version}${previewVersion(item.version) ? ' · Предрелиз' : ''}
                  </h3>
                  ${changeList(item)}`,
            )}
          </details>`
        : ''
    }
    <a
      class="release-link"
      href="https://github.com/Rabb1tof/arivo/releases/tag/v${target}"
      target="_blank"
      rel="noopener noreferrer"
      >О выпуске на GitHub ${icon('external', 15)}</a
    >
  </section>`;
}
function selected() {
  return [...document.querySelectorAll('input[name=target]:checked')].map((el) => el.value);
}
function selection() {
  const count = selected().length;
  const button = $('[data-action=plan-release]');
  if (!button) return;
  button.disabled = count === 0 || button.closest('[data-locked]') !== null;
  $('#update-count').textContent = count ? 'К установке · ' + count : 'Выберите серверы';
}
onChange('update-target', selection);
const name = (n) => (n.local ? 'Панель и локальный агент' : n.name);
const labels = {
  done: 'Готово',
  applying: 'Обновление',
  waiting: 'В очереди',
  failed: 'Ошибка',
  unknown: 'Нет подтверждения',
  reverted: 'Возврат к прежней версии',
  switching: 'Перезапуск',
  queued: 'Задание принято',
};
export async function updates(signal) {
  if (state.accessVersion >= 4 && state.id === 'system') return systemPackages(signal);
  if (state.accessVersion >= 4 && state.id === 'apps') return batches(signal);
  if (state.accessVersion >= 5 && state.id === 'security') return advisories(signal);
  const separate = state.accessVersion >= 2;
  if (separate && state.id !== 'panel') return versionCenter(signal);
  const r = (data = await panel('release', {}, signal)),
    release = r.release;
  const needsHub = r.nodes.some((n) => n.local && n.update_available);
  // An upgrade via the CLI can leave an older, completed UI plan on disk.
  const completed = r.plan?.steps.every((step) => step.state === 'done');
  const steps = completed && r.plan.version !== release.current ? [] : r.plan?.steps || [];
  const pending = ['waiting', 'applying'].includes(steps.find((s) => s.state !== 'done')?.state);
  const failed = steps.find((s) => ['failed', 'unknown', 'reverted'].includes(s.state));
  const blocked = r.nodes.some(
    (n) => n.track_unsupported && n.online && n.control !== false && n.updates,
  );
  const retryBlocked =
    failed &&
    ((r.plan.track || 'installed') !== (release.track || 'installed') ||
      r.nodes.some((n) => n.id === failed.id && n.track_unsupported));
  const rollbackIssue = accessIssue('rollback', { node: r.nodes.find((n) => n.local) });
  const parts = r.nodes.map((n) => {
    const allowed =
      n.online && n.control !== false && n.updates && n.update_available && !n.track_unsupported;
    const reason = !n.online
      ? 'Нет связи. Проверьте подключение и повторите проверку.'
      : !n.control
        ? 'Только наблюдение. Разрешите управление при подключении агента.'
        : !n.updates
          ? 'Обновления запрещены. Проверьте согласие на обновление агента при подключении.'
          : n.track_unsupported
            ? n.track_reason || 'Обновите агент до 0.11.0 через установщик'
            : allowed
              ? (previewVersion(release.available) ? 'Предрелиз ' : 'Доступна ') + release.available
              : release.configured
                ? 'Текущая версия'
                : 'Локальная сборка';
    return html`<label class="list-row release-component"
      ><input
        type="checkbox"
        class="switch"
        name="target"
        data-change="update-target"
        value="${n.id}"
        ${allowed ? 'checked' : ''}
        ${!allowed || pending || (n.local && needsHub) ? 'disabled' : ''}
      />
      <div class="grow">
        <b>${n.name || n.snapshot?.host?.name || 'Arivo'}</b>
        <div class="subtle">${n.local ? name(n) : 'Агент'}</div>
      </div>
      <code
        >${n.version || '—'}${previewVersion(n.version) ? html`<small class="gold">Предрелиз</small>` : ''}</code
      ><span class="${allowed ? 'good' : 'muted'}">${reason}</span></label
    >`;
  });
  const available = r.nodes.some(
    (n) =>
      n.update_available && !n.track_unsupported && n.online && n.control !== false && n.updates,
  );
  const title = pending
    ? 'Идёт обновление'
    : !release.configured
      ? 'Локальная сборка'
      : !release.available
        ? 'Проверьте наличие обновлений'
        : available
          ? previewVersion(release.available)
            ? 'Доступен предрелиз'
            : 'Доступно обновление'
          : blocked
            ? 'Проверьте канал агентов'
            : release.current !== release.available
              ? 'Более новой версии нет'
              : 'Установлена последняя версия';
  const version = release.available || release.current;
  const result = html`<div class="release-layout">
      <div class="col">
        <section class="card pad col release-hero">
          <div class="row">
            <img alt="" src="/panel.svg" width="48" height="48" />
            <div class="grow">
              <small>Панель Arivo · ${labelFor(release.current)}</small>
              <div class="release-versions">
                <b>${release.current}</b
                >${needsHub ? html`<span aria-label="Новая версия">→</span><strong>${version}</strong>` : ''}
              </div>
            </div>
            <span
              class="release-state ${available || blocked ? 'gold' : release.configured ? 'good' : 'muted'}"
              >${title}</span
            >
          </div>
          ${r.nodes.some((n) => n.control && n.snapshot?.privileges?.review) ? html`<div class="row wrap"><small class="warn grow">После обновления проверьте разрешения на серверах. Новые возможности по умолчанию выключены.</small>${button('go', 'Посмотреть разрешения', { id: 'nodes', symbol: 'lock' })}</div>` : ''}
          ${tracks(release, pending)}
          <div class="spread wrap">
            <small
              >${release.checked ? 'Проверено ' + stamp(release.checked) : release.configured ? 'Ещё не проверяли' : 'Для обновления установите подписанный пакет'}</small
            >
            ${button('check-release', 'Проверить обновления', { symbol: 'rotate', disabled: !release.configured || pending })}
          </div>
          <div class="release-daily spread wrap">
            ${toggle('daily', 'Проверять раз в сутки', r.checks, 'update-checks')}
            <small data-checks-status role="status"></small>
            ${help('Ежедневная проверка не устанавливает обновления. Установка начнётся только после вашего подтверждения.', 'Проверка обновлений')}
          </div>
          ${release.last?.message ? html`<small class="break">${release.last.message}</small>` : ''}
          ${release.emergency_copy || release.legacy_emergency_copy ? html`<small class="warn break">После сбоя сохранена аварийная копия панели. Проверьте запуск, права и состояние копий приложений перед следующей установкой.</small>` : ''}
        </section>
        ${card(
          'Компоненты',
          html`<div>${parts}</div>
            ${
              available
                ? html`<div
                    class="spread wrap"
                    ${pending || !release.configured ? 'data-locked' : ''}
                  >
                    <div class="col release-order">
                      <b id="update-count"></b
                      ><small
                        >${r.nodes.length > 1 ? 'Сначала панель, затем агенты по одному' : 'Панель ненадолго перезапустится'}</small
                      >
                    </div>
                    ${button('plan-release', pending ? 'Устанавливаем ' + version + '…' : (previewVersion(version) ? 'Установить предрелиз ' : 'Обновить до ') + version, { kind: 'primary', symbol: 'cloud', disabled: pending || !release.configured })}
                  </div>`
                : ''
            }
            ${
              release.rollback
                ? html`<div class="actions">
                      ${button('rollback-panel', 'Вернуть ' + (release.rollback_version || 'предыдущую версию'), { id: release.rollback_version || '', symbol: 'events', disabled: pending || !!rollbackIssue })}
                    </div>
                    ${accessNote(rollbackIssue)}`
                : release.rollback_reason
                  ? html`<small>${release.rollback_reason}</small>`
                  : ''
            }`,
        )}
      </div>
      ${history(release)}
    </div>
    ${
      steps.length
        ? card(
            (completed ? 'Обновление завершено · ' : 'Обновление до ') +
              r.plan.version +
              (previewVersion(r.plan.version) ? ' · Предрелиз' : ''),
            html`<div>
                ${steps.map(
                  (s) =>
                    html`<div class="list-row">
                      <div class="grow">
                        <b>${s.name}</b>
                        <div class="subtle">${s.message}</div>
                      </div>
                      <span class="${s.state === 'done' ? 'good' : 'gold'}"
                        >${labels[s.state]}</span
                      >
                    </div>`,
                )}
              </div>
              ${retryBlocked ? html`<small>Проверьте канал и запустите обновление заново. Предыдущий план не продолжится автоматически.</small>` : failed ? html`<div class="actions end">${primary('retry-upgrade', 'Продолжить с этого узла', 'rotate')}</div>` : ''}`,
          )
        : ''
    }`;
  let timer;
  return {
    view: html`<div class="col">
      ${
        separate
          ? html`<div class="spread wrap">
              <h2 id="arivo-release-heading" tabindex="-1">Панель и агенты</h2>
              ${button('go', 'К обновлениям', { id: 'updates' })}
            </div>`
          : ''
      }${result}
    </div>`,
    mount() {
      selection();
      const entry = $('#arivo-release-heading');
      if (entry && state.id === 'panel' && !document.querySelector('dialog[open]')) {
        entry.focus({ preventScroll: true });
        entry.scrollIntoView({ block: 'center' });
      }
      if (pending) timer = setTimeout(backgroundRefresh, 5500);
    },
    dispose() {
      clearTimeout(timer);
    },
  };
}
onChange('update-checks', async (_, el) => {
  const status = el.closest('.release-daily').querySelector('[data-checks-status]');
  const enabled = el.checked;
  el.disabled = true;
  el.setAttribute('aria-busy', 'true');
  status.textContent = 'Сохраняем…';
  try {
    const saved = await panel('update-checks', { enabled });
    if (typeof saved !== 'boolean') throw Error('Проверьте настройку заново');
    el.checked = saved;
    el.defaultChecked = saved;
    status.textContent = saved ? 'Ежедневная проверка включена' : 'Ежедневная проверка выключена';
  } catch (error) {
    el.checked = el.defaultChecked;
    status.textContent = 'Нет подтверждения. Обновите страницу для сверки.';
    throw error;
  } finally {
    el.disabled = false;
    el.removeAttribute('aria-busy');
  }
});
on('check-release', async (_, el) => {
  const title = el.innerHTML;
  el.disabled = true;
  el.textContent = 'Проверяем…';
  try {
    await panel('check-release');
    if (el.isConnected) refresh();
  } finally {
    if (el.isConnected) {
      el.disabled = false;
      el.innerHTML = title;
    }
  }
});
on('plan-release', () => {
  const ids = selected();
  const names = data.nodes.filter((v) => ids.includes(v.id)).map(name);
  if (!ids.length) throw Error('Выберите узлы для обновления');
  const version = data.release.available;
  const track = data.release.track;
  const preview = previewVersion(version);
  confirmAction(
    preview ? 'Установить предрелиз ' + version + '?' : 'Обновить до ' + version + '?',
    html`${names.join(' → ')}.
    ${preview ? html`<strong class="gold">Предрелиз может работать нестабильно.</strong> ` : ''}После
    проверки подписи служба временно перезапустится. Проекты продолжат работать. При сбое очередь
    остановится.`,
    (preview ? 'Установить предрелиз ' : 'Установить ') + version,
    async () => {
      await panel('start-release', {
        ids,
        version,
        ...(track ? { track } : {}),
        ...(preview ? { accept_prerelease: true } : {}),
      });
      toast('Запущено обновление до ' + version);
      refresh();
    },
    'primary',
  );
});
on('retry-upgrade', () => {
  const plan = data.plan;
  const preview = previewVersion(plan.version);
  const step = plan.steps.findIndex((s) => ['failed', 'reverted', 'unknown'].includes(s.state));
  const item = plan.steps[step];
  if (!item || !plan.id || !Number.isSafeInteger(plan.generation))
    throw Error('Обновите страницу и заново проверьте очередь.');
  const confirmation = {
    plan_id: plan.id,
    generation: plan.generation,
    step,
    server: item.id,
    version: plan.version,
    track: plan.track || 'installed',
  };
  return confirmAction(
    (preview ? 'Продолжить установку предрелиза ' : 'Продолжить обновление до ') +
      plan.version +
      '?',
    html`Шаг ${step + 1} · ${item.name} · ${plan.version}. Успешно обновлённые серверы будут
    пропущены.`,
    'Продолжить',
    async () => {
      await panel('retry-release', {
        ...confirmation,
        ...(preview ? { accept_prerelease: true } : {}),
      });
      refresh();
    },
    'primary',
  );
});
on('rollback-panel', (version) =>
  confirmAction(
    version ? 'Вернуть Arivo ' + version + '?' : 'Вернуть предыдущую версию?',
    'Вернётся предыдущая совместимая сборка. Действующие настройки, права, отозванные ключи и расписания сохранятся. Панель перезапустится.',
    'Восстановить',
    async () => {
      await panel('rollback-panel', { expected: version || undefined });
      toast('Дождитесь перезапуска и войдите снова');
    },
  ),
);
