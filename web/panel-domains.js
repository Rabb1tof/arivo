import {
  html,
  help,
  paint,
  field,
  form,
  on,
  onChange,
  onForm,
  button,
  iconButton,
  toggle,
  card,
  toast,
  confirmAction,
  dialog,
} from './components.js';
import { panel, refresh, go, mutate, state } from './client.js';
import { reviewPorts, portButton } from './firewall.js';
import { chooseName, changeCatalog, parseNames, nameLimit } from './catalog.js';
function panelNames(addr) {
  const names = addr.domains || (addr.domain ? [addr.domain] : []);
  const primary = names[0];
  const redirects = addr.redirect_aliases;
  const change = !addr.pending && addr.managed;
  return html`<section class="panel-names">
    ${names.map(
      (name, i) =>
        html`<div class="list-row">
          <div class="grow">
            <a
              class="break"
              href="https://${name}/#domains/panel"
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
        ? html`<div class="row">
            ${toggle('redirect_panel', 'Перенаправлять на основной домен', redirects, 'panel-redirect', primary, !redirects && location.hostname !== primary)}
            ${help(!redirects && location.hostname !== primary ? 'Для включения откройте настройки на основном домене.' : 'Ссылки сохранят путь и параметры. Доступ по IP и через localhost не изменится.', 'Перенаправление доменов панели')}
          </div>`
        : ''
    }
    ${!names.length && !addr.pending ? html`<small>Нет подключённых доменов</small>` : ''}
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
      await changeCatalog('add', [domain], false, 'local');
      await panel('access-domain', { action: 'remove', domain });
      toast('Адрес освобождён');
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

