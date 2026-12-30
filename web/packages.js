import { compareLabels, searchKey } from './format.js';
import {
  $,
  html,
  paint,
  stamp,
  form,
  button,
  on,
  onForm,
  onChange,
  field,
  select,
  card,
  facts,
  dialog,
  close,
  bytes,
  toggle,
  primary,
  toast,
  empty,
  confirmAction,
} from './components.js';
import {
  state,
  call,
  mutate,
  requestId,
  go,
  refresh,
  backgroundRefresh,
  signedIn,
} from './client.js';

import { accessNode, accessIssue, accessNote, accessHelp } from './server-access.js';

const active = new Map();
const failures = new Map();
const reboots = new Map();
let session = 0;
export function writeWarning(result, message = '') {
  return [
    message,
    result?.audit_failed === true ? 'Не удалось сохранить запись журнала.' : '',
    result?.status_failed === true ? 'Не удалось сохранить состояние операции.' : '',
  ]
    .filter(Boolean)
    .join(' ');
}
const stageNames = {
  'package-refresh': 'Загружаем списки из репозиториев и проверяем доступные версии…',
  'package-upgrade': 'Обновляем выбранные пакеты и проверяем результат…',
  'package-configure': 'Завершаем настройку и проверяем состояние dpkg…',
  'package-install': 'Устанавливаем компонент и проверяем версии…',
  'package-reload': 'Проверяем состояние сервера и читаем локальный список пакетов…',
};
function waiting(action) {
  return html`<div role="status" class="row os-busy">
    <i class="task-ring" aria-hidden="true"></i
    ><b>${stageNames[action] || 'Проверяем состояние пакетов…'}</b>
  </div>`;
}
function outcome(data) {
  const r = failures.get(state.node) || data.activity;
  if (r?.state === 'failed' || r?.state === 'unknown')
    return html`<p class="os-result warn" role="alert">
      ${r.state === 'failed' ? 'Не удалось завершить операцию' : 'Нет подтверждения результата'} ·
      ${r.message}${r.finished ? ' · ' + stamp(r.finished) : ''}
    </p>`;
  if (needsRepair(data)) return '';
  if (data.indexed === false)
    return html`<p class="os-result warn" role="alert">
      Нет индексов пакетов. Проверьте подключённые репозитории и обновите список.
    </p>`;
  if (r?.state === 'done' && r.action === 'package-refresh')
    return html`<p class="os-result" role="status">
      <b>Список обновлён</b> · ${stamp(r.finished)} ·
      ${data.updates.length ? 'Пакетов в списке · ' + data.updates.length : 'Доступных обновлений нет'}.
      Пакеты не устанавливались.
    </p>`;
  if (r?.state === 'unchanged')
    return html`<p class="os-result" role="status">
      Выбранные версии уже установлены · ${stamp(r.finished)}
    </p>`;
  if (r?.state === 'done')
    return html`<p class="os-result" role="status">
      ${r.action === 'package-configure' ? 'Настройка завершена и проверена' : 'Пакеты установлены и проверены'}
      · ${r.count} · ${stamp(r.finished)}
    </p>`;
  return '';
}
function pendingView(action, local) {
  let interval;
  return {
    view: card(
      'Системные пакеты · ' + target(),
      html`<div class="col">
        ${waiting(action)}
        <small
          >Страницу можно закрыть. При возвращении панель проверит состояние без повторного
          запуска.</small
        >
        <div>${button('go', 'К обновлениям', { id: 'updates' })}</div>
      </div>`,
    ),
    mount() {
      if (!local) interval = setTimeout(backgroundRefresh, 3500);
    },
    dispose() {
      clearTimeout(interval);
    },
  };
}
function inPackages(node) {
  return (
    node === state.node &&
    ((state.route === 'updates' && state.id === 'system') ||
      (state.route === 'components' && state.id === 'install'))
  );
}
const refused = (error) => error.apiError && !error.unknownOutcome && error.status < 500;
const awaitingOwner = 'Запрос отправлен владельцу на подтверждение.';

// Owner actions, inline installers, decisions and inbox rows share the
// executor's confirmation contract. Reboot identity is checked before use.
export function confirmation(action, result) {
  if (!result || typeof result !== 'object' || result.error) return '';
  if (action === 'server-reboot')
    return result.state === 'pending'
      ? 'Запрос перезагрузки принят. Связь с сервером может прерваться.'
      : '';
  if ('state' in result && result.state !== 'done') return '';
  if (action === 'package-cancel')
    return result.cancelled === true ? 'Окно обслуживания отменено.' : '';
  if (action === 'package-refresh')
    return Number.isSafeInteger(result.refreshed) && result.refreshed > 0 ? 'Список обновлён.' : '';
  if (!['package-install', 'package-upgrade', 'package-configure'].includes(action)) return '';
  const flags = ['scheduled', 'applied', 'unchanged'];
  if (
    flags.some((key) => key in result && typeof result[key] !== 'boolean') ||
    flags.filter((key) => result[key] === true).length !== 1
  )
    return '';
  if (result.scheduled) return action === 'package-upgrade' ? 'Окно обслуживания сохранено.' : '';
  if (action === 'package-configure') return 'Настройка завершена. Состояние dpkg проверено.';
  return result.unchanged ? 'Пакеты уже установлены.' : 'Пакеты установлены. Версии проверены.';
}

