import {
  phrase,
  setText,
  joinText,
  MessageError,
  errorText,
  displayFields,
  eventCaption,
} from './language.js';
import {
  $,
  html,
  paint,
  pendingContent,
  button,
  card,
  stamp,
  bytes,
  number,
  facts,
  dialog,
  confirmAction,
  on,
  toast,
  empty,
} from './components.js';
import { state, call, mutate, refresh } from './client.js';
import { confirmedMutation, review, writeWarning } from './packages.js';

const missing = phrase('state.no_data');
const fmt = (n) => (n == null ? missing : bytes(n));
const delta = (n) => (n == null ? missing : joinText(n > 0 ? '+' : '', bytes(n)));
const latest = new Map();
import { accessIssue, accessNote } from './server-access.js';
const observed = () => state.nodes.find((n) => n.id === state.node)?.control === false;
const groups = [
  ['mount', phrase('disk.partitions')],
  ['volume', phrase('disk.volumes')],
  ['project', phrase('clean.app_files')],
  ['logs', phrase('disk.logs')],
];
const forecast = (item) => {
  const days = item.trend?.days_left;
  if (days == null) return '';
  if (!days) return phrase('disk.full');
  return phrase('disk.days_left', { count: days });
};
function details(row) {
  const lines = [];
  if (row.kind === 'mount') {
    lines.push([row.source, row.filesystem].filter(Boolean).join(' · '));
    lines.push(phrase('disk.free', { free: fmt(row.free), total: fmt(row.size) }));
    lines.push(
      row.inodes_free == null
        ? phrase('disk.inode_unknown', { unknown: missing })
        : phrase('disk.inodes', {
            available: number(row.inodes_free, 0),
            total: number(row.inodes, 0),
          }),
    );
  } else if (row.kind === 'volume') {
    lines.push(
      row.project ? phrase('map.instance_name', { name: row.project }) : phrase('disk.unverified'),
    );
  }
  if (row.change != null && row.previous)
    lines.push(phrase('disk.since', { delta: delta(row.change), time: stamp(row.previous.at) }));
  if (row.used == null && row.previous)
    lines.push(
      phrase('disk.previous', { size: fmt(row.previous.bytes), time: stamp(row.previous.at) }),
    );
  if (row.warning) lines.push(row.warning);
  return lines.filter(Boolean);
}
function rowView(row) {
  const title = forecast(row);
  return html`<div class="list-row disk-area">
    <div class="grow break">
      <b>${row.name}</b>
      ${details(row).map((value) => html`<small>${value}</small>`)}
      ${title ? html`<strong class="gold">${title}</strong>` : ''}
    </div>
    <div class="disk-amount">
      ${fmt(row.used)}${row.used == null ? '' : html`<small>${phrase('disk.used')}</small>`}
    </div>
    <div class="actions">
      ${row.project ? button('project', phrase('map.instance'), { id: row.project, title: phrase('disk.open', { project: row.project }) }) : ''}
      ${row.used != null || row.previous ? button('disk-details', phrase('disk.history'), { id: row.key, title: phrase('disk.history_name', { name: row.name }) }) : ''}
    </div>
  </div>`;
}

export async function diskPanel(signal) {
  if (!state.accessVersion || state.accessVersion < 6) return '';
  const node = state.node;
  let report;
  try {
    report = await call('disk-overview', {}, signal, node);
  } catch (e) {
    if (signal.aborted) throw e;
    return card(phrase('disk.usage'), html`<p>${phrase('disk.unavailable')}</p>`);
  }
  if (node !== state.node || signal.aborted) return '';
  return diskReport(report);
}

