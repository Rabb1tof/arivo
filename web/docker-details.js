import { html, button, card, stamp, facts, on, toast, bytes } from './components.js';
import { state, go } from './client.js';
import { composeEntry } from './compose-link.js';
import {
  composeGroups,
  portText,
  portScope,
  mountConsumers,
  exitReason,
  accessMode,
} from './docker-state.js';

export function groupedList(inventory, visible, render, expanded, search, canLog) {
  const { groups, single } = composeGroups(state.node, inventory.items);
  const seen = new Set(visible.map((s) => s.id));
  const rendered = groups.map((g) => {
    const matched = g.items.filter((s) => seen.has(s.id));
    if (!matched.length) return '';
    const warnings = g.incomplete || inventory.limited || !inventory.sources?.docker?.complete;
    const instance = g.instances.size === 1 ? [...g.instances][0] : '';
    return html`<details
      class="dockerGroup"
      data-compose="${g.key}"
      ${search || expanded.has(g.key) ? 'open' : ''}
    >
      <summary class="break">
        <b>${g.name}</b> ·
        ${instance ? 'Инстанс Arivo' : g.instances.size ? 'Смешанный состав' : 'Внешний Compose'}
        <small
          >Сервисов · ${g.total} · контейнеров · ${g.items.length} · запущено · ${g.running}
          ${search ? ' · совпадений · ' + matched.length : ''}</small
        >
        <span class="${g.affected ? 'warn' : 'muted'}"
          >Требуют проверки · ${g.affected} из ${g.total}</span
        >
        ${warnings ? html`<small>Состав может быть неполным. Показаны доступные данные.</small>` : ''}
      </summary>
      <div class="col pad">
        ${composeEntry(g, inventory)}
        ${g.items.every(canLog) && inventory.log_history ? button('group-logs', 'Логи проекта', { id: matched[0].id, symbol: 'list' }) : ''}
        ${g.origins.size > 1 ? html`<small class="warn">Участники указывают разные источники Compose. Сверьте проект.</small>` : ''}
        ${instance && !inventory.limited ? button('project', 'Открыть инстанс', { id: instance, symbol: 'projects' }) : ''}
        ${[...g.roles.values()].map((r) => {
          const subset = r.items.filter((s) => seen.has(s.id));
          const label = r.name || 'Роль не определена';
          return html`<section class="dockerRole">
            <div class="spread wrap">
              <b class="break"
                >${label}${r.oneoff ? ' · разовая задача' : ''} · ${r.items.length}</b
              >
              ${r.items.every(canLog) && r.name ? button('role-logs', 'Логи сервиса', { id: r.items[0].id, title: 'Логи сервиса ' + label, disabled: !!inventory.unreachable }) : ''}
            </div>
            ${
              r.issues.length
                ? html`<small class="warn"
                      >Требуют проверки · ${r.issues.length} из ${r.items.length}</small
                    >
                    ${r.issues.map(
                      ({ s, causes }) =>
                        html`<div class="spread wrap break">
                          ${s.name} · ${causes.join(', ')}
                          ${canLog(s) ? button('row-logs', 'К журналу', { id: s.id, disabled: !!inventory.unreachable }) : ''}
                        </div>`,
                    )}`
                : ''
            }
            ${subset.length ? subset.map(render) : html`<small>Нет совпадений среди реплик</small>`}
          </section>`;
        })}
      </div>
    </details>`;
  });
  return html`${rendered}${single.filter((s) => seen.has(s.id)).map(render)}`;
}

export function portLinks(s, canInspect) {
  const ports = s.docker?.ports;
  if (!ports) return 'Нет данных';
  return ports.length
    ? html`<div class="col tight">
        ${ports.map(
          (p, index) =>
            html`<div class="break">
              <code>${portText(p)}</code>
              <small> · ${portScope(p)}</small>
              <div class="actions">
                ${button('copy-port', 'Скопировать', { id: portText(p) })}
                ${p.host && canInspect && !s.stale && ['tcp', 'udp'].includes(p.protocol) ? button('docker-port', 'К порту', { id: index }) : ''}
              </div>
            </div>`,
        )}
      </div>`
    : 'Нет привязок';
}

on('copy-port', async (text) => {
  if (!navigator.clipboard) throw Error('Выделите и скопируйте привязку рядом с кнопкой.');
  await navigator.clipboard.writeText(text);
  toast('Привязка скопирована');
});