export async function confirmedMutation(node, action, request) {
  const id = requestId();
  const invalid = Error(
    'Нет подтверждения результата. Проверьте состояние сервера перед повтором.',
  );
  let reply;
  try {
    reply = await mutate(action, request, node, { requestId: id });
  } catch (error) {
    if (refused(error)) throw error;
    throw invalid;
  }
  if (!reply || typeof reply !== 'object' || reply.error) throw invalid;
  const delegated = 'operation_id' in reply;
  if (delegated) {
    if (reply.operation_id !== id || reply.operation !== 'node.' + action || reply.node !== node)
      throw invalid;
    if (reply.state === 'pending') return null;
    if (reply.state !== 'done') throw invalid;
  }
  const result = delegated ? reply.result : reply;
  if (!confirmation(action, result)) throw invalid;
  if (action === 'server-reboot') {
    // The delegate's receipt omits the private boot identifier. A direct
    // acknowledgement must always confirm the reviewed boot.
    if (!request.boot || ((!delegated || 'boot' in result) && result.boot !== request.boot))
      throw invalid;
  }
  return result;
}

async function runPackage(node, action, request) {
  if (active.has(node)) throw Error('На этом сервере уже выполняется операция.');
  failures.delete(node);
  const operation = { action };
  active.set(node, operation);
  close();
  if (inPackages(node)) refresh();
  try {
    const result = await confirmedMutation(node, action, request);
    if (active.get(node) !== operation) return null;
    if (!result) {
      if (node === state.node) toast(awaitingOwner);
      return null;
    }
    if (action === 'package-refresh' && node === state.node)
      toast('Список обновлён. ' + (writeWarning(result) || 'Проверяем предложения.'));
    return result;
  } catch (error) {
    if (active.get(node) !== operation) return null;
    const failed = refused(error);
    const message = failed
      ? error.message
      : 'Проверьте состояние пакетов и окно обслуживания перед повтором.';
    if (signedIn()) failures.set(node, { state: failed ? 'failed' : 'unknown', message });
    if (!inPackages(node)) toast(message);
    return null;
  } finally {
    if (active.get(node) === operation) {
      active.delete(node);
      if (inPackages(node)) backgroundRefresh();
    }
  }
}
window.addEventListener('session-ended', () => {
  session++;
  active.clear();
  failures.clear();
  reboots.clear();
});
import { nodeName } from './targets.js';

const labels = {
  restic: 'Резервные копии приложений',
  'docker.io': 'Docker из репозитория системы',
  'docker-ce': 'Docker Engine',
  'docker-compose-plugin': 'Docker Compose',
  'docker-compose-v2': 'Docker Compose',
  'docker-buildx-plugin': 'Сборка образов Docker',
  'docker-buildx': 'Сборка образов Docker',
  'docker-compose': 'Docker Compose',
  'openssh-client': 'Клиент OpenSSH для Git',
  'openssh-clients': 'Клиент OpenSSH для Git',
  smartmontools: 'Диагностика дисков SMART',
  fail2ban: 'Защита SSH от повторных попыток входа',
  'libpam-google-authenticator': 'Одноразовые коды для SSH на Debian и Ubuntu',
  python3: 'Запуск программ Python',
  'python3-venv': 'Виртуальное окружение Python',
  'python3-pip': 'Установка библиотек Python',
  nodejs: 'Запуск приложений Node.js',
  npm: 'Пакеты Node.js',
  'dotnet-sdk-8.0': 'Сборка приложений .NET 8',
  'dotnet-sdk-10.0': 'Сборка приложений .NET 10',
  podman: 'Контейнеры Podman',
  git: 'Репозитории Git',
  rsync: 'Синхронизация файлов',
  curl: 'HTTP-клиент',
  jq: 'Разбор JSON',
  nginx: 'Веб-сервер Nginx',
  htop: 'Монитор процессов',
  ncdu: 'Анализ места на диске',
  tmux: 'Сеансы терминала',
  unzip: 'Распаковка ZIP',
  tree: 'Дерево каталогов',
  logrotate: 'Ротация логов',
  sqlite: 'Консоль SQLite',
  sqlite3: 'Консоль SQLite',
  lsof: 'Открытые файлы',
  nano: 'Текстовый редактор',
  'ca-certificates': 'Системные сертификаты',
};
const plans = new WeakMap();
const owner = () => !state.member || state.access?.role === 'owner';
export const needsRepair = (data) =>
  !!(data.repair_needed || data.recovery?.count || data.recovery?.blocked?.length);
const packageState = {
  installed: 'Установлено',
  configure: 'Требуется настройка',
  triggers: 'Ожидает обработки',
  unchanged: 'Не обновлено',
  broken: 'Требуется ручная проверка',
};

