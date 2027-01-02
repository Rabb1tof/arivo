import {
  eventCaption,
  displayFields,
  phrase,
  MessageError,
  setText,
  joinText,
  errorText,
} from './language.js';
import {
  $,
  html,
  paint,
  field,
  select,
  toggle,
  facts,
  card,
  button,
  primary,
  on,
  onChange,
  close,
  toast,
  stamp,
  dialog,
} from './components.js';
import { call, mutate, refresh, go } from './client.js';
import { accessIssue, accessNote, accessNode } from './server-access.js';
import { followPort, protectionChange } from './ssh-ports.js';
let continueKey;
import {
  active,
  current,
  permitted,
  step,
  secure,
  requireHttps,
  open,
  connection,
  ipAddress,
  localPort,
} from './ssh-screen.js';

const rootModes = {
  no: phrase('sshd.denied'),
  yes: phrase('sshd.allowed'),
  'prohibit-password': phrase('sshd.key_only'),
  'forced-commands-only': phrase('sshd.forced'),
};
const factorNames = {
  totp: phrase('sshd.totp'),
  'security-key': phrase('sshd.hardware'),
  off: phrase('sshd.mfa_off'),
};
const adminList = (ctx, general = false) =>
  (ctx.config?.users || [])
    .filter(
      (v) =>
        v.allowed &&
        !v.mfa &&
        ((v.uid !== 0 && v.admin) ||
          (general && ctx.config.root_admin && v.uid === 0 && v.name === 'root')) &&
        ((v.key && v.verified) || (general && ctx.config.can_draft)),
    )
    .sort(
      (a, b) =>
        Number(!!b.verified) - Number(!!a.verified) || Number(a.uid === 0) - Number(b.uid === 0),
    );
const notice = phrase('sshd.notice');
function admins(ctx, skip, password = ctx.config.settings?.publickey === false, preferred) {
  if (password) {
    const choices = adminList(ctx, true)
      .filter((u) => u.uid !== 0 && u.admin && u.password && u.name !== skip)
      .sort((a, b) => Number(!!b.password_verified) - Number(!!a.password_verified));
    if (!ctx.config.settings.password)
      return html`<p class="gold">${phrase('sshd.first_password')}</p>`;
    if (!choices.length) return html`<p class="gold">${phrase('sshd.other_way')}</p>`;
    return html`${select(
        'admin',
        phrase('sshd.verify_user'),
        choices.map((u) => [
          u.name,
          phrase(u.password_verified ? 'sshd.password_verified' : 'sshd.password_needed', {
            user: u.name,
          }),
        ]),
        preferred,
      )} <small>${phrase('sshd.password_test')}</small>`;
  }
  const users = adminList(ctx, !skip).filter((u) => u.name !== skip);
  if (!users.length) throw new MessageError(joinText(phrase('sshd.backup'), ' ', notice));
  return html`${select(
      'admin',
      phrase('sshd.verify_user'),
      users.map((u) => [u.name, u.verified ? u.name : phrase('sshd.key_needed', { user: u.name })]),
      preferred,
    )} <small>${phrase('sshd.key_test')}</small>`;
}
const displayLines = (row, name) =>
  (row[name] || []).map(
    (text, index) => eventCaption({ presentation: row.labels?.[name]?.[index] }) || text,
  );
const seconds = (v) => Math.max(0, Math.ceil(v));
function countdown(s) {
  const n = seconds(s);
  return Math.floor(n / 60) + ':' + String(n % 60).padStart(2, '0');
}
function pending(ctx, p) {
  const mfa = p.kind === 'mfa';
  return html`<section
    class="card pad col ssh-pending"
    id="ssh-pending"
    aria-label="${phrase('sshd.pending')}"
  >
    <div class="spread wrap">
      <h2>${phrase('sshd.test')}</h2>
      <b class="gold" data-timer>${countdown(p.seconds_left)}</b>
    </div>
    <p class="break">${p.summary}</p>
    ${p.protection ? html`${protectionChange(p.protection)}<small>${phrase('ssh_ports.rollback')}</small>` : ''}
    <p>${phrase(p.verify_password ? 'sshd.proof_password' : 'sshd.proof_key')}</p>
    ${connection(ctx, p.verify_user)}
    ${mfa ? html`<p>${phrase('sshd.proof_mfa', { user: p.user })}</p>` : ''}
    <div data-verification aria-live="polite"></div>
    <div class="actions">
      ${button('ssh-accept', phrase('sshd.save'), { kind: 'primary', disabled: !p.verified || !secure() })}
      ${button('ssh-check-now', phrase('sshd.check'), { symbol: 'rotate' })}
      ${button('ssh-restore', phrase('sshd.restore'), { kind: 'danger' })}
    </div>
  </section>`;
}

