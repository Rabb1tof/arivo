import { listText, number } from './format.js';
import { phrase, joinText, MessageError } from './language.js';
import { html, button, card, stamp, facts, on, toast, bytes } from './components.js';
import { state, go } from './client.js';
import { composeEntry } from './compose-link.js';
import {
  composeGroups,
  portText,
  portScope,
  mountConsumers,
  exitReason,
  accessMode,
} from './docker-state.js';

export function groupedList(inventory, visible, render, expanded, search, canLog) {
  const { groups, single } = composeGroups(state.node, inventory.items);
  const seen = new Set(visible.map((s) => s.id));
  const rendered = groups.map((g) => {
    const matched = g.items.filter((s) => seen.has(s.id));
    if (!matched.length) return '';
    const warnings = g.incomplete || inventory.limited || !inventory.sources?.docker?.complete;
    const instance = g.instances.size === 1 ? [...g.instances][0] : '';
    return html`<details
      class="dockerGroup"
      data-compose="${g.key}"
      ${search || expanded.has(g.key) ? 'open' : ''}
    >
      <summary class="break">
        <b>${g.name}</b> ·
        ${instance ? phrase('docker.instance') : g.instances.size ? phrase('docker.mixed') : phrase('navigation.external_compose')}
        <small
          >${phrase('docker.totals', { total: g.total, containers: g.items.length, running: g.running })}
          ${search ? joinText(' · ', phrase('docker.matches', { count: matched.length })) : ''}</small
        >
        <span class="${g.affected ? 'warn' : 'muted'}"
          >${phrase('docker.review_count', { count: g.affected, total: g.total })}</span
        >
        ${warnings ? html`<small>${phrase('docker.incomplete')}</small>` : ''}
      </summary>
      <div class="col pad">
        ${composeEntry(g, inventory)}
        ${g.items.every(canLog) && inventory.log_history ? button('group-logs', phrase('docker.project_logs'), { id: matched[0].id, symbol: 'list' }) : ''}
        ${g.origins.size > 1 ? html`<small class="warn">${phrase('docker.conflicting_origins')}</small>` : ''}
        ${instance && !inventory.limited ? button('project', phrase('docker.open_instance'), { id: instance, symbol: 'projects' }) : ''}
        ${[...g.roles.values()].map((r) => {
          const subset = r.items.filter((s) => seen.has(s.id));
          const label = r.name || phrase('docker.no_role');
          return html`<section class="dockerRole">
            <div class="spread wrap">
              <b class="break"
                >${label}${r.oneoff ? joinText(' ', phrase('docker.one_off')) : ''} ·
                ${number(r.items.length, 0)}</b
              >
              ${r.items.every(canLog) && r.name ? button('role-logs', phrase('docker.service_logs'), { id: r.items[0].id, title: joinText(phrase('docker.service_logs'), ' ', label), disabled: !!inventory.unreachable }) : ''}
            </div>
            ${
              r.issues.length
                ? html`<small class="warn"
                      >${phrase('docker.review_count', { count: r.issues.length, total: r.items.length })}</small
                    >
                    ${r.issues.map(
                      ({ s, causes }) =>
                        html`<div class="spread wrap break">
                          ${s.name} · ${listText(causes)}
                          ${canLog(s) ? button('row-logs', phrase('docker.to_log'), { id: s.id, disabled: !!inventory.unreachable }) : ''}
                        </div>`,
                    )}`
                : ''
            }
            ${subset.length ? subset.map(render) : html`<small>${phrase('docker.no_replicas')}</small>`}
          </section>`;
        })}
      </div>
    </details>`;
  });
  return html`${rendered}${single.filter((s) => seen.has(s.id)).map(render)}`;
}

export function portLinks(s, canInspect) {
  const ports = s.docker?.ports;
  if (!ports) return phrase('state.no_data');
  return ports.length
    ? html`<div class="col tight">
        ${ports.map(
          (p, index) =>
            html`<div class="break">
              <code>${portText(p)}</code>
              <small> · ${portScope(p)}</small>
              <div class="actions">
                ${button('copy-port', phrase('action.copy'), { id: portText(p) })}
                ${p.host && canInspect && !s.stale && ['tcp', 'udp'].includes(p.protocol) ? button('docker-port', phrase('docker.port'), { id: index }) : ''}
              </div>
            </div>`,
        )}
      </div>`
    : phrase('docker.no_bindings');
}

on('copy-port', async (text) => {
  if (!navigator.clipboard) throw new MessageError(phrase('docker.manual_copy'));
  await navigator.clipboard.writeText(text);
  toast(phrase('docker.copied'));
});

