import { phrase, joinText, separateText, MessageError } from './language.js';
// Preferences belong to one destination on the hub. Opening the bell must
// not read an SSH journal or change the current server in the background.
import {
  $,
  html,
  dialog,
  button,
  toggle,
  form,
  onChange,
  onForm,
  toast,
  stamp,
  close,
} from './components.js';
import { state, panel, signedIn } from './client.js';
import { nodeName } from './targets.js';
import { isOwner, secure, requireHttps } from './ssh-screen.js';

const forms = new WeakMap();
const target = (id) => state.nodes.find((n) => n.id === id);

export function alertAccess(n) {
  if (!n?.online) return phrase('ssh.offline');
  if (n.control === false) return phrase('ssh.observe');
  if (n.broker === false) return phrase('ssh.broker');
  if (n.snapshot?.privileges?.error) return phrase('ssh.permissions');
  const enabled = n.snapshot?.privileges?.enabled;
  if (!enabled?.includes('ssh-protection')) {
    if (!n.local && /^v?0\.(?:\d|1[0-7])\./.test(n.version || '')) return phrase('ssh.older');
    if (Array.isArray(enabled))
      return phrase('ssh.protection_help', {
        command: 'sudo arivo settings --enable ssh-protection',
      });
  }
  return '';
}

function choices(w) {
  if (!w) return phrase('ssh_alert.unset');
  if (!w.enabled) return phrase('ssh_alert.off');
  const labels = [];
  if (w.all_logins) labels.push(phrase('ssh_alert.all'));
  else {
    if (w.root) labels.push(phrase('ssh_alert.root'));
    if (w.new_ip) labels.push(phrase('ssh_alert.new'));
  }
  if (w.failures) labels.push(phrase('ssh_alert.failures'));
  if (w.expiry) labels.push(phrase('ssh_alert.expiry'));
  return labels.length ? separateText(labels) : phrase('ssh_alert.empty');
}

function row(n, w) {
  const block = alertAccess(n);
  const mayStop = w?.enabled && block && secure();
  const enabled = !!w?.enabled;
  return html`<div class="ssh-watch-row col tight break">
    <div class="spread wrap">
      <b>${nodeName(n)}</b>
      ${secure() && (!block || mayStop) ? button('ssh-watch-edit', mayStop ? phrase('ssh_alert.disable') : phrase('channel.configure'), { id: n.id, title: phrase('ssh_alert.for_server', { server: nodeName(n) }) }) : ''}
    </div>
    <span>${choices(w)}</span>
    ${enabled ? html`<small>${w.external ? phrase('ssh_alert.both') : phrase('ssh_alert.only')} · ${w.checked ? phrase('ssh_alert.checked', { time: stamp(w.checked) }) : phrase('ssh_alert.waiting')}</small>` : ''}
    ${block ? html`<small class="gold">${block}</small>` : ''}
    ${enabled && !block && w.unavailable ? html`<small class="gold">${phrase('ssh_alert.last_failed')}</small>` : ''}
    ${enabled && !block && (w.new_ip || w.root || w.failures || w.all_logins) && (w.journal === false || w.partial) ? html`<small class="gold">${w.journal === false ? phrase('ssh_alert.denied') : phrase('ssh_alert.incomplete')} ${phrase('ssh_alert.check_log')}</small>` : ''}
    ${enabled && w.expiry && w.keys === false ? html`<small class="gold">${phrase('ssh_alert.no_expiry')}</small>` : ''}
  </div>`;
}

export function watchSummary(watches, expanded) {
  if (!isOwner() || !watches || !state.nodes.length) return '';
  const count = state.nodes.filter((n) => watches[n.id]?.enabled).length;
  const n = target(state.node);
  return html`<details class="ssh-watches" ${expanded ? 'open' : ''}>
    <summary>
      <b>${phrase('ssh_alert.count', { active: count, total: state.nodes.length })}</b>
      ${n ? html`<small class="break">${nodeName(n)} · ${choices(watches[n.id])}</small>` : ''}
    </summary>
    <p>${phrase('ssh_alert.per_server')}</p>
    ${secure() ? '' : html`<p class="gold">${phrase('ssh_alert.https')}</p>`}
    ${state.nodes.map((n) => row(n, watches[n.id]))}
  </details>`;
}

