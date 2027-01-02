import {
  $,
  html,
  pendingContent,
  button,
  icon,
  help,
  dialog,
  close,
  facts,
  field,
  toast,
  on,
  onChange,
  onForm,
} from './components.js';
import { call, panel, state, signedIn, refresh, requestId } from './client.js';
import { nodeName, unavailable } from './targets.js';
import { accessIssue } from './server-access.js';
import { explanation } from './access-rules.js';
import { deploying, submitTask } from './deployments.js';
import { changeCatalog } from './catalog.js';
import { bindingLabel } from './container-ports.js';
import { phrase, MessageError, errorText, eventCaption, setText, joinText } from './language.js';
import { listText, number } from './format.js';

const server = () => state.nodes.find((s) => s.id === state.node);
function blocked(s, id) {
  if (unavailable(s)) return unavailable(s);
  if (!s.local && /^v?0\.(?:[0-2]\.|3\.(?:[012](?:$|[-+])|3-))/.test(s.version))
    return phrase('removal.upgrade');
  return explanation(
    accessIssue('apps', {
      node: s,
      busy: deploying(id) ? phrase('removal.busy') : '',
    }),
  );
}

export function removeButton(id, { compact = false, service = false, last = false } = {}) {
  const s = server();
  if (!id || !s || !(s.local || s.control)) return '';
  const reason = blocked(s, id);
  const label = last ? phrase('removal.project') : phrase('team.remove');
  const title = phrase(last ? 'removal.project_title' : 'removal.instance_title', { id });
  const control = compact
    ? html`<button
        type="button"
        class="icon danger"
        data-action="remove-instance"
        data-id="${id}"
        aria-label="${title}"
        title="${title}"
        ${reason ? 'disabled' : ''}
      >
        ${icon('cleanup', 17)}
      </button>`
    : button('remove-instance', service ? title : label, {
        id,
        title,
        symbol: 'cleanup',
        kind: 'danger',
        disabled: !!reason,
      });
  return reason
    ? html`<span class="row g6">${control}${help(reason, phrase('removal.why', { id }))}</span>`
    : control;
}

export function busyProjectNotice() {
  const notice = eventCaption({ presentation: { key: 'server.services.busy', args: {} } });
  return html`<div class="row wrap" role="status">
    <small class="grow break">${notice}</small>
    ${button('reload-project', phrase('services.refresh'), { symbol: 'rotate' })}
  </div>`;
}

function review(projects, id) {
  const p = projects.find((item) => item.id === id);
  // Both opening and confirming removal require a fresh, settled runtime.
  if (p?.runtime?.busy === true) {
    dialog(joinText(phrase('navigation.project'), ' · ', id), busyProjectNotice());
    return null;
  }
  if (!p?.runtime?.release || !Number.isSafeInteger(p.runtime.changed))
    throw new MessageError(phrase('removal.unavailable'));
  const others = projects
    .filter((item) => item.project === p.project && item.id !== id)
    .map((item) => item.instance)
    .sort();
  const local = p.local_port || p.bind || (p.method === 'systemd' && p.port);
  const ports = [
    ...(p.publish ? [phrase('removal.external', { port: String(p.publish) })] : []),
    ...(local && local !== p.publish ? ['127.0.0.1:' + local] : []),
    ...(p.port && p.method !== 'systemd'
      ? [phrase('removal.container', { port: String(p.port) })]
      : []),
    ...(p.ports || []).map(bindingLabel),
  ];
  // Compare raw port fields, including a configured binding hidden by a live
  // port. Translated labels are presentation only. Losing a sibling would
  // turn an instance removal into a project removal.
  const key = JSON.stringify([
    p.runtime.release,
    p.runtime.changed,
    p.runtime.running,
    p.method,
    p.template,
    p.domains,
    p.publish,
    p.local_port,
    p.bind,
    p.port,
    (p.ports || []).map((b) => [b.host, b.target, b.protocol, b.public]),
    others,
  ]);
  return { p, others, ports, key };
}

function addresses(values, label) {
  if (values.length <= 4) return listText(values);
  return html`<details>
    <summary>${label} · ${number(values.length, 0)}</summary>
    ${listText(values)}
  </details>`;
}

