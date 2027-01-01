import {
  phrase,
  MessageError,
  setText,
  setLabel,
  separateText,
  joinText,
  displayFields,
} from './language.js';
import { listText, number, searchKey } from './format.js';
import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  button,
  on,
  onForm,
  form,
  dialog,
  close,
  stamp,
  facts,
  onChange,
  icon,
  empty,
  help,
  toast,
} from './components.js';
import { call, mutate, state, go, refresh } from './client.js';
import { serverProxy } from './proxy.js';
import { accessIssue, accessNote } from './server-access.js';
import { templateIcons } from './template-icons.js';
import { tagField } from './template-images.js';
import { dnsForm } from './network-templates.js';
import { supportsClients } from './client-access.js';
import { savedTemplates } from './personal.js';
import { containerPorts, readPorts } from './container-ports.js';

const symbols = {
  '3x-ui': 'settings',
  amneziawg: 'security',
  headscale: 'net',
  'adguard-home': 'security',
  outline: 'outline',
  gost: 'net',
  'open-webui': 'cpu',
  filebrowser: 'disk',
  'it-tools': 'integrations',
  plainstats: 'monitor',
};
function mark(t) {
  const path = Object.hasOwn(templateIcons, t.id) && templateIcons[t.id];
  return html`<span class="recipe-mark" data-app="${t.id}" aria-hidden="true"
    >${
      path
        ? html`<svg width="26" height="26" viewBox="0 0 24 24" fill="currentColor">
            <path d="${path}" />
          </svg>`
        : icon(symbols[t.id] || 'projects', 24)
    }</span
  >`;
}
const ram = (t) =>
  t.memory >= 1024
    ? joinText(number(t.memory / 1024, 3), ' ', phrase('unit.gib'))
    : phrase('project.memory', { size: t.memory });
function reasons(t, snapshot, direct) {
  const host = snapshot?.host;
  const list = [];
  if (t.amd64 && /arm|aarch/i.test(host?.arch || '')) list.push(phrase('catalog.amd64'));
  if (t.domain && direct) list.push(phrase('catalog.proxy'));
  if (host?.total && host.total < t.memory * 1024 ** 2) list.push(phrase('catalog.memory'));
  if (host?.cores && host.cores < t.cpu) list.push(phrase('catalog.cores'));
  if (snapshot?.free != null && snapshot.free < t.disk * 1024 ** 3)
    list.push(phrase('catalog.disk'));
  return list;
}
function requirements(t) {
  return html`<small class="recipe-spec"
    >${phrase('catalog.requirements', { cpu: t.cpu, ram: ram(t), disk: t.disk })}</small
  >`;
}
const detail = (t) =>
  separateText([
    t.amd64 ? 'AMD64' : 'AMD64 / ARM64',
    ...(t.domain ? ['HTTPS'] : []),
    ...(t.id === 'adguard-home' ? [phrase('catalog.dns')] : []),
    ...new Set(t.ports.map((p) => p.protocol.toUpperCase())),
    ...(['wg-easy', 'amneziawg'].includes(t.id) ? ['NET_ADMIN'] : []),
  ]);
