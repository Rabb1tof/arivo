import {
  $,
  html,
  paint,
  button,
  field,
  toggle,
  stamp,
  dialog,
  on,
  toast,
  close,
} from './components.js';
import { state, call, mutate, go, signedIn } from './client.js';
import { serverTitle } from './sources.js';
import { dnsComparison, providerName, ipLiteral } from './dns-records.js';

const screens = new WeakMap(),
  drafts = new Map();
for (const name of ['session-ended', 'server-changing'])
  window.addEventListener(name, () => drafts.clear());
const current = (v) =>
  v.root.isConnected && v.root.closest('dialog[open]') && state.node === v.node && signedIn();
const notes = {
  unknown: 'Нет полного ответа резолвера. Проверьте зону и повторите чтение DNS.',
  proxy:
    'Прокси или CDN может возвращать собственные адреса. Сверьте его маршрут и исходный сервер отдельно.',
  'no-target':
    'Публичный адрес не подтверждён. Для сервера за NAT укажите внешний IP, который подтвердил провайдер.',
  different:
    'Ответ отличается. Сверьте значение записи и маршрут. Если используется CDN, отметьте его ниже.',
  additional:
    'Адрес найден, но есть и другие A или AAAA. Проверьте, куда попадут клиенты по каждому адресу.',
  match: 'Запись совпадает. Сертификат и ответ приложения проверяются отдельно.',
};

export function openDns(app, host, zones = [], external = false) {
  if (!app?.domains?.includes(host) || !/^[a-z0-9.-]+$/.test(host))
    throw Error('Проверьте привязку домена к приложению.');
  const node = state.node,
    key = JSON.stringify([node, app.id, app.runtime.release, host]);
  const saved = drafts.get(key);
  const best =
    zones
      .filter((zone) => host === zone || host.endsWith('.' + zone))
      .sort((a, b) => b.length - a.length)[0] || '';
  dialog(
    'Проверить DNS',
    html`<div class="col" id="dns-review">
      <b class="break">${host} · ${serverTitle(node)} · ${app.id}</b>
      <div class="grid2">
        ${field('dns_zone', 'Зона у провайдера', saved?.zone ?? best, { placeholder: 'example.org', autocomplete: 'off' })}
        ${field('dns_target', 'Ожидаемый публичный IP', saved?.target || '', { placeholder: 'Уточните у провайдера', autocomplete: 'off' })}
      </div>
      ${toggle('dns_proxy', 'Трафик идёт через внешний прокси или CDN', external || saved?.proxy)}
      <div class="col tight" data-dns-result aria-live="polite"></div>
      <div class="actions">
        ${button('dns-refresh', 'Проверить снова', { symbol: 'rotate' })}
        ${button('dns-https', 'Проверить HTTPS', { symbol: 'lock', disabled: true })}
        ${button('dns-application', 'К приложению', { id: app.id })}
      </div>
    </div>`,
  );
  const root = $('#dns-review');
  const view = {
    node,
    root,
    key,
    host,
    id: app.id,
    release: app.runtime.release,
    external,
    zone: root.querySelector('[name=dns_zone]'),
    target: root.querySelector('[name=dns_target]'),
    proxy: root.querySelector('[name=dns_proxy]'),
    manual: !!saved?.manual,
    generation: 0,
  };
  screens.set(root, view);
  root.addEventListener('input', ({ target }) => {
    if (target === view.target) view.manual = true;
    if (target === view.proxy && !view.manual)
      view.target.value =
        view.proxy.checked || view.external || view.result?.external
          ? ''
          : ipLiteral(view.result?.expected || '');
    drafts.set(key, {
      zone: view.zone.value,
      manual: view.manual,
      target: view.manual ? view.target.value : '',
      proxy: view.proxy.checked,
    });
    render(view);
  });
  return read(view);
}

