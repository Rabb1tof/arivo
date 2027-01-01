import { phrase, MessageError, joinText } from './language.js';
import { reviewText } from './launch-text.js';
import { listText } from './format.js';
import { html, button, on, dialog, stamp } from './components.js';
import { state, call, go } from './client.js';
import { nodeName } from './targets.js';

const hash = (id) => typeof id === 'string' && /^[a-f0-9]{64}$/.test(id);
const supported = (info) => info?.backup_protocol === 2 && info.data_verification === true;
const incomplete = (info) =>
  !!(
    info?.archive_unavailable ||
    info?.partial_index ||
    info?.index_error ||
    info?.incomplete ||
    info?.unreadable_snapshot
  );
const installed = (app) => app?.runtime?.lineage;
const date = (ts) => (Number.isSafeInteger(ts) && ts > 0 ? stamp(ts) : phrase('build.unknown'));
const verified = (row) => {
  const v = row?.verification;
  return (
    !row?.recheck &&
    !row?.history_uncertain &&
    row?.created > 0 &&
    row?.checked >= row.created &&
    v?.archive >= row.created &&
    v.services >= v.archive &&
    v.data >= v.services &&
    v.data === row.checked
  );
};

export async function readProtection(app, node, signal) {
  if (
    app?.method !== 'compose' ||
    state.accessVersion < 7 ||
    (state.member && state.access?.role !== 'owner')
  )
    return null;
  return await call(
    'backup-status',
    { id: app.id, limit: 1, protection: true },
    signal,
    node,
  ).catch(() => ({ incomplete: true }));
}

function checks(row) {
  const v = row.verification || {};
  return html`<details>
    <summary>${phrase('build.checks')}</summary>
    <div class="col tight break">
      <small>${phrase('build.snapshot', { id: row.snapshot })}</small>
      <small>${phrase('build.release', { id: row.release })}</small>
      <small>${phrase('build.archive', { time: date(v.archive) })}</small>
      <small>${phrase('build.services', { time: date(v.services) })}</small>
      <small
        >${phrase('build.verified_data', { result: verified(row) ? date(v.data) : phrase('build.not_verified') })}</small
      >
      <small
        >${phrase('build.volumes', { items: row.volumes?.length ? listText(row.volumes) : phrase('build.none') })}</small
      >
      <small
        >${phrase('build.dumps', { items: row.exports?.length ? listText(row.exports) : phrase('build.none') })}</small
      >
    </div>
  </details>`;
}

export function protection(app, info) {
  if (!info) return '';
  const p = info.protection;
  const matches =
    installed(app) &&
    p?.id === app.id &&
    p.lineage === installed(app) &&
    p.release === app.runtime.release &&
    p.destination === info.destination &&
    hash(info.destination);
  const valid = (row) => row?.id === app.id && row.lineage === installed(app) && hash(row.snapshot);
  const latest = matches && valid(p.latest) ? p.latest : null;
  const last = matches && valid(p.tested) && verified(p.tested) ? p.tested : null;
  const partial = incomplete(info) || p?.incomplete || !matches || !supported(info);
  const good =
    !partial &&
    info.installed === true &&
    verified(latest) &&
    latest.matches_release === true &&
    latest.release === app.runtime.release;
  const status = good
    ? phrase('build.tested')
    : verified(latest)
      ? phrase('build.previous')
      : latest?.verification?.services
        ? phrase('build.startup_only')
        : phrase('build.untested');
  return html`<section class="protection col tight" data-protection>
    <b>${phrase('build.protection')}</b>
    ${
      latest
        ? html`
            <div>
              ${phrase('build.latest', { time: date(latest.created) })} ·
              <code>${latest.snapshot.slice(0, 12)}</code>
            </div>
            <small class="${good ? 'good' : 'gold'}">${status}</small>
            ${checks(latest)}
          `
        : html`<small
            >${info.installed === false ? phrase('build.restic') : info.settings === null && !info.configured && !info.index_error ? phrase('build.disconnected') : partial ? phrase('build.no_recent') : phrase('build.first')}</small
          >`
    }
    ${
      last
        ? html`<div>${phrase('build.checked', { time: date(last.checked) })}</div>
            <small
              >${phrase('build.when', { time: date(last.created) })} ·
              <code>${last.snapshot.slice(0, 12)}</code
              >${last.release !== p.release ? joinText(' · ', phrase('build.different')) : last.matches_release !== true ? joinText(' · ', phrase('build.previous_items')) : ''}</small
            >
            ${last.snapshot !== latest?.snapshot ? checks(last) : ''}`
        : html`<small>${phrase('build.no_check')}</small>`
    }
    ${info.archive_unavailable ? html`<small class="gold">${phrase('build.offline')}</small>` : ''}
    ${partial && !info.archive_unavailable ? html`<small class="gold">${phrase('build.incomplete')}</small>` : ''}
    ${
      latest &&
      supported(info) &&
      !info.index_error &&
      !info.archive_unavailable &&
      info.installed &&
      info.settings
        ? html`<div
            class="actions"
            data-backup-row
            data-destination="${p.destination}"
            data-instance="${app.id}"
            data-lineage="${latest.lineage}"
            data-release="${latest.release}"
          >
            ${button('backup-restore', good ? phrase('clients.retry') : phrase('build.verify_latest'), { id: latest.snapshot })}
            ${button('backup-production-guide', phrase('build.production'), { id: latest.snapshot })}
          </div>`
        : html`<div>${button('protection-list', phrase('build.backups'), { id: app.id })}</div>`
    }
  </section>`;
}
on('protection-list', (id) => go('backups', id));
on('backup-production-guide', (snapshot, b) => {
  const id = b.closest('[data-backup-row]').dataset.instance;
  dialog(
    phrase('build.production'),
    html`<div class="col break">
      <b>${id} · ${nodeName(state.nodes.find((n) => n.id === state.node))}</b>
      <code>${snapshot}</code>
      <p>${phrase('build.restore_risk')}</p>
      <ol>
        <li>${phrase('build.isolated')}</li>
        <li>${phrase('build.save_first')}</li>
        <li>${phrase('build.verify')}</li>
      </ol>
      <small>${phrase('build.restore_help')}</small>
      ${button('close', phrase('action.close'))}
    </div>`,
  );
});

