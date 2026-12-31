import { phrase, joinText, MessageError, displayFields, separateText } from './language.js';
import { compareLabels, searchKey, number, listText } from './format.js';
import {
  $,
  html,
  paint,
  pendingContent,
  on,
  button,
  card,
  field,
  dialog,
  confirmAction,
  close,
  toast,
  empty,
} from './components.js';
import { state, panel, go, refresh } from './client.js';
import { nodeName } from './targets.js';

const kinds = {
  instance: phrase('common.instance'),
  domain: phrase('common.domain'),
  proxy: phrase('navigation.proxy'),
  port: phrase('channel.port'),
  service: phrase('services.service'),
  database: phrase('metrics.database'),
  volume: phrase('docker.volume'),
};
const proofs = {
  confirmed: phrase('map.confirmed'),
  inferred: phrase('map.inferred'),
  manual: phrase('map.manual'),
};
const order = ['instance', 'database', 'domain', 'service', 'volume', 'port', 'proxy'];
const contexts = new WeakMap();
const page = () => contexts.get($('#infra-map'));
const limited = () => state.member && state.access?.role !== 'owner';
import { allowed } from './member-access.js';
const memberMap = () => allowed('panel.infrastructure');
const host = (snapshot, id) =>
  snapshot.nodes[id] || nodeName(state.nodes.find((n) => n.id === id) || { id });
function title(snapshot, row) {
  return separateText(
    [
      host(snapshot, row.node),
      row.owner && row.kind !== 'instance' ? row.owner : '',
      row.label,
    ].filter(Boolean),
  );
}
function at(row) {
  if (row.kind === 'instance') return ['project', row.owner, phrase('map.instance')];
  if (['service', 'database'].includes(row.kind))
    return row.reference
      ? ['workload', row.reference, phrase('map.service')]
      : ['project', row.owner, phrase('map.instance')];
  if (row.kind === 'domain') return ['domains', '', phrase('map.domains')];
  if (row.kind === 'proxy') return ['proxy', '', phrase('map.proxy')];
  if (row.kind === 'port') return ['ports', '', phrase('map.ports')];
  if (row.kind === 'volume') return ['cleanup', '', phrase('map.disks')];
  return null;
}
function item(snapshot, id, link, index) {
  const row = snapshot.objects[id];
  if (!row) return '';
  return html`<div class="map-neighbour">
    <button class="map-choice" type="button" data-action="map-follow" data-id="${id}">
      <small>${kinds[row.kind]} · ${host(snapshot, row.node)}</small>
      <b>${row.label}</b>
      ${row.owner && row.kind !== 'instance' ? html`<small>${row.owner}</small>` : ''}
      <span class="map-evidence">
        <span
          class="${link.evidence === 'inferred' ? 'gold' : link.evidence === 'confirmed' ? 'good' : 'muted'}"
          >${proofs[link.evidence]}</span
        >
        · ${link.reason}
      </span>
    </button>
    ${link.evidence === 'manual' && !limited() ? button('map-unlink', phrase('map.remove'), { id: index, title: phrase('map.unlink_from', { label: row.label }) }) : ''}
  </div>`;
}

// Show one real path through the selected object. Every direct neighbour
// remains available in the lists, including manual and inferred links.
function pathView(snapshot, key) {
  const confirmed = snapshot.links.filter((e) => e.evidence === 'confirmed');
  const stretch = (incoming, blocked) => {
    const next = new Map();
    for (const e of confirmed) {
      const id = incoming ? e.to : e.from;
      if (!next.has(id)) next.set(id, []);
      next.get(id).push(incoming ? e.from : e.to);
    }
    const seen = new Set([key, ...blocked]);
    const queue = [[key]];
    let best = [];
    const rank = incoming
      ? ['domain', 'proxy', 'port', 'service', 'database', 'instance']
      : ['volume', 'database', 'service', 'port', 'proxy'];
    let score = rank.length;
    for (const path of queue) {
      if (path.length >= 8) continue;
      for (const id of next.get(path.at(-1)) || []) {
        if (seen.has(id) || !snapshot.objects[id]) continue;
        seen.add(id);
        const chain = [...path, id];
        const value = rank.indexOf(snapshot.objects[id].kind);
        if (value >= 0 && value < score) {
          score = value;
          best = chain.slice(1);
        }
        if (score === 0) return best;
        queue.push(chain);
      }
    }
    return best;
  };
  const before = stretch(true, []);
  const path = [...before.reverse(), key, ...stretch(false, before)];
  if (path.length < 3) return '';
  return html`<details class="map-route" ${matchMedia('(min-width: 821px)').matches ? 'open' : ''}>
    <summary>${phrase('map.chain')}</summary>
    <ol>
      ${path.map((id) => {
        const row = snapshot.objects[id];
        const label = row.short || row.label;
        return html`<li>
          ${
            id === key
              ? html`<span aria-current="true">${label}</span>`
              : html`<button type="button" class="btn" data-action="map-follow" data-id="${id}">
                  ${label}
                </button>`
          }
        </li>`;
      })}
    </ol>
  </details>`;
}

