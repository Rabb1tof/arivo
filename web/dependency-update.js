import { listText } from './format.js';
import { phrase, setText, MessageError, errorText, displayFields } from './language.js';
// An immutable plan and its approval live only as long as their modal.
// A dependency report never authorizes a deploy by itself.
import {
  $,
  html,
  paint,
  field,
  form,
  button,
  dialog,
  stamp,
  on,
  onForm,
  close,
  toast,
} from './components.js';
import { state, call, go, backgroundRefresh, signedIn } from './client.js';
import { deploying, submitTask } from './deployments.js';
import { nodeName } from './targets.js';

const forms = new WeakMap();
const target = (node) => nodeName(state.nodes.find((n) => n.id === node) || { id: node });
const current = (el, node) => el.isConnected && $('#modal').open && node === state.node;
const short = (v) => v?.replace(/^sha256:/, '').slice(0, 12) || phrase('dependency.no_id');

export function updateAction(p) {
  if (!(state.accessVersion >= 6)) return '';
  if (p.template) {
    return p.template === 'plainstats'
      ? button('project', phrase('dependency.template'), { id: p.id })
      : button('recipe-review', phrase('dependency.compare'), { symbol: 'rotate', id: p.id });
  }
  if (!p.repo && p.method === 'systemd')
    return html`<div class="col">
      <small>${phrase('dependency.replace')}</small
      >${button('edit-project', phrase('dependency.launch'), { id: p.id })}
    </div>`;
  if (!p.runtime.running) return button('project', phrase('dependency.stopped'), { id: p.id });
  return button('dependency-update', phrase('dependency.update_app'), {
    kind: 'primary',
    symbol: 'rotate',
    disabled: !!deploying(p.id),
  });
}

export function openDependencyUpdate(p, reference = '') {
  const node = state.node,
    git = !!p.repo,
    image = !git && p.method === 'docker';
  if (!p.runtime?.release || p.template || (!git && !image && p.method !== 'compose'))
    throw new MessageError(phrase('dependency.open'));
  if (!p.runtime.running || deploying(p.id)) throw new MessageError(phrase('dependency.check'));
  const ref = reference || (git ? p.branch : image ? p.source : '');
  dialog(
    phrase('dependency.update'),
    form(
      'dependency-choose',
      html`
        <b class="break">${p.id} · ${target(node)}</b>
        <small class="break">${phrase('dependency.current', { release: p.runtime.release })}</small>
        ${
          git
            ? html` <p>${phrase('dependency.choose_revision')}</p>
                <small class="break">${p.repo} · ${p.branch} · ${p.runtime.revision}</small>
                ${field('reference', phrase('dependency.ref'), ref, { required: true, maxLength: 128, placeholder: 'main' })}`
            : image
              ? html`<p>${phrase('dependency.image_help')}</p>
                  ${field('reference', phrase('dependency.image'), ref, { required: true, maxLength: 240 })}`
              : html`<p>${phrase('dependency.compose_help')}</p>`
        }
        <small role="status">${phrase('dependency.preview')}</small>
      `,
      phrase('dependency.verify'),
    ),
  );
  const f = $('[data-form=dependency-choose]');
  forms.set(f, { p, node });
  f.elements.reference?.focus();
}

function artifacts(items) {
  return items.map(
    ({ label, current, target, manifest }) =>
      html`<details class="grant-row">
        <summary class="break">
          ${label} · ${short(current)} → ${target ? short(target) : phrase('dependency.git_build')}
        </summary>
        <small class="break"
          >${phrase('packages.now')} ${current || phrase('dependency.unavailable')}</small
        >
        ${target ? html`<small class="break">${phrase('dependency.after')} ${target}</small>` : ''}
        ${manifest ? html`<small class="break">${phrase('dependency.manifest')} ${manifest}</small>` : ''}
      </details>`,
  );
}

function changes(diff) {
  if (!diff.available)
    return html`<p class="warn">
      ${displayFields(diff, 'reason').reason} ${phrase('dependency.no_diff')}
    </p>`;
  return html`<div>
    <b>${phrase('dependency.diff_count', { count: diff.count })}</b>
    <small class="break"
      >${phrase('dependency.components', { from: diff.before, to: diff.after, files: listText(diff.files) })}</small
    >
    ${diff.rows.map(
      (row) =>
        html`<div class="grant-row">
          <b class="break">${row.name} · ${row.ecosystem}</b>
          <small class="break"
            >${row.before || phrase('dependency.added')} →
            ${row.after || phrase('dependency.removed')}</small
          >
        </div>`,
    )}
    ${diff.count > diff.rows.length ? html`<small>${phrase('dependency.limited', { count: diff.rows.length })}</small>` : ''}
    <small>${phrase('dependency.limits')}</small>
  </div>`;
}