function packageStatus(data) {
  if (!owner() || (!data.package_states?.length && !needsRepair(data))) return '';
  const pending = needsRepair(data);
  const blocked = data.recovery?.blocked || [];
  const states = data.package_states || [];
  const permissions = state.nodes.find((node) => node.id === state.node)?.snapshot?.privileges;
  const missing =
    permissions?.schema && Array.isArray(permissions.enabled)
      ? ['packages', 'dpkg-recovery'].filter((key) => !permissions.enabled.includes(key))
      : [];
  return card(
    'Состояние пакетов dpkg',
    html`<div class="col">
      ${pending ? html`<p role="alert" class="warn">Настройка пакетов не завершена. Новая установка приостановлена. Перезагрузка не завершит настройку.</p>` : ''}
      ${blocked.map((issue) => html`<p class="warn">${issue}</p>`)}
      ${
        pending && !blocked.length
          ? data.pending
            ? html`<p>Перед настройкой отмените запланированное окно.</p>`
            : missing.length
              ? permissions.schema < 4
                ? html`<p>Для завершения настройки обновите агент и исполнитель сервера.</p>`
                : html`<p>
                    Настройка отключена на сервере. Локальный администратор может разрешить её
                    командой
                    <code class="break">sudo arivo settings --enable ${missing.join(',')}</code>.
                  </p>`
              : button('configure-preview', 'Завершить настройку…', { kind: 'primary' })
          : ''
      }
      <details ${states.length <= 6 || pending ? 'open' : ''}>
        <summary>Проверено пакетов · ${states.length}</summary>
        ${states.map(
          (p) =>
            html`<div class="spread wrap grant-row">
              <span class="break"
                >${p.id} ·
                ${p.current || 'Нет установленной версии'}${p.version && p.version !== p.current ? ' · в плане ' + p.version : ''}</span
              >
              <b class="${p.state === 'installed' ? 'good' : 'warn'}"
                >${packageState[p.state] || 'Сверьте состояние'}</b
              >
            </div>`,
        )}
      </details>
    </div>`,
  );
}

on('configure-preview', () => review('configure', {}));
const target = () => nodeName(state.nodes.find((n) => n.id === state.node) || { id: state.node });
const kind = (p) =>
  [
    p.security ? 'Безопасность' : '',
    p.kernel ? 'Ядро' : '',
    p.held ? 'Удержан' : '',
    !p.trusted ? 'Источник не подтверждён' : '',
  ]
    .filter(Boolean)
    .join(' · ');
const versions = (p) => [p.current || 'Установка', p.version].filter(Boolean).join(' → ');
const name = (p) =>
  html`<div class="col">
    <b class="break">${p.name} · ${p.arch}</b>
    <small class="break">${versions(p)}</small>
    <small class="break">${p.source}</small>
    ${kind(p) ? html`<small class="${p.security || !p.trusted ? 'warn' : ''}">${kind(p)}</small>` : ''}
  </div>`;
function systemCard(system, pending, windowResult, refreshed) {
  const last = system.last;
  const reboot = system.restart;
  const notice = reboots.get(state.node);
  const sameBoot = notice && (!system.boot || system.boot === notice.boot);
  const denied = accessIssue('reboot', {
    busy: pending
      ? 'Дождитесь, пока завершится запланированное обновление пакетов. Отменить окно может администратор с правами на пакеты ОС.'
      : reboot?.state === 'pending' || sameBoot
        ? 'Дождитесь подтверждения запуска сервера. Проверьте состояние перед повторной командой.'
        : '',
  });
  const bootState = {
    pending: 'Ожидаем возвращения сервера',
    returned: 'Сервер вернулся после перезагрузки',
    unconfirmed: 'Возврат сервера не подтверждён',
  };
  return card(
    'Состояние сервера',
    html`<div class="col">
      ${facts([
        ['Текущее ядро', system.kernel],
        ['Состояние проверено', stamp(system.checked)],
        [
          'Списки репозиториев обновлены',
          refreshed ? stamp(refreshed) : 'Ещё не обновлялись через Arivo',
        ],
        [
          'Перезагрузка',
          system.reboot_required
            ? 'Требуется по данным системы'
            : last?.possible_reboot
              ? 'Проверьте необходимость по журналу ОС'
              : 'Нет указаний системы',
        ],
      ])}
      ${
        last?.packages?.length
          ? html`<details>
              <summary>Проверено пакетов · ${last.packages.length} · ${stamp(last.at)}</summary>
              <div class="col">
                ${last.packages.map((r) => html`<small class="break">${r.id} · ${r.version}</small>`)}
              </div>
              ${last.services?.length ? html`<p class="break">Проверьте службы · ${last.services.join(', ')}</p>` : ''}
            </details>`
          : ''
      }
      ${reboot ? html`<p role="status">${bootState[reboot.state]} · ${stamp(reboot.at)} · ядро до запроса ${reboot.kernel}</p>` : ''}
      ${sameBoot && notice.message ? html`<p role="alert" class="warn">${notice.message}</p>` : ''}
      ${
        pending
          ? html`<p>
                Запланировано пакетов · ${pending.packages.length}. Начало ${stamp(pending.start)},
                окончание окна ${stamp(pending.end)}.
              </p>
              <span class="row g6"
                >${button('package-cancel', 'Отменить окно', { id: pending.id, disabled: !!accessIssue('packages') })}${accessHelp(accessIssue('packages'), 'Отменить окно')}</span
              >`
          : ''
      }
      ${windowResult ? html`<small class="break">Последнее окно · ${stamp(windowResult.start)} · ${windowResult.message || 'Запуск зарегистрирован. Проверьте версии перед повторной попыткой.'}</small>` : ''}
      <div class="actions">
        ${button('package-reload', 'Проверить состояние', { symbol: 'rotate' })}
        ${button('reboot-review', 'Перезагрузить сервер…', { disabled: !!denied })}
      </div>
      ${accessNote(denied)}
    </div>`,
  );
}

