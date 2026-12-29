import { html, field, select, toggle, button, on, onChange, paint, facts } from './components.js';
import { state, mutate } from './client.js';
import { clientButton } from './client-access.js';

const label = (row) =>
  [row.tcp_busy ? 'TCP' : '', row.udp_busy ? 'UDP' : ''].filter(Boolean).join(' и ');
const selected = (f) =>
  f.recipe.dnsOptions?.interfaces.find((entry) => entry.address === f.elements.dnsIP.value);

function status(row) {
  if (!row) return html`<small>Выберите интерфейс для проверки порта 53.</small>`;
  const busy = label(row);
  return busy
    ? html`<small class="warn"
        >На этом адресе занят или недоступен порт 53 (${busy}).
        ${row.owners?.length ? 'Его использует ' + row.owners.join(', ') + '.' : 'Проверьте владельца в «Сеть → Порты».'}
        Выберите другой частный адрес. Системный DNS останется включённым.</small
      >`
    : html`<small>На выбранном IP доступны TCP и UDP 53. При запуске проверим ещё раз.</small>`;
}

export function dnsForm(t, p) {
  const options = t.dnsOptions;
  if (options?.error) return html`<p class="warn">${options.error}</p>`;
  const rows = options?.interfaces || [];
  if (!rows.length)
    return html`<p class="warn">
      Нет подходящего частного IPv4. Подключите интерфейс локальной сети или VPN, затем откройте
      шаблон снова. Адреса Docker и публичные IP не подходят.
    </p>`;
  const initial = p.dns?.address || (rows.length === 1 ? rows[0].address : '');
  return html`<div class="grant-row">
    <b>Кто сможет пользоваться DNS</b>
    ${select('dnsIP', 'Интерфейс сервера', [['', 'Выберите частный адрес'], ...rows.map((entry) => [entry.address, entry.interface + ' · ' + entry.address + (label(entry) ? ' · занят ' + label(entry) : '')])], initial, 'dns-interface')}
    <div id="dns-status" role="status">${status(rows.find((r) => r.address === initial))}</div>
    ${field('dnsClients', 'Разрешённые устройства и сети', p.dns?.clients.join(', ') || '', { required: true, placeholder: '192.168.1.12, 10.40.0.0/24', maxLength: 400 })}
    <small
      >Введите частные IPv4 или подсети через запятую, до 16 записей. Укажите адреса, которые сервис
      видит после NAT. Надёжнее начать с одного устройства.</small
    >
    ${toggle('dnsConfirm', 'Разрешаю этим клиентам доступ к TCP и UDP 53 на выбранном IP', false)}
    <small>Остальные запросы отбрасываются. Правила UFW и настройки DNS сервера сохранятся.</small>
  </div>`;
}

onChange('dns-interface', (_, input) => {
  paint('#dns-status', status(selected(input.form)));
});

export function dnsValues(f) {
  const row = f.elements.dnsIP && selected(f);
  return {
    address: row?.address || '',
    interface: row?.interface || '',
    clients: (f.elements.dnsClients?.value || '').split(/[,\s]+/).filter(Boolean),
    confirm: !!f.elements.dnsConfirm?.checked,
  };
}

export function checkDns(f, config) {
  if (config.template !== 'adguard-home') return;
  const rule = config.dns;
  if (!rule.address) throw Error('Выберите доступный частный адрес для DNS.');
  if (label(selected(f)))
    throw Error(
      'Порт 53 занят. Выберите другой адрес или проверьте владельца порта в «Сеть → Порты».',
    );
  if (!rule.clients.length || rule.clients.length > 16)
    throw Error('Укажите от одного до 16 устройств или подсетей.');
  if (!rule.confirm) throw Error('Сначала подтвердите список клиентов и привязку TCP и UDP 53.');
}
export function dnsReview(rule) {
  if (!rule) return '';
  return html`<div>
      <span>DNS · TCP и UDP 53</span><code class="break">${rule.interface} · ${rule.address}</code>
    </div>
    <div>
      <span>Разрешённые клиенты</span><code class="break">${rule.clients.join(', ')}</code>
    </div>`;
}
export function dnsRules(entries = [], control = false) {
  return entries.map(
    (r) =>
      html`<div class="grant-row">
        <b class="break">AdGuard Home · ${r.id}</b>
        <small class="break"
          >${r.dns.interface} · ${r.dns.address} · TCP и UDP 53 ·
          ${r.running ? 'запущен' : 'остановлен'}</small
        >
        <small class="break">Разрешённые клиенты · ${r.dns.clients.join(', ')}</small>
        ${control ? html`<div class="actions">${button('redeploy', 'Изменить правила DNS', { id: r.id, symbol: 'settings' })}</div>` : ''}
      </div>`,
  );
}

