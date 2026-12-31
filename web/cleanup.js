import { dateTime } from './format.js';
import {
  phrase,
  setText,
  joinText,
  separateText,
  eventCaption,
  MessageError,
  errorText,
} from './language.js';
import { legacyCleanup } from './legacy.js';
import {
  $,
  html,
  paint,
  pendingContent,
  on,
  onChange,
  button,
  icon,
  primary,
  card,
  confirmAction,
  dialog,
  toast,
  empty,
  bytes,
} from './components.js';
import { state, call, mutate, refresh, go, requestId, panel } from './client.js';
import { accessIssue, accessNote } from './server-access.js';
import { diskPanel, refreshDisks } from './disks.js';
import {
  categories,
  days,
  timeOf,
  modes,
  editRules,
  ageOf,
  extra,
  candidateName,
  fileScope,
  summaryBytes,
} from './cleanup-rules.js';

let policy, report, supported, revision;
const moscow = {
  timeZone: 'Europe/Moscow',
  day: 'numeric',
  month: 'short',
  hour: '2-digit',
  minute: '2-digit',
};
const when = (ts) => (ts ? phrase('schedule.moscow_time', { time: dateTime(ts, moscow) }) : '—');
const statuses = {
  running: phrase('clean.running'),
  busy: phrase('clean.busy'),
  empty: phrase('clean.nothing'),
  done: phrase('release.done'),
  failed: phrase('state.failed'),
  cancelled: phrase('clean.cancelled'),
  skipped: phrase('operation.skipped'),
  unknown: phrase('clean.review'),
  partial: phrase('clean.interrupted'),
  incomplete: phrase('clean.partial_view'),
};

function details(row, label = false) {
  const localized = eventCaption(row);
  if (localized) return localized;
  if (!row.message) return '';
  return html`<small>${phrase('language.original')} · </small
    ><bdi dir="auto">${legacyCleanup(row.message, label)}</bdi>`;
}
function timing(info) {
  const p = info.policy;
  const last = info.schedule?.last;
  return html`<div class="col tight">
      <h3>${p.mode === 'off' ? phrase('clean.off') : modes[p.mode][0]}</h3>
      ${
        p.mode !== 'off'
          ? html`<div>
                ${days[p.weekday]} · ${phrase('schedule.moscow_time', { time: timeOf(p) })} ·
                Europe/Moscow
              </div>
              ${info.schedule?.next ? html`<small>${phrase('schedule.next', { time: when(info.schedule.next) })}</small>` : ''}`
          : ''
      }
      <small class="${p.mode === 'auto' ? 'gold' : ''}">${modes[p.mode][1]}</small>
    </div>
    ${
      last
        ? html`<div class="clean-last col tight" data-state="${last.state}">
            <small
              >${last.mode === 'report' ? phrase('clean.report') : phrase('grant.auto_cleanup')} ·
              ${when(last.at || last.slot)}</small
            >
            <b
              class="${['done', 'empty'].includes(last.state) ? 'good' : last.state === 'running' ? '' : 'gold'}"
              >${statuses[last.state] || phrase('clean.check_log_entry')}</b
            >
            <span class="break">${details(last)}</span>
          </div>`
        : p.mode !== 'off' && info.schedule
          ? html`<small>${phrase('clean.no_result')}</small>`
          : ''
    }`;
}
const historyList = (list) =>
  html`${list?.length ? list.map((j) => html`<div class="list-row"><span class="break">${details(j, true)}</span><small>${when(j.ts)}</small></div>`) : html`<small>${phrase('clean.empty')}</small>`}`;
function scope(p) {
  const files = [4, 5, 6, 0, 1, 2, 3]
    .filter((i) => ageOf(p, i))
    .map((i) => [categories[i][0], categories[i][1], ageOf(p, i)]);
  for (const f of p.server?.folders || [])
    files.push([
      f.path,
      {
        rotated: phrase('clean.rotation'),
        logs: phrase('clean.closed'),
        temporary: phrase('clean.temp_files'),
        cache: phrase('clean.cache'),
      }[f.kind],
      f.days,
    ]);
  return html`<div>
    ${
      files.length
        ? files.map(
            ([name, about, age]) =>
              html`<div class="cleanRow">
                <div class="grow break"><b>${name}</b><small>${about}</small></div>
                <b class="cleanAmount">${phrase('clean.day_count', { count: age })}</b>
              </div>`,
          )
        : html`<small>${phrase('clean.setup_hint')}</small>`
    }
    ${!p.server?.journal && !p.server?.rotated && supported ? html`<small class="clean-scope">${phrase('clean.no_system_logs')}</small>` : ''}
    <button
      type="button"
      class="protect"
      data-action="protection"
      data-help="${phrase('clean.protected_help')}"
    >
      ${icon('lock', 16)} ${phrase('clean.protected')}
    </button>
    <details class="disk-group">
      <summary>${phrase('clean.docker_help')}</summary>
      <small>${phrase('clean.docker_steps')}</small>
      ${button('clean-docker', phrase('clean.docker'), { symbol: 'layers' })}
    </details>
  </div>`;
}

