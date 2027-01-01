import { phrase, MessageError, errorText, setText, joinText, eventCaption } from './language.js';
import { listText } from './format.js';
import {
  $,
  html,
  paint,
  reference,
  dialog,
  button,
  on,
  onForm,
  field,
  toggle,
  form,
  facts,
  close,
  stamp,
  bytes,
  toast,
} from './components.js';
import { state, call, panel, go } from './client.js';
import { accessIssue, accessNode, accessNote } from './server-access.js';
import { nodeName } from './targets.js';
import { submitTask } from './deployments.js';
import {
  imageTag,
  tagField,
  offerTag,
  matchesImageOffer,
  tagReason,
  checkedSelection,
} from './template-images.js';

const titles = {
  added: phrase('template_plan.new'),
  removed: phrase('template_plan.remove'),
  source: phrase('template_plan.source'),
  tag: phrase('release.new'),
  digest: phrase('template_plan.digest'),
  configuration: phrase('template_plan.changed'),
  same: phrase('unit.unchanged'),
};
const plans = new WeakMap();
const canTag = (node) => accessNode(node)?.template_image_tags === true;
const context = (id, node = state.node) => ({
  id,
  node,
  originalNode: state.node,
  owner: state.owner,
  member: state.member,
  route: location.hash,
});
const current = (ctx) =>
  ctx &&
  ctx.originalNode === state.node &&
  ctx.owner === state.owner &&
  ctx.member === state.member &&
  ctx.route === location.hash;
const visible = (el, ctx) => current(ctx) && el.isConnected && !!el.closest('dialog[open]');
const heading = (ctx) =>
  phrase('template_tag.target', {
    instance: ctx.id,
    server: nodeName(accessNode(ctx.node) || { id: ctx.node }),
  });
function openProject({ node, id }) {
  close();
  if (node === state.node) go('project', id);
  else
    window.dispatchEvent(new CustomEvent('task-open', { detail: { node, route: 'project', id } }));
}
function tagAction(tag, major) {
  return button(
    'review-image-tag',
    phrase(major ? 'template_tag.major' : 'template_tag.review', { tag }),
    { id: tag },
  );
}
function tagActions(meta, offers) {
  return html`<div class="actions">
      ${offers?.moved === true ? html`<small>${phrase('template_plan.digest')}</small>${tagAction(meta.selected_tag, false)}` : ''}
      ${offers?.tag ? tagAction(offers.tag, false) : ''}
      ${offers?.major ? tagAction(offers.major, true) : ''}
      ${button('change-image-tag', phrase('template_tag.change'))}
    </div>
    ${offers?.incomplete ? html`<small class="warn">${phrase('template_tag.incomplete')}</small>` : ''}
    ${!meta.latest ? html`<small>${tagReason(meta)}</small>` : ''}`;
}

export function instanceImages(app, allow) {
  const meta = app.template_images;
  if (!app.template || app.template === 'plainstats') return '';
  if (!canTag(state.node)) return html`<small>${tagReason(null)}</small>`;
  if (!meta) return html`<small>${phrase('template_tag.inspect')}</small>`;
  if (!meta.enabled) return html`<small>${tagReason(meta)}</small>`;
  return html`<section class="col tight tag-choice" id="instance-images">
    <b class="break">${phrase('template_tag.current', { tag: meta.selected_tag })}</b>
    ${meta.app_digest ? html`<div class="break">${phrase('template_tag.digest')} ${reference(meta.app_digest)}</div>` : html`<small>${phrase('template_tag.inspect')}</small>`}
    ${
      allow
        ? html`<div data-image-offers>
            <div data-image-results></div>
            <div class="actions">${button('change-image-tag', phrase('template_tag.change'))}</div>
            ${!meta.latest ? html`<small>${tagReason(meta)}</small>` : ''}
          </div>`
        : ''
    }
  </section>`;
}

