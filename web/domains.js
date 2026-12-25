import {
  $,
  html,
  paint,
  form,
  field,
  toggle,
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
import { submitTask } from './deployments.js';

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
                  <b class="break"
                    >${r.enabled ? html`<a href="https://${r.host}" target="_blank" rel="noopener noreferrer">${r.host}</a>` : r.host}</b
                  >
                  <small class="break"
                    >${r.instance} ·
                    ${r.redirect_to ? 'Перенаправление → ' + r.redirect_to : items.find((p) => p.id === r.instance)?.domains[0] === r.host ? 'Основной домен' : 'Дополнительный домен'}</small
                  >
                  ${!r.redirect_to ? html`<small class="trunc">Внутренний адрес ${r.target}</small>` : ''}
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
// Both the deploy form and the route dialog keep the first name as the
// canonical URL. Comma-separated input still works for pasted lists.
function aliasField(value) {
  return html`<div class="alias-row">
    ${field('alias', 'Дополнительный домен', value, { placeholder: 'www.example.org', maxLength: 253 })}
    <div class="actions">
      ${button('primary-name', 'Сделать основным', { kind: 'small' })}
      ${iconButton('drop-name', 'Убрать домен', 'close')}
    </div>
  </div>`;
}
export function domainEditor(name, names, redirect = false, external = false) {
  const agent = state.nodes.find((n) => n.id === state.node);
  const oldAgent = state.node !== 'local' && /^0\.1\.[0-4](?:$|[-+])/.test(agent?.version);
  return html`<div class="domain-editor">
    ${field(name, 'Основной домен', names[0] || '', {
      placeholder: name === 'host' ? 'example.org' : 'Без домена',
      required: name === 'host',
    })}
    <div class="alias-fields">${names.slice(1).map(aliasField)}</div>
    <div class="actions">
      ${button('add-name', 'Добавить домен', { symbol: 'plus', disabled: names.length >= 16 })}
    </div>
    <div class="domain-redirect" ${names.length < 2 ? 'hidden' : ''}>
      ${
        oldAgent
          ? html`<small>Для перенаправления обновите агент до версии 0.1.5 или новее.</small>`
          : external
            ? html`<small>Перенаправление настраивается во внешнем прокси.</small>`
            : html`${toggle('redirect_aliases', 'Перенаправлять на основной домен', redirect)}
                <small
                  >Без перенаправления каждый адрес открывается отдельно. При перенаправлении
                  сохраняются путь и параметры ссылки.</small
                >`
      }
    </div>
  </div>`;
}
function namesIn(root) {
  return Array.from(root.querySelectorAll('input[type=text]')).flatMap((input) =>
    input.value
      .split(',')
      .map((name) => name.trim().toLowerCase())
      .filter(Boolean),
  );
}
export function domainValues(f) {
  const root = f.querySelector('.domain-editor');
  const domains = namesIn(root);
  if (new Set(domains).size !== domains.length) throw Error('Один и тот же домен указан дважды.');
  if (domains.length > 16) throw Error('К одному инстансу можно подключить до 16 доменов.');
  if (domains.length && !root.querySelector('input').value.trim())
    throw Error('Укажите основной домен или выберите его из списка.');
  return {
    domains,
    redirect_aliases: domains.length > 1 && !!f.elements.redirect_aliases?.checked,
  };
}
function syncNames(root) {
  const inputs = root.querySelectorAll('input[type=text]');
  const multiple = inputs.length > 1 || namesIn(root).length > 1;
  root.querySelector('[data-action=add-name]').disabled = inputs.length >= 16;
  root.querySelector('.domain-redirect').hidden = !multiple;
  if (!multiple && root.querySelector('.switch')) root.querySelector('.switch').checked = false;
  inputs[0].required = inputs[0].name === 'host' || namesIn(root).length > 0;
}
document.addEventListener('input', (e) => {
  const root = e.target.closest('.domain-editor');
  if (root) {
    syncNames(root);
    const error = root.closest('form[data-form=bind-domain]')?.querySelector('[role=alert]');
    if (error) error.textContent = '';
  }
});
on('add-name', (_, b) => {
  const root = b.closest('.domain-editor');
  const row = document.createElement('div');
  paint(row, aliasField(''));
  root.querySelector('.alias-fields').append(row.firstElementChild);
  syncNames(root);
  root.querySelector('.alias-row:last-child input').focus();
});
on('drop-name', (_, b) => {
  const root = b.closest('.domain-editor');
  b.closest('.alias-row').remove();
  root.querySelector('input').dispatchEvent(new Event('input', { bubbles: true }));
  root.querySelector('[data-action=add-name]').focus();
});
on('primary-name', (_, b) => {
  const first = b.closest('.domain-editor').querySelector('input');
  const alias = b.closest('.alias-row').querySelector('input');
  if (!alias.value.trim()) return alias.focus();
  [first.value, alias.value] = [alias.value.trim().toLowerCase(), first.value.trim().toLowerCase()];
  first.dispatchEvent(new Event('input', { bubbles: true }));
  first.focus();
});
function routeFields(id, add) {
  const p = items.find((item) => item.id === id);
  const names = p.domains.length ? [...p.domains] : [suggest(id)];
  if (add && p.domains.length && names.length < 16) names.push('');
  return domainEditor(
    'host',
    names,
    p.redirect_aliases,
    routes.some((r) => r.instance === id && r.external),
  );
}

function edit(host, instance) {
  const selected = instance || routes.find((r) => r.host === host)?.instance;
  const projects = items.filter((p) => p.port && (!selected || p.id === selected));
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
    selected ? 'Домены инстанса' : 'Привязать домен',
    form(
      'bind-domain',
      html`
        ${select(
          'id',
          'Инстанс',
          projects.map((p) => [p.id, p.project + ' · ' + p.instance]),
          selected || projects[0].id,
          'host-project',
        )}
        <div class="route-fields">${routeFields(selected || projects[0].id, !selected)}</div>
        <p>Если порты свободны, Arivo подключит Caddy и запустит выдачу сертификата.</p>
      `,
      'Сохранить',
      host,
    ),
  );
}
on('bind', () => edit(''));
on('edit-domain', (host) => edit(host));
on('instance-domains', async (id, b) => {
  const [projects, addresses] = await Promise.all([call('projects'), call('domains')]);
  if (!b.isConnected) return;
  items = projects;
  routes = addresses;
  edit('', id);
});
onChange('host-project', (v, b) => {
  paint(b.form.querySelector('.route-fields'), routeFields(v, true));
});
onForm('bind-domain', async ({ id }, f) => {
  const names = domainValues(f);
  if (!names.domains.length) throw Error('Укажите основной домен.');
  const project = items.find((item) => item.id === id);
  if (!project) throw Error('Инстанс больше недоступен.');
  const button = f.querySelector('button[type=submit]');
  button.disabled = true;
  button.textContent = 'Сохраняем адреса…';
  try {
    await submitTask('bind-domains', { id, ...names }, project);
  } finally {
    button.disabled = false;
    button.textContent = 'Сохранить';
  }
  if (!f.isConnected) return;
  toast('Домены сохранены без пересборки');
  close();
  refresh();
});
on('unlink', (host) => {
  const p = items.find((v) => v.domains.includes(host));
  confirmAction(
    'Отвязать ' + host + '?',
    p.domains[0] === host && p.domains.length > 1
      ? 'Основным станет ' + p.domains[1] + '. Остальные адреса продолжат работать.'
      : 'Для этого адреса будет снят маршрут. Инстанс продолжит работу.',
    'Отвязать',
    async () => {
      await submitTask(
        'bind-domains',
        { id: p.id, domains: p.domains.filter((d) => d !== host) },
        p,
      );
      refresh();
    },
  );
});
on('verify-domain', async (host, b) => {
  const root = b.closest('.list-row').querySelector('.check-result');
  root.textContent = 'Проверяем сертификат и ответ сервера…';
  try {
    const r = await mutate('domain-check', { domain: host });
    root.textContent =
      (r.local
        ? 'Сертификат Caddy на сервере действителен. На устройстве нужны запись в hosts и доверие к локальному центру'
        : r.addresses.join(', ')) +
      ' · ' +
      (r.tls ? 'HTTPS · HTTP ' + r.http_status : 'HTTPS ещё недоступен');
  } catch (e) {
    root.textContent = e.message;
  }
});