function removalForm({ p, others, ports }, s, label) {
  const native = p.method === 'systemd';
  return html`<form class="col" data-form="remove-instance" data-id="${p.id}">
    ${facts([
      [phrase('common.server'), nodeName(s)],
      [phrase('common.instance'), p.id],
      ...(p.domains.length
        ? [
            [
              phrase('removal.release_domains'),
              addresses(p.domains, phrase('requests.all_domains')),
            ],
          ]
        : []),
      ...(ports.length
        ? [[phrase('removal.release_ports'), addresses(ports, phrase('ufw.any_port'))]]
        : []),
    ])}
    <p class="break">
      ${
        others.length
          ? others.length === 1
            ? phrase('removal.remaining', { instance: others[0] })
            : phrase('removal.other_instances')
          : phrase('removal.last', { name: p.project })
      }
      ${p.runtime.running ? phrase('removal.stop') : phrase('removal.stopped')}
    </p>
    ${native ? '' : html`<small class="gold">${phrase('removal.files')}</small>`}
    <fieldset class="removal-options">
      <legend>${phrase('removal.choice')}</legend>
      <label>
        <input type="radio" name="delete_data" value="keep" required data-change="removal-choice" />
        <span
          ><b>${phrase('removal.keep')}</b
          ><small>${native ? phrase('removal.native') : phrase('removal.docker')}</small></span
        >
      </label>
      <label>
        <input
          type="radio"
          name="delete_data"
          value="purge"
          required
          data-change="removal-choice"
        />
        <span
          ><b>${phrase('removal.purge')}</b><small>${phrase('removal.irreversible')}</small></span
        >
      </label>
    </fieldset>
    <div class="row">
      <small
        >${phrase('removal.dns')}${p.domains.length ? joinText(' ', phrase('removal.catalog')) : ''}</small
      >
      ${help(phrase('removal.restore'), phrase('removal.restore_title'))}
    </div>
    <div role="alert" class="error"></div>
    <div class="actions end">
      ${button('close', phrase('action.cancel'))}
      <button type="submit" class="btn danger" disabled>${label}</button>
    </div>
  </form>`;
}

let lookup = 0;
on('remove-instance', async (id, source) => {
  const node = state.node;
  const s = server();
  const reason = blocked(s, id);
  if (reason) throw new MessageError(reason);
  const ticket = ++lookup;
  const hash = location.hash;
  const menu = !!source.closest('#modal');
  const current = () =>
    ticket === lookup &&
    node === state.node &&
    hash === location.hash &&
    signedIn() &&
    source.isConnected &&
    !$('#view[aria-busy]') &&
    $('#modal').open === menu;
  if (!current()) return;
  try {
    const items = await call('projects', {}, undefined, node);
    if (!current()) return;
    const info = review(items, id);
    if (!info) return;
    if (deploying(id)) throw new MessageError(blocked(s, id));
    const label = info.others.length ? phrase('team.remove') : phrase('removal.project');
    dialog(joinText(label, '?'), removalForm(info, s, label));
    $('#modal form').removal = { ...info, node, hash, label };
  } catch (error) {
    if (current()) throw error;
  }
});

onChange('removal-choice', (value, input) => {
  const f = input.form;
  const submit = f.querySelector('[type=submit]');
  submit.disabled = false;
  setText(
    submit,
    value === 'purge'
      ? phrase(f.removal.others.length ? 'removal.instance_purge' : 'removal.project_purge')
      : f.removal.label,
  );
});
onForm('remove-instance', async ({ delete_data: choice }, f, id) => {
  const { p, key, node, hash, others } = f.removal;
  const current = () =>
    f.isConnected &&
    $('#modal').open &&
    signedIn() &&
    state.node === node &&
    location.hash === hash;
  if (!current()) return;
  if (id !== p.id || !['keep', 'purge'].includes(choice))
    throw new MessageError(phrase('removal.required'));
  const options = f.querySelector('fieldset');
  const submit = f.querySelector('[type=submit]');
  const restore = pendingContent(submit, phrase('release.checking'));
  options.disabled = submit.disabled = true;
  try {
    const [items, servers] = await Promise.all([
      call('projects', {}, undefined, node),
      node === 'local' ? state.nodes : panel('nodes'),
    ]);
    if (!current()) return;
    const reason = blocked(
      servers.find((s) => s.id === node),
      id,
    );
    if (reason) throw new MessageError(reason);
    const latest = review(items, id);
    if (!latest) return;
    if (latest.key !== key) throw new MessageError(phrase('removal.changed'));
    if (p.domains.length) await changeCatalog('add', p.domains, false, node);
    if (!current()) return;
    if (deploying(id)) throw new MessageError(blocked(server(), id));
  } catch (error) {
    if (current()) throw error;
    return;
  } finally {
    options.disabled = submit.disabled = false;
    restore();
  }
  close();
  await submitTask(
    'remove-instance',
    {
      id,
      expected_release: p.runtime.release,
      expected_changed: p.runtime.changed,
      expected_publish: p.publish || 0,
      expected_others: others,
      previous_domains: p.domains,
      delete_data: choice === 'purge',
      confirmation: p.id,
    },
    p,
    node,
  );
});