export function requirePlan(result, id) {
  if (state.accessVersion >= 7 && result.launch_plan?.instance !== id)
    throw new MessageError(phrase('build.plan_required'));
}
export function blocked(result) {
  return !!result.launch_plan && (result.launch_plan.blocked || !result.launch_guard);
}
export function launchImpact(result, app, info) {
  const p = result.launch_plan;
  if (!p) return '';
  const flags = {
    storage: phrase('build.storage'),
    command: phrase('build.command'),
    address: phrase('build.address'),
    image: phrase('build.image'),
    variable: phrase('build.masked'),
    configuration: phrase('build.configuration'),
  };
  const change = {
    added: phrase('build.added'),
    removed: phrase('build.removed'),
    changed: phrase('build.updated'),
  };
  const rows = [...(p.items || [])].sort(
    (a, b) => Number(b.effect === 'storage') - Number(a.effect === 'storage'),
  );
  return html`<section class="launch-impact col" data-launch-impact>
    <b class="break">${phrase('build.impact', { instance: p.instance })}</b>
    ${p.downtime ? html`<b class="gold">${phrase('build.downtime')}</b>` : ''}
    ${p.targets?.length ? html`<small class="break">${phrase('build.affected', { services: listText(p.targets) })}</small>` : ''}
    ${p.current ? html`<small class="break">${phrase('build.current_commit', { sha: p.current })}</small>` : ''}
    ${result.revision || result.latest ? html`<small class="break">${phrase('build.next_commit', { sha: result.revision || result.latest })}</small>` : ''}
    ${blocked(result) ? html`<p class="bad" role="alert">${p.storage === 'changed' ? phrase('build.volume_change') : phrase('build.mismatch')} ${phrase('build.blocked')}</p>` : ''}
    ${
      rows.length
        ? rows.map((r) => {
            const view = reviewText(
              result.deployment_display?.[r.field],
              'name',
              'before',
              'after',
            );
            const variable = r.field_id === 'variable' || r.effect === 'variable';
            const before = variable
              ? r.before == null
                ? '—'
                : phrase('build.set')
              : view?.before || r.before || '—';
            const after = variable
              ? change[r.change] || phrase('build.hidden')
              : view?.after || r.after || '—';
            return html`<div class="launch-row col tight break">
              <b>${view?.name ?? r.field}</b
              ><small>${variable ? flags.variable : flags[r.effect] || flags.configuration}</small>
              <div class="launch-pair">
                <div><small>${phrase('unit.current')}</small> ${before}</div>
                <div>
                  <small>${phrase('build.after')}</small>
                  ${after}
                </div>
              </div>
            </div>`;
          })
        : result.kind !== 'images' && p.storage === 'same'
          ? html`<small>${phrase('build.unchanged')}</small>`
          : ''
    }
    ${protection(app, info)}
    ${app?.method === 'compose' ? html`<small>${phrase('build.rollback')}</small>` : ''}
  </section>`;
}
