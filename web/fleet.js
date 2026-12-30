import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  on,
  onForm,
  onChange,
  button,
  icon,
  iconButton,
  primary,
  heading,
  card,
  badge,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  bytes,
  number,
  stamp,
  status,
  facts,
  help,
} from './components.js';
import { state, panel, call, refresh, go, rememberNode } from './client.js';
import { serverActions } from './server-nav.js';
import {
  connectionInfo,
  connectionsView,
  observeConnection,
  loadConnection,
} from './agent-connection.js';

import { totals, nodeName } from './targets.js';
import { profiles, hasWorkflows } from './profiles.js';
import { serverAccess } from './server-access.js';

function infrastructure(list) {
  if (list.length === 1) return html`<div class="server-grid single">${nodeCard(list[0])}</div>`;
  const t = totals(list);
  const rate = (n) => (n == null ? '—' : number(n / 125000, 2) + ' Мбит/с');
  const stat = (label, symbol, value, note) =>
    html`<div class="fleet-value">
      <span>${icon(symbol, 17)}${label}</span><b>${value}</b><small>${note}</small>
    </div>`;
  return html`<div class="card pad col fleet-summary">
      <div class="spread wrap">
        <h2>Вся инфраструктура</h2>
        <small
          >Свежие данные · ${t.online} из ${list.length}
          ${help('По серверам с измерениями за последнюю минуту. Загрузка CPU учитывает число ядер. Память, диски и скорости сети суммируются.')}
        </small>
      </div>
      <div class="fleet-values">
        ${stat('Процессор', 'cpu', t.cpu == null ? '—' : number(t.cpu) + '%', t.cores ? t.cores + ' vCPU' : 'Нет данных')}
        ${stat('ОЗУ', 'ram', bytes(t.ram), t.total ? 'из ' + bytes(t.total) : 'Нет данных')}
        ${stat('Диск', 'disk', bytes(t.disk), t.capacity ? 'из ' + bytes(t.capacity) : 'Нет данных')}
        ${stat('Сеть', 'net', '↓ ' + rate(t.rx), '↑ ' + rate(t.tx))}
      </div>
    </div>
    <div class="server-grid">${list.map(nodeCard)}</div>`;
}

