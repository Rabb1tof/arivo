import { displayFields, setText, phrase, joinText, MessageError } from './language.js';
import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  on,
  onForm,
  onChange,
  button,
  submit,
  dialog,
  close,
  toast,
  bytes,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';

export const categories = [
  [phrase('clean.archives'), phrase('clean.archives_help')],
  [phrase('clean.images'), phrase('clean.images_help')],
  [phrase('clean.temporary'), phrase('clean.temporary_help')],
  [phrase('clean.releases'), phrase('clean.releases_help')],
  [phrase('log.system'), phrase('clean.journal_help'), 'journal', 30],
  [phrase('clean.logs'), phrase('clean.logs_help'), 'rotated', 30],
  [phrase('clean.apt'), phrase('clean.apt_help'), 'apt', 14],
  [phrase('clean.folders'), phrase('clean.folders_help')],
];
const kinds = [
  ['rotated', phrase('clean.rotated')],
  ['logs', phrase('clean.include_logs')],
  ['temporary', phrase('clean.temp_files')],
  ['cache', phrase('clean.cache_files')],
];
export const modes = {
  off: [phrase('clean.manual'), phrase('clean.manual_help')],
  report: [phrase('clean.report_only'), phrase('clean.report_help')],
  auto: [phrase('grant.auto_cleanup'), phrase('clean.auto_help')],
};
export const days = [
  phrase('clean.daily'),
  phrase('day.monday'),
  phrase('day.tuesday'),
  phrase('day.wednesday'),
  phrase('day.thursday'),
  phrase('day.friday'),
  phrase('day.saturday'),
  phrase('day.sunday'),
];
export const timeOf = (p) => [p.hour, p.minute].map((n) => String(n).padStart(2, '0')).join(':');
export const ageOf = (p, i) =>
  i < 4 ? (p.selected[i] ? p.days[i] : null) : p.server?.[categories[i][2]];
// Journal rotation is a service action with an explicit retention value.
// Keep literal paths and image references as supplied by the server.
export const candidateName = (file) =>
  file.kind === 4 && Number.isSafeInteger(file.age) && file.age > 0
    ? phrase('clean.journal_item', { days: phrase('clean.day_count', { count: file.age }) })
    : displayFields(file, 'name').name;
export const fileScope = (file) =>
  file.kind === 4 ? phrase('clean.size_unknown') : bytes(file.bytes);
export const summaryBytes = (size, journal) =>
  journal
    ? size
      ? phrase('clean.size_and_rotation', { size: bytes(size) })
      : phrase('clean.size_unknown')
    : phrase('clean.up_to', { size: bytes(size) });
export const extra = (report) => {
  const s = report.server;
  if (!s) return '';
  return html`<div class="col tight">
    ${report.journal ? html`<small>${s.journal_usage != null ? phrase('clean.journal_size', { size: bytes(s.journal_usage) }) : phrase('clean.journal')}${phrase('clean.journal_effect')}</small>` : ''}
    ${s.unrotated ? html`<small>${phrase('clean.unrotated', { count: s.unrotated })}</small>` : ''}
    ${s.active ? html`<small>${phrase('clean.in_use', { count: s.active })}</small>` : ''}
    ${s.recent ? html`<small>${phrase('clean.recent', { count: s.recent })}</small>` : ''}
    ${s.skipped ? html`<small>${phrase('clean.skipped', { count: s.skipped })}</small>` : ''}
  </div>`;
};

function selector(p, i, disabled = false) {
  const [name, about, , initial] = categories[i];
  const age = ageOf(p, i);
  return html`<div class="cleanRow cleanChoice">
    <div class="grow">
      ${toggle('pick' + i, name, !!age, 'clean-pick', String(i), disabled && !age)}
      <small class="break">${about}</small>
    </div>
    <div class="keep-days" ${!age ? 'hidden' : ''}>
      ${field('days' + i, phrase('clean.days'), i < 4 ? p.days[i] : age || initial, { type: 'number', min: 1, max: 3650, required: true })}
    </div>
  </div>`;
}
const ageInput = (i) =>
  field('keep' + i, phrase('clean.days'), 14, {
    type: 'number',
    min: 1,
    max: 3650,
    required: true,
  });
