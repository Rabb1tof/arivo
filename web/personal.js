import { phrase, eventCaption, joinText, MessageError, errorText, setText } from './language.js';
import { listText } from './format.js';
// Saved drafts contain only the fields safe to reuse. Form inputs live on the
// selected destination and follow the same deployment path as a new project.
import {
  $,
  html,
  form,
  field,
  button,
  on,
  onForm,
  card,
  heading,
  empty,
  facts,
  dialog,
  close,
  confirmAction,
  toast,
  stamp,
} from './components.js';
import { panel, call, state, go, refresh } from './client.js';
import { nodeName, unavailable } from './targets.js';

const methods = {
  docker: 'Docker',
  compose: 'Docker Compose',
  systemd: phrase('personal.program'),
};
const names = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const reviews = new WeakMap();
const visible = (el, node) => el.isConnected && $('#modal').open && node === state.node;

function publicFields(saved) {
  return Object.entries(saved.recipe.fields).map(([name, value]) => [
    name,
    eventCaption({ presentation: saved.field_labels?.[name] }) || value,
  ]);
}

function summary(saved) {
  const recipe = saved.recipe;
  const c = recipe.config;
  const rows = [
    [phrase('delegation.start'), methods[c.method]],
    ...(c.repo
      ? [
          ['Git', c.repo],
          [phrase('personal.ref'), c.branch],
          [phrase('personal.directory'), c.directory || phrase('personal.root')],
        ]
      : []),
    [
      phrase('traffic.source'),
      c.compose_yaml ? phrase('personal.compose') : c.source || phrase('deploy.start'),
    ],
    ...(c.build || recipe.require_build
      ? [[phrase('advisory.build'), c.build || phrase('personal.again')]]
      : []),
    ...(c.start || recipe.require_start
      ? [[phrase('personal.command'), c.start || phrase('personal.again')]]
      : []),
    ...(recipe.services.length ? [[phrase('navigation.services'), listText(recipe.services)]] : []),
    ...(recipe.volumes.length ? [[phrase('personal.volumes'), listText(recipe.volumes)]] : []),
    [phrase('deploy.port'), c.port || phrase('personal.no_port')],
    ['CPU', c.cpu ? phrase('project.quota', { cpu: c.cpu }) : phrase('project.unlimited')],
    [
      phrase('common.ram'),
      c.memory ? phrase('project.memory', { size: c.memory }) : phrase('project.unlimited'),
    ],
    ...(c.log_rotation
      ? [
          [
            phrase('personal.logs'),
            phrase('personal.rotation', {
              size: c.log_rotation.size_mib,
              files: c.log_rotation.files,
            }),
          ],
        ]
      : []),
    [
      phrase('audit.restart'),
      {
        'on-failure': phrase('deploy.on_failure'),
        always: phrase('deploy.always'),
        no: phrase('map.manual'),
      }[c.restart] || phrase('domain.default'),
    ],
    ...(c.health ? [[phrase('personal.health'), c.health]] : []),
    ...(recipe.git_access || recipe.registries.length
      ? [
          [
            phrase('personal.reconnect'),
            listText([...(recipe.git_access ? ['Git'] : []), ...recipe.registries]),
          ],
        ]
      : []),
  ];
  return html`<div class="col">
    ${facts(rows)}
    ${
      Object.keys(recipe.fields).length
        ? html`<details open>
            <summary>
              ${phrase('personal.fields', { count: Object.keys(recipe.fields).length })}
            </summary>
            ${facts(publicFields(saved))}
          </details>`
        : ''
    }
    ${
      c.compose_yaml
        ? html`<details>
            <summary>${phrase('personal.preview')}</summary>
            <pre class="personal-file">${c.compose_yaml}</pre>
          </details>`
        : ''
    }
    ${recipe.domain ? html`<small>${phrase('personal.https')}</small>` : ''}
    ${recipe.require_build || recipe.require_start ? html`<small class="warn">${phrase('personal.custom')}</small>` : ''}
    <small>${phrase('personal.excluded')}</small>
  </div>`;
}

