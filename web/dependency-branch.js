import { phrase, setText, MessageError } from './language.js';
import {
  $,
  html,
  paint,
  field,
  button,
  toggle,
  facts,
  form,
  dialog,
  on,
  onChange,
  onForm,
} from './components.js';
import { state, call, mutate, requestId, panel } from './client.js';
import { gitURL, grantLink, branchURL } from './source-links.js';
import { nodeName } from './targets.js';

const selectors = new WeakMap();
const plans = new WeakMap();
const current = () => selectors.get($('#dependency-view'));
const key = (item) => item.source + ':' + item.name + ':' + item.version;
const sha = (s) => /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(s);
const explanation = html`<details>
  <summary>${phrase('dependency.supported')}</summary>
  <p>${phrase('dependency.supported_git')}</p>
  <p>${phrase('dependency.supported_py')}</p>
  <p>${phrase('dependency.supported_npm')}</p>
  <p>${phrase('dependency.read_only')}</p>
</details>`;

function controls(ctx) {
  return html`<div class="actions">
    ${button('dependency-versions', phrase('dependency.choose_versions', { count: ctx.picks.size }), { kind: 'primary', disabled: !ctx.picks.size })}
    ${button('dependency-cancel', phrase('dependency.cancel'))}
  </div>`;
}
// Keep selection through search and pagination, never across releases or nodes.
export function branchPicker(p, data, draw) {
  const view = $('#dependency-view');
  let ctx = selectors.get(view);
  if (
    !ctx ||
    ctx.node !== state.node ||
    ctx.data.release !== data.release ||
    ctx.data.artifact !== data.artifact
  ) {
    ctx = { p, node: state.node, picks: new Map(), active: false, view };
    selectors.set(view, ctx);
  }
  ctx.draw = draw;
  ctx.data = data;
  const observing =
    state.node !== 'local' && !state.nodes.find((n) => n.id === state.node)?.control;
  const canEdit =
    !observing &&
    data.has_git &&
    !!branchURL(p.repo) &&
    data.artifact === p.runtime.revision &&
    p.runtime.release === data.release &&
    !p.template;
  const eligible = canEdit && data.items.some((c) => c.editable);
  return {
    start: ctx.active
      ? html`<div data-branch-controls>${controls(ctx)}</div>`
      : eligible
        ? button('dependency-select', phrase('dependency.change'), { symbol: 'branch' })
        : '',
    info: html`${ctx.active ? html`<small role="status">${phrase('dependency.limit')}</small>` : ''}
    ${data.has_git && observing ? html`<small>${phrase('dependency.observer')}</small>` : data.has_git && !branchURL(p.repo) ? html`<small>${phrase('dependency.need_https')}</small>` : data.has_git && (!eligible || ctx.active) ? explanation : ''}`,
    row(c, index) {
      const title = html`<b class="break">${c.name} · ${c.version}</b>`;
      return ctx.active && c.editable
        ? html`<label class="row"
            ><input
              type="checkbox"
              class="switch"
              data-change="dependency-pick"
              data-id="${index}"
              ${ctx.picks.has(key(c)) ? 'checked' : ''}
            />${title}</label
          >`
        : title;
    },
    footer:
      ctx.active && data.items.length > 5
        ? html`<div data-branch-controls>${controls(ctx)}</div>`
        : '',
  };
}
on('dependency-select', () => {
  const ctx = current();
  ctx.active = true;
  ctx.draw(ctx.data);
  $('[data-change=dependency-pick]')?.focus();
});
function reset(ctx) {
  ctx.picks.clear();
  ctx.active = false;
  ctx.draw(ctx.data);
}
on('dependency-cancel', () => {
  reset(current());
  $('[data-action=dependency-select]')?.focus();
});
onChange('dependency-pick', (_, input, id) => {
  const ctx = current(),
    item = ctx.data.items[Number(id)];
  if (input.checked && ctx.picks.size === 8) {
    input.checked = false;
    throw new MessageError(phrase('dependency.maximum'));
  }
  if (input.checked) ctx.picks.set(key(item), item);
  else ctx.picks.delete(key(item));
  for (const element of ctx.view.querySelectorAll('[data-branch-controls]'))
    paint(element, controls(ctx));
});

function present(title, content) {
  dialog(title, content);
  const heading = $('#modal-title');
  heading.tabIndex = -1;
  heading.focus({ preventScroll: true });
  $('#modal').scrollTop = 0;
}