function addFolder(form, folder) {
  const index = Number(form.dataset.index || 0);
  const target = form.querySelector('[data-folders]');
  if (target.children.length >= 12) throw new MessageError(phrase('clean.max_folders'));
  form.dataset.index = String(index + 1);
  const box = document.createElement('div');
  box.dataset.folder = String(index);
  box.className = 'clean-folder col tight';
  paint(
    box,
    html`<div class="clean-folder-top">
        ${select('kind' + index, phrase('clean.kind'), kinds, folder?.kind || 'rotated', 'folder-kind')}
        ${ageInput(index)}
      </div>
      ${field('folder' + index, phrase('clean.path'), folder?.path || '', { required: true, maxLength: 241 })}
      <div class="spread wrap">
        <small class="break" data-example></small
        >${button('clean-folder-remove', phrase('clean.remove_folder'))}
      </div>`,
  );
  target.append(box);
  if (folder) form.elements['keep' + index].value = folder.days;
  example(box.querySelector('select'));
  if (!folder) box.querySelector('select').focus();
}
function example(el) {
  const suffix = { cache: 'cache', temporary: 'tmp', rotated: 'logs', logs: 'logs' }[el.value];
  const row = el.closest('[data-folder]');
  const path = '/srv/myapp/' + suffix;
  row.querySelector('[name^=folder]').placeholder = path;
  setText(
    row.querySelector('[data-example]'),
    joinText(
      phrase('clean.example', { path }),
      el.value === 'logs' ? phrase('clean.check_log') : '',
    ),
  );
}
onChange('folder-kind', (_, el) => example(el));
on('clean-folder-add', (_, el) => {
  addFolder(el.form);
  invalidate(el.form);
});
on('clean-folder-remove', (_, el) => {
  const form = el.form;
  el.closest('[data-folder]').remove();
  invalidate(form);
});
const editors = new WeakMap();
const live = (f) =>
  f.isConnected && f.closest('dialog')?.open && editors.get(f)?.node === state.node;
const picks = (f) =>
  [4, 5, 6].some((i) => f.elements['pick' + i]?.checked) || !!f.querySelector('[data-folder]');
// WebKit can cancel a pending click if a field commits on blur and
// replaces the text node under the pointer. Change it only on a new step.
function saveLabel(f, key) {
  const ctx = editors.get(f);
  if (ctx.saveStep === key) return;
  ctx.saveStep = key;
  setText(f.querySelector('[type=submit]'), phrase(key));
}
function invalidate(f) {
  const ctx = editors.get(f);
  ctx.version++;
  ctx.preview = '';
  paint(f.querySelector('[data-draft]'), html``);
  const mode = f.elements.mode.value;
  const auto = mode === 'auto';
  const warning = f.querySelector('#schedule-warning');
  const required = [
    ...(auto ? ['cleanup', 'auto-cleanup'] : []),
    ...(picks(f) ? ['host-cleanup'] : []),
  ];
  const missing = required.filter((k) => ctx.enabled && !ctx.enabled.includes(k));
  f.querySelector('#schedule-fields').hidden = mode === 'off';
  f.elements.at.disabled = mode === 'off';
  f.elements.weekday.disabled = mode === 'off';
  const clock = f.elements.at.value;
  setText(
    f.querySelector('#mode-help'),
    mode !== 'off' && clock
      ? phrase('clean.when', {
          day: days[Number(f.elements.weekday.value)],
          time: clock,
          effect: modes[mode][1],
        })
      : modes[mode][1],
  );
  warning.hidden = !missing.length;
  if (missing.length)
    paint(
      warning,
      html`${phrase('clean.permission')}
        <code class="break">sudo arivo settings --enable ${missing.join(',')}</code
        >${phrase('clean.refresh')}`,
    );
  const save = f.querySelector('[type=submit]');
  save.disabled = missing.length > 0 && mode !== 'off';
  saveLabel(f, auto && ctx.server ? 'schedule.preview_auto' : 'action.save');
  const draft = f.querySelector('[data-action=clean-draft]');
  if (draft) draft.hidden = auto;
}
onChange('clean-pick', (_, el) => {
  el.closest('.cleanChoice').querySelector('.keep-days').hidden = !el.checked;
  updateAge(el);
});
function updateAge(el) {
  el.form.elements['days' + el.dataset.id].disabled = !el.checked;
}

export function editRules(policy, supported, revision) {
  const node = state.node;
  const target = state.nodes.find((n) => n.id === node);
  const rights = target?.snapshot?.privileges?.enabled;
  const enabled = Array.isArray(rights) ? rights : null;
  const missing = enabled && !enabled.includes('host-cleanup');
  dialog(
    phrase('clean.settings'),
    html`<form class="col" data-form="clean">
      <div class="clean-settings-body col">
        <b class="break">${target?.name || target?.snapshot?.host?.name || node}</b>
        <div class="col tight">
          ${select(
            'mode',
            phrase('clean.mode'),
            Object.entries(modes).map(([id, [label]]) => [id, label]),
            policy.mode,
          )}
          <small id="mode-help" role="status"></small>
          <div id="schedule-fields" class="grid2">
            ${select(
              'weekday',
              phrase('clean.repeat'),
              days.map((label, i) => [i, label]),
              policy.weekday,
            )}
            ${field('at', phrase('clean.time'), timeOf(policy), { type: 'time', required: true })}
          </div>
        </div>
        <small>${phrase('clean.keep')}</small>
        <div class="clean-sources">
          <section>
            <h3>${phrase('clean.server')}</h3>
            ${
              supported
                ? html` ${missing ? html`<small class="gold">${phrase('clean.disabled')} <code class="break">sudo arivo settings --enable host-cleanup</code>.</small>` : ''}
                    ${[4, 5, 6].map((i) => selector(policy, i, missing))}
                    <div class="col tight clean-folders">
                      <b>${phrase('clean.folders')}</b>
                      <small>${phrase('clean.folder_hint')}</small>
                      <div data-folders class="col"></div>
                      <div>
                        ${button('clean-folder-add', phrase('clean.add'), { symbol: 'plus', disabled: !!missing })}
                      </div>
                    </div>`
                : html`<small>${phrase('clean.upgrade')}</small>`
            }
          </section>
          <section>
            <h3>${phrase('clean.data')}</h3>
            ${[0, 1, 2, 3].map((i) => selector(policy, i))}
          </section>
        </div>
        <small class="gold" role="status" id="schedule-warning"></small>
        <div data-draft class="col tight" role="status"></div>
        <div role="alert" class="error"></div>
      </div>
      <div class="actions end clean-controls">
        ${supported ? button('clean-draft', phrase('clean.check')) : ''}
        ${submit(phrase('action.save'))}
      </div>
    </form>`,
  );
  const f = $('#modal [data-form=clean]');
  editors.set(f, { node, enabled, server: supported, policy, revision, version: 0 });
  for (const item of policy.server?.folders || []) addFolder(f, item);
  for (const el of f.querySelectorAll('[data-change=clean-pick]')) updateAge(el);
  f.oninput = () => invalidate(f);
  f.onchange = () => invalidate(f);
  invalidate(f);
}

