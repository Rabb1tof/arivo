import { number } from './format.js';
import { phrase, joinText, MessageError, eventCaption } from './language.js';
import {
  $,
  html,
  paint,
  form,
  field,
  select,
  toggle,
  on,
  onForm,
  button,
  primary,
  heading,
  card,
  empty,
  stamp,
  dialog,
  close,
  confirmAction,
  toast,
  reference,
  shortReference,
} from './components.js';
import { panel, refresh, go } from './client.js';

const labels = {
  waiting: phrase('batch.waiting'),
  running: phrase('inbox.running'),
  preparing: phrase('batch.preparing'),
  applying: phrase('batch.applying'),
  verifying: phrase('batch.verifying'),
  unchanged: phrase('batch.unchanged'),
  done: phrase('release.done'),
  unknown: phrase('operation.unknown'),
  failed: phrase('state.failed'),
  paused: phrase('docker.paused'),
  stopping: phrase('batch.stopping'),
  cancelled: phrase('clean.cancelled'),
};
const drafts = new WeakMap();
// Keep the actual warning and confirmation flags separate from the caption.
function notice(row, field) {
  const caption = eventCaption({ presentation: row.labels?.[field] });
  return (
    caption ||
    html`<small>${phrase('language.original')}</small> <bdi dir="auto">${row[field]}</bdi>`
  );
}
function lines(plan) {
  return html`<div class="col">
    ${plan.steps.map(
      (s, i) =>
        html`<article class="grant-row">
          <div class="spread wrap">
            <b class="break">${number(i + 1, 0)}. ${s.server} · ${s.target.id}</b>
            <small
              class="${s.state === 'done' ? 'good' : ['failed', 'unknown'].includes(s.state) ? 'bad' : ''}"
              >${labels[s.state]}</small
            >
          </div>
          <div class="break">
            ${reference(joinText(s.from || phrase('release.installed'), s.to ? ' → ' + s.to : ''))}
          </div>
          <small
            >${s.backup ? phrase('batch.backup', { id: s.backup.slice(0, 12) }) : phrase('batch.no_volumes')}</small
          >
          ${s.warning ? html`<small class="warn">${notice(s, 'warning')}</small>` : ''}
          ${s.message ? html`<p class="break">${notice(s, 'message')}</p>` : ''}
        </article>`,
    )}
  </div>`;
}
function result(plan) {
  if (!plan) return '';
  const active = ['waiting', 'running'].includes(plan.state);
  return card(
    phrase('batch.queue', { state: labels[plan.state] || phrase('operation.unconfirmed') }),
    html`<div class="col" data-generation="${plan.generation}">
      <small>${phrase('batch.window', { from: stamp(plan.start), to: stamp(plan.end) })}</small>
      ${lines(plan)}
      ${active ? html`<div>${button('wave-stop', phrase('care.pause'), { id: plan.id })}</div>` : ''}
      ${
        plan.state === 'paused'
          ? html` <small>${phrase('batch.keep')}</small>
              <div class="actions">
                ${
                  plan.steps.some((s) => s.unconfirmed || (s.state === 'unknown' && !s.after))
                    ? html`<small class="warn">${phrase('batch.blocked')}</small>`
                    : primary(
                        'wave-resume',
                        phrase('batch.next_step', {
                          step:
                            plan.steps.findIndex((s) => !['unchanged', 'done'].includes(s.state)) +
                            1,
                        }),
                        'play',
                        plan.id,
                      )
                }
                ${button('wave-cancel', phrase('batch.finish'), { id: plan.id, kind: 'danger' })}
              </div>`
          : ''
      }
    </div>`,
  );
}

function editor(servers) {
  const eligible = servers.flatMap((s) =>
    s.items.map((item) => ({
      node: s.node,
      id: item.id,
      label: s.name + ' · ' + item.id + ' · ' + (shortReference(item.version) || item.method),
    })),
  );
  return card(
    phrase('batch.order'),
    html`<div class="col">
      <small>${phrase('batch.test_first')}</small>
      ${servers.filter((n) => n.error).map((n) => html`<small class="warn">${n.name} · ${notice(n, 'error')}</small>`)}
      ${
        eligible.length
          ? form(
              'wave-setup',
              html`
                ${select(
                  'next',
                  phrase('batch.target'),
                  eligible.map((t, i) => [i, t.label]),
                  '0',
                )}
                <div>${button('wave-add', phrase('batch.add'), { symbol: 'plus' })}</div>
                <div data-order class="col" aria-live="polite"></div>
                ${select(
                  'when',
                  phrase('batch.when'),
                  [
                    ['now', phrase('batch.now')],
                    ['later', phrase('batch.later')],
                  ],
                  'now',
                  'os-window',
                )}
                <div data-window class="grid2" hidden>
                  ${field('at', phrase('care.start'), '', { type: 'datetime-local' })}
                  ${select(
                    'minutes',
                    phrase('common.duration'),
                    [
                      [30, phrase('care.half_hour')],
                      [60, phrase('log.hour')],
                      [120, phrase('care.two_hours')],
                      [240, phrase('care.four_hours')],
                    ],
                    60,
                  )}
                </div>
                <small>${phrase('batch.window_help')}</small>
              `,
              phrase('batch.review'),
            )
          : empty(phrase('batch.empty'))
      }
    </div>`,
  );
}

