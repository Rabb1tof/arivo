import {
  $,
  html,
  help,
  toggle,
  select,
  on,
  onChange,
  button,
  icon,
  primary,
  card,
  confirmAction,
  toast,
  shownStamp,
  paint,
} from './components.js';
import {
  Phrase,
  phrase,
  translated,
  joinText,
  availableLocales,
  resolveLocale,
  currentLocale,
  setText,
  MessageError,
  displayFields,
} from './language.js';
import { panel, state, refresh, backgroundRefresh } from './client.js';
import { systemPackages } from './packages.js';
import { batches } from './batches.js';
import { advisories } from './evidence.js';
import { accessIssue, accessNote } from './server-access.js';
import { versionCenter } from './software.js';

let data;
const previewVersion = (v) => /^\d+\.\d+\.\d+-/.test(v || '');
const labelFor = (v) =>
  previewVersion(v) ? phrase('release.prerelease') : phrase('release.stable');
function tracks(r, pending) {
  if (!r.configured || !r.track) return '';
  const options = [
    [
      'installed',
      r.pinned
        ? phrase('release.pinned')
        : r.official
          ? phrase('release.stable_channel')
          : phrase('release.installer'),
    ],
  ];
  if (r.official && r.pinned) options.push(['stable', phrase('release.stable_channel')]);
  if (r.prerelease_supported) options.push(['prerelease', phrase('release.preview_channel')]);
  if (!options.some(([k]) => k === r.track))
    options.push([
      r.track,
      r.track === 'stable'
        ? phrase('release.stable_channel')
        : phrase('release.channel_unavailable'),
    ]);
  const note =
    r.track === 'prerelease'
      ? phrase('release.preview_warning')
      : r.track === 'installed' && r.pinned
        ? phrase('release.pinned_help')
        : previewVersion(r.current) && r.official
          ? phrase('release.using_preview')
          : !r.official
            ? phrase('release.external')
            : phrase('release.stable_help');
  return html`<div class="release-track">
    ${options.length > 1 && !pending ? select('track', phrase('release.track'), options, r.track, 'release-track') : html`<b>${options.find(([k]) => k === r.track)?.[1]}</b>`}
    <small class="break" role="status">${note}</small>
  </div>`;
}
onChange('release-track', async (track, el) => {
  const before = data.release.track;
  if (track === before) return;
  const root = el.closest('.release-hero');
  const install = $('[data-action=plan-release]');
  if (install) install.disabled = true;
  el.disabled = true;
  let changed = false;
  try {
    await panel('release-track', { track });
    changed = true;
    if (root?.isConnected) {
      toast(phrase('release.saved'));
      await panel('check-release');
    }
  } finally {
    if (!changed) {
      el.value = before;
      el.disabled = false;
      selection();
    } else if (root?.isConnected) refresh();
  }
});
// Read only descriptions supplied by the panel for this exact version.
// The executor verifies downloads. A language change stays inside this tab.
function validNotes(notes, version) {
  return (
    typeof version === 'string' &&
    !!version &&
    notes?.version === version &&
    Array.isArray(notes.changes) &&
    notes.changes.length > 0 &&
    notes.changes.length <= 24 &&
    notes.changes.every(
      (line) => typeof line === 'string' && !!line.trim() && Array.from(line).length <= 360,
    )
  );
}
function changeList(notes) {
  if (!notes) return html`<small>${phrase('release.no_notes')}</small>`;
  const { version, changes } = notes;
  const options = availableLocales('notes');
  const source = options.find((l) => l.tag === notes.language);
  const copies = new Map();
  if (source?.tag === 'en') {
    for (const l of options) {
      const other = notes.translations?.[l.tag];
      if (
        l.tag !== 'en' &&
        validNotes(other, version) &&
        other.language === l.tag &&
        other.changes.length === changes.length
      ) {
        copies.set(l.tag, other);
      }
    }
  }
  let preference, selected;
  function selection() {
    if (preference !== currentLocale()) {
      preference = currentLocale();
      const resolved = resolveLocale('notes', preference);
      selected = copies.get(resolved.tag) || notes;
    }
    return selected;
  }
  const language = () => (selection() === notes ? source?.tag || 'und' : selection().language);
  const label = new Phrase(() => {
    const tag = language();
    if (tag === currentLocale()) return '';
    if (tag === 'en') return translated('language.english_fallback');
    const item = options.find((l) => l.tag === tag);
    return item
      ? translated('release.original', { language: item.nativeName })
      : translated('language.original');
  });
  return html`<small class="note-language">${label}</small>
    <ul class="release-changes" lang="${new Phrase(language)}" dir="auto">
      ${changes.map((_, index) => html`<li>${new Phrase(() => selection().changes[index])}</li>`)}
    </ul>`;
}