export async function cleanup(signal) {
  const node = state.node;
  const [info, host, disks] = await Promise.all([
    call('cleanup-policy', {}, signal),
    call('overview', {}, signal),
    diskPanel(signal),
  ]);
  if (signal.aborted || node !== state.node) return;
  policy = info.policy;
  supported = !!info.server_sources;
  revision = info.revision;
  report = null;
  const config = button('cleanup-config', phrase('clean.configure'), { symbol: 'settings' });
  const view = html`<section class="card pad col spaceHead">
      <div class="spread wrap">
        <div>
          <div class="small">${phrase('clean.root_free')}</div>
          <div class="largeAmount">
            ${host.host.capacity ? bytes(host.free, 2) : phrase('state.no_data')}
          </div>
        </div>
        <div class="actions">
          ${disks && state.nodes.find((n) => n.id === node)?.control !== false ? button('clean-measure', phrase('clean.measure'), { symbol: 'disk' }) : ''}
          ${primary('preview-clean', phrase('clean.free'), 'list')}
          ${button('growth-limits', phrase('clean.limit'), { symbol: 'settings' })}${config}
        </div>
      </div>
      <div class="spaceBar">
        <i style="width:${Math.min(100, (host.disk * 100) / (host.host.capacity || 1))}%"></i>
      </div>
      <div class="spread wrap diskLegend">
        <span
          >${host.host.capacity ? phrase('clean.usage', { used: bytes(host.disk), total: bytes(host.host.capacity) }) : phrase('clean.check_connection')}</span
        >
        <span id="available-clean" role="status">${phrase('clean.preview_help')}</span>
      </div>
      ${accessNote(accessIssue('cleanup'))}
      ${
        host.filesystems
          ? html`<details>
              <summary>${phrase('clean.both')}</summary>
              ${[
                ['data', phrase('clean.data')],
                ['docker', phrase('clean.docker_data')],
              ].map(([key, title]) => {
                const fs = host.filesystems[key];
                return html`<div class="grant-row">
                  <b>${title}</b
                  ><span
                    >${fs ? phrase('clean.space', { path: fs.path, free: bytes(fs.free), total: bytes(fs.capacity) }) : phrase('state.no_data')}</span
                  >
                </div>`;
              })}
              <small>${phrase('clean.shared')}</small>
            </details>`
          : ''
      }
    </section>
    <small>${phrase('clean.measure_help')}</small>
    <div class="careGrid">
      ${card(phrase('clean.sources'), html`<div id="clean-scope">${scope(policy)}</div>`)}
      ${card(
        phrase('clean.schedule'),
        html`<div role="status" id="clean-schedule" class="col">${timing(info)}</div>
          <div class="actions">
            ${button('cleanup-config', phrase('clean.edit'), { symbol: 'settings' })}${button('retry', phrase('action.refresh'), { symbol: 'rotate' })}
          </div>
          ${
            disks
              ? html`<div id="measure-jobs"></div>
                  ${button('read-measure-jobs', phrase('clean.show_measurements'), { symbol: 'monitor' })}`
              : ''
          }
          <small id="clean-stale" class="gold" role="status"></small>`,
      )}
    </div>
    ${disks ? html`<div id="storage-report">${disks}</div>` : ''}
    ${card(phrase('clean.history'), html`<div id="clean-events">${historyList(info.events)}</div>`)}`;
  let polling,
    previous = JSON.stringify([info.schedule?.last, info.schedule?.next, info.events]);
  const check = async () => {
    if (document.hidden || polling || node !== state.node || signal.aborted) return;
    polling = true;
    try {
      const data = await call('cleanup-policy', {}, signal, node);
      if (node !== state.node || signal.aborted) return;
      if (data.revision !== revision || JSON.stringify(data.policy) !== JSON.stringify(policy)) {
        if ($('#modal').open) {
          setText($('#clean-stale'), phrase('clean.changed'));
          return;
        }
        refresh();
        return;
      }
      const signature = JSON.stringify([data.schedule?.last, data.schedule?.next, data.events]);
      if (signature !== previous) {
        paint('#clean-schedule', timing(data));
        paint('#clean-events', historyList(data.events));
        previous = signature;
      }
      $('#clean-stale').textContent = '';
      await refreshDisks(signal, node).catch(() => {});
    } catch {
      if (!signal.aborted && node === state.node) setText($('#clean-stale'), phrase('clean.stale'));
    } finally {
      polling = false;
    }
  };
  let timer;
  return {
    view,
    mount() {
      if (!info.schedule) return;
      timer = setInterval(check, 12000);
      document.addEventListener('visibilitychange', check);
    },
    dispose() {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', check);
    },
  };
}
on('clean-measure', () => {
  const btn = $('[data-action=disk-scan]');
  if (!btn) throw new MessageError(phrase('clean.no_measurement'));
  btn.scrollIntoView({ block: 'center' });
  btn.click();
});
on('growth-limits', () =>
  dialog(
    phrase('clean.limit'),
    html`<div class="col">
      <b>Docker</b><span>${phrase('clean.driver')}</span>
      ${button('clean-docker', phrase('clean.containers'), { symbol: 'layers' })}
      <b>${phrase('clean.journal')}</b><span>${phrase('clean.system_archives')}</span>
      <b>${phrase('clean.app_files')}</b><span>${phrase('clean.file_help')}</span>
      ${button('cleanup-config', phrase('clean.sources'), { symbol: 'settings' })}
    </div>`,
  ),
);
on('read-measure-jobs', async (_, b) => {
  const node = state.node;
  const { jobs } = await panel('jobs');
  if (!b.isConnected || node !== state.node) return;
  const selected = jobs.filter((j) => j.action === 'disks' && j.targets.includes(node));
  paint(
    '#measure-jobs',
    html`${
      selected.length
        ? selected.map((j) => {
            const time = (t) =>
              t
                ? dateTime(t, {
                    dateStyle: 'short',
                    timeStyle: 'medium',
                    timeZone: j.zone || 'Europe/Moscow',
                  })
                : '—';
            return html`<div class="col tight break">
              <b>${phrase('clean.measurement_only', { title: j.title })}</b
              ><span
                >${j.zone || 'Europe/Moscow'} ·
                ${j.paused ? phrase('docker.paused') : phrase('schedule.next', { time: time(j.next?.[0]) })}</span
              >
              <small
                >${phrase('clean.last', { time: time(j.last?.at) })} ·
                ${statuses[j.last?.state] || phrase('clean.missing')}
                ${j.last?.message || ''}</small
              >
              ${j.last?.targets?.filter((t) => t.node === node).map((t) => html`<small>${t.message}</small>`)}
              ${j.skipped ? html`<small>${phrase('clean.skipped_runs', { count: j.skipped })}</small>` : ''}
            </div>`;
          })
        : empty(phrase('clean.no_jobs'))
    }`,
  );
});
on('clean-docker', () => go('services', 'docker'));
on('cleanup-config', () => editRules(policy, supported, revision));
on('preview-clean', (_, b) => showPreview(b));
on('next-clean', (_, b) => {
  if (!report?.next_cursor || report.node !== state.node)
    throw new MessageError(phrase('clean.reload'));
  return showPreview(b, report.next_cursor);
});
async function showPreview(buttonEl, cursor) {
  const node = state.node;
  const before = $('#modal').firstElementChild;
  let preview;
  buttonEl.disabled = true;
  const restore = pendingContent(buttonEl, phrase('clean.reading'));
  setText($('#available-clean'), phrase('clean.scanning'));
  try {
    preview = await call('cleanup-preview', cursor ? { cursor } : {}, undefined, node);
  } catch (error) {
    if (!buttonEl.isConnected || node !== state.node) return;
    setText($('#available-clean'), joinText(phrase('clean.failed'), ' ', errorText(error)));
    throw error;
  } finally {
    if (buttonEl.isConnected) {
      restore();
      buttonEl.disabled = false;
    }
  }
  if (
    !buttonEl.isConnected ||
    node !== state.node ||
    ($('#modal').open && $('#modal').firstElementChild !== before)
  )
    return;
  // A legacy agent may include non-selected categories in its list.
  // Never offer to delete a different number of objects than shown.
  const items = preview.items.filter((i) =>
    i.kind === 7 ? policy.server?.folders?.length : !!ageOf(policy, i.kind),
  );
  if (
    items.length !== preview.count ||
    items.reduce((sum, row) => sum + row.bytes, 0) !== preview.bytes
  ) {
    throw new MessageError(phrase('clean.outdated'));
  }
  report = { ...preview, items, node, cursor, selection: 0 };
  setText(
    $('#available-clean'),
    items.length
      ? summaryBytes(report.bytes, report.journal)
      : report.incomplete || cursor
        ? phrase('clean.none_here')
        : phrase('clean.no_files'),
  );
  const denied = accessIssue('cleanup');
  const selectItems = !denied && report.selectable && policy.mode !== 'report' && items.length > 0;
  dialog(
    phrase('clean.preview'),
    html`<div class="col" data-clean-preview>
      ${
        report.protected?.length
          ? html`<details>
              <summary>${phrase('clean.transfer')}</summary>
              <p>${phrase('clean.transfer_help')}</p>
              ${report.protected.map((file) => html`<code class="break">${file}</code>`)}
            </details>`
          : ''
      }
      <div class="spread wrap" aria-live="polite">
        <b id="clean-count">${phrase('clean.actions', { count: items.length })}</b
        ><span id="clean-sum">${summaryBytes(report.bytes, report.journal)}</span>
      </div>
      ${report.protected_work ? html`<small>${phrase('clean.excluded', { count: report.protected_work })}</small>` : ''}
      ${extra(report)}
      ${report.incomplete || cursor ? html`<p class="gold">${phrase('clean.partial_list')}</p>` : ''}
      ${report.remaining ? html`<small>${phrase('clean.remaining', { count: report.remaining })}</small>` : ''}
      ${items.length && policy.mode === 'report' ? html`<small>${phrase('clean.no_delete')}</small>` : ''}
      ${items.length && policy.mode !== 'report' ? accessNote(denied, { open: true }) : ''}
      ${selectItems ? html`<label class="cleanFile"><input type="checkbox" data-change="clean-all" checked />${phrase('clean.select_all')}</label>` : ''}
      ${
        items.length
          ? html`<div class="disk-points">
              ${items.map(
                (i) =>
                  html`<label class="cleanFile">
                    ${selectItems ? html`<input type="checkbox" data-change="clean-one" value="${i.id}" checked />` : ''}
                    <span class="grow break"
                      >${candidateName(i)}<small
                        >${categories[i.kind][0]}${i.kind === 4 ? joinText(' ', phrase('clean.all_services')) : joinText(' · ', phrase('clean.day_count', { count: i.age }))}</small
                      ></span
                    ><span>${fileScope(i)}</span>
                  </label>`,
              )}
            </div>`
          : report.incomplete || cursor
            ? html`<small>${phrase('clean.empty_part')}</small>`
            : empty(
                phrase('clean.no_candidates'),
                button('cleanup-config', phrase('clean.configure'), { symbol: 'settings' }),
              )
      }
      <div class="actions end">
        ${report.next_cursor ? button('next-clean', phrase('clean.next')) : ''}
        ${button('close', phrase('action.close'))}${items.length && !denied && policy.mode !== 'report' ? button('remove-files', phrase('clean.review_delete'), { kind: 'danger' }) : ''}
      </div>
    </div>`,
  );
}
const boxes = () => Array.from(document.querySelectorAll('#modal [data-change=clean-one]'));
function recalculate() {
  report.selection++;
  const list = boxes();
  const checked = list.filter((el) => el.checked);
  const size = report.items.reduce((sum, row, i) => sum + (list[i]?.checked ? row.bytes : 0), 0);
  const all = $('#modal [data-change=clean-all]');
  all.checked = checked.length === list.length;
  all.indeterminate = checked.length > 0 && !all.checked;
  setText(
    $('#clean-count'),
    phrase('clean.selected', { count: checked.length, total: list.length }),
  );
  setText(
    $('#clean-sum'),
    summaryBytes(
      size,
      report.items.some((row, i) => row.kind === 4 && list[i]?.checked),
    ),
  );
  $('#modal [data-action=remove-files]').disabled = !checked.length;
}
onChange('clean-all', (_, el) => {
  for (const box of boxes()) box.checked = el.checked;
  recalculate();
});
onChange('clean-one', recalculate);
on('remove-files', async (_, b) => {
  const snapshot = report;
  const selection = snapshot.selection;
  if (state.node !== snapshot.node) throw new MessageError(phrase('clean.wrong_server'));
  const ids = boxes()
    .filter((el) => el.checked)
    .map((el) => el.value);
  if (snapshot.selectable && !ids.length) throw new MessageError(phrase('clean.choose'));
  const subset = snapshot.selectable && ids.length !== snapshot.items.length;
  const pick = {
    ...(subset ? { only: ids } : {}),
    ...(snapshot.cursor ? { cursor: snapshot.cursor } : {}),
  };
  const chosen = subset ? await call('cleanup-preview', pick, undefined, snapshot.node) : snapshot;
  if (state.node !== snapshot.node) throw new MessageError(phrase('clean.wrong_server'));
  if (!b.isConnected || !$('#modal').open || snapshot !== report) return;
  if (selection !== snapshot.selection) throw new MessageError(phrase('clean.different'));
  if (
    subset &&
    (chosen.snapshot !== snapshot.confirmed ||
      chosen.count !== ids.length ||
      chosen.items.length !== ids.length ||
      chosen.items.some((i, index) => i.id !== ids[index]))
  ) {
    throw new MessageError(phrase('clean.list_changed'));
  }
  const node = state.nodes.find((n) => n.id === snapshot.node);
  const description = html`${phrase('clean.decision', {
    server: node?.name || node?.snapshot?.host?.name || snapshot.node,
    scope: subset
      ? phrase('clean.selected_only')
      : snapshot.incomplete || snapshot.cursor
        ? phrase('clean.page')
        : phrase('clean.all_matching'),
    count: chosen.count,
    size: summaryBytes(chosen.bytes, chosen.journal),
  })}
  ${snapshot.incomplete || snapshot.cursor ? phrase('clean.this_part') : ''}
  ${chosen.journal ? phrase('clean.system_warning') : ''} ${phrase('clean.irreversible')}`;
  const attempt = requestId();
  confirmAction(phrase('clean.confirm'), description, phrase('clean.delete'), async () => {
    if (state.node !== snapshot.node) throw new MessageError(phrase('clean.wrong_server'));
    if (snapshot !== report || snapshot.selection !== selection)
      throw new MessageError(phrase('clean.selection_changed'));
    if (!files.isConnected || !$('#modal').open) return;
    let result;
    try {
      result = await mutate(
        'cleanup-run',
        { confirmed: chosen.confirmed, ...pick },
        snapshot.node,
        { requestId: attempt },
      );
      if (result?.state === 'unknown') throw new MessageError(phrase('clean.unconfirmed'));
    } catch (error) {
      if (
        !files.isConnected ||
        !$('#modal').open ||
        snapshot !== report ||
        state.node !== snapshot.node
      )
        return;
      const uncertain = error.unknownOutcome || !error.apiError || error.status >= 500;
      dialog(
        uncertain ? phrase('clean.verify') : phrase('clean.unfinished'),
        html`<div class="col" role="alert">
          <p>${uncertain ? phrase('clean.unknown') : errorText(error)}</p>
          <p>${phrase('clean.check_next')}</p>
          <div class="actions end">${button('cleanup-verify', phrase('services.refresh'))}</div>
        </div>`,
      );
      return;
    }
    if (
      state.node !== snapshot.node ||
      snapshot !== report ||
      !files.isConnected ||
      !$('#modal').open
    )
      return;
    toast(
      separateText(
        [
          phrase('clean.done', { count: result.count }),
          result.free_change == null
            ? phrase('clean.unknown_change')
            : phrase('clean.free_change', {
                delta: joinText(
                  result.free_change < 0 ? '−' : '+',
                  bytes(Math.abs(result.free_change)),
                ),
              }),
          result.server?.skipped
            ? phrase('clean.skipped_count', { count: result.server.skipped })
            : '',
          result.journal_done ? phrase('clean.journal_done') : '',
          result.journal_done && result.journal_freed != null
            ? phrase('clean.freed', { size: bytes(result.journal_freed) })
            : '',
        ].filter(Boolean),
      ),
    );
    refresh();
  });
  const files = document.createElement('details');
  files.open = chosen.items.length <= 6;
  paint(
    files,
    html`<summary>${phrase('clean.chosen', { count: chosen.items.length })}</summary>
      <ul class="break clean-confirm">
        ${chosen.items.map((row) => html`<li>${candidateName(row)} · ${fileScope(row)}</li>`)}
      </ul>`,
  );
  $('#modal [data-action=confirm]').closest('.actions').before(files);
});
on('cleanup-verify', () => {
  close();
  refresh();
});