function observation(o) {
  const flag = (v) =>
    v == null ? phrase('state.no_data') : v ? phrase('audit.enabled') : phrase('sshd.disabled');
  return html`<div class="col" data-ssh-observed>
    ${facts([
      [phrase('sshd.config_port'), o.ports?.join(', ') || phrase('state.no_data')],
      [phrase('clients.keys'), flag(o.publickey)],
      [phrase('sshd.passwords'), flag(o.password)],
      [phrase('sshd.interactive'), flag(o.interactive)],
      [phrase('ssh_alert.root'), rootModes[o.root] || phrase('state.no_data')],
    ])}
    ${
      o.methods && o.methods !== 'any'
        ? html`<div class="col">
            <strong>${phrase('sshd.conditions')}</strong>
            <code class="break">${o.methods}</code>
            <small>${phrase('sshd.methods')}</small>
          </div>`
        : ''
    }
    <small
      >${phrase('sshd.observation', { command: 'sshd -T', action: phrase('terminal.review') })}</small
    >
  </div>`;
}

export function policyCard(ctx) {
  if (!ctx.owner) return '';
  const c = ctx.config;
  if (c?.pending) return pending(ctx, c.pending);
  if (!permitted(ctx, 'ssh-admin')) {
    if (ctx.user) return '';
    const node = accessNode(ctx.node);
    const issue = accessIssue('ssh-admin', { node });
    return html`<section class="card pad col">
      <h2>${phrase('sshd.settings')}</h2>
      <small>${phrase('sshd.permission')}</small>
      ${issue ? accessNote(issue, { open: true }) : html`<p class="break">${phrase('sshd.permissions', { server: ctx.server })}</p>`}
      ${issue?.kind === 'policy' ? accessNote(accessIssue('ssh', { node })) : ''}
    </section>`;
  }
  if (!c?.settings)
    return html`<div role="status" class="card pad col">
      ${c?.last?.notice ? html`<p class="warn">${c.last.notice}</p>` : ''}
      <b>${c?.observed ? phrase('sshd.read_only') : phrase('sshd.unavailable')}</b>
      <span class="break">${c?.reason || ctx.error || phrase('sshd.service')}</span>
      ${c?.observed ? observation(c.observed) : ''}
      <div class="actions">${button('ssh-reload', phrase('clients.retry'))}</div>
    </div>`;
  const s = c.settings;
  const canWrite = c.editable && secure();
  const canDraft = (c.can_draft || c.editable) && secure();
  const recent = c.last && Date.now() / 1000 - c.last.at < 86400;
  const details = html`<div class="col">
    ${
      !ctx.user
        ? html`<div class="ssh-stats">
            ${[
              [
                phrase('sshd.key'),
                s.publickey === false ? phrase('sshd.forbidden') : phrase('access.granted'),
              ],
              [
                phrase('sshd.default_password'),
                s.key_only
                  ? phrase('sshd.key_only')
                  : s.password
                    ? phrase('sshd.allowed')
                    : phrase('sshd.denied'),
              ],
              [
                phrase('ssh_alert.root'),
                s.publickey === false && s.root === 'prohibit-password'
                  ? phrase('sshd.locked')
                  : rootModes[s.root] || s.root,
              ],
            ].map(([label, v]) => html`<div><small>${label}</small><b>${v}</b></div>`)}
          </div>`
        : ''
    }
    ${recent ? html`<p class="small break" role="status">${c.last.state === 'confirmed' ? phrase('sshd.saved') : c.last.state === 'expired' ? phrase('sshd.expired') : phrase('sshd.reverted')} · ${stamp(c.last.at)} · ${c.last.summary}</p>` : ''}
    ${recent && c.last.notice ? html`<p class="warn">${c.last.notice}</p>` : ''}
    ${ctx.error ? html`<p class="warn">${ctx.error}</p>` : ''}
    ${s.key_only ? html`<p class="small break">${phrase('sshd.key_requirement')} ${c.auth_controls ? phrase('sshd.enable_instructions') : phrase('sshd.upgrade')} ${phrase('sshd.separate')}</p>` : ''}
    ${!s.key_only && !c.auth_controls ? html`<small>${phrase('sshd.controls')}</small>` : ''}
    ${!secure() ? html`<small class="warn">${phrase('sshd.https')}</small>` : ''}
    ${s.publickey === false ? html`<small>${phrase('sshd.keys_off')}</small>` : c.timed_keys === false ? html`<small>${phrase('sshd.timed_keys')}</small>` : !s.managed_keys ? html`<p>${phrase('sshd.key_source')}</p>` : ''}
    ${!c.editable ? html`<small>${c.reason || notice}</small>` : ''}
    <details>
      <summary>${phrase('sshd.verification')}</summary>
      ${displayLines(c, 'diagnostics').map((line) => html`<p class="small break">${line}</p>`)}
      <small>${phrase('sshd.outside')}</small>
    </details>
  </div>`;
  if (
    ctx.user &&
    ((s.managed_keys && c.editable) || (!s.managed_keys && (c.editable || c.prepare_root))) &&
    ctx.info?.login &&
    ctx.info.uid >= 1000 &&
    !ctx.error
  )
    return '';
  return card(
    'OpenSSH',
    details,
    html`<div class="actions">
      ${s.publickey !== false && c.timed_keys !== false && !s.managed_keys && (canWrite || (c.prepare_root && secure())) ? primary('ssh-policy', phrase('sshd.prepare'), 'terminal', 'prepare') : ''}
      ${canDraft || c.can_draft === false ? button('ssh-policy', phrase('sshd.configure'), { disabled: !canDraft }) : ''}
      ${button('ssh-reload', phrase('sshd.check_config'), { symbol: 'rotate', title: phrase('sshd.reload') })}
    </div>`,
  );
}