// Search aliases remain available with every display language.
const aliases = { telemt: 'тг телеграм tg mtproto', amneziawg: 'амнезия', outline: 'аутлайн' };
const categoryId = (t) => t.metadata_keys?.category || 'original:' + t.category;
function caption(t, field) {
  const key = t.metadata_keys?.[field];
  if (key === 'recipe.app_outline.about' && supportsClients()) return phrase('catalog.outline');
  return key ? phrase(key) : t[field];
}
function description(t, field) {
  const value = caption(t, field);
  if (!value || t.metadata_keys?.[field]) return value;
  return html`${phrase('language.original')} · <bdi dir="auto">${value}</bdi>`;
}
function matches(t, terms) {
  const values = searchKey(
    [
      t.name,
      t.id,
      caption(t, 'about'),
      caption(t, 'category'),
      detail(t),
      aliases[t.id],
      categoryId(t) === 'recipe.group_vpn' ? 'впн' : '',
    ].join(' '),
  );
  return terms.every((term) => values.includes(term));
}
export async function templates(signal) {
  if (state.id === 'mine') return savedTemplates(signal);
  const [all, gateway, status] = await Promise.all([
    call('templates', {}, signal),
    serverProxy(signal),
    state.accessVersion >= 3 ? call('catalog-status', {}, signal).catch(() => null) : null,
  ]);
  const snapshot = state.nodes.find((n) => n.id === state.node)?.snapshot || state.snapshot;
  const direct = gateway?.engine === 'none' && gateway.managed !== false;
  const categories = new Map(all.map((t) => [categoryId(t), caption(t, 'category')]));
  return {
    view: html`<div class="col" id="recipe-catalog">
      <div class="recipe-tools">
        ${field('query', phrase('catalog.search'), '', { type: 'search', placeholder: phrase('catalog.query'), maxLength: 100 })}
        ${select('category', phrase('catalog.category'), [['', phrase('catalog.all')], ...categories], '')}
        <div class="row">
          ${toggle('fits', phrase('catalog.fits'), false)}
          ${help(phrase('catalog.fit_help'), phrase('catalog.matching'))}
        </div>
      </div>
      <div class="spread wrap">
        <span role="status" id="recipe-count"></span>
        <div class="actions">
          ${status ? button('catalog-show', status.available ? phrase('catalog.available') : phrase('catalog.status'), { symbol: 'list' }) : ''}
          ${state.accessVersion >= 6 ? button('personal-templates', phrase('catalog.mine'), { symbol: 'projects', title: phrase('catalog.own') }) : ''}
          ${button('go', phrase('catalog.custom'), { id: 'deploy', symbol: 'plus' })}
        </div>
      </div>
      ${accessNote(accessIssue('app-deploy'))}
      <div class="recipe-grid"></div>
    </div>`,
    mount() {
      const root = $('#recipe-catalog');
      function draw() {
        const terms = searchKey(root.querySelector('[name=query]').value.trim()).split(/\s+/);
        const category = root.querySelector('[name=category]').value;
        const fits = root.querySelector('[name=fits]').checked;
        const rows = all.filter(
          (t) =>
            (!category || category === categoryId(t)) &&
            matches(t, terms) &&
            (!fits || !reasons(t, snapshot, direct).length),
        );
        setText(
          $('#recipe-count'),
          phrase('catalog.count', { count: rows.length, total: all.length }),
        );
        paint(
          root.querySelector('.recipe-grid'),
          rows.length
            ? html`${rows.map((t) => {
                const warnings = reasons(t, snapshot, direct);
                return html`<button
                  type="button"
                  class="recipe-card"
                  data-action="pick-template"
                  data-id="${t.id}"
                >
                  <span class="row"
                    >${mark(t)}<span class="recipe-title"
                      ><b>${t.name}</b><small>${t.version}</small></span
                    ></span
                  >
                  <span class="recipe-copy">${description(t, 'about')}</span>
                  ${requirements(t)}
                  <small>${detail(t)}</small>
                  ${warnings.length ? html`<small class="warn">${separateText(warnings)}</small>` : ''}
                </button>`;
              })}`
            : empty(phrase('catalog.no_matches')),
        );
      }
      root.addEventListener('input', draw);
      draw();
    },
  };
}
on('pick-template', (id) => go('deploy', id));

