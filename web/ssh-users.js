import {
  displayFields,
  eventCaption,
  phrase,
  MessageError,
  errorText,
  joinText,
  separateText,
} from './language.js';
import { dateTime, searchKey, serverWallTime } from './format.js';
import {
  $,
  html,
  paint,
  on,
  onForm,
  field,
  area,
  select,
  form,
  card,
  heading,
  button,
  primary,
  dialog,
  close,
  toast,
  empty,
  stamp,
} from './components.js';
import { state, go, call, mutate, refresh } from './client.js';
import { nodeName } from './targets.js';
import { canListLinux } from './linux-accounts.js';
import { attach, inspect, permitted, recoveryUsers, secure, sshBusy } from './ssh-screen.js';
import { credentials, connections, newKey } from './ssh-credentials.js';
import { policyCard, watchPolicy } from './ssh-policy.js';
import { protection, inspectProtection } from './ssh-ports.js';
import './ssh-protection.js';
import './ssh-bulk.js';
import { terminal } from './ssh-terminal.js';

const screens = new WeakMap();
let keyEntry;
on('find-linux-key', () => {
  keyEntry = state.node;
  go('ssh-users');
});
for (const event of ['server-changing', 'signed-out'])
  window.addEventListener(event, () => {
    keyEntry = undefined;
  });
const plans = new WeakMap();
const current = () => screens.get($('#ssh-access'));
const restricted = () => state.member && state.access?.role !== 'owner';
import { assignments, matches } from './member-access.js';
const writeAllowed = () =>
  !restricted() ||
  assignments().some(
    (p) => matches(p, 'node.ssh-apply', '', true) && matches(p, 'node.ssh-plan', '', true),
  );
const server = (id) => nodeName(state.nodes.find((n) => n.id === id) || { id });
const time = (ts) =>
  dateTime(ts, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    timeZoneName: 'short',
  });
const userTitle = (u) => u.user + ' · UID ' + u.uid;