function componentAction(data, p) {
  if (needsRepair(data)) return html`<span class="warn">Сверьте состояние dpkg</span>`;
  const next = (data.updates || []).find((change) => change.id === p.id);
  if (!p.current)
    return button('install-preview', 'Проверить', {
      id: p.name,
      title: 'Проверить установку ' + p.name,
      disabled: !p.trusted || p.held || !!data.pending,
    });
  if (!next) return html`<span class="good">Установлен</span>`;
  return button('component-upgrade', 'Обновить…', {
    id: next.id,
    title: 'Проверить обновление ' + p.name,
    disabled: !next.trusted || next.held || !!data.pending,
  });
}
on('component-upgrade', (id) => review('upgrade', { packages: [id] }));
function installOptions(data) {
  return card(
    'Установить компонент',
    html`<div class="col">
      <small
        >Доступны пакеты из настроенных источников. Перед установкой покажем версию, объём и
        связанные пакеты.</small
      >
      ${
        data.choices.length
          ? data.choices.map(
              (p) =>
                html`<div class="grant-row">
                  <div class="spread wrap">
                    <b>${labels[p.name] || p.name}</b>
                    ${componentAction(data, p)}
                  </div>
                  <small class="break"
                    >${p.name} ·
                    ${p.current && p.current !== p.version ? versions(p) : p.current || p.version} ·
                    ${p.source}</small
                  >
                  ${p.held ? html`<small class="warn">Версия удерживается на сервере.</small>` : ''}
                  ${p.trusted || p.current ? '' : html`<span class="warn">Не подтверждён источник</span>`}
                </div>`,
            )
          : empty('Нет предложений. Проверьте метаданные системного репозитория.')
      }
    </div>`,
  );
}

function upgradeList(data) {
  const updates = data.updates
    .slice()
    .sort((a, b) => Number(b.security) - Number(a.security) || compareLabels(a.name, b.name));
  if (needsRepair(data))
    return card(
      'Оставшиеся обновления',
      html`<div class="col">
        <small
          >Завершите настройку перед новым обновлением. В текущем списке · ${updates.length}</small
        >
        <div class="os-picks">
          ${updates.map((p) => html`<div class="grant-row">${name(p)}${p.current !== p.version ? html`<b class="warn">Не обновлено</b>` : ''}</div>`)}
        </div>
      </div>`,
    );
  return card(
    'Обновить установленные пакеты',
    updates.length
      ? form(
          'os-preview',
          html`
            <div class="actions">
              ${button('os-select', 'Исправления безопасности', { id: 'security' })}
              ${button('os-select', 'Все доступные', { id: 'all' })}
              ${button('os-select', 'Снять выбор', { id: 'clear' })}
            </div>
            <p>
              ${updates.length} в списке · ${updates.filter((p) => p.security).length} по
              безопасности · ${updates.filter((p) => p.held).length} удержано
            </p>
            ${field('q', 'Найти пакет', '', { type: 'search', placeholder: 'Имя пакета' })}
            <div class="os-picks">
              ${updates.map(
                (p) =>
                  html`<label class="list-row" data-package-name="${p.name}">
                    <input
                      type="checkbox"
                      name="packages"
                      value="${p.id}"
                      data-important="${p.security ? 'yes' : 'no'}"
                      ${p.held || !p.trusted ? 'disabled' : ''}
                    />
                    ${name(p)}
                  </label>`,
              )}
            </div>
            <span data-count role="status">Выбрано пакетов · 0</span>
            ${select(
              'when',
              'Когда начать',
              [
                ['now', 'После подтверждения'],
                ['later', 'В окно обслуживания'],
              ],
              'now',
              'os-window',
            )}
            <div data-window class="grid2" hidden>
              ${field('at', 'Начало по времени браузера', '', { type: 'datetime-local' })}
              ${select(
                'minutes',
                'Продолжительность окна',
                [
                  [30, '30 минут'],
                  [60, '1 час'],
                  [120, '2 часа'],
                  [240, '4 часа'],
                ],
                60,
              )}
            </div>
            <small
              >Arivo не начнёт установку за пределами окна. Уже начатое обновление завершается
              штатно. Перезагрузка всегда запрашивается отдельно.</small
            >
          `,
          data.pending ? '' : 'Проверить изменения',
        )
      : empty(
          data.indexed === false
            ? 'Список недоступен.'
            : data.activity?.state === 'failed' || failures.has(state.node)
              ? 'В сохранённом списке обновлений нет. Повторите проверку источников.'
              : data.refreshed
                ? 'Нет доступных обновлений по последнему списку.'
                : 'В локальном списке нет обновлений. Получите свежие данные кнопкой «Обновить список из репозиториев».',
        ),
  );
}

