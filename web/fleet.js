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
import { state, panel, refresh, go } from './client.js';

import { totals, nodeName } from './targets.js';
import { profiles, hasWorkflows } from './profiles.js';

function infrastructure(list) {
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
    <div class="connectorgrid">${list.map(nodeCard)}</div>`;
}

function nodeCard(n) {
  const s = n.snapshot;
  const active = state.node === n.id;
  return html`<section class="card pad col">
    <div class="spread wrap">
      <div class="row">
        ${badge('server', n.local ? 'green' : 'blue')}
        <div class="grow">
          <h2 class="break">${nodeName(n)}</h2>
          <small
            >${n.local ? 'Панель' : n.control ? 'Управление' : 'Только наблюдение'} ·
            ${n.version || '—'}</small
          >
        </div>
      </div>
      ${status(n.online, 'В сети', 'Нет связи')}
    </div>
    ${
      s?.ts
        ? html`<div>
            ${facts([
              ['Процессор', s.cpu == null ? '—' : number(s.cpu) + '% · ' + s.host.cores + ' vCPU'],
              ['ОЗУ', bytes(s.ram) + ' из ' + bytes(s.host.total)],
              ['Диск', bytes(s.free) + ' свободно'],
              ['Обновлено', stamp(s.ts)],
            ])}
          </div>`
        : empty('Нет актуальных данных агента.')
    }
    <div class="actions">
      ${button('switch-node', active ? 'Открыть обзор' : 'Выбрать сервер', { id: n.id, symbol: 'overview', kind: active ? 'primary' : '', disabled: !n.online })}
      ${n.control ? button('node-components', 'Компоненты', { id: n.id }) : ''}
      ${state.serverTools && n.control ? button('ssh-open', 'Пользователи и SSH', { id: n.id, disabled: !n.online }) : ''}
      ${hasWorkflows() && n.control && n.online ? button('profile-open', 'Применить профиль', { id: n.id }) : ''}
      ${!n.local ? button('revoke', 'Отключить', { kind: 'danger', id: n.id }) : ''}
    </div>
  </section>`;
}
export async function nodes(signal) {
  const list = await panel('nodes', {}, signal);
  state.nodes = list;
  if (hasWorkflows() && state.id === 'profiles') return profiles(list, signal);
  let timer;
  async function poll() {
    if (signal.aborted) return;
    try {
      if (!document.hidden && !$('#modal').open) {
        const next = await panel('nodes', {}, signal);
        if (signal.aborted) return;
        state.nodes = next;
        const grid = $('#fleet-content');
        if (grid && !grid.contains(document.activeElement)) {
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
      timer = setTimeout(poll, 10000);
    },
    dispose() {
      clearTimeout(timer);
    },
    view: html`${heading(html`<span id="fleet-count">В сети · ${list.filter((n) => n.online).length} из ${list.length}</span>`, html`<div class="actions">${iconButton('retry', 'Обновить', 'rotate')}${state.serverTools ? button('go', 'Карта', { id: 'infrastructure', symbol: 'projects' }) : ''}${hasWorkflows() ? button('profile-open', 'Профили') : ''}${primary('invite', 'Добавить сервер', 'plus')}</div>`, 'Агент сам подключается к панели. Если связь прервалась, проекты продолжают работать, а устаревшие команды не отправляются повторно.')}
      <div class="col" id="fleet-content">${infrastructure(list)}</div>
      <div class="actions">
        ${button('stop-fleet', 'Закрыть порт агентов', { symbol: 'lock' })}
      </div>`,
  };
}
on('invite', () => {
  const address = location.hostname + ':8732';
  dialog(
    'Подключить сервер',
    form(
      'invite',
      html`
        ${field('name', 'Название сервера', '', { required: true, placeholder: 'vps-02', maxLength: 70 })}
        ${field('address', 'Адрес панели для агента', address, { required: true, placeholder: 'panel.example.org:8732' })}
        ${toggle('local', 'Только через локальный туннель', false)}
        <div class="row">
          ${toggle('control', 'Разрешить управление сервером', false, 'grant-control')}
          ${help('Агенту нужен доступ к указанному адресу панели. Панель сможет запускать, изменять и останавливать приложения, настраивать UFW и прокси, читать общий системный журнал. На агенте нужно отдельно подтвердить управление при подключении. Обновления разрешаются отдельно.', 'Разрешения на управление агентом')}
        </div>
        <div id="allow-updates" hidden>
          ${toggle('updates', 'Разрешить обновление агента', false)}
        </div>
        <p class="gold">
          Arivo откроет отдельный порт в своей службе. Правила межсетевого экрана сохранятся.
        </p>
      `,
      'Создать приглашение',
    ),
  );
});
onChange('grant-control', (_, b) => {
  $('#allow-updates').hidden = !b.checked;
});
onForm('invite', async (data) => {
  const request = {
    name: data.name,
    address: data.address,
    local: !!data.local,
    control: !!data.control,
    updates: !!(data.updates && data.control),
  };
  const result = await panel('invite', request);
  const flags = (request.control ? ' --control' : '') + (request.updates ? ' --updates' : '');
  dialog(
    'Одноразовое приглашение',
    html`<div class="col">
      <div class="row">
        <strong>Команды для дополнительного сервера</strong>
        ${help('Если агент уже установлен, начните со второй команды. Вставьте приглашение по запросу и сверьте отпечаток. При повторном подключении после отзыва добавьте к команде join флаг --replace.', 'Подключение агента')}
      </div>
      <pre class="fr-cmd">
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh -s -- agent
sudo arivo join${flags}</pre>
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
});
on('copy-invite', async (_, b) => {
  await navigator.clipboard.writeText($('#invitation').value);
  b.textContent = 'Скопировано';
});
on('revoke', (id) => {
  const n = state.nodes.find((n) => n.id === id);
  confirmAction(
    'Отключить ' + n.name + '?',
    'Сертификат агента будет отозван. Проекты на сервере останутся доступны. Для повторного подключения нужно новое приглашение.',
    'Отозвать доступ',
    async () => {
      await panel('revoke', { id });
      if (state.node === id) state.node = 'local';
      refresh();
    },
  );
});
on('stop-fleet', () =>
  confirmAction(
    'Закрыть порт агентов?',
    'Удалённые узлы потеряют связь с панелью, а неиспользованные приглашения станут недействительными. Чтобы снова открыть порт, создайте приглашение.',
    'Закрыть порт',
    async () => {
      await panel('disable-fleet');
      state.node = 'local';
      refresh();
    },
  ),
);