async function catalogStatus(node, result, opener) {
  const page = $('#recipe-catalog');
  const previous = $('#modal[open] #modal-title');
  const info = await call('catalog-status', {}, undefined, node);
  if (
    state.node !== node ||
    !page?.isConnected ||
    !opener.isConnected ||
    previous !== $('#modal[open] #modal-title')
  )
    return;
  const next = info.available;
  dialog(
    phrase('catalog.status'),
    html`<div class="col">
      ${facts([
        [
          phrase('link.in_use'),
          info.active.revision === 0
            ? displayFields(info.active, 'label').label
            : info.active.label,
        ],
        [phrase('software.checked'), info.checked ? stamp(info.checked) : phrase('catalog.never')],
        ...(info.previous ? [[phrase('catalog.previous'), info.previous.label]] : []),
      ])}
      ${info.warning ? html`<p class="warn">${displayFields(info, 'warning').warning}</p>` : ''}
      ${
        next
          ? html`<div class="col">
              <b>${phrase('catalog.offer', { version: next.label })}</b>
              <span
                >${info.changes?.length ? phrase('catalog.changes', { items: listText(info.changes) }) : phrase('catalog.unchanged')}</span
              >
              <p>${phrase('catalog.revision')}</p>
              <div class="actions">
                ${button('catalog-use', phrase('catalog.use'), { kind: 'primary', id: next.hash })}
              </div>
            </div>`
          : result
            ? html`<p role="status">${phrase('catalog.current')}</p>`
            : ''
      }
      <div class="actions">
        ${button('catalog-check', phrase('trigger.check_now'), { symbol: 'rotate' })}
        ${button('job-open', phrase('software.schedule'), { id: 'catalog' })}
      </div>
      <details>
        <summary>${phrase('catalog.offline')}</summary>
        <p>${phrase('catalog.upload')}</p>
        <label class="col"
          >${phrase('catalog.signed')}<input
            type="file"
            accept=".json,application/json"
            data-change="catalog-import"
        /></label>
      </details>
    </div>`,
  );
}
on('catalog-show', (_, opener) => catalogStatus(state.node, null, opener));
async function checkCatalog(data = {}) {
  const node = state.node;
  const opener = $('#modal [data-action="catalog-check"]');
  const result = await mutate('catalog-check', data, node);
  if (node !== state.node || !opener?.closest('dialog[open]')) return;
  await catalogStatus(node, result, opener);
}
on('catalog-check', () => checkCatalog());
onChange('catalog-import', async (_, input) => {
  const file = input.files[0];
  if (!file) return;
  input.value = '';
  if (file.size > 608 * 1024) throw new MessageError(phrase('catalog.size'));
  let bundle;
  try {
    bundle = JSON.parse(await file.text());
  } catch {
    throw new MessageError(phrase('catalog.invalid'));
  }
  if (!input.closest('dialog[open]')) return;
  await checkCatalog({ package: bundle });
});
on('catalog-use', async (hash, button) => {
  const node = state.node;
  const result = await mutate('catalog-apply', { hash }, node);
  if (node !== state.node || !button.closest('dialog[open]')) return;
  close();
  toast(phrase('catalog.applied', { version: String(result.version) }));
  refresh();
});

export async function templateById(id, signal, instance = '') {
  if (instance) return call('installed-recipe', { id: instance }, signal);
  const entry = (await call('templates', {}, signal)).find((t) => t.id === id);
  if (!entry) throw new MessageError(phrase('catalog.missing'));
  return entry;
}
export function templateDraft(t, items) {
  const name = t.id === '3x-ui' ? 'x-ui' : t.id;
  let project = name;
  for (let n = 2; items.some((p) => p.project === project); n++) project = name + '-' + n;
  const bind = t.port && !t.domain ? (t.port < 1024 ? 18000 + t.port : t.port) : 0;
  const used = new Set(
    items.flatMap((p) => [
      p.bind,
      p.publish,
      p.local_port,
      ...(p.ports || []).filter((r) => r.protocol === 'tcp').map((r) => r.host),
    ]),
  );
  let local = bind;
  while (local && used.has(local) && local < 65535) local++;
  return {
    project,
    instance: 'prod',
    method: 'compose',
    service: 'app',
    source: 'templates/' + t.id + '/compose.yaml',
    port: t.port,
    ports: t.ports,
    bind: local,
    version: t.version,
    restart: '',
    variables: [],
    domains: [],
    health: t.id === 'headscale' ? '/health' : '',
  };
}
const keyLabels = {
  PUBLIC_HOST: phrase('catalog.host'),
  TZ: phrase('jobs.zone'),
  ADMIN_PASSWORD: phrase('catalog.admin_password'),
  INIT_PASSWORD: phrase('catalog.admin_password'),
  NEXTCLOUD_ADMIN_PASSWORD: phrase('catalog.admin_password'),
  SB_API_PREFIX: phrase('catalog.outline_secret'),
  PROXY_PASSWORD: phrase('catalog.proxy_password'),
  TG_SECRET: phrase('catalog.telegram_secret'),
  DB_PASSWORD: phrase('catalog.db_password'),
  POSTGRES_PASSWORD: phrase('catalog.db_password'),
  DB_ROOT_PASSWORD: phrase('catalog.db_root'),
  PLAINSTATS_PASSWORD: phrase('catalog.admin_password'),
  WEBUI_SECRET_KEY: phrase('catalog.app_secret'),
  APP_SECRET: phrase('catalog.app_secret'),
  TWO_FACTOR_ENCRYPTION_KEY: phrase('catalog.two_factor'),
  N8N_ENCRYPTION_KEY: phrase('catalog.encryption'),
  N8N_RUNNERS_AUTH_TOKEN: phrase('catalog.runner'),
  REDIS_PASSWORD: phrase('catalog.redis'),
};
function randomSecret(key) {
  const bytes = crypto.getRandomValues(new Uint8Array(key === 'TG_SECRET' ? 16 : 32));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}
