import { phrase, joinText } from './language.js';
import {
  html,
  help,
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

const ipScheme = (addr) => (addr.ip_origin.startsWith('http:') ? 'HTTP' : 'HTTPS');
function lanActions(addr, password) {
  const local = ['127.0.0.1', 'localhost'].includes(location.hostname);
  if (!addr.can_lan || !local) return '';
  const enabled = (addr.private || addr.mode === 'private') && !!addr.lan;
  return html`<div class="col">
    <div class="actions">
      ${button('lan-toggle', enabled ? phrase('address.disable') : phrase('address.enable'), {
        id: enabled ? 'off' : 'on',
        symbol: 'lock',
        kind: enabled ? '' : 'primary',
        disabled: !enabled && !password,
      })}
      ${help(password ? phrase('address.lan_help') : phrase('address.require_password'), phrase('address.private_access'))}
    </div>
    ${!password ? html`<small>${phrase('address.need_password')}</small>` : ''}
    ${
      enabled
        ? html`<details class="lan-alias">
            <summary>${phrase('address.forwarded_address')}</summary>
            ${form(
              'lan-alias',
              field('host', phrase('address.host_ipv4'), addr.lan.alias?.split(':')[0] || '', {
                placeholder: '192.168.1.10',
                maxLength: 15,
                hint: phrase('address.forwarded_help'),
              }),
              phrase('address.renew'),
            )}
          </details>`
        : ''
    }
  </div>`;
}
on('lan-toggle', (id) => {
  const enabled = id === 'on';
  confirmAction(
    enabled ? phrase('address.enable_title') : phrase('address.disable_title'),
    enabled ? phrase('address.enable_effect') : phrase('address.disable_effect'),
    enabled ? phrase('action.enable') : phrase('action.disable'),
    async () => {
      await panel('access-lan', { enabled });
      toast(enabled ? phrase('address.enabled') : phrase('address.disabled'));
      refresh();
    },
  );
});
onForm('lan-alias', async ({ host }) => {
  await panel('access-lan', { enabled: true, host: host.trim() });
  toast(phrase('address.updated'));
  refresh();
});

function ipNetwork(addr, password) {
  const enabled = addr.ip_enabled;
  const protocol = ipScheme(addr);
  const plain = protocol === 'HTTP';
  const canManage =
    ['127.0.0.1', 'localhost'].includes(location.hostname) ||
    addr.domains.includes(location.hostname);
  return html`<section class="network-info col">
    <div class="spread wrap">
      <div class="row">
        <strong>${phrase('address.protocol', { protocol })}</strong>
        ${help(phrase('address.ip_help'), phrase('address.ip'))}
      </div>
      ${toggle('public_ip', phrase('address.allow_ip'), enabled, 'public-ip', plain ? 'http' : 'https', !canManage || (!enabled && !password))}
    </div>
    ${enabled ? html`<a class="break" href="${addr.ip_origin}" target="_blank" rel="noopener noreferrer">${addr.ip_origin}</a>` : html`<span class="break">${addr.ip_origin} · ${phrase('address.sign_in_off')}</span>`}
    ${plain ? html`<small class="gold">${phrase('address.insecure')}</small>` : ''}
    ${!canManage || !password ? html`<small>${!canManage ? phrase('address.preserve_access') : phrase('address.password_first')}</small>` : ''}
  </section>`;
}
onChange('public-ip', (_, el) => {
  const enabled = el.checked;
  el.checked = !enabled;
  const protocol = el.dataset.id === 'http' ? 'HTTP' : 'HTTPS';
  confirmAction(
    phrase(enabled ? 'address.allow_protocol' : 'address.deny_protocol', { protocol }),
    enabled
      ? protocol === 'HTTP'
        ? phrase('address.http_warning')
        : phrase('address.https_warning')
      : phrase('address.ip_end'),
    enabled ? phrase('action.allow') : phrase('action.disable'),
    async () => {
      await panel('access-ip', { enabled });
      toast(
        phrase(enabled ? 'address.protocol_enabled' : 'address.protocol_disabled', { protocol }),
      );
      refresh();
    },
  );
});
function localNetwork(addr, password) {
  if (addr.ip_origin) return ipNetwork(addr, password);
  const local = ['127.0.0.1', 'localhost'].includes(location.hostname);
  const info = addr.lan;
  if (!info) {
    if (addr.tls && addr.direct && ['direct', 'private'].includes(addr.mode))
      return html`<a href="${addr.direct}" target="_blank" rel="noopener noreferrer"
        >${addr.direct}</a
      >`;
    return '';
  }
  if (addr.mode !== 'private' && !addr.private)
    return html`<div class="row">
      <small>${phrase('address.off')}</small
      >${help(phrase('address.via_local'), phrase('address.ip_settings'))}
    </div>`;
  const link = (address) =>
    html`<a href="https://${address}" target="_blank" rel="noopener noreferrer"
      >https://${address}</a
    >`;
  return html`<section class="network-info col">
    <div class="row">
      <strong>${phrase('address.ip')}</strong
      >${help(phrase('address.sign_in'), phrase('address.how'))}
    </div>
    <div>${phrase('address.lan')} · ${link(info.address)}</div>
    ${info.alias ? html`<div>${phrase('address.forwarding')} · ${link(info.alias)}</div>` : ''}
    ${!password ? html`<small>${phrase('address.key_only')}</small>` : ''}
    ${local && info.authority_fingerprint ? html`<a href="/lan-ca.crt" download="arivo-lan-ca.crt">${phrase('address.download')}</a>` : ''}
    <details>
      <summary>${phrase('address.https_cert')}</summary>
      <div class="col">
        ${
          info.authority_fingerprint
            ? html`<div class="row">
                  <small>${phrase('address.ca_hash')}</small>
                  ${help(phrase('address.verify_help'), phrase('address.verify'))}
                </div>
                <code class="break">${info.authority_fingerprint}</code>`
            : ''
        }
        <small>${phrase('address.cert_hash')}</small>
        <code class="break">${info.fingerprint}</code>
        ${local ? html`<a href="/lan.crt" download="arivo-lan.crt">${phrase('address.public_cert')}</a>` : ''}
      </div>
    </details>
  </section>`;
}
export async function addresses(signal) {
  const [addr, info] = await Promise.all([panel('access', {}, signal), auth('status', {}, signal)]);
  const password = info.password;
  const labels = {
    local: phrase('address.local_only'),
    private: phrase('address.private'),
    direct: addr.ip_origin
      ? phrase('address.protocol', { protocol: ipScheme(addr) })
      : phrase('address.direct'),
    domain: phrase('address.domain'),
  };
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
                button(
                  'access-mode',
                  addr.mode === id ? phrase('address.selected', { mode: label }) : label,
                  {
                    id,
                    kind: addr.mode === id ? 'selected' : '',
                    disabled: addr.mode === id,
                  },
                ),
              )}
          </div>`
        : '';
  return {
    view: html`<div class="split setup address-settings">
      ${card(
        phrase('address.panel'),
        html`${facts([
            [
              phrase('navigation.access'),
              addr.ip_enabled && addr.mode === 'domain'
                ? phrase('address.both', { mode: labels.direct })
                : addr.private && addr.mode === 'domain'
                  ? phrase('address.domain_private')
                  : labels[addr.mode],
            ],
            [phrase('account.current_address'), location.origin],
            [phrase('address.local'), addr.local_port ? 'localhost:' + addr.local_port : '—'],
          ])}
          ${localNetwork(addr, password)}${actions}
          <div class="spread wrap">
            <span class="break"
              >${addr.pending ? phrase('address.pending', { domain: addr.pending }) : addr.domain || phrase('address.domains')}</span
            >
            ${button('panel-addresses', addr.pending ? phrase('address.check_domain') : phrase('address.manage_domains'), { symbol: 'domains' })}
          </div> `,
        '',
        joinText(
          addr.local_port
            ? joinText(phrase('address.access_help', { port: String(addr.local_port) }), ' ')
            : '',
          phrase('address.domain_help'),
        ),
      )}
      ${card(
        phrase('address.app_domains'),
        html`<div class="actions">
          ${button('go', phrase('navigation.domains'), { id: 'domains', symbol: 'domains' })}${button('domain-zones', phrase('address.zones'))}
          ${button('go', phrase('navigation.proxy'), { id: 'proxy', symbol: 'layers' })}
          ${button('go', phrase('navigation.ports'), { id: 'ports', symbol: 'net' })}
        </div>`,
        '',
        phrase('address.selection'),
      )}
    </div>`,
  };
}
export async function metricsSettings(signal) {
  const storage = await call('storage', {}, signal);
  return {
    view: html`<div class="settings-single">
      ${card(
        phrase('metrics.history', { host: state.snapshot?.host.name || phrase('common.server') }),
        html`
          ${segmented(
            phrase('metrics.interval'),
            'storage',
            [
              [1, phrase('metrics.each_minute')],
              [5, phrase('metrics.each_five')],
            ],
            storage.minutes,
            'configSeg',
          )}
          ${facts([
            [phrase('metrics.database'), phrase('metrics.sqlite')],
            [phrase('metrics.resolution'), phrase('metrics.minute')],
            [phrase('metrics.archive'), phrase('metrics.hour')],
          ])}
        `,
        '',
        phrase('metrics.write_help'),
      )}
    </div>`,
  };
}
on('panel-addresses', () => go('domains', 'panel'));
on('domain-zones', () => go('domains', 'zones'));
on('storage', async (id) => {
  await mutate('save-storage', { minutes: Number(id) });
  toast(phrase('metrics.saved'));
  refresh();
});

on('access-mode', (mode) =>
  confirmAction(
    phrase('address.change_title'),
    mode === 'cancel' ? phrase('address.pending_off') : phrase('address.domain_end'),
    phrase('action.apply'),
    async () => {
      await panel('access-mode', { mode });
      toast(mode === 'cancel' ? phrase('address.cancelled') : phrase('address.changed'));
      refresh();
    },
  ),
);