// Deliberately separate from active applications. No remote or delegated
// request can resume a local cleanup, including through the normal delete UI.
function removalStage(item) {
  return item.stage_key?.startsWith('server.removal.stage_') ? phrase(item.stage_key) : item.stage;
}

export async function pendingRemovals(signal) {
  if (state.node !== 'local' || (state.member && state.access?.role !== 'owner')) return '';
  let items;
  try {
    ({ items } = await panel('removal-pending', {}, signal));
  } catch (error) {
    if (signal.aborted) return '';
    return html`<small class="gold">${phrase('removal.lookup')} ${errorText(error)}</small>`;
  }
  if (!items.length) return '';
  const enabled = server()?.snapshot?.privileges?.enabled;
  const allowed = !Array.isArray(enabled) || enabled.includes('apps');
  return html`<section class="card pad col" id="pending-removals">
    <h3>${phrase('removal.pending')}</h3>
    <small>${phrase('removal.pending_help')}</small>
    ${!allowed ? html`<small>${phrase('removal.command')} <code>sudo arivo settings --enable apps</code></small>` : ''}
    ${items.map(
      (item) =>
        html`<article class="spread wrap">
          <div class="grow">
            <b class="break">${item.id}</b>
            <small
              >${removalStage(item)} ·
              ${item.delete_data ? phrase('removal.purge_selected') : phrase('removal.keep_rest')}</small
            >
          </div>
          ${item.available ? button('removal-review', phrase('removal.inspect'), { id: item.id, disabled: !allowed }) : html`<small>${phrase('removal.legacy')}</small>`}
        </article>`,
    )}
  </section>`;
}

const recoveryForms = new WeakMap();
on('removal-review', async (id, source) => {
  const hash = location.hash;
  const current = () =>
    signedIn() &&
    state.node === 'local' &&
    hash === location.hash &&
    source.isConnected &&
    !$('#modal').open;
  if (!current()) return;
  const response = await panel('removal-pending');
  if (!current()) return;
  const item = response.items.find((row) => row.id === id);
  if (!item?.available || !item.expected) throw new MessageError(phrase('removal.refresh'));
  dialog(
    phrase('removal.finish'),
    html`<form class="col" data-form="finish-removal">
      ${facts([
        [phrase('common.server'), nodeName(server())],
        [phrase('common.instance'), id],
        [phrase('removal.stage'), removalStage(item)],
      ])}
      <p>${item.delete_data ? phrase('removal.purge_rest') : phrase('removal.keep_help')}</p>
      <small
        >${item.legacy ? joinText(phrase('removal.legacy_keep'), ' ') : ''}${phrase('removal.owner_changed')}</small
      >
      ${field('confirmation', phrase('removal.confirm', { id }), '', { required: true, autocomplete: 'off' })}
      <div role="alert" class="error"></div>
      <div class="actions end">
        ${button('close', phrase('action.cancel'))}
        <button type="submit" class="btn danger">
          ${item.delete_data ? phrase('removal.finish_purge') : phrase('removal.finish_keep')}
        </button>
      </div>
    </form>`,
  );
  recoveryForms.set($('#modal [data-form=finish-removal]'), {
    item,
    hash,
    request_id: requestId(),
  });
});
onForm('finish-removal', async ({ confirmation }, form) => {
  const context = recoveryForms.get(form);
  if (!context) return;
  const { item, hash, request_id } = context;
  const current = () =>
    signedIn() &&
    state.node === 'local' &&
    hash === location.hash &&
    form.isConnected &&
    $('#modal').open;
  if (!current()) return;
  if (confirmation !== item.id) throw new MessageError(phrase('removal.exact'));
  const submit = form.querySelector('button[type=submit]');
  submit.disabled = true;
  setText(submit, phrase('removal.verifying'));
  try {
    const result = await panel('finish-removal', {
      id: item.id,
      confirmation,
      delete_data: item.delete_data,
      expected: item.expected,
      request_id,
    });
    if (result?.ok !== true || result.id !== item.id)
      throw new MessageError(phrase('removal.unconfirmed'));
    if (!current()) return;
    close();
    toast(phrase('removal.completed', { id: item.id }));
    refresh();
  } catch (error) {
    if (!current()) return;
    recoveryForms.delete(form);
    dialog(
      phrase('removal.recheck'),
      html`<div class="col">
        <p role="alert">${error.apiError ? errorText(error) : phrase('removal.lost')}</p>
        <small>${phrase('removal.check_first')}</small>
        ${button('go', phrase('services.reload'), { id: 'projects' })}
      </div>`,
    );
  }
});