// Reading an existing measurement never starts a scan. Keep expanded groups
// and leave a newer dialog or focused control intact until the next poll.
export async function refreshDisks(signal, node) {
  const panel = $('[data-disk-panel]');
  if (!panel || $('#modal').open || panel.contains(document.activeElement)) return;
  const report = await call('disk-overview', {}, signal, node);
  if (
    !report?.checked ||
    String(report.checked) === panel.dataset.checked ||
    signal.aborted ||
    node !== state.node ||
    !panel.isConnected ||
    $('#modal').open ||
    panel.contains(document.activeElement) ||
    panel.querySelector('[data-pending]')
  )
    return;
  const groups = new Map(
    [...panel.querySelectorAll('details')].map((d) => [d.dataset.group, d.open]),
  );
  const box = panel.closest('#storage-report');
  if (!box) return;
  paint(box, diskReport(report));
  for (const el of box.querySelectorAll('details'))
    if (groups.has(el.dataset.group)) el.open = groups.get(el.dataset.group);
}
function diskReport(report) {
  latest.clear();
  const scanned = (report.items || []).map((row) => displayFields(row, 'name', 'warning'));
  for (const row of scanned) latest.set(row.key, row);
  const measured = !!report.checked;
  const key =
    state.id.startsWith('docker:') && /^[a-f0-9]{64}~[a-f0-9]{64}$/.test(state.tab)
      ? state.tab.split('~')[1]
      : '';
  const volume = key ? latest.get(key) : null;
  const gain = scanned
    .filter((i) => i.kind !== 'mount' && i.change > 0)
    .sort((a, b) => b.change - a.change)[0];
  const visible = groups.map(([id, label]) => {
    const rows = scanned.filter((i) => i.kind === id);
    if (!rows.length) return '';
    if (id !== 'mount')
      rows.sort((a, b) => (b.change ?? 0) - (a.change ?? 0) || (b.used ?? 0) - (a.used ?? 0));
    return html`<details class="disk-group" data-group="${id}" ${id === 'mount' ? 'open' : ''}>
      <summary>${label} · ${number(rows.length, 0)}</summary>
      ${id === 'logs' ? html`<small>${phrase('disk.journal_help')}</small>` : ''}
      ${id === 'project' ? html`<small>${phrase('disk.release_help')}</small>` : ''}
      ${rows.map(rowView)}
    </details>`;
  });
  return card(
    phrase('disk.usage'),
    html`<div class="col" data-disk-panel data-checked="${report.checked || 0}">
      ${
        key
          ? html`<div class="col">
              <div class="spread wrap">
                <b>${phrase('disk.container', { id: state.id })}</b
                >${button('docker-return', phrase('disk.back'))}
              </div>
              ${volume ? rowView(volume) : html`<small>${phrase('disk.missing')}</small>`}
            </div>`
          : ''
      }
      ${
        measured
          ? html` <small
                >${phrase('disk.measured', { time: stamp(report.checked) })}${report.total ? joinText(' · ', phrase('disk.pass', { count: report.visited, total: report.total })) : ''}</small
              >
              ${
                gain
                  ? html`<div class="spread wrap">
                      <div class="grow break">
                        <b>${phrase('disk.growth', { delta: delta(gain.change) })}</b>
                        <p>
                          ${gain.project || gain.name}${gain.kind === 'volume' ? joinText(' · ', phrase('disk.volume', { volume: gain.name })) : ''}
                          · ${phrase('disk.from', { time: stamp(gain.previous.at) })}
                        </p>
                      </div>
                      ${button('disk-details', phrase('action.details_more'), { id: gain.key })}
                    </div>`
                  : ''
              }
              ${report.warnings.map((x, i) => html`<p class="gold">${eventCaption({ presentation: report.warning_labels?.[i] }) || x}</p>`)}
              ${visible}`
          : html`<p>${phrase('disk.first')}</p>`
      }
      <small>${observed() ? phrase('disk.observer') : phrase('disk.limits')}</small>
      ${
        observed()
          ? ''
          : html`<div class="actions">
                ${button('disk-scan', measured ? phrase('disk.refresh') : phrase('clean.measure'), { symbol: 'rotate' })}
                ${button('job-open', phrase('disk.schedule'), { id: 'disks' })}
              </div>
              <details class="disk-group">
                <summary>${phrase('disk.advanced')}</summary>
                <p>${phrase('disk.smart_help')}</p>
                ${button('disk-devices', phrase('disk.smart'), { symbol: 'disk' })}
              </details>`
      }
    </div>`,
  );
}

