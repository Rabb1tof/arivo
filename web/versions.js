import { $, html, button, dialog, close, on, toast, confirmAction, help } from './components.js';
import { state, call, mutate } from './client.js';
import { submitDeployment, submitTask } from './deployments.js';
import { reviewTemplate } from './template-update.js';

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
  </div>`;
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

async function check(id, external, project = false) {
  const node = state.node;
  const title = project ? 'Обновления проекта Compose' : 'Проверка обновлений';
  dialog(
    title,
    html`<div id="checking-version" class="row"><i class="task-ring"></i>Сверяем версии…</div>`,
  );
  const marker = $('#checking-version');
  try {
    const app = external ? null : (await call('projects')).find((p) => p.id === id);
    if (!external && !app) throw Error('Инстанс не найден');
    if (app?.template && state.accessVersion >= 3 && app.template !== 'plainstats')
      return reviewTemplate(id);
    const result = external
      ? await mutate('service-control', { id, action: 'check', project })
      : await mutate('project-version', { id });
    if (!marker.isConnected || !$('#modal').open || state.node !== node) return;
    const label =
      result.kind === 'git'
        ? 'Обновить до ' + short(result.latest)
        : project
          ? 'Обновить весь проект'
          : 'Установить обновление';
    dialog(
      title,
      html`<div class="col" id="version-review">
        ${versionDetails(result)}
        ${result.available ? html`<small>${external ? 'Изменившиеся контейнеры будут пересозданы. Тома, порты и настройки сохранятся. Файлы вне томов могут быть потеряны.' : 'Обновится только ' + id + '. Остальные инстансы продолжат работать.'}</small>` : ''}
        <div class="actions end">
          ${button('close', result.available ? 'Отмена' : 'Закрыть')}
          ${result.available ? button('apply-version', label, { kind: 'primary', symbol: 'cloud' }) : ''}
        </div>
      </div>`,
    );
    const apply = $('#version-review [data-action=apply-version]');
    if (apply) reviews.set(apply, { node, id, app, project, check: result.check });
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
on('check-project', (id) => check(id, false));
on('check-container', (id) => check(id, true));
on('check-stack', (id) => check(id, true, true));
on('apply-version', async (_, b) => {
  const review = reviews.get(b);
  if (!review || review.node !== state.node)
    throw Error('Сервер изменился. Проверьте версии заново.');
  reviews.delete(b);
  const { id, app, project, check: token, node } = review;
  close();
  if (app) {
    await submitDeployment({ update_id: id, check: token }, app, node);
  } else {
    const result = await submitTask(
      'service-control',
      { id, project, action: 'update', check: token },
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

export function controlButtons(s) {
  if (!s.manage || s.managed_by) return '';
  return html`${button('service-power', s.running ? 'Остановить' : 'Запустить', { id: s.id, kind: s.running ? 'danger' : '', symbol: s.running ? 'pause' : 'play' })}
  ${s.running ? button('restart-service', 'Перезапустить', { id: s.id, symbol: 'rotate' }) : ''}
  ${s.kind === 'docker' ? button('check-container', 'Проверить обновления', { id: s.id, symbol: 'cloud' }) : ''}
  ${s.kind === 'docker' && s.stack ? button('check-stack', 'Проверить проект Compose', { id: s.id, symbol: 'layers' }) : ''}`;
}