export function personalButton(p) {
  if (
    [
      'wg-easy',
      'amneziawg',
      'telemt',
      'gost',
      '3x-ui',
      'outline',
      'plainstats',
      'adminer',
      'headscale',
      'adguard-home',
    ].includes(p.template)
  )
    return '';
  const reason = unavailable(state.nodes.find((n) => n.id === state.node));
  if (reason || !(state.accessVersion >= 6) || !p.runtime?.release) return '';
  return button('personal-preview', phrase('personal.save_as'), {
    id: p.id + '@' + p.runtime.release,
  });
}
on('personal-preview', async (value) => {
  const [id, release] = value.split('@'),
    node = state.node;
  dialog(
    phrase('personal.title'),
    html`<p id="personal-wait" role="status">${phrase('personal.reviewing')}</p>`,
  );
  const marker = $('#personal-wait');
  let draft;
  try {
    draft = await call('personal-preview', { id, release }, undefined, node);
  } catch (e) {
    if (visible(marker, node))
      dialog(
        phrase('personal.cannot_save'),
        html`<p role="alert" class="break">${errorText(e)}</p>
          ${button('close', phrase('action.close'))}`,
      );
    return;
  }
  if (!visible(marker, node)) return;
  if (draft.id !== id || draft.release !== release)
    throw new MessageError(phrase('personal.changed'));
  dialog(
    phrase('personal.save_as'),
    form(
      'personal-save',
      html` <small class="break">${names(node)} · ${id}</small>
        ${field('name', phrase('personal.name'), id.replace(':', ' ').slice(0, 64), { required: true, maxLength: 64 })}
        ${summary(draft)}
        <small role="status"></small>`,
      phrase('personal.save'),
    ),
  );
  const f = $('[data-form=personal-save]');
  reviews.set(f, { node, id, release, plan: draft.plan });
  f.elements.name.focus();
});
onForm('personal-save', async (d, f) => {
  const prior = reviews.get(f);
  if (!prior || prior.node !== state.node) throw new MessageError(phrase('disk.recheck'));
  const status = f.querySelector('[role=status]');
  setText(status, phrase('personal.verify'));
  let saved;
  try {
    saved = await panel('personal-save', { ...prior, name: d.name.trim(), confirm: true });
  } finally {
    status.textContent = '';
  }
  if (!visible(f, prior.node)) return;
  dialog(
    phrase('personal.saved'),
    html`<div class="col">
      <p class="break">${phrase('personal.location', { name: saved.name })}</p>
      <div class="actions">
        ${button('personal-templates', phrase('catalog.own'), { kind: 'primary' })}${button('close', phrase('map.instance'))}
      </div>
    </div>`,
  );
});
on('personal-templates', () => go('templates', 'mine'));
on('personal-new', (id) => go('deploy', id, 'mine'));
on('personal-detail', async (id, b) => {
  const node = state.node;
  const saved = await panel('personal-template', { id });
  if (!b.isConnected || state.node !== node || $('#modal').open) return;
  dialog(
    phrase('personal.title'),
    html`<div class="col">
      <b class="break">${saved.name}</b>
      ${summary(saved)}
      <div class="actions">
        ${button('personal-new', phrase('personal.configure'), { kind: 'primary', id })}
        ${button('personal-remove', phrase('personal.delete'), { id, kind: 'danger' })}
      </div>
    </div>`,
  );
  reviews.set($('[data-action=personal-remove]'), saved);
});
on('personal-remove', (id, b) => {
  const saved = reviews.get(b);
  if (!saved || saved.id !== id) throw new MessageError(phrase('personal.reopen'));
  confirmAction(
    phrase('personal.confirm'),
    phrase('personal.remove', { name: saved.name }),
    phrase('personal.delete'),
    async () => {
      const confirm = $('#modal [data-action=confirm]');
      const node = state.node;
      await panel('personal-delete', { id, plan: saved.plan, confirm: true });
      if (!visible(confirm, node)) return;
      close();
      if (state.route === 'templates') refresh();
      toast(phrase('personal.deleted'));
    },
  );
});

