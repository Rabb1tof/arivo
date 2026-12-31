import { phrase, joinText, separateText, MessageError } from './language.js';
import { listText } from './format.js';
import { commandSummary } from './legacy.js';
import { reviewText } from './launch-text.js';
import {
  $,
  html,
  field,
  area,
  select,
  form,
  button,
  on,
  onForm,
  dialog,
  close,
  toast,
  stamp,
  heading,
  card,
} from './components.js';
import { state, signedIn, call, mutate, requestId, go } from './client.js';
import { nodeName } from './targets.js';

const screens = new WeakMap();
const checkedAccess = new WeakMap();
const owner = () => !state.member || state.access?.role === 'owner';
const selected = () => state.nodes.find((n) => n.id === state.node);
const here = () => nodeName(selected());
const visible = () => state.accessVersion >= 8 && owner();
const id64 = (v) => typeof v === 'string' && /^[a-f0-9]{64}$/.test(v);
const enabled = (n) => n?.snapshot?.privileges?.enabled ?? checkedAccess.get(n);
const olderAgent = (n) => !n.local && /^v?0\.(?:\d|1[0-8])\./.test(n.version || '');
function unavailable() {
  const n = selected();
  if (!n?.online) return phrase('link.offline');
  if (n.broker === false) return phrase('link.executor');
  if (n.control === false) return phrase('link.observer');
  if (!enabled(n)?.includes('compose-link')) {
    if (olderAgent(n)) return phrase('link.upgrade');
    return !Array.isArray(enabled(n))
      ? phrase('link.no_permissions')
      : phrase('link.permission', { command: 'sudo arivo settings --enable compose-link' });
  }
  return '';
}
export async function composeLinks(signal, node = state.node) {
  if (!visible() || node !== state.node) return [];
  const n = selected();
  // At startup a metrics snapshot may precede the broker's permissions.
  // Read only this owner's selected server, never infer a grant from its version.
  if (
    n?.online &&
    n.control !== false &&
    (n.local ? n.broker === true : n.broker !== false) &&
    n.version &&
    !olderAgent(n) &&
    !Array.isArray(n.snapshot?.privileges?.enabled)
  ) {
    const rights = await call('server-permissions', {}, signal, node).catch(() => null);
    if (n !== selected() || signal?.aborted || !visible()) return null;
    if (Array.isArray(rights?.enabled)) checkedAccess.set(n, rights.enabled);
    else checkedAccess.delete(n);
  }
  if (unavailable()) return [];
  const result = await call('compose-links', {}, signal, node).catch(() => null);
  return Array.isArray(result?.links) ? result.links : null;
}
export function composeEntry(group, inventory) {
  if (!visible() || !group || group.instances.size) return '';
  const row = inventory.composeLinks?.find((item) => item.project === group.name);
  const reason =
    unavailable() ||
    (inventory.composeLinks == null
      ? phrase('link.links_unknown')
      : inventory.unreachable ||
          inventory.limited ||
          !inventory.sources?.docker?.complete ||
          group.items.some((v) => v.stale)
        ? phrase('link.full_list')
        : '');
  if (row)
    return html`<div class="actions">
      ${button('compose-card', phrase('link.open_linked'), { id: row.project, symbol: 'projects' })}
    </div>`;
  return html`<div class="col tight">
    <div>
      ${button('compose-inspect', phrase('link.manage'), { id: group.items[0].id, disabled: !!reason, symbol: 'projects' })}
    </div>
    ${reason ? html`<small class="break">${here()} · ${reason}</small>` : html`<small>${phrase('link.first_check')}</small>`}
  </div>`;
}
export function linkedCards(links) {
  if (!links) return html`<p class="gold">${phrase('link.list_error')}</p>`;
  return links.map(
    (v) =>
      html`<section class="card pad col tight" data-linked-project>
        <div class="spread wrap">
          <h3 class="break">${v.project}</h3>
          ${button('compose-card', phrase('link.open'), { id: v.project, symbol: 'projects', title: joinText(phrase('link.open_linked'), ' ', v.project) })}
        </div>
        <span>${phrase('link.linked')}</span>
        <small
          >${phrase('link.verified_count', { count: v.ids.length })} ·
          ${stamp(v.created)}${v.draft ? joinText(' ', phrase('link.draft_exists')) : ''}</small
        >
      </section>`,
  );
}
on('compose-card', (project) => {
  close();
  go('compose-link', project);
});
on('compose-groups', () => go('services', 'docker', 'groups'));

