import {
  html,
  icon,
  button,
  field,
  form,
  on,
  onForm,
  dialog,
  close,
  toast,
  confirmAction,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';

const local = (host) => ['localhost', '127.0.0.1', '[::1]'].includes(host);
const ipv4 = (host) =>
  /^(\d{1,3}\.){3}\d{1,3}$/.test(host) && host.split('.').every((n) => Number(n) <= 255);

// The container bridge is only an upstream. An agent has its own server IP.
export function addresses(p, host = location.hostname, here = state.node === 'local') {
  const values = p.domains.map((d) => 'https://' + d);
  if (p.publish) {
    const candidates = [
      here && !local(host) && (ipv4(host) || host.startsWith('[')) && host,
      ipv4(p.server_ip) && p.server_ip,
      here && host,
    ];
    for (const name of new Set(candidates.filter(Boolean))) {
      values.push('http://' + name + ':' + p.publish);
    }
  } else if (p.bind && here && local(host)) {
    values.push('http://127.0.0.1:' + p.bind);
  }
  return values;
}

export function serviceLink(p, compact = false) {
  const url = p.runtime.running && addresses(p)[0];
  if (!url) return '';
  return html`<a
    class="${compact ? 'icon' : 'btn'} service-link"
    href="${url}"
    target="_blank"
    rel="noopener noreferrer"
    aria-label="Открыть сервис"
    title="Открыть сервис · ${url}"
  >
    ${icon('external', 17)}${compact ? '' : 'Открыть сервис'}</a
  >`;
}

export function suggestedPort(port, method, bind) {
  const reserved = method === 'systemd' ? port : bind;
  return [port, 8080, 8081, 18080].find(
    (n) => n >= 1024 && n !== reserved && n !== 8731 && n !== 8732,
  );
}
export const publicationHint =
  'Любой, у кого есть доступ к IP и порту сервера, сможет открыть приложение. HTTP не шифрует трафик. Для входа по паролю используйте домен с HTTPS.';

export function publication(p) {
  if (!p.port)
    return html`<small>HTTP-порт не указан. Его можно задать в настройках запуска.</small>`;
  const urls = addresses(p);
  return html`<div class="col">
    ${
      urls.length
        ? urls.map((url) => {
            const { hostname, protocol } = new URL(url);
            const label =
              protocol === 'https:'
                ? 'Домен'
                : local(hostname)
                  ? 'На этом компьютере'
                  : ipv4(hostname) || hostname.startsWith('[')
                    ? 'IP сервера'
                    : 'Адрес сервера';
            return html`<div class="service-address">
              <small>${label}</small>
              ${
                p.runtime.running
                  ? html`<a class="break" href="${url}" target="_blank" rel="noopener noreferrer"
                      >${url}</a
                    >`
                  : html`<span class="break">${url} · остановлен</span>`
              }
            </div>`;
          })
        : html`<small
            >${p.publish ? 'Откройте IP этого сервера на порту ' + p.publish : 'Нет внешнего адреса. Опубликуйте порт или подключите домен.'}</small
          >`
    }
    ${p.publish ? html`<small>${p.runtime.running ? 'HTTP без шифрования · порт ' + p.publish + ' открыт на всех сетевых интерфейсах.' : 'Порт ' + p.publish + ' откроется при запуске.'}</small>` : ''}
    <div class="actions">
      ${button('publish-port', p.publish ? 'Изменить порт' : 'Опубликовать порт', { id: p.id, symbol: 'net' })}
      ${p.publish ? button('unpublish-port', 'Закрыть порт', { id: p.id, kind: 'danger' }) : ''}
      ${button('go', 'Домены', { id: 'domains', symbol: 'domains' })}
    </div>
  </div>`;
}

on('publish-port', async (id, el) => {
  const p = (await call('projects')).find((item) => item.id === id);
  if (!el.isConnected) return;
  if (!p?.port) throw Error('Проверьте порт приложения в настройках запуска.');
  dialog(
    'Доступ по IP · ' + id,
    form(
      'publication',
      html`
        ${field(
          'publish',
          'Внешний порт сервера',
          p.publish || suggestedPort(p.port, p.method, p.bind),
          { type: 'number', min: 1024, max: 65535, required: true },
        )}
        <small>${publicationHint}</small>
        <small
          >Приложение продолжит работать на внутреннем порту ${p.port}. Правила сети и брандмауэра
          не изменятся.</small
        >
      `,
      p.publish ? 'Изменить порт' : 'Опубликовать порт',
      id,
    ),
  );
});
onForm('publication', async (data, f, id) => {
  const publish = Number(data.publish);
  const updated = await mutate('bind-domains', { id, publish });
  if (updated.publish !== publish) throw Error('Обновите Arivo на сервере приложения.');
  close();
  toast('Опубликован HTTP-порт ' + publish);
  refresh();
});
on('unpublish-port', (id) =>
  confirmAction(
    'Закрыть порт · ' + id + '?',
    'Ссылки по IP и порту перестанут работать. Приложение и его домены останутся доступными внутри настроенных сетей.',
    'Закрыть порт',
    async () => {
      await mutate('bind-domains', { id, publish: 0 });
      toast('Порт закрыт');
      refresh();
    },
  ),
);