export function completionBlock(s, canView, canEvents) {
  const d = s.docker;
  if (!d) return '';
  const end = d.completion;
  const at = Math.floor(Date.parse(end?.at) / 1000);
  const start = Math.floor(Date.parse(d.started) / 1000);
  return html`<div class="col tight">
    ${
      Number.isFinite(at) && s.state !== 'created'
        ? html`<b
              >${phrase('docker.exit', { time: stamp(at), code: end.code == null ? phrase('docker.unknown_code') : String(end.code) })}</b
            >
            <span>${exitReason(s)}</span>
            ${start > at ? html`<small>${phrase('schedule.next', { time: stamp(start) })}</small>` : ''}
            <div class="actions">
              ${canView && d.driver !== 'none' ? button('exit-logs', phrase('docker.nearby_logs'), { id: at }) : html`<small>${phrase('docker.no_log')}</small>`}
              ${canEvents ? button('exit-events', phrase('docker.nearby_events'), { id: at }) : ''}
              ${end.oom && s.monitor ? button('exit-memory', phrase('docker.memory_exit'), { id: at }) : ''}
            </div>
            <small>${phrase('docker.history_hint')}</small>`
        : s.state === 'created'
          ? html`<small>${phrase('docker.not_started')}</small>`
          : ''
    }
    ${d.restarts != null ? html`<small>${phrase('docker.restarts', { count: d.restarts })}</small>` : ''}
  </div>`;
}
on('exit-events', (at) => go('events', state.id, at));

export function storageBlock(s, inventory, canInspect, disks) {
  if (!s.docker) return '';
  const mounts = s.docker.mounts;
  const covered = new Set();
  const measured = new Map(
    disks?.items?.filter((d) => d.kind === 'volume' && d.used != null).map((d) => [d.key, d.used]),
  );
  const keys = new Set(mounts?.map((m) => m.key).filter((key) => measured.has(key)));
  const size = [...keys].reduce((sum, key) => sum + measured.get(key), 0);
  return card(
    phrase('docker.data'),
    html`<div class="col">
      ${
        keys.size
          ? html`<small
              >${phrase('docker.measured', { time: stamp(disks.checked), count: keys.size, size: bytes(size) })}</small
            >`
          : ''
      }
      ${
        Array.isArray(mounts)
          ? mounts.length
            ? mounts.map((m) => {
                const users = mountConsumers(inventory.items, s, m);
                const unique = m.key && !covered.has(m.key);
                if (m.key) covered.add(m.key);
                return html`<details class="dockerMount">
                  <summary class="break">
                    ${{ volume: phrase('docker.volume'), bind: phrase('docker.bind'), tmpfs: phrase('docker.memory') }[m.kind] || phrase('docker.other_mount')}
                    · ${m.destination} ·
                    ${m.write == null ? phrase('docker.unknown_mode') : m.write ? phrase('docker.writable') : phrase('docker.read_only')}
                  </summary>
                  ${facts([
                    [
                      phrase('traffic.source'),
                      m.source ||
                        (m.kind === 'tmpfs'
                          ? phrase('docker.temporary')
                          : phrase('docker.inaccessible')),
                    ],
                    [phrase('docker.inside'), m.destination],
                    ...(unique && measured.has(m.key)
                      ? [[phrase('docker.used'), bytes(measured.get(m.key))]]
                      : []),
                    [
                      phrase('docker.consumers'),
                      users.length
                        ? listText(
                            users.map((u) =>
                              u.state === 'exited'
                                ? joinText(u.name, ' ', phrase('docker.stopped_suffix'))
                                : u.name,
                            ),
                          )
                        : phrase('state.no_data'),
                    ],
                  ])}
                  ${m.kind === 'volume' && unique && canInspect && !s.stale ? button('docker-volume', phrase('docker.size'), { id: m.key, symbol: 'disk' }) : ''}
                </details>`;
              })
            : html`<small>${phrase('docker.no_mounts')}</small>`
          : html`<small>${phrase('docker.no_mount_data')}</small>`
      }
      ${inventory.limited || s.stale ? html`<small class="warn">${phrase('docker.partial_consumers')}</small>` : ''}
      <small>${phrase('docker.data_warning')}</small>
    </div>`,
  );
}

export const modeLabels = {
  view: phrase('docker.view'),
  restart: phrase('docker.restart_only'),
  manage: phrase('docker.manage'),
};
export function accessBlock(s, inventory, issue, rights, install) {
  if (s.managed_by) return html`<small>${phrase('docker.via_instance')}</small>`;
  const mode = accessMode(s);
  const blocked =
    s.stale || !inventory.docker_guard || !inventory.control || issue || s.manageable === false;
  const full = !blocked && mode === 'manage' && rights('service-control');
  const restart = !blocked && mode !== 'view' && (full || rights('service-restart'));
  const reason = s.stale
    ? phrase('docker.stale')
    : !inventory.docker_guard
      ? phrase('docker.upgrade')
      : issue
        ? joinText(issue.title, ' · ', issue.server)
        : !inventory.control
          ? phrase('docker.no_executor')
          : s.manageable === false
            ? phrase('docker.protected')
            : full
              ? phrase('docker.available')
              : restart
                ? phrase('docker.cannot_stop')
                : phrase('docker.need_both');
  return html`<details>
    <summary>
      ${phrase('docker.your_access', { mode: modeLabels[full ? 'manage' : restart ? 'restart' : 'view'] })}
    </summary>
    <p>
      ${reason}.
      ${issue ? html`${issue.step} ${issue.command ? html`<code class="break">${issue.command}</code>` : ''}` : ''}
      ${full && !install ? phrase('docker.no_install') : ''}
    </p>
    <small>${phrase('docker.id_access', { mode: modeLabels[mode] })}</small>
  </details>`;
}
