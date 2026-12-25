import {
  html,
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

function publicNetwork(addr, password) {
  const enabled = addr.ip_enabled;
  const canManage =
    ['127.0.0.1', 'localhost'].includes(location.hostname) ||
    addr.domains.includes(location.hostname);
  return html`<section class="network-info col">
    <div class="spread wrap">
      <strong>Публичный IP</strong>
      ${toggle('public_ip', 'Разрешить вход по IP', enabled, 'public-ip', '', !canManage || (!enabled && !password))}
    </div>
    ${enabled ? html`<a class="break" href="${addr.ip_origin}" target="_blank" rel="noopener noreferrer">${addr.ip_origin}</a>` : html`<span class="break">${addr.ip_origin} · вход отключён</span>`}
    <small
      >${!canManage ? 'Чтобы не потерять доступ, откройте настройки через подтверждённый домен или localhost.' : !password ? 'Сначала задайте пароль в разделе «Доступ». Ключи доступа не работают на IP.' : 'На IP доступны пароль и 2FA. Домены и локальный вход управляются отдельно.'}</small
    >
  </section>`;
}
onChange('public-ip', (_, el) => {
  const enabled = el.checked;
  el.checked = !enabled;
  confirmAction(
    enabled ? 'Разрешить вход по публичному IP?' : 'Отключить вход по публичному IP?',
    enabled
      ? 'Форма входа по HTTPS будет доступна всем, у кого есть доступ к IP и порту. Правила сети сохранятся.'
      : 'Сеансы на публичном IP завершатся. Домены и localhost продолжат работать. Правила сети сохранятся.',
    enabled ? 'Разрешить' : 'Отключить',
    async () => {
      await panel('access-ip', { enabled });
      toast(enabled ? 'Вход по публичному IP разрешён' : 'Вход по публичному IP отключён');
      refresh();
    },
  );
});
function localNetwork(addr, password) {
  if (addr.ip_origin) return publicNetwork(addr, password);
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
      >${password ? 'Используйте логин и пароль. Если включена 2FA, потребуется код.' : 'Настроен вход только по ключу. На IP ключ недоступен. Добавьте пароль в разделе «Настройки → Доступ».'}</small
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
export async function addresses(signal) {
  const [addr, info] = await Promise.all([panel('access', {}, signal), auth('status')]);
  const password = info.password;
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
                button('access-mode', label, { id, kind: addr.mode === id ? 'selected' : '' }),
              )}
          </div>`
        : !local && addr.local_port && !addr.pending
          ? html`<small>Вход по IP можно изменить через localhost:${addr.local_port}.</small>`
          : '';
  return {
    view: html`<div class="split setup">
      ${card(
        'Адрес панели',
        html`${facts([
            [
              'Доступ',
              addr.ip_enabled && addr.mode === 'domain'
                ? 'Домены и публичный IP'
                : addr.private && addr.mode === 'domain'
                  ? 'Домены и частный IP'
                  : labels[addr.mode],
            ],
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
        'На этом компьютере вход доступен через localhost, удалённо можно использовать SSH-туннель. При смене домена зарегистрируйте новый ключ и подтвердите вход на новом адресе. Доступ агентов настраивается отдельно.',
      )}
      ${card(
        'Домены приложений',
        html`<p>Сохранённые адреса и базовые зоны выбираются для каждого сервера отдельно.</p>
          <div class="actions">
            ${button('go', 'Домены', { id: 'domains', symbol: 'domains' })}${button('domain-zones', 'Зоны поддоменов')}
          </div>`,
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
      refresh();
    },
  ),
);