// Read the last scheduled scan. Visiting an instance never queries the registry.
export async function loadImageOffers(app, signal) {
  const slot = $('#instance-images [data-image-offers]');
  if (!slot) return;
  const ctx = {
    ...context(app.id),
    template: app.template,
    installed: app.template_hash,
    meta: app.template_images,
    release: app.runtime.release,
  };
  plans.set(slot, ctx);
  if (state.member && state.access?.role !== 'owner') return;
  const result = await panel('update-center', { node: ctx.node }, signal).catch(() => null);
  if (!slot.isConnected || signal.aborted || !current(ctx)) return;
  const server = result?.servers?.find((s) => s.node === ctx.node);
  const row = server?.rows?.find(
    (r) =>
      r.template_image_tags &&
      r.project === app.id &&
      r.name === 'app' &&
      r.source === ctx.meta.repository + ':' + ctx.meta.selected_tag &&
      (!ctx.meta.app_digest || ctx.meta.app_digest === r.version),
  );
  if (!row || row.stale) return;
  const source = { ...row, node: ctx.node };
  const choices = row.offers?.filter((o) => offerTag(source, o)) || [];
  if (!choices.length && !row.tags_incomplete && ctx.meta.app_digest) return;
  ctx.source = source;
  paint(
    slot.querySelector('[data-image-results]'),
    html` ${!ctx.meta.app_digest && row.version ? html`<div class="break">${phrase('template_tag.digest')} ${reference(row.version)}</div>` : ''}
      ${row.tags_incomplete ? html`<small class="warn">${phrase('template_tag.incomplete')}</small>` : ''}
      <div class="actions">
        ${choices.map((o) => tagAction(offerTag(source, o), o.kind === 'major'))}
      </div>`,
  );
}

function chooseTag(ctx, value, error) {
  dialog(
    phrase('template_tag.change'),
    html`<section id="recipe-review" class="col">
      <b class="break">${heading(ctx)}</b>
      <small class="break">${phrase('template_tag.current', { tag: ctx.meta.selected_tag })}</small>
      ${error ? html`<p class="warn break" role="alert">${errorText(error)}</p>` : ''}
      ${form('recipe-tag', tagField(ctx.meta, value), phrase('template_tag.preview'), ctx.id)}
      <div class="actions">
        ${button('close', phrase('action.cancel'))}
        ${button('recipe-catalog', phrase('template_plan.comparison'))}
      </div>
    </section>`,
  );
  plans.set($('#recipe-review'), ctx);
  const input = $('[data-form=recipe-tag] [name=image_tag]');
  input.focus();
  input.select();
}

function chosen(b) {
  const ctx = plans.get(b.closest('#recipe-review, [data-image-offers]'));
  if (!current(ctx) || !canTag(ctx.node) || !ctx.meta?.enabled)
    throw new MessageError(phrase('template_plan.repeat'));
  return ctx;
}
on('change-image-tag', (_, b) => {
  const ctx = chosen(b);
  chooseTag(ctx, ctx.tag || ctx.meta.selected_tag);
});
onForm('recipe-tag', ({ image_tag }, f) => {
  const ctx = chosen(f);
  return reviewTemplate(
    ctx.id,
    {},
    { ...ctx, tag: imageTag(image_tag), source: null, offer: null },
  );
});
on('review-image-tag', (value, b) => {
  const ctx = chosen(b);
  if (ctx.source) {
    const offer = ctx.source.offers.find((o) => offerTag(ctx.source, o) === value);
    return reviewImageOffer(ctx.source, offer, ctx);
  }
  const offers = ctx.r.tag_offers;
  if (
    ![offers?.tag, offers?.major].includes(value) &&
    !(offers?.moved === true && value === ctx.meta.selected_tag)
  )
    throw new MessageError(phrase('software.changed_offer'));
  return reviewTemplate(ctx.id, {}, { ...ctx, tag: imageTag(value) });
});
export function reviewImageOffer(row, offer, prior = context(row.project, row.node)) {
  const tag = offerTag(row, offer);
  if (!tag || !canTag(row.node)) throw new MessageError(phrase('software.changed_offer'));
  return reviewTemplate(row.project, {}, { ...prior, tag, source: row, offer });
}
const label = (v) => (v?.length ? listText(v) : phrase('build.none'));
const short = (v) => v?.replace(/^sha256:/, '').slice(0, 12) || phrase('template_plan.no_record');
function component(row) {
  const before = row.mounts_before ?? [],
    after = row.mounts_after ?? [];
  const same = before.length === after.length && before.every((value, i) => value === after[i]);
  return html`<section class="version-row">
    <div class="spread wrap">
      <b>${row.service}</b>
      <small class="${row.major ? 'warn' : ''}"
        >${row.major ? phrase('template_plan.major') : titles[row.change]}</small
      >
    </div>
    ${row.from ? html`<small class="break">${row.from}</small>` : ''}
    ${row.to && row.from !== row.to ? html`<strong class="break">→ ${row.to}</strong>` : ''}
    ${row.current_digest ? html`<small class="break">${phrase('template_tag.digest')} ${reference(row.current_digest)}</small>` : ''}
    ${row.next_digest && row.current_digest !== row.next_digest ? html`<small class="break">${phrase('dependency.after')} ${reference(row.next_digest)}</small>` : ''}
    ${row.manifest ? html`<small class="break">${phrase('dependency.manifest')} ${reference(row.manifest)}</small>` : ''}
    ${row.variables.length ? html`<small class="break">${phrase('template_plan.variables', { variables: label(row.variables) })}</small>` : ''}
    ${row.mounts_before?.length || row.mounts_after?.length ? html`<small class="break">${phrase('template_plan.mounts', { mounts: same ? label(before) : joinText(label(before), ' → ', label(after)) })}</small>` : ''}
    ${row.was.length || row.needs.length ? html`<small class="break">${phrase('template_plan.permissions', { before: label(row.was), after: label(row.needs) })}</small>` : ''}
  </section>`;
}
const ports = (items) =>
  label(
    items?.map((p) =>
      joinText(
        p.host,
        '/',
        p.protocol.toUpperCase(),
        ' → ',
        p.target,
        ' (',
        phrase(p.public ? 'template_plan.public' : 'template_plan.local'),
        ')',
      ),
    ),
  );