function versions(ctx, previous) {
  const { p, picks } = ctx;
  const selected = [...picks.values()];
  if (!selected.length) throw new MessageError(phrase('dependency.choose'));
  const npm = selected.some((c) => c.source === 'package-lock.json');
  present(
    phrase('dependency.versions'),
    form(
      'dependency-branch-plan',
      html`
        <small class="break">${p.id} · ${p.repo}</small>
        ${sha(p.branch) ? field('base', phrase('dependency.base'), previous?.base || '', { required: true, placeholder: 'main', maxLength: 128 }) : html`<small class="break">${phrase('dependency.branch', { ref: p.branch })}</small>`}
        <p>${phrase('dependency.newer')}</p>
        ${selected.map(
          (c, index) =>
            html`<div class="grant-row">
              <b class="break">${c.name} · ${c.version}</b><small>${c.source}</small>
              ${field('target' + index, phrase('dependency.new_version', { name: c.name }), previous?.changes[index].target || '', { required: true, maxLength: 48, placeholder: phrase('dependency.example') })}
              ${c.findings
                .filter((f) => f.fixed && f.state !== 'resolved')
                .slice(0, 1)
                .map(
                  (f) =>
                    html`<small class="break"
                      >${phrase('dependency.reported', { version: f.fixed })}</small
                    >`,
                )}
            </div>`,
        )}
        ${npm ? toggle('public_npm', phrase('dependency.consent'), false) : ''} ${explanation}
        <small role="status"></small>
        <div class="actions">${button('close', phrase('dependency.edit'))}</div>
      `,
      phrase('dependency.diff'),
    ),
  );
  plans.set($('[data-form=dependency-branch-plan]'), { ctx, selected, npm });
}
on('dependency-versions', () => versions(current()));
on('dependency-revise', (_, el) => {
  const { ctx, query } = plans.get(el.form);
  versions(ctx, query);
});
onForm('dependency-branch-plan', async (d, f) => {
  const { ctx, selected, npm } = plans.get(f);
  if (ctx !== current() || state.node !== ctx.node)
    throw new MessageError(phrase('dependency.reselect'));
  if (npm && !d.public_npm) throw new MessageError(phrase('dependency.need_consent'));
  const query = {
    id: ctx.data.id,
    release: ctx.data.release,
    artifact: ctx.data.artifact,
    base: d.base?.trim() || ctx.p.branch,
    public_npm: !!d.public_npm,
    changes: selected.map(({ source, name, version }, i) => ({
      source,
      name,
      version,
      target: d['target' + i].trim(),
    })),
  };
  const status = f.querySelector('[role=status]');
  setText(status, phrase('dependency.checking'));
  let review;
  try {
    review = await call('dependency-branch-plan', query, undefined, ctx.node);
  } finally {
    status.textContent = '';
  }
  if (!f.isConnected || ctx !== current() || state.node !== ctx.node) return;
  if (
    review.approval?.repo !== branchURL(ctx.p.repo) ||
    review.artifact !== query.artifact ||
    review.id !== query.id ||
    review.release !== query.release ||
    review.base !== query.base
  )
    throw new MessageError(phrase('dependency.changed'));
  const name = nodeName(state.nodes.find((n) => n.id === ctx.node) || { id: ctx.node });
  const owner = !state.member || state.access?.role === 'owner';
  propose(
    { review, ctx, query, owner, request: requestId() },
    html`<small class="break">${phrase('log.server', { server: name })}</small>`,
  );
});

function guidance(review) {
  const { approval, provider, installation } = review;
  const repo = gitURL(approval.repo);
  if (!repo.startsWith('https://')) throw new MessageError(phrase('dependency.https'));
  const grant = grantLink({ kind: 'git', target: repo, provider, base: installation });
  const suggestions = {
    github: phrase('dependency.github'),
    gitlab: phrase('dependency.gitlab'),
    gitea: phrase('dependency.other'),
    forgejo: phrase('dependency.other'),
  };
  let href =
    provider === 'gitlab' ? repo.replace(/\.git$/, '') + '/-/settings/access_tokens' : grant.href;
  if (provider === 'github' && new URL(repo).origin === 'https://github.com') {
    const owner = new URL(repo).pathname.split('/')[1];
    href =
      'https://github.com/settings/personal-access-tokens/new?' +
      new URLSearchParams({
        name: 'Arivo dependencies',
        target_name: owner,
        expires_in: '1',
        contents: 'write',
      });
  }
  return html`<small>
    <a target="_blank" rel="noopener noreferrer" href="${href}"
      >${suggestions[provider] ? phrase('dependency.token') : phrase('dependency.open_git')} ↗</a
    >
    ${suggestions[provider] || phrase('dependency.scope')} ${phrase('dependency.expiry')}</small
  >`;
}

function diff(file) {
  const row = (line) =>
    html`<div class="dependency-diff">
      <small class="break">${line.name}${line.field === '==' ? '' : ' · ' + line.field}</small>
      <code class="break">− ${line.before}</code>
      <code class="break">+ ${line.after}</code>
    </div>`;
  const metadata = (line) => / · (resolved|integrity)$/.test(line.field);
  const more = file.lines.filter(metadata);
  return html`<div class="grant-row">
    <b class="break">${file.path}</b>
    ${file.lines.filter((l) => !metadata(l)).map(row)}
    ${
      more.length
        ? html`<details>
            <summary>${phrase('dependency.archives')}</summary>
            ${more.map(row)}
          </details>`
        : ''
    }
  </div>`;
}

