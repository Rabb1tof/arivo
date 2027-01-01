import { searchKey, number } from './format.js';
import { translated, phrase, MessageError, setText, joinText } from './language.js';
import {
  $,
  html,
  help,
  paint,
  pendingContent,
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
  icon,
  tabs,
} from './components.js';
import { state, call, mutate, refresh, panel, go } from './client.js';
import { openDns } from './dns-check.js';
import { panelDomains, stagePanel, probePanel, failedCheck } from './panel-domains.js';
import {
  changeCatalog,
  confirmDetach,
  readCatalog,
  parseNames,
  inventory,
  reservedNames,
  chooseZone,
  chooseName,
  nameLimit,
} from './catalog.js';
import { domainValues, domainEditor } from './domain-fields.js';
import { deploying, submitTask } from './deployments.js';
import { unlinkButton, editRevision, expectedBinding } from './publication.js';
import { domainPolicy, checkDomains, fixedPrimary } from './domain-policy.js';
import { unavailable } from './targets.js';
import { accessIssue, accessNote } from './server-access.js';
import { routeCards, serverProxy, disabledProxy } from './proxy.js';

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
    <summary class="tipSummary">${phrase('domain.config')}</summary>
    <div class="col">
      <h3>Caddy</h3>
      <pre>${config.caddy}</pre>
      <h3>${phrase('domain.nginx')}</h3>
      <pre>${config.nginx}</pre>
    </div>
  </details>`;
};
const pageSize = 25;
let book,
  gateway,
  access,
  rows = [],
  filter = 'all',
  page = 0,
  query = '';
const picked = new Set();
const categories = [
  ['all', phrase('inbox.all')],
  ['panel', phrase('common.panel')],
  ['app', phrase('care.apps')],
  ['routes', phrase('domain.routes')],
  ['free', phrase('domain.free')],
  ['zones', phrase('domain.zones')],
];
const local = () => state.node === 'local';
const count = (type) =>
  type === 'routes'
    ? gateway?.routes.length || 0
    : type === 'zones'
      ? book.zones.length
      : type === 'panel'
        ? (access.domains?.length || 0) + Number(!!access.pending)
        : rows.filter((r) => type === 'all' || r.kind === type).length;
const canPublish = () =>
  local() &&
  !accessIssue('network') &&
  access.managed &&
  access.local_port &&
  !access.pending &&
  gateway?.engine !== 'none';
const destinationAllowed = (p) =>
  p.port && domainPolicy(p).bindable && !p.runtime.publication_pending && !deploying(p.id);
const publicationIssue = () => accessIssue('network') || accessIssue('app-deploy');
const apps = () =>
  publicationIssue() || gateway?.engine === 'none' ? [] : items.filter(destinationAllowed);
const freeNames = () => rows.filter((r) => r.kind === 'free').map((r) => r.host);
function rowView(r) {
  const panelRow = r.kind === 'panel';
  const free = r.kind === 'free';
  const project =
    r.kind === 'app' && items.find((p) => p.id === r.instance && p.domains.includes(r.host));
  const editable =
    project &&
    !publicationIssue() &&
    !deploying(project.id) &&
    !unavailable(state.nodes.find((s) => s.id === state.node));
  const info = r.pending
    ? phrase('domain.pending')
    : r.redirect_to
      ? phrase('domain.redirect_to', { host: r.redirect_to })
      : free
        ? phrase('domain.unused')
        : r.primary
          ? phrase('domain.primary')
          : phrase('domain.alias');
  const destination = panelRow
    ? phrase('release.panel')
    : free
      ? phrase('domain.unassigned')
      : r.instance;
  return html`<article class="domain-entry list-row" data-host="${r.host}">
    <div class="domain-identity">
      ${free ? html`<input type="checkbox" class="domain-check" data-change="select-domain" data-id="${r.host}" aria-label="${phrase('domain.select', { host: r.host })}" ${picked.has(r.host) ? 'checked' : ''} />` : html`<span class="domain-kind">${icon(panelRow ? 'settings' : 'layers', 17)}</span>`}
      <div class="grow">
        <b class="break"
          >${r.enabled ? html`<a href="https://${r.host}${panelRow ? '/#domains/panel' : ''}" target="_blank" rel="noopener noreferrer">${r.host}${icon('external', 14)}</a>` : r.host}</b
        >
        <small class="break">${info}</small>
        ${r.external ? manual(r) : ''}
        <small class="check-result" role="status"></small>
      </div>
    </div>
    <div class="domain-destination">
      <span class="break">${destination}</span>
      ${free ? '' : html`<small class="${r.pending ? '' : r.enabled ? 'good' : 'muted'}">${r.pending ? phrase('domain.sign_in') : r.external ? phrase('domain.external') : r.enabled ? phrase('domain.active') : phrase('domain.stopped')}</small>`}
      ${r.kind === 'app' && !r.redirect_to ? Object.keys(r.paths || {}).map((prefix) => html`<small class="route-chip">${prefix}</small>`) : ''}
    </div>
    <div class="actions">
      ${
        free
          ? html`${button('assign-name', phrase('domain.assign'), { id: r.host })}
            ${book.zones.includes(r.host) ? button('new-subdomain', phrase('domain.subdomain'), { id: r.host, symbol: 'plus' }) : iconButton('use-zone', phrase('domain.as_zone'), 'domains', r.host)}
            ${!book.zones.includes(r.host) ? iconButton('forget-name', phrase('domain.remove'), 'close', r.host) : ''}`
          : html`${project && state.accessVersion >= 7 ? button('verify-dns', phrase('dns.check'), { id: r.host, symbol: 'domains' }) : ''}
            ${button('verify-domain', phrase('dns.https'), { id: r.host, symbol: 'lock', disabled: !r.enabled && !r.pending })}
            ${r.enabled ? iconButton('incoming-domain', phrase('domain.requests', { host: r.host }), 'events', r.host) : ''}
            ${
              panelRow
                ? button('domain-tab', phrase('ssh_key.configure'), {
                    id: 'panel',
                    symbol: 'settings',
                  })
                : editable
                  ? html`${fixedPrimary(project, r.host) ? '' : iconButton('edit-domain', phrase('domain.edit'), 'settings', r.host)}
                    ${unlinkButton(project, r.host)}`
                  : ''
            }`
      }
    </div>
  </article>`;
}
function matching() {
  return rows.filter(
    (r) =>
      (filter === 'all' || filter === r.kind) &&
      (!query ||
        searchKey(
          r.host +
            ' ' +
            (r.instance || '') +
            (r.kind === 'panel' ? ' panel arivo ' + translated('domains.panel_terms') : ''),
        ).includes(query)),
  );
}
function list() {
  const found = matching(),
    start = page * pageSize;
  const n = found.filter((r) => r.kind === 'free').length;
  return html`<section class="card pad address-list">
    <div class="spread wrap address-select">
      <small
        >${found.length ? phrase('domain.shown', { first: start + 1, last: Math.min(start + pageSize, found.length), total: found.length }) : phrase('domain.empty')}</small
      >
      <div class="actions">
        ${n ? button('select-free', n > nameLimit ? phrase('domain.first', { count: nameLimit }) : phrase('domain.select_free', { count: n }), { kind: 'small' }) : ''}
        ${
          picked.size
            ? html`${button('clear-names', phrase('domain.reset'), { kind: 'small' })}
              ${button('assign-picked', phrase('domain.assign_selected', { count: picked.size }), { kind: 'primary' })}`
            : ''
        }
      </div>
    </div>
    ${found.length ? found.slice(start, start + pageSize).map(rowView) : empty(query ? phrase('domain.no_match') : phrase('domain.no_domains'))}
    ${
      found.length > pageSize
        ? html`<div class="actions end mt">
            ${button('domain-page', phrase('action.back'), { id: 'prev', disabled: page === 0 })}
            <small>${page + 1} / ${Math.ceil(found.length / pageSize)}</small>
            ${button('domain-page', phrase('clients.next'), { id: 'next', disabled: start + pageSize >= found.length })}
          </div>`
        : ''
    }
  </section>`;
}
function zoneView() {
  return html`<div class="domain-panel-layout">
    ${card(
      phrase('address.zones'),
      html`<p>${phrase('domain.zone_hint')}</p>
        <div>
          ${
            book.zones.length
              ? book.zones.map(
                  (zone, i) =>
                    html`<div class="list-row zone-entry">
                      <div class="grow">
                        <b class="break">${zone}</b
                        >${!i ? html`<small class="good">${phrase('domain.default')}</small>` : ''}
                      </div>
                      <div class="actions">
                        ${button('new-subdomain', phrase('domain.subdomain'), { id: zone, symbol: 'plus' })}
                        ${i ? button('default-zone', phrase('domain.default'), { id: zone }) : ''}
                        ${iconButton('remove-zone', phrase('domain.remove_zone_named', { zone }), 'close', zone)}
                      </div>
                    </div>`,
                )
              : empty(phrase('domain.no_zones'))
          }
        </div>`,
    )}
    ${card(
      phrase('domain.add_zones'),
      form(
        'zone',
        html`${nameBox('zone', phrase('domain.base'), 'example.org\nmy-site.test')}`,
        phrase('domain.add_zones'),
      ),
      '',
      phrase('domain.provider'),
    )}
  </div>`;
}
export async function domains(signal) {
  const node = state.node;
  const panelPage = state.id === 'panel';
  const [projects, active, catalog, addr, proxy] = await Promise.all([
    panelPage && !local() ? [] : call('projects', {}, signal),
    panelPage && !local() ? [] : call('domains', {}, signal),
    readCatalog(signal, panelPage ? 'local' : node),
    panel('access', {}, signal),
    serverProxy(signal, panelPage ? 'local' : node),
  ]);
  if (signal.aborted) return;
  items = projects;
  routes = active;
  book = catalog;
  access = addr;
  gateway = proxy;
  rows = inventory(book, items, routes, local() || panelPage ? access : null, gateway);
  const panelReserved = reservedNames(gateway, true);
  picked.clear();
  page = 0;
  query = '';
  filter = categories.some(([k]) => k === state.id) ? state.id : 'all';
  const controls = html`<div class="actions">
    ${book.zones.length ? button('new-subdomain', phrase('domain.subdomain'), { symbol: 'plus' }) : ''}
    ${apps().length ? button('bind', phrase('domain.bind'), { symbol: 'domains' }) : ''}
    ${primary('add-domains', phrase('domain.add_many'), 'plus')}
  </div>`;
  return {
    view: html`${filter === 'routes' || filter === 'zones' ? '' : accessNote(panelPage ? accessIssue('network') : publicationIssue())}
      <div class="domain-tabs">
        ${tabs(
          phrase('navigation.domains'),
          categories.map(([id, label]) => [id, joinText(label, ' · ', number(count(id), 0))]),
          filter,
          'domain-tab',
        )}
      </div>
      ${
        filter === 'routes'
          ? routeCards(gateway, items, freeNames(), signal)
          : panelPage && gateway?.managed !== false && gateway?.engine === 'none'
            ? disabledProxy()
            : panelPage
              ? panelDomains(
                  addr,
                  local() ? freeNames().filter((host) => !panelReserved.has(host)) : [],
                )
              : filter === 'zones'
                ? zoneView()
                : html` ${gateway?.managed !== false && gateway?.engine === 'none' ? disabledProxy() : ''}
                    <div class="spread wrap domain-tools">
                      <input
                        type="search"
                        id="domain-query"
                        placeholder="${phrase('domain.search')}"
                        aria-label="${phrase('domain.search')}"
                      />
                      ${controls}
                    </div>
                    ${access.pending && local() ? html`<div class="card pad spread wrap"><span>${phrase('domain.panel_pending', { host: access.pending })}</span>${button('domain-tab', phrase('domain.verify'), { id: 'panel' })}</div>` : ''}
                    <div id="address-rows">${list()}</div>`
      }`,
    mount() {
      const search = $('#domain-query');
      if (search)
        search.oninput = () => {
          query = searchKey(search.value.trim());
          page = 0;
          picked.clear();
          redraw();
        };
    },
  };
}
function redraw() {
  paint('#address-rows', list());
}
on('domain-tab', (id) => go('domains', id === 'all' ? '' : id));
on('domain-page', (direction) => {
  page += direction === 'next' ? 1 : -1;
  redraw();
  $('#domain-query').scrollIntoView({ block: 'nearest' });
});
onChange('select-domain', (_, input, name) => {
  if (input.checked && picked.size >= nameLimit) {
    input.checked = false;
    throw new MessageError(phrase('domain.select_limit'));
  }
  if (input.checked) picked.add(name);
  else picked.delete(name);
  redraw();
});
on('select-free', () => {
  picked.clear();
  for (const r of matching()) if (r.kind === 'free' && picked.size < nameLimit) picked.add(r.host);
  redraw();
});
on('clear-names', () => {
  picked.clear();
  redraw();
});
function nameBox(name, label, placeholder, initial = '') {
  return html`<div class="field-help">
    <label class="field"
      ><span>${label}</span>
      <textarea
        name="${name}"
        maxlength="32768"
        required
        spellcheck="false"
        rows="5"
        placeholder="${placeholder}"
      >