function discovered(n) {
  const summary = n.snapshot?.discovery;
  if (!n.online)
    return html`<small
        >${n.last_seen ? 'Последний обмен · ' + stamp(n.last_seen) : 'Время последнего обмена неизвестно'}</small
      >${button('retry', 'Проверить подключение', { symbol: 'rotate' })}`;
  if (!summary?.sources)
    return html`<small
      >Сведения о службах ещё не поступили. На старом агенте откройте «Сервисы».</small
    >`;
  const { docker, systemd } = summary.sources;
  const note = (source) =>
    source?.available
      ? source.complete
        ? ''
        : ' · неполные данные'
      : source?.at
        ? ' · данные на ' + stamp(source.at)
        : ' · нет данных';
  return html`<div class="col tight server-discovery">
    <b>Обнаружено на сервере</b>
    ${
      docker?.available
        ? html`<div class="actions">
              ${button('found-all', 'Показать контейнеры · ' + summary.containers, { id: n.id })}
              ${button('found-compose', 'Compose · ' + summary.groups, { id: n.id })}
              ${button('found-containers', 'Отдельные · ' + summary.standalone, { id: n.id })}
            </div>
            ${note(docker) ? html`<small>Список Docker${note(docker)}</small>` : ''}
            ${summary.ungrouped ? html`<small>Движок не определён для ${summary.ungrouped} контейнеров с метками Compose. Откройте весь список.</small>` : ''}
            ${
              summary.ports?.length
                ? html`<details>
                    <summary>Публикации Docker</summary>
                    ${summary.ports.map((p) => html`<small class="break">${p.host}/${p.protocol} · ${p.name}</small>`)}
                  </details>`
                : ''
            }`
        : html`<small
            >Docker недоступен${note(docker)}. Проверьте наличие движка и доступ агента.</small
          >`
    }
    ${systemd?.available ? button('found-units', 'Службы Linux · ' + summary.systemd + note(systemd), { id: n.id }) : html`<small>Службы Linux${note(systemd)}. Проверьте доступ к systemd.</small>`}
    ${n.control === false ? html`<small>Наблюдение · изменения на узле запрещены</small>` : ''}
  </div>`;
}
for (const [action, id, tab] of [
  ['found-all', 'docker', 'flat'],
  ['found-compose', 'docker', 'groups'],
  ['found-containers', 'docker', 'standalone'],
  ['found-units', 'systemd', 'discovery'],
]) {
  on(action, (node) => {
    if (!state.nodes.find((n) => n.id === node)?.online) throw Error('Агент не подключён.');
    if (state.node === node) go('services', id, tab);
    else
      window.dispatchEvent(
        new CustomEvent('task-open', { detail: { node, route: 'services', id, tab } }),
      );
  });
}
function nodeCard(n) {
  const s = n.snapshot;
  const active = state.node === n.id;
  const observer = !n.control || s?.privileges?.enabled?.length === 0;
  return html`<section
    class="card pad col server-card ${active ? 'is-current' : ''}"
    data-server="${n.id}"
  >
    <div class="spread wrap">
      <div class="row">
        ${badge('server', n.local ? 'green' : 'blue')}
        <div class="grow">
          <h2 class="break">${nodeName(n)}</h2>
          <small
            >${n.local ? 'Панель · ' : ''}${observer ? 'Только наблюдение' : 'Управление'} ·
            ${n.version || 'Версия неизвестна'}${active ? ' · Выбран' : ''}</small
          >
        </div>
      </div>
      ${status(n.online, 'В сети', 'Нет связи')}
    </div>
    <div class="server-content">
      <div class="server-info col">
        ${
          s?.ts
            ? html`<div>
                ${facts([
                  [
                    'Процессор',
                    s.cpu == null ? '—' : number(s.cpu) + '% · ' + s.host.cores + ' vCPU',
                  ],
                  ['ОЗУ', bytes(s.ram) + ' из ' + bytes(s.host.total)],
                  ['Диск', s.host?.capacity ? bytes(s.free) + ' свободно' : 'Нет данных'],
                  [n.online ? 'Обновлено' : 'Последние данные', stamp(s.ts)],
                ])}
              </div>`
            : empty('Нет актуальных данных агента.')
        }
        ${discovered(n)} ${serverAccess(n)}
      </div>
      <div class="col">
        ${
          !n.online
            ? html`<small class="warn"
                >Нет связи с агентом. Действия станут доступны после подключения.</small
              >`
            : !n.control
              ? html`<small
                  >Команды на этом сервере отключены. Для управления нужно разрешение при
                  подключении агента.</small
                >`
              : observer
                ? html`<small>Доступен просмотр. Изменения отключены в разрешениях сервера.</small>`
                : ''
        }
        ${serverActions(n)}
      </div>
    </div>
    <div class="server-options actions">
      ${button('switch-node', active ? 'Открыть обзор' : 'Выбрать сервер', { id: n.id, symbol: 'overview', kind: active ? 'primary' : '', disabled: !n.online })}
      ${hasWorkflows() && n.control && n.online ? button('profile-open', 'Применить профиль', { id: n.id }) : ''}
      ${!n.local ? button('revoke', 'Отключить', { kind: 'danger', id: n.id }) : ''}
    </div>
  </section>`;
}
function applyList(list) {
  const signature = (rows) =>
    JSON.stringify(rows.map((n) => [n.id, n.name, n.online, n.control, n.snapshot?.host?.name]));
  const changed = signature(list) !== signature(state.nodes);
  state.nodes = list;
  if (!list.some((n) => n.id === state.node)) {
    state.node = list.find((n) => n.local)?.id || list[0]?.id || 'local';
    state.snapshot = list.find((n) => n.id === state.node)?.snapshot;
    rememberNode();
  }
  if (changed) window.dispatchEvent(new Event('server-list-changed'));
}
export async function nodes(signal) {
  const list = await panel('nodes', {}, signal);
  if (signal.aborted) return {};
  applyList(list);
  if (hasWorkflows() && state.id === 'profiles') return profiles(list, signal);
  let timer;
  async function poll() {
    if (signal.aborted) return;
    try {
      if (!document.hidden && !$('#modal').open) {
        const next = await panel('nodes', {}, signal);
        if (signal.aborted) return;
        applyList(next);
        if (!$('#modal').open) void loadConnection();
        const grid = $('#fleet-content');
        if (
          grid &&
          !grid.contains(document.activeElement) &&
          !grid.querySelector('details[open]')
        ) {
          paint(grid, infrastructure(next));
          $('#fleet-count').textContent =
            'В сети · ' + next.filter((n) => n.online).length + ' из ' + next.length;
        }
      }
    } catch {
      if (!signal.aborted) $('#fleet-count').textContent = 'Не удалось обновить данные';
    }
    if (!signal.aborted) timer = setTimeout(poll, 10000);
  }
  return {
    mount() {
      observeConnection(signal);
      timer = setTimeout(poll, 10000);
    },
    dispose() {
      clearTimeout(timer);
    },
    view: html`${heading(html`<span id="fleet-count">В сети · ${list.filter((n) => n.online).length} из ${list.length}</span>`, html`<div class="actions">${iconButton('retry', 'Обновить', 'rotate')}${state.serverTools ? button('go', 'Карта', { id: 'infrastructure', symbol: 'projects' }) : ''}${hasWorkflows() ? button('profile-open', 'Профили') : ''}${primary('invite', 'Добавить сервер', 'plus')}</div>`, 'Агент сам подключается к панели. Если связь прервалась, проекты продолжают работать, а устаревшие команды не отправляются повторно.')}
      <div class="col" id="fleet-content">${infrastructure(list)}</div>
      ${connectionsView()}`,
  };
}
on('invite', () => {
  const info = connectionInfo();
  const address = location.hostname + ':' + (info?.listening ? info.port : 8732);
  dialog(
    'Подключить сервер',
    form(
      'invite',
      html`
        ${field('name', 'Название сервера', '', { required: true, placeholder: 'vps-02', maxLength: 70 })}
        ${field('address', 'Адрес панели для агента', address, { required: true, placeholder: 'panel.example.org:8732' })}
        ${toggle('local', 'Только через локальный туннель', !!info?.local_only)}
        <div class="row">
          ${toggle('control', 'Разрешить управление сервером', false, 'grant-control')}
          ${help('Агенту нужен доступ к указанному адресу панели. Панель сможет запускать, изменять и останавливать приложения, настраивать UFW и прокси, читать общий системный журнал. На агенте нужно отдельно подтвердить управление при подключении. Обновления разрешаются отдельно.', 'Разрешения на управление агентом')}
        </div>
        <div id="allow-updates" hidden>
          ${toggle('updates', 'Разрешить обновление агента', false)}
        </div>
        <p class="gold">
          Агент подключается к отдельному TCP-порту панели. Arivo не изменяет правила сетевого
          экрана при создании приглашения.
        </p>
      `,
      'Создать приглашение',
    ),
  );
});
onChange('grant-control', (_, b) => {
  $('#allow-updates').hidden = !b.checked;
});
onForm('invite', async (data, f) => {
  const request = {
    name: data.name,
    address: data.address,
    local: !!data.local,
    control: !!data.control,
    updates: !!(data.updates && data.control),
  };
  const result = await panel('invite', request);
  void loadConnection();
  if (!f.isConnected || !f.closest('dialog[open]')) return;
  showAgentInvitation(result, request);
});
async function checkAgentPort(target, port) {
  const data = await call('ports', { agent_port: port }, AbortSignal.timeout(6000), 'local').catch(
    () => null,
  );
  if (!target.isConnected || !target.closest('dialog[open]')) return;
  const access = data?.port === port ? data.access : null;
  const check = 'На панели откройте «Сеть → Порты → Проверить IP» и проверьте исходящий IP агента.';
  if (access === 'blocked') {
    target.className = 'warn';
    target.textContent = 'По правилам UFW вход на этот порт закрыт для IPv4. ' + check;
  } else if (access === 'conditional') {
    target.textContent = 'В UFW есть ограничения по адресу или условиям подключения. ' + check;
  } else if (access === 'allow') {
    target.textContent =
      'Видимые правила UFW разрешают вход по IPv4. Проверьте также сетевой экран провайдера и маршрут.';
  } else {
    target.textContent = 'Не удалось подтвердить доступ по правилам UFW. ' + check;
  }
}

