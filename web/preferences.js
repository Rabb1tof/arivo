import {
  html,
  form,
  field,
  on,
  onForm,
  button,
  card,
  facts,
  dialog,
  close,
  confirmAction,
  toast,
  segmented,
} from './components.js';
import { state, panel, call, mutate, refresh } from './client.js';
import { zoneForm } from './domains.js';

const labels = {
  local: 'Только localhost',
  private: 'Частная сеть',
  direct: 'Прямой HTTPS',
  domain: 'По домену',
};
function lanActions(addr, password) {
  const local = ['127.0.0.1', 'localhost'].includes(location.hostname);
  if (!addr.can_lan || !local) return '';
  const enabled = addr.mode === 'private' && !!addr.lan;
  return html`<div class="col">
    <div class="actions">
      ${button('lan-toggle', enabled ? 'Отключить вход по IP' : 'Включить HTTPS по IP', {
        id: enabled ? 'off' : 'on',
        symbol: 'lock',
        kind: enabled ? '' : 'primary',
        disabled: !enabled && !password,
      })}
    </div>
    ${!password ? html`<small>Для входа по IP нужен пароль. С ключом доступа используйте localhost или домен.</small>` : ''}
    ${
      enabled
        ? html`<details class="lan-alias">
            <summary>
              ${addr.lan.wsl ? 'Адрес Windows для других устройств' : 'Дополнительный адрес для проброса порта'}
            </summary>
            ${form(
              'lan-alias',
              html`<p>
                  Если порт пересылается с другой машины, укажите её частный IPv4. Arivo добавит его
                  в сертификат. Очистите поле, чтобы убрать адрес. При смене адреса понадобится
                  новый сертификат доверия.
                </p>
                ${field('host', 'IPv4 хоста', addr.lan.alias?.split(':')[0] || '', { placeholder: '192.168.1.10', maxLength: 15 })}`,
              'Обновить сертификат',
            )}
          </details>`
        : ''
    }
  </div>`;
}
on('lan-toggle', (id) => {
  const enabled = id === 'on';
  confirmAction(
    enabled ? 'Включить вход по IP?' : 'Оставить только localhost?',
    enabled
      ? 'Панель выпустит сертификат и откроет HTTPS на частном IPv4. Вход через localhost сохранится.'
      : 'Порт в локальной сети закроется. Локальный сеанс останется активен.',
    enabled ? 'Включить' : 'Отключить',
    async () => {
      await panel('access-lan', { enabled });
      toast(enabled ? 'HTTPS по IP включён' : 'Вход по IP отключён');
      refresh();
    },
  );
});
onForm('lan-alias', async ({ host }) => {
  await panel('access-lan', { enabled: true, host: host.trim() });
  toast('Адреса сертификата обновлены');
  refresh();
});

