import {
  displayFields,
  phrase,
  joinText,
  setText,
  separateText,
  errorText,
  MessageError,
} from './language.js';
import { compareLabels, searchKey, number } from './format.js';
import {
  $,
  html,
  paint,
  field,
  select,
  on,
  onChange,
  onForm,
  button,
  iconButton,
  heading,
  card,
  empty,
  stamp,
  dialog,
  close,
  form,
  facts,
  toast,
} from './components.js';
import { state, call, panel, go, refresh } from './client.js';
import { nodeName } from './targets.js';
import { refreshBell } from './delegation.js';
import { systemPackages } from './packages.js';
import { offerTag } from './template-images.js';
import { reviewImageOffer } from './template-update.js';
import { accessIssue, accessNode, accessNote } from './server-access.js';

const kind = {
  system: phrase('software.os'),
  panel: 'Arivo',
  package: phrase('grant.packages'),
  runtime: phrase('release.components'),
  service: phrase('services.units'),
  container: phrase('services.containers'),
  app: phrase('care.apps'),
  image: phrase('software.images'),
  template: phrase('software.templates'),
  catalog: phrase('software.catalog'),
};
const status = {
  unknown: phrase('state.no_data'),
  unchanged: phrase('unit.unchanged'),
  available: phrase('software.update'),
  review: phrase('software.launch'),
  'new-tag': phrase('software.tag'),
  major: phrase('software.branch'),
  error: phrase('software.error'),
  observed: phrase('release.installed'),
  pinned: phrase('software.pinned'),
  local: phrase('software.local'),
};
const nameOf = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const display = (row, field) => displayFields(row, field)[field];
const compact = (v) =>
  typeof v === 'object' && v
    ? v
    : v?.startsWith('sha256:')
      ? v.slice(0, 19) + '…'
      : /^[a-f0-9]{40,64}$/i.test(v)
        ? v.slice(0, 12) + '…'
        : v || '—';
const targetVersion = (row) =>
  row.offers?.find((o) => !o.snoozed)?.version || row.available || row.next_tag || row.major;
const targetLabel = (row) => {
  const offer = row.offers?.find((o) => !o.snoozed);
  return offer ? display(offer, 'version') : display(row, 'available') || row.next_tag || row.major;
};
const ready = (row) =>
  !row.stale && (!!targetVersion(row) || row.status === 'review') && !row.snoozed;