function draw(f) {
  const { options, queue } = drafts.get(f);
  paint(
    f.querySelector('[data-order]'),
    queue.length
      ? html`${queue.map(
          (v, i) =>
            html`<div class="grant-row">
              <b class="break">${number(i + 1, 0)}. ${options[v].label}</b>
              <div class="actions">
                ${button('wave-up', phrase('action.up'), { id: i, disabled: !i })}
                ${button('wave-down', phrase('action.down'), { id: i, disabled: i === queue.length - 1 })}
                ${button('wave-remove', phrase('batch.remove'), { id: i })}
              </div>
            </div>`,
        )}`
      : html`<small>${phrase('batch.first')}</small>`,
  );
  const next = f.elements.next;
  for (const opt of next.options) opt.disabled = queue.includes(Number(opt.value));
  if (next.selectedIndex === -1 || next.selectedOptions[0]?.disabled)
    next.selectedIndex = [...next.options].findIndex((x) => !x.disabled);
  f.querySelector('[data-action=wave-add]').disabled =
    next.selectedIndex === -1 || queue.length >= 16;
}
on('wave-add', (_, b) => {
  const f = b.form;
  const { queue } = drafts.get(f);
  const value = Number(f.elements.next.value);
  if (queue.includes(value) || queue.length >= 16) return;
  queue.push(value);
  draw(f);
});
for (const action of ['wave-up', 'wave-down', 'wave-remove']) {
  on(action, (id, b) => {
    const f = b.form;
    const { queue } = drafts.get(f);
    const from = Number(id),
      to = from + (action === 'wave-up' ? -1 : 1);
    if (action === 'wave-remove') queue.splice(from, 1);
    else if (to >= 0 && to < queue.length) [queue[from], queue[to]] = [queue[to], queue[from]];
    draw(f);
  });
}
onForm('wave-setup', async (data, f) => {
  const { queue, options } = drafts.get(f);
  if (!queue.length) throw new MessageError(phrase('batch.choose'));
  const targets = queue.map((i) => ({ node: options[i].node, id: options[i].id }));
  const request = { targets };
  if (data.when === 'later') {
    const time = Math.floor(Date.parse(data.at) / 1000);
    if (!Number.isFinite(time) || time <= Math.floor(Date.now() / 1000) + 60)
      throw new MessageError(phrase('batch.future'));
    request.start = time;
    request.end = time + Number(data.minutes) * 60;
  }
  const r = await panel('app-update-plan', request);
  if (!f.isConnected) return;
  const changes = r.steps.filter((s) => s.state === 'waiting').length;
  const warning = r.steps.some((s) => s.warning);
  dialog(
    phrase('batch.verified', { count: r.steps.length }),
    html`<div class="col">
      <small>${phrase('batch.window', { from: stamp(r.start), to: stamp(r.end) })}</small
      >${lines(r)}
      ${
        changes
          ? form(
              'wave-confirm',
              html`<p>${phrase('batch.restart')}</p>
                ${warning ? toggle('reviewed', phrase('batch.accept'), false) : ''}`,
              request.start ? phrase('batch.schedule') : phrase('batch.start'),
            )
          : empty(phrase('batch.none'))
      }
      <div>${button('close', phrase('batch.back'))}</div>
    </div>`,
  );
  if (changes) drafts.set($('[data-form=wave-confirm]'), { targets, r, warning });
});
onForm('wave-confirm', async (data, f) => {
  const { targets, r, warning } = drafts.get(f);
  if (warning && !data.reviewed) throw new MessageError(phrase('batch.compatibility'));
  await panel('app-update-start', {
    targets,
    id: r.id,
    created: r.created,
    start: r.start,
    end: r.end,
    confirm: true,
    reviewed: !!data.reviewed,
  });
  close();
  refresh();
  toast(phrase('batch.saved'));
});
for (const [action, title, copy] of [
  ['wave-stop', phrase('batch.pause'), phrase('batch.pause_help')],
  ['wave-cancel', phrase('batch.finish'), phrase('batch.finish_help')],
  ['wave-resume', phrase('batch.resume'), phrase('batch.resume_help')],
]) {
  on(action, (id, b) => {
    const generation = Number(b.closest('[data-generation]')?.dataset.generation);
    if (!Number.isSafeInteger(generation)) throw new MessageError(phrase('batch.stale'));
    return confirmAction(
      joinText(title, '?'),
      copy,
      title,
      async () => {
        await panel(action === 'wave-resume' ? 'app-update-resume' : 'app-update-stop', {
          id,
          generation,
          ...(action === 'wave-resume'
            ? {}
            : { intent: action === 'wave-stop' ? 'pause' : 'cancel' }),
          confirm: true,
        });
        refresh();
      },
      action === 'wave-cancel' ? 'danger' : 'primary',
    );
  });
}
on('wave-open', () => go('updates', 'apps'));
export async function batches(signal) {
  const { plan } = await panel('app-update-status', {}, signal);
  const editable = !plan || ['done', 'cancelled'].includes(plan.state);
  const servers = editable ? (await panel('app-update-options', {}, signal)).servers : [];
  let timer;
  return {
    view: html`<div class="col">
      ${heading(phrase('batch.title'), button('go', phrase('inbox.updates'), { id: 'updates' }))}
      ${result(plan)} ${editable ? editor(servers) : ''}
    </div>`,
    mount() {
      const f = $('[data-form=wave-setup]');
      if (f) {
        const options = servers.flatMap((s) =>
          s.items.map((item) => ({ node: s.node, id: item.id, label: s.name + ' · ' + item.id })),
        );
        drafts.set(f, { options, queue: [] });
        draw(f);
      }
      if (['waiting', 'running', 'stopping'].includes(plan?.state)) {
        timer = setInterval(() => {
          if (!$('#modal').open && !document.hidden) refresh();
        }, 4000);
      }
    },
    dispose() {
      clearInterval(timer);
    },
  };
}
