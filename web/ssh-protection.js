import { displayFields, phrase, joinText, MessageError } from './language.js';
import { serverWallTime, number } from './format.js';
import { canCorrect, protectionChange, readStatus, sshPort, syncReason } from './ssh-ports.js';
import {
  $,
  html,
  on,
  button,
  close,
  dialog,
  facts,
  field,
  select,
  stamp,
  toast,
} from './components.js';
import { call, panel, mutate } from './client.js';
import { configureAlerts } from './ssh-alerts.js';
import {
  current,
  active,
  open,
  checkScope,
  permitted,
  secure,
  requireHttps,
  step,
} from './ssh-screen.js';

const forms = new WeakMap();
const rules = {
  maxretry: phrase('jail.failures'),
  findtime: phrase('jail.window'),
  bantime: phrase('jail.duration'),
};
const actions = {
  ban: phrase('jail.block'),
  unban: phrase('jail.lift'),
  rule: phrase('jail.tighten'),
  'sync-port': phrase('ssh_ports.correct'),
};
const pageSize = 10;

function context(el) {
  const view = forms.get(el.closest('[data-ssh-protection]'));
  checkScope(view?.ctx, el);
  if (!view || !permitted(view.ctx, 'ssh-protection'))
    throw new MessageError(phrase('jail.access'));
  return view;
}

async function load(ctx, el) {
  const wasDialog = !!el.closest('dialog');
  const [status, alerts] = await Promise.all([
    readStatus(ctx),
    panel('ssh-alerts', { node: ctx.node }, ctx.signal),
  ]);
  if (!active(ctx) || !el.isConnected || (wasDialog ? !open(ctx, el) : $('#modal').open)) return;
  show({ ctx, status, alerts }, 0);
}

