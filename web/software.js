import { compareLabels, searchKey } from './format.js';
import {
  $,
  html,
  paint,
  field,
  select,
  on,
  onChange,
  onForm,
  button,
  iconButton,
  heading,
  card,
  empty,
  stamp,
  dialog,
  close,
  form,
  facts,
  toast,
} from './components.js';
import { state, call, panel, go, refresh } from './client.js';
import { nodeName } from './targets.js';
import { refreshBell } from './delegation.js';
import { systemPackages } from './packages.js';

const kind = {
  system: 'ОС и ядро',
  panel: 'Arivo',
  package: 'Пакеты ОС',
  runtime: 'Компоненты',
  service: 'Службы',
  container: 'Контейнеры',
  app: 'Приложения',
  image: 'Образы',
  template: 'Шаблоны',
  catalog: 'Каталог шаблонов',
};
const status = {
  unknown: 'Нет данных',
  unchanged: 'Без изменений',
  available: 'Есть обновление',
  review: 'Проверьте настройки запуска',
  'new-tag': 'Новый тег',
  major: 'Новая ветка',
  error: 'Ошибка проверки',
  observed: 'Установлено',
  pinned: 'Закреплено',
  local: 'Только локально',
};
const nameOf = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const compact = (v) =>
  v?.startsWith('sha256:')
    ? v.slice(0, 19) + '…'
    : /^[a-f0-9]{40,64}$/i.test(v)
      ? v.slice(0, 12) + '…'
      : v || '—';
const targetVersion = (row) =>
  row.offers?.find((o) => !o.snoozed)?.version || row.available || row.next_tag || row.major;
const ready = (row) =>
  !row.stale && (!!targetVersion(row) || row.status === 'review') && !row.snoozed;