function parameters(t) {
  const fields = Object.entries(t.fields).map(([key, value]) => {
    const name = 'recipe.' + key;
    if (key === 'PROXY_TYPE')
      return select(
        name,
        phrase('catalog.proxy_type'),
        [
          ['socks5', 'SOCKS5'],
          ['http', 'HTTP'],
        ],
        value,
      );
    if (key === 'SIGNUPS_ALLOWED')
      return select(
        name,
        phrase('catalog.signup'),
        [
          ['false', phrase('catalog.disabled')],
          ['true', phrase('catalog.open')],
        ],
        value,
      );
    return field(name, keyLabels[key] || key, value, {
      required: true,
      placeholder: phrase('catalog.placeholder'),
      maxLength: 253,
    });
  });
  return html`${fields}
  ${
    t.secrets.length
      ? html`<details class="recipe-secrets" open>
          <summary>${phrase('catalog.save_values', { count: t.secrets.length })}</summary>
          <small>${phrase('catalog.local')}</small>
          ${t.secrets.map(
            (key) =>
              html`<div class="compose-var">
                ${field('recipe.' + key, keyLabels[key] || key, randomSecret(key), { type: 'password', required: true, autocomplete: 'new-password', maxLength: 128 })}
                ${button('recipe-show', phrase('advisory.show'), { id: key, title: phrase('build.reveal', { name: key }) })}
                ${button('recipe-copy', phrase('catalog.copy'), { id: key, title: phrase('catalog.copy_name', { name: key }) })}
              </div>`,
          )}
        </details>`
      : ''
  }`;
}
on('recipe-show', (key, b) => {
  const input = b.form.elements.namedItem('recipe.' + key);
  input.type = input.type === 'password' ? 'text' : 'password';
  setLabel(
    b,
    'aria-label',
    phrase(input.type === 'password' ? 'build.reveal' : 'build.conceal', { name: key }),
  );
  setText(b, input.type === 'text' ? phrase('build.hide') : phrase('advisory.show'));
});
on('recipe-copy', async (key, b) => {
  await navigator.clipboard.writeText(b.form.elements.namedItem('recipe.' + key).value);
  toast(phrase('catalog.copied'));
});
function bindings(t, ports) {
  if (t.id === '3x-ui') return containerPorts(ports);
  if (!ports.length) return '';
  const db = ['postgres', 'mariadb', 'redis'].includes(t.id);
  const primary = ports[0];
  const options = { type: 'number', min: 1024, max: 65535, required: true };
  return html`<div class="col recipe-bindings">
    ${field('clientPort', db ? phrase('catalog.db_port') : t.id === 'outline' ? phrase('catalog.key_port') : phrase('catalog.server_port', { protocol: primary.protocol.toUpperCase() }), primary.host, options)}
    ${t.id === 'outline' ? field('managerPort', phrase('catalog.manager_port'), ports[2].host, options) : ''}
    ${
      db
        ? ''
        : html`${toggle('publicClient', phrase('catalog.public'), primary.public)}
            <small>${phrase('catalog.warning')}</small>`
    }
  </div>`;
}