let current;
on('project-versions', (id) => go('updates', 'project', id));
on('node-components', (node) => {
  if (node === state.node) go('components');
  else
    window.dispatchEvent(
      new CustomEvent('task-open', { detail: { node, route: 'components', id: '' } }),
    );
});
function results(rows, more, offset) {
  return html`<div class="component-grid">
      ${rows.map(
        (r, i) =>
          html`<button
            type="button"
            class="component-entry"
            data-action="component-detail"
            data-id="${offset + i}"
          >
            <span class="break"
              ><b>${display(r, 'name')}</b
              ><small
                >${kind[r.kind] || r.kind} ·
                ${nameOf(r.node)}${r.project && r.project !== r.name ? ' · ' + r.project : ''}</small
              ></span
            >
            <code class="break"
              >${compact(display(r, 'version'))}
              ${targetVersion(r) ? joinText(' → ', compact(targetLabel(r))) : ''}</code
            >
            <span class="${r.important ? 'warn' : ready(r) ? 'good' : 'soft'}"
              >${r.stale ? phrase('software.review') : r.snoozed ? phrase('software.deferred') : r.important ? phrase('software.important') : r.offers?.some((o) => o.snoozed) ? phrase('software.update') : status[r.status] || '—'}</span
            >
          </button>`,
      )}
    </div>
    ${
      offset || more
        ? html`<div class="actions end">
            ${button('component-page', phrase('action.back'), { id: -1, disabled: !offset })}
            ${button('component-page', phrase('software.next'), { id: 1, disabled: !more })}
          </div>`
        : ''
    }`;
}
function render(reset = true) {
  const area = $('#component-results'),
    filters = $('#component-filters');
  if (!area || !filters || !current) return;
  if (reset) current.page = 0;
  const data = Object.fromEntries(new FormData(filters));
  const q = searchKey((data.search || '').trim());
  const filtered = current.rows.filter(
    (row) =>
      (!data.node || row.node === data.node) &&
      (!data.kind || row.kind === data.kind) &&
      (!q ||
        searchKey(
          [display(row, 'name'), display(row, 'source'), row.project, row.service].join(' '),
        ).includes(q)) &&
      (!data.filter ||
        {
          updates: ready(row),
          important: ready(row) && row.important,
          problems: row.stale || ['unknown', 'error', 'review'].includes(row.status),
          later: row.snoozed || row.offers?.some((o) => o.snoozed),
          managed: row.managed,
          other: !row.managed,
        }[data.filter]),
  );
  current.filtered = filtered;
  const size = current.versions ? 10 : 50;
  const offset = current.page * size;
  paint(
    area,
    html`<div class="spread wrap">
        <small>${phrase('software.found', { count: filtered.length })}</small>
        ${filtered.length ? html`<small>${number(offset + 1, 0)}–${number(Math.min(filtered.length, offset + size), 0)}</small>` : ''}
      </div>
      ${
        filtered.length
          ? results(filtered.slice(offset, offset + size), offset + size < filtered.length, offset)
          : empty(current.rows.length ? phrase('software.refine') : phrase('software.no_snapshot'))
      }`,
  );
}
function listView(servers, versions) {
  const rows = servers.flatMap((v) =>
    v.rows.map((r) => ({ ...r, node: v.node, checked: r.checked ?? v.checked })),
  );
  rows.sort(
    (a, b) =>
      Number(ready(b)) - Number(ready(a)) ||
      Number(b.important) - Number(a.important) ||
      compareLabels(String(display(a, 'name')), String(display(b, 'name'))),
  );
  const filtered = state.route === 'updates' && state.id === 'project' ? state.tab : '';
  const actions = versions
    ? html`${button('software-check', phrase('software.check'), { kind: 'primary', id: 'updates', symbol: 'rotate' })}${button('job-open', phrase('software.schedule'), { id: 'updates' })}${button('arivo-versions', phrase('navigation.upgrade'))}`
    : html`${button('software-check', phrase('services.reload'), { kind: 'primary', id: 'inventory', symbol: 'rotate' })}${button('job-open', phrase('software.schedule'), { id: 'inventory' })}${state.accessVersion >= 4 ? button('os-install', phrase('action.install'), { symbol: 'plus' }) : ''}`;
  const pending = rows.filter(ready);
  const fields = html`<form
    id="component-filters"
    class="component-filters"
    data-form="component-search"
  >
    ${field('search', phrase('software.search'), filtered, { type: 'search', placeholder: phrase('software.search_help') })}
    ${servers.length > 1 ? select('node', phrase('common.server'), [['', phrase('software.servers')], ...servers.map((s) => [s.node, nameOf(s.node)])], filtered ? state.node : '') : ''}
    ${select('kind', phrase('software.type'), [['', phrase('software.all_types')], ...Object.entries(kind)], '')}
    ${select(
      'filter',
      versions ? phrase('software.status') : phrase('audit.management'),
      versions
        ? [
            ['', phrase('software.all_results')],
            ['updates', phrase('navigation.updates')],
            ['important', phrase('software.priorities')],
            ...(state.accessVersion >= 5 ? [['security', phrase('navigation.security')]] : []),
            ['problems', phrase('software.review')],
            ['later', phrase('software.snoozed')],
          ]
        : [
            ['', phrase('inbox.all')],
            ['managed', phrase('software.managed')],
            ['other', phrase('software.external')],
          ],
      versions && pending.length && !filtered ? 'updates' : '',
    )}
  </form>`;
  const view = card(
    versions ? phrase('software.updates') : phrase('software.components'),
    html`<div class="col">
      ${versions ? '' : html`<div class="actions">${button('go', phrase('software.services'), { id: 'services' })}${button('go', phrase('navigation.updates'), { id: 'updates' })}</div>`}
      <div class="spread wrap">
        <small
          >${versions ? phrase('software.ready', { count: pending.length, important: pending.filter((r) => r.important).length }) : phrase('software.detected', { count: rows.length })}</small
        >
        <div class="actions">${actions}</div>
      </div>
      ${
        versions && state.accessVersion >= 4
          ? html`<div class="actions">
              ${button('os-target', phrase('jobs.packages'), { symbol: 'layers' })}
              ${button('wave-open', phrase('software.select_apps'), { symbol: 'projects' })}
              ${state.accessVersion >= 5 ? button('insights-open', phrase('navigation.security'), { symbol: 'security' }) : ''}
            </div>`
          : ''
      }
      <div class="col">
        ${servers.map(
          (s) =>
            html`<div>
              <small class="break"
                >${nameOf(s.node)} ·
                ${s.online ? '' : joinText(phrase('software.offline'), ' ')}${s.checked ? stamp(s.checked) : phrase('software.no_data')}${s.reboot ? joinText(' ', phrase('software.reboot')) : ''}</small
              >
              ${versions && s.apps_checked !== undefined ? html`<small>${phrase('software.apps', { time: s.apps_checked ? stamp(s.apps_checked) : phrase('software.never') })}</small>` : ''}
              ${s.metadata ? html`<small>${phrase('software.metadata', { time: stamp(s.metadata) })}</small>` : ''}
              ${s.warnings?.map((w, i) => html`<small class="warn break">${s.warning_keys?.[i] ? phrase(s.warning_keys[i]) : w}</small>`)}
            </div>`,
        )}
      </div>
      <small>${versions ? phrase('software.check_help') : phrase('software.source_help')}</small>
      <div id="component-progress" role="status" hidden></div>
      ${fields}
      <div id="component-results" class="col"></div>
    </div>`,
  );
  return {
    view,
    mount() {
      current = { servers, rows, versions, page: 0 };
      $('#component-filters').oninput = () => {
        const f = $('#component-filters').elements;
        if (f.filter.value !== 'security') return render();
        const selected = f.node?.value || state.node;
        if (selected === state.node) go('updates', 'security');
        else
          window.dispatchEvent(
            new CustomEvent('task-open', {
              detail: { node: selected, route: 'updates', id: 'security' },
            }),
          );
      };
      render();
    },
  };
}
on('os-target', () => {
  const selected = $('#component-filters')?.elements.node?.value || state.node;
  if (selected === state.node) go('updates', 'system');
  else
    window.dispatchEvent(
      new CustomEvent('task-open', { detail: { node: selected, route: 'updates', id: 'system' } }),
    );
});
export async function software(signal) {
  if (state.accessVersion >= 4 && state.id === 'install') return systemPackages(signal, true);
  const snapshot = await panel('software', { node: state.node }, signal);
  return listView([snapshot], false);
}
export async function versionCenter(signal) {
  if (state.accessVersion < 2) return null;
  const data = await panel('update-center', {}, signal);
  return listView(data.servers, true);
}
onForm('component-search', () => render());
on('arivo-versions', () => go('updates', 'panel'));
on('component-page', (n) => {
  current.page += Number(n);
  render(false);
  $('#component-results').scrollIntoView({ block: 'start' });
});
on('software-check', async (kind, b) => {
  const progress = $('#component-progress');
  const filter = $('#component-filters').elements.node?.value;
  const nodes = current.servers.filter((n) => !filter || filter === n.node);
  const messages = [];
  progress.hidden = false;
  b.disabled = true;
  try {
    for (const node of nodes) {
      setText(progress, phrase('software.checking', { server: nameOf(node.node) }));
      try {
        const result = await panel(kind === 'inventory' ? 'scan-software' : 'scan-updates', {
          node: node.node,
        });
        messages.push(
          phrase('software.checked_count', { server: nameOf(node.node), count: result.count }),
        );
      } catch (e) {
        messages.push(joinText(nameOf(node.node), ' · ', errorText(e)));
      }
    }
    if (!b.isConnected) return;
    const updated = current.versions
      ? (await panel('update-center')).servers
      : [await panel('software', { node: state.node })];
    if (!b.isConnected) return;
    const area = b.closest('.card');
    const next = listView(updated, current.versions);
    const parent = area.parentNode;
    const tmp = document.createElement('div');
    paint(tmp, next.view);
    parent.replaceChild(tmp.firstElementChild, area);
    next.mount();
    $('#component-progress').hidden = false;
    setText($('#component-progress'), separateText(messages, ' / '));
    refreshBell();
  } finally {
    b.disabled = false;
  }
});