function listUsers(list, ctx) {
  const hints = new Map((ctx.config?.users || []).map((u) => [u.name, u]));
  const summary = (u) => {
    const v = hints.get(u.user);
    if (!v) return '';
    const words = [
      v.key ? phrase('ssh_users.permanent') : '',
      v.mfa ? phrase('ssh_users.factor') : v.password ? phrase('ssh_users.password') : '',
      !v.allowed ? phrase('ssh_users.restricted') : '',
    ].filter(Boolean);
    return words.length ? html`<small class="ssh-methods">${separateText(words)}</small>` : '';
  };
  return list.length
    ? html`<div>
        ${list.map(
          (u) =>
            html`<div class="list-row">
              <div class="grow break">
                <b>${userTitle(u)}</b><small>${u.shell || phrase('ssh_users.no_shell')}</small>
                ${summary(u)}
              </div>
              ${button('ssh-user', phrase('ssh_users.open'), { id: u.user, title: phrase('ssh_users.profile', { user: u.user }) })}
            </div>`,
        )}
      </div>`
    : empty(phrase('ssh_users.none'));
}
function sessions(list) {
  if (list == null) return empty(phrase('ssh_users.no_sessions'));
  return list.length
    ? html`<div>
        ${list.map(
          (v) =>
            html`<div class="list-row">
              <div class="grow break ssh-session-label">
                <b>${v.user} · ${v.tty}</b
                ><small>${phrase('ssh_users.server_time', { time: serverWallTime(v.time) })}</small>
              </div>
              <span class="break">${v.ip || phrase('ssh_users.unknown_ip')}</span>
            </div>`,
        )}
      </div>`
    : empty(phrase('ssh_users.no_active'));
}
function setup(info) {
  if (!info.suggestion) return '';
  return html`<details class="ssh-how">
    <summary>${phrase('ssh_users.setup')}</summary>
    <p>${phrase('ssh_users.source')}</p>
    <ol>
      <li>${phrase('ssh_users.reserve')}</li>
      <li>
        ${phrase('ssh_users.backup_first', { path: '/etc/ssh/sshd_config', include: 'Include', match: 'Match' })}
      </li>
      <li>${phrase('ssh_users.add_path', { directive: 'AuthorizedKeysFile', match: 'Match' })}</li>
    </ol>
    <small>${phrase('ssh_users.example')}</small>
    <code class="break" data-ssh-source>${info.suggestion}</code>
    ${button('ssh-copy-source', phrase('ssh_users.copy'))}
    <ol start="4">
      <li>${phrase('ssh_users.test')} <code>sudo sshd -t</code> ${phrase('ssh_users.on_error')}</li>
      <li>${phrase('ssh_users.reload')} <code>sudo systemctl reload ssh</code></li>
      <li>${phrase('ssh_users.verify')}</li>
    </ol>
    ${button('retry', phrase('ssh_users.check'), { symbol: 'rotate' })}
  </details>`;
}
on('ssh-copy-source', async () => {
  const source = $('[data-ssh-source]');
  if (!source) return;
  if (!navigator.clipboard) {
    const range = document.createRange();
    range.selectNodeContents(source);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    toast(phrase('ssh_users.selection'));
    return;
  }
  await navigator.clipboard.writeText(source.textContent);
  toast(phrase('ssh_users.copied'));
});
function access(info, ctx) {
  const legacy = !ctx.limitsKnown || permitted(ctx, 'ssh') || !ctx.owner;
  const extended = secure() && info.key_management;
  const showTemporary =
    info.grants?.length ||
    (!extended &&
      (!ctx.owner ||
        !permitted(ctx, 'ssh-admin') ||
        (!ctx.config?.editable && !ctx.config?.prepare_root)));
  return html`<div class="col" id="ssh-access">
    ${credentials(ctx)}
    ${
      showTemporary
        ? card(
            phrase('ssh_users.temporary'),
            html`<div class="col">
              ${!legacy && ctx.owner ? html`<small>${phrase('ssh_users.disabled')}</small>` : ''}
              ${info.reason ? html`<p>${info.reason}</p>` : ''} ${setup(info)}
              ${
                info.grants == null
                  ? empty(phrase('ssh_users.no_file'))
                  : info.grants.length
                    ? info.grants.map(
                        (g) =>
                          html`<div class="list-row">
                            <div class="grow break">
                              <code>${g.fingerprint}</code
                              ><small
                                >${g.expired ? phrase('ssh_users.expired') : phrase('ssh_users.valid')}
                                · ${time(g.expires)}</small
                              >
                            </div>
                            ${legacy && !sshBusy(ctx) && (info.revocable ?? info.managed) && writeAllowed() ? button('ssh-revoke', g.expired ? phrase('ssh_users.remove') : phrase('identity.cancel'), { id: g.id, kind: 'danger' }) : ''}
                          </div>`,
                      )
                    : html`<small>${phrase('ssh_users.no_keys')}</small>`
              }
              ${legacy && !sshBusy(ctx) && info.managed && writeAllowed() ? html`<div class="actions">${primary('ssh-grant', phrase('ssh_users.grant'), 'plus')}</div>` : ''}
              <small>${phrase('ssh_users.expiry')}</small>
            </div>`,
          )
        : ''
    }
    ${connections(ctx)}
    ${card(
      phrase('ssh_users.other'),
      html`<div>
        ${
          info.original == null
            ? empty(phrase('ssh_users.unreadable'))
            : info.original.length
              ? info.original.map(
                  (k) =>
                    html`<div class="list-row">
                      <div class="grow break">
                        <code>${k.fingerprint}</code
                        ><small
                          >${k.source}${!k.plain ? joinText(' · ', phrase('ssh_users.options')) : ''}</small
                        >
                      </div>
                    </div>`,
                )
              : empty(phrase('ssh_users.unrecognized'))
        }
        <small>${phrase('ssh_users.fingerprints')}</small>
      </div>`,
    )}
    ${card(phrase('ssh_users.sessions'), sessions(info.sessions), '', phrase('ssh_users.who'))}
    ${card(
      phrase('ssh_users.day'),
      info.history == null
        ? empty(phrase('ssh_users.no_journal'))
        : info.history.length
          ? html`<div>
              ${info.history.map(
                (v) =>
                  html`<div class="list-row">
                    <div class="grow break">
                      <b
                        >${v.ip || phrase('ssh_users.unknown_ip')} ·
                        ${displayFields(v, 'method').method}</b
                      ><small>${stamp(v.ts)}</small>
                    </div>
                    <span class="${v.outcome === 'accepted' ? 'good' : 'gold'}"
                      >${v.outcome === 'accepted' ? phrase('ssh_users.signed_in') : phrase('audit.denied')}</span
                    >
                  </div>`,
              )}
            </div>`
          : empty(phrase('ssh_users.no_records')),
      '',
      phrase('ssh_users.limit'),
    )}
    ${card(
      phrase('ssh_users.history'),
      info.audit?.length
        ? html`<div>
            ${info.audit.map(
              (e) =>
                html`<div class="list-row">
                  <div class="grow break">
                    <b
                      >${eventCaption(e) || phrase('server.detail.original', { text: e.message })}</b
                    >
                    <small
                      >${e.login || phrase('auth.owner')} ·
                      ${typeof e.labels?.method === 'string' && e.labels.method.startsWith('server.trace.') ? phrase(e.labels.method) : e.method || phrase('common.panel')}
                      · ${stamp(e.ts)}</small
                    >
                  </div>
                </div>`,
            )}
          </div>`
        : empty(phrase('ssh_users.no_activity')),
    )}
  </div>`;
}
export async function sshUsers(signal) {
  const node = state.node,
    user = state.id;
  const directory = await call('ssh-users', {}, signal, node);
  const ctx = await inspect(node, user, signal, directory);
  const { info } = ctx;
  let stop;
  const mount = () => {
    attach(ctx);
    stop = watchPolicy(ctx);
  };
  const dispose = () => stop?.();
  const top = heading(
    info ? userTitle(info) + ' · ' + server(node) : server(node),
    html`<div class="actions">
      ${!user && ctx.owner ? button('ssh-terminal-picker', phrase('ssh_users.web'), { symbol: 'terminal' }) : ''}
      ${!user && ctx.owner ? button('ssh-journal', phrase('jail.log'), { symbol: 'journal' }) : ''}
      ${info && canListLinux() ? button('go', phrase('navigation.linux'), { id: 'linux-users' }) : ''}
      ${info ? button('go', phrase('ssh_users.all'), { id: 'ssh-users' }) : ''}
      ${info || !ctx.config?.settings ? button('retry', phrase('action.refresh'), { symbol: 'rotate' }) : ''}
    </div>`,
  );
  const notice = html`<p class="small break">${phrase('ssh_users.linux')}</p>`;
  if (info)
    return {
      view: html`<div class="col" id="ssh-page">${top}${policyCard(ctx)}${access(info, ctx)}</div>`,
      mount() {
        mount();
        screens.set($('#ssh-access'), ctx);
        if (
          ctx.owner &&
          ctx.user === info.user &&
          ['add-key', 'terminal'].includes(state.tab) &&
          !sshBusy(ctx)
        ) {
          const next = state.tab;
          history.replaceState({ arivoNode: node }, '', '#ssh-users/' + encodeURIComponent(user));
          state.tab = '';
          if (next === 'add-key') newKey().catch((e) => toast(errorText(e)));
          else terminal();
        }
      },
      dispose,
    };
  const render = (q) => {
    const users = directory.users.filter((u) =>
      searchKey(u.user + ' ' + u.uid + ' ' + u.shell).includes(q),
    );
    const login = users.filter((u) => u.login),
      others = users.filter((u) => !u.login);
    return html`<div class="col">
      ${login.length ? listUsers(login, ctx) : !others.length ? empty(phrase('ssh_users.refine')) : ''}
      ${
        others.length
          ? html`<details ${q ? 'open' : ''}>
              <summary>${phrase('ssh_users.more', { count: others.length })}</summary>
              ${listUsers(others, ctx)}
            </details>`
          : ''
      }
    </div>`;
  };
  return {
    view: html`<div class="col" id="ssh-page">
      ${top} ${ctx.config?.pending ? policyCard(ctx) : ''} ${protection(ctx)}
      ${!ctx.config?.pending ? policyCard(ctx) : ''}
      ${card(
        phrase('navigation.linux_users'),
        html`<div class="col">
          ${notice}
          ${field('ssh-filter', phrase('ssh_users.search'), '', { type: 'search', placeholder: phrase('ssh_users.query') })}
          ${directory.partial ? html`<small>${phrase('ssh_users.partial')}</small>` : ''}
          <div id="ssh-directory">${render('')}</div>
        </div>`,
        html`<div class="actions">
          ${!sshBusy(ctx) && writeAllowed() && (permitted(ctx, 'ssh-admin') || permitted(ctx, 'ssh') || !ctx.limitsKnown || !ctx.owner) ? primary('ssh-access-start', phrase('ssh_users.access'), 'plus') : ''}
          ${ctx.owner && secure() ? button('ssh-assignments', phrase('ssh_users.issued')) : ''}
          ${canListLinux() ? button('go', phrase('navigation.linux'), { id: 'linux-users' }) : ''}
        </div>`,
      )}
      ${card(phrase('ssh_users.sessions'), sessions(directory.sessions), '', phrase('ssh_users.who'))}
    </div>`,
    dispose,
    mount() {
      mount();
      inspectProtection(ctx);
      const search = $('[name=ssh-filter]');
      if (keyEntry === node) {
        keyEntry = undefined;
        const entry = $('#ssh-page [data-action=ssh-access-start]') || search;
        entry.focus({ preventScroll: true });
        entry.scrollIntoView({ block: 'center' });
      }
      search.oninput = () => paint('#ssh-directory', render(searchKey(search.value.trim())));
    },
  };
}
on('ssh-open', (node) => {
  if (!node || node === state.node) return go('ssh-users');
  window.dispatchEvent(
    new CustomEvent('task-open', { detail: { node, route: 'ssh-users', id: '' } }),
  );
});
on('ssh-user', (id) => go('ssh-users', id));
on('ssh-journal', () => go('security', state.node));
function editor(ctx, grant) {
  const { node, info, directory } = ctx;
  const accounts = recoveryUsers(directory.users, ctx.config).map((u) => [u.user, userTitle(u)]);
  if (!accounts.length) throw new MessageError(phrase('ssh_users.no_backup'));
  const own = accounts.some(([name]) => name === info.user) && info.original?.some((k) => k.plain);
  dialog(
    grant ? phrase('clients.revoke') : phrase('audit.grant'),
    form(
      'ssh-plan',
      html`
        <b class="break">${info.user} · ${server(node)}</b>
        ${
          grant
            ? html`<code class="break">${grant.fingerprint}</code>`
            : html`
                ${area('key', phrase('ssh_users.public'), '', 'ssh-ed25519 AAAA…', 3)}
                <small>${phrase('ssh_users.single')}</small>
                ${select(
                  'minutes',
                  phrase('ssh_users.from_check'),
                  [
                    [15, phrase('log.fifteen_minutes')],
                    [60, phrase('log.hour')],
                    [120, phrase('care.two_hours')],
                    [240, phrase('care.four_hours')],
                    [480, phrase('ssh_users.eight')],
                    [1440, phrase('log.day')],
                  ],
                  120,
                )}
              `
        }
        ${select('recovery', phrase('ssh_users.retains'), accounts, own ? info.user : accounts.find(([name]) => name !== info.user)?.[0] || info.user)}
        <small>${phrase('ssh_users.other_key')}</small>
      `,
      phrase('services.recheck'),
    ),
  );
  plans.set($('[data-form=ssh-plan]'), { ctx, grant });
}
on('ssh-grant', () => editor(current(), null));
on('ssh-revoke', (id) => {
  const ctx = current(),
    key = ctx.info.grants.find((r) => r.id === id);
  if (!key) throw new MessageError(phrase('ssh_users.no_access'));
  editor(ctx, key);
});
onForm('ssh-plan', async (data, f) => {
  const { ctx, grant } = plans.get(f);
  if (ctx !== current() || ctx.node !== state.node)
    throw new MessageError(phrase('identity.reopen_user'));
  const request = {
    user: ctx.info.user,
    recovery: data.recovery,
    action: grant ? 'revoke' : 'grant',
  };
  if (grant) request.id = grant.id;
  else {
    const key = data.key.trim();
    if (!key || key.includes('PRIVATE KEY') || /[\r\n]/.test(key)) {
      f.elements.key.value = '';
      throw new MessageError(phrase('ssh_users.only_pub'));
    }
    request.key = key;
    request.minutes = Number(data.minutes);
  }
  const review = await call('ssh-plan', request, undefined, ctx.node);
  if (!f.isConnected || ctx !== current() || ctx.node !== state.node) return;
  dialog(
    grant ? phrase('ssh_users.revoke_title') : phrase('ssh_users.grant_title'),
    form(
      'ssh-apply',
      html`
        <div class="break">
          <b>${review.user} · ${server(ctx.node)}</b>
          <p>
            ${phrase(grant ? 'ssh_users.revoke_until' : 'ssh_users.grant_until', { time: time(review.expires) })}
          </p>
          <code class="break">${review.fingerprint}</code>
        </div>
        ${
          grant
            ? html`<p>${phrase('ssh_users.login_ends')}</p>`
            : html`<p>${phrase('ssh_users.rights')}</p>`
        }
        <label class="row"
          ><input type="checkbox" class="switch" name="verified" required />
          <span class="break"
            >${phrase('ssh_users.verified', { user: review.recovery })}</span
          ></label
        >
      `,
      grant ? phrase('fleet.revoke') : phrase('ssh_users.issue'),
    ),
  );
  plans.set($('[data-form=ssh-apply]'), { ctx, request, review });
});
onForm('ssh-apply', async (data, f) => {
  const { ctx, request, review } = plans.get(f);
  if (!data.verified || ctx !== current() || ctx.node !== state.node)
    throw new MessageError(phrase('ssh_users.recheck'));
  const result = await mutate(
    'ssh-apply',
    {
      ...request,
      verified_access: true,
      confirm: true,
      prepared: review.prepared,
      plan: review.plan,
    },
    ctx.node,
  );
  if (!f.isConnected || ctx !== current() || ctx.node !== state.node) return;
  close();
  refresh();
  toast(
    result.state === 'pending'
      ? phrase('ssh_users.submitted')
      : request.action === 'grant'
        ? phrase('ssh_users.added')
        : phrase('ssh_users.revoked'),
  );
});