export function templateSetup(t, p, edit, direct) {
  const node = state.nodes.find((n) => n.id === state.node);
  const snapshot = node?.snapshot || state.snapshot;
  const warnings = reasons(t, snapshot, direct);
  return html`<div class="col recipe-setup">
    <div class="row wrap">
      ${mark(t)}
      <div class="grow">
        <b>${t.name} · ${t.version}</b>${requirements(t)}<small>${detail(t)}</small>
      </div>
      ${/^https:\/\//.test(t.docs) ? html`<a href="${t.docs}" rel="noreferrer" target="_blank" class="btn">${phrase('catalog.docs')} ${icon('external', 15)}</a>` : ''}
    </div>
    ${warnings.length ? html`<small class="warn">${separateText(warnings)}</small>` : ''}
    ${t.id === 'outline' && supportsClients() ? html`<small>${phrase('catalog.management')}</small>` : ''}
    ${t.notice ? html`<small>${description(t, 'notice')}</small>` : ''}
    ${t.domain ? html`<small>${phrase('catalog.required')}</small>` : ''}
    ${
      edit
        ? p.image_tag
          ? html`<small class="break"
              >${phrase('template_tag.current', { tag: p.image_tag })}
              ${phrase('template_tag.keep')}</small
            >`
          : ''
        : tagField(node?.template_image_tags ? t.template_images : null)
    }
    ${t.id === 'adguard-home' ? dnsForm(t, p) : ''} ${bindings(t, p.ports || [])}
    ${edit ? (t.id === 'adguard-home' ? html`<small>${phrase('catalog.retained')}</small>` : p.variables.length ? html`<small>${phrase('catalog.advanced')}</small>` : '') : parameters(t)}
  </div>`;
}
export function templateEnv(f, values) {
  for (const input of f.querySelectorAll('.recipe-setup [name^="recipe."]')) {
    const key = input.name.slice(7);
    if (Object.hasOwn(values, key))
      throw new MessageError(phrase('catalog.duplicate', { name: key }));
    values[key] = input.value;
  }
  return values;
}
export function templatePorts(f) {
  const t = f.recipe;
  if (t.id === '3x-ui') return readPorts(f);
  return t.ports.map((p, i) => {
    const manager = t.id === 'outline' && i === 2;
    const host = Number(manager ? f.elements.managerPort.value : f.elements.clientPort.value);
    const target = !manager && ['wg-easy', 'amneziawg', 'outline'].includes(t.id) ? host : p.target;
    return {
      protocol: p.protocol,
      host,
      target,
      public: !manager && !!f.elements.publicClient?.checked,
    };
  });
}
export async function telegramSetup(config) {
  if (config.template !== 'telemt' || !config.env.TG_SECRET || !config.env.PUBLIC_HOST) return '';
  const p = config.ports[0];
  if (!p.public) return html`<small>${phrase('catalog.private_port')}</small>`;
  const result = await call(
    'template-telegram',
    { host: config.env.PUBLIC_HOST, secret: config.env.TG_SECRET, port: p.host },
    undefined,
    'local',
  );
  if (!result.link.startsWith('tg://proxy?')) throw new MessageError(phrase('catalog.link_failed'));
  return html`<details class="tg-access">
    <summary>${phrase('catalog.qr')}</summary>
    <small>${phrase('catalog.link_secret')}</small>
    <img alt="${phrase('catalog.telegram')}" src="data:image/svg+xml;base64,${result.qr}" />
    <a class="btn" href="${result.link}">${phrase('catalog.connect')}</a>
    ${button('copy-template-access', phrase('identity.copy'))}
    <code class="break">${result.link}</code>
  </details>`;
}