export async function reviewTemplate(id, values = {}, ctx = context(id)) {
  const { node, tag } = ctx;
  if (!current(ctx) || (tag && !canTag(node)))
    throw new MessageError(phrase('template_plan.repeat'));
  dialog(
    tag ? phrase('template_tag.review', { tag }) : phrase('template_plan.comparison'),
    html`<div id="checking-recipe" class="row">
      <i class="task-ring"></i>${phrase('template_plan.checking')}
    </div>`,
  );
  const marker = $('#checking-recipe');
  let r;
  try {
    r = await call('template-plan', tag ? { id, image_tag: tag } : { id, values }, undefined, node);
    if (
      r.id !== id ||
      (ctx.release && r.release !== ctx.release) ||
      (tag ? !checkedSelection(r, tag, ctx) : r.selection_only === true) ||
      (ctx.source && !matchesImageOffer(ctx.source, ctx.offer, r))
    )
      throw new MessageError(phrase('software.changed_offer'));
  } catch (e) {
    if (!visible(marker, ctx)) return;
    if (tag && ctx.meta?.enabled && !ctx.source && canTag(node)) return chooseTag(ctx, tag, e);
    dialog(phrase('template_plan.failed'), html`<p role="alert">${errorText(e)}</p>`);
    return;
  }
  if (!visible(marker, ctx)) return;
  const meta = r.template_images;
  const restriction = accessIssue('app-deploy', { node: accessNode(node) });
  const ready = !restriction && r.changed && !r.blocked.length;
  const selection = r.selection_only === true;
  dialog(
    tag
      ? phrase('template_tag.review', { tag })
      : phrase('template_plan.update_name', { instance: id }),
    html`<div class="col" id="recipe-review">
      <b class="break">${heading(ctx)}</b>
      ${meta ? html`<small>${phrase('template_tag.recipe')} · ${r.template} · ${r.current}${r.current !== r.next ? ' → ' + r.next : ''}</small>` : html`<b>${r.template} · ${r.current}${r.current !== r.next ? ' → ' + r.next : ''}</b>`}
      <small
        >${phrase('template_plan.revision', { before: short(r.installed), after: short(r.revision), arch: r.arch })}</small
      >
      ${accessNote(restriction, { refresh: node === state.node })}
      ${
        meta?.enabled && canTag(node)
          ? html` <div class="col tight tag-choice">
              <strong class="break"
                >${phrase('template_tag.current', { tag: meta.selected_tag })}</strong
              >
              <small
                >${phrase('audit.version')} · ${meta.app_version || phrase('fleet.unknown')}</small
              >
              ${!restriction ? tagActions(meta, tag ? null : r.tag_offers) : ''}
              ${tag && !selection ? html`<small>${phrase('template_tag.image_only')}</small>` : ''}
            </div>`
          : meta
            ? html`<small>${tagReason(meta)}</small>`
            : ''
      }
      ${!r.changed && !r.blocked.length ? html`<p role="status">${phrase(tag ? 'template_tag.same' : 'template_plan.same')}</p>` : ''}
      ${r.services.map(component)}
      <details>
        <summary>${phrase('template_plan.settings')}</summary>
        ${facts([
          [phrase('template_plan.domains'), label(r.domains)],
          [phrase('deploy.port'), r.port || phrase('build.none')],
          [phrase('audit.local_port'), r.bind || phrase('unit.missing')],
          [phrase('template_plan.public_port'), r.publish || phrase('unit.missing')],
          [phrase('template_plan.bindings'), ports(r.ports)],
          [phrase('template_plan.defaults'), ports(r.defaults)],
          [
            phrase('template_plan.volumes'),
            joinText(label(r.volumes_before), ' → ', label(r.volumes_after)),
          ],
          [phrase('template_plan.retained'), label(r.retained)],
          [phrase('template_plan.generated'), label(r.generated)],
          [
            phrase('template_plan.disk'),
            phrase('template_plan.free', { available: bytes(r.free), disk: r.disk }),
          ],
          [
            phrase('template_plan.backup'),
            r.backup
              ? short(r.backup)
              : selection
                ? phrase('template_tag.no_restart')
                : r.needs_backup
                  ? phrase('template_plan.required')
                  : phrase('template_plan.no_volumes'),
          ],
        ])}
      </details>
      ${r.generated.length ? html`<p>${phrase('template_plan.generate')}</p>` : ''}
      ${r.legacy ? html`<p class="warn">${phrase('template_plan.legacy')}</p>` : ''}
      ${r.blocked.map((s, i) => html`<p class="warn break">${eventCaption({ presentation: r.blocked_labels?.[i] }) || s}</p>`)}
      ${r.needs_backup ? html`<div class="actions">${node === state.node ? button('backup-start', phrase('template_plan.verify'), { id }) : ''}${button('recipe-backups', phrase('template_plan.list'), { id })}</div>` : ''}
      ${
        r.added.length
          ? form(
              'recipe-values',
              html` <small>${phrase('template_plan.new_fields')}</small>
                ${r.added.map((f) => field(f.key, f.key, values[f.key] || '', { required: f.required }))}`,
              phrase('template_plan.recalculate'),
              id,
            )
          : ''
      }
      ${
        ready
          ? form(
              'recipe-approve',
              html` <p>
                  ${phrase(selection ? 'template_tag.no_restart' : 'template_plan.restart')}
                </p>
                ${meta && !selection ? html`<small class="warn">${phrase('template_tag.app_upgrade')}</small>` : ''}
                <small>${phrase('template_plan.expiry', { time: stamp(r.expires) })}</small>
                ${r.legacy ? toggle('legacy', phrase('template_plan.checked'), false) : ''}
                ${r.major && !selection ? toggle('major', phrase('template_plan.approve_major'), false) : ''}
                ${r.unknown_version && !selection ? toggle('unknown_version', phrase('template_tag.approve_unknown'), false) : ''}
                <span role="status"></span>`,
              phrase(selection ? 'template_tag.save' : 'template_plan.update'),
              id,
            )
          : ''
      }
      <div class="actions">
        ${button('close', phrase('action.cancel'))}${button('recipe-refresh', phrase('profile.refresh'), { id, symbol: 'rotate' })}
        ${tag ? button('recipe-catalog', phrase('template_plan.comparison')) : ''}
      </div>
    </div>`,
  );
  plans.set($('#recipe-review'), {
    ...ctx,
    source: null,
    offer: null,
    r,
    meta,
    values,
    release: r.release,
  });
  const approve = $('[data-form=recipe-approve]');
  if (approve)
    approve.onchange = () => {
      const notice = approve.querySelector('[role=alert]');
      if (notice) notice.textContent = '';
    };
}
on('recipe-review', (id) => reviewTemplate(id));
on('recipe-refresh', (id) => {
  const ctx = plans.get($('#recipe-review'));
  if (!current(ctx) || ctx.id !== id) throw new MessageError(phrase('template_plan.repeat'));
  return reviewTemplate(id, ctx.values, ctx);
});
on('recipe-catalog', () => {
  const ctx = plans.get($('#recipe-review'));
  if (!current(ctx)) throw new MessageError(phrase('template_plan.repeat'));
  return reviewTemplate(ctx.id, {}, context(ctx.id, ctx.node));
});
on('recipe-backups', (id) => {
  const ctx = plans.get($('#recipe-review'));
  if (!current(ctx) || ctx.id !== id) throw new MessageError(phrase('template_plan.repeat'));
  close();
  if (ctx.node === state.node) go('backups', id);
  else
    window.dispatchEvent(
      new CustomEvent('task-open', { detail: { node: ctx.node, route: 'backups', id } }),
    );
});
onForm('recipe-values', (d, _, id) => {
  const ctx = plans.get($('#recipe-review'));
  if (!current(ctx) || ctx.id !== id || ctx.tag)
    throw new MessageError(phrase('template_plan.repeat'));
  return reviewTemplate(id, Object.fromEntries(Object.entries(d).filter(([, v]) => v)), ctx);
});
onForm('recipe-approve', async (d, f, id) => {
  const prior = plans.get(f.closest('#recipe-review'));
  if (!visible(f, prior) || prior.r.id !== id || (prior.tag && !canTag(prior.node)))
    throw new MessageError(phrase('template_plan.repeat'));
  const { r, values, tag, node } = prior;
  if (Date.now() >= r.expires * 1000) throw new MessageError(phrase('template_plan.repeat'));
  if (r.major && !r.selection_only && !d.major)
    throw new MessageError(phrase('template_plan.need_major'));
  if (r.unknown_version && !r.selection_only && !d.unknown_version)
    throw new MessageError(phrase('template_tag.need_unknown'));
  if (r.legacy && !d.legacy) throw new MessageError(phrase('template_plan.need_review'));
  const editable = $('[data-form=recipe-values]');
  if (editable && r.added.some((k) => editable.elements[k.key].value !== (values[k.key] || '')))
    throw new MessageError(phrase('template_plan.stale'));
  setText(
    f.querySelector('[role=status]'),
    phrase(r.selection_only ? 'release.saving' : 'template_plan.preparing'),
  );
  for (const el of $('#recipe-review').querySelectorAll('button:not([data-action=close]),input'))
    el.disabled = true;
  let response;
  try {
    response = await submitTask(
      'template-apply',
      {
        id,
        ...(tag ? { image_tag: tag } : { values }),
        approval: {
          plan: r.plan,
          expires: r.expires,
          confirm: true,
          major: !!d.major,
          reviewed_legacy: !!d.legacy,
          ...(d.unknown_version ? { unknown_version: true } : {}),
        },
      },
      { id, method: 'compose', selection_only: r.selection_only, release: r.release },
      node,
    );
  } catch (e) {
    if (!visible(f, prior)) return;
    dialog(
      phrase('template_plan.update_name', { instance: id }),
      html`<div class="col">
        <p class="break" role="alert">${errorText(e)}</p>
        <small>${phrase('template_tag.recheck')}</small>
        <div class="actions">
          ${button('close', phrase('action.close'))}${button('recipe-open-project', phrase('docker.open_instance'))}
        </div>
      </div>`,
    );
    plans.set($('[data-action=recipe-open-project]'), prior);
    return;
  } finally {
    f.querySelector('[role=status]').textContent = '';
  }
  if (!visible(f, prior)) return;
  if (['pending', 'running'].includes(response.state)) {
    close();
    toast(phrase('disk.requested'));
    return;
  }
  openProject(prior);
  toast(
    tag
      ? phrase(
          r.selection_only
            ? 'template_tag.saved'
            : response.http
              ? 'template_tag.healthy'
              : 'template_tag.applied',
          { tag },
        )
      : r.template_images?.enabled
        ? phrase(response.http ? 'dependency.started_http' : 'dependency.started')
        : phrase(response.http ? 'template_plan.http' : 'template_plan.started', {
            version: String(response.version),
          }),
  );
});
on('recipe-open-project', (_, b) => {
  const ctx = plans.get(b);
  if (current(ctx)) openProject(ctx);
});
