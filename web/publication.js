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
import { submitTask } from './deployments.js';
import { portButton } from './firewall.js';
import { paint } from './components.js';

function portRequest(f) {
  const c = f.elements;
  const method = c.method?.value;
  return {
    id: f.projectId || f.dataset.id || '',
    port: Number(c.publish.value),
    preferred: Number(c.port?.value || f.dataset.internal || 0),
    local: Number(method === 'systemd' ? c.port?.value : c.bind?.value || 0),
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
      ${button('instance-domains', p.domains.length ? 'Настроить домены' : 'Привязать домен', { id: p.id, symbol: 'domains' })}
      ${p.runtime.running && (p.publish || p.domains.some((d) => !d.endsWith('.test'))) ? portButton(p.id) : ''}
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
        <div class="port-status" role="status"></div>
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
  const f = document.querySelector('[data-form=publication]');
  f.dataset.internal = p.port;
  f.dataset.method = p.method;
  f.oninput = () => checkPort(f);
  checkPort(f);
});
onForm('publication', async (data, f, id) => {
  const publish = Number(data.publish);
  const submit = f.querySelector('[type=submit]');
  const original = submit.textContent;
  submit.textContent = 'Сохраняем адрес…';
  submit.disabled = true;
  try {
    await validatePort(f);
    const updated = await submitTask(
      'bind-domains',
      { id, publish },
      { id, method: f.dataset.method },
    );
    if (updated.publish !== publish) throw Error('Обновите Arivo на сервере приложения.');
    if (f.isConnected) close();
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
on('unpublish-port', (id) =>
  confirmAction(
    'Закрыть порт · ' + id + '?',
    'Ссылки по IP и порту перестанут работать. Приложение и его домены останутся доступными внутри настроенных сетей.',
    'Закрыть порт',
    async () => {
      await submitTask('bind-domains', { id, publish: 0 }, { id, method: 'HTTP' });
      toast('Порт закрыт');
      refresh();
    },
  ),
);