function localNetwork(addr, password) {
  const local = ['127.0.0.1', 'localhost'].includes(location.hostname);
  const info = addr.lan;
  if (!info) {
    if (addr.tls && addr.direct && ['direct', 'private'].includes(addr.mode))
      return html`<a href="${addr.direct}" target="_blank" rel="noopener noreferrer"
        >${addr.direct}</a
      >`;
    return addr.can_lan && local
      ? html`<small
          >Откройте панель по IP с другого устройства в этой сети. Локальный вход останется
          доступен.</small
        >`
      : '';
  }
  if (addr.mode !== 'private')
    return html`<small>Для входа по IP выберите «Частная сеть» с локального адреса панели.</small>`;
  const link = (address) =>
    html`<a href="https://${address}" target="_blank" rel="noopener noreferrer"
      >https://${address}</a
    >`;
  return html`<section class="network-info col">
    <strong>Вход по IP</strong>
    <div>${info.wsl ? 'Ubuntu в WSL' : 'В локальной сети'} · ${link(info.address)}</div>
    ${info.alias ? html`<div>Через проброс порта · ${link(info.alias)}</div>` : ''}
    <small
      >${password ? 'Используйте логин и пароль. Если включена 2FA, потребуется код.' : 'Настроен вход только по ключу. На IP ключ недоступен. Для входа по IP настройте пароль через восстановление доступа.'}</small
    >
    ${local && info.authority_fingerprint ? html`<a href="/lan-ca.crt" download="arivo-lan-ca.crt">Скачать сертификат доверия</a>` : ''}
    <details>
      <summary>Сертификат HTTPS</summary>
      <div class="col">
        ${
          info.authority_fingerprint
            ? html`<small
                  >Скачайте сертификат доверия с localhost. Сверьте его SHA-256 перед импортом в
                  доверенные центры на своём устройстве. После смены IP загрузите новый
                  сертификат.</small
                >
                <code class="break">${info.authority_fingerprint}</code>`
            : ''
        }
        <small>SHA-256 сертификата самой панели</small>
        <code class="break">${info.fingerprint}</code>
        ${local ? html`<a href="/lan.crt" download="arivo-lan.crt">Скачать открытый сертификат</a>` : ''}
      </div>
    </details>
    ${info.wsl ? windowsNetwork(info, addr.local_port) : ''}
  </section>`;
}
function windowsNetwork(info, port) {
  const guest = info.address.split(':')[0];
  const host = info.alias?.split(':')[0];
  const commands = [
    'netsh interface portproxy show v4tov4',
    `netsh interface portproxy add v4tov4 listenaddress=${host} listenport=${port} connectaddress=${guest} connectport=${port}`,
    `New-NetFirewallRule -Name Arivo-WSL-${port} -DisplayName Arivo-WSL-${port} -Profile Private -Direction Inbound -Action Allow -Protocol TCP -LocalAddress ${host} -LocalPort ${port} -RemoteAddress LocalSubnet`,
    `netsh interface portproxy delete v4tov4 listenaddress=${host} listenport=${port}`,
    `Remove-NetFirewallRule -Name Arivo-WSL-${port}`,
  ];
  return html`<details class="wsl-network">
    <summary>Как открыть с телефона через Windows</summary>
    <div class="col">
      <small
        >В режиме WSL с NAT нужен проброс на IP Windows в вашей частной сети. IP Ubuntu может
        измениться после перезапуска WSL.</small
      >
      ${
        !host
          ? html`<small
              >Укажите IPv4 Wi-Fi или Ethernet из параметров сети Windows в разделе «Адрес Windows
              для других устройств» на localhost. Здесь появятся команды проброса на стороне
              Windows.</small
            >`
          : html`<small
                >В PowerShell от администратора проверьте, что адрес и порт свободны. Применяйте
                только в доверенной частной сети.</small
              >
              ${commands.slice(0, 3).map((line) => html`<code class="break">${line}</code>`)}
              <small>Чтобы отменить созданные правила на Windows, выполните</small>
              ${commands.slice(3).map((line) => html`<code class="break">${line}</code>`)}`
      }
    </div>
  </details>`;
}
export async function serverSettings(signal, password) {
  const [addr, storage] = await Promise.all([
    panel('access', {}, signal),
    call('storage', {}, signal),
  ]);
  const actions =
    addr.can_lan && ['127.0.0.1', 'localhost'].includes(location.hostname)
      ? lanActions(addr, password)
      : html`<div class="actions">
          ${Object.entries(labels)
            .filter(
              ([id]) =>
                id !== 'domain' &&
                (id === 'local' ? addr.local_port : addr.tls || (id === 'private' && addr.lan)),
            )
            .map(([id, label]) =>
              button('access-mode', label, { id, kind: addr.mode === id ? 'selected' : '' }),
            )}
        </div>`;
  const pending = addr.pending
    ? html`<div class="col">
        <p>
          Проверьте вход на
          <a href="https://${addr.pending}/#settings" target="_blank" rel="noopener noreferrer"
            >${addr.pending}</a
          >. До подтверждения сохранится прежний адрес.
        </p>
        <div class="actions">
          ${location.hostname === addr.pending ? button('access-confirm', 'Подтвердить новый адрес', { kind: 'primary' }) : ''}
          ${button('access-mode', 'Отменить смену', { id: 'cancel' })}
        </div>
      </div>`
    : '';
  return html`<div class="split setup">
    ${card(
      'Адрес панели',
      html`${facts([
        ['Доступ', labels[addr.mode]],
        ['Домен', addr.domain || '—'],
        ['Локальный вход', addr.local_port ? 'localhost:' + addr.local_port : '—'],
      ])}
      ${actions}${pending}${localNetwork(addr, password)}
      ${addr.managed && addr.local_port ? form('access-stage', field('domain', 'Домен панели', addr.pending || addr.domain, { placeholder: 'panel.example.org', required: true }), 'Подготовить адрес') : ''} `,
      '',
      'На этом компьютере вход доступен через localhost, удалённо можно использовать SSH-туннель. При смене домена зарегистрируйте новый ключ и подтвердите вход на новом адресе. Доступ агентов настраивается отдельно.',
    )}
    <div class="col">
      ${card(
        'История метрик',
        html`
          ${segmented(
            'Интервал записи',
            'storage',
            [
              [1, 'Каждую минуту'],
              [5, 'Раз в 5 минут'],
            ],
            storage.minutes,
            'configSeg',
          )}
          ${facts([
            ['База данных', 'SQLite · локально'],
            ['Детализация', '1 мин · 7 дней'],
            ['Архив', '1 час · 90 дней'],
          ])}
        `,
        '',
        'При записи раз в пять минут минутная детализация сохраняется. В случае внезапной остановки можно потерять до пяти минут истории. События записываются сразу.',
      )}
      ${card('Адреса приложений', zoneForm(), '', 'Arivo будет предлагать редактируемые адреса новым инстансам. Домен панели настраивается отдельно.')}
    </div>
  </div>`;
}
on('storage', async (id) => {
  await mutate('save-storage', { minutes: Number(id) });
  refresh();
});
onForm('access-stage', async (data) => {
  const domain = data.domain.toLowerCase().trim();
  const r = await panel('access-stage', { domain });
  dialog(
    'Проверьте новый адрес',
    html`<div class="col">
      ${r.external ? html`<p>Для существующего прокси настройте передачу на <code>127.0.0.1:${r.port}</code> с исходным заголовком Host.</p>` : ''}
      <a target="_blank" rel="noopener noreferrer" href="https://${r.domain}/#settings"
        >https://${r.domain}</a
      >
      <span>Код перехода действителен 10 минут</span><code class="break">${r.code}</code>
      <p>
        Откройте настройки на новом адресе и подтвердите вход. Не вводите код при предупреждении о
        сертификате.
      </p>
      ${button('close', 'Закрыть')}
    </div>`,
  );
  document.querySelector('#modal').addEventListener('close', refresh, { once: true });
});
on('access-mode', (mode) =>
  confirmAction(
    'Изменить доступ к панели?',
    mode === 'cancel'
      ? 'Смена адреса будет отменена.'
      : 'Действующие сеансы на других адресах будут остановлены.',
    'Применить',
    async () => {
      await panel('access-mode', { mode });
      refresh();
    },
  ),
);
on('access-confirm', async () => {
  await panel('access-confirm');
  refresh();
  toast('Домен панели подтверждён');
});
