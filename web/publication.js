import { instanceState } from './instance-state.js';
import { serverProxy } from './proxy.js';
import { privateDns, headscale } from './network-templates.js';
import { fixedPrimary } from './domain-policy.js';
import {
  html,
  icon,
  button,
  field,
  form,
  on,
  onForm,
  onChange,
  help,
  toggle,
  paint,
  dialog,
  close,
  toast,
  confirmAction,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';
import { submitTask } from './deployments.js';
import { portButton } from './firewall.js';
import { templateAccess } from './templates.js';
export const directPort = (port, bind = 0) => bind || (port && port < 1024 ? 18000 + port : port);
export const directHint =
  'В режиме без прокси порт открывается на самом сервере. С другого компьютера используйте SSH-туннель или включите прямой доступ. Для доменов и автоматического HTTPS выберите Caddy или Traefik.';
export function editRevision(project) {
  // A pre-0.18 agent lacks the executor-side token. Recheck all displayed
  // bindings before submission without sending unsupported fields to it.
  return (
    project.config_version ||
    JSON.stringify([
      project.runtime?.release,
      project.domains,
      !!project.redirect_aliases,
      project.port,
      project.bind,
      project.publish,
      !!project.direct_public,
      !!project.direct,
      project.paths,
      project.ports,
      project.dns,
    ])
  );
}
export const directLegacyHint =
  'Старый агент не умеет сверять состояние в момент изменения. Если к этому моменту приложение работает, оно может перезапуститься сразу. Для полной проверки обновите агент.';
export function expectedBinding(p, direct = false) {
  if (!p.config_version) return {};
  return {
    expected_config: p.config_version,
    ...(direct ? { direct_running: p.runtime.running } : {}),
  };
}

// A port change without a reverse proxy may stop and recreate the process.
// Old agents can only be checked from the client, so re-read the mode too.
export async function verifyDirectBinding(p, opened, node) {
  const running = instanceState(p);
  if (!['running', 'stopped'].includes(running))
    throw Error('Состояние инстанса не подтверждено. Обновите страницу и повторите проверку.');
  if (running !== opened)
    throw Error(
      'Состояние инстанса изменилось. Обновите страницу и заново проверьте условия перезапуска.',
    );
  const proxy = await serverProxy(undefined, node);
  if (
    proxy?.engine !== 'none' ||
    proxy.managed === false ||
    proxy.pending ||
    proxy.transition?.state === 'running'
  )
    throw Error(
      'Режим сети изменился или ожидает подтверждения. Сначала проверьте настройки прокси.',
    );
}
export function directRisk(method) {
  return (
    'Доступ по IPv4 без прокси. HTTP не шифруется. Любой, кто может подключиться к порту, попадёт в приложение. ' +
    (method === 'systemd'
      ? 'Приложение должно поддерживать HOST и PORT.'
      : 'Docker может открыть порт в обход UFW.')
  );
}
const cookieHint =
  'Прямое соединение обходит фильтры. На одном имени или IP браузер может отправить cookie панели приложению на другом порту. Для недоверенного приложения используйте отдельное имя или профиль браузера.';

function portRequest(f) {
  const c = f.elements;
  const method = c.method?.value || f.dataset.method;
  return {
    id: f.projectId || f.dataset.id || '',
    port: Number(c.publish.value),
    preferred: Number(c.port?.value || f.dataset.internal || 0),
    local: f.direct
      ? 0
      : Number(method === 'systemd' ? c.port?.value || f.dataset.internal : c.bind?.value || 0),
  };
}
async function probe(f, request) {
  if (request.local && request.port === request.local)
    return {
      available: false,
      message: 'Внешний и локальный порт сервера должны отличаться.',
      suggestion: suggestedPort(request.preferred, f.elements.method?.value, request.local),
    };
  return mutate('port-status', request, f.targetNode);
}
export function checkPort(f) {
  const field = f.elements.publish,
    box = f.querySelector('.port-status');
  const req = portRequest(f);
  const key = field.disabled ? '' : JSON.stringify([f.targetNode, req]);
  if (f.portKey === key) return;
  f.portKey = key;
  clearTimeout(f.portTimer);
  field.removeAttribute('aria-invalid');
  box.replaceChildren();
  if (!key || !field.value || !field.validity.valid) return;
  box.textContent = 'Проверяем доступность порта…';
  f.portTimer = setTimeout(async () => {
    if (!f.isConnected) return;
    try {
      const r = await probe(f, req);
      if (f.portKey !== key || !f.isConnected) return;
      if (r.available) paint(box, html`<small class="good">Порт ${req.port} доступен</small>`);
      else {
        field.setAttribute('aria-invalid', 'true');
        paint(
          box,
          html`<span class="bad">${r.message}</span>
            ${r.suggestion ? button('use-port', 'Выбрать ' + r.suggestion, { id: r.suggestion }) : ''}`,
        );
      }
    } catch {
      if (f.portKey === key) box.textContent = 'Перепроверим порт при сохранении.';
    }
  }, 320);
}
export async function validatePort(f) {
  const input = f.elements.publish;
  if (input.disabled || !input.value) return;
  const request = portRequest(f);
  const node = f.targetNode;
  const result = await probe(f, request);
  if (
    !f.isConnected ||
    f.targetNode !== node ||
    JSON.stringify(request) !== JSON.stringify(portRequest(f))
  )
    throw Error('Порт изменился. Проверьте настройки.');
  if (!result.available) {
    input.focus();
    throw Error(result.message);
  }
}
on('use-port', (value, b) => {
  const input = b.form.elements.publish;
  input.value = value;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
});

const local = (host) => ['localhost', '127.0.0.1', '[::1]'].includes(host);
const ipv4 = (host) =>
  /^(\d{1,3}\.){3}\d{1,3}$/.test(host) && host.split('.').every((n) => Number(n) <= 255);

// The container bridge is only an upstream. An agent has its own server IP.
export function addresses(p, host = location.hostname, here = state.node === 'local') {
  const values = p.domains.map((d) => 'https://' + d);
  if (p.publish) {
    const candidates = [
      here && !local(host) && (ipv4(host) || (!p.direct_public && host.startsWith('['))) && host,
      ipv4(p.server_ip) && p.server_ip,
      here && (!p.direct_public || local(host)) && host,
    ];
    for (const name of new Set(candidates.filter(Boolean))) {
      values.push('http://' + name + ':' + p.publish);
    }
  } else if (p.direct && p.local_port && here && local(host)) {
    values.push(
      'http://' + (host === 'localhost' ? '127.0.0.1' : 'localhost') + ':' + p.local_port,
    );
  } else if (p.bind && here && local(host)) {
    values.push('http://127.0.0.1:' + p.bind);
  }
  return values;
}

export function serviceLink(p, compact = false) {
  const url = instanceState(p) === 'running' && addresses(p)[0];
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

function directAccess(p, canEdit) {
  const localPort = p.local_port || p.bind || (p.method === 'systemd' ? p.port : 0);
  const localLabel = localPort ? 'localhost:' + localPort : '';
  const published = !!p.direct_public;
  const url = addresses(p).find((a) => !local(new URL(a).hostname));
  const openLocal = !published && addresses(p)[0];
  return html`<div
    class="col"
    data-direct-access
    data-binding-node="${state.node}"
    data-binding-version="${editRevision(p)}"
    data-direct-state="${instanceState(p)}"
    data-legacy="${String(!p.config_version)}"
  >
    <div class="spread wrap">
      <b>${published ? 'Прямой доступ' : 'Только на сервере'}</b>
      ${help(directHint + ' ' + cookieHint, 'Как работает прямой доступ')}
    </div>
    ${
      localLabel
        ? html`<div class="service-address">
            <small>На сервере</small>
            ${p.runtime.running && openLocal ? html`<a href="${openLocal}" target="_blank" rel="noopener noreferrer">${localLabel}</a>` : html`<code>${localLabel}</code>`}
            ${p.runtime.running ? '' : html`<small>Порт зарезервирован до запуска</small>`}
          </div>`
        : html`<div class="row">
            <small>Внутренняя сеть Docker</small>
            ${canEdit ? button('bind-local', 'Привязать localhost', { id: p.id }) : ''}
          </div>`
    }
    ${
      published
        ? html`<div class="service-address">
            <small>IP сервера</small> ${
              p.runtime.running && url
                ? html`<a class="break" href="${url}" target="_blank" rel="noopener noreferrer"
                    >${url}</a
                  >`
                : html`<code
                    >${url || 'Порт ' + p.publish}${p.runtime.running ? '' : ' · при запуске'}</code
                  >`
            }
          </div>`
        : ''
    }
    ${toggle('direct-access', 'Прямой доступ по IP', published, 'direct-access', p.id, !canEdit)}
    ${published ? html`<small class="warn">${directRisk(p.method)}</small>` : ''}
    <div class="actions">
      ${published && canEdit && p.method !== 'systemd' ? button('publish-port', 'Изменить порт', { id: p.id, symbol: 'net' }) : ''}
      ${published && canEdit && p.method === 'systemd' ? portButton(p.id) : ''}
      ${button('go', 'Порты сервера', { id: 'ports', symbol: 'net' })}
    </div>
  </div>`;
}

export function unlinkButton(p, host) {
  if (fixedPrimary(p, host))
    return html`<span class="row g6">
      ${button('redeploy', 'Настройки запуска', { id: p.id, kind: 'small' })}
      ${help(p.template === 'headscale' ? 'Headscale использует один домен HTTPS. Чтобы заменить его, откройте настройки запуска.' : 'Основной домен записан в настройках приложения. Чтобы изменить его, откройте настройки запуска и разверните инстанс заново. Дополнительные домены можно отвязать отдельно.', 'Почему нельзя отвязать основной домен')}
    </span>`;
  return button('unlink', 'Отвязать', { id: host, title: 'Отвязать ' + host });
}

function addressRow(p, url, canEdit) {
  const { hostname, protocol } = new URL(url);
  const domain = protocol === 'https:';
  const label = domain
    ? p.domains[0] === hostname
      ? 'Основной домен'
      : p.redirect_aliases
        ? 'Переход на ' + p.domains[0]
        : 'Дополнительный домен'
    : local(hostname)
      ? 'На этом компьютере'
      : ipv4(hostname) || hostname.startsWith('[')
        ? 'IP сервера'
        : 'Адрес сервера';
  return html`<div class="service-address">
    <div class="service-link-text">
      <small class="break">${label}</small>
      ${
        p.runtime.running
          ? html`<a class="break" href="${url}" target="_blank" rel="noopener noreferrer"
              >${url}</a
            >`
          : html`<span class="break">${url} · остановлен</span>`
      }
    </div>
    ${domain && canEdit ? unlinkButton(p, hostname) : ''}
  </div>`;
}

export function publication(p, direct = false, canEdit = true) {
  const current = instanceState(p);
  if (current === 'recovery' || current === 'unknown') {
    const saved = addresses(p);
    return html`<div
      class="col"
      data-instance-domains="${p.domains.join(' ')}"
      data-binding-node="${state.node}"
      data-binding-version="${editRevision(p)}"
    >
      <small
        >${current === 'recovery' ? 'Доступ не подтверждён. Сначала сверьте инстанс.' : 'Сервер пока не подтвердил доступность приложения.'}</small
      >
      ${saved.map((url) => html`<code class="break">${url}</code>`)}
    </div>`;
  }
  if (p.template === 'adguard-home') return privateDns(p, canEdit);
  if (p.template === 'headscale') return headscale(p, canEdit);
  if (!p.port && p.template && p.ports?.length) return templateAccess(p, canEdit);
  if (
    [
      'adminer',
      'wg-easy',
      'amneziawg',
      '3x-ui',
      'n8n',
      'gitea',
      'nextcloud',
      'vaultwarden',
    ].includes(p.template)
  ) {
    const localPort = p.local_port || p.bind;
    return html`<div
      class="col"
      data-instance-domains="${p.domains.join(' ')}"
      data-binding-node="${state.node}"
      data-binding-version="${editRevision(p)}"
    >
      ${addresses(p).map((url) => addressRow(p, url, canEdit))}
      ${
        localPort
          ? html`<small
                >Для локального входа используйте SSH-туннель и откройте
                http://localhost:${localPort}</small
              >
              <code class="break"
                >ssh -N -L 127.0.0.1:${localPort}:127.0.0.1:${localPort} user@server</code
              >`
          : ''
      }
      ${canEdit && (!p.domains.length || !fixedPrimary(p, p.domains[0])) ? button('redeploy', 'Настроить доступ', { id: p.id, symbol: 'settings' }) : ''}
    </div>`;
  }
  if (!p.port)
    return html`<small>HTTP-порт не указан. Его можно задать в настройках запуска.</small>`;
  if (direct) return directAccess(p, canEdit);
  const urls = addresses(p);
  return html`<div
    class="col"
    data-instance-domains="${p.domains.join(' ')}"
    data-binding-node="${state.node}"
    data-binding-version="${editRevision(p)}"
  >
    ${
      urls.length
        ? urls.map((url) => addressRow(p, url, canEdit))
        : p.bind && !p.publish
          ? html`<small>Откройте http://localhost:${p.bind} через SSH-туннель</small>
              <code class="break"
                >ssh -N -L 127.0.0.1:${p.bind}:127.0.0.1:${p.bind} user@server</code
              >`
          : html`<small
              >${p.publish ? 'Откройте IP этого сервера на порту ' + p.publish : 'Нет внешнего адреса. Опубликуйте порт или подключите домен.'}</small
            >`
    }
    ${p.publish ? html`<small>${p.runtime.running ? 'HTTP без шифрования · порт ' + p.publish + ' открыт на всех сетевых интерфейсах.' : 'Порт ' + p.publish + ' откроется при запуске.'}</small>` : ''}
    ${
      canEdit
        ? html`<div class="actions">
            ${button('publish-port', p.publish ? 'Изменить порт' : 'Опубликовать порт', { id: p.id, symbol: 'net' })}
            ${p.publish ? button('unpublish-port', 'Закрыть порт', { id: p.id, kind: 'danger' }) : ''}
            ${button('instance-domains', p.domains.length ? 'Настроить домены' : 'Привязать домен', { id: p.id, symbol: 'domains' })}
            ${p.runtime.running && (p.publish || p.domains.some((d) => !d.endsWith('.test'))) ? portButton(p.id) : ''}
          </div>`
        : ''
    }
  </div>`;
}

function bindingSource(el) {
  const box = el.closest('[data-binding-version]');
  if (
    !box ||
    box.dataset.bindingNode !== state.node ||
    !el.isConnected ||
    el.closest('#view[aria-busy]')
  )
    throw Error('Сервер изменился. Откройте настройки заново.');
  return {
    node: state.node,
    revision: box.dataset.bindingVersion,
    directState: box.dataset.directState,
    legacy: box.dataset.legacy === 'true',
    el,
  };
}
function activeBinding(source, control) {
  return (
    source.node === state.node &&
    source.el.isConnected &&
    !source.el.closest('#view[aria-busy]') &&
    (!control || (!!control.closest('dialog[open]') && control.isConnected))
  );
}
async function currentBinding(id, source, control) {
  if (!activeBinding(source, control)) return;
  const p = (await call('projects', {}, undefined, source.node)).find((item) => item.id === id);
  if (!activeBinding(source, control)) return;
  if (!p || editRevision(p) !== source.revision || instanceState(p) === 'recovery')
    throw Error('Адреса инстанса изменились. Обновите страницу и проверьте порты заново.');
  if (source.directState) {
    await verifyDirectBinding(p, source.directState, source.node);
    if (!activeBinding(source, control)) return;
  }
  return p;
}
on('bind-local', (id, el) => unpublish(id, el, true, true));
onChange('direct-access', (_, el, id) => {
  const enable = el.checked;
  el.checked = !enable;
  return enable ? publish(id, el, true) : unpublish(id, el, true);
});
on('publish-port', (id, el) => publish(id, el, !!el.closest('[data-direct-access]')));
async function publish(id, el, direct) {
  const source = bindingSource(el);
  const p = await currentBinding(id, source);
  if (!p || document.querySelector('#modal').open) return;
  if (!p?.port) throw Error('Проверьте порт приложения в настройках запуска.');
  if (
    direct &&
    !!p.publish !==
      !!el.closest('[data-direct-access]')?.querySelector('[name=direct-access]')?.checked
  )
    throw Error('Адрес изменился. Обновите страницу.');
  const native = direct && p.method === 'systemd';
  dialog(
    (direct ? 'Прямой доступ по IP · ' : 'Доступ по IP · ') + id,
    form(
      'publication',
      html`
        ${field(
          'publish',
          'Внешний порт сервера',
          p.publish ||
            (direct ? directPort(p.port, p.bind) : suggestedPort(p.port, p.method, p.bind)),
          {
            type: 'number',
            min: 1024,
            max: 65535,
            required: true,
            readonly: native,
            hint: native
              ? 'Служба слушает один порт. Изменить его можно в настройках запуска.'
              : 'Порт приложения внутри контейнера или службы сохраняется. Правила сети провайдера проверяйте отдельно.',
          },
        )}
        <div class="port-status" role="status"></div>
        <div class="warn">${direct ? directRisk(p.method) : publicationHint}</div>
        ${
          direct
            ? html`<div class="row">
                  <b
                    >${p.runtime.running ? 'Порт откроется сразу. Инстанс перезапустится без пересборки.' : 'Порт откроется при запуске.'}</b
                  >${help(cookieHint, 'Фильтрация и cookie')}
                </div>
                ${source.legacy ? html`<small class="warn">${directLegacyHint}</small>` : ''}`
            : ''
        }
      `,
      p.publish ? 'Изменить порт' : 'Опубликовать порт',
      id,
    ),
  );
  const f = document.querySelector('[data-form=publication]');
  f.direct = direct;
  f.bindingSource = source;
  f.targetNode = source.node;
  f.original = p;
  f.dataset.internal = p.port;
  f.dataset.method = p.method;
  f.oninput = () => checkPort(f);
  checkPort(f);
}
onForm('publication', async (data, f, id) => {
  const publish = Number(data.publish);
  const submit = f.querySelector('[type=submit]');
  const original = submit.textContent;
  submit.textContent = 'Сохраняем адрес…';
  submit.disabled = true;
  try {
    await validatePort(f);
    const source = f.bindingSource;
    const project = await currentBinding(id, source, f);
    if (!project) return;
    if (publish !== Number(f.elements.publish.value))
      throw Error('Порт изменился. Проверьте настройки.');
    const updated = await submitTask(
      'bind-domains',
      {
        id,
        publish,
        ...expectedBinding(f.original, f.direct),
        ...(f.direct ? { direct_public: true } : {}),
      },
      { id, method: f.dataset.method },
      source.node,
    );
    if (!activeBinding(source, f)) return;
    if (updated.publish !== publish) throw Error('Обновите Arivo на сервере приложения.');
    close();
    toast(
      updated.runtime.running
        ? 'Опубликован HTTP-порт ' + publish
        : 'Порт ' + publish + ' откроется при запуске инстанса',
    );
    refresh();
  } finally {
    submit.textContent = original;
    submit.disabled = false;
  }
});
on('unpublish-port', (id, el) => unpublish(id, el, false));
function unpublish(id, el, direct, localOnly = false) {
  const source = bindingSource(el);
  const message = localOnly
    ? 'Arivo привяжет localhost с тем же релизом и откроет порт только на этом сервере.'
    : direct
      ? 'Подключения с других устройств перестанут работать. Локальный порт останется доступен на сервере.'
      : 'Ссылки по IP и порту перестанут работать. Приложение и его домены останутся доступными внутри настроенных сетей.';
  const effect =
    source.directState === 'running'
      ? 'Запущенный инстанс перезапустится без пересборки.'
      : 'Инстанс останется остановленным.';
  confirmAction(
    localOnly ? 'Привязать localhost?' : 'Закрыть порт · ' + id + '?',
    direct ? message + ' ' + (source.legacy ? directLegacyHint : effect) : message,
    localOnly ? 'Привязать' : 'Закрыть порт',
    async () => {
      const project = await currentBinding(id, source, confirm);
      if (!project) return;
      await submitTask(
        'bind-domains',
        { id, publish: 0, ...expectedBinding(project, direct) },
        { id, method: 'HTTP' },
        source.node,
      );
      if (!activeBinding(source, confirm)) return;
      toast(
        localOnly
          ? 'Локальный порт сохранён'
          : direct
            ? 'Прямой доступ по IP закрыт'
            : 'Порт закрыт',
      );
      refresh();
    },
    localOnly ? 'primary' : 'danger',
  );
  const confirm = document.querySelector('#modal [data-action=confirm]');
}