function localNotice(name) {
  if (!name.endsWith('.test')) return '';
  return html`<div class="local-domain-hint row">
    <small>Локальный адрес</small
    >${help('Добавьте ' + name + ' в hosts на устройстве, с которого открываете панель. Для каждого имени нужна своя запись или место в строке с тем же IP.', 'Настройка локального адреса')}
  </div>`;
}
function probeButton(domain) {
  if (domain.endsWith('.test')) return '';
  return html`<div class="col" data-panel-check>
    <div class="actions">
      ${button('probe-panel', 'Проверить DNS и HTTPS', { id: domain, symbol: 'security' })}
    </div>
    <small role="status" class="break"></small>
  </div>`;
}
export function failedCheck(root, domain, error, managed, node) {
  const reason = error.message;
  const canRetry = managed && !domain.endsWith('.test') && reason.includes('HTTPS пока недоступен');
  paint(
    root,
    html`<span
        >${reason} ${canRetry ? 'После изменения DNS дождитесь обновления записей.' : ''}</span
      >
      ${canRetry && !root.closest('dialog') ? button('retry-https', 'Повторить HTTPS', { id: domain, symbol: 'lock' }) : ''}`,
  );
  root.dataset.server = node;
}
on('retry-https', (domain, el) => {
  const node = el.parentElement.dataset.server;
  if (!node || (node !== state.node && node !== 'local')) return;
  confirmAction(
    'Повторить настройку HTTPS?',
    'Домен ' +
      domain +
      '. Arivo проверит DNS и сертификат. Если HTTPS ещё не готов, Arivo запросит повторную попытку у прокси. Повтор доступен раз в 5 минут.',
    'Проверить и повторить',
    async () => {
      const r = await mutate('retry-https', { domain, confirm: true }, node);
      toast(
        r.ready
          ? 'Сертификат уже действует.'
          : 'Запрос передан прокси. Проверьте HTTPS через несколько минут.',
      );
    },
    'primary',
  );
});
export async function probePanel(domain, root) {
  root.textContent = 'Проверяем DNS, сертификат и ответ этой панели…';
  try {
    const r = await panel('access-check', { domain });
    root.textContent =
      'DNS на сервере → ' +
      r.addresses.join(', ') +
      '. По HTTPS ответила эта панель (' +
      r.connected +
      '). Если в браузере другой сайт, проверьте его DNS и старые соединения.';
  } catch (e) {
    failedCheck(root, domain, e, true, 'local');
  }
}
on('probe-panel', (domain, b) =>
  probePanel(domain, b.closest('[data-panel-check]').querySelector('[role=status]')),
);
export function panelDomains(addr, free) {
  const pending = addr.pending
    ? html`<div class="col">
        <p>
          Проверьте вход на
          <a href="https://${addr.pending}/#domains/panel" target="_blank" rel="noopener noreferrer"
            >${addr.pending}</a
          >. Подтверждение сохранит другие домены и локальный вход.
          ${addr.private || addr.mode === 'private' ? 'Вход по частному IP останется включён.' : ''}
          ${addr.ip_enabled ? 'Вход по IP останется включён. Отключить его можно в настройках адресов.' : ''}
        </p>
        ${localNotice(addr.pending)} ${probeButton(addr.pending)}
        <div class="actions">
          ${location.hostname === addr.pending ? button('access-confirm', 'Подтвердить новый адрес', { kind: 'primary' }) : ''}
          ${button('access-mode', 'Отменить смену', { id: 'cancel' })}
        </div>
      </div>`
    : '';
  const names = addr.domains || [];
  const more = addr.managed && addr.local_port && names.length < nameLimit;
  return html`<div class="domain-panel-layout">
    ${card('Домены панели', html`${panelNames(addr)}`, html`<small>${names.length} из ${nameLimit}</small>`, 'Можно подключить до 128 имён. Подтвердите вход на каждом новом домене. Включённый доступ по IP и localhost сохранятся.')}
    ${card(
      addr.pending ? 'Проверка адреса' : 'Подключить домен',
      html`
        ${pending}
        ${
          more
            ? form(
                'access-stage',
                html`${!addr.pending ? chooseName(free) : ''}
                ${field('domain', addr.pending ? 'Ожидает подтверждения' : 'Домен панели', addr.pending || '', { placeholder: 'panel.example.org', required: true, readonly: !!addr.pending, maxLength: 253 })}`,
                addr.pending ? 'Получить новый код' : 'Добавить домен',
              )
            : html`<small
                >${names.length >= nameLimit ? 'Подключено 128 доменов. Освободите одно из имён.' : 'Для домена нужны локальный вход и исполнитель Arivo.'}</small
              >`
        }
        <div class="actions">
          ${button('go', 'К адресам панели', { id: 'addresses', symbol: 'domains' })}
          ${button('go', 'Настройки входа', { id: 'settings', symbol: 'settings' })}
          ${addr.managed && [...names, addr.pending].some((d) => d && !d.endsWith('.test')) ? portButton('@panel') : ''}
        </div>
      `,
    )}
  </div>`;
}
onForm('access-stage', async (data, form) => {
  const names = parseNames(data.domain);
  if (names.length !== 1) throw Error('Для панели подтверждайте один домен за раз.');
  const progress = document.createElement('small');
  progress.setAttribute('role', 'status');
  progress.textContent = 'Подготавливаем адрес и проверяем настройки HTTPS…';
  form.querySelector('[role=alert]').before(progress);
  try {
    await stagePanel(names[0], form);
  } finally {
    progress.remove();
  }
});
export async function stagePanel(domain, form) {
  const node = state.node;
  const route = location.hash;
  const r = await panel('access-stage', { domain });
  const stale = () => (form && !form.isConnected) || node !== state.node || location.hash !== route;
  if (stale()) return toast('Адрес добавлен. Для нового кода откройте «Домены → Панель».');
  if (!r.external && !r.domain.endsWith('.test')) await reviewPorts('@panel', 'local');
  if (stale()) return toast('Проверьте новый адрес в разделе «Домены → Панель».');
  dialog(
    'Проверьте новый адрес',
    html`<div class="col">
      ${r.external ? html`<p>Для существующего прокси настройте передачу на <code>127.0.0.1:${r.port}</code> с исходным заголовком Host.</p>` : ''}
      <a target="_blank" rel="noopener noreferrer" href="https://${r.domain}/#domains/panel"
        >https://${r.domain}</a
      >
      ${localNotice(r.domain)} ${probeButton(r.domain)}
      <span>Код перехода действителен 10 минут</span><code class="break">${r.code}</code>
      <p>
        Откройте «Домены → Панель» на новом адресе и подтвердите вход. Не вводите код при
        предупреждении о сертификате.
      </p>
      ${button('close', 'Закрыть')}
    </div>`,
  );
  const check = document.querySelector('#modal [data-panel-check] [role=status]');
  if (check) void probePanel(r.domain, check);
  document
    .querySelector('#modal')
    .addEventListener('close', () => go('domains', 'panel'), { once: true });
}

on('access-confirm', async () => {
  const result = await panel('access-confirm');
  if (result?.redirect) {
    location.assign('https://' + result.redirect + '/#domains/panel');
    return;
  }
  refresh();
  toast('Домен панели подтверждён');
});
