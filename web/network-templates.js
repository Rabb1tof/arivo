import { phrase, eventCaption, MessageError, errorText, setText } from './language.js';
import { listText } from './format.js';
import { html, field, select, toggle, button, on, onChange, paint, facts } from './components.js';
import { state, mutate } from './client.js';
import { clientButton } from './client-access.js';

const busyProtocols = (row) =>
  [row.tcp_busy ? 'TCP' : '', row.udp_busy ? 'UDP' : ''].filter(Boolean);
function interfaceLabel(row) {
  const protocols = busyProtocols(row);
  const address = row.interface + ' · ' + row.address;
  return protocols.length
    ? phrase('network_template.in_use', { address, protocols: listText(protocols) })
    : address;
}
const selected = (f) =>
  f.recipe.dnsOptions?.interfaces?.find((entry) => entry.address === f.elements.dnsIP.value);

function status(row) {
  if (!row) return html`<small>${phrase('network_template.select')}</small>`;
  const busy = busyProtocols(row);
  return busy.length
    ? html`<small class="warn"
        >${phrase('network_template.port_busy', { protocols: listText(busy) })}
        ${row.owners?.length ? phrase('network_template.used_by', { owners: listText(row.owners.map((owner, index) => eventCaption({ presentation: row.owners_labels?.[index] }) || owner)) }) : phrase('network_template.check')}
        ${phrase('network_template.choose')}</small
      >`
    : html`<small>${phrase('network_template.free')}</small>`;
}