export function completionBlock(s, canView, canEvents) {
  const d = s.docker;
  if (!d) return '';
  const end = d.completion;
  const at = Math.floor(Date.parse(end?.at) / 1000);
  const start = Math.floor(Date.parse(d.started) / 1000);
  return html`<div class="col tight">
    ${
      Number.isFinite(at) && s.state !== 'created'
        ? html`<b>Завершение · ${stamp(at)} · код ${end.code ?? 'неизвестен'}</b>
            <span>${exitReason(s)}</span>
            ${start > at ? html`<small>Следующий запуск · ${stamp(start)}</small>` : ''}
            <div class="actions">
              ${canView && d.driver !== 'none' ? button('exit-logs', 'Логи рядом', { id: at }) : html`<small>Журнал недоступен. Проверьте драйвер и права.</small>`}
              ${canEvents ? button('exit-events', 'События рядом', { id: at }) : ''}
              ${end.oom && s.monitor ? button('exit-memory', 'Память при завершении', { id: at }) : ''}
            </div>
            <small
              >Доступны только сохранённые строки этого ID. Записи до ротации или пересоздания могут
              отсутствовать.</small
            >`
        : s.state === 'created'
          ? html`<small>Ещё не запускался</small>`
          : ''
    }
    ${d.restarts != null ? html`<small>Перезапуски этого ID · ${d.restarts}</small>` : ''}
  </div>`;
}
on('exit-events', (at) => go('events', state.id, at));

export function storageBlock(s, inventory, canInspect, disks) {
  if (!s.docker) return '';
  const mounts = s.docker.mounts;
  const covered = new Set();
  const measured = new Map(
    disks?.items?.filter((d) => d.kind === 'volume' && d.used != null).map((d) => [d.key, d.used]),
  );
  const keys = new Set(mounts?.map((m) => m.key).filter((key) => measured.has(key)));
  const size = [...keys].reduce((sum, key) => sum + measured.get(key), 0);
  return card(
    'Данные контейнера',
    html`<div class="col">
      ${
        keys.size
          ? html`<small
              >Замер ${stamp(disks.checked)} · учтено томов · ${keys.size} · ${bytes(size)}</small
            >`
          : ''
      }
      ${
        Array.isArray(mounts)
          ? mounts.length
            ? mounts.map((m) => {
                const users = mountConsumers(inventory.items, s, m);
                const unique = m.key && !covered.has(m.key);
                if (m.key) covered.add(m.key);
                return html`<details class="dockerMount">
                  <summary class="break">
                    ${{ volume: 'Том', bind: 'Каталог или файл', tmpfs: 'В памяти' }[m.kind] || 'Другое подключение'}
                    · ${m.destination} ·
                    ${m.write == null ? 'режим неизвестен' : m.write ? 'запись' : 'только чтение'}
                  </summary>
                  ${facts([
                    [
                      'Источник',
                      m.source ||
                        (m.kind === 'tmpfs' ? 'Временно, до остановки' : 'Нет доступа к источнику'),
                    ],
                    ['В контейнере', m.destination],
                    ...(unique && measured.has(m.key)
                      ? [['Занято на томе', bytes(measured.get(m.key))]]
                      : []),
                    [
                      'Видимые потребители',
                      users.length
                        ? users
                            .map((u) => u.name + (u.state === 'exited' ? ' (завершён)' : ''))
                            .join(', ')
                        : 'Нет данных',
                    ],
                  ])}
                  ${m.kind === 'volume' && unique && canInspect && !s.stale ? button('docker-volume', 'Размер и история', { id: m.key, symbol: 'disk' }) : ''}
                </details>`;
              })
            : html`<small>Нет подключённых томов или каталогов</small>`
          : html`<small>Агент не передал данные о подключениях.</small>`
      }
      ${inventory.limited || s.stale ? html`<small class="warn">Список потребителей неполный. Проверьте доступ на сервере.</small>` : ''}
      <small
        >Данные вне томов и каталогов могут пропасть при замене. Проверенная копия именно этих
        подключений не подтверждена.</small
      >
    </div>`,
  );
}

export const modeLabels = { view: 'Просмотр', restart: 'Только перезапуск', manage: 'Управление' };
export function accessBlock(s, inventory, issue, rights, install) {
  if (s.managed_by) return html`<small>Сервис управляется в карточке инстанса.</small>`;
  const mode = accessMode(s);
  const blocked =
    s.stale || !inventory.docker_guard || !inventory.control || issue || s.manageable === false;
  const full = !blocked && mode === 'manage' && rights('service-control');
  const restart = !blocked && mode !== 'view' && (full || rights('service-restart'));
  const reason = s.stale
    ? 'Нужны свежие данные'
    : !inventory.docker_guard
      ? 'Обновите агент для проверки ID'
      : issue
        ? issue.title + ' · ' + issue.server
        : !inventory.control
          ? 'Исполнитель недоступен. Проверьте службу arivo-broker.socket'
          : s.manageable === false
            ? 'Защищённый объект'
            : full
              ? 'Доступные команды зависят от состояния контейнера'
              : restart
                ? 'Остановка, новая версия и изменение маршрута недоступны'
                : 'Для управления нужны права на узел и разрешение на этот ID';
  return html`<details>
    <summary>Ваш доступ · ${modeLabels[full ? 'manage' : restart ? 'restart' : 'view']}</summary>
    <p>
      ${reason}.
      ${issue ? html`${issue.step} ${issue.command ? html`<code class="break">${issue.command}</code>` : ''}` : ''}
      ${full && !install ? 'Для смены образа нет права установки.' : ''}
    </p>
    <small
      >Право на ID · ${modeLabels[mode]}. Запись истории не меняет права. Автоматический запуск
      требует отдельного правила и локального разрешения.</small
    >
  </details>`;
}