function show(view, offset) {
  const { ctx, status: s, alerts: a } = view;
  if (!active(ctx)) return;
  const r = s.rules || s.observed;
  const known = s.blocked_known ?? s.writable;
  const ports = s.ssh_ports;
  const legacyMismatch =
    !ports && r?.port && ctx.config?.settings?.port && r.port !== ctx.config.settings.port;
  const recovering = s.protection_recovery || ctx.config?.protection_recovery;
  const canLift = !recovering && known && (s.can_unban ?? s.writable) && s.rules && secure();
  const configured =
    ports?.configured?.join(', ') ||
    (!ports && ctx.config?.settings?.port) ||
    phrase('jail.unverified');
  const suggested = sshPort(ports);
  const correct = canCorrect(ctx, s);
  // A legacy writable jail says nothing about the live SSH listener.
  const matched =
    !recovering &&
    s.port_status === 'match' &&
    suggested !== null &&
    suggested === r?.port &&
    !ports.issue;
  const canWrite = known && s.writable && s.rules && secure() && matched;
  const unknown = phrase('state.no_data');
  const seconds = (value) => (value == null ? unknown : phrase('jobs.seconds', { seconds: value }));
  const blocked = s.blocked || [];
  const page = blocked.slice(offset, offset + pageSize);
  dialog(
    phrase('jail.title', { server: ctx.server }),
    html`<div class="col" data-ssh-protection>
      ${s.port_status === 'mismatch' ? html`<strong class="bad" role="status">${phrase('jail.mismatch')}</strong>` : ''}
      ${!recovering && !matched && s.port_status !== 'mismatch' && (r?.port || s.port_status === 'unknown') ? html`<strong class="gold" role="status">${phrase('jail.unknown')}</strong>` : ''}
      ${facts([
        [
          'Fail2ban',
          !s.installed
            ? phrase('jail.missing')
            : s.running
              ? phrase('status.running')
              : phrase('jail.unresponsive'),
        ],
        [
          phrase('jail.rules'),
          s.jails?.join(', ') || (s.jails_known ? phrase('jail.none') : unknown),
        ],
        [
          ports?.socket ? phrase('jail.socket') : phrase('jail.listening'),
          ports?.listening?.join(', ') || phrase('jail.unverified'),
        ],
        [phrase('jail.configured'), configured],
        [
          phrase('jail.tcp'),
          r?.port
            ? String(r.port) + (r.service_name ? ' · ssh/tcp' : '')
            : phrase('jail.unverified'),
        ],
        [
          phrase('jail.log'),
          s.journal
            ? s.partial
              ? phrase('jail.partial')
              : phrase('jail.available')
            : phrase('jail.unavailable'),
        ],
        [
          phrase('inbox.title'),
          a.settings.enabled
            ? a.settings.external
              ? phrase('ssh_alert.both')
              : phrase('jail.in_panel')
            : phrase('ssh_alert.off'),
        ],
      ])}
      ${
        a.settings.enabled
          ? html`<small
              >${a.unavailable ? phrase('jail.no_reply') : a.checked ? phrase('ssh_alert.checked', { time: stamp(a.checked) }) : phrase('jail.first')}
              ${a.journal === false ? phrase('jail.unreadable') : a.partial ? phrase('jail.incomplete') : ''}
              ${a.gap && Date.now() / 1000 - a.gap < 86400 ? phrase('jail.gap', { time: stamp(a.gap) }) : ''}
              ${a.keys === false ? phrase('ssh_alert.no_expiry') : ''}</small
            >`
          : ''
      }
      ${!secure() ? html`<small class="gold">${phrase('jail.https')}</small>` : ''}
      <div class="actions">
        ${correct ? button('ssh-protection-correct', s.port_sync.preliminary ? phrase('ssh_ports.preview') : actions['sync-port'], { kind: 'primary' }) : ''}
        ${button('ssh-protection-reload', phrase('action.refresh'), { symbol: 'rotate' })}
        ${secure() ? button('ssh-alert-edit', phrase('ssh_alert.title'), { symbol: 'settings' }) : ''}
      </div>
      ${correct && s.port_sync.preliminary ? html`<small>${phrase('ssh_ports.verify_rule')}</small>` : ''}
      ${r?.service_name ? html`<small>${phrase('jail.service', { port: String(r.port) })}</small>` : ''}
      ${matched ? html`<small>${phrase('jail.match')}</small>` : ''}
      ${!ports && r?.port ? html`<p class="gold" role="status">${legacyMismatch ? joinText(phrase('jail.mismatch_legacy'), ' ') : ''}${phrase('jail.upgrade')}</p>` : ''}
      ${s.reason && !correct ? html`<p class="gold break" role="status">${!s.writable && s.jails?.includes('sshd') ? (canLift ? joinText(phrase('jail.only_lift'), ' ') : joinText(phrase('jail.read_only'), ' ')) : ''}${displayFields(s, 'reason').reason}</p>` : ''}
      ${!recovering && s.port_status === 'mismatch' && !correct && s.port_sync ? html`<small class="break">${syncReason(ctx, s) || phrase('ssh_ports.unconfirmed')}</small>` : ''}
      ${
        !recovering && s.port_status === 'mismatch' && !correct && !s.port_sync
          ? html`<div class="col tight break">
              ${
                suggested
                  ? html`<small
                        >${phrase('jail.standard', { path: '/etc/fail2ban/jail.d/sshd.local' })}</small
                      >
                      <pre><code>[sshd]
port = ${suggested}</code></pre>`
                  : html`<small>${phrase('jail.multiple')}</small>`
              }
              <small
                >${phrase('jail.recheck', { command: 'sudo fail2ban-client -t', refresh: phrase('action.refresh') })}</small
              >
            </div>`
          : ''
      }
      ${!s.installed && secure() && permitted(ctx, 'packages') ? button('ssh-install-component', phrase('jail.install'), { id: 'fail2ban' }) : ''}
      ${
        r
          ? html`<details>
              <summary>${phrase('jail.parameters')}</summary>
              ${facts([
                [phrase('jail.retries'), r.maxretry == null ? unknown : number(r.maxretry, 0)],
                [phrase('jail.period'), seconds(r.findtime)],
                [
                  phrase('jail.ban_time'),
                  r.bantime < 0 ? phrase('jail.permanent') : seconds(r.bantime),
                ],
                [phrase('common.action'), r.action || phrase('link.unconfirmed')],
                [
                  phrase('jail.exceptions'),
                  r.ignored ? r.ignored.join(', ') || phrase('common.no') : unknown,
                ],
              ])}
              ${canWrite ? button('ssh-rule-edit', phrase('jail.tighten')) : ''}
            </details>`
          : ''
      }
      ${
        s.jails?.includes('sshd')
          ? html`<div class="spread wrap">
                <h3>
                  ${phrase('jail.bans')}${known ? joinText(' · ', number(blocked.length, 0)) : ''}
                </h3>
                ${canWrite ? button('ssh-ban-edit', phrase('jail.ban_ip')) : ''}
              </div>
              ${!known ? html`<small>${phrase('jail.incomplete_list')}</small>` : ''}
              ${page.length ? html`<small>${phrase('jail.time')}</small>` : known ? html`<small>${phrase('jail.empty')}</small>` : ''}
              ${page.map(
                (row) =>
                  html`<div class="spread wrap">
                    <div class="col">
                      <b class="break">${row.ip}</b>
                      <small
                        >${row.until ? phrase('jail.until', { time: serverWallTime(row.until) }) : row.seconds < 0 ? phrase('jail.permanent') : phrase('jail.unknown_end')}
                        ${row.recent_failures != null ? joinText(' · ', phrase('jail.recent', { count: row.recent_failures })) : ''}</small
                      >
                    </div>
                    ${canLift ? button('ssh-unban-edit', phrase('jail.lift'), { id: row.ip, title: phrase('jail.lift_ip', { ip: row.ip }) }) : ''}
                  </div>`,
              )}
              <div class="actions">
                ${offset ? button('ssh-ban-page', phrase('action.back'), { id: String(Math.max(0, offset - pageSize)) }) : ''}
                ${offset + page.length < blocked.length ? button('ssh-ban-page', phrase('clients.next'), { id: String(offset + page.length) }) : ''}
              </div>`
          : ''
      }
    </div>`,
  );
  forms.set($('#modal [data-ssh-protection]'), view);
}

