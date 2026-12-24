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

function nodeCard(n) {
  const s = n.snapshot;
  const active = state.node === n.id;
  return html`<section class="card pad col">
    <div class="spread wrap">
      <div class="row">
        ${badge('server', n.local ? 'green' : 'blue')}
        <div class="grow">
          <h2 class="break">${n.name || s?.host?.name || 'Локальный сервер'}</h2>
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
      ${!n.local ? button('revoke', 'Отключить', { kind: 'danger', id: n.id }) : ''}
    </div>
  </section>`;
}
export async function nodes(signal) {
  const list = await panel('nodes', {}, signal);
  state.nodes = list;
  return {
    view: html`${heading('В сети · ' + list.filter((n) => n.online).length + ' из ' + list.length, html`<div class="actions">${iconButton('retry', 'Обновить', 'rotate')}${primary('invite', 'Добавить сервер', 'plus')}</div>`, 'Агент сам подключается к панели. Если связь прервалась, проекты продолжают работать, а устаревшие команды не отправляются повторно.')}
      <div class="connectorgrid">${list.map(nodeCard)}</div>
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
        <div class="row wrap">
          ${toggle('control', 'Разрешить управление проектами', false, 'grant-control')}
          ${help('Панель сможет запускать, изменять и останавливать приложения и читать общий системный журнал этого сервера. На агенте нужно отдельно подтвердить управление при подключении. Обновления разрешаются отдельно.')}
        </div>
        <div id="allow-updates" hidden>
          ${toggle('updates', 'Разрешить обновление агента', false)}
        </div>
        <p class="gold">
          Для подключения Arivo откроет отдельный порт в своей службе. Убедитесь, что агент видит
          указанный адрес. Настройки межсетевого экрана сохранятся.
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
      <p>
        На дополнительном сервере установите агент из проверенного пакета и введите приглашение по
        запросу.
      </p>
      <pre class="fr-cmd">
sudo ./arivo install --agent
sudo arivo join${flags}</pre>
      <small>При повторном подключении после отзыва добавьте к команде join флаг --replace.</small>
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