function live(screen) {
  return (
    screen &&
    screens.get(screen.root) === screen &&
    screen.root.isConnected &&
    screen.root.closest('dialog[open]') &&
    state.node === screen.node &&
    visible() &&
    signedIn()
  );
}
function screenFor(element) {
  const screen = screens.get(element.closest('[data-compose-screen]'));
  if (!live(screen)) throw new MessageError(phrase('link.stale'));
  return screen;
}
function show(title, screen, body) {
  dialog(
    title,
    html`<div class="col break compose-review" data-compose-screen>
      <b>${screen.project} · ${here()}</b>${body}
    </div>`,
  );
  screen.root = $('dialog [data-compose-screen]');
  screens.set(screen.root, screen);
}
const split = (s) =>
  s
    .split(/[,\n]/)
    .map((s) => s.trim())
    .filter(Boolean);
function fields(v) {
  const s = v.input || {};
  return form(
    'compose-source',
    html`
      <small>${phrase('link.verify')}</small>
      <details ${v.input ? 'open' : ''}>
        <summary>${phrase('link.source')}</summary>
        <div class="col">
          <small
            >${phrase('link.allowed_folder', { path: '/srv/arivo/sources/' + v.project })}</small
          >
          ${field('directory', phrase('link.directory'), s.directory || '', { placeholder: phrase('link.labels') })}
          ${area('files', phrase('link.files'), s.files || '', 'compose.yaml\ncompose.override.yaml', 2)}
          ${area('environment', phrase('link.environment'), s.environment || '', phrase('link.per_line'), 2)}
          <small>${phrase('link.names')}</small>
          ${field('profiles', phrase('link.profiles'), s.profiles || '', { placeholder: phrase('link.comma') })}
          ${field('replicas', phrase('link.replicas'), s.replicas || '', { placeholder: 'api=2, worker=3' })}
          ${field('commit', phrase('link.git'), s.commit || '', { placeholder: phrase('link.head') })}
          <small>${phrase('link.local_only')}</small>
        </div>
      </details>
      <div class="actions">${button('close', phrase('link.observe'))}</div>
    `,
    phrase('link.compare'),
  );
}
export function startLink(group) {
  if (
    !visible() ||
    unavailable() ||
    !group ||
    group.instances.size ||
    group.items.some((v) => v.stale)
  )
    throw new MessageError(unavailable() || phrase('link.refresh'));
  const selection = {
    project: group.name,
    engine: group.items[0].docker.engine,
    ids: group.items.map((v) => v.docker.id).sort(),
  };
  if (!id64(selection.engine) || !selection.ids.length || !selection.ids.every(id64))
    throw new MessageError(phrase('link.no_ids'));
  const s = { project: group.name, selection, node: state.node };
  show(phrase('navigation.external_compose'), s, fields(s));
}
function sourceInput(d) {
  const replicas = {};
  for (const entry of split(d.replicas)) {
    const m = /^([A-Za-z0-9][A-Za-z0-9_.-]*)=([1-9]\d?)$/.exec(entry);
    if (!m || Number(m[2]) > 64 || Object.hasOwn(replicas, m[1]))
      throw new MessageError(phrase('link.scale_example'));
    replicas[m[1]] = Number(m[2]);
  }
  return {
    directory: d.directory.trim(),
    files: split(d.files),
    environment: split(d.environment),
    profiles: split(d.profiles),
    commit: d.commit.trim(),
    replicas,
  };
}