${initial}</textarea></label
    >${help(phrase('domain.list_hint'), phrase('domain.format'))}
  </div>`;
}
async function verifyAssignment(project, domains, node) {
  if (node !== state.node) throw new MessageError(phrase('disk.moved'));
  checkDomains(project, domains);
  const latest = (await call('projects', {}, undefined, node)).find((p) => p.id === project.id);
  if (
    state.node !== node ||
    !latest ||
    !destinationAllowed(latest) ||
    latest.template !== project.template ||
    editRevision(latest) !== editRevision(project)
  )
    throw new MessageError(phrase('domain.changed'));
  checkDomains(latest, domains);
}
const drafts = new WeakMap();
function remember(f, projects) {
  drafts.set(f, { node: state.node, projects });
}
function draft(f) {
  const saved = drafts.get(f);
  if (!saved || saved.node !== state.node || !f.isConnected || !f.closest('dialog[open]'))
    throw new MessageError(phrase('disk.moved'));
  return saved;
}
function destination(names = []) {
  const selectTarget = names.length > 0;
  const reserved = reservedNames(gateway, true);
  return select(
    'target',
    phrase('domain.destination'),
    [
      selectTarget ? ['-', phrase('domain.choose')] : ['', phrase('domain.keep')],
      ...(canPublish() && !names.some((host) => reserved.has(host))
        ? [['@panel', phrase('release.panel')]]
        : []),
      ...apps().map((p) => [p.id, p.project + ' · ' + p.instance]),
    ],
    selectTarget ? '-' : '',
  );
}
function addNames(names) {
  dialog(
    names.length ? phrase('domain.assign_many') : phrase('domain.add_many'),
    form(
      'save-domains',
      html`
        ${nameBox('names', phrase('domain.names'), 'example.org\nwww.example.org', names.join('\n'))}
        ${destination(names)} ${toggle('asZones', phrase('domain.also_zones'), false)}
      `,
      names.length ? phrase('domain.assign') : phrase('action.add'),
    ),
    phrase('domain.free_hint'),
  );
  remember($('[data-form=save-domains]'), apps());
}
on('add-domains', () => addNames([]));
on('assign-name', (host) => addNames([host]));
on('assign-picked', () => addNames([...picked]));
on('new-subdomain', (base) => {
  dialog(
    phrase('domain.create_sub'),
    form(
      'subdomain',
      html`
        <div class="domain-pair">
          ${field('prefix', phrase('domain.subdomain'), '', { placeholder: 'app', required: true, maxLength: 190 })}${chooseZone(book.zones, base)}
        </div>
        <div class="hostname-preview break" role="status"></div>
        ${destination()}
      `,
      phrase('domain.create'),
    ),
    phrase('domain.wildcard'),
  );
  const f = $('[data-form=subdomain]');
  remember(f, apps());
  f.oninput = () => {
    f.querySelector('.hostname-preview').textContent =
      (f.elements.prefix.value.trim().toLowerCase() || 'app') + '.' + f.elements.zone.value;
  };
  f.oninput();
});
async function assign(names, target, asZones, f) {
  const { node, projects } = draft(f);
  if (target === '-') throw new MessageError(phrase('domain.target'));
  const app = projects.find((p) => p.id === target);
  const occupied = rows.find(
    (r) => r.kind !== 'free' && names.includes(r.host) && r.instance !== target,
  );
  if (target && occupied)
    throw new MessageError(phrase('domain.occupied', { host: occupied.host }));
  const reserved = reservedNames(gateway, target === '@panel');
  const conflict = names.find((host) => reserved.has(host) && !app?.domains.includes(host));
  if (target && conflict) throw new MessageError(phrase('domain.occupied', { host: conflict }));
  if (target === '@panel' && names.length !== 1) throw new MessageError(phrase('domain.one_panel'));
  const next = app ? [...new Set([...app.domains, ...names])] : [];
  if (next.length > nameLimit) throw new MessageError(phrase('domain.limit'));
  if (target && target !== '@panel' && !app) throw new MessageError(phrase('domain.unavailable'));
  const submit = f.querySelector('[type=submit]');
  submit.disabled = true;
  const restore = pendingContent(submit, phrase('release.saving'));
  try {
    if (app) await verifyAssignment(app, next, node);
    if (!f.isConnected || state.node !== node) return;
    await changeCatalog('add', names, asZones, node);
    if (!f.isConnected || state.node !== node) return;
    if (target === '@panel') return await stagePanel(names[0], f);
    if (app && next.length !== app.domains.length) {
      if (!app.config_version) await verifyAssignment(app, next, node);
      if (!f.isConnected || state.node !== node || !f.closest('dialog[open]')) return;
      await submitTask(
        'bind-domains',
        { id: app.id, domains: next, previous_domains: app.domains, ...expectedBinding(app) },
        app,
        node,
      );
    }
    if (!f.isConnected || node !== state.node) return;
    close();
    toast(
      app
        ? phrase('domain.app_count', { instance: app.id, count: names.length })
        : phrase('domain.saved_count', { count: names.length }),
    );
    go('domains', app ? 'app' : asZones ? 'zones' : '');
  } finally {
    submit.disabled = false;
    restore();
  }
}
onForm('save-domains', (data, f) => assign(parseNames(data.names), data.target, !!data.asZones, f));
onForm('subdomain', (data, f) => {
  const names = parseNames(data.prefix.trim() + '.' + data.zone);
  if (names.length !== 1 || !names[0].endsWith('.' + data.zone))
    throw new MessageError(phrase('domain.one_sub'));
  return assign(names, data.target, false, f);
});
onForm('zone', async (data) => {
  await changeCatalog('add', parseNames(data.zone), true);
  toast(phrase('domain.saved_zones'));
  refresh();
});
on('use-zone', async (name) => {
  await changeCatalog('add', [name], true);
  toast(phrase('domain.zone_added'));
  go('domains', 'zones');
});
on('default-zone', async (name) => {
  await changeCatalog('default', [name]);
  toast(phrase('domain.zone_changed'));
  refresh();
});
on('remove-zone', (name) =>
  confirmAction(
    phrase('domain.remove_zone_ask', { zone: name }),
    phrase('domain.preserve'),
    phrase('batch.remove'),
    async () => {
      await changeCatalog('unzone', [name]);
      refresh();
    },
  ),
);
on('forget-name', (name) =>
  confirmAction(
    phrase('domain.remove_ask', { host: name }),
    phrase('domain.forget'),
    phrase('batch.remove'),
    async () => {
      await changeCatalog('forget', [name]);
      refresh();
    },
  ),
);
function routeFields(id, add, projects = items) {
  const p = projects.find((item) => item.id === id);
  const names = p.domains.length ? [...p.domains] : [''];
  if (add && p.domains.length && names.length < nameLimit) names.push('');
  return domainEditor(
    'host',
    names,
    p.redirect_aliases,
    routes.some((r) => r.instance === id && r.external),
    domainPolicy(p),
  );
}

function edit(host, instance) {
  const selected = instance || routes.find((r) => r.host === host)?.instance;
  const projects = items.filter((p) => destinationAllowed(p) && (!selected || p.id === selected));
  if (!projects.length) {
    dialog(
      phrase('domain.attach'),
      empty(phrase('domain.need_app'), button('go', phrase('link.projects'), { id: 'projects' })),
    );
    return;
  }
  dialog(
    selected ? phrase('domain.instance') : phrase('domain.attach'),
    form(
      'bind-domain',
      html`
        ${select(
          'id',
          phrase('common.instance'),
          projects.map((p) => [p.id, p.project + ' · ' + p.instance]),
          selected || projects[0].id,
          'host-project',
        )}
        ${chooseName(freeNames())}
        <div class="route-fields">${routeFields(selected || projects[0].id, !selected)}</div>
        <p>${phrase('domain.proxy')}</p>
      `,
      phrase('action.save'),
      host,
    ),
  );
  remember($('[data-form=bind-domain]'), projects);
}
on('bind', () => edit(''));
on('edit-domain', (host) => edit(host));
on('instance-domains', async (id, b) => {
  const node = state.node;
  const card = b.closest('[data-binding-version]');
  if (!card || card.dataset.bindingNode !== node) return;
  const [projects, addresses, catalog, addr, proxy] = await Promise.all([
    call('projects', {}, undefined, node),
    call('domains', {}, undefined, node),
    readCatalog(undefined, node),
    local() ? panel('access') : null,
    serverProxy(undefined, node),
  ]);
  if (!b.isConnected || state.node !== node || $('#modal').open) return;
  const app = projects.find((p) => p.id === id);
  if (!app || editRevision(app) !== card.dataset.bindingVersion)
    throw new MessageError(phrase('domain.addresses_changed'));
  items = projects;
  routes = addresses;
  book = catalog;
  rows = inventory(book, items, routes, addr, proxy);
  edit('', id);
});
onChange('host-project', (v, b) => {
  paint(b.form.querySelector('.route-fields'), routeFields(v, true, draft(b.form).projects));
});
onForm('bind-domain', async ({ id }, f) => {
  const names = domainValues(f);
  if (!names.domains.length) throw new MessageError(phrase('domain.required'));
  const { node, projects } = draft(f);
  const project = projects.find((item) => item.id === id);
  if (!project) throw new MessageError(phrase('domain.gone'));
  const button = f.querySelector('button[type=submit]');
  button.disabled = true;
  setText(button, phrase('domain.saving'));
  try {
    await verifyAssignment(project, names.domains, node);
    if (!f.isConnected || node !== state.node) return;
    const removed = project.domains.filter((d) => !names.domains.includes(d));
    if (removed.length) await changeCatalog('add', removed, false, node);
    if (removed.length && !project.config_version)
      await verifyAssignment(project, names.domains, node);
    if (!f.isConnected || node !== state.node || !f.closest('dialog[open]')) return;
    await submitTask(
      'bind-domains',
      { id, ...names, previous_domains: project.domains, ...expectedBinding(project) },
      project,
      node,
    );
  } finally {
    button.disabled = false;
    setText(button, phrase('action.save'));
  }
  if (!f.isConnected || node !== state.node || !f.closest('dialog[open]')) return;
  toast(phrase('domain.saved'));
  close();
  refresh();
});
on('unlink', async (host, source) => {
  const node = state.node;
  const card = source.closest('[data-instance-domains]');
  if (card && card.dataset.bindingNode !== node) return;
  const row = !card && rows.find((r) => r.kind === 'app' && r.host === host);
  const id = card ? state.id : row?.instance;
  const original = items.find((p) => p.id === id);
  const revision = card ? card.dataset.bindingVersion : original && editRevision(original);
  const previous = card
    ? card.dataset.instanceDomains.split(' ')
    : items.find((p) => p.id === id)?.domains;
  if (!previous?.includes(host) || deploying(id)) throw new MessageError(phrase('domain.refresh'));
  // The instance card has addresses, but only the route table knows whether
  // an administrator configured a separate proxy outside Arivo.
  const external = card
    ? (await call('domains', {}, undefined, node)).some((r) => r.host === host && r.external)
    : row.external;
  if (!source.isConnected || state.node !== node || $('#modal').open) return;
  const remaining = previous.filter((d) => d !== host);
  const primary = previous[0] === host;
  const effect = !remaining.length
    ? phrase('domain.last')
    : !primary
      ? phrase('domain.keep_primary', { host: previous[0] })
      : remaining.length === 1
        ? phrase('domain.become_primary', { host: remaining[0] })
        : select(
            'next_primary',
            phrase('domain.new_primary'),
            remaining.map((d) => [d, d]),
            remaining[0],
          );
  confirmDetach({
    source,
    host,
    target: id,
    detail: html`<span>${effect}</span>
      ${external ? html`<span>${phrase('domain.manual')}</span>` : ''}`,
    async check(node) {
      const current = (await call('projects', {}, undefined, node)).find((p) => p.id === id);
      if (
        !current ||
        node !== state.node ||
        editRevision(current) !== revision ||
        !destinationAllowed(current) ||
        fixedPrimary(current, host) ||
        JSON.stringify(current.domains) !== JSON.stringify(previous)
      )
        throw new MessageError(phrase('domain.stale'));
      return current;
    },
    async detach(node, project, next) {
      const domains =
        next && remaining.includes(next)
          ? [next, ...remaining.filter((d) => d !== next)]
          : remaining;
      if (!project.config_version) await verifyAssignment(project, domains, node);
      if (!source.isConnected || node !== state.node || !$('#modal').open) return;
      await submitTask(
        'bind-domains',
        { id, domains, previous_domains: previous, ...expectedBinding(project) },
        project,
        node,
      );
    },
  });
});
on('verify-dns', (host) => {
  const row = rows.find((r) => r.kind === 'app' && r.host === host);
  const app = items.find((p) => p.id === row?.instance && p.domains.includes(host));
  return openDns(app, host, book.zones, !!row?.external);
});
on('verify-domain', async (host, b) => {
  const root = b.closest('.list-row').querySelector('.check-result');
  const current = state.node;
  if (
    !host.endsWith('.test') &&
    rows.some((r) => r.host === host && r.kind === 'panel' && !r.redirect_to)
  )
    return probePanel(host, root);
  setText(root, phrase('domain.checking'));
  try {
    const r = await mutate('domain-check', { domain: host });
    if (!b.isConnected || state.node !== current) return;
    const status = joinText(
      r.local ? phrase('domain.certificate') : r.addresses.join(', '),
      ' · ',
      r.tls ? 'HTTPS · HTTP ' + r.http_status : phrase('domain.no_https'),
      r.http_status === 404 ? joinText(' · ', phrase('domain.not_found')) : '',
    );
    paint(
      root,
      html`${status}${r.local ? help(phrase('domain.hosts', { host }), phrase('domain.open_local')) : ''}`,
    );
  } catch (e) {
    failedCheck(
      root,
      host,
      e,
      rows.some((r) => r.host === host && !r.external),
      current,
    );
  }
});
