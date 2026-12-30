import {
  $,
  html,
  button,
  dialog,
  close,
  on,
  toast,
  confirmAction,
  help,
  facts,
} from './components.js';
import { state, call, mutate, go } from './client.js';
import { submitDeployment, submitTask } from './deployments.js';
import { reviewTemplate } from './template-update.js';
import { blocked, launchImpact, readProtection, requirePlan } from './launch-impact.js';

import { dockerState } from './docker-state.js';
const reviews = new WeakMap();
const short = (sha) => sha?.replace(/^sha256:/, '').slice(0, 12) || '—';
const stateLabel = (row) =>
  row.available
    ? 'Есть обновление'
    : {
        local: 'Локальный тег без изменений',
        fixed: 'Версия закреплена',
        registry: 'Установлена последняя версия',
        unknown: 'Не удалось проверить реестр',
      }[row.source] || 'Нет данных';
const revision = (current, latest) =>
  html`<div class="version-pair">
      <span>Установлено <code>${short(current)}</code></span>
      <span>Доступно <code>${short(latest)}</code></span>
    </div>
    ${
      [current, latest].some((id) => id?.length > 12)
        ? html`<details class="revision-detail">
            <summary>Полные идентификаторы</summary>
            <code class="break">${current || '—'}</code><br /><code class="break"
              >${latest || '—'}</code
            >
          </details>`
        : ''
    }`;
function versionDetails(result) {
  if (result.kind === 'git')
    return html`<b>Ветка ${result.branch}</b>
      ${revision(result.current, result.latest)}
      <span class="${result.available ? 'gold' : 'good'}"
        >${result.available ? 'В ветке есть новые изменения' : 'Инстанс уже на последнем коммите'}</span
      >`;
  return html`${result.items.map(
    (row) =>
      html`<section class="version-row">
        <div class="spread wrap">
          <b class="break">${row.name}</b>
          <small class="${row.available ? 'gold' : row.source === 'unknown' ? 'bad' : 'good'}"
            >${stateLabel(row)}</small
          >
        </div>
        <small class="break">${row.image}</small>
        ${row.source === 'unknown' ? html`<div class="row"><small>Этот образ не будет заменён.</small>${help('Проверьте доступ к реестру с сервера.', 'Проверка образа')}</div>` : revision(row.current, row.latest)}
      </section>`,
  )}`;
}

function settings(review, app, node, safety) {
  dialog(
    'Проверьте настройки запуска',
    html`<div class="col" id="version-review">
      <b class="break">${app.id}</b>
      <p>
        ${review.kind === 'settings' ? 'Изменилась конфигурация проекта.' : 'Не удалось подтвердить условия запуска.'}
        Быстрое обновление остановлено. Прежние настройки сохранены.
      </p>
      ${review.launch_plan ? launchImpact(review, app, safety) : facts(Object.entries(review.deployment_review || {}))}
      <small
        >Вернитесь в редактор для изменения настроек. Смена тома требует отдельной сверки и переноса
        данных.</small
      >
      <div class="actions end">
        ${button('close', 'Закрыть')}
        ${button('review-settings', 'Сравнить настройки', { kind: 'primary', symbol: 'settings' })}
      </div>
    </div>`,
  );
  reviews.set($('#version-review [data-action=review-settings]'), { node, id: app.id });
}
on('review-settings', (_, button) => {
  const review = reviews.get(button);
  if (!review || review.node !== state.node)
    throw Error('Сервер изменился. Откройте настройки заново.');
  close();
  go('edit-project', review.id);
});