const problems = {
  directory: phrase('link.root'),
  input: phrase('link.unavailable_file'),
  source: phrase('link.need_source'),
  ambiguous: phrase('link.ambiguous'),
  origins: phrase('link.conflicting'),
  'context-file': phrase('link.substitution'),
  environment: phrase('link.mismatch_env'),
  'service-file': phrase('link.service_file'),
  profiles: phrase('link.mismatch_profiles'),
  git: phrase('link.mismatch_git'),
  format: phrase('link.unsupported'),
  engine: phrase('link.engine'),
  inventory: phrase('link.no_docker'),
  members: phrase('link.changed'),
  owner: phrase('link.ownership'),
  replicas: phrase('link.mismatch_scale'),
  service: phrase('link.missing_service'),
  volumes: phrase('link.storage'),
  data: phrase('link.mount'),
  network: phrase('link.networks'),
  ports: phrase('link.ports'),
  command: phrase('link.command'),
  image: phrase('link.image'),
  settings: phrase('link.options'),
  variable: phrase('link.variables'),
  drift: phrase('link.invalidated'),
};
const values = {
  unknown: phrase('link.unconfirmed'),
  running: phrase('link.in_use'),
  changed: phrase('link.modified'),
  set: phrase('link.set'),
  present: phrase('link.present'),
  missing: phrase('common.no'),
};
const phase = {
  running: phrase('status.running'),
  exited: phrase('docker.exited'),
  created: phrase('docker.created'),
  paused: phrase('link.paused'),
};
function memberInfo(m) {
  const view = reviewText(
    m.display,
    'name',
    'image',
    'command',
    'entrypoint',
    'ports',
    'networks',
    'mounts',
  );
  return html`<details class="box break">
    <summary>
      ${m.service} · ${view?.name ?? m.name} · ${phase[m.state] || phrase('link.inspect_state')}
    </summary>
    <div class="col tight">
      <small>${phrase('audit.container')}</small><code class="break">${m.id}</code>
      <small>${phrase('link.current_image', { image: view?.image ?? m.image })}</small
      ><code class="break">${m.image_id}</code>
      <small
        >${phrase('link.cmd', { command: view?.command || commandSummary(m.command) || phrase('link.from_image') })}</small
      >
      <small
        >${phrase('link.entrypoint', { entrypoint: view?.entrypoint || commandSummary(m.entrypoint) || phrase('link.from_image') })}</small
      >
      <small
        >${phrase('link.port_list', { ports: m.ports.length ? view?.ports || listText(m.ports) : phrase('link.unpublished') })}</small
      >
      <small
        >${phrase('link.network_list', { networks: m.networks.length ? view?.networks || listText(m.networks) : phrase('common.no') })}</small
      >
      <small
        >${phrase('link.mount_list', { mounts: m.mounts.length ? view?.mounts || listText(m.mounts) : phrase('link.no_mounts') })}</small
      >
    </div>
  </details>`;
}
function sourceInfo(src) {
  return html`<div class="col tight break">
    <small>${phrase('link.path', { path: src.directory || phrase('link.unverified') })}</small>
    ${src.files?.map((p, i) => html`<span>${phrase('link.compose_file', { index: i + 1, path: p })}</span>`)}
    ${src.environment?.map((p, i) => html`<span>${phrase('link.env_file', { index: i + 1, path: p })}</span>`)}
    ${src.profiles?.length ? html`<small>${phrase('link.profile_list', { profiles: listText(src.profiles) })}</small>` : ''}
    ${src.commit ? html`<small>Git · ${src.commit}</small>` : ''}
  </div>`;
}
function reportBody(r) {
  return html`<div class="col">
    ${r.issues.map(
      (i) =>
        html`<div class="box col tight">
          <b class="gold"
            >${i.service ? i.service + ' · ' : ''}${problems[i.field] || phrase('link.check_host')}</b
          >
          ${
            i.current !== 'unknown'
              ? html`<div class="launch-pair">
                  <div>
                    <small>${phrase('link.current')}</small>
                    ${reviewText(i.display, 'current')?.current || values[i.current] || i.current || '—'}
                  </div>
                  <div>
                    <small>${phrase('link.proposed')}</small>
                    ${reviewText(i.display, 'proposed')?.proposed || values[i.proposed] || i.proposed || '—'}
                  </div>
                </div>`
              : ''
          }
        </div>`,
    )}
    ${sourceInfo(r.source)}
    ${Object.entries(r.service_files || {}).map(([k, arr]) => html`<small>${k} · env_file · ${arr.join(' → ')}</small>`)}
    ${Object.entries(r.variables || {}).map(([k, arr]) => (arr.length ? html`<small>${phrase('link.masked', { service: k, names: listText(arr) })}</small>` : ''))}
    ${r.members.map(memberInfo)}
  </div>`;
}