export async function configureAlerts(id, opener, saved, preset) {
  requireHttps();
  const node = target(id),
    selected = state.node,
    owner = state.owner,
    member = state.member;
  const current = () =>
    signedIn() &&
    isOwner() &&
    node === target(id) &&
    selected === state.node &&
    owner === state.owner &&
    member === state.member;
  if (!current() || !node || !opener.isConnected) return;
  const parent = opener.closest('dialog');
  const alerts = preset || (await panel('ssh-alerts', { node: id }));
  if (!current() || !opener.isConnected || (parent ? !parent.open : $('#modal').open)) return;
  if ((alerts.node && alerts.node !== id) || !alerts.revision || !alerts.settings)
    throw new MessageError(phrase('disk.moved'));
  const a = alerts.settings;
  const blocked = alertAccess(node);
  if (blocked && !a.enabled) throw new MessageError(blocked);
  dialog(
    phrase('ssh_alert.title'),
    form(
      'ssh-alert-settings',
      html`
        <b class="break">${nodeName(node)}</b>
        ${
          blocked
            ? html`<p class="gold">${blocked} ${phrase('ssh_alert.may_stop')}</p>`
            : html`
                <small>${phrase('ssh_alert.privacy')}</small>
                ${toggle('enabled', phrase('ssh_alert.enable'), a.enabled, 'ssh-watch-toggle')}
                <fieldset class="col ssh-watch-options" ${a.enabled ? '' : 'disabled'}>
                  <legend>${phrase('ssh_alert.events')}</legend>
                  ${toggle('all_logins', phrase('ssh_alert.with_user'), a.all_logins)}
                  <small>${phrase('ssh_alert.grouping')}</small>
                  ${toggle('new_ip', phrase('ssh_alert.flag_ip'), a.new_ip)}
                  ${toggle('root', phrase('ssh_alert.root_login'), a.root)}
                  ${toggle('failures', phrase('ssh_alert.five'), a.failures)}
                  <small> ${phrase('ssh_alert.failure_details')} </small>
                  ${toggle('expiry', phrase('ssh_alert.key'), a.expiry)}
                  <small>${phrase('ssh_alert.retention')}</small>
                  ${toggle('external', phrase('ssh_alert.external'), a.external && !!alerts.routes, '', '', !alerts.routes)}
                  ${
                    alerts.routes
                      ? html`<small>${phrase('ssh_alert.routes', { count: alerts.routes })}</small>`
                      : html`<small>${phrase('ssh_alert.no_routes')}</small>`
                  }
                </fieldset>
              `
        }
      `,
      blocked ? phrase('ssh_alert.disable_notifications') : phrase('ssh_alert.save'),
    ),
  );
  const f = $('#modal [data-form=ssh-alert-settings]');
  forms.set(f, { node, current, alerts, blocked, saved });
  (f.elements.enabled || f.querySelector('[type=submit]')).focus({ preventScroll: true });
}

onChange('ssh-watch-toggle', (_, input) => {
  input.form.querySelector('fieldset').disabled = !input.checked;
});

onForm('ssh-alert-settings', async (data, f) => {
  const task = forms.get(f);
  const open = () => task?.current() && f.isConnected && !!f.closest('dialog[open]');
  if (!open()) return;
  requireHttps();
  const { node, alerts, blocked, saved } = task;
  const choices = ['all_logins', 'new_ip', 'root', 'failures', 'expiry'];
  const settings = { enabled: !blocked && !!data.enabled };
  for (const key of [...choices, 'external'])
    settings[key] = settings.enabled ? !!data[key] : !!alerts.settings[key];
  if (settings.enabled) {
    const reason = alertAccess(node);
    if (reason) throw new MessageError(reason);
    if (!choices.some((k) => settings[k])) throw new MessageError(phrase('ssh_alert.select_event'));
  }
  const fields = [...f.querySelectorAll('input,button')].filter((el) => !el.disabled);
  for (const field of fields) field.disabled = true;
  try {
    await panel('ssh-alerts-save', {
      node: node.id,
      revision: alerts.revision,
      settings,
      confirm: true,
    });
    if (!open()) return;
    window.dispatchEvent(new Event('workflow-request'));
    toast(
      joinText(
        settings.enabled ? phrase('ssh_alert.configured') : phrase('ssh_alert.disabled'),
        ' · ',
        nodeName(node),
      ),
    );
    if (saved) await saved(f);
    else close();
  } finally {
    for (const field of fields) field.disabled = false;
  }
});