onForm('dependency-choose', async (d, f) => {
  const { p, node } = forms.get(f);
  if (!current(f, node)) throw new MessageError(phrase('disk.recheck'));
  const submit = f.querySelector('[type=submit]'),
    field = f.elements.reference;
  const reference = d.reference?.trim() || '';
  if (field && !reference) throw new MessageError(phrase('dependency.specify'));
  submit.disabled = true;
  if (field) field.readOnly = true;
  const status = f.querySelector('[role=status]');
  setText(status, p.repo ? phrase('dependency.check_files') : phrase('dependency.check_images'));
  let plan;
  try {
    plan = await call(
      'dependency-plan',
      { id: p.id, release: p.runtime.release, reference },
      undefined,
      node,
    );
  } finally {
    submit.disabled = false;
    if (field) field.readOnly = false;
    status.textContent = '';
  }
  if (!current(f, node)) return;
  if (plan.id !== p.id || plan.release !== p.runtime.release || plan.reference !== reference)
    throw new MessageError(phrase('dependency.stale'));
  const changedRef = (p.repo ? p.branch : p.method === 'docker' ? p.source : '') !== reference;
  const pinned = !!p.repo && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(reference);
  dialog(
    phrase('dependency.plan'),
    html`<div id="dependency-review" class="col">
      <b class="break">${p.id} · ${target(node)}</b>
      ${reference && !pinned ? html`<span class="break">${p.repo ? 'Git' : 'Docker'} · ${reference}</span>` : ''}
      ${artifacts(plan.artifacts)}
      ${
        !plan.changed
          ? html`<p role="status">${phrase('dependency.already')}</p>`
          : html`${changes(plan.diff)}
              ${changedRef ? html`<p class="warn">${pinned ? phrase('dependency.pin') : p.repo ? phrase('dependency.track') : phrase('dependency.save_image')}</p>` : ''}
              <small
                >${plan.build ? phrase('dependency.commit_used') : phrase('dependency.images_used')}
                ${phrase('dependency.retained')}</small
              >
              <small>${phrase(plan.http ? 'dependency.switch_http' : 'dependency.switch')}</small>
              ${plan.volumes ? html`<small class="warn">${phrase('dependency.volumes', { count: plan.volumes })}</small>` : ''}
              <small>${phrase('dependency.valid_until', { time: stamp(plan.expires) })}</small>
              ${form('dependency-approve', '', phrase('dependency.confirm_update'))}`
      }
      <div class="actions">
        ${button('dependency-change', phrase('dependency.edit'))}${button('close', phrase('action.close'))}
      </div>
    </div>`,
  );
  forms.set($('#dependency-review'), { p, node, plan });
});

on('dependency-change', () => {
  const { p, node, plan } = forms.get($('#dependency-review'));
  if (node !== state.node) throw new MessageError(phrase('dependency.select_again'));
  openDependencyUpdate(p, plan.reference);
});

onForm('dependency-approve', async (_, f) => {
  const review = forms.get($('#dependency-review'));
  if (!review || !current(f, review.node) || !review.plan.changed)
    throw new MessageError(phrase('dependency.check_again'));
  const { p, node, plan } = review;
  const { id, release, reference, expires } = plan;
  if (Date.now() >= expires * 1000) throw new MessageError(phrase('dependency.expired'));
  dialog(
    phrase('dependency.progress'),
    html`<div class="col" id="dependency-progress">
      <b class="break">${id} · ${target(node)}</b>
      <p class="row" role="status">
        <i class="task-ring" aria-hidden="true"></i>${phrase('dependency.starting')}
      </p>
      <small>${phrase('dependency.close')}</small>
    </div>`,
  );
  const marker = $('#dependency-progress');
  if (state.route === 'dependencies' && state.id === id)
    paint('#dependency-list', html`<p role="status">${phrase('dependency.reload')}</p>`);
  let result;
  try {
    result = await submitTask(
      'dependency-apply',
      { id, release, reference, expires, plan: plan.plan, confirm: true },
      p,
      node,
    );
  } catch (error) {
    if (!current(marker, node)) return;
    dialog(
      phrase('dependency.failed'),
      html`<div class="col">
        <p class="break" role="alert">${errorText(error)}</p>
        <small>${phrase('dependency.verify_again')}</small>
        <div class="actions">
          ${button('dependency-fresh', phrase('dependency.refresh'), { id })}${button('project', phrase('map.instance'), { id })}
        </div>
      </div>`,
    );
    return;
  } finally {
    if (signedIn() && node === state.node && state.route === 'dependencies' && state.id === id)
      backgroundRefresh();
  }
  if (!current(marker, node)) return;
  if (result.state === 'pending') {
    close();
    toast(phrase('disk.requested'));
    return;
  }
  dialog(
    phrase('dependency.updated'),
    html`<div class="col">
      <b class="break">${id} · ${target(node)}</b>
      <p role="status">${phrase(result.http ? 'dependency.started_http' : 'dependency.started')}</p>
      <small class="break">${phrase('dependency.release')} ${result.release}</small>
      <small>${phrase('dependency.report_hint')}</small>
      <div class="actions">
        ${button('dependency-fresh', phrase('dependency.new_report'), { kind: 'primary', id })}${button('project', phrase('map.instance'), { id })}
      </div>
    </div>`,
  );
});
on('dependency-fresh', (id) => {
  close();
  go('dependencies', id);
});