function propose(ticket, header) {
  const { review, owner, row } = ticket;
  const { approval } = review;
  present(
    phrase('dependency.review'),
    form(
      'dependency-publish',
      html`
        ${header}
        ${facts([
          [phrase('common.instance'), review.id],
          [phrase('dependency.repo'), approval.repo],
          [phrase('dependency.source_branch'), review.base],
          [phrase('audit.commit'), review.artifact],
          [phrase('software.branch'), approval.branch],
        ])}
        ${review.diff.map(diff)}
        <small>${phrase('dependency.effect')}</small>
        ${
          owner
            ? html`<b>${phrase('dependency.single_use')}</b>
                <small>${phrase('dependency.target')}</small>
                ${guidance(review)}
                ${!window.isSecureContext ? html`<small class="warn">${phrase('dependency.insecure')}</small>` : ''}
                ${field('login', phrase('dependency.login'), review.provider === 'gitlab' ? 'oauth2' : '', { required: true, maxLength: 160 })}
                ${field('token', phrase('dependency.write'), '', { type: 'password', required: true, maxLength: 8192, autocomplete: 'new-password' })} `
            : html`<small>${phrase('dependency.owner')}</small>`
        }
        ${toggle('confirm', phrase('dependency.checked'), false, 'dependency-consent')}
        <small role="status"></small>
        <div class="actions">
          ${row ? button('decide-no', phrase('action.decline'), { id: row.operation_id }) : button('dependency-revise', phrase('dependency.change'))}
        </div>
      `,
      owner ? phrase('dependency.create') : phrase('dependency.ask'),
    ),
  );
  plans.set($('[data-form=dependency-publish]'), ticket);
}

export function reviewDependencyBranch(row, server, after) {
  propose(
    { review: row.summary.git_change, row, owner: true, after },
    html` ${facts([
      [phrase('dependency.author'), row.actor],
      [phrase('common.server'), server],
    ])}`,
  );
}

function showResult(review, out, canChoose) {
  const { approval } = review;
  if (!out.verified || out.branch !== approval.branch || !sha(out.commit))
    throw new MessageError(phrase('dependency.retry'));
  let compare = '';
  if (review.compare) {
    const repo = new URL(gitURL(approval.repo)),
      url = new URL(review.compare);
    if (
      url.protocol === 'https:' &&
      url.origin === repo.origin &&
      !url.username &&
      !url.password &&
      url.pathname.startsWith(repo.pathname.replace(/\.git$/, '') + '/')
    )
      compare = url.href;
  }
  present(
    phrase('dependency.created'),
    html`<div class="col">
      <b class="break">${out.branch}</b>
      <code class="break">${out.commit}</code>
      <p>${phrase('dependency.separate')}</p>
      ${!out.base_current ? html`<p class="warn">${phrase('dependency.changed_base')}</p>` : ''}
      ${compare ? html`<a href="${compare}" rel="noopener noreferrer" target="_blank">${review.provider === 'gitlab' ? phrase('dependency.mr') : phrase('dependency.pr')} ↗</a>` : html`<small>${phrase('dependency.manual')}</small>`}
      ${
        canChoose && out.base_current
          ? html`<small>${phrase('dependency.deploy_effect')}</small>
              <div class="actions">
                ${button('dependency-update', phrase('dependency.pick_commit'), { id: out.commit })}
              </div>`
          : ''
      }
      <div class="actions end">${button('close', phrase('release.done'), { kind: 'primary' })}</div>
    </div>`,
  );
}

onChange('dependency-consent', (_, input) => {
  if (input.checked) input.form.querySelector('[role=alert]').textContent = '';
});
onForm('dependency-publish', async (d, f) => {
  const { ctx, review, query, owner, request, row, after } = plans.get(f);
  if (!d.confirm) throw new MessageError(phrase('dependency.confirm'));
  if (!row && (ctx !== current() || state.node !== ctx.node))
    throw new MessageError(phrase('dependency.choose_server'));
  const auth = { confirm: true };
  if (owner) {
    auth.write = { login: d.login.trim(), token: d.token };
    f.elements.token.value = '';
  }
  const status = f.querySelector('[role=status]');
  const actions = f.querySelectorAll('button');
  setText(status, owner ? phrase('dependency.preparing') : phrase('dependency.submitting'));
  actions.forEach((b) => (b.disabled = true));
  try {
    const result = row
      ? await panel('decision', { id: row.operation_id, approve: true, ...auth })
      : await mutate(
          'dependency-branch',
          { ...query, approval: review.approval, ...auth },
          ctx.node,
          { requestId: request },
        );
    if (!f.isConnected) return;
    if (row) {
      after();
      showResult(review, result.result, false);
      return;
    }
    if (ctx !== current() || state.node !== ctx.node) return;
    reset(ctx);
    if (!owner) {
      present(phrase('dependency.requested'), html`<p>${phrase('dependency.decision')}</p>`);
      return;
    }
    showResult(review, result, true);
  } catch (error) {
    // Preserve the request ID across a lost HTTP response. A definite rejection
    // can be corrected with a fresh token and must get its own request.
    if (!row && error.apiError) plans.get(f).request = requestId();
    throw error;
  } finally {
    status.textContent = '';
    actions.forEach((b) => (b.disabled = false));
  }
});
