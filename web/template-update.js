import { phrase, MessageError, errorText, setText, joinText, eventCaption } from './language.js';
import { listText } from './format.js';
import {
  $,
  html,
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
import { state, call, mutate, go } from './client.js';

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
    ${row.next_digest && row.current_digest !== row.next_digest ? html`<small>${phrase('template_plan.content', { before: short(row.current_digest), after: short(row.next_digest) })}</small>` : ''}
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
export async function reviewTemplate(id, values = {}) {
  const node = state.node;
  dialog(
    phrase('template_plan.comparison'),
    html`<div id="checking-recipe" class="row">
      <i class="task-ring"></i>${phrase('template_plan.checking')}
    </div>`,
  );
  const marker = $('#checking-recipe');
  let r;
  try {
    r = await call('template-plan', { id, values });
  } catch (e) {
    if (node === state.node && marker.closest('dialog[open]'))
      dialog(phrase('template_plan.failed'), html`<p role="alert">${errorText(e)}</p>`);
    return;
  }
  if (node !== state.node || !marker.isConnected || !$('#modal').open) return;
  const ready = r.changed && !r.blocked.length;
  dialog(
    phrase('template_plan.update_name', { instance: id }),
    html`<div class="col" id="recipe-review">
      <b>${r.template} · ${r.current}${r.current !== r.next ? ' → ' + r.next : ''}</b>
      <small
        >${phrase('template_plan.revision', { before: short(r.installed), after: short(r.revision), arch: r.arch })}</small
      >
      ${!r.changed && !r.blocked.length ? html`<p role="status">${phrase('template_plan.same')}</p>` : ''}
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
              : r.needs_backup
                ? phrase('template_plan.required')
                : phrase('template_plan.no_volumes'),
          ],
        ])}
      </details>
      ${r.generated.length ? html`<p>${phrase('template_plan.generate')}</p>` : ''}
      ${r.legacy ? html`<p class="warn">${phrase('template_plan.legacy')}</p>` : ''}
      ${r.blocked.map((s, i) => html`<p class="warn break">${eventCaption({ presentation: r.blocked_labels?.[i] }) || s}</p>`)}
      ${r.needs_backup ? html`<div class="actions">${button('backup-start', phrase('template_plan.verify'), { id })}${button('recipe-backups', phrase('template_plan.list'), { id })}</div>` : ''}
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
              html` <p>${phrase('template_plan.restart')}</p>
                <small>${phrase('template_plan.expiry', { time: stamp(r.expires) })}</small>
                ${r.legacy ? toggle('legacy', phrase('template_plan.checked'), false) : ''}
                ${r.major ? toggle('major', phrase('template_plan.approve_major'), false) : ''}
                <span role="status"></span>`,
              phrase('template_plan.update'),
              id,
            )
          : ''
      }
      <div class="actions">
        ${button('close', phrase('action.close'))}${button('recipe-review', phrase('profile.refresh'), { id, symbol: 'rotate' })}
      </div>
    </div>`,
  );
  plans.set($('#recipe-review'), { node, r, values });
  const approve = $('[data-form=recipe-approve]');
  if (approve)
    approve.onchange = () => {
      const notice = approve.querySelector('[role=alert]');
      if (notice) notice.textContent = '';
    };
}
on('recipe-review', (id) => reviewTemplate(id));
on('recipe-backups', (id) => {
  close();
  go('backups', id);
});
onForm('recipe-values', (d, _, id) =>
  reviewTemplate(id, Object.fromEntries(Object.entries(d).filter(([, v]) => v))),
);
onForm('recipe-approve', async (d, f, id) => {
  const prior = plans.get($('#recipe-review'));
  if (!prior || prior.node !== state.node || prior.r.id !== id)
    throw new MessageError(phrase('template_plan.repeat'));
  const { r, values } = prior;
  if (r.major && !d.major) throw new MessageError(phrase('template_plan.need_major'));
  if (r.legacy && !d.legacy) throw new MessageError(phrase('template_plan.need_review'));
  const editable = $('[data-form=recipe-values]');
  if (editable && r.added.some((k) => editable.elements[k.key].value !== (values[k.key] || '')))
    throw new MessageError(phrase('template_plan.stale'));
  setText(f.querySelector('[role=status]'), phrase('template_plan.preparing'));
  let response;
  try {
    response = await mutate(
      'template-apply',
      {
        id,
        values,
        approval: {
          plan: r.plan,
          expires: r.expires,
          confirm: true,
          major: !!d.major,
          reviewed_legacy: !!d.legacy,
        },
      },
      prior.node,
    );
  } finally {
    f.querySelector('[role=status]').textContent = '';
  }
  if (prior.node !== state.node || !f.closest('dialog[open]')) return;
  close();
  go('project', id);
  toast(
    phrase(response.http ? 'template_plan.http' : 'template_plan.started', {
      version: String(response.version),
    }),
  );
});