export function privateDns(p, canEdit) {
  return html`<div class="col">
    <b>DNS для локальной сети и VPN</b>
    ${
      p.dns
        ? html`${facts([
              ['Интерфейс', p.dns.interface],
              ['DNS-сервер', p.dns.address],
              ['Клиенты', p.dns.clients.join(', ')],
            ])}
            <small>На разрешённом устройстве проверьте ответ по UDP и TCP перед сменой DNS.</small>
            <code class="break">dig @${p.dns.address} example.org</code>
            <code class="break">dig +tcp @${p.dns.address} example.org</code>`
        : ''
    }
    <details>
      <summary>Как войти в панель AdGuard Home</summary>
      <p>Откройте SSH-туннель к серверу. Замените user@server на адрес входа.</p>
      <code class="break">ssh -N -L 127.0.0.1:${p.bind}:127.0.0.1:${p.bind} user@server</code>
      <p>
        Откройте http://localhost:${p.bind}. Логин admin и пароль первого запуска. Настройки
        сохраняются в томе.
      </p>
    </details>
    ${canEdit ? html`<div class="actions">${button('go', 'Правила доступа', { id: 'ports', symbol: 'net' })}</div>` : ''}
  </div>`;
}

export function headscale(p, canEdit) {
  const domain = p.domains[0];
  const primary = p.runtime.primary?.replace(/^docker:/, '') || '';
  if (!domain || !/^[a-z0-9.-]+$/.test(domain)) return html`<p>Проверьте домен Headscale.</p>`;
  return html`<div
    class="col"
    data-instance-domains="${domain}"
    data-headscale="${p.runtime.release}"
  >
    <b>Координатор Headscale</b>
    <code class="break">https://${domain}</code>
    <small
      >Клиенты используют TCP 443. Внутренний порт 8080 доступен через прокси. gRPC и метрики
      остаются в контейнере.</small
    >
    ${
      canEdit && p.runtime.running
        ? html`<div class="actions">
              ${button('headscale-verify', 'Проверить HTTPS', { id: p.id, symbol: 'security' })}
            </div>
            <small role="status"></small>`
        : ''
    }
    <details>
      <summary>Подключить первое устройство</summary>
      <p>
        Откройте «Клиенты». Создайте пользователя или выберите существующего и нажмите «Выдать
        приглашение». За 10 минут можно подключить одно устройство. Сохраните ключ на нём в файле с
        доступом только для владельца.
      </p>
      ${canEdit && p.runtime.running ? clientButton(p, 'Открыть список клиентов') : ''}
      ${
        canEdit && /^arivo-[0-9a-f]{16}[-_]app[-_]1$/.test(primary)
          ? html`<details>
              <summary>Получить приглашение через SSH</summary>
              <p>На сервере создайте пользователя и узнайте его числовой ID.</p>
              <code class="break">docker exec ${primary} /ko-app/headscale users create owner</code
              ><br />
              <code class="break">docker exec ${primary} /ko-app/headscale users list</code>
              <p>
                Замените ID числом. Приглашение действует 10 минут. Не отправляйте его в чат и не
                сохраняйте в журнале команд.
              </p>
              <code class="break"
                >docker exec ${primary} /ko-app/headscale preauthkeys create --user ID --expiration
                10m</code
              >
            </details>`
          : ''
      }
      <p>
        На устройстве с Tailscale для Linux укажите путь к файлу. После подключения удалите файл.
      </p>
      <code class="break"
        >sudo tailscale up --login-server=https://${domain} --auth-key=file:/путь/к/ключу
        --accept-dns=false</code
      >
      <p>Для локального домена заранее настройте DNS и доверие сертификату на устройстве.</p>
      <a
        target="_blank"
        rel="noopener noreferrer"
        href="https://headscale.net/stable/ref/registration/"
        >Другие способы регистрации ↗</a
      >
    </details>
  </div>`;
}
on('headscale-verify', async (id, button) => {
  const box = button.closest('[data-headscale]');
  const target = box.querySelector('[role=status]');
  const node = state.node;
  target.textContent = 'Проверяем сертификат и готовность Headscale…';
  try {
    await mutate('verify-instance', { id, release: box.dataset.headscale }, node);
    if (box.isConnected && state.node === node)
      target.textContent =
        'Сертификат принят. Headscale отвечает по HTTPS через прокси на сервере.';
  } catch (error) {
    if (box.isConnected && state.node === node) target.textContent = error.message;
  }
});