function history(release, needsHub) {
  const current = release.current;
  const offered = release.available;
  const known = new Map();
  for (const entry of release.history || []) {
    if (validNotes(entry, entry?.version)) known.set(entry.version, entry);
  }
  if (offered && offered !== current && validNotes(release.notes, offered))
    known.set(offered, release.notes);
  else if (offered === current && !known.has(current) && validNotes(release.notes, current))
    known.set(current, release.notes);
  const versions = [
    ...new Set((needsHub ? [offered, current] : [current, offered]).filter(Boolean)),
  ];
  const rest = [...known.values()].filter((item) => !versions.includes(item.version));
  return html`<section class="card pad col release-history">
    <h2>${phrase('release.whats_new')}</h2>
    ${versions.map(
      (version) =>
        html`<section class="col release-edition" data-release-version="${version}">
          <div class="spread wrap">
            <h3>
              ${version === current ? phrase('release.installed') : phrase('release.available_channel')}
            </h3>
            <span class="tag">${labelFor(version)} · v${version}</span>
          </div>
          ${changeList(known.get(version))}
          <a
            class="release-link"
            href="https://github.com/Rabb1tof/arivo/releases/tag/v${encodeURIComponent(version)}"
            target="_blank"
            rel="noopener noreferrer"
            >${phrase('release.tag_link')} ${icon('external', 15)}</a
          >
        </section>`,
    )}
    ${
      rest.length
        ? html`<details>
            <summary>${phrase('release.history', { count: rest.length })}</summary>
            ${rest.map(
              (item) =>
                html`<section data-release-version="${item.version}">
                  <h3>Arivo ${item.version} · ${labelFor(item.version)}</h3>
                  ${changeList(item)}
                </section>`,
            )}
          </details>`
        : ''
    }
  </section>`;
}
function selected() {
  return [...document.querySelectorAll('input[name=target]:checked')].map((el) => el.value);
}
function selection() {
  const count = selected().length;
  const button = $('[data-action=plan-release]');
  if (!button) return;
  button.disabled = count === 0 || button.closest('[data-locked]') !== null;
  setText(
    $('#update-count'),
    count ? phrase('release.target_count', { count }) : phrase('release.choose'),
  );
}
onChange('update-target', selection);
const name = (n) => (n.local ? phrase('release.local') : n.name);
const labels = {
  done: phrase('release.done'),
  applying: phrase('inbox.update'),
  waiting: phrase('delivery.waiting'),
  failed: phrase('state.failed'),
  unknown: phrase('release.unknown'),
  reverted: phrase('release.reverted'),
  switching: phrase('release.restart'),
  queued: phrase('release.queued'),
};
export async function updates(signal) {
  if (state.accessVersion >= 4 && state.id === 'system') return systemPackages(signal);
  if (state.accessVersion >= 4 && state.id === 'apps') return batches(signal);
  if (state.accessVersion >= 5 && state.id === 'security') return advisories(signal);
  const separate = state.accessVersion >= 2;
  if (separate && state.id !== 'panel') return versionCenter(signal);
  const r = (data = await panel('release', {}, signal)),
    release = r.release;
  const needsHub = r.nodes.some((n) => n.local && n.update_available);
  // An upgrade via the CLI can leave an older, completed UI plan on disk.
  const completed = r.plan?.steps.every((step) => step.state === 'done');
  const steps = completed && r.plan.version !== release.current ? [] : r.plan?.steps || [];
  const pending = ['waiting', 'applying'].includes(steps.find((s) => s.state !== 'done')?.state);
  const failed = steps.find((s) => ['failed', 'unknown', 'reverted'].includes(s.state));
  const blocked = r.nodes.some(
    (n) => n.track_unsupported && n.online && n.control !== false && n.updates,
  );
  const retryBlocked =
    failed &&
    ((r.plan.track || 'installed') !== (release.track || 'installed') ||
      r.nodes.some((n) => n.id === failed.id && n.track_unsupported));
  const rollbackIssue = accessIssue('rollback', { node: r.nodes.find((n) => n.local) });
  const parts = r.nodes.map((n) => {
    const allowed =
      n.online && n.control !== false && n.updates && n.update_available && !n.track_unsupported;
    const reason = !n.online
      ? phrase('release.offline')
      : !n.control
        ? phrase('release.observer')
        : !n.updates
          ? phrase('release.agent_denied')
          : n.track_unsupported
            ? n.track_reason_key?.startsWith('server.rollout.')
              ? phrase(n.track_reason_key)
              : n.track_reason
                ? phrase('server.detail.original', { text: n.track_reason })
                : phrase('release.agent_installer')
            : allowed
              ? phrase(
                  previewVersion(release.available)
                    ? 'release.available_prerelease'
                    : 'release.available_version',
                  { version: release.available },
                )
              : release.configured
                ? phrase('release.current')
                : phrase('release.local_build');
    return html`<label class="list-row release-component"
      ><input
        type="checkbox"
        class="switch"
        name="target"
        data-change="update-target"
        value="${n.id}"
        ${allowed ? 'checked' : ''}
        ${!allowed || pending || (n.local && needsHub) ? 'disabled' : ''}
      />
      <div class="grow">
        <b>${n.name || n.snapshot?.host?.name || 'Arivo'}</b>
        <div class="subtle">${n.local ? name(n) : phrase('release.agent')}</div>
      </div>
      <code
        >${n.version || '—'}${previewVersion(n.version) ? html`<small class="gold">${phrase('release.prerelease')}</small>` : ''}</code
      ><span class="${allowed ? 'good' : 'muted'}">${reason}</span></label
    >`;
  });
  const available = r.nodes.some(
    (n) =>
      n.update_available && !n.track_unsupported && n.online && n.control !== false && n.updates,
  );
  const title = pending
    ? phrase('release.running')
    : !release.configured
      ? phrase('release.local_build')
      : !release.available
        ? phrase('release.prompt')
        : available
          ? previewVersion(release.available)
            ? phrase('release.new_preview')
            : phrase('release.new_stable')
          : blocked
            ? phrase('release.agents_check')
            : release.current !== release.available
              ? phrase('release.no_newer')
              : phrase('release.latest');
  const version = release.available || release.current;
  const result = html`<div class="release-layout">
      <div class="col">
        <section class="card pad col release-hero">
          <div class="row">
            <img alt="" src="/panel.svg" width="48" height="48" />
            <div class="grow">
              <small>${phrase('release.panel')} · ${labelFor(release.current)}</small>
              <div class="release-versions">
                <b>${release.current}</b
                >${needsHub ? html`<span aria-label="${phrase('release.new')}">→</span><strong>${version}</strong>` : ''}
              </div>
            </div>
            <span
              class="release-state ${available || blocked ? 'gold' : release.configured ? 'good' : 'muted'}"
              >${title}</span
            >
          </div>
          ${r.nodes.some((n) => n.control && n.snapshot?.privileges?.review) ? html`<div class="row wrap"><small class="warn grow">${phrase('release.review')}</small>${button('go', phrase('release.permissions'), { id: 'nodes', symbol: 'lock' })}</div>` : ''}
          ${tracks(release, pending)}
          <div class="spread wrap">
            <small
              >${release.checked ? phrase('release.checked', { time: shownStamp(release.checked) }) : release.configured ? phrase('release.never') : phrase('release.signed')}</small
            >
            ${button('check-release', phrase('release.check'), { symbol: 'rotate', disabled: !release.configured || pending })}
          </div>
          <div class="release-daily spread wrap">
            ${toggle('daily', phrase('release.daily'), r.checks, 'update-checks')}
            <small data-checks-status role="status"></small>
            ${help(phrase('release.daily_help'), phrase('release.checks'))}
          </div>
          ${release.last?.message ? html`<small class="break">${displayFields(release.last, 'message').message}</small>` : ''}
          ${release.emergency_copy || release.legacy_emergency_copy ? html`<small class="warn break">${phrase('release.emergency')}</small>` : ''}
        </section>
        ${card(
          phrase('release.components'),
          html`<div>${parts}</div>
            ${
              available
                ? html`<div
                    class="spread wrap"
                    ${pending || !release.configured ? 'data-locked' : ''}
                  >
                    <div class="col release-order">
                      <b id="update-count"></b
                      ><small
                        >${r.nodes.length > 1 ? phrase('release.order') : phrase('release.pause')}</small
                      >
                    </div>
                    ${button('plan-release', phrase(pending ? 'release.installing' : previewVersion(version) ? 'release.install_preview' : 'release.update_to', { version }), { kind: 'primary', symbol: 'cloud', disabled: pending || !release.configured })}
                  </div>`
                : ''
            }
            ${
              release.rollback
                ? html`<div class="actions">
                      ${button('rollback-panel', release.rollback_version ? phrase('release.rollback', { version: release.rollback_version }) : phrase('release.previous'), { id: release.rollback_version || '', symbol: 'events', disabled: pending || !!rollbackIssue })}
                    </div>
                    ${accessNote(rollbackIssue)}`
                : release.rollback_reason
                  ? html`<small
                      >${release.rollback_reason_key ? phrase(release.rollback_reason_key) : release.rollback_reason}</small
                    >`
                  : ''
            }`,
        )}
      </div>
      ${history(release, needsHub)}
    </div>
    ${
      steps.length
        ? card(
            joinText(
              phrase(completed ? 'release.finished' : 'release.plan', { version: r.plan.version }),
              previewVersion(r.plan.version) ? joinText(' · ', phrase('release.prerelease')) : '',
            ),
            html`<div>
                ${steps.map(
                  (s) =>
                    html`<div class="list-row">
                      <div class="grow">
                        <b>${s.name}</b>
                        <div class="subtle">${displayFields(s, 'message').message}</div>
                      </div>
                      <span class="${s.state === 'done' ? 'good' : 'gold'}"
                        >${labels[s.state]}</span
                      >
                    </div>`,
                )}
              </div>
              ${retryBlocked ? html`<small>${phrase('release.retry_blocked')}</small>` : failed ? html`<div class="actions end">${primary('retry-upgrade', phrase('release.resume'), 'rotate')}</div>` : ''}`,
          )
        : ''
    }`;
  let timer;
  return {
    view: html`<div class="col">
      ${
        separate
          ? html`<div class="spread wrap">
              <h2 id="arivo-release-heading" tabindex="-1">${phrase('inbox.panel')}</h2>
              ${button('go', phrase('inbox.updates'), { id: 'updates' })}
            </div>`
          : ''
      }${result}
    </div>`,
    mount() {
      selection();
      const entry = $('#arivo-release-heading');
      if (entry && state.id === 'panel' && !document.querySelector('dialog[open]')) {
        entry.focus({ preventScroll: true });
        entry.scrollIntoView({ block: 'center' });
        // WebKit can keep a closing dialog focused for the current frame.
        // Leave any subsequent user interaction or new dialog alone.
        if (document.activeElement !== entry)
          requestAnimationFrame(() => {
            if (
              entry.isConnected &&
              !document.querySelector('dialog[open]') &&
              (document.activeElement === document.body ||
                document.activeElement?.matches('dialog:not([open])'))
            ) {
              entry.focus({ preventScroll: true });
            }
          });
      }
      if (pending) timer = setTimeout(backgroundRefresh, 5500);
    },
    dispose() {
      clearTimeout(timer);
    },
  };
}
onChange('update-checks', async (_, el) => {
  const status = el.closest('.release-daily').querySelector('[data-checks-status]');
  const enabled = el.checked;
  el.disabled = true;
  el.setAttribute('aria-busy', 'true');
  setText(status, phrase('release.saving'));
  try {
    const saved = await panel('update-checks', { enabled });
    if (typeof saved !== 'boolean') throw new MessageError(phrase('release.recheck'));
    el.checked = saved;
    el.defaultChecked = saved;
    setText(status, phrase(saved ? 'release.daily_on' : 'release.daily_off'));
  } catch (error) {
    el.checked = el.defaultChecked;
    setText(status, phrase('release.not_confirmed'));
    throw error;
  } finally {
    el.disabled = false;
    el.removeAttribute('aria-busy');
  }
});
on('check-release', async (_, el) => {
  el.disabled = true;
  setText(el, phrase('release.checking'));
  try {
    await panel('check-release');
    if (el.isConnected) refresh();
  } finally {
    if (el.isConnected) {
      el.disabled = false;
      paint(el, html`${icon('rotate', 17)}${phrase('release.check')}`);
    }
  }
});
on('plan-release', () => {
  const ids = selected();
  const names = data.nodes.filter((v) => ids.includes(v.id)).map(name);
  if (!ids.length) throw new MessageError(phrase('release.select'));
  const version = data.release.available;
  const track = data.release.track;
  const preview = previewVersion(version);
  confirmAction(
    phrase(preview ? 'release.confirm_preview' : 'release.confirm_stable', { version }),
    html`${names.map((item, i) => html`${i ? ' → ' : ''}${item}`)}.
    ${preview ? html`<strong class="gold">${phrase('release.instability')}</strong> ` : ''}${phrase('release.effect')}`,
    phrase(preview ? 'release.install_preview' : 'release.install', { version }),
    async () => {
      await panel('start-release', {
        ids,
        version,
        ...(track ? { track } : {}),
        ...(preview ? { accept_prerelease: true } : {}),
      });
      toast(phrase('release.started', { version }));
      refresh();
    },
    'primary',
  );
});
on('retry-upgrade', () => {
  const plan = data.plan;
  const preview = previewVersion(plan.version);
  const step = plan.steps.findIndex((s) => ['failed', 'reverted', 'unknown'].includes(s.state));
  const item = plan.steps[step];
  if (!item || !plan.id || !Number.isSafeInteger(plan.generation))
    throw new MessageError(phrase('release.review_queue'));
  const confirmation = {
    plan_id: plan.id,
    generation: plan.generation,
    step,
    server: item.id,
    version: plan.version,
    track: plan.track || 'installed',
  };
  return confirmAction(
    phrase(preview ? 'release.resume_preview' : 'release.resume_stable', { version: plan.version }),
    phrase('release.step', { step: step + 1, server: item.name, version: plan.version }),
    phrase('auth.continue'),
    async () => {
      await panel('retry-release', {
        ...confirmation,
        ...(preview ? { accept_prerelease: true } : {}),
      });
      refresh();
    },
    'primary',
  );
});
on('rollback-panel', (version) =>
  confirmAction(
    version ? phrase('release.rollback_title', { version }) : phrase('release.previous_title'),
    phrase('release.rollback_effect'),
    phrase('release.restore'),
    async () => {
      await panel('rollback-panel', { expected: version || undefined });
      toast(phrase('release.login'));
    },
  ),
);