export function dnsForm(t, p) {
  const options = t.dnsOptions;
  if (options?.error) return html`<p class="warn">${options.error}</p>`;
  const rows = options?.interfaces || [];
  if (!rows.length) return html`<p class="warn">${phrase('network_template.unavailable')}</p>`;
  const initial = p.dns?.address || (rows.length === 1 ? rows[0].address : '');
  return html`<div class="grant-row">
    <b>${phrase('network_template.access')}</b>
    ${select('dnsIP', phrase('network_template.interface'), [['', phrase('network_template.private')], ...rows.map((entry) => [entry.address, interfaceLabel(entry)])], initial, 'dns-interface')}
    <div id="dns-status" role="status">${status(rows.find((r) => r.address === initial))}</div>
    ${field('dnsClients', phrase('network_template.devices'), p.dns?.clients.join(', ') || '', { required: true, placeholder: '192.168.1.12, 10.40.0.0/24', maxLength: 400 })}
    <small>${phrase('network_template.addresses')}</small>
    ${toggle('dnsConfirm', phrase('network_template.allow'), false)}
    <small>${phrase('network_template.drop')}</small>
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
  const row = selected(f);
  if (!rule.address || !row) throw new MessageError(phrase('network_template.required'));
  if (row.tcp_busy || row.udp_busy) throw new MessageError(phrase('network_template.busy'));
  if (!rule.clients.length || rule.clients.length > 16)
    throw new MessageError(phrase('network_template.count'));
  if (!rule.confirm) throw new MessageError(phrase('network_template.confirm'));
}
export function dnsReview(rule) {
  if (!rule) return '';
  return html`<div>
      <span>${phrase('network_template.ports')}</span
      ><code class="break">${rule.interface} · ${rule.address}</code>
    </div>
    <div>
      <span>${phrase('network_template.clients')}</span
      ><code class="break">${rule.clients.join(', ')}</code>
    </div>`;
}
export function dnsRules(entries = [], control = false) {
  return entries.map(
    (r) =>
      html`<div class="grant-row">
        <b class="break">AdGuard Home · ${r.id}</b>
        <small class="break"
          >${phrase('network_template.summary', { interface: r.dns.interface, ip: r.dns.address, status: r.running ? phrase('packages.running') : phrase('trigger.off') })}</small
        >
        <small class="break"
          >${phrase('network_template.allowed', { clients: listText(r.dns.clients) })}</small
        >
        ${control ? html`<div class="actions">${button('redeploy', phrase('network_template.edit'), { id: r.id, symbol: 'settings' })}</div>` : ''}
      </div>`,
  );
}

export function privateDns(p, canEdit) {
  return html`<div class="col">
    <b>${phrase('network_template.local')}</b>
    ${
      p.dns
        ? html`${facts([
              [phrase('overview.interface'), p.dns.interface],
              [phrase('network_template.server'), p.dns.address],
              [phrase('clients.title'), listText(p.dns.clients)],
            ])}
            <small>${phrase('network_template.verify')}</small>
            <code class="break">dig @${p.dns.address} example.org</code>
            <code class="break">dig +tcp @${p.dns.address} example.org</code>`
        : ''
    }
    <details>
      <summary>${phrase('network_template.sign_in')}</summary>
      <p>${phrase('network_template.tunnel')}</p>
      <code class="break">ssh -N -L 127.0.0.1:${p.bind}:127.0.0.1:${p.bind} user@server</code>
      <p>${phrase('network_template.server_login', { url: 'http://localhost:' + p.bind })}</p>
    </details>
    ${canEdit ? html`<div class="actions">${button('go', phrase('network_template.rules'), { id: 'ports', symbol: 'net' })}</div>` : ''}
  </div>`;
}

export function headscale(p, canEdit) {
  const domain = p.domains[0];
  const primary = p.runtime.primary?.replace(/^docker:/, '') || '';
  if (!domain || !/^[a-z0-9.-]+$/.test(domain))
    return html`<p>${phrase('network_template.domain')}</p>`;
  return html`<div
    class="col"
    data-instance-domains="${domain}"
    data-headscale="${p.runtime.release}"
  >
    <b>${phrase('network_template.headscale')}</b>
    <code class="break">https://${domain}</code>
    <small>${phrase('network_template.guidance')}</small>
    ${
      canEdit && p.runtime.running
        ? html`<div class="actions">
              ${button('headscale-verify', phrase('dns.https'), { id: p.id, symbol: 'security' })}
            </div>
            <small role="status"></small>`
        : ''
    }
    <details>
      <summary>${phrase('network_template.first_device')}</summary>
      <p>${phrase('network_template.invite')}</p>
      ${canEdit && p.runtime.running ? clientButton(p, phrase('network_template.open_clients')) : ''}
      ${
        canEdit && /^arivo-[0-9a-f]{16}[-_]app[-_]1$/.test(primary)
          ? html`<details>
              <summary>${phrase('network_template.ssh')}</summary>
              <p>${phrase('network_template.create')}</p>
              <code class="break">docker exec ${primary} /ko-app/headscale users create owner</code
              ><br />
              <code class="break">docker exec ${primary} /ko-app/headscale users list</code>
              <p>${phrase('network_template.id')}</p>
              <code class="break"
                >docker exec ${primary} /ko-app/headscale preauthkeys create --user ID --expiration
                10m</code
              >
            </details>`
          : ''
      }
      <p>${phrase('network_template.path')}</p>
      <code class="break"
        >sudo tailscale up --login-server=https://${domain} --auth-key=file:/path/to/key
        --accept-dns=false</code
      >
      <p>${phrase('network_template.trust')}</p>
      <a
        target="_blank"
        rel="noopener noreferrer"
        href="https://headscale.net/stable/ref/registration/"
        >${phrase('network_template.other')}</a
      >
    </details>
  </div>`;
}
on('headscale-verify', async (id, button) => {
  const box = button.closest('[data-headscale]');
  const target = box.querySelector('[role=status]');
  const node = state.node;
  setText(target, phrase('network_template.checking'));
  try {
    await mutate('verify-instance', { id, release: box.dataset.headscale }, node);
    if (box.isConnected && state.node === node) setText(target, phrase('network_template.ready'));
  } catch (error) {
    if (box.isConnected && state.node === node) setText(target, errorText(error));
  }
});