function view(ctx) {
  const { snapshot, key } = ctx;
  const row = snapshot.objects[key];
  if (!row) return empty(phrase('map.empty'));
  const list = (incoming) => {
    const rows = snapshot.links.flatMap((e, i) =>
      (incoming ? e.to : e.from) === key ? [item(snapshot, incoming ? e.from : e.to, e, i)] : [],
    );
    return card(
      joinText(
        incoming ? phrase('map.incoming') : phrase('map.outgoing'),
        ' · ',
        number(rows.length, 0),
      ),
      rows.length ? html`<div>${rows}</div>` : empty(phrase('map.no_links')),
    );
  };
  const open = at(row);
  return html`<section class="card pad col map-focused">
      <div class="spread wrap">
        <div class="grow break">
          <small>${kinds[row.kind]} · ${host(snapshot, row.node)}</small>
          <h2>${row.label}</h2>
          ${row.owner && row.kind !== 'instance' ? html`<small>${phrase('map.instance_name', { name: row.owner })}</small>` : ''}
          ${row.reference && row.kind === 'volume' ? html`<small>${phrase('map.volume', { volume: row.reference })}</small>` : ''}
        </div>
        <div class="actions">
          ${open && !limited() ? button('map-destination', open[2], { symbol: 'external' }) : ''}
          ${!limited() && ctx.list.length > 1 ? button('map-add', phrase('map.add'), { symbol: 'plus' }) : ''}
        </div>
      </div>
      ${pathView(snapshot, key)}
      <small>${phrase('map.source')}</small>
    </section>
    <div class="map-pair">${list(true)}${list(false)}</div>`;
}
export async function infrastructure(signal) {
  const snapshot = await panel(
    'infrastructure',
    { node: state.node, all: true, target: state.id, target_type: state.tab || 'key' },
    signal,
  );
  for (const [id, row] of Object.entries(snapshot.objects))
    snapshot.objects[id] = displayFields(row, 'label', 'short');
  snapshot.links = snapshot.links.map((row) => displayFields(row, 'reason'));
  const list = Object.entries(snapshot.objects);
  // Default selection uses the stable key within the highest-ranked group.
  // Localized sort order only affects the list presented to the user.
  const rank = (a, b) => order.indexOf(a.kind) - order.indexOf(b.kind);
  const first = list.reduce(
    (selected, row) =>
      !selected ||
      rank(row[1], selected[1]) < 0 ||
      (row[1].kind === selected[1].kind && row[0] < selected[0])
        ? row
        : selected,
    null,
  );
  const key = snapshot.selected || (!state.id && first?.[0]);
  const ctx = { snapshot, key, list, rank, node: state.node };
  return {
    view: html`<div class="col">
      <div class="spread wrap">
        <div class="actions">
          ${button('go', limited() ? phrase('navigation.overview') : phrase('navigation.servers'), { id: limited() ? 'overview' : 'nodes' })}${button('retry', phrase('action.refresh'), { symbol: 'rotate' })}
        </div>
        ${button('map-choose', phrase('map.choose'), { kind: 'primary', disabled: !list.length })}
      </div>
      ${snapshot.partial ? html`<div class="offline break">${phrase('map.partial')} ${listText(snapshot.unavailable.map((id) => host(snapshot, id)))}</div>` : ''}
      <div id="infra-map" class="col" aria-live="polite">
        ${state.id && !key ? empty(phrase('map.gone')) : view(ctx)}
      </div>
    </div>`,
    mount() {
      contexts.set($('#infra-map'), ctx);
    },
  };
}
on('map-instance', (id) => go('infrastructure', id, 'instance'));
on('map-service', (id) => go('infrastructure', id, 'service'));
on('map-destination', () => {
  const ctx = page();
  const row = ctx.snapshot.objects[ctx.key];
  const [route, id] = at(row);
  if (row.node === state.node) return go(route, id);
  window.dispatchEvent(new CustomEvent('task-open', { detail: { node: row.node, route, id } }));
});
function focus(ctx, id) {
  if (!ctx || ctx !== page() || ctx.node !== state.node || !ctx.snapshot.objects[id]) return;
  ctx.key = id;
  state.id = id;
  state.tab = 'key';
  history.replaceState(
    { arivoNode: state.node },
    '',
    '#infrastructure/' + encodeURIComponent(id) + '/key',
  );
  paint('#infra-map', view(ctx));
  const region = $('#infra-map');
  region.scrollIntoView({ block: 'start' });
  $('[data-action=map-choose]')?.focus({ preventScroll: true });
}
on('map-follow', (id) => focus(page(), id));
const searchPanels = new WeakMap();
window.addEventListener('language-changed', () => searchPanels.get($('#map-options'))?.());
function choose(ctx, add) {
  const { snapshot, key } = ctx;
  dialog(
    add ? phrase('map.depends_on') : phrase('map.resources'),
    html`<div class="col">
      ${add ? html`<small class="break">${phrase('map.consumer', { name: title(snapshot, snapshot.objects[key]) })}</small>` : ''}
      ${field('q', phrase('map.search'), '', { type: 'search' })}
      <div id="map-options" class="map-options" data-preserve-scroll></div>
    </div>`,
  );
  const search = $('#modal input[name=q]');
  const choices = ctx.list.filter(([id]) => !add || id !== key);
  // Build once per language. Typing in a large map only filters the prepared index.
  let index;
  function localize() {
    index = choices
      .map(([id, row]) => {
        const name = String(title(snapshot, row));
        return {
          id,
          row,
          name,
          query: searchKey(kinds[row.kind] + ' ' + name + ' ' + row.reference),
        };
      })
      .sort((a, b) => ctx.rank(a.row, b.row) || compareLabels(a.name, b.name));
    render();
  }
  function render() {
    const q = searchKey(search.value.trim());
    const matches = index.filter(({ query }) => query.includes(q));
    paint(
      '#map-options',
      html`<small aria-live="polite">${phrase('map.found', { count: matches.length })}</small> ${
          matches.length
            ? matches
                .slice(0, 120)
                .map(
                  ({ id, row }) =>
                    html`<button
                      type="button"
                      data-action="${add ? 'map-save' : 'map-pick'}"
                      data-id="${id}"
                      class="map-choice"
                    >
                      <b>${row.label}</b
                      ><small
                        >${kinds[row.kind]} ·
                        ${host(snapshot, row.node)}${row.owner && row.kind !== 'instance' ? ' · ' + row.owner : ''}</small
                      >
                    </button>`,
                )
            : empty(phrase('map.refine'))
        }
        ${matches.length > 120 ? html`<small>${phrase('map.limit')}</small>` : ''}`,
    );
  }
  search.oninput = render;
  searchPanels.set($('#map-options'), localize);
  localize();
  search.focus();
}
on('map-choose', () => choose(page(), false));
on('map-add', () => choose(page(), true));
on('map-pick', (id) => {
  close();
  focus(page(), id);
});
function update(ctx, link, remove) {
  const { snapshot } = ctx;
  const a = snapshot.objects[link.from],
    b = snapshot.objects[link.to];
  const instruction = remove ? phrase('map.remove_effect') : phrase('map.add_effect');
  confirmAction(
    remove ? phrase('map.unlink') : phrase('map.add_title'),
    html`<span class="break"
      >${phrase('map.relation', { from: title(snapshot, a), to: title(snapshot, b) })}
      ${instruction}</span
    >`,
    remove ? phrase('map.remove') : phrase('action.add'),
    async () => {
      if (ctx !== page() || ctx.node !== state.node) throw new MessageError(phrase('map.changed'));
      await panel('infrastructure-link', {
        node: a.node,
        other_node: b.node,
        from: link.from,
        to: link.to,
        action: remove ? 'remove' : 'add',
      });
      close();
      refresh();
      toast(remove ? phrase('map.removed') : phrase('map.added'));
    },
    remove ? 'danger' : 'primary',
  );
}
on('map-save', (to) => update(page(), { from: page().key, to }, false));
on('map-unlink', (index) => update(page(), page().snapshot.links[Number(index)], true));

