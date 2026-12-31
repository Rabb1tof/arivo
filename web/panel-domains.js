import { phrase, MessageError, errorText, setText, joinText } from './language.js';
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
import { panel, refresh, go, mutate, state, signedIn } from './client.js';
import { reviewPorts, portButton } from './firewall.js';
import { chooseName, changeCatalog, parseNames, nameLimit } from './catalog.js';
let session = 0;
globalThis.addEventListener?.('session-ended', () => session++);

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
              >${i === 0 ? phrase('domain.primary') : redirects ? phrase('panel_domain.redirect', { host: primary }) : phrase('domain.alias')}${name === location.hostname ? joinText(' · ', phrase('panel_domain.current')) : ''}</small
            >
          </div>
          ${
            change
              ? html`<div class="actions">
                  ${i > 0 && !redirects ? button('panel-primary', phrase('domain.make_primary'), { id: name }) : ''}
                  ${location.hostname !== name && (i > 0 || names.length === 1) ? iconButton('panel-unlink', phrase('panel_domain.disconnect', { host: name }), 'close', name) : ''}
                </div>`
              : ''
          }
        </div>`,
    )}
    ${
      change && names.length > 1
        ? html`<div class="row">
            ${toggle('redirect_panel', phrase('domain.redirect'), redirects, 'panel-redirect', primary, !redirects && location.hostname !== primary)}
            ${help(!redirects && location.hostname !== primary ? phrase('panel_domain.primary') : phrase('panel_domain.links'), phrase('panel_domain.redirects'))}
          </div>`
        : ''
    }
    ${!names.length && !addr.pending ? html`<small>${phrase('panel_domain.empty')}</small>` : ''}
  </section>`;
}
on('panel-primary', (domain) =>
  confirmAction(
    phrase('panel_domain.primary_ask', { host: domain }),
    phrase('panel_domain.keep'),
    phrase('domain.make_primary'),
    async () => {
      await panel('access-domain', { action: 'primary', domain });
      toast(phrase('panel_domain.changed'));
      refresh();
    },
  ),
);
on('panel-unlink', (domain) =>
  confirmAction(
    phrase('panel_domain.disconnect_ask', { host: domain }),
    phrase('panel_domain.sessions'),
    phrase('action.disconnect'),
    async () => {
      await changeCatalog('add', [domain], false, 'local');
      await panel('access-domain', { action: 'remove', domain });
      toast(phrase('panel_domain.free'));
      refresh();
    },
  ),
);
onChange('panel-redirect', (_, input, domain) => {
  const enabled = input.checked;
  input.checked = !enabled;
  confirmAction(
    enabled
      ? phrase('panel_domain.redirect_ask', { host: domain })
      : phrase('panel_domain.separate'),
    enabled ? phrase('panel_domain.redirect_on') : phrase('panel_domain.redirect_off'),
    phrase('action.apply'),
    async () => {
      await panel('access-domain', { action: 'redirect', domain, enabled });
      toast(phrase('panel_domain.saved'));
      refresh();
    },
  );
});

