import {
  html,
  form,
  field,
  on,
  onForm,
  onChange,
  toggle,
  iconButton,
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
  const enabled = (addr.private || addr.mode === 'private') && !!addr.lan;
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
            <summary>Дополнительный адрес для проброса порта</summary>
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
    enabled ? 'Включить вход по IP?' : 'Отключить вход по IP?',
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
  if (addr.mode !== 'private' && !addr.private)
    return html`<small>Управлять входом по IP можно в настройках через localhost.</small>`;
  const link = (address) =>
    html`<a href="https://${address}" target="_blank" rel="noopener noreferrer"
      >https://${address}</a
    >`;
  return html`<section class="network-info col">
    <strong>Вход по IP</strong>
    <div>В локальной сети · ${link(info.address)}</div>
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
  </section>`;
}
function panelNames(addr) {
  const names = addr.domains || (addr.domain ? [addr.domain] : []);
  const primary = names[0];
  const redirects = addr.redirect_aliases;
  const change = !addr.pending && addr.managed;
  return html`<section class="panel-names">
    <h3>Домены панели</h3>
    ${names.map(
      (name, i) =>
        html`<div class="list-row">
          <div class="grow">
            <a
              class="break"
              href="https://${name}/#settings"
              target="_blank"
              rel="noopener noreferrer"
              >${name}</a
            >
            <small
              >${i === 0 ? 'Основной домен' : redirects ? 'Переход на ' + primary : 'Дополнительный домен'}${name === location.hostname ? ' · текущий' : ''}</small
            >
          </div>
          ${
            change
              ? html`<div class="actions">
                  ${i > 0 && !redirects ? button('panel-primary', 'Сделать основным', { id: name }) : ''}
                  ${location.hostname !== name && (i > 0 || names.length === 1) ? iconButton('panel-unlink', 'Отключить домен ' + name, 'close', name) : ''}
                </div>`
              : ''
          }
        </div>`,
    )}
    ${
      change && names.length > 1
        ? html`<div class="col">
            ${toggle('redirect_panel', 'Перенаправлять на основной домен', redirects, 'panel-redirect', primary, !redirects && location.hostname !== primary)}
            <small
              >${!redirects && location.hostname !== primary ? 'Для включения откройте настройки на основном домене.' : 'Ссылки сохранят путь и параметры. Доступ по IP и через localhost не изменится.'}</small
            >
          </div>`
        : ''
    }
    ${!names.length && !addr.pending ? html`<small>Можно подключить до 16 адресов. Подтвердите вход на каждом новом домене.</small>` : ''}
  </section>`;
}
on('panel-primary', (domain) =>
  confirmAction(
    'Сделать основным ' + domain + '?',
    'Остальные домены сохранятся.',
    'Сделать основным',
    async () => {
      await panel('access-domain', { action: 'primary', domain });
      toast('Основной домен изменён');
      refresh();
    },
  ),
);
on('panel-unlink', (domain) =>
  confirmAction(
    'Отключить ' + domain + '?',
    'Сеансы на этом домене завершатся. Остальные адреса продолжат работать.',
    'Отключить',
    async () => {
      await panel('access-domain', { action: 'remove', domain });
      toast('Домен отключён');
      refresh();
    },
  ),
);
onChange('panel-redirect', (_, input, domain) => {
  const enabled = input.checked;
  input.checked = !enabled;
  confirmAction(
    enabled ? 'Перенаправлять на ' + domain + '?' : 'Открывать домены отдельно?',
    enabled
      ? 'Сеансы на дополнительных доменах завершатся. Браузер будет переходить на основной адрес.'
      : 'У каждого домена снова будет собственная страница входа.',
    'Применить',
    async () => {
      await panel('access-domain', { action: 'redirect', domain, enabled });
      toast('Настройки доменов сохранены');
      refresh();
    },
  );
});

export async function serverSettings(signal, password) {
  const [addr, storage] = await Promise.all([
    panel('access', {}, signal),
    call('storage', {}, signal),
  ]);
  const local = ['127.0.0.1', 'localhost'].includes(location.hostname);
  const actions =
    addr.can_lan && local
      ? lanActions(addr, password)
      : addr.tls && !addr.pending
        ? html`<div class="actions">
            ${Object.entries(labels)
              .filter(
                ([id]) =>
                  (id === 'direct' && addr.direct) ||
                  (local && (id === 'private' || id === 'local')),
              )
              .map(([id, label]) =>
                button('access-mode', label, { id, kind: addr.mode === id ? 'selected' : '' }),
              )}
          </div>`
        : !local && addr.local_port && !addr.pending
          ? html`<small>Вход по IP можно изменить через localhost:${addr.local_port}.</small>`
          : '';
  const pending = addr.pending
    ? html`<div class="col">
        <p>
          Проверьте вход на
          <a href="https://${addr.pending}/#settings" target="_blank" rel="noopener noreferrer"
            >${addr.pending}</a
          >. Подтверждение сохранит другие домены и локальный вход.
          ${addr.private || addr.mode === 'private' ? 'Вход по частному IP останется включён.' : ''}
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
        [
          'Доступ',
          addr.private && addr.mode === 'domain' ? 'Домены и частный IP' : labels[addr.mode],
        ],
        ['Локальный вход', addr.local_port ? 'localhost:' + addr.local_port : '—'],
      ])}
      ${localNetwork(addr, password)}${actions}${panelNames(addr)}${pending}
      ${addr.managed && addr.local_port && (addr.domains?.length || 0) < 16 ? form('access-stage', field('domain', addr.pending ? 'Ожидает подтверждения' : addr.domain ? 'Ещё один домен' : 'Домен панели', addr.pending || '', { placeholder: 'panel.example.org', required: true, readonly: !!addr.pending, maxLength: 253 }), addr.pending ? 'Получить новый код' : 'Добавить домен') : ''} `,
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
      ? 'Неподтверждённый адрес отключится. Другие домены сохранятся.'
      : 'Домены панели будут отключены. Сеансы на отключённых адресах завершатся.',
    'Применить',
    async () => {
      await panel('access-mode', { mode });
      refresh();
    },
  ),
);
on('access-confirm', async () => {
  const result = await panel('access-confirm');
  if (result?.redirect) {
    location.assign('https://' + result.redirect + '/#settings');
    return;
  }
  refresh();
  toast('Домен панели подтверждён');
});