export function showAgentInvitation(result, request) {
  const port = result.port ?? Number(request.address?.split(':').at(-1));
  const known = Number.isInteger(port) && port >= 1024 && port <= 65535;
  const tunnel = result.local ?? request.local;
  const flags = (request.control ? ' --control' : '') + (request.updates ? ' --updates' : '');
  const info = result.installer || {};
  const version = info.version || state.nodes.find((n) => n.local)?.version || '';
  const published =
    info.published &&
    info.source === 'official' &&
    /^\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?$/.test(version);
  const install = published
    ? 'curl -fsSL https://github.com/Rabb1tof/arivo/releases/download/v' +
      version +
      '/install.sh | sh -s -- agent\n'
    : '';
  dialog(
    'Одноразовое приглашение',
    html`<div class="col">
      ${
        tunnel
          ? html`<small
              >Проверьте локальный туннель к порту панели ${known ? 'TCP ' + port : 'для агентов'}.
              Внешний доступ к этому порту не нужен.</small
            >`
          : html`<div class="col" role="status">
              <strong
                >На панели нужен входящий ${known ? 'TCP ' + port : 'TCP-порт агентов'} с IP
                агента</strong
              >
              <small>Приём включён локально. Доступ извне пока не проверен.</small>
              <small class="gold" id="invite-ufw"
                >${known ? 'Проверяем правила UFW на панели…' : 'Проверьте фактический порт в разделе «Подключение агентов».'}</small
              >
            </div>`
      }
      <div class="row">
        <strong>Команды для дополнительного сервера</strong>
        ${help('Если агент этой версии уже установлен, выполните только команду join. Вставьте приглашение по запросу и сверьте отпечаток. После отзыва для повторного подключения добавьте к команде join флаг --replace.', 'Подключение агента')}
      </div>
      <strong
        >${info.prerelease || version.includes('-') ? 'Предрелиз' : 'Версия агента'} ·
        ${version || 'как у панели'}</strong
      >
      ${
        published
          ? html`<small
              >Новый сервер · установите агент и выберите разрешения. Затем выполните команду
              join.</small
            >`
          : html`<small class="warn"
              >${info.source === 'custom' ? 'Панель использует свой источник.' : 'Публикация установщика этой версии не подтверждена.'}
              Установите агент ${version} из того же проверенного источника, что и панель. Затем
              выполните команду подключения.</small
            >`
      }
      <pre class="fr-cmd" id="agent-install-command">${install}sudo arivo join${flags}</pre>
      ${button('copy-agent-command', 'Скопировать команды установки')}
      <label class="field"
        >Действует до ${stamp(result.expires)}<textarea
          id="invitation"
          rows="3"
          readonly
          spellcheck="false"
        >
${result.code}</textarea>
      </label>
      ${button('copy-invite', 'Скопировать приглашение', { symbol: 'list' })}
      <span>Отпечаток панели</span><code class="break">${result.fingerprint}</code>
      ${hasWorkflows() && request.control ? html`<small>После подключения нажмите «Применить профиль» в карточке нового сервера. Сначала покажем отличия.</small>` : ''}
      <div class="actions end">${primary('retry', 'Проверить подключение')}</div>
    </div>`,
  );
  if (!tunnel && known) void checkAgentPort($('#invite-ufw'), port);
}
on('copy-agent-command', async (_, b) => {
  const cmd = $('#agent-install-command');
  if (!navigator.clipboard) throw Error('Выделите команды для копирования.');
  await navigator.clipboard.writeText(cmd.textContent);
  b.textContent = 'Скопировано';
});
on('copy-invite', async (_, b) => {
  await navigator.clipboard.writeText($('#invitation').value);
  b.textContent = 'Скопировано';
});
on('revoke', async (id, b) => {
  const selected = state.node;
  const n = state.nodes.find((n) => n.id === id);
  if (!n || n.local) throw Error('Список серверов изменился. Откройте его заново.');
  let warning = '';
  if (hasWorkflows()) {
    try {
      const data = await panel('trigger-list', { node: id });
      if (data.items.length) {
        warning = html`<span class="clean-confirm break"
          >Будут остановлены правила · ${data.items.map((r) => r.name).join(' · ')}. Ожидающие
          запросы утратят силу. Позже удалите эти правила в разделе «Задания».</span
        >`;
      }
    } catch {
      warning =
        'Список правил недоступен. После отключения проверьте остановленные правила в разделе «Задания».';
    }
  }
  if (!b.isConnected) return;
  if (state.node !== selected) throw Error('Сервер изменился. Выберите его заново.');
  confirmAction(
    'Отключить ' + n.name + '?',
    html`Сертификат агента будет отозван. Управление и мониторинг через Arivo прекратятся. Проекты и
    выданные ключи SSH останутся на сервере. Внешние проверки с участием этого сервера остановятся,
    их историю можно открыть и удалить в разделе «Задания». Для подключения заново создайте
    приглашение. Старые правила и проверки не перенесутся. ${warning}`,
    'Отозвать доступ',
    async () => {
      if (state.node !== selected || !state.nodes.some((row) => row.id === id && !row.local))
        throw Error('Сервер изменился. Проверьте подключение заново.');
      await panel('revoke', { id });
      if (state.node === id) {
        state.node = 'local';
        state.snapshot = state.nodes.find((row) => row.local)?.snapshot;
        rememberNode();
      }
      refresh();
    },
  );
});