let current;
on('project-versions', (id) => go('updates', 'project', id));
on('node-components', (node) => {
  if (node === state.node) go('components');
  else
    window.dispatchEvent(
      new CustomEvent('task-open', { detail: { node, route: 'components', id: '' } }),
    );
});
function results(rows, more, offset) {
  return html`<div class="component-grid">
      ${rows.map(
        (r, i) =>
          html`<button
            type="button"
            class="component-entry"
            data-action="component-detail"
            data-id="${offset + i}"
          >
            <span class="break"
              ><b>${r.name}</b
              ><small
                >${kind[r.kind] || r.kind} ·
                ${nameOf(r.node)}${r.project && r.project !== r.name ? ' · ' + r.project : ''}</small
              ></span
            >
            <code class="break"
              >${compact(r.version)}
              ${targetVersion(r) ? ' → ' + compact(targetVersion(r)) : ''}</code
            >
            <span class="${r.important ? 'warn' : ready(r) ? 'good' : 'soft'}"
              >${r.stale ? 'Нужна проверка' : r.snoozed ? 'Отложено' : r.important ? 'Важное обновление' : r.offers?.some((o) => o.snoozed) ? 'Есть обновление' : status[r.status] || '—'}</span
            >
          </button>`,
      )}
    </div>
    ${
      offset || more
        ? html`<div class="actions end">
            ${button('component-page', 'Назад', { id: -1, disabled: !offset })}
            ${button('component-page', 'Дальше', { id: 1, disabled: !more })}
          </div>`
        : ''
    }`;
}
function render(reset = true) {
  const area = $('#component-results'),
    filters = $('#component-filters');
  if (!area || !filters || !current) return;
  if (reset) current.page = 0;
  const data = Object.fromEntries(new FormData(filters));
  const q = searchKey((data.search || '').trim());
  const filtered = current.rows.filter(
    (row) =>
      (!data.node || row.node === data.node) &&
      (!data.kind || row.kind === data.kind) &&
      (!q || searchKey([row.name, row.source, row.project, row.service].join(' ')).includes(q)) &&
      (!data.filter ||
        {
          updates: ready(row),
          important: ready(row) && row.important,
          problems: row.stale || ['unknown', 'error', 'review'].includes(row.status),
          later: row.snoozed || row.offers?.some((o) => o.snoozed),
          managed: row.managed,
          other: !row.managed,
        }[data.filter]),
  );
  current.filtered = filtered;
  const size = current.versions ? 10 : 50;
  const offset = current.page * size;
  paint(
    area,
    html`<div class="spread wrap">
        <small>Найдено · ${filtered.length}</small>
        ${filtered.length ? html`<small>${offset + 1}–${Math.min(filtered.length, offset + size)}</small>` : ''}
      </div>
      ${
        filtered.length
          ? results(filtered.slice(offset, offset + size), offset + size < filtered.length, offset)
          : empty(
              current.rows.length
                ? 'По выбранным условиям ничего нет. Измените фильтр.'
                : 'Снимка ещё нет. Запустите проверку, чтобы получить версии с сервера.',
            )
      }`,
  );
}
function listView(servers, versions) {
  const rows = servers.flatMap((v) =>
    v.rows.map((r) => ({ ...r, node: v.node, checked: r.checked ?? v.checked })),
  );
  rows.sort(
    (a, b) =>
      Number(ready(b)) - Number(ready(a)) ||
      Number(b.important) - Number(a.important) ||
      compareLabels(a.name, b.name),
  );
  const filtered = state.route === 'updates' && state.id === 'project' ? state.tab : '';
  const actions = versions
    ? html`${button('software-check', 'Проверить версии', { kind: 'primary', id: 'updates', symbol: 'rotate' })}${button('job-open', 'По расписанию', { id: 'updates' })}${button('arivo-versions', 'Обновить Arivo')}`
    : html`${button('software-check', 'Обновить список', { kind: 'primary', id: 'inventory', symbol: 'rotate' })}${button('job-open', 'По расписанию', { id: 'inventory' })}${state.accessVersion >= 4 ? button('os-install', 'Установить', { symbol: 'plus' }) : ''}`;
  const pending = rows.filter(ready);
  const fields = html`<form
    id="component-filters"
    class="component-filters"
    data-form="component-search"
  >
    ${field('search', 'Поиск', filtered, { type: 'search', placeholder: 'Имя, проект или источник' })}
    ${servers.length > 1 ? select('node', 'Сервер', [['', 'Все серверы'], ...servers.map((s) => [s.node, nameOf(s.node)])], filtered ? state.node : '') : ''}
    ${select('kind', 'Тип', [['', 'Все типы'], ...Object.entries(kind)], '')}
    ${select(
      'filter',
      versions ? 'Статус' : 'Управление',
      versions
        ? [
            ['', 'Все результаты'],
            ['updates', 'Обновления'],
            ['important', 'Важные'],
            ...(state.accessVersion >= 5 ? [['security', 'Безопасность']] : []),
            ['problems', 'Нужна проверка'],
            ['later', 'Отложенные'],
          ]
        : [
            ['', 'Все'],
            ['managed', 'Под управлением Arivo'],
            ['other', 'Сторонние и системные'],
          ],
      versions && pending.length && !filtered ? 'updates' : '',
    )}
  </form>`;
  const view = card(
    versions ? 'Центр обновлений' : 'Компоненты сервера',
    html`<div class="col">
      ${versions ? '' : html`<div class="actions">${button('go', 'К службам и контейнерам', { id: 'services' })}${button('go', 'Обновления', { id: 'updates' })}</div>`}
      <div class="spread wrap">
        <small
          >${versions ? 'Доступно · ' + pending.length + ' · важных ' + pending.filter((r) => r.important).length : 'Обнаружено · ' + rows.length}</small
        >
        <div class="actions">${actions}</div>
      </div>
      ${
        versions && state.accessVersion >= 4
          ? html`<div class="actions">
              ${button('os-target', 'Системные пакеты', { symbol: 'layers' })}
              ${button('wave-open', 'Выбрать приложения', { symbol: 'projects' })}
              ${state.accessVersion >= 5 ? button('insights-open', 'Безопасность', { symbol: 'security' }) : ''}
            </div>`
          : ''
      }
      <div class="col">
        ${servers.map(
          (s) =>
            html`<div>
              <small class="break"
                >${nameOf(s.node)} ·
                ${s.online ? '' : 'Нет связи · '}${s.checked ? stamp(s.checked) : 'Нет снимка'}${s.reboot ? ' · нужна перезагрузка' : ''}</small
              >
              ${versions && s.apps_checked !== undefined ? html`<small>Приложения · ${s.apps_checked ? stamp(s.apps_checked) : 'ещё не проверялись'}</small>` : ''}
              ${s.metadata ? html`<small>Метаданные пакетов · ${stamp(s.metadata)}</small>` : ''}
              ${s.warnings?.map((w) => html`<small class="warn break">${w}</small>`)}
            </div>`,
        )}
      </div>
      <small
        >${versions ? 'Проверка ничего не устанавливает. Пакеты сравниваются с метаданными сервера. Для образов отдельно показаны изменения тега и новые версии.' : 'Версии без надёжного источника отмечены отдельно. Откройте службу, чтобы указать источник проверки.'}</small
      >
      <div id="component-progress" role="status" hidden></div>
      ${fields}
      <div id="component-results" class="col"></div>
    </div>`,
  );
  return {
    view,
    mount() {
      current = { servers, rows, versions, page: 0 };
      $('#component-filters').oninput = () => {
        const f = $('#component-filters').elements;
        if (f.filter.value !== 'security') return render();
        const selected = f.node?.value || state.node;
        if (selected === state.node) go('updates', 'security');
        else
          window.dispatchEvent(
            new CustomEvent('task-open', {
              detail: { node: selected, route: 'updates', id: 'security' },
            }),
          );
      };
      render();
    },
  };
}
on('os-target', () => {
  const selected = $('#component-filters')?.elements.node?.value || state.node;
  if (selected === state.node) go('updates', 'system');
  else
    window.dispatchEvent(
      new CustomEvent('task-open', { detail: { node: selected, route: 'updates', id: 'system' } }),
    );
});
export async function software(signal) {
  if (state.accessVersion >= 4 && state.id === 'install') return systemPackages(signal, true);
  const snapshot = await panel('software', { node: state.node }, signal);
  return listView([snapshot], false);
}
export async function versionCenter(signal) {
  if (state.accessVersion < 2) return null;
  const data = await panel('update-center', {}, signal);
  return listView(data.servers, true);
}
onForm('component-search', () => render());
on('arivo-versions', () => go('updates', 'panel'));
on('component-page', (n) => {
  current.page += Number(n);
  render(false);
  $('#component-results').scrollIntoView({ block: 'start' });
});
on('software-check', async (kind, b) => {
  const progress = $('#component-progress');
  const filter = $('#component-filters').elements.node?.value;
  const nodes = current.servers.filter((n) => !filter || filter === n.node);
  const messages = [];
  progress.hidden = false;
  b.disabled = true;
  try {
    for (const node of nodes) {
      progress.textContent = 'Проверяем · ' + nameOf(node.node);
      try {
        const result = await panel(kind === 'inventory' ? 'scan-software' : 'scan-updates', {
          node: node.node,
        });
        messages.push(nameOf(node.node) + ' · проверено ' + result.count);
      } catch (e) {
        messages.push(nameOf(node.node) + ' · ' + e.message);
      }
    }
    if (!b.isConnected) return;
    const updated = current.versions
      ? (await panel('update-center')).servers
      : [await panel('software', { node: state.node })];
    if (!b.isConnected) return;
    const area = b.closest('.card');
    const next = listView(updated, current.versions);
    const parent = area.parentNode;
    const tmp = document.createElement('div');
    paint(tmp, next.view);
    parent.replaceChild(tmp.firstElementChild, area);
    next.mount();
    $('#component-progress').hidden = false;
    $('#component-progress').textContent = messages.join(' / ');
    refreshBell();
  } finally {
    b.disabled = false;
  }
});