function render(v) {
  const r = v.result,
    live = v.https;
  const name = providerName(v.host, v.zone.value),
    ip = ipLiteral(v.target.value);
  const proxied = v.proxy.checked || v.external || r?.external;
  const mode = dnsComparison(r, ip, proxied);
  const fieldRow = (label, value, type) =>
    html`<div class="spread wrap">
      <div class="col tight grow break"><small>${label}</small><code>${value || '—'}</code></div>
      ${button('copy-dns', type === 'name' ? 'Скопировать имя' : 'Скопировать значение', { id: type, disabled: !value })}
    </div>`;
  const route = r?.enabled === true && !r.pending;
  const open =
    route &&
    live?.tls &&
    live.http_status >= 200 &&
    live.http_status < 400 &&
    mode === 'match' &&
    ipLiteral(live.connected || '') === ip &&
    !live.local;
  paint(
    v.root.querySelector('[data-dns-result]'),
    html` ${fieldRow('Имя у провайдера', name, 'name')}
      <small
        >${!name ? 'Зона не соответствует этому домену.' : name === '@' ? 'Для корня укажите @ или оставьте поле пустым.' : v.zone.value ? 'Для поддомена укажите часть до зоны.' : 'Указано полное имя с точкой. Заполните зону для короткого имени.'}</small
      >
      ${fieldRow(ip ? 'Значение ' + (ip.includes(':') ? 'AAAA' : 'A') : 'Значение записи', ip, 'value')}
      ${v.target.value && !ip ? html`<small class="bad">Проверьте формат IPv4 или IPv6 без порта.</small>` : ''}
      <small
        >${ip && !v.manual && ip === r?.expected ? 'Узел сообщил адрес внешнего интерфейса. При NAT уточните адрес у провайдера.' : ip ? 'Адрес введён для сравнения и никуда не отправляется.' : ''}</small
      >
      <div class="box col tight break">
        <b>Ответ DNS</b>
        <small
          >${r ? dateAndSource(r) : v.loading ? 'Проверяем…' : 'Наблюдение недоступно. Проверьте подключение и версию агента.'}</small
        >
        <span>A · ${r?.a?.join(', ') || '—'}</span><span>AAAA · ${r?.aaaa?.join(', ') || '—'}</span>
        <small class="${mode === 'match' ? 'good' : 'gold'}">${notes[mode]}</small>
      </div>
      <div class="col tight">
        <span
          >Публикация ·
          ${r?.pending ? 'требуется проверка' : route ? (r.external ? 'внешний прокси' : 'маршрут включён') : r?.enabled === false ? 'маршрут выключен' : 'нет подтверждения'}</span
        >
        <span>HTTP · ${live?.http_status || 'нет ответа'}</span>
        <span
          >TLS ·
          ${live?.tls ? 'сертификат подтверждён' : live?.failed ? 'не подтверждён' : 'не проверен'}</span
        >
        ${live?.checked ? html`<small>Проверено ${stamp(live.checked)}${live.local ? ' · локальный маршрут' : live.connected ? ' · ' + live.connected : ''}</small>` : ''}
        ${
          open
            ? html`<a
                class="btn primary"
                href="https://${v.host}/"
                rel="noopener noreferrer"
                target="_blank"
                >Открыть сайт</a
              >`
            : live?.failed
              ? html`<small
                  >Проверьте публикацию, порт 443 и сертификат. Чтение DNS не запрашивает его
                  выпуск.</small
                >`
              : live?.http_status >= 400
                ? html`<small>Проверьте приложение, путь и журналы прокси.</small>`
                : ''
        }
      </div>`,
  );
  v.root.querySelector('[data-action=dns-https]').disabled = !route || v.loading || v.probing;
}
const dateAndSource = (r) => stamp(r.observed) + ' · ' + r.resolver;
async function read(v) {
  const ticket = ++v.generation;
  v.loading = true;
  v.https = v.result = null;
  if (!v.manual) v.target.value = '';
  v.probing = false;
  render(v);
  const data = await call(
    'domain-dns',
    { domain: v.host, id: v.id, release: v.release },
    undefined,
    v.node,
  ).catch(() => null);
  if (!current(v) || ticket !== v.generation) return;
  v.loading = false;
  if (
    data?.domain === v.host &&
    data.id === v.id &&
    data.release === v.release &&
    Array.isArray(data.a) &&
    Array.isArray(data.aaaa)
  ) {
    v.result = data;
    if (data.external) v.proxy.checked = true;
    if (!v.manual && !v.proxy.checked && !v.external && typeof data.expected === 'string')
      v.target.value = ipLiteral(data.expected);
  }
  render(v);
}
const context = (b) => screens.get(b.closest('#dns-review'));
on('dns-refresh', (_, b) => read(context(b)));
on('dns-application', (id) => {
  close();
  go('project', id);
});
on('dns-https', async (_, b) => {
  const v = context(b),
    ticket = ++v.generation;
  v.probing = true;
  render(v);
  const reply = await mutate(
    'domain-check',
    { domain: v.host, id: v.id, release: v.release, report: true },
    v.node,
  ).catch(() => ({ failed: true }));
  if (!current(v) || ticket !== v.generation) return;
  v.probing = false;
  v.https = { ...reply, checked: Math.floor(Date.now() / 1000) };
  render(v);
});
on('copy-dns', async (which, b) => {
  const v = context(b);
  const value = which === 'name' ? providerName(v.host, v.zone.value) : ipLiteral(v.target.value);
  if (!value || !current(v)) return;
  if (!navigator.clipboard) throw Error('Выделите значение и скопируйте вручную.');
  await navigator.clipboard.writeText(value);
  toast('Скопировано одно поле');
});