function localNotice(name) {
  if (!name.endsWith('.test')) return '';
  return html`<div class="local-domain-hint row">
    <small>${phrase('panel_domain.local')}</small
    >${help(phrase('panel_domain.hosts_hint', { host: name }), phrase('panel_domain.hosts'))}
  </div>`;
}
function probeButton(domain) {
  if (domain.endsWith('.test')) return '';
  return html`<div class="col" data-panel-check>
    <div class="actions">
      ${button('probe-panel', phrase('panel_domain.check'), { id: domain, symbol: 'security' })}
    </div>
    <small role="status" class="break"></small>
  </div>`;
}
export function failedCheck(root, domain, error, managed, node) {
  const reason = errorText(error);
  const canRetry = managed && !domain.endsWith('.test') && error.code === 'https_pending';
  paint(
    root,
    html`<span>${reason} ${canRetry ? phrase('panel_domain.wait') : ''}</span>
      ${canRetry && !root.closest('dialog') ? button('retry-https', phrase('panel_domain.retry'), { id: domain, symbol: 'lock' }) : ''}`,
  );
  root.dataset.server = node;
}
on('retry-https', (domain, el) => {
  const node = el.parentElement.dataset.server;
  if (!node || (node !== state.node && node !== 'local')) return;
  confirmAction(
    phrase('panel_domain.retry_title'),
    phrase('panel_domain.retry_effect', { host: domain }),
    phrase('panel_domain.action'),
    async () => {
      const r = await mutate('retry-https', { domain, confirm: true }, node);
      toast(r.ready ? phrase('panel_domain.valid') : phrase('panel_domain.sent'));
    },
    'primary',
  );
});
export async function probePanel(domain, root) {
  setText(root, phrase('panel_domain.checking'));
  try {
    const r = await panel('access-check', { domain });
    setText(
      root,
      phrase('panel_domain.verified', {
        addresses: r.addresses.join(', '),
        connected: r.connected,
      }),
    );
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
          ${phrase('panel_domain.verify_login')}
          <a href="https://${addr.pending}/#domains/panel" target="_blank" rel="noopener noreferrer"
            >${addr.pending}</a
          >. ${phrase('panel_domain.effect')}
          ${addr.private || addr.mode === 'private' ? phrase('panel_domain.private') : ''}
          ${addr.ip_enabled ? phrase('panel_domain.by_ip') : ''}
        </p>
        ${localNotice(addr.pending)} ${probeButton(addr.pending)}
        <div class="actions">
          ${location.hostname === addr.pending ? button('access-confirm', phrase('panel_domain.accept'), { kind: 'primary' }) : ''}
          ${button('access-mode', phrase('panel_domain.cancel'), { id: 'cancel' })}
        </div>
      </div>`
    : '';
  const names = addr.domains || [];
  const more = addr.managed && addr.local_port && names.length < nameLimit;
  return html`<div class="domain-panel-layout">
    ${card(phrase('address.domains'), html`${panelNames(addr)}`, html`<small>${phrase('panel_domain.count', { count: names.length, total: nameLimit })}</small>`, phrase('panel_domain.description'))}
    ${card(
      addr.pending ? phrase('panel_domain.verification') : phrase('panel_domain.add'),
      html`
        ${pending}
        ${
          more
            ? form(
                'access-stage',
                html`${!addr.pending ? chooseName(free) : ''}
                ${field('domain', addr.pending ? phrase('panel_domain.waiting') : phrase('panel_domain.domain'), addr.pending || '', { placeholder: 'panel.example.org', required: true, readonly: !!addr.pending, maxLength: 253 })}`,
                addr.pending ? phrase('panel_domain.new_code') : phrase('domain.add'),
              )
            : html`<small
                >${names.length >= nameLimit ? phrase('panel_domain.limit') : phrase('panel_domain.requirements')}</small
              >`
        }
        <div class="actions">
          ${button('go', phrase('panel_domain.addresses'), { id: 'addresses', symbol: 'domains' })}
          ${button('go', phrase('log.login_settings'), { id: 'settings', symbol: 'settings' })}
          ${addr.managed && [...names, addr.pending].some((d) => d && !d.endsWith('.test')) ? portButton('@panel') : ''}
        </div>
      `,
    )}
  </div>`;
}
onForm('access-stage', async (data, form) => {
  const names = parseNames(data.domain);
  if (names.length !== 1) throw new MessageError(phrase('panel_domain.one'));
  const progress = document.createElement('small');
  progress.setAttribute('role', 'status');
  setText(progress, phrase('panel_domain.preparing'));
  form.querySelector('[role=alert]').before(progress);
  try {
    await stagePanel(names[0], form);
  } finally {
    progress.remove();
  }
});
export async function stagePanel(domain, form) {
  const node = state.node;
  const route = location.hash,
    started = session;
  const parent = form.closest('dialog');
  const current = () => started === session && signedIn();
  const stale = () =>
    !form.isConnected ||
    (parent ? !parent.open : document.querySelector('#modal').open) ||
    node !== state.node ||
    location.hash !== route;
  const r = await panel('access-stage', { domain });
  if (!current()) return;
  if (stale()) return toast(phrase('panel_domain.added'));
  if (!r.external && !r.domain.endsWith('.test')) await reviewPorts('@panel', 'local');
  if (!current()) return;
  if (stale()) return toast(phrase('panel_domain.pending'));
  dialog(
    phrase('panel_domain.new_address'),
    html`<div class="col">
      ${r.external ? html`<p>${phrase('panel_domain.forward', { address: '127.0.0.1:' + r.port })}</p>` : ''}
      <a target="_blank" rel="noopener noreferrer" href="https://${r.domain}/#domains/panel"
        >https://${r.domain}</a
      >
      ${localNotice(r.domain)} ${probeButton(r.domain)}
      <span>${phrase('panel_domain.code')}</span><code class="break">${r.code}</code>
      <p>${phrase('panel_domain.confirm')}</p>
      ${button('close', phrase('action.close'))}
    </div>`,
  );
  const check = document.querySelector('#modal [data-panel-check] [role=status]');
  if (check) void probePanel(r.domain, check);
  document.querySelector('#modal').addEventListener(
    'close',
    () => {
      if (current() && node === state.node && location.hash === route) go('domains', 'panel');
    },
    { once: true },
  );
}

on('access-confirm', async () => {
  const result = await panel('access-confirm');
  if (result?.redirect) {
    location.assign('https://' + result.redirect + '/#domains/panel');
    return;
  }
  refresh();
  toast(phrase('panel_domain.confirmed'));
});