export function watchPolicy(ctx) {
  const p = ctx.config?.pending;
  const box = $('#ssh-pending');
  if (!box || !p) return;
  let deadline = performance.now() + p.seconds_left * 1000;
  let fetching = false;
  const reflect = (item) => {
    ctx.confirmed = !!item.verified;
    box.querySelector('[data-action=ssh-accept]').disabled = !item.verified || !secure();
    const status = box.querySelector('[data-verification]');
    setText(
      status,
      item.verified ? phrase('sshd.verified') : item.reason || phrase('sshd.waiting'),
    );
    status.classList.toggle('good', !!item.verified);
  };
  reflect(p);
  const poll = async () => {
    if (!active(ctx) || fetching || ctx.saving || document.hidden) return;
    fetching = true;
    try {
      const data = await call('ssh-config', {}, ctx.signal, ctx.node);
      if (!active(ctx) || ctx.saving) return;
      if (data.pending?.ticket !== p.ticket) {
        refresh();
        return;
      }
      deadline = Math.min(deadline, performance.now() + data.pending.seconds_left * 1000);
      reflect(displayFields(data.pending, 'reason'));
    } catch (e) {
      if (active(ctx))
        reflect({
          reason: joinText(phrase('sshd.no_data'), ' ', errorText(e)),
        });
    } finally {
      fetching = false;
    }
  };
  ctx.poll = poll;
  const timer = setInterval(() => {
    if (!active(ctx)) return;
    const left = seconds((deadline - performance.now()) / 1000);
    setText(
      box.querySelector('[data-timer]'),
      left
        ? phrase('sshd.countdown', { remaining: countdown(left) })
        : phrase('sshd.check_rollback'),
    );
    if (!left) box.querySelector('[data-action=ssh-accept]').disabled = true;
  }, 1000);
  const interval = setInterval(poll, 5000);
  return () => {
    clearInterval(timer);
    clearInterval(interval);
  };
}
on('ssh-check-now', () => current().poll?.());
async function finish(confirm) {
  const ctx = current(),
    p = ctx.config?.pending;
  if (!p || ctx.saving) return;
  if (confirm) {
    requireHttps();
    if (!ctx.confirmed) throw new MessageError(phrase('sshd.confirm_required'));
  }
  ctx.saving = true;
  const el = $('#ssh-pending');
  const buttons = el.querySelectorAll('button');
  buttons.forEach((b) => (b.disabled = true));
  try {
    const reply = await mutate(
      (p.kind === 'mfa' ? 'ssh-mfa' : 'ssh-config') + (confirm ? '-confirm' : '-revert'),
      { ticket: p.ticket, ...(confirm ? { confirm: true } : {}) },
      ctx.node,
    );
    if (!active(ctx)) return;
    if (reply.pending || (confirm && reply.last?.state !== 'confirmed'))
      throw new MessageError(phrase('sshd.refresh'));
    toast(confirm ? phrase('sshd.confirmed') : phrase('sshd.restored'));
    const resume =
      confirm &&
      ctx.user &&
      continueKey?.ticket === p.ticket &&
      continueKey?.node === ctx.node &&
      continueKey?.user === ctx.user;
    continueKey = null;
    if (resume) return go('ssh-users', ctx.user, 'add-key');
    refresh();
  } catch (e) {
    if (!active(ctx)) return;
    if (!e.status || e.status >= 500 || e.unknownOutcome) {
      refresh();
      toast(phrase('sshd.no_response'));
      return;
    }
    throw e;
  } finally {
    ctx.saving = false;
    buttons.forEach((b) => (b.disabled = false));
    if (active(ctx))
      el.querySelector('[data-action=ssh-accept]').disabled = !ctx.confirmed || !secure();
  }
}
on('ssh-accept', () => finish(true));
on('ssh-restore', () => finish(false));

