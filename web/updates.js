import {
  $,
  html,
  help,
  toggle,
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
import { versionCenter } from './software.js';

let data;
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
      <span class="tag">v${target}</span>
    </div>
    ${notes ? changeList(notes) : html`<small>Описания этой версии пока нет в канале обновлений.</small>`}
    ${
      rest.length
        ? html`<details>
            <summary>История версий · ${rest.length}</summary>
            ${rest.map(
              (item) =>
                html`<h3>Arivo ${item.version}</h3>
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
  const center = await versionCenter(signal);
  const r = (data = await panel('release', {}, signal)),
    release = r.release;
  const needsHub = r.nodes.some((n) => n.local && n.update_available);
  // An upgrade via the CLI can leave an older, completed UI plan on disk.
  const completed = r.plan?.steps.every((step) => step.state === 'done');
  const steps = completed && r.plan.version !== release.current ? [] : r.plan?.steps || [];
  const pending = ['waiting', 'applying'].includes(steps.find((s) => s.state !== 'done')?.state);
  const failed = steps.find((s) => ['failed', 'unknown', 'reverted'].includes(s.state));
  const parts = r.nodes.map((n) => {
    const allowed = n.online && n.control !== false && n.updates && n.update_available;
    const reason = !n.online
      ? 'Нет связи'
      : !n.control
        ? 'Только наблюдение'
        : !n.updates
          ? 'Обновления запрещены'
          : allowed
            ? 'Доступна ' + release.available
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
      <code>${n.version || '—'}</code
      ><span class="${allowed ? 'good' : 'muted'}">${reason}</span></label
    >`;
  });
  const available = r.nodes.some((n) => n.update_available);
  const title = pending
    ? 'Идёт обновление'
    : !release.configured
      ? 'Локальная сборка'
      : !release.available
        ? 'Проверьте наличие обновлений'
        : available
          ? 'Доступно обновление'
          : 'Установлена последняя версия';
  const version = release.available || release.current;
  const result = html`<div class="release-layout">
      <div class="col">
        <section class="card pad col release-hero">
          <div class="row">
            <img alt="" src="/panel.svg" width="48" height="48" />
            <div class="grow">
              <small>Панель Arivo</small>
              <div class="release-versions">
                <b>${release.current}</b
                >${needsHub ? html`<span aria-label="Новая версия">→</span><strong>${version}</strong>` : ''}
              </div>
            </div>
            <span
              class="release-state ${available ? 'gold' : release.configured ? 'good' : 'muted'}"
              >${title}</span
            >
          </div>
          <div class="spread wrap">
            <small
              >${release.checked ? 'Проверено ' + stamp(release.checked) : release.configured ? 'Ещё не проверяли' : 'Для обновления установите подписанный пакет'}</small
            >
            ${button('check-release', 'Проверить обновления', { symbol: 'rotate', disabled: !release.configured || pending })}
          </div>
          <div class="release-daily spread wrap">
            ${toggle('daily', 'Проверять раз в сутки', r.checks, 'update-checks')}
            ${help('Ежедневная проверка не устанавливает обновления. Установка начнётся только после вашего подтверждения.', 'Проверка обновлений')}
          </div>
          ${release.last?.message ? html`<small class="break">${release.last.message}</small>` : ''}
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
                    ${button('plan-release', pending ? 'Устанавливаем ' + version + '…' : 'Обновить до ' + version, { kind: 'primary', symbol: 'cloud', disabled: pending || !release.configured })}
                  </div>`
                : ''
            }
            ${release.rollback ? html`<div class="actions">${button('rollback-panel', 'Вернуть предыдущую версию', { symbol: 'events', disabled: pending })}</div>` : ''}`,
        )}
      </div>
      ${history(release)}
    </div>
    ${
      steps.length
        ? card(
            (completed ? 'Обновление завершено · ' : 'Обновление до ') + r.plan.version,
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
              ${failed ? html`<div class="actions end">${primary('retry-upgrade', 'Продолжить с этого узла', 'rotate')}</div>` : ''}`,
          )
        : ''
    }`;
  let timer;
  return {
    view: html`<div class="col">${center?.view}${result}</div>`,
    mount() {
      center?.mount();
      selection();
      if (pending) timer = setTimeout(backgroundRefresh, 5500);
    },
    dispose() {
      clearTimeout(timer);
    },
  };
}
onChange('update-checks', (_, el) => panel('update-checks', { enabled: el.checked }));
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
  confirmAction(
    'Обновить до ' + version + '?',
    names.join(' → ') +
      '. После проверки подписи служба временно перезапустится. Проекты продолжат работать. При сбое очередь остановится.',
    'Установить ' + version,
    async () => {
      await panel('start-release', { ids, version });
      toast('Запущено обновление до ' + version);
      refresh();
    },
    'primary',
  );
});
on('retry-upgrade', () =>
  confirmAction(
    'Продолжить обновление до ' + data.plan.version + '?',
    'Успешно обновлённые серверы будут пропущены.',
    'Продолжить',
    async () => {
      await panel('retry-release');
      refresh();
    },
    'primary',
  ),
);
on('rollback-panel', () =>
  confirmAction(
    'Вернуть предыдущую версию?',
    'Будет восстановлена и соответствующая копия настроек. Изменения после обновления могут быть потеряны.',
    'Восстановить',
    async () => {
      await panel('rollback-panel');
      toast('Дождитесь перезапуска и войдите снова');
    },
  ),
);