export async function systemPackages(signal, install = false) {
  const node = state.node;
  if (active.has(node)) return pendingView(active.get(node).action, true);
  const back = install ? 'components' : 'updates';
  const limit = accessIssue('packages');
  const actions = html`<div class="actions">
    ${button('go', install ? 'К компонентам' : 'К обновлениям', { id: back })}
    ${button('package-sync', 'Обновить список из репозиториев', { symbol: 'rotate', disabled: !!limit })}
    ${accessNote(limit)}
  </div>`;
  let data;
  try {
    data = await call('package-list', {}, signal);
  } catch (e) {
    if (signal.aborted) throw e;
    return {
      view: card(
        'Системные пакеты · ' + target(),
        html`<p role="alert">${e.message}</p>
          ${actions}`,
      ),
    };
  }
  if (data.busy) return pendingView(data.activity?.action, false);
  if (!data.available)
    return {
      view: card(
        'Системные пакеты',
        html`<p>${data.reason}</p>
          ${button('go', 'Вернуться', { id: back })}`,
      ),
    };
  return {
    view: html`<div class="col">
      <div class="spread wrap"><b>${target()} · ${data.manager.toUpperCase()}</b>${actions}</div>
      <div data-package-outcome>${outcome(data)}</div>
      ${packageStatus(data)}
      <div class="split setup">
        ${install ? installOptions(data) : upgradeList(data)}
        <div class="col">
          ${systemCard(data.system, data.pending, data.window_result, data.refreshed)}
          <small
            >Предложения основаны на локальном списке пакетов. Актуальность зависит от настроенных
            источников. Автоматического отката пакетов нет.</small
          >
        </div>
      </div>
    </div>`,
    mount() {
      const f = $('[data-form=os-preview]');
      if (f) {
        f.oninput = () => {
          const term = searchKey(f.elements.q.value.trim());
          for (const row of f.querySelectorAll('[data-package-name]'))
            row.hidden = !searchKey(row.dataset.packageName).includes(term);
          f.querySelector('[data-count]').textContent =
            'Выбрано пакетов · ' + f.querySelectorAll('input[name=packages]:checked').length;
        };
      }
    },
  };
}
on('package-reload', (_, b) => {
  failures.delete(state.node);
  if (!reboots.get(state.node)?.checking) reboots.delete(state.node);
  b.disabled = true;
  const status = $('[data-package-outcome]');
  paint(status, waiting('package-reload'));
  refresh();
});
on('os-updates', () => go('updates', 'system'));
on('os-install', () => go('components', 'install'));
on('package-sync', (_, b) => {
  const node = state.node;
  return confirmAction(
    'Обновить список пакетов?',
    'Сервер ' +
      target() +
      ' загрузит сведения из подключённых репозиториев. Пакеты останутся без изменений.',
    'Проверить источники',
    async () => {
      if (!b.isConnected || node !== state.node)
        throw Error('Сервер изменился. Откройте список заново.');
      await runPackage(node, 'package-refresh', {});
    },
    'primary',
  );
});
on('os-select', (kind, b) => {
  const candidates = b.form.querySelectorAll('[name=packages]:not(:disabled)');
  let count = 0;
  for (const p of candidates) {
    const select = kind === 'all' || (kind === 'security' && p.dataset.important === 'yes');
    if (select) count++;
    p.checked = select && count <= 256;
  }
  b.form.oninput();
  if (count > 256) toast('Выбраны первые 256 пакетов. Остальные можно обновить следующим шагом.');
});
onChange('os-window', (value, el) => {
  el.form.querySelector('[data-window]').hidden = value === 'now';
});
on('install-preview', (component) => review('install', { component }));
onForm('os-preview', async (d, f) => {
  const packages = new FormData(f).getAll('packages');
  if (!packages.length || packages.length > 256) throw Error('Выберите от 1 до 256 пакетов.');
  const request = { packages };
  if (d.when === 'later') {
    const start = Math.floor(Date.parse(d.at) / 1000);
    if (
      !Number.isFinite(start) ||
      start < Math.floor(Date.now() / 1000) + 60 ||
      start > Date.now() / 1000 + 7 * 86400
    )
      throw Error('Укажите начало от минуты до семи дней с текущего времени.');
    Object.assign(request, { start, end: start + Number(d.minutes) * 60 });
  }
  await review('upgrade', request);
});