on('ssh-protection-open', (_, el) => load(current(), el));
on('ssh-protection-reload', (_, el) => load(context(el).ctx, el));
on('ssh-ban-page', (offset, el) => show(context(el), Number(offset)));

on('ssh-alert-edit', (_, el) => {
  const { ctx, alerts } = context(el);
  return configureAlerts(ctx.node, el, (f) => load(ctx, f), alerts);
});
on('ssh-alert-direct', (_, el) => configureAlerts(current().node, el));

// Changing only the jail never accepts a user-supplied target port. The
// executor derives it from the listener again and binds it to this plan.
async function correctPort(ctx, el, status) {
  requireHttps();
  if (!canCorrect(ctx, status)) throw new MessageError(phrase('sshd.changed'));
  const inside = !!el.closest('dialog');
  const request = { action: 'sync-port' };
  const sync = status.port_sync;
  const plan = await call('ssh-protection-plan', request, ctx.signal, ctx.node);
  if (!active(ctx) || !el.isConnected || (inside ? !open(ctx, el) : $('#modal').open)) return;
  const agrees = (row) =>
    row?.action === request.action &&
    row.jail === 'sshd' &&
    row.port === sync.target &&
    row.before === sync.current &&
    row.source === sync.source &&
    row.method === sync.action &&
    Number.isSafeInteger(row.prepared) &&
    row.prepared === plan.prepared &&
    typeof row.plan === 'string' &&
    !!row.plan &&
    row.plan === plan.plan;
  if (ctx.protection !== status || !agrees(plan) || !plan.impact)
    throw new MessageError(phrase('sshd.changed'));
  let submitted = false;
  step(
    ctx,
    actions[request.action],
    html`
      ${protectionChange({ ...plan, action: plan.method })}
      <p>${displayFields(plan, 'impact').impact}</p>
      <small>${phrase('jail.plan')}</small>
      <label class="row ssh-check">
        <input type="checkbox" name="verified" required />
        ${phrase('jail.verified')}
      </label>
    `,
    actions[request.action],
    async (data, f) => {
      if (!data.verified || !open(ctx, f) || submitted) return;
      submitted = true;
      let accepted = false;
      try {
        const receipt = await mutate(
          'ssh-protection-apply',
          {
            ...request,
            plan: plan.plan,
            prepared: plan.prepared,
            verified_access: true,
            confirm: true,
          },
          ctx.node,
        );
        accepted = receipt.applied === true && agrees(receipt);
      } catch (e) {
        if (e.status && e.status < 500 && !e.unknownOutcome) {
          if (open(ctx, f)) close();
          if (active(ctx)) readStatus(ctx).catch(() => {});
          throw e;
        }
      }
      if (!active(ctx)) return;
      // Do not retry an uncertain write. A subsequent status alone does
      // not prove that this particular operation committed.
      if (open(ctx, f)) close();
      const after = await readStatus(ctx).catch(() => null);
      if (!active(ctx)) return;
      const matched =
        !after?.protection_recovery &&
        after?.port_status === 'match' &&
        sshPort(after.ssh_ports) === plan.port &&
        after.rules?.port === plan.port &&
        after.rules.action === plan.method;
      toast(phrase(accepted && matched ? 'jail.applied' : 'ssh_ports.reconcile'));
    },
  );
}
on('ssh-protection-fix', (_, el) => {
  const ctx = current();
  return correctPort(ctx, el, ctx.protection);
});
on('ssh-protection-correct', (_, el) => {
  const { ctx, status } = context(el);
  return correctPort(ctx, el, status);
});