export async function savedTemplates(signal) {
  const { items } = await panel('personal-templates', {}, signal);
  return {
    view: html`<div class="col">
      ${heading(phrase('personal.count', { count: items.length }), button('go', phrase('personal.official'), { id: 'templates' }))}
      ${
        !items.length
          ? empty(
              phrase('personal.instructions'),
              button('go', phrase('link.projects'), { id: 'projects' }),
            )
          : html`<div class="recipe-grid">
              ${items.map((item) =>
                card(
                  html`<span class="break">${item.name}</span>`,
                  html`<div class="col">
                    <small
                      >${methods[item.method]}${item.git ? ' · Git' : ''} ·
                      ${stamp(item.created)}</small
                    >
                    <small class="break">${names(item.node)} · ${item.origin}</small>
                    <small
                      >${phrase('personal.summary', { count: item.secrets.length, volumes: item.volumes })}</small
                    >
                    <div class="actions">
                      ${button('personal-new', phrase('action.deploy'), { kind: 'primary', id: item.id })}
                      ${button('personal-detail', phrase('personal.detail'), { id: item.id })}
                    </div>
                  </div>`,
                ),
              )}
            </div>`
      }
    </div>`,
  };
}

export function freshDraft(saved, items) {
  const c = saved.recipe.config;
  let project = c.project;
  for (let n = 2; items.some((p) => p.project === project); n++)
    project = c.project.slice(0, 32).replace(/-+$/, '') + '-' + n;
  return { ...c, project, variables: [], inline_compose: !!c.compose_yaml };
}
export function freshFields(saved) {
  const r = saved.recipe;
  return html`<div class="launch-profile col">
    <strong class="break">${phrase('personal.template', { name: saved.name })}</strong>
    <small>${phrase('personal.independent')}</small>
    ${r.volumes.length ? html`<small class="break">${phrase('personal.empty_volumes', { names: listText(r.volumes) })}</small>` : ''}
    ${r.git_access || r.registries.length ? html`<p>${phrase('personal.connection')}</p>` : ''}
    ${r.require_build || r.require_start ? html`<small class="warn">${phrase('personal.commands')}</small>` : ''}
    ${r.domain ? html`<small>${phrase('personal.domain')}</small>` : ''}
    ${
      Object.keys(r.fields).length
        ? html`<strong>${phrase('personal.values')}</strong>
            ${publicFields(saved).map(([k, label]) => field('personal.' + k, joinText(k, ' · ', label), '', { type: 'password', required: true, autocomplete: 'new-password', maxLength: 4096 }))}`
        : ''
    }
  </div>`;
}
export function setupPersonal(f, saved) {
  const r = saved.recipe;
  f.personal = r;
  f.personalKeys = new Set([...Object.keys(r.fields), ...r.derived]);
  f.elements.yaml.value = r.config.compose_yaml || '';
  f.elements.start.required = r.require_start;
  f.elements.build.required = r.require_build;
  f.elements.method.disabled = true;
}

export function personalEnv(f, values, domain) {
  const r = f.personal;
  if (!r) return values;
  const result = new Map(Object.entries(values));
  for (const key of f.personalKeys) {
    if (result.has(key)) throw new MessageError(phrase('personal.once', { key }));
  }
  if (r.domain && !domain) throw new MessageError(phrase('personal.proxy'));
  for (const key of r.derived) result.set(key, key === 'ARIVO_DOMAIN' ? domain : String(!domain));
  for (const key of Object.keys(r.fields)) {
    const value = f.elements.namedItem('personal.' + key).value;
    if (!value) throw new MessageError(phrase('personal.new_value', { key }));
    result.set(key, value);
  }
  return Object.fromEntries(result);
}
