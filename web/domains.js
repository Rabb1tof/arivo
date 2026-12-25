import {
  $,
  html,
  paint,
  form,
  field,
  select,
  on,
  onForm,
  onChange,
  button,
  iconButton,
  primary,
  heading,
  card,
  confirmAction,
  dialog,
  close,
  toast,
  empty,
  facts,
} from './components.js';
import { state, call, mutate, refresh, panel } from './client.js';

let items = [],
  routes = [];
function proxyExamples(r) {
  const routes = Object.entries(r.paths || {}).sort(([a], [b]) => b.length - a.length);
  const caddy = [r.host + ' {', '  route {'];
  const nginx = [];
  const target = (path, address) => {
    nginx.push(
      'location ' + path + ' {',
      '  proxy_http_version 1.1;',
      '  proxy_set_header Host $host;',
      '  proxy_set_header X-Forwarded-Proto $scheme;',
      '  proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;',
      '  proxy_set_header Upgrade $http_upgrade;',
      '  proxy_set_header Connection "upgrade";',
      '  proxy_pass http://' + address + ';',
      '}',
    );
  };
  for (const [index, [prefix, address]] of routes.entries()) {
    caddy.push(
      '    @path' + index + ' path ' + prefix + ' ' + prefix + '/*',
      '    reverse_proxy @path' + index + ' ' + address,
    );
    target('= ' + prefix, address);
    target('^~ ' + prefix + '/', address);
  }
  caddy.push('    reverse_proxy ' + r.target, '  }', '}');
  target('/', r.target);
  return { caddy: caddy.join('\n'), nginx: nginx.join('\n') };
}
const manual = (r) => {
  const config = proxyExamples(r);
  return html`<details>
    <summary class="tipSummary">Внешний прокси · конфигурация</summary>
    <div class="col">
      <h3>Caddy</h3>
      <pre>${config.caddy}</pre>
      <h3>Nginx · внутри существующего server</h3>
      <pre>${config.nginx}</pre>
    </div>
  </details>`;
};
const list = () =>
  html`<section class="card pad">
    ${
      routes.length
        ? routes.map(
            (r) =>
              html`<div class="list-row">
                <div class="grow">
                  <b class="break">${r.host}</b
                  ><small class="trunc">${r.instance} · внутренний адрес ${r.target}</small>
                  ${Object.entries(r.paths || {}).map(([prefix, target]) => html`<small class="break">${prefix} → ${target}</small>`)}
                  ${r.external ? manual(r) : html`<small class="${r.enabled ? 'good' : 'muted'}">${r.enabled ? 'Маршрут включён' : 'Инстанс остановлен'}</small>`}
                  <div class="check-result"></div>
                </div>
                <div class="actions">
                  ${button('verify-domain', 'Проверить HTTPS', { id: r.host, symbol: 'lock', disabled: !r.enabled })}
                  ${iconButton('edit-domain', 'Изменить домен', 'settings', r.host)}
                  ${iconButton('unlink', 'Отвязать домен', 'close', r.host)}
                </div>
              </div>`,
          )
        : empty('К этому серверу ещё не привязаны домены.')
    }
  </section>`;
export async function domains(signal) {
  [items, routes] = await Promise.all([call('projects', {}, signal), call('domains', {}, signal)]);
  return {
    view: html`${heading('Маршруты', primary('bind', 'Привязать домен', 'plus'), 'Укажите A или AAAA для сервера. Если на портах 80 и 443 уже работает ваш прокси, используйте готовый маршрут без изменения других сайтов.')}
    ${list()}
    ${card('Поддомены по умолчанию', zoneForm(), '', 'Arivo предлагает адрес при создании инстанса. Любой адрес можно изменить или оставить пустым.')} `,
  };
}
export const zoneForm = () =>
  form(
    'zone',
    field('zone', 'Зона поддоменов', state.settings.zone || '', { placeholder: 'example.org' }),
  );
onForm('zone', async (data) => {
  const zone = data.zone.trim().toLowerCase();
  if (zone && !/^(?:[a-z0-9][a-z0-9-]*\.)+[a-z0-9-]+$/.test(zone))
    throw Error('Введите доменное имя без схемы и порта.');
  state.settings = await panel('save-settings', { ...state.settings, zone });
  toast('Настройки сохранены');
});
function suggest(id) {
  const [name, instance] = id.split(':');
  return state.settings.zone
    ? name + (instance === 'prod' ? '' : '-' + instance) + '.' + state.settings.zone
    : '';
}
function edit(host) {
  const selected = routes.find((r) => r.host === host);
  const projects = items.filter((p) => p.port && (!selected || p.id === selected.instance));
  if (!projects.length) {
    dialog(
      'Привязать домен',
      empty(
        'Нужен запущенный проект с HTTP-портом.',
        button('go', 'К проектам', { id: 'projects' }),
      ),
    );
    return;
  }
  dialog(
    host ? 'Изменить домен' : 'Привязать домен',
    form(
      'bind-domain',
      html`
        ${select(
          'id',
          'Инстанс',
          projects.map((p) => [p.id, p.project + ' · ' + p.instance]),
          selected?.instance || projects[0].id,
          'host-project',
        )}
        ${field('host', 'Домен', host || suggest(projects[0].id), { placeholder: 'api.example.org', required: true })}
        <p>Если порты свободны, Arivo подключит Caddy и запустит выдачу сертификата.</p>
      `,
      'Сохранить',
      host,
    ),
  );
}
on('bind', () => edit(''));
on('edit-domain', edit);
onChange('host-project', (v, b) => {
  b.form.elements.host.value = suggest(v);
});
onForm('bind-domain', async ({ id, host }, f, old) => {
  const p = items.find((v) => v.id === id);
  await mutate('bind-domains', {
    id,
    domains: [...p.domains.filter((d) => d !== old), host.trim().toLowerCase()],
  });
  close();
  refresh();
});
on('unlink', (host) => {
  const p = items.find((v) => v.domains.includes(host));
  confirmAction(
    'Отвязать ' + host + '?',
    'Для этого адреса будет снят маршрут. Инстанс продолжит работу.',
    'Отвязать',
    async () => {
      await mutate('bind-domains', { id: p.id, domains: p.domains.filter((d) => d !== host) });
      refresh();
    },
  );
});
on('verify-domain', async (host, b) => {
  const root = b.closest('.list-row').querySelector('.check-result');
  try {
    const r = await mutate('domain-check', { domain: host });
    root.textContent =
      r.addresses.join(', ') +
      ' · ' +
      (r.tls ? 'HTTPS · HTTP ' + r.http_status : 'HTTPS ещё недоступен');
  } catch (e) {
    root.textContent = e.message;
  }
});