function collect(f) {
  const { policy } = editors.get(f);
  const data = Object.fromEntries(new FormData(f));
  const [hour, minute] =
    data.mode === 'off' ? [policy.hour, policy.minute] : data.at.split(':').map(Number);
  const draft = {
    mode: data.mode,
    weekday: data.mode === 'off' ? policy.weekday : Number(data.weekday),
    hour,
    minute,
    selected: policy.selected.map((_, i) => !!data['pick' + i]),
    days: policy.days.map((d, i) => Number(data['days' + i] ?? d)),
  };
  if (picks(f)) {
    const folders = [...f.querySelectorAll('[data-folder]')].map((e) => {
      const i = e.dataset.folder;
      return {
        path: data['folder' + i].trim(),
        kind: data['kind' + i],
        days: Number(data['keep' + i]),
      };
    });
    draft.server = { folders };
    for (const i of [4, 5, 6])
      if (data['pick' + i]) draft.server[categories[i][2]] = Number(data['days' + i]);
  }
  if (!draft.server && !draft.selected.some(Boolean) && draft.mode !== 'off')
    throw new MessageError(phrase('clean.choose_source'));
  return draft;
}

async function previewDraft(f, draft) {
  const ctx = editors.get(f);
  const version = ctx.version;
  const box = f.querySelector('[data-draft]');
  setText(box, phrase('clean.checking'));
  let plan;
  try {
    plan = await call('cleanup-preview', { policy: draft }, undefined, ctx.node);
  } catch (error) {
    if (!live(f) || version !== ctx.version) return;
    box.textContent = '';
    throw error;
  }
  if (!live(f) || ctx.version !== version) return;
  if (!plan.draft) {
    box.textContent = '';
    throw new MessageError(phrase('clean.update'));
  }
  ctx.preview = JSON.stringify(draft);
  const auto = draft.mode === 'auto';
  paint(
    box,
    html`<b>${phrase('clean.planned', { count: plan.count })}</b>
      <small>${summaryBytes(plan.bytes, plan.journal)}${phrase('clean.pending')}</small>
      ${plan.incomplete ? html`<p class="gold">${phrase('clean.partial')}</p>` : ''} ${extra(plan)}
      ${
        plan.count
          ? html`<details>
              <summary>${phrase('clean.list')}</summary>
              <ul class="clean-confirm disk-points">
                ${plan.items.map((r) => html`<li>${candidateName(r)} · ${fileScope(r)}</li>`)}
              </ul>
            </details>`
          : ''
      }
      ${auto ? html`<p class="gold">${phrase('clean.auto_warning', { day: days[draft.weekday], time: timeOf(draft) })}</p>` : ''}`,
  );
  if (auto) saveLabel(f, 'schedule.save_auto');
  box.scrollIntoView({ block: 'start' });
}
on('clean-draft', async (_, b) => {
  const f = b.form;
  if (!live(f) || !f.reportValidity()) return;
  f.querySelector('[role=alert]').textContent = '';
  return previewDraft(f, collect(f));
});
onForm('clean', async (_, f) => {
  if (!live(f)) return;
  const ctx = editors.get(f);
  const draft = collect(f);
  if (ctx.server && draft.mode === 'auto' && ctx.preview !== JSON.stringify(draft))
    return previewDraft(f, draft);
  const version = ctx.version;
  await mutate(
    'save-cleanup',
    {
      policy: draft,
      ...(ctx.server ? { expected: ctx.policy, expected_revision: ctx.revision } : {}),
    },
    ctx.node,
  );
  if (!live(f)) return;
  if (version !== ctx.version) throw new MessageError(phrase('clean.old_version'));
  close();
  toast(
    draft.mode === 'off'
      ? phrase('clean.saved_off')
      : phrase('clean.saved', { day: days[draft.weekday], time: timeOf(draft) }),
  );
  refresh();
});