function sameIds(a, b) {
  return (
    Array.isArray(a) &&
    Array.isArray(b) &&
    a.length === b.length &&
    [...a].sort().every((id, i) => id64(id) && id === [...b].sort()[i])
  );
}
async function inspect(s, plan = false) {
  if (unavailable()) throw new MessageError(unavailable());
  s.plan = plan;
  const payload = s.link
    ? { project: s.project, version: s.link.version }
    : { project: s.project, selection: s.selection };
  show(
    phrase('link.review'),
    s,
    html`<p role="status">${phrase('link.comparing')}</p>
      ${button('close', phrase('action.cancel'))}`,
  );
  const marker = s.root;
  let reply;
  try {
    reply = await call(plan ? 'compose-plan' : 'compose-review', payload, undefined, s.node);
  } catch {
    if (live(s) && marker === s.root)
      show(
        phrase('link.failed'),
        s,
        html`<p role="alert">${unavailable() || phrase('link.retry_help')}</p>
          <div class="actions">
            ${button('compose-again', phrase('link.retry'))}${button('close', phrase('action.close'))}
          </div>`,
      );
    return;
  }
  if (!live(s) || marker !== s.root) return;
  const r = reply.review;
  const target = s.link || s.selection;
  if (
    !r ||
    !Array.isArray(r.members) ||
    !Array.isArray(r.issues) ||
    reply.project !== s.project ||
    reply.engine !== target.engine ||
    (s.link && (!reply.linked || reply.version !== s.link.version)) ||
    (reply.ready &&
      (!r.members.length ||
        !sameIds(
          target.ids,
          r.members.map((m) => m.id),
        )))
  ) {
    show(
      phrase('link.outdated'),
      s,
      html`<p>${phrase('link.check_again')}</p>
        ${button('close', phrase('action.close'))}`,
    );
    return;
  }
  const reason = unavailable();
  if (reason) {
    show(
      phrase('link.blocked'),
      s,
      html`<p role="alert">${reason}</p>
        ${button('close', phrase('action.close'))}`,
    );
    return;
  }
  const ok = reply.ready === true && !r.issues.length && id64(reply.token);
  s.receipt = ok ? reply.token : '';
  s.report = r;
  const caption = phrase('link.counts', {
    services: new Set(r.members.map((m) => m.service)).size,
    containers: r.members.length,
  });
  s.summary = separateText(
    [
      here(),
      s.project,
      ok ? phrase('link.match') : phrase('operation.unknown'),
      caption,
      ...r.issues.map((i) => problems[i.field] || phrase('link.host_review')),
    ],
    '\n',
  );
  if (plan) {
    const proposal = reply.plan;
    const valid = ok && proposal?.current && proposal.draft && proposal.affected?.length;
    show(
      phrase('link.plan'),
      s,
      html`
        <strong class="${valid ? 'gold' : 'bad'}"
          >${valid ? phrase('link.preview') : phrase('link.invalid')}</strong
        >
        ${
          valid
            ? html`<div class="box col tight">
                <b>${proposal.draft.service}</b>
                ${draftLines(proposal.draft)}
                <small>${phrase('link.affected')}</small>
                ${proposal.affected.map((id) => html`<code class="break">${id}</code>`)}
              </div>`
            : ''
        }
        <p>${phrase('link.downtime')}</p>
        <small>${phrase('link.prepare')}</small>
        <small>${phrase('link.no_apply')}</small>
        <div>${button('close', phrase('link.cancel_apply'))}</div>
        ${reportBody(r)}
      `,
    );
    return;
  }
  const missing = r.issues.some((i) =>
    [
      'input',
      'context-file',
      'source',
      'directory',
      'variable',
      'git',
      'service-file',
      'ambiguous',
    ].includes(i.field),
  );
  show(
    ok
      ? reply.linked
        ? phrase('link.verified')
        : phrase('link.ready')
      : missing
        ? phrase('link.missing')
        : r.issues.some((i) => i.current !== 'unknown')
          ? phrase('link.differences')
          : phrase('operation.unknown'),
    s,
    html`
      <b role="status" class="${ok ? 'good' : 'gold'}"
        >${ok ? caption : phrase('link.blockers', { count: r.issues.length })}</b
      >
      ${ok ? html`<p>${phrase('link.ok')}</p>` : ''}
      ${reply.linked && !s.link ? button('compose-card', phrase('link.open_linked'), { id: s.project }) : ''}
      ${
        !s.link && !reply.linked
          ? html`<div class="actions">
              ${button('compose-choose', phrase('link.source'))}${button('close', phrase('link.observe'))}
            </div>`
          : ''
      }
      <div>${button('compose-copy', phrase('link.copy'))}</div>
      ${reportBody(r)}
      ${
        ok && !reply.linked
          ? html`<div class="box col">
              <b
                >${phrase('link.target', { project: s.project, server: here(), counts: caption })}</b
              >
              <p>${phrase('link.effect')}</p>
              <div>${button('compose-accept', phrase('link.accept'), { kind: 'primary' })}</div>
            </div>`
          : ''
      }
      ${ok && s.link ? draftForm(s) : ''} ${s.link ? button('close', phrase('link.back')) : ''}
    `,
  );
}