async function measure(action, b) {
  const node = state.node;
  b.disabled = true;
  const restore = pendingContent(
    b,
    action === 'disk-scan' ? phrase('disk.measuring') : phrase('disk.checking'),
  );
  try {
    const result = await mutate(action, {}, node);
    if (node === state.node && b.isConnected) return result;
  } finally {
    if (b.isConnected) {
      b.disabled = false;
      restore();
    }
  }
}
on('disk-scan', async (_, b) => {
  if (await measure('disk-scan', b)) {
    refresh();
    toast(phrase('disk.saved'));
  }
});
on('disk-details', async (key, b) => {
  const node = state.node;
  const item = latest.get(key);
  if (!item) return;
  const history = await call('disk-history', { key });
  if (node !== state.node || !b.isConnected) return;
  const points = history.points.slice().reverse();
  const rows = [
    [phrase('disk.size'), fmt(item.used)],
    [phrase('disk.since_previous'), delta(item.change)],
  ];
  if (item.project) rows.unshift([phrase('common.instance'), item.project]);
  if (item.trend)
    rows.push(
      [phrase('disk.change'), delta(item.trend.per_day)],
      [phrase('disk.span'), phrase('clean.day_count', { count: item.trend.span_days })],
    );
  if (item.kind === 'mount')
    rows.push([phrase('disk.forecast'), forecast(item) || phrase('disk.no_trend')]);
  dialog(
    phrase('disk.history_name', { name: item.name }),
    html`<div class="col">
      ${facts(rows)}
      <small>${phrase('disk.history_help')}</small>
      <div class="disk-points">
        ${points.map((p) => html`<div class="list-row"><span class="grow">${stamp(p.at)}</span><b>${fmt(p.bytes)}</b></div>`)}
      </div>
      <small>${phrase('disk.protected')}</small>
      <div class="actions end">
        ${button('close', phrase('action.close'))}${observed() ? '' : button('preview-clean', phrase('clean.preview'), { symbol: 'list' })}
      </div>
    </div>`,
  );
});
on('disk-devices', async (_, b) => {
  const report = await measure('disk-devices', b);
  if (report) devicesReport(report);
});
function devicesReport(report, note = '') {
  dialog(
    phrase('disk.drives'),
    html`<div class="col">
      <h3>${phrase('disk.health')}</h3>
      ${note ? html`<p role="status">${note}</p>` : ''}
      ${!report.detected ? html`<p>${phrase('disk.no_drives')}</p>` : ''}
      ${
        !report.supported
          ? html`<p>${phrase('disk.need_tool')}</p>
              ${observed() ? '' : report.smart_install === true ? button('smart-install', phrase('disk.install'), { kind: 'primary' }) : html`<small>${report.smart_install === false ? phrase('disk.package_manager') : phrase('disk.upgrade')}</small>`}`
          : !report.detected
            ? ''
            : !report.devices.length
              ? empty(phrase('disk.physical'))
              : report.devices.map(
                  (d) =>
                    html`<article class="grant-row">
                      <b>${d.name}</b>
                      ${facts([
                        [
                          'SMART',
                          d.smart?.passed == null
                            ? missing
                            : d.smart.passed
                              ? phrase('disk.success')
                              : phrase('disk.failure'),
                        ],
                        [
                          phrase('disk.temperature'),
                          d.smart?.celsius == null
                            ? missing
                            : joinText(number(d.smart.celsius, 1), ' °C'),
                        ],
                        [
                          phrase('disk.uptime'),
                          d.smart?.hours == null
                            ? missing
                            : phrase('disk.hours', { count: d.smart.hours }),
                        ],
                      ])}
                    </article>`,
                )
      }
      ${
        report.supported && report.devices.some((d) => d.smart?.passed == null)
          ? html`<small>${phrase('disk.sleeping')}</small>`
          : ''
      }
      <details ${report.prepared.length ? 'open' : ''}>
        <summary>${phrase('disk.mount_readonly')}</summary>
        ${report.prepared.length ? accessNote(accessIssue('mount'), { refresh: false }) : ''}
        ${report.prepared.map(
          (row) =>
            html`<article class="grant-row">
              <b>${row.target}</b><small class="break">${row.fs} · UUID ${row.uuid}</small>
              ${button('disk-review', phrase('disk.check_mount'), { id: row.target })}
            </article>`,
        )}
        ${report.prepared.length ? '' : empty(report.table ? phrase('disk.no_points') : phrase('disk.fstab_error'))}
        <small>${phrase('disk.fstab')}</small>
      </details>
    </div>`,
  );
}

on('smart-install', () => {
  const node = state.node;
  const anchor = $('[data-action=disk-devices]');
  const valid = () => node === state.node && anchor?.isConnected && !observed();
  if (!valid()) throw new MessageError(phrase('disk.recheck'));
  return review(
    'install',
    { component: 'smartmontools' },
    {
      node,
      valid,
      back: () => {
        if (valid()) anchor.click();
      },
      async apply(op, payload, current) {
        dialog(
          phrase('disk.diagnostics'),
          html`<p id="smart-progress" role="status">${phrase('disk.installing')}</p>`,
        );
        const progress = $('#smart-progress');
        const status = (message, error = false) => {
          if (!current()) return;
          if (!progress.closest('#modal[open]')) return toast(message);
          progress.setAttribute('role', error ? 'alert' : 'status');
          setText(progress, message);
        };
        let installed;
        try {
          installed = await confirmedMutation(node, op, payload);
          if (!installed) return status(phrase('disk.requested'));
          if (!current()) return;
          status(writeWarning(installed, phrase('disk.installed')));
          const report = await mutate('disk-devices', {}, node);
          if (!current()) return;
          const message = report.supported ? phrase('disk.done') : phrase('disk.missing_binary');
          const note = writeWarning(installed, message);
          if (progress.closest('#modal[open]')) devicesReport(report, note);
          else toast(note);
        } catch (error) {
          status(
            writeWarning(
              installed,
              joinText(
                installed ? joinText(phrase('disk.retry_failed'), ' ') : '',
                errorText(error),
              ),
            ),
            true,
          );
        }
      },
    },
  );
});
on('disk-review', async (target, b) => {
  const node = state.node;
  const plan = await mutate('disk-mount-plan', { target }, node);
  if (!b.isConnected || node !== state.node) return;
  const issue = accessIssue('mount');
  if (issue) {
    dialog(
      phrase('disk.mount'),
      html`<p class="break">${phrase('disk.partition')} ${plan.fs} · ${plan.uuid} · ${target}</p>
        ${accessNote(issue, { open: true })}`,
    );
    return;
  }
  confirmAction(
    phrase('disk.mount_title'),
    phrase('disk.mount_effect', { fs: plan.fs, uuid: plan.uuid, target }),
    phrase('disk.mount_action'),
    async () => {
      if (node !== state.node) throw new MessageError(phrase('disk.moved'));
      await mutate('disk-mount', { target, plan: plan.plan, confirm: true }, node);
      toast(phrase('disk.mounted'));
      refresh();
    },
    'primary',
  );
});