const packageActions = new WeakMap();
on('os-back', (_, b) => packageActions.get(b)?.());
on('os-retry-index', (_, b) => packageActions.get(b)?.());
export async function review(mode, request, inline = null, warning = '') {
  const node = inline?.node || state.node;
  const configure = mode === 'configure';
  const permission = () =>
    accessIssue(configure ? 'dpkg-recovery' : 'packages', { node: accessNode(node) });
  const started = session,
    login = state.owner,
    member = state.member;
  const valid = () =>
    signedIn() &&
    session === started &&
    (inline ? inline.valid() : node === state.node) &&
    (!configure || (owner() && !inline && state.owner === login && state.member === member));
  if (!valid()) throw Error('Проверьте выбранный сервер и права владельца.');
  const status = warning ? html`<p class="warn" role="alert">${warning}</p>` : '';
  dialog(
    'Проверка пакетов',
    html`${status}
      <div id="os-wait" role="status">Менеджер пакетов проверяет версии и зависимости…</div>`,
  );
  const marker = $('#os-wait');
  const footer = (canApply, offerIndex = false) =>
    html`<div class="actions">
      ${inline?.back ? button('os-back', 'Назад') : button('close', canApply ? 'Отмена' : 'Закрыть')}
      ${offerIndex && inline?.back && mode === 'install' && !permission() ? button('os-retry-index', 'Обновить список из репозиториев', { symbol: 'rotate' }) : ''}
    </div>`;
  function actions(holder) {
    const back = holder.querySelector('[data-action=os-back]');
    const index = holder.querySelector('[data-action=os-retry-index]');
    if (back) packageActions.set(back, () => valid() && inline.back());
    if (index)
      packageActions.set(index, () =>
        confirmAction(
          'Обновить список пакетов?',
          nodeName(state.nodes.find((n) => n.id === node) || { id: node }) +
            ' получит свежий список из репозиториев. Пакеты не изменятся.',
          'Обновить список',
          async () => {
            if (!valid()) throw Error('Проверьте выбранный сервер заново.');
            dialog(
              'Проверка пакетов',
              html`<div id="os-index-progress">${waiting('package-refresh')}</div>`,
            );
            const progress = $('#os-index-progress');
            try {
              const answer = await confirmedMutation(node, 'package-refresh', {});
              if (!progress.closest('#modal[open]') || !valid()) return;
              if (!answer) {
                progress.textContent = awaitingOwner;
                return;
              }
              const notice = writeWarning(answer);
              return review(mode, request, inline, notice && 'Список обновлён. ' + notice);
            } catch (e) {
              if (!progress.closest('#modal[open]') || !valid()) return;
              paint(
                progress,
                html`<p role="alert">${e.message}</p>
                  ${footer(false, refused(e))}`,
              );
              actions(progress);
            }
          },
          'primary',
        ),
      );
  }
  const op = 'package-' + mode;
  let r;
  try {
    r = await call(op + '-plan', request, undefined, node);
  } catch (e) {
    if (marker.closest('#modal[open]') && valid()) {
      dialog(
        'Не удалось построить план',
        html`${status}
          <p role="alert">${e.message}</p>
          ${footer(false, true)}`,
      );
      actions($('#modal'));
    }
    return;
  }
  if (!marker.closest('#modal[open]')) return;
  if (!valid()) {
    marker.textContent = 'Изменился сервер или способ запуска. Проверьте компоненты заново.';
    return;
  }
  const later = !!request.start;
  const blockedBy = permission();
  const canApply = !blockedBy && r.changes.length > 0 && r.blocked.length === 0;
  const text = configure
    ? 'Завершить настройку'
    : later
      ? 'Запланировать'
      : mode === 'install'
        ? 'Установить'
        : 'Обновить';
  const groups = [
    [configure ? 'Настройка и триггеры' : 'Выбрано', false],
    ['Зависимости', true],
  ];
  dialog(
    'План · ' + nodeName(state.nodes.find((n) => n.id === node) || { id: node }),
    html`<div class="col">
      ${status} ${r.changes.length ? accessNote(blockedBy, { open: true, refresh: !inline }) : ''}
      ${r.blocked.map((s) => html`<p class="warn" role="alert">${s}</p>`)}
      ${mode === 'install' && request.component === 'fail2ban' ? html`<p class="gold" role="status">При установке Fail2ban используются правила пакета. Они могут указывать порт 22, даже если SSH принимает подключения на другом порту. После установки откройте «Доступ SSH → Защита SSH» и сверьте порты.</p>` : ''}
      ${configure && r.changes.length ? html`<p>dpkg выполнит сценарии уже распакованных пакетов и обработает ожидающие триггеры. Загрузки и обновления версий нет. Источник локальных файлов повторно не проверяется. Подтверждайте только известные изменения.</p>` : ''}
      ${!r.changes.length && !r.blocked.length ? html`<p>${configure ? 'Незавершённых изменений нет.' : 'Выбранная версия уже установлена. Изменений не требуется.'}</p>` : ''}
      ${groups.map(([label, dependency]) => {
        const list = r.changes.filter((c) => Boolean(c.dependency) === dependency);
        return list.length
          ? html`<details ${list.length < 6 ? 'open' : ''}>
              <summary>${label} · ${list.length}</summary>
              ${list.map(
                (p) =>
                  html`<div class="grant-row break">
                    ${
                      configure
                        ? html`<b>${p.id}</b> · ${p.version} · ${packageState[p.state]}
                            <small class="${p.matches_plan ? '' : 'warn'}"
                              >${p.matches_plan === true ? 'Версия совпадает с последним планом Arivo' : p.matches_plan === false ? 'Вне последнего плана Arivo' : 'Нет плана Arivo для сверки'}</small
                            >`
                        : name(p)
                    }
                  </div>`,
              )}
            </details>`
          : '';
      })}
      ${
        r.changes.length
          ? facts([
              ['Скачать', bytes(r.download)],
              ['Дополнительно на диске', bytes(r.space)],
              ['Затронутые службы', r.services.join(', ') || 'Прямых связей не найдено'],
              ['Окно запуска', stamp(r.start) + ' — ' + stamp(r.end)],
              ['Ядро сейчас', r.system.kernel],
            ])
          : ''
      }
      ${
        canApply
          ? form(
              'os-approve',
              html` <small
                  >При установке могут перезапуститься и зависимые службы. Не выключайте сервер во
                  время работы менеджера пакетов. Универсального отката нет.</small
                >
                ${configure ? toggle('impact', 'Проверил список и учитываю возможный перезапуск служб. Перезагрузку запрошу отдельно.', false) : r.possible_reboot ? toggle('impact', 'Учитываю, что может понадобиться перезагрузка. Запрошу её отдельно.', false) : ''}
                <span role="status"></span>`,
              text,
            )
          : ''
      }
      ${footer(canApply, !!r.blocked.length)}
    </div>`,
  );
  actions($('#modal'));
  if (canApply) plans.set($('[data-form=os-approve]'), { node, r, op, request, inline, valid });
}
onForm('os-approve', async (d, f) => {
  const scope = plans.get(f);
  if (!scope) throw Error('Откройте расчёт повторно.');
  const { node, r, op, request, inline, valid } = scope;
  if (!valid() || !f.isConnected)
    throw Error('Сервер или способ запуска изменился. Проверьте компоненты заново.');
  if (op === 'package-configure' && !d.impact)
    throw Error('Подтвердите проверку пакетов и возможный перезапуск служб.');
  if (r.possible_reboot && !d.impact) throw Error('Подтвердите, что учли возможную перезагрузку.');
  const payload = {
    ...request,
    start: r.start,
    end: r.end,
    plan: r.plan,
    transaction: r.transaction,
    confirm: true,
    impact: !!d.impact,
  };
  if (inline) return inline.apply(op, payload, valid);
  const reply = await runPackage(node, op, payload);
  if (!reply || !valid()) return;
  toast(writeWarning(reply, confirmation(op, reply)));
});
on('package-cancel', (id, source) => {
  const node = state.node;
  const started = session;
  const current = () => started === session && signedIn() && source.isConnected && inPackages(node);
  return confirmAction(
    'Отменить окно обслуживания?',
    'Ожидающие обновления на сервере ' + target() + ' не запустятся.',
    'Отменить обновление',
    async () => {
      if (!current()) throw Error('Сервер изменился. Проверьте окно заново.');
      try {
        const result = await confirmedMutation(node, 'package-cancel', { id, confirm: true });
        if (!current()) return;
        if (!result) toast(awaitingOwner);
        else if (writeWarning(result))
          toast(writeWarning(result, confirmation('package-cancel', result)));
      } catch (error) {
        if (!current()) return;
        if (refused(error)) throw error;
        toast('Отмена не подтверждена. Сверьте окно обслуживания перед повтором.');
      }
      backgroundRefresh();
    },
  );
});
function startupSummary(report) {
  if (!report?.items?.length || !report.items.some((row) => row.verdict))
    return html`<small class="warn"
      >Прогноз автозапуска недоступен. Проверьте службы и политику Docker.</small
    >`;
  const labels = {
    enabled: 'Автозапуск включён',
    manual: 'Автозапуск не подтверждён',
    conditional: 'Только при сбое · возврат не гарантирован',
    activation: 'По таймеру или запросу',
    unknown: 'Нужно проверить',
  };
  const states = {
    active: 'активна',
    running: 'запущен',
    exited: 'завершён',
    inactive: 'остановлена',
    failed: 'ошибка',
    paused: 'на паузе',
    restarting: 'перезапускается',
  };
  const items = report.items;
  const uncertain = items.filter((s) => s.verdict !== 'enabled');
  const incomplete =
    report.partial || !report.sources?.systemd?.complete || !report.sources?.docker?.complete;
  return html`<details class="boot-plan">
    <summary>
      Что вернётся в работу ·
      ${uncertain.length ? 'требуют проверки ' + uncertain.length : incomplete ? 'данные неполные' : 'явных исключений нет'}
    </summary>
    <div class="col">
      ${incomplete ? html`<small class="warn">Данные неполные. Проверьте недоступные источники вручную.</small>` : ''}
      <small
        >Панель, агент, выбранные службы и контейнеры. Автозапуск не гарантирует готовность
        приложения, сети или базы данных.</small
      >
      ${report.sources?.docker?.at ? html`<small>Состояние и политики Docker на ${stamp(report.sources.docker.at)}</small>` : ''}
      ${toggle('boot_filter', 'Только требующие проверки', true, 'boot-filter')}
      <div class="col tight boot-rows">
        ${items.map(
          (s) =>
            html`<div
              class="list-row wrap"
              data-startup="${s.verdict}"
              ${s.verdict === 'enabled' ? 'hidden' : ''}
            >
              <div class="grow break">
                <b>${s.name} · ${labels[s.verdict] || 'Нужно проверить'}</b>
                <small>Сейчас · ${states[s.current] || s.current || 'нет данных'}</small
                ><small>${s.mechanism}</small>
              </div>
              ${button('startup-service', 'Карточка', { id: JSON.stringify([s.id, s.container]) })}
            </div>`,
        )}
      </div>
    </div>
  </details>`;
}
onChange('boot-filter', (_, el) => {
  for (const r of el.form.querySelectorAll('[data-startup]'))
    r.hidden = el.checked && r.dataset.startup === 'enabled';
});
on('startup-service', (raw) => {
  const [id, hash] = JSON.parse(raw);
  close();
  go('workload', id, hash || '');
});
on('reboot-review', async (_, source) => {
  const node = state.node;
  const started = session;
  const current = () => started === session && signedIn() && source.isConnected && inPackages(node);
  let system;
  try {
    system = await call('system-boot');
  } catch (error) {
    if (current() && !$('#modal').open) throw error;
    return;
  }
  if (!current() || $('#modal').open) return;
  if (
    system.pending ||
    system.restart?.state === 'pending' ||
    reboots.get(node)?.boot === system.boot
  ) {
    refresh();
    return toast('Сначала проверьте состояние сервера и текущую операцию.');
  }
  const visibleNode = state.nodes.find((n) => n.id === node);
  const report =
    visibleNode?.snapshot?.discovery || state.snapshot?.discovery
      ? await call('services', { boot: true }, undefined, node).catch(() => null)
      : null;
  if (!current() || $('#modal').open) return;
  dialog(
    'Перезагрузить сервер?',
    form(
      'reboot-approve',
      html`
        <p>
          Остановятся все службы на сервере ${target()}. На время перезагрузки связь с ним
          прервётся.
        </p>
        <p>
          Откройте «Системные пакеты» после возвращения сервера, чтобы подтвердить новую загрузку и
          проверить ядро.
        </p>
        ${startupSummary(report)}
        ${field('host', 'Введите имя сервера · ' + system.hostname, '', { required: true, autocomplete: 'off' })}
        ${toggle('confirm', 'Согласовано время простоя', false)}
      `,
      'Запросить перезагрузку',
    ),
  );
  plans.set($('[data-form=reboot-approve]'), { node, system, current });
});
onForm('reboot-approve', async (d, f) => {
  const { node, system, current } = plans.get(f);
  if (!d.confirm || !current() || d.host !== system.hostname)
    throw Error('Сверьте имя сервера и подтвердите время простоя.');
  if (reboots.get(node)?.boot === system.boot) throw Error('Сначала проверьте состояние сервера.');
  const request = { boot: system.boot, checking: true };
  reboots.set(node, request);
  try {
    const reply = await confirmedMutation(node, 'server-reboot', {
      boot: system.boot,
      confirmation: d.host,
      confirm: true,
    });
    if (reboots.get(node) !== request) return;
    if (!reply) {
      reboots.delete(node);
      if (f.isConnected) close();
      if (current()) toast(awaitingOwner);
      return;
    }
    request.message = writeWarning(reply);
    if (current())
      toast('Перезагрузка запрошена. Связь прервётся примерно через 15 секунд. ' + request.message);
  } catch (error) {
    if (reboots.get(node) !== request) return;
    if (refused(error)) {
      reboots.delete(node);
      if (!current()) return;
      throw error;
    }
    // The reply may have been lost after systemd accepted the request.
    // Only read the original node. Never submit another reboot to reconcile.
    if (f.isConnected) close();
    request.message = 'Нет подтверждения перезагрузки. Проверьте состояние сервера перед повтором.';
    if (current()) toast(request.message);
    const observed = await call('system-boot', {}, undefined, node).catch(() => null);
    if (observed?.boot && observed.boot !== system.boot)
      request.message = 'Сервер уже вернулся после перезагрузки.';
    else if (observed?.restart?.state === 'pending' && observed.restart.boot === system.boot)
      request.message =
        'Сервер ожидает перезагрузку. Связь может прерваться. Не повторяйте команду.';
  }
  if (reboots.get(node) !== request) return;
  request.checking = false;
  if (f.isConnected) close();
  if (current()) backgroundRefresh();
});