async function review(ctx, f, payload, mfa = false) {
  requireHttps();
  const prefix = mfa ? 'ssh-mfa' : 'ssh-config';
  const sync = payload.sync_protection && followPort(ctx).sync;
  if (payload.sync_protection && !sync) throw new MessageError(phrase('sshd.changed'));
  const review = await call(prefix + '-plan', payload, ctx.signal, ctx.node);
  if (!open(ctx, f)) return;
  const port = payload.changes?.port;
  const network = review.port_change;
  const agrees = (row) =>
    sync
      ? row?.port === port &&
        row.before === sync.current &&
        row.source === sync.source &&
        row.action === sync.action
      : row == null;
  if (
    !review.plan ||
    !agrees(network?.protection) ||
    (port != null && review.after?.port !== port) ||
    (network != null &&
      (port == null ||
        network.port !== port ||
        !ctx.config.port_source ||
        network.source !== ctx.config.port_source ||
        network.socket !== ctx.config.socket ||
        (network.socket_source ?? null) !== (ctx.config.socket_source ?? null) ||
        typeof network.manual_firewall !== 'boolean')) ||
    (port != null && ctx.config.port_source && !network) ||
    !review.changes?.length ||
    review.verify_user !== payload.verify_user ||
    (!mfa &&
      ctx.config.auth_controls &&
      (review.verify_password !==
        (ctx.config.settings.publickey === false || payload.changes.publickey === false) ||
        ['password', 'publickey', 'key_only'].some(
          (key) =>
            Object.hasOwn(payload.changes, key) && review.after?.[key] !== payload.changes[key],
        ))) ||
    (mfa && (review.user !== payload.user || review.method !== payload.method)) ||
    (!mfa &&
      Object.keys(payload.changes).some(
        (key) => JSON.stringify(review.before?.[key]) !== JSON.stringify(ctx.config.settings[key]),
      ))
  )
    throw new MessageError(phrase('sshd.changed'));
  step(
    ctx,
    phrase('sshd.review'),
    html`
      <ul class="ssh-changes">
        ${displayLines(review, 'changes').map((v) => html`<li>${v}</li>`)}
      </ul>
      ${displayLines(review, 'warnings').map((v) => html`<small class="break">${v}</small>`)}
      ${network?.protection ? html`${protectionChange(network.protection)}<small>${phrase('ssh_ports.rollback')}</small>` : ''}
      ${network ? html`<label class="row ssh-check"><input type="checkbox" required name="network" />${phrase('sshd.check_network', { port: String(port) })}</label>` : ''}
      <label class="row ssh-check"
        ><input
          type="checkbox"
          required
          name="keep"
        />${phrase(review.verify_password ? 'sshd.keep_password' : 'sshd.keep_key', { user: payload.verify_user })}</label
      >
    `,
    phrase('sshd.apply'),
    async (d, el, status) => {
      if (!d.keep || (network && !d.network) || !open(ctx, el)) return;
      setText(status, phrase('sshd.starting'));
      try {
        const res = await mutate(
          prefix + '-apply',
          {
            ...payload,
            plan: review.plan,
            confirm: true,
            ...(network ? { verified_network: true } : {}),
          },
          ctx.node,
        );
        if (!active(ctx)) return;
        if (!res.pending || !agrees(res.pending.protection))
          throw new MessageError(phrase('sshd.not_confirmed'));
        if (ctx.user && payload.changes?.managed_keys && res.pending.ticket)
          continueKey = { node: ctx.node, user: ctx.user, ticket: res.pending.ticket };
        if (open(ctx, el)) close();
        refresh();
      } catch (e) {
        if (!active(ctx)) return;
        if (!e.status || e.status >= 500 || e.unknownOutcome) {
          if (open(ctx, el)) close();
          refresh();
          toast(phrase('sshd.disconnected'));
          return;
        }
        throw e;
      }
    },
  );
}
const parsedList = (value) => [...new Set(value.split(/[,\s]+/).filter(Boolean))].sort();
const filters = [
  ['allow_users', phrase('sshd.allow_users')],
  ['deny_users', phrase('sshd.deny_users')],
  ['allow_groups', phrase('sshd.allow_groups')],
  ['deny_groups', phrase('sshd.deny_groups')],
];
function loginMethods(c, s) {
  const choices = [
    ['no', phrase('sshd.deny')],
    ['yes', phrase('action.allow')],
  ];
  return html`
    ${
      c.auth_controls
        ? html`${select('publickey', phrase('sshd.by_key'), choices, s.publickey ? 'yes' : 'no', 'ssh-login-method')}
            <small>${phrase('sshd.key_scope')}</small>`
        : ''
    }
    ${
      !s.key_only || c.auth_controls
        ? html` ${select('password', phrase('sshd.by_password'), choices, s.password ? 'yes' : 'no', 'ssh-login-method')}
            <small>${phrase('sshd.password_scope')}</small>
            ${
              s.key_only
                ? html`<div data-ssh-methods-consent hidden>
                    <label class="row ssh-check"
                      ><input
                        name="replaceRequirement"
                        type="checkbox"
                      />${phrase('sshd.replace')}</label
                    >
                    <small>${phrase('sshd.root_password')}</small>
                  </div>`
                : ''
            }
            <small class="gold" data-ssh-method-warning hidden></small>`
        : html`<p>${phrase('sshd.manual')}</p>`
    }
  `;
}

