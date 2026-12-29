import {
  html,
  help,
  form,
  field,
  on,
  onForm,
  onChange,
  toggle,
  button,
  card,
  facts,
  confirmAction,
  toast,
  segmented,
} from './components.js';
import { panel, call, mutate, refresh, go, auth, state } from './client.js';

const ipScheme = (addr) => (addr.ip_origin.startsWith('http:') ? 'HTTP' : 'HTTPS');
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
      ${help(password ? 'Откройте панель по IP с другого устройства в этой сети. Локальный вход останется доступен.' : 'Для входа по IP нужен пароль. С ключом доступа используйте localhost или домен.', 'Доступ из частной сети')}
    </div>
    ${!password ? html`<small>Для входа по IP нужен пароль.</small>` : ''}
    ${
      enabled
        ? html`<details class="lan-alias">
            <summary>Дополнительный адрес для проброса порта</summary>
            ${form(
              'lan-alias',
              field('host', 'IPv4 хоста', addr.lan.alias?.split(':')[0] || '', {
                placeholder: '192.168.1.10',
                maxLength: 15,
                hint: 'Если порт пересылается с другой машины, укажите её частный IPv4. Arivo добавит его в сертификат. Очистите поле, чтобы убрать адрес. При смене адреса понадобится новый сертификат доверия.',
              }),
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

function ipNetwork(addr, password) {
  const enabled = addr.ip_enabled;
  const protocol = ipScheme(addr);
  const plain = protocol === 'HTTP';
  const canManage =
    ['127.0.0.1', 'localhost'].includes(location.hostname) ||
    addr.domains.includes(location.hostname);
  return html`<section class="network-info col">
    <div class="spread wrap">
      <div class="row">
        <strong>${protocol} по IP</strong>
        ${help('На IP доступны пароль и 2FA. Домены и локальный вход управляются отдельно.', 'Вход по IP')}
      </div>
      ${toggle('public_ip', 'Разрешить вход по IP', enabled, 'public-ip', plain ? 'http' : 'https', !canManage || (!enabled && !password))}
    </div>
    ${enabled ? html`<a class="break" href="${addr.ip_origin}" target="_blank" rel="noopener noreferrer">${addr.ip_origin}</a>` : html`<span class="break">${addr.ip_origin} · вход отключён</span>`}
    ${plain ? html`<small class="gold">HTTP не шифрует трафик. В открытой сети используйте SSH-туннель.</small>` : ''}
    ${!canManage || !password ? html`<small>${!canManage ? 'Чтобы не потерять доступ, откройте настройки через подтверждённый домен или localhost.' : 'Сначала задайте пароль в разделе «Доступ». Ключи доступа не работают на IP.'}</small>` : ''}
  </section>`;
}
onChange('public-ip', (_, el) => {
  const enabled = el.checked;
  el.checked = !enabled;
  const protocol = el.dataset.id === 'http' ? 'HTTP' : 'HTTPS';
  confirmAction(
    (enabled ? 'Разрешить ' : 'Отключить ') + protocol + ' по IP?',
    enabled
      ? protocol === 'HTTP'
        ? 'Откроется вход по HTTP без сертификата. Пароль и сеанс доступны для перехвата. Используйте только доверенную сеть.'
        : 'Форма входа по HTTPS будет доступна всем, у кого есть доступ к IP и порту. Правила сети сохранятся.'
      : 'Сеансы по IP завершатся. Домены и localhost продолжат работать. Правила сети сохранятся.',
    enabled ? 'Разрешить' : 'Отключить',
    async () => {
      await panel('access-ip', { enabled });
      toast(protocol + ' по IP ' + (enabled ? 'разрешён' : 'отключён'));
      refresh();
    },
  );
});
function localNetwork(addr, password) {
  if (addr.ip_origin) return ipNetwork(addr, password);
  const local = ['127.0.0.1', 'localhost'].includes(location.hostname);
  const info = addr.lan;
  if (!info) {
    if (addr.tls && addr.direct && ['direct', 'private'].includes(addr.mode))
      return html`<a href="${addr.direct}" target="_blank" rel="noopener noreferrer"
        >${addr.direct}</a
      >`;
    return '';
  }
  if (addr.mode !== 'private' && !addr.private)
    return html`<div class="row">
      <small>Вход по IP выключен</small
      >${help('Изменить вход по IP можно в настройках через localhost.', 'Настройки входа по IP')}
    </div>`;
  const link = (address) =>
    html`<a href="https://${address}" target="_blank" rel="noopener noreferrer"
      >https://${address}</a
    >`;
  return html`<section class="network-info col">
    <div class="row">
      <strong>Вход по IP</strong
      >${help('Используйте логин и пароль. Если включена 2FA, потребуется код.', 'Как войти по IP')}
    </div>
    <div>В локальной сети · ${link(info.address)}</div>
    ${info.alias ? html`<div>Через проброс порта · ${link(info.alias)}</div>` : ''}
    ${!password ? html`<small>Настроен вход только по ключу. На IP ключ недоступен. Добавьте пароль в разделе «Настройки → Доступ».</small>` : ''}
    ${local && info.authority_fingerprint ? html`<a href="/lan-ca.crt" download="arivo-lan-ca.crt">Скачать сертификат доверия</a>` : ''}
    <details>
      <summary>Сертификат HTTPS</summary>
      <div class="col">
        ${
          info.authority_fingerprint
            ? html`<div class="row">
                  <small>SHA-256 сертификата доверия</small>
                  ${help('Скачайте сертификат доверия с localhost. Сверьте его SHA-256 перед импортом в доверенные центры на своём устройстве. После смены IP загрузите новый сертификат.', 'Проверка сертификата доверия')}
                </div>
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
export async function addresses(signal) {
  const [addr, info] = await Promise.all([panel('access', {}, signal), auth('status')]);
  const password = info.password;
  const labels = {
    local: 'Только localhost',
    private: 'Частная сеть',
    direct: addr.ip_origin ? ipScheme(addr) + ' по IP' : 'Прямой HTTPS',
    domain: 'По домену',
  };
  const local = ['127.0.0.1', 'localhost'].includes(location.hostname);
  const actions = addr.ip_origin
    ? ''
    : addr.can_lan && local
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
                button('access-mode', addr.mode === id ? label + ' · Выбрано' : label, {
                  id,
                  kind: addr.mode === id ? 'selected' : '',
                  disabled: addr.mode === id,
                }),
              )}
          </div>`
        : '';
  return {
    view: html`<div class="split setup">
      ${card(
        'Адрес панели',
        html`${facts([
            [
              'Доступ',
              addr.ip_enabled && addr.mode === 'domain'
                ? 'Домены и ' + labels.direct
                : addr.private && addr.mode === 'domain'
                  ? 'Домены и частный IP'
                  : labels[addr.mode],
            ],
            ['Текущий адрес', location.origin],
            ['Локальный вход', addr.local_port ? 'localhost:' + addr.local_port : '—'],
          ])}
          ${localNetwork(addr, password)}${actions}
          <div class="spread wrap">
            <span class="break"
              >${addr.pending ? 'Ждёт подтверждения · ' + addr.pending : addr.domain || 'Домены панели'}</span
            >
            ${button('panel-addresses', addr.pending ? 'Проверить домен' : 'Управлять доменами', { symbol: 'domains' })}
          </div> `,
        '',
        (addr.local_port
          ? 'Локальный вход доступен через localhost:' +
            addr.local_port +
            '. Настроить вход по IP можно через localhost. Удалённо можно использовать SSH-туннель. '
          : '') +
          'При смене домена зарегистрируйте новый ключ и подтвердите вход на новом адресе. Доступ агентов настраивается отдельно.',
      )}
      ${card(
        'Домены приложений',
        html`<div class="actions">
          ${button('go', 'Домены', { id: 'domains', symbol: 'domains' })}${button('domain-zones', 'Зоны поддоменов')}
          ${button('go', 'Прокси', { id: 'proxy', symbol: 'layers' })}
          ${button('go', 'Порты', { id: 'ports', symbol: 'net' })}
        </div>`,
        '',
        'Сохранённые адреса и базовые зоны выбираются для каждого сервера отдельно.',
      )}
    </div>`,
  };
}
export async function metricsSettings(signal) {
  const storage = await call('storage', {}, signal);
  return {
    view: html`<div class="settings-single">
      ${card(
        'История метрик · ' + (state.snapshot?.host.name || 'Сервер'),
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
    </div>`,
  };
}
on('panel-addresses', () => go('domains', 'panel'));
on('domain-zones', () => go('domains', 'zones'));
on('storage', async (id) => {
  await mutate('save-storage', { minutes: Number(id) });
  toast('Интервал записи метрик сохранён');
  refresh();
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
      toast(
        mode === 'cancel'
          ? 'Смена адреса отменена'
          : 'Режим входа обновлён. Проверьте доступные адреса.',
      );
      refresh();
    },
  ),
);