const viewed = new WeakMap();
function originalRow(el) {
  const saved = viewed.get(el.closest('[data-component-view]'));
  const row = saved?.row;
  const match = row && current.rows.find((r) => r.node === row.node && r.key === row.key);
  if (
    !match ||
    saved.node !== state.node ||
    saved.owner !== state.owner ||
    saved.route !== location.hash ||
    [
      'version',
      'source',
      'link',
      'project',
      'service',
      'deployment',
      'kind',
      'template_image_tags',
      'image_offer_service',
    ].some((k) => match[k] !== row[k])
  )
    throw new MessageError(phrase('software.changed'));
  return { row, match };
}
on('component-detail', (id) => {
  const row = current.filtered[Number(id)];
  const node = accessNode(row.node);
  const blocked =
    row.template_image_tags &&
    accessIssue('app-deploy', {
      node,
      unsupported: node?.template_image_tags ? '' : phrase('template_tag.legacy'),
    });
  const destination = row.project
    ? 'project'
    : row.kind === 'catalog'
      ? 'templates'
      : row.kind === 'panel'
        ? 'updates'
        : row.service
          ? 'services'
          : '';
  dialog(
    display(row, 'name'),
    html`<div class="col" data-component-view>
      ${facts([
        [phrase('common.server'), nameOf(row.node)],
        [phrase('software.type'), kind[row.kind]],
        ...(row.kind === 'panel' &&
        (/^\d+\.\d+\.\d+-/.test(row.available) || /^\d+\.\d+\.\d+-/.test(row.version))
          ? [[phrase('software.release_type'), phrase('release.prerelease')]]
          : []),
        [phrase('release.installed'), display(row, 'version') || phrase('software.unknown')],
        ...(!current.versions || !row.offers?.length
          ? [[phrase('audit.available'), targetLabel(row) || phrase('software.no_offer')]]
          : []),
        [phrase('traffic.source'), display(row, 'source')],
        [phrase('software.architecture'), row.arch],
        [phrase('software.checked'), row.checked ? stamp(row.checked) : phrase('release.never')],
        [phrase('audit.management'), row.managed ? 'Arivo' : phrase('software.other')],
        ...(row.service ? [[phrase('audit.service'), row.service]] : []),
        ...(row.project ? [[phrase('common.instance'), row.project]] : []),
      ])}
      <small
        >${display(row, 'detail') || status[row.status]}${row.restart ? joinText(' ', phrase('software.may_restart')) : ''}</small
      >
      ${row.kind === 'package' ? html`<small>${phrase('software.no_command')}</small>` : ''}
      ${
        row.kind === 'service' && !current.versions
          ? form(
              'version-source',
              select(
                'source',
                phrase('software.version_source'),
                [
                  ['', phrase('software.unassigned')],
                  ...current.rows
                    .filter((c) => ['package', 'image', 'runtime', 'app'].includes(c.kind))
                    .map((c) => [
                      c.key,
                      joinText(display(c, 'name'), ' · ', display(c, 'version') || '—'),
                    ]),
                ],
                row.link,
              ),
              phrase('software.save'),
              id,
            )
          : ''
      }
      <div class="actions">
        ${destination ? button('component-open', row.project ? phrase('docker.open_instance') : row.kind === 'catalog' ? phrase('inbox.templates') : row.kind === 'panel' ? phrase('software.arivo') : phrase('overview.services'), { id }) : ''}
      </div>
      ${row.stale ? html`<small class="warn">${phrase('software.stale')}</small>` : ''}
      ${accessNote(blocked, { refresh: row.node === state.node })}
      ${
        current.versions
          ? row.offers?.map((offer, index) => {
              const ref = { id: index };
              const tag = !blocked && offerTag(row, offer);
              return html`<div class="col">
                <b class="break">${display(offer, 'label')} · ${display(offer, 'version')}</b>
                <div class="actions">
                  ${tag ? button('component-review-tag', phrase(offer.kind === 'major' ? 'template_tag.major' : 'template_tag.review', { tag }), { ...ref, kind: 'primary' }) : ''}
                  ${
                    offer.snoozed
                      ? button('version-resume', phrase('software.resume'), ref)
                      : html`${button('version-day', phrase('software.remind'), ref)}${button('version-skip', phrase('software.skip', { version: compact(display(offer, 'version')) }), ref)}`
                  }
                </div>
              </div>`;
            })
          : ''
      }
    </div>`,
  );
  viewed.set($('#modal [data-component-view]'), {
    row,
    node: state.node,
    owner: state.owner,
    route: location.hash,
  });
});
onForm('version-source', async ({ source }, form) => {
  const { row } = originalRow(form);
  await panel('version-source', { node: row.node, key: row.key, source });
  if (!form.isConnected) return;
  close();
  refresh();
});
on('component-open', (_, button) => {
  const { row } = originalRow(button);
  close();
  const route = row.project
    ? 'project'
    : row.kind === 'catalog'
      ? 'templates'
      : row.kind === 'panel'
        ? 'updates'
        : 'services';
  if (row.kind === 'panel') return go('updates', 'panel');
  if (row.node === state.node) go(route, row.project);
  else
    window.dispatchEvent(
      new CustomEvent('task-open', { detail: { node: row.node, route, id: row.project } }),
    );
});
for (const action of ['day', 'skip', 'resume', 'review'])
  on(action === 'review' ? 'component-review-tag' : 'version-' + action, async (id, button) => {
    const { row, match } = originalRow(button);
    const offer = row.offers[Number(id)];
    if (
      !offer ||
      !match.offers?.some(
        (o) => o.kind === offer.kind && o.version === offer.version && o.snoozed === offer.snoozed,
      )
    )
      throw new MessageError(phrase('software.changed_offer'));
    if (action === 'review') return reviewImageOffer(match, offer);
    await panel('version-reminder', {
      node: row.node,
      key: row.key,
      offer: offer.kind,
      version: offer.version,
      action,
    });
    if (!button.isConnected) return;
    close();
    toast(
      action === 'resume'
        ? phrase('software.enabled')
        : action === 'skip'
          ? phrase('software.skipped')
          : phrase('software.tomorrow'),
    );
    refresh();
  });