onForm('compose-source', async (d, f) => {
  const s = screenFor(f);
  s.input = d;
  s.selection.source = sourceInput(d);
  return inspect(s);
});
on('compose-choose', (_, b) => {
  const s = screenFor(b);
  const source = s.report?.source;
  s.input ??= {};
  if (source?.files?.length) {
    if (!s.input.directory) s.input.directory = source.directory;
    if (!s.input.files) s.input.files = source.files.join('\n');
    if (!s.input.environment) s.input.environment = source.environment.join('\n');
  }
  s.receipt = '';
  show(phrase('link.source'), s, fields(s));
});
on('compose-again', (_, b) => {
  const s = screenFor(b);
  return inspect(s, s.plan);
});
on('compose-copy', async (_, b) => {
  const s = screenFor(b);
  if (!navigator.clipboard) throw new MessageError(phrase('link.secure'));
  await navigator.clipboard.writeText(String(s.summary));
  toast(phrase('link.copied'));
});

function draftLines(d) {
  return html`${d.image ? html`<small>${phrase('link.new_image', { image: d.image })}</small>` : ''}
  ${d.replicas ? html`<small>${phrase('link.replicas_after', { count: d.replicas })}</small>` : ''}`;
}
function draftForm(s) {
  const d = s.link.draft || {};
  return form(
    'compose-draft',
    html`
      <strong>${phrase('link.first_change')}</strong>
      <small>${phrase('link.draft_help')}</small>
      ${select(
        'service',
        phrase('services.service'),
        [...new Set(s.report.members.map((m) => m.service))].map((k) => [k, k]),
        d.service,
      )}
      ${field('image', phrase('link.reference'), d.image || '', { placeholder: 'registry.example.org/app:2', maxLength: 240 })}
      ${field('replicas', phrase('link.count'), d.replicas || '', { type: 'number', min: 1, max: 64 })}
    `,
    phrase('link.save_draft'),
  );
}
async function change(s, action, data) {
  if (!live(s) || s.busy || (action !== 'unlink' && !s.receipt)) return;
  if (unavailable()) throw new MessageError(unavailable());
  s.busy = true;
  const node = s.node,
    project = s.project;
  const operation = requestId();
  let passed = false;
  try {
    const reply = await mutate('compose-' + action, { project, ...data }, node, {
      requestId: operation,
    });
    passed =
      reply?.project === project && reply.linked === (action !== 'unlink') && !!reply.version;
  } catch {
    // Never submit again after a lost response. Reconcile only the selected
    // project and generation using the read-only list of recorded links.
  }
  if (!live(s)) return;
  if (!passed) {
    const list = await composeLinks(undefined, node);
    if (!live(s)) return;
    const current = list?.find((v) => v.project === project);
    const target = s.link || s.selection;
    passed =
      !unavailable() &&
      Array.isArray(list) &&
      (action === 'unlink'
        ? !current
        : current?.operation === operation &&
          current?.engine === target.engine &&
          sameIds(current.ids, target.ids) &&
          (action === 'link' ||
            (current.version !== s.link.version &&
              current.draft?.service === data.draft.service &&
              current.draft.image === data.draft.image &&
              current.draft.replicas === data.draft.replicas)));
  }
  if (!passed) {
    show(
      phrase('link.verify_state'),
      s,
      html`<p role="alert">${phrase('link.verify_result')}</p>
        <div class="actions">
          ${button('compose-list', phrase('link.projects'))}${button('close', phrase('action.close'))}
        </div>`,
    );
    return;
  }
  close();
  toast(
    action === 'link'
      ? phrase('link.success')
      : action === 'draft'
        ? phrase('link.draft_saved')
        : phrase('link.removed'),
  );
  if (action === 'unlink') go('projects');
  else go('compose-link', project);
}
on('compose-accept', (_, b) => {
  const s = screenFor(b);
  return change(s, 'link', { selection: s.selection, token: s.receipt, confirm: true });
});
onForm('compose-draft', (d, f) => {
  const s = screenFor(f);
  const draft = {
    service: d.service,
    image: d.image.trim(),
    replicas: d.replicas ? Number(d.replicas) : null,
  };
  if (!draft.image && !draft.replicas) throw new MessageError(phrase('link.enter'));
  return change(s, 'draft', { version: s.link.version, token: s.receipt, draft });
});
on('compose-detach', (_, b) => {
  const s = screenFor(b);
  return change(s, 'unlink', { version: s.link.version, confirm: true });
});
on('compose-list', () => {
  close();
  go('projects');
});