onChange('ssh-login-method', (_, input) => {
  const ctx = current(),
    f = input.form;
  if (!open(ctx, f)) return;
  const s = ctx.config.settings;
  const password = f.elements.password?.value === 'yes';
  const keys = f.elements.publickey?.value !== 'no';
  const consent = f.querySelector('[data-ssh-methods-consent]');
  if (consent) {
    consent.hidden = !password;
    if (!password) f.elements.replaceRequirement.checked = false;
  }
  const warning = f.querySelector('[data-ssh-method-warning]');
  const changeKeys = keys !== (s.publickey !== false);
  let reason = '';
  if (!password && !keys) reason = phrase('sshd.last_method');
  else if (changeKeys && password !== s.password) reason = phrase('sshd.verify_first');
  else if (!keys && ctx.config.users.some((u) => u.mfa)) reason = phrase('sshd.needs_key');
  else if (!keys && !s.password) reason = phrase('sshd.test_password');
  if (warning) {
    setText(warning, reason);
    warning.hidden = !reason;
  }
  if (input.name === 'publickey') {
    const holder = f.querySelector('[data-ssh-proof]');
    paint(holder, admins(ctx, undefined, !keys || s.publickey === false, f.elements.admin?.value));
  }
  f.querySelector('[type=submit]').disabled = !!reason || !f.elements.admin;
});
function portFields(ctx) {
  const c = ctx.config;
  const port = c.settings.port;
  if (!c.port_editable)
    return html`<div>
      <b>${phrase('sshd.tcp')} · ${port}</b>
      <p class="break">${c.port_reason || phrase('sshd.port_unknown')}</p>
    </div>`;
  return html` ${field('port', phrase('sshd.tcp'), port, { type: 'number', min: 1, max: 65535, required: true })}
    ${c.port_source ? html`<small class="break">${phrase(c.socket ? 'sshd.socket_file' : 'sshd.file', { path: c.port_source })}</small>` : ''}
    ${c.socket_source ? html`<small class="break">${phrase('ssh_ports.override')} · ${c.socket_source}</small>` : ''}
    <div data-ssh-follow aria-live="polite" hidden>${followFields(ctx)}</div>`;
}
function followFields(ctx) {
  const { sync, reason } = followPort(ctx);
  return html` ${
      sync
        ? html`<label class="row ssh-check">
              <input type="checkbox" name="sync" />
              ${phrase('ssh_ports.follow')}
            </label>
            <small>${phrase('ssh_ports.rule_port')} ${sync.current}</small>
            ${sync.preliminary ? html`<small>${phrase('ssh_ports.verify_rule')}</small>` : ''}`
        : html`<p class="small break">${reason}</p>`
    }
    <small class="break">${phrase('ssh_ports.separate')}</small>`;
}
document.addEventListener('input', (e) => {
  if (e.target.name !== 'port') return;
  const f = e.target.form;
  const follow = f?.querySelector('[data-ssh-follow]');
  if (!follow) return;
  follow.hidden = Number(e.target.value) === current().config.settings.port;
  if (follow.hidden && f.elements.sync) f.elements.sync.checked = false;
});
export function editSsh(id) {
  const ctx = current();
  requireHttps();
  const { settings: s, port_editable } = ctx.config;
  const setup = id === 'prepare';
  const portOnly = id === 'port';
  if (portOnly && !port_editable) throw new MessageError(phrase('sshd.check_first'));
  if (setup && ctx.config.timed_keys === false)
    throw new MessageError(phrase('sshd.timed_requires'));
  const bootstrap = setup && ctx.config.prepare_root && !s?.managed_keys;
  if ((!ctx.config.editable && !bootstrap && !ctx.config.can_draft) || ctx.config.pending || !s)
    throw new MessageError(phrase('sshd.check_first'));
  const modes = [
    ['no', rootModes.no],
    ['prohibit-password', rootModes['prohibit-password']],
  ];
  if (!modes.some(([v]) => v === s.root))
    modes.unshift([s.root, phrase('sshd.keep', { mode: rootModes[s.root] || s.root })]);
  step(
    ctx,
    setup
      ? phrase('sshd.prepare_keys')
      : portOnly
        ? phrase('ssh_ports.edit')
        : phrase('sshd.configure'),
    html` ${
      setup
        ? html`<p>${phrase('sshd.first_key')}</p>`
        : portOnly
          ? html`${!ctx.config.editable ? html`<small class="gold">${ctx.config.reason}</small>` : ''}
            ${ctx.config.root_admin ? html`<small>${phrase('sshd.root_admin')}</small>` : ''}
            ${portFields(ctx)}`
          : html` ${!ctx.config.editable ? html`<small class="gold">${ctx.config.reason}</small>` : ''}
              ${ctx.config.root_admin ? html`<small>${phrase('sshd.root_admin')}</small>` : ''}
              ${s.publickey !== false && ctx.config.timed_keys !== false && !s.managed_keys && !ctx.config.root_admin ? toggle('managed', phrase('sshd.enable_keys'), false) : ''}
              ${loginMethods(ctx.config, s)}
              ${select(
                'root',
                phrase('ssh_alert.root'),
                modes.filter(
                  ([k]) =>
                    (s.root !== 'forced-commands-only' && !(s.key_only && s.root === 'no')) ||
                    k !== 'prohibit-password',
                ),
                s.root,
              )}
              ${portFields(ctx)}
              <details>
                <summary>${phrase('sshd.filters')}</summary>
                <p>${phrase('sshd.filters_hint')}</p>
                <div class="col">
                  ${filters.map(([name, label]) => field(name, label, s[name].join(', '), { maxLength: 2048 }))}
                </div>
              </details>`
    }
    ${
      bootstrap
        ? html`<p>${phrase('sshd.bootstrap')}</p>`
        : html`<div class="col" data-ssh-proof>${admins(ctx)}</div>`
    }`,
    phrase('unit.review'),
    (d, f) => {
      const changes = {};
      if (setup || d.managed) changes.managed_keys = true;
      if (!setup && port_editable && Number(d.port) !== s.port) changes.port = Number(d.port);
      if (!setup && !portOnly) {
        if ((!s.key_only || ctx.config.auth_controls) && s.password !== (d.password === 'yes')) {
          changes.password = d.password === 'yes';
          if (s.key_only) {
            if (!d.replaceRequirement) throw new MessageError(phrase('sshd.replace_required'));
            changes.key_only = false;
          }
        }
        if (ctx.config.auth_controls && s.publickey !== (d.publickey === 'yes'))
          changes.publickey = d.publickey === 'yes';
        if (s.root !== d.root) changes.root = d.root;
        for (const [key] of filters) {
          const names = parsedList(d[key]);
          if (JSON.stringify([...s[key]].sort()) !== JSON.stringify(names)) changes[key] = names;
        }
      }
      if (!Object.keys(changes).length) throw new MessageError(phrase('sshd.no_changes'));
      if (!bootstrap && !d.admin) throw new MessageError(phrase('sshd.verify_backup'));
      if (Object.hasOwn(changes, 'publickey') && Object.keys(changes).length !== 1)
        throw new MessageError(phrase('sshd.key_separate'));
      if (changes.password && d.root === 'yes' && !s.password)
        throw new MessageError(phrase('sshd.root_key'));
      return review(ctx, f, {
        verify_user: bootstrap ? 'root' : d.admin,
        changes,
        ...(changes.port && d.sync ? { sync_protection: true } : {}),
      });
    },
  );
}
function openPolicy(id) {
  const ctx = current();
  editSsh(id);
  const follow = $('#modal [data-ssh-follow]');
  if (!follow || !ctx.protectionRead) return;
  const update = () => {
    if (open(ctx, follow)) paint(follow, followFields(ctx));
  };
  // Keep the entire SSH form usable while Fail2ban is still responding.
  void ctx.protectionRead.then(update, update);
}
on('ssh-policy', openPolicy);
on('ssh-port', () => openPolicy('port'));

