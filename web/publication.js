import { phrase, MessageError, setText, joinText, eventCaption } from './language.js';
import { instanceState } from './instance-state.js';
import { serverProxy } from './proxy.js';
import { privateDns, headscale } from './network-templates.js';
import { fixedPrimary } from './domain-policy.js';
import {
  html,
  pendingContent,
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
export const directHint = phrase('publish.without_proxy');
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
export const directLegacyHint = phrase('publish.legacy');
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
  if (!['running', 'stopped'].includes(running)) throw new MessageError(phrase('publish.unknown'));
  if (running !== opened) throw new MessageError(phrase('publish.changed'));
  const proxy = await serverProxy(undefined, node);
  if (
    proxy?.engine !== 'none' ||
    proxy.managed === false ||
    proxy.pending ||
    proxy.transition?.state === 'running'
  )
    throw new MessageError(phrase('publish.network'));
}
export function directRisk(method) {
  return joinText(
    phrase('publish.ipv4'),
    ' ',
    method === 'systemd' ? phrase('publish.service') : phrase('publish.docker'),
  );
}
const cookieHint = phrase('publish.cookies');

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
      message: phrase('publish.same'),
      suggestion: suggestedPort(request.preferred, f.elements.method?.value, request.local),
    };
  const response = await mutate('port-status', request, f.targetNode);
  const label = eventCaption(response);
  return label ? { ...response, message: label } : response;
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
  setText(box, phrase('publish.checking'));
  f.portTimer = setTimeout(async () => {
    if (!f.isConnected) return;
    try {
      const r = await probe(f, req);
      if (f.portKey !== key || !f.isConnected) return;
      if (r.available)
        paint(
          box,
          html`<small class="good"
            >${phrase('publish.available', { port: String(req.port) })}</small
          >`,
        );
      else {
        field.setAttribute('aria-invalid', 'true');
        paint(
          box,
          html`<span class="bad">${r.message}</span>
            ${r.suggestion ? button('use-port', phrase('publish.select', { port: String(r.suggestion) }), { id: r.suggestion }) : ''}`,
        );
      }
    } catch {
      if (f.portKey === key) setText(box, phrase('publish.recheck'));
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
    throw new MessageError(phrase('publish.port_changed'));
  if (!result.available) {
    input.focus();
    throw new MessageError(result.message);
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
    aria-label="${phrase('publish.open')}"
    title="${phrase('publish.link', { url })}"
  >
    ${icon('external', 17)}${compact ? '' : phrase('publish.open')}</a
  >`;
}

export function suggestedPort(port, method, bind) {
  const reserved = method === 'systemd' ? port : bind;
  return [port, 8080, 8081, 18080].find(
    (n) => n >= 1024 && n !== reserved && n !== 8731 && n !== 8732,
  );
}
export const publicationHint = phrase('publish.risk');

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
      <b>${published ? phrase('publish.direct') : phrase('docker.local')}</b>
      ${help(joinText(directHint, ' ', cookieHint), phrase('publish.how'))}
    </div>
    ${
      localLabel
        ? html`<div class="service-address">
            <small>${phrase('build.server')}</small>
            ${p.runtime.running && openLocal ? html`<a href="${openLocal}" target="_blank" rel="noopener noreferrer">${localLabel}</a>` : html`<code>${localLabel}</code>`}
            ${p.runtime.running ? '' : html`<small>${phrase('publish.reserved')}</small>`}
          </div>`
        : html`<div class="row">
            <small>${phrase('deploy.docker_network')}</small>
            ${canEdit ? button('bind-local', phrase('publish.bind_local'), { id: p.id }) : ''}
          </div>`
    }
    ${
      published
        ? html`<div class="service-address">
            <small>${phrase('ssh.ip')}</small> ${
              p.runtime.running && url
                ? html`<a class="break" href="${url}" target="_blank" rel="noopener noreferrer"
                    >${url}</a
                  >`
                : html`<code
                    >${url || phrase('publish.port', { port: String(p.publish) })}${p.runtime.running ? '' : joinText(' · ', phrase('publish.on_start'))}</code
                  >`
            }
          </div>`
        : ''
    }
    ${toggle('direct-access', phrase('publish.ip'), published, 'direct-access', p.id, !canEdit)}
    ${published ? html`<small class="warn">${directRisk(p.method)}</small>` : ''}
    <div class="actions">
      ${published && canEdit && p.method !== 'systemd' ? button('publish-port', phrase('publish.edit'), { id: p.id, symbol: 'net' }) : ''}
      ${published && canEdit && p.method === 'systemd' ? portButton(p.id) : ''}
      ${button('go', phrase('ufw.server_ports'), { id: 'ports', symbol: 'net' })}
    </div>
  </div>`;
}

export function unlinkButton(p, host) {
  if (fixedPrimary(p, host))
    return html`<span class="row g6">
      ${button('redeploy', phrase('dependency.launch'), { id: p.id, kind: 'small' })}
      ${help(p.template === 'headscale' ? phrase('publish.headscale') : phrase('publish.fixed'), phrase('publish.reason'))}
    </span>`;
  return button('unlink', phrase('link.unlink'), {
    id: host,
    title: phrase('publish.unlink', { host }),
  });
}

function addressRow(p, url, canEdit) {
  const { hostname, protocol } = new URL(url);
  const domain = protocol === 'https:';
  const label = domain
    ? p.domains[0] === hostname
      ? phrase('domain.primary')
      : p.redirect_aliases
        ? phrase('publish.redirect', { host: p.domains[0] })
        : phrase('domain.alias')
    : local(hostname)
      ? phrase('publish.here')
      : ipv4(hostname) || hostname.startsWith('[')
        ? phrase('ssh.ip')
        : phrase('publish.address');
  return html`<div class="service-address">
    <div class="service-link-text">
      <small class="break">${label}</small>
      ${
        p.runtime.running
          ? html`<a class="break" href="${url}" target="_blank" rel="noopener noreferrer"
              >${url}</a
            >`
          : html`<span class="break">${phrase('publish.stopped', { url })}</span>`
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
        >${current === 'recovery' ? phrase('publish.recovery') : phrase('publish.pending')}</small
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
                >${phrase('publish.local_login', { url: 'http://localhost:' + localPort })}</small
              >
              <code class="break"
                >ssh -N -L 127.0.0.1:${localPort}:127.0.0.1:${localPort} user@server</code
              >`
          : ''
      }
      ${canEdit && (!p.domains.length || !fixedPrimary(p, p.domains[0])) ? button('redeploy', phrase('delegation.setup'), { id: p.id, symbol: 'settings' }) : ''}
    </div>`;
  }
  if (!p.port) return html`<small>${phrase('publish.no_http')}</small>`;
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
          ? html`<small
                >${phrase('publish.open_tunnel', { url: 'http://localhost:' + p.bind })}</small
              >
              <code class="break"
                >ssh -N -L 127.0.0.1:${p.bind}:127.0.0.1:${p.bind} user@server</code
              >`
          : html`<small
              >${p.publish ? phrase('publish.use_ip', { port: String(p.publish) }) : phrase('publish.no_address')}</small
            >`
    }
    ${p.publish ? html`<small>${phrase(p.runtime.running ? 'publish.public' : 'publish.reserved_for', { port: String(p.publish) })}</small>` : ''}
    ${
      canEdit
        ? html`<div class="actions">
            ${button('publish-port', p.publish ? phrase('publish.edit') : phrase('publish.publish'), { id: p.id, symbol: 'net' })}
            ${p.publish ? button('unpublish-port', phrase('ufw.close'), { id: p.id, kind: 'danger' }) : ''}
            ${button('instance-domains', p.domains.length ? phrase('publish.domains') : phrase('domain.attach'), { id: p.id, symbol: 'domains' })}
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
    throw new MessageError(phrase('disk.moved'));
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
    throw new MessageError(phrase('publish.stale'));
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
  if (!p?.port) throw new MessageError(phrase('publish.verify'));
  if (
    direct &&
    !!p.publish !==
      !!el.closest('[data-direct-access]')?.querySelector('[name=direct-access]')?.checked
  )
    throw new MessageError(phrase('publish.refresh'));
  const native = direct && p.method === 'systemd';
  dialog(
    phrase(direct ? 'publish.direct_for' : 'publish.ip_for', { instance: id }),
    form(
      'publication',
      html`
        ${field(
          'publish',
          phrase('deploy.external'),
          p.publish ||
            (direct ? directPort(p.port, p.bind) : suggestedPort(p.port, p.method, p.bind)),
          {
            type: 'number',
            min: 1024,
            max: 65535,
            required: true,
            readonly: native,
            hint: native ? phrase('publish.single') : phrase('publish.inside'),
          },
        )}
        <div class="port-status" role="status"></div>
        <div class="warn">${direct ? directRisk(p.method) : publicationHint}</div>
        ${
          direct
            ? html`<div class="row">
                  <b
                    >${p.runtime.running ? phrase('publish.immediately') : phrase('publish.later')}</b
                  >${help(cookieHint, phrase('publish.filtering'))}
                </div>
                ${source.legacy ? html`<small class="warn">${directLegacyHint}</small>` : ''}`
            : ''
        }
      `,
      p.publish ? phrase('publish.edit') : phrase('publish.publish'),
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
  const restore = pendingContent(submit, phrase('publish.saving'));
  submit.disabled = true;
  try {
    await validatePort(f);
    const source = f.bindingSource;
    const project = await currentBinding(id, source, f);
    if (!project) return;
    if (publish !== Number(f.elements.publish.value))
      throw new MessageError(phrase('publish.port_changed'));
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
    if (updated.publish !== publish) throw new MessageError(phrase('publish.update'));
    close();
    toast(
      phrase(updated.runtime.running ? 'publish.published' : 'publish.on_startup', {
        port: String(publish),
      }),
    );
    refresh();
  } finally {
    restore();
    submit.disabled = false;
  }
});
on('unpublish-port', (id, el) => unpublish(id, el, false));
function unpublish(id, el, direct, localOnly = false) {
  const source = bindingSource(el);
  const message = localOnly
    ? phrase('publish.local')
    : direct
      ? phrase('publish.disconnect')
      : phrase('publish.close_effect');
  const effect =
    source.directState === 'running' ? phrase('publish.restart') : phrase('jobs.stay_stopped');
  confirmAction(
    localOnly ? phrase('publish.bind_title') : phrase('publish.confirm_close', { instance: id }),
    direct ? joinText(message, ' ', source.legacy ? directLegacyHint : effect) : message,
    localOnly ? phrase('publish.bind') : phrase('ufw.close'),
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
          ? phrase('publish.saved')
          : direct
            ? phrase('publish.closed')
            : phrase('publish.port_closed'),
      );
      refresh();
    },
    localOnly ? 'primary' : 'danger',
  );
  const confirm = document.querySelector('#modal [data-action=confirm]');
}