on('copy-template-access', async (_, b) => {
  await navigator.clipboard.writeText(b.parentElement.querySelector('code').textContent);
  toast(phrase('action.copied'));
});
const databaseOptions = {
  postgres: ['postgresql', 'app', 'POSTGRES_PASSWORD'],
  mariadb: ['mysql', 'app', 'DB_PASSWORD'],
  redis: ['redis', 'default', 'REDIS_PASSWORD'],
};
function connection(id, port, pass) {
  const [scheme, user] = databaseOptions[id];
  return (
    scheme +
    '://' +
    user +
    ':' +
    encodeURIComponent(pass) +
    '@127.0.0.1:' +
    port +
    (id === 'redis' ? '/0' : '/app')
  );
}
export function connectionPreview(config) {
  if (!Object.hasOwn(databaseOptions, config.template)) return '';
  const key = databaseOptions[config.template][2];
  if (!config.env[key]) return '';
  return html`<details class="tg-access">
    <summary>${phrase('catalog.db_string')}</summary>
    <small>${phrase('catalog.contains')}</small>
    <code class="break">${connection(config.template, config.ports[0].host, config.env[key])}</code>
    ${button('copy-template-access', phrase('catalog.db_copy'))}
  </details>`;
}

// Management secrets are never read back. Rebuild the export from the owner's copy.
export function templateAccess(p, canEdit) {
  const id = p.template;
  const db = Object.hasOwn(databaseOptions, id);
  const manager = id === 'outline';
  const telegram = id === 'telemt';
  const local = p.ports[manager ? 2 : 0]?.host;
  const key = manager ? 'SB_API_PREFIX' : telegram ? 'TG_SECRET' : db ? databaseOptions[id][2] : '';
  const label = manager
    ? phrase('catalog.manager')
    : telegram
      ? phrase('catalog.qr')
      : phrase('catalog.string');
  const tunnel = html`<div class="col">
    <small>${phrase(manager ? 'catalog.manager_tunnel' : 'catalog.db_tunnel')}</small>
    <code class="break">ssh -N -L 127.0.0.1:${local}:127.0.0.1:${local} user@server</code>
    ${manager ? html`<small>${phrase('catalog.certificate')}</small><code class="break">${p.runtime.outline_fingerprint}</code>` : ''}
  </div>`;
  return html`<div class="col">
    ${db || (manager && !canEdit) ? tunnel : ''}
    ${manager && !p.ports[0]?.public ? html`<small>${phrase('catalog.management_local')}</small>` : ''}
    ${telegram && !p.ports[0].public ? html`<small>${phrase('catalog.public_port')}</small>` : ''}
    ${id === 'gost' ? html`<small>${phrase('catalog.proxy_user')}</small>` : ''}
    ${
      canEdit && key && (!telegram || p.ports[0].public)
        ? html`<details
            data-access="${id}"
            data-port="${local}"
            data-fingerprint="${p.runtime.outline_fingerprint || ''}"
          >
            <summary>${label}</summary>
            ${manager ? tunnel : ''}
            ${form(
              'template-export',
              html` ${telegram ? field('host', phrase('catalog.address'), '', { required: true }) : ''}
              ${field('secret', phrase('catalog.value', { key }), '', { required: true, type: 'password', autocomplete: 'off', maxLength: 128 })}`,
              phrase('catalog.generate'),
            )}
          </details>`
        : ''
    }
    ${canEdit ? button('redeploy', phrase('catalog.ports'), { id: p.id, symbol: 'settings' }) : ''}
  </div>`;
}
onForm('template-export', async ({ host, secret }, f) => {
  const { access, port, fingerprint } = f.closest('details').dataset;
  if (access === 'telemt') {
    const result = await telegramSetup({
      template: access,
      env: { PUBLIC_HOST: host, TG_SECRET: secret },
      ports: [{ host: Number(port), public: true }],
    });
    if (!f.isConnected) return;
    f.reset();
    dialog(phrase('catalog.telegram'), result);
    $('#modal .tg-access').open = true;
    return;
  }
  const manager = access === 'outline';
  if (manager && !/^[a-zA-Z0-9_-]{16,128}$/.test(secret))
    throw new MessageError(phrase('catalog.verify'));
  const value = manager
    ? JSON.stringify({
        apiUrl: 'https://127.0.0.1:' + port + '/' + secret,
        certSha256: fingerprint,
      })
    : connection(access, port, secret);
  f.reset();
  dialog(
    manager ? 'Outline Manager' : phrase('catalog.database'),
    html`<div class="col">
      <small>${phrase('catalog.sensitive')}</small>
      <code class="break">${value}</code>${button('copy-template-access', phrase('catalog.copy'))}
    </div>`,
  );
});