async function preview(ctx, el, request) {
  requireHttps();
  checkScope(ctx, el);
  const plan = await call('ssh-protection-plan', request, ctx.signal, ctx.node);
  if (!open(ctx, el)) return;
  step(
    ctx,
    actions[request.action],
    html`
      ${facts([
        [phrase('jail.rule'), 'sshd · TCP ' + plan.port],
        ...(plan.ip
          ? [[phrase('jail.address'), plan.ip]]
          : [[rules[plan.field], joinText(number(plan.before, 0), ' → ', number(plan.value, 0))]]),
      ])}
      <p>${displayFields(plan, 'impact').impact}</p>
      <small>${phrase('jail.plan')}</small>
      <label class="row ssh-check"
        ><input type="checkbox" name="verified" required />${phrase('jail.verified')}</label
      >
    `,
    actions[request.action],
    async (data, f) => {
      if (!open(ctx, f) || !data.verified) return;
      const receipt = await mutate(
        'ssh-protection-apply',
        {
          ...request,
          plan: plan.plan,
          prepared: plan.prepared,
          verified_access: true,
          confirm: true,
        },
        ctx.node,
      );
      if (!open(ctx, f)) return;
      if (!receipt.applied) throw new MessageError(phrase('jail.verify'));
      toast(phrase('jail.applied'));
      await load(ctx, f);
    },
  );
}

on('ssh-unban-edit', (ip, el) => preview(context(el).ctx, el, { action: 'unban', ip }));
on('ssh-ban-edit', (_, el) => {
  requireHttps();
  const { ctx } = context(el);
  step(
    ctx,
    phrase('jail.ssh_ip'),
    html`
      ${field('ip', phrase('jail.external_ip'), '', { required: true, placeholder: phrase('jail.family'), maxLength: 45 })}
      <small>${phrase('jail.impact')}</small>
    `,
    phrase('jail.review'),
    (data, f) => preview(ctx, f, { action: 'ban', ip: data.ip.trim() }),
  );
});
on('ssh-rule-edit', (_, el) => {
  requireHttps();
  const { ctx, status } = context(el);
  step(
    ctx,
    phrase('jail.strengthen'),
    html`
      ${select(
        'field',
        phrase('jail.parameter'),
        Object.entries(rules).map(([id, title]) => [
          id,
          phrase('jail.current', { name: title, value: status.rules[id] }),
        ]),
        'maxretry',
      )}
      ${field('value', phrase('jail.new_value'), '', { type: 'number', min: 1, max: 86400, required: true })}
      <small>${phrase('jail.bounds')}</small>
    `,
    phrase('jail.review'),
    (data, f) => preview(ctx, f, { action: 'rule', field: data.field, value: Number(data.value) }),
  );
});