on('ssh-user-policy', () => {
  const ctx = current();
  requireHttps();
  const s = ctx.config.settings,
    map = s.password_users;
  const original = Object.hasOwn(map, ctx.user) ? String(map[ctx.user]) : 'inherit';
  step(
    ctx,
    phrase('sshd.password'),
    html` ${select(
        'mode',
        phrase('sshd.user_only', { user: ctx.user }),
        [
          ['inherit', phrase(s.password ? 'sshd.inherit_allowed' : 'sshd.inherit_denied')],
          ['false', phrase('sshd.deny')],
          ['true', phrase('action.allow')],
        ],
        original,
      )}
      <small>${phrase('sshd.user_hint')}</small>
      ${admins(ctx)}`,
    phrase('unit.review'),
    (d, f) => {
      if (original === d.mode) throw new MessageError(phrase('sshd.no_changes'));
      const rules = { ...map };
      if (d.mode === 'inherit') delete rules[ctx.user];
      else rules[ctx.user] = d.mode === 'true';
      return review(ctx, f, { verify_user: d.admin, changes: { password_users: rules } });
    },
  );
});

on('ssh-factor', () => {
  const ctx = current();
  requireHttps();
  const c = ctx.config;
  const u = c.users.find((v) => v.name === ctx.user);
  const methods = u.mfa ? ['off'] : ['totp', 'security-key'];
  const canConfirm = adminList(ctx).some((v) => v.name !== ctx.user);
  step(
    ctx,
    phrase('grant.ssh_mfa'),
    html` <p>${phrase('sshd.mfa_proof')}</p>
      ${
        !u.mfa
          ? html`<p>${phrase('sshd.totp_needs')}</p>
              ${
                !c.totp_available
                  ? html`<p class="warn">${c.totp_reason}</p>
                      ${button('ssh-install-component', phrase('sshd.install'), { id: 'libpam-google-authenticator' })}`
                  : ''
              }
              ${c.totp_available && !u.totp_ready ? html`<small>${phrase('sshd.command', { user: u.name })}</small><code class="break">${c.mfa_setup?.command}</code>` : ''}
              <small>${phrase('sshd.fido')}</small>`
          : html`<p>
              ${phrase('sshd.remove_factor', { method: factorNames[u.mfa] || u.mfa, user: u.name })}
            </p>`
      }
      ${u.mfa_reason ? html`<small class="warn">${u.mfa_reason}</small>` : ''}
      ${select(
        'method',
        phrase('sshd.method'),
        methods.map((key) => [key, factorNames[key]]),
      )}
      ${canConfirm ? admins(ctx, ctx.user) : html`<p class="warn">${notice}</p>`}
      ${button('ssh-reload', phrase('sshd.recheck'))}`,
    canConfirm ? phrase('unit.review') : '',
    (d, f) => review(ctx, f, { user: ctx.user, method: d.method, verify_user: d.admin }, true),
  );
});