export async function composeCard(signal) {
  const node = state.node,
    project = state.id;
  const links = await composeLinks(signal, node);
  const link = links?.find((v) => v.project === project);
  if (!link)
    return {
      view: html`<div class="card pad col">
        <p>${unavailable() || (!links ? phrase('link.unavailable') : phrase('link.not_linked'))}</p>
        <div class="actions">
          ${button('retry', phrase('access.recheck'))}${button('compose-list', phrase('link.projects'))}
        </div>
      </div>`,
    };
  const source = await call('services', {}, signal, node).catch(() => null);
  if (signal.aborted || node !== state.node) return;
  const members = (source?.items || []).filter(
    (v) => v.stack === project && v.docker?.engine === link.engine && !v.managed_by,
  );
  const matches =
    source?.sources?.docker?.complete &&
    !members.some((v) => v.stale) &&
    sameIds(
      link.ids,
      members.map((m) => m.docker.id),
    );
  const open = () => ({ node, link, project });
  return {
    view: html`<div class="col" data-linked-card>
      ${heading(project, button('compose-list', phrase('link.projects')))}
      <section class="card pad col">
        <b class="break">${here()} · ${phrase('link.linked')}</b>
        <small>${phrase('link.created', { time: stamp(link.created) })}</small>
        ${!matches ? html`<p class="gold">${phrase('link.recheck_first')}</p>` : ''}
        ${sourceInfo(link.source)}
        <div class="actions">
          ${button('compose-recheck', phrase('link.new_draft'), { kind: 'primary' })}
          ${button('compose-groups', phrase('traffic.services'))}${button('compose-unlink', phrase('link.unlink'), { kind: 'danger' })}
        </div>
      </section>
      ${
        link.draft
          ? card(
              phrase('link.draft_title', { service: link.draft.service }),
              html`<div class="col break">
                ${draftLines(link.draft)}
                <small>${phrase('link.unchanged')}</small>
                <div>${button('compose-first-plan', phrase('link.check_plan'))}</div>
              </div>`,
            )
          : ''
      }
      ${card(
        phrase('link.container_count', { count: link.ids.length }),
        html`<div class="col">
          ${link.ids.map((id) => {
            const row = members.find((v) => v.docker.id === id);
            return html`<div class="box col tight break">
              <b>${row ? row.docker.service + ' · ' + row.name : phrase('operation.unconfirmed')}</b
              ><code class="break">${id}</code>
              ${row && !row.stale ? html`<div>${button('compose-service', phrase('link.actions'), { id })}</div>` : ''}
            </div>`;
          })}
        </div>`,
      )}
    </div>`,
    mount() {
      const el = $('[data-linked-card]');
      screens.set(el, { open, members, node });
    },
  };
}
function fromCard(b) {
  const v = screens.get(b.closest('[data-linked-card]'));
  if (!b.isConnected || !v || v.node !== state.node || !signedIn() || !visible())
    throw new MessageError(phrase('link.refresh_card'));
  return v;
}
on('compose-service', (id, b) => {
  const item = fromCard(b).members.find((m) => m.docker.id === id);
  if (item) go('workload', item.id, id);
});
on('compose-recheck', (_, b) => inspect(fromCard(b).open()));
on('compose-first-plan', (_, b) => inspect(fromCard(b).open(), true));
on('compose-unlink', (_, b) => {
  const s = fromCard(b).open();
  show(
    phrase('link.unlink_title'),
    s,
    html`<p>${phrase('link.unlink_effect')}</p>
      <div class="actions">
        ${button('close', phrase('action.cancel'))}${button('compose-detach', phrase('link.detach'), { kind: 'danger' })}
      </div>`,
  );
});