async function check(id, external, project = false, trigger) {
  const subject = trigger?.closest('[data-container]')?.dataset;
  const expected = subject?.container ? { container: subject.container, phase: subject.phase } : {};
  const node = state.node;
  const title = project ? 'Обновления проекта Compose' : 'Проверка обновлений';
  dialog(
    title,
    html`<div id="checking-version" class="row"><i class="task-ring"></i>Сверяем версии…</div>`,
  );
  const marker = $('#checking-version');
  try {
    const app = external
      ? null
      : (await call('projects', {}, undefined, node)).find((p) => p.id === id);
    if (!marker.isConnected || !$('#modal').open || state.node !== node) return;
    if (!external && !app) throw Error('Инстанс не найден');
    if (app?.template && state.accessVersion >= 3 && app.template !== 'plainstats')
      return reviewTemplate(id);
    const result = external
      ? await mutate('service-control', { id, action: 'check', project, ...expected }, node)
      : await mutate('project-version', { id, review_targets: true }, node);
    const safety = app && result.launch_plan ? await readProtection(app, node) : null;
    if (!marker.isConnected || !$('#modal').open || state.node !== node) return;
    if (!external && result.available) requirePlan(result, id);
    if (!external && (result.kind === 'settings' || blocked(result)))
      return settings(result, app, node, safety);
    const label =
      result.kind === 'git'
        ? 'Обновить до ' + short(result.latest)
        : project
          ? 'Обновить весь проект'
          : 'Установить обновление';
    dialog(
      title,
      html`<div class="col" id="version-review">
        ${versionDetails(result)} ${launchImpact(result, app, safety)}
        ${result.available ? html`<small>${external ? 'Изменившиеся контейнеры будут пересозданы. Тома, порты и настройки сохранятся. Файлы вне томов могут быть потеряны.' : 'Обновится только ' + id + '. Остальные инстансы продолжат работать.'}</small>` : ''}
        <div class="actions end">
          ${button('close', result.available ? 'Отмена' : 'Закрыть')}
          ${result.available ? button('apply-version', label, { kind: 'primary', symbol: 'cloud' }) : ''}
        </div>
      </div>`,
    );
    const apply = $('#version-review [data-action=apply-version]');
    if (apply)
      reviews.set(apply, {
        node,
        id,
        app,
        project,
        check: result.check,
        expected,
        guard: result.launch_guard,
      });
  } catch (error) {
    if (marker.isConnected && $('#modal').open)
      dialog(
        title,
        html`<div class="col">
          <p class="bad">${error.message}</p>
          <div class="actions end">${button('close', 'Закрыть')}</div>
        </div>`,
      );
  }
}
on('update-git', async (id, el) => {
  const node = state.node;
  const p = (await call('projects')).find((v) => v.id === id);
  if (!el.isConnected || node !== state.node || !p?.repo) return;
  const version = await mutate('project-version', { id, review_targets: true }, node);
  const safety = version.launch_plan ? await readProtection(p, node) : null;
  if (!el.isConnected || node !== state.node || $('#modal').open) return;
  if (version.kind !== 'settings') requirePlan(version, id);
  if (version.kind === 'settings' || blocked(version)) return settings(version, p, node, safety);
  if (version.kind !== 'git' || !version.check || !version.latest)
    throw Error('Не удалось подтвердить коммит. Сверьте настройки запуска.');
  confirmAction(
    'Обновить ' + id + '?',
    html`<p>
        Arivo возьмёт коммит ${short(version.latest)} из ветки ${version.branch} и запустит его с
        сохранёнными переменными и адресами. Остальные инстансы не изменятся.
      </p>
      ${launchImpact(version, p, safety)}`,
    'Обновить из Git',
    async () => {
      if (node !== state.node) throw Error('Сервер изменился. Откройте инстанс заново.');
      close();
      await submitDeployment(
        { update_id: id, check: version.check, launch_guard: version.launch_guard },
        p,
        node,
      );
    },
    'primary',
  );
});
on('check-project', (id) => check(id, false));
on('check-container', (id, b) => check(id, true, false, b));
on('check-stack', (id, b) => check(id, true, true, b));
on('apply-version', async (_, b) => {
  const review = reviews.get(b);
  if (!review || review.node !== state.node)
    throw Error('Сервер изменился. Проверьте версии заново.');
  reviews.delete(b);
  const { id, app, project, check: token, node } = review;
  close();
  if (app) {
    await submitDeployment({ update_id: id, check: token, launch_guard: review.guard }, app, node);
  } else {
    const result = await submitTask(
      'service-control',
      { id, project, action: 'update', check: token, ...review.expected },
      { id, method: 'docker' },
      node,
    );
    if (node !== state.node) return;
    toast(
      result.retained?.length
        ? 'Образы обновлены. Сохранены резервные контейнеры для ' + result.retained.join(', ')
        : 'Обновлено контейнеров · ' + result.updated,
    );
  }
});

export const unknownService = (s) =>
  !s ||
  s.stale ||
  typeof s.running !== 'boolean' ||
  (s.kind === 'docker' ? !dockerState(s).action : ['unknown', 'not-loaded'].includes(s.state));
export function controlButtons(s, install = true, stack = true) {
  if (s.managed_by) return '';
  if ((s.manage || s.restart) && unknownService(s))
    return html`<small
        >${s.kind === 'docker' ? 'Доступна диагностика. Перед изменениями обновите данные Docker.' : 'Состояние службы неизвестно. Проверьте его перед запуском или перезапуском.'}</small
      >
      ${button('recheck-service', 'Обновить состояние', { id: s.id, symbol: 'rotate' })}`;
  if (!s.manage)
    return s.restart && (s.kind !== 'docker' || s.running)
      ? button('restart-service', 'Перезапустить', { id: s.id, symbol: 'rotate' })
      : '';
  return html`<div class="actions" data-container="${s.docker?.id || ''}" data-phase="${s.state}">
    ${button('service-power', s.running ? 'Остановить' : 'Запустить', { id: s.id, kind: s.running ? 'danger' : '', symbol: s.running ? 'pause' : 'play' })}
    ${s.running ? button('restart-service', 'Перезапустить', { id: s.id, symbol: 'rotate' }) : ''}
    ${s.kind === 'docker' && install ? button('check-container', 'Проверить обновления', { id: s.id, symbol: 'cloud' }) : ''}
    ${s.kind === 'docker' && s.stack && stack && install ? button('check-stack', 'Проверить проект Compose', { id: s.id, symbol: 'layers' }) : ''}
  </div>`;
}