on('ssh-diagnose', (intent) => {
  const ctx = current();
  const client = ipAddress(ctx.config?.client_ip);
  const number = localPort(ctx);
  const origin = intent === 'terminal' || !client ? 'terminal' : 'mine';
  const form = step(
    ctx,
    phrase('terminal.review'),
    html`
      <p>${phrase('sshd.check_rules')}</p>
      ${select(
        'source',
        phrase('sshd.client_source'),
        [
          ...(client ? [['mine', phrase('sshd.mine', { address: client })]] : []),
          ['terminal', phrase('sshd.from_terminal')],
          ['other', phrase('sshd.other_ip')],
        ],
        origin,
      )}
      <small data-origin-help></small>
      <div data-client-field>
        ${field('address', phrase('sshd.client_ip'), '', { required: true, placeholder: '192.0.2.12' })}
      </div>
      ${field('port', phrase('sshd.server_port'), number, { type: 'number', min: 1, max: 65535, required: true, placeholder: phrase('sshd.specify_port') })}
      <details data-local-field>
        <summary>${phrase('sshd.destination')}</summary>
        ${field('local', phrase('sshd.server_ip'), '', { placeholder: phrase('sshd.local_address') })}
        <small>${phrase('sshd.local_hint')}</small>
      </details>
    `,
    phrase('sshd.check_action'),
    async (d, f) => {
      const address =
        d.source === 'mine' ? client : d.source === 'terminal' ? '127.0.0.1' : ipAddress(d.address);
      const local = d.source === 'terminal' ? '127.0.0.1' : d.local?.trim();
      if (!address || (local && !ipAddress(local))) throw new MessageError(phrase('sshd.bad_ip'));
      const reply = await call(
        'ssh-diagnose',
        {
          user: ctx.user,
          address,
          port: Number(d.port),
          local_address: local || null,
        },
        ctx.signal,
        ctx.node,
      );
      if (!open(ctx, f)) return;
      dialog(
        phrase('sshd.check_user', { user: ctx.user }),
        html`<div class="col">
          <b class="break">${reply.address} → ${ctx.server} · ${reply.port}</b>
          ${facts([
            [phrase('sshd.key'), reply.key ? phrase('access.granted') : phrase('sshd.forbidden')],
            [
              phrase('sshd.with_password'),
              reply.password ? phrase('access.granted') : phrase('sshd.forbidden'),
            ],
            [
              phrase('sshd.interactive'),
              reply.interactive ? phrase('sshd.permitted') : phrase('sshd.off'),
            ],
          ])}
          ${reply.findings.length ? reply.findings.map((row) => html`<p class="${row.state === 'blocked' ? 'warn' : ''}">${displayFields(row, 'message').message}</p>`) : html`<p>${phrase('sshd.no_denials')}</p>`}
          ${reply.requirements && reply.requirements !== 'any' ? html`<code class="break">${reply.requirements}</code>` : ''}
          <h3>${phrase('sshd.events')}</h3>
          ${
            reply.events?.length
              ? reply.events.map(
                  (v) =>
                    html`<small
                      >${stamp(v.time)} · ${displayFields(v, 'method').method} ·
                      ${displayFields(v, 'reason').reason}</small
                    >`,
                )
              : html`<small
                  >${reply.events ? phrase('sshd.no_events') : phrase('sshd.no_log')}</small
                >`
          }
          <small>${phrase('sshd.limits')}</small>
          ${button('ssh-diagnose', phrase('sshd.other'))}
        </div>`,
      );
    },
  );
  const choose = () => {
    const source = form.elements.source.value;
    setText(
      form.querySelector('[data-origin-help]'),
      {
        mine: phrase('sshd.my_hint'),
        terminal: phrase('sshd.terminal_hint'),
        other: phrase('sshd.other_hint'),
      }[source],
    );
    form.querySelector('[data-client-field]').hidden = source !== 'other';
    form.elements.address.disabled = source !== 'other';
    form.querySelector('[data-local-field]').hidden = source === 'terminal';
    form.elements.local.disabled = source === 'terminal';
    if (source === 'terminal' && number) form.elements.port.value = number;
    form.elements.port.readOnly = source === 'terminal' && !!number;
  };
  form.elements.source.onchange = choose;
  choose();
});