const viewed = new WeakMap();
function originalRow(el) {
  const saved = viewed.get(el.closest('[data-component-view]'));
  const row = saved?.row;
  const match = row && current.rows.find((r) => r.node === row.node && r.key === row.key);
  if (
    !match ||
    saved.node !== state.node ||
    saved.owner !== state.owner ||
    saved.route !== location.hash ||
    ['version', 'source', 'link', 'project', 'service', 'deployment', 'kind'].some(
      (k) => match[k] !== row[k],
    )
  )
    throw Error('Данные компонента изменились. Откройте карточку заново.');
  return { row, match };
}
on('component-detail', (id) => {
  const row = current.filtered[Number(id)];
  const destination = row.project
    ? 'project'
    : row.kind === 'catalog'
      ? 'templates'
      : row.kind === 'panel'
        ? 'updates'
        : row.service
          ? 'services'
          : '';
  dialog(
    row.name,
    html`<div class="col" data-component-view>
      ${facts([
        ['Сервер', nameOf(row.node)],
        ['Тип', kind[row.kind]],
        ...(row.kind === 'panel' &&
        (/^\d+\.\d+\.\d+-/.test(row.available) || /^\d+\.\d+\.\d+-/.test(row.version))
          ? [['Тип выпуска', 'Предрелиз']]
          : []),
        ['Установлено', row.version || 'Не определено'],
        ...(!current.versions || !row.offers?.length
          ? [['Доступно', targetVersion(row) || 'Нет подтверждённых данных']]
          : []),
        ['Источник', row.source],
        ['Архитектура', row.arch],
        ['Последняя проверка', row.checked ? stamp(row.checked) : 'Ещё не проверяли'],
        ['Управление', row.managed ? 'Arivo' : 'Система или другое ПО'],
        ...(row.service ? [['Служба', row.service]] : []),
        ...(row.project ? [['Инстанс', row.project]] : []),
      ])}
      <small
        >${row.detail || status[row.status]}${row.restart ? ' · возможен перезапуск' : ''}</small
      >
      ${row.kind === 'package' ? html`<small>Команды пакетного менеджера автоматически не запускаются.</small>` : ''}
      ${
        row.kind === 'service' && !current.versions
          ? form(
              'version-source',
              select(
                'source',
                'Источник версии',
                [
                  ['', 'Не назначен'],
                  ...current.rows
                    .filter((c) => ['package', 'image', 'runtime', 'app'].includes(c.kind))
                    .map((c) => [c.key, c.name + ' · ' + (c.version || '—')]),
                ],
                row.link,
              ),
              'Сохранить источник',
              id,
            )
          : ''
      }
      <div class="actions">
        ${destination ? button('component-open', row.project ? 'Открыть инстанс' : row.kind === 'catalog' ? 'К шаблонам' : row.kind === 'panel' ? 'Версия Arivo' : 'Открыть сервисы', { id }) : ''}
      </div>
      ${row.stale ? html`<small class="warn">Данные устарели или проверка ещё не проводилась. Нажмите «Проверить версии».</small>` : ''}
      ${
        current.versions
          ? row.offers?.map((offer, index) => {
              const ref = { id: index };
              return html`<div class="col">
                <b class="break">${offer.label} · ${offer.version}</b>
                <div class="actions">
                  ${
                    offer.snoozed
                      ? button('version-resume', 'Вернуть уведомления', ref)
                      : html`${button('version-day', 'Напомнить завтра', ref)}${button('version-skip', 'Пропустить ' + compact(offer.version), ref)}`
                  }
                </div>
              </div>`;
            })
          : ''
      }
    </div>`,
  );
  viewed.set($('#modal [data-component-view]'), {
    row,
    node: state.node,
    owner: state.owner,
    route: location.hash,
  });
});
onForm('version-source', async ({ source }, form) => {
  const { row } = originalRow(form);
  await panel('version-source', { node: row.node, key: row.key, source });
  if (!form.isConnected) return;
  close();
  refresh();
});
on('component-open', (_, button) => {
  const { row } = originalRow(button);
  close();
  const route = row.project
    ? 'project'
    : row.kind === 'catalog'
      ? 'templates'
      : row.kind === 'panel'
        ? 'updates'
        : 'services';
  if (row.kind === 'panel') return go('updates', 'panel');
  if (row.node === state.node) go(route, row.project);
  else
    window.dispatchEvent(
      new CustomEvent('task-open', { detail: { node: row.node, route, id: row.project } }),
    );
});
for (const action of ['day', 'skip', 'resume'])
  on('version-' + action, async (id, button) => {
    const { row, match } = originalRow(button);
    const offer = row.offers[Number(id)];
    if (
      !match.offers?.some(
        (o) => o.kind === offer.kind && o.version === offer.version && o.snoozed === offer.snoozed,
      )
    )
      throw Error('Предложение изменилось. Проверьте версию в списке заново.');
    await panel('version-reminder', {
      node: row.node,
      key: row.key,
      offer: offer.kind,
      version: offer.version,
      action,
    });
    if (!button.isConnected) return;
    close();
    toast(
      action === 'resume'
        ? 'Уведомления включены'
        : action === 'skip'
          ? 'Версия пропущена'
          : 'Напомним при проверке через сутки',
    );
    refresh();
  });
