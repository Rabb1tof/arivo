import { displayFields, errorText, phrase } from './language.js';
import { html, button, card, paint } from './components.js';
import { call, readWithin, state } from './client.js';
import { alertAccess } from './ssh-alerts.js';
import { active, permitted, secure } from './ssh-screen.js';

const portNumber = (n) => Number.isInteger(n) && n > 0 && n <= 65535;
const protectionIssue = (ctx) =>
  alertAccess(state.nodes.find((n) => n.id === ctx.node)) ||
  (!permitted(ctx, 'ssh-protection') && phrase('jail.permissions'));
const correctedPath = '/etc/fail2ban/jail.d/zz-arivo-sshd.local';

export function sshPort(ports) {
  const port = ports?.listening?.[0];
  return ports?.listening?.length === 1 &&
    ports.configured?.length === 1 &&
    ports.configured[0] === port &&
    portNumber(port) &&
    !ports.issue
    ? port
    : null;
}

export function syncReason(ctx, s) {
  if (s?.protection_recovery || ctx.config?.protection_recovery) return phrase('ssh_ports.pending');
  if (!secure()) return phrase('jail.https');
  if (ctx.config?.pending) return phrase('ssh_ports.pending');
  if (!permitted(ctx, 'firewall')) return phrase('ssh_ports.firewall');
  const sync = s?.port_sync;
  if (!sync?.supported) return phrase('ssh_ports.update');
  const rules = s.rules || s.observed;
  if (
    !s.running ||
    !portNumber(sync.current) ||
    sync.current !== rules?.port ||
    !portNumber(sync.target) ||
    sync.target !== sshPort(s.ssh_ports) ||
    (ctx.config?.settings && ctx.config.settings.port !== sync.target) ||
    sync.source !== correctedPath ||
    !['nftables', 'iptables-multiport'].includes(sync.action)
  )
    return displayFields(sync, 'reason').reason || phrase('ssh_ports.unconfirmed');
  return displayFields(sync, 'reason').reason;
}
export function canCorrect(ctx, s) {
  return (
    s?.port_status === 'mismatch' &&
    s.port_sync?.available === true &&
    s.port_sync.current !== s.port_sync.target &&
    !syncReason(ctx, s)
  );
}
export function followPort(ctx) {
  const s = ctx.protection;
  if (ctx.config?.port_sync_supported !== true) return { reason: phrase('ssh_ports.update') };
  const issue = protectionIssue(ctx);
  if (issue) return { reason: issue };
  if (ctx.protectionRead) return { reason: phrase('ssh_ports.checking') };
  if (!s) return { reason: ctx.protectionError || phrase('ssh_ports.check_first') };
  const reason = syncReason(ctx, s);
  if (reason || s.port_sync.can_follow !== true)
    return { reason: reason || phrase('ssh_ports.unconfirmed') };
  return { sync: s.port_sync };
}
export function protectionChange(change) {
  return html`<div class="ssh-sync break">
    <b>${phrase('ssh_ports.rule_port')} ${change.before} → ${change.port}</b>
    <small>${change.action} · ${change.source}</small>
  </div>`;
}
function summary(ctx) {
  const c = ctx.config;
  const s = ctx.protection;
  const rules = s?.rules || s?.observed;
  const ports = s?.ssh_ports;
  const configured =
    c?.settings?.port || c?.observed?.ports?.join(', ') || ports?.configured?.join(', ');
  const status = s?.port_status;
  const checked = sshPort(ports);
  const matched =
    status === 'match' &&
    checked !== null &&
    checked === rules?.port &&
    (!c?.settings || c.settings.port === checked);
  const unknown = phrase('jail.unverified');
  const recovering = c?.protection_recovery || s?.protection_recovery;
  const message =
    (recovering &&
      ((s?.protection_recovery && displayFields(s, 'reason').reason) ||
        c?.reason ||
        phrase('ssh_ports.pending'))) ||
    ctx.protectionError ||
    protectionIssue(ctx) ||
    (s &&
      (!s.installed
        ? phrase('jail.missing')
        : !s.running
          ? phrase('jail.unresponsive')
          : status === 'mismatch'
            ? phrase('jail.mismatch')
            : matched
              ? phrase('jail.match')
              : displayFields(s, 'reason').reason || phrase('jail.unknown')));
  const source = ports?.socket ?? c?.socket;
  return html`
    <div class="ssh-stats">
      <div>
        <small
          >${phrase('ssh_ports.listener')}${source === true ? ' · ssh.socket' : source === false ? ' · ssh.service' : ''}</small
        >
        <b>${ports?.listening?.join(', ') || unknown}</b>
      </div>
      <div><small>${phrase('jail.configured')}</small><b>${configured || unknown}</b></div>
      <div>
        <small>${phrase('ssh_ports.rule')}</small>
        <b class="${status === 'mismatch' ? 'bad' : ''}"
          >${rules?.port || unknown}${rules?.service_name ? ' · ssh/tcp' : ''}</b
        >
      </div>
    </div>
    <div class="spread wrap">
      ${message ? html`<p class="small break ${recovering || status === 'mismatch' ? 'bad' : matched ? 'good' : 'gold'}">${message}</p>` : html`<small>${ctx.protectionRead ? phrase('ssh_ports.checking') : phrase('jail.intro')}</small>`}
      ${canCorrect(ctx, s) ? button('ssh-protection-fix', phrase(s.port_sync.preliminary ? 'ssh_ports.preview' : 'ssh_ports.correct'), { symbol: 'security' }) : ''}
    </div>
  `;
}
export function protection(ctx) {
  if (!ctx?.owner) return '';
  const c = ctx.config;
  const allowed = !protectionIssue(ctx);
  const draft = c?.port_editable && (c.can_draft || c.editable);
  return card(
    phrase('ssh_ports.title'),
    html`<div class="col">
      <div class="ssh-ports" role="status" id="ssh-ports">${summary(ctx)}</div>
      ${c?.settings && !c.port_editable && !c.pending ? html`<small class="break">${c.port_reason || phrase('sshd.port_unknown')}</small>` : ''}
      ${
        c?.port_source || c?.socket_source
          ? html`<details class="break">
              <summary>${phrase('ssh_ports.sources')}</summary>
              ${c.port_source ? html`<p>OpenSSH · <code>${c.port_source}</code></p>` : ''}
              ${c.socket_source ? html`<p>${phrase('ssh_ports.override')} · <code>${c.socket_source}</code></p>` : ''}
            </details>`
          : ''
      }
      ${!secure() ? html`<small class="gold">${phrase('jail.https')}</small>` : ''}
    </div>`,
    html`<div class="actions">
      ${c?.settings && !c.pending ? button('ssh-port', phrase('ssh_ports.edit'), { disabled: !secure() || !draft }) : ''}
      ${allowed ? button('ssh-protection-open', phrase('jail.open'), { symbol: 'security' }) : ''}
      ${allowed ? button('ssh-alert-direct', phrase('ssh_alert.title'), { symbol: 'alerts', disabled: !secure() }) : ''}
    </div>`,
  );
}

// A single, bounded status read per visit, shared with the dialog. Do not
// block account access or poll Fail2ban continuously on the overview.
export function readStatus(ctx) {
  if (ctx.protectionRead) return ctx.protectionRead;
  const scope = new AbortController();
  const cancel = () => scope.abort();
  ctx.signal.addEventListener('abort', cancel, { once: true });
  ctx.protectionRead = readWithin(scope, 45000, (signal) =>
    call('ssh-protection', {}, signal, ctx.node),
  )
    .then((s) => {
      ctx.protection = s;
      ctx.protectionError = null;
      return s;
    })
    .catch((e) => {
      ctx.protection = null;
      ctx.protectionError = errorText(e);
      throw e;
    })
    .finally(() => {
      ctx.signal.removeEventListener('abort', cancel);
      ctx.protectionRead = null;
      if (active(ctx)) paint('#ssh-ports', summary(ctx));
    });
  return ctx.protectionRead;
}

export function inspectProtection(ctx) {
  if (ctx.config?.port_sync_supported !== true || ctx.config.pending || protectionIssue(ctx))
    return;
  readStatus(ctx).catch(() => {});
  paint('#ssh-ports', summary(ctx));
}