export async function stopMessage(warning, kind, id, trigger) {
  if (!state.serverTools) return warning;
  if (limited() && !memberMap())
    return html`${warning}<span class="map-warning">${phrase('map.requires_access')}</span>`;
  const label = trigger.getAttribute('aria-labelledby');
  const status = 'impact-' + crypto.getRandomValues(new Uint32Array(2)).join('-');
  trigger.disabled = true;
  trigger.setAttribute('aria-busy', 'true');
  trigger.setAttribute('aria-labelledby', status);
  const restore = pendingContent(
    trigger,
    html`<span class="task-ring" aria-hidden="true"></span
      ><span role="status">${phrase('map.checking')}</span>
      <span id="${status}" hidden>${phrase('map.checking_before_stop')}</span>`,
  );
  let data;
  try {
    data = await panel(
      'infrastructure',
      { node: state.node, all: true, impact: true, target: id, target_type: kind },
      AbortSignal.timeout(11000),
    ).catch(() => null);
  } finally {
    restore();
    trigger.disabled = false;
    trigger.removeAttribute('aria-busy');
    if (label === null) trigger.removeAttribute('aria-labelledby');
    else trigger.setAttribute('aria-labelledby', label);
  }
  return html`${warning}
  ${data?.included.length ? html`<span class="map-warning">${phrase('map.components', { list: listText(data.included.map((v) => v.label)) })}</span>` : ''}
  ${
    data?.affected.length
      ? html`<span class="map-warning"
          ><b>${phrase('map.affected')}</b>
          ${data.affected.map((v) => html`<span>${title(data, v)} · ${proofs[v.evidence]}</span>`)}</span
        >`
      : ''
  }
  ${
    !data || data.partial
      ? html`<span class="map-warning gold">${phrase('map.incomplete')}</span>`
      : !data.affected.length
        ? html`<span class="map-warning">${phrase('map.none')}</span>`
        : ''
  }`;
}
